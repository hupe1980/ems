"""The interop suite: the steps any peer is put through, and their record.

Each step drives the peer's :class:`~emstest.Steuerbox` and then reads what
the peer says about itself, so the record states behaviour, not only a
protocol acknowledgement. The record renders as a Markdown block that the
docs site publishes; :func:`check` compares a fresh run with the page and
names the rows that differ.

Only the suite's own words, numbers and the pinned version reach the table:
nothing a peer sends is copied into it.
"""

from __future__ import annotations

import re
import time
from collections.abc import Callable
from dataclasses import dataclass, field
from datetime import UTC, date, datetime
from pathlib import Path
from typing import Literal

from .errors import HemsError, LimitRefused, NotConnected
from .house import House
from .peers import Observation, Peer

__all__ = ["STEPS", "Record", "StepResult", "check", "run", "write"]

Outcome = Literal["passed", "failed", "not observable"]

LIMIT_KW = 4.2
LIMIT_S = 90
# How long a peer may take to bring its loads under a limit it reports: one of
# its control cycles (evcc's default interval is 30 s) and a margin.
CYCLE_S = 35
FAILSAFE_KW = 4.2
FAILSAFE_S = 7200
FAILSAFE_TRIES = 3
# How long a silent box may take to show on the peer: LPC's heartbeat timeout,
# which evcc implements as two minutes ([LPC-031] in its eebus source), and a
# margin for the peer's own poll.
HEARTBEAT_TIMEOUT_S = 120
MARGIN_S = 30
# The six steps together; a container start or image pull is not counted.
BUDGET_S = 300

STEPS = ("connection", "limit", "acknowledgement", "expiry", "failsafe values", "silence")
CONNECT_S = 30


@dataclass(frozen=True)
class StepResult:
    step: str
    outcome: Outcome
    observed: str
    seconds: float = 0.0
    # For the run's log, never the table: what varies between runs.
    note: str = ""


@dataclass
class Record:
    peer: str
    version: str
    date: date
    results: list[StepResult] = field(default_factory=list)

    def markdown(self) -> str:
        rows = [
            "| Step | Outcome | What the peer did |",
            "|---|---|---|",
            *(f"| {r.step} | {_mark(r.outcome)} | {r.observed} |" for r in self.results),
        ]
        return (
            f"{_begin(self.peer)}\n**{self.peer} {self.version}**, run {self.date.isoformat()}\n\n"
            + "\n".join(rows)
            + f"\n{_end(self.peer)}"
        )

    @property
    def passed(self) -> bool:
        return all(r.outcome != "failed" for r in self.results)


def _mark(outcome: Outcome) -> str:
    return {"passed": "✅ passed", "failed": "❌ failed", "not observable": "➖ not observable"}[
        outcome
    ]


def _begin(peer: str) -> str:
    return f"<!-- emstest:interop:{peer} -->"


def _end(peer: str) -> str:
    return f"<!-- /emstest:interop:{peer} -->"


def _kw(value: float | None) -> str:
    return "—" if value is None else f"{value:.1f} kW"


def _wait(
    peer: Peer, until: Callable[[Observation], bool | None], seconds: float
) -> tuple[Observation, bool | None, float]:
    """Poll the peer until ``until`` holds; ``None`` from it means not observable."""
    started = time.monotonic()
    while True:
        seen = peer.observe()
        verdict = until(seen)
        elapsed = time.monotonic() - started
        if verdict or verdict is None or elapsed > seconds:
            return seen, verdict, elapsed
        time.sleep(2)


def _no_session(error: NotConnected) -> str:
    """The suite's words for a failed session: the cause a peer gave, if it gave one."""
    known = "the TLS handshake fails: "
    if error.message.startswith(known):
        return f"no SHIP session: the TLS handshake fails ({error.message[len(known) :]})"
    return f"no SHIP session within {CONNECT_S} s"


def _limited_at(kw: float) -> Callable[[Observation], bool | None]:
    def holds(o: Observation) -> bool | None:
        # An unlimited peer names no limit: that is "not yet", not "cannot say".
        if not o.limited:
            return o.limited
        return None if o.limit_kw is None else abs(o.limit_kw - kw) < 0.05

    return holds


def run(peer: Peer, house: House) -> Record:
    """Put ``peer`` through the steps in order; never raises for a step.

    A peer the box cannot open a session to gets one row, the connection,
    saying why: the rest would only repeat it.
    """
    record = Record(peer.name, peer.version, datetime.now(UTC).date())
    add = record.results.append
    box = peer.box
    del house  # the household runs on its own; the steps act through the box

    # 0: the SHIP session, mutual TLS and the handshake.
    started = time.monotonic()
    try:
        peer.connect(timeout=CONNECT_S)
    except NotConnected as e:
        add(StepResult("connection", "failed", _no_session(e), time.monotonic() - started))
        return record
    add(
        StepResult(
            "connection",
            "passed",
            "opens a SHIP session with the box over mutual TLS",
            time.monotonic() - started,
        )
    )

    # 1–2: the limit and its acknowledgement are one write. A peer ramps its
    # loads up after start; the limit's effect shows only against a load above it.
    settled, _, _ = _wait(
        peer, lambda o: None if o.offered_kw is None else o.offered_kw > LIMIT_KW, 45
    )
    before = settled.offered_kw
    started = time.monotonic()
    try:
        ack = box.limit(LIMIT_KW, duration=LIMIT_S, timeout=30)
        add(
            StepResult(
                "acknowledgement",
                "passed" if ack.active and abs(ack.kw - LIMIT_KW) < 0.05 else "failed",
                f"acknowledged {_kw(ack.kw)} for {LIMIT_S} s",
                time.monotonic() - started,
            )
        )
    except (HemsError, ValueError) as e:
        add(StepResult("acknowledgement", "failed", type(e).__name__))
    seen, ok, took = _wait(peer, _limited_at(LIMIT_KW), 20)
    observed = (
        f"reports itself limited to {_kw(seen.limit_kw)}"
        if seen.limited
        else "does not report a limit"
    )
    if ok and before is not None:
        # The limit has to act: what the peer offers its loads comes down.
        acted, acts, more = _wait(
            peer,
            lambda o: None if o.offered_kw is None else o.offered_kw <= LIMIT_KW + 0.05,
            CYCLE_S,
        )
        took += more
        ok = acts
        observed += (
            f"; its loadpoint goes from {_kw(before)} to {_kw(acted.offered_kw)} "
            "within one control cycle"
            if acts
            else f"; its loadpoint still offers {_kw(acted.offered_kw)}"
        )
    record.results.insert(
        1,
        StepResult(
            "limit",
            "not observable" if ok is None else "passed" if ok else "failed",
            observed,
            took,
        ),
    )

    # 3: expiry, without a second write (LPC's five minutes never hold the suite).
    remaining = LIMIT_S - (time.monotonic() - started)
    time.sleep(max(0.0, remaining))
    seen, ok, took = _wait(peer, lambda o: None if o.limited is None else not o.limited, MARGIN_S)
    add(
        StepResult(
            "expiry",
            "not observable" if ok is None else "passed" if ok else "failed",
            "lifts the limit when its duration ends"
            if ok
            else "still reports the limit after its duration",
            took,
        )
    )

    # 4: the failsafe values, after the acknowledged limit (§ 2.11). A refused
    # value is written again only when it changes, so a retry states the
    # duration a minute longer; how many writes it took goes to the log.
    started = time.monotonic()
    refusals: list[str] = []
    result = StepResult("failsafe values", "failed", "refuses the failsafe values")
    for extra in range(FAILSAFE_TRIES):
        try:
            box.failsafe(FAILSAFE_KW, duration=FAILSAFE_S + 60 * extra, timeout=30)
        except LimitRefused as e:
            refusals.append(f"SPINE error {e.error}")
            continue
        except (HemsError, ValueError) as e:
            why = f"does not answer ({type(e).__name__})"
            result = StepResult("failsafe values", "failed", why)
            break
        result = StepResult(
            "failsafe values",
            "passed",
            f"accepts {_kw(FAILSAFE_KW)} for at least {FAILSAFE_S // 3600} h",
        )
        break
    add(
        StepResult(
            result.step,
            result.outcome,
            result.observed,
            time.monotonic() - started,
            f"refused first: {', '.join(refusals)}" if refusals else "",
        )
    )

    # 5: the box falls silent with the connection open.
    box.silence(close=False)
    bound = HEARTBEAT_TIMEOUT_S + MARGIN_S
    seen, ok, took = _wait(peer, _limited_at(FAILSAFE_KW), bound)
    add(
        StepResult(
            "silence",
            "not observable" if ok is None else "passed" if ok else "failed",
            f"falls back to the failsafe {_kw(seen.limit_kw)} within "
            f"{HEARTBEAT_TIMEOUT_S // 60} min of silence"
            if ok
            else f"falls back to {_kw(seen.limit_kw)}, not to the failsafe {_kw(FAILSAFE_KW)}"
            if seen.limited
            else f"does not fall back to the failsafe within {bound} s",
            took,
        )
    )
    return record


def _block(text: str, peer: str) -> str | None:
    match = re.search(re.escape(_begin(peer)) + r".*?" + re.escape(_end(peer)), text, re.S)
    return None if match is None else match.group(0)


def write(page: Path, record: Record) -> None:
    """Put ``record`` into ``page``, replacing its block or appending one."""
    text = page.read_text()
    old = _block(text, record.peer)
    new = record.markdown()
    page.write_text(text.replace(old, new) if old else text.rstrip() + "\n\n" + new + "\n")


def _rows(block: str) -> list[str]:
    return [line for line in block.splitlines() if line.startswith("| ") and "---" not in line]


def check(page: Path, record: Record) -> list[str]:
    """The rows in which ``page`` and ``record`` differ, and a changed version."""
    block = _block(page.read_text(), record.peer)
    if block is None:
        return [f"the page has no {record.peer} block: run with --write"]
    differences = []
    if f"**{record.peer} {record.version}**" not in block:
        differences.append(f"the page records another {record.peer} version than {record.version}")
    published, fresh = _rows(block), _rows(record.markdown())
    for old, new in zip(published, fresh, strict=False):
        if old != new:
            differences.append(f"- {old}\n+ {new}")
    if len(published) != len(fresh):
        differences.append(f"the page has {len(published)} rows, the run {len(fresh)}")
    return differences
