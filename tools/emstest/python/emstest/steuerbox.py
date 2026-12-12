"""The network operator's box: § 14a power limits over EEBUS LPC.

The box is ``eebus``'s Energy Guard on SHIP with mutual TLS: the actor a
certifiable control box runs. It dials the HEMS (or lets the HEMS dial it),
writes a limit and tells the test what came back.

>>> box = Steuerbox(trust="1A2B…", identity="steuerbox.pem")     # doctest: +SKIP
>>> box.connect("192.0.2.10:4712")                                # doctest: +SKIP
>>> box.limit(4.2)                                                # doctest: +SKIP
Acknowledgement(active=True, kw=4.2, duration_s=None, after_s=0.08)
"""

from __future__ import annotations

import os
import time
from dataclasses import dataclass
from datetime import UTC, datetime
from decimal import Decimal

from . import _native, _report
from .errors import LimitRefused, NoAnswer, NotConnected
from .house import Seconds, _kw, _seconds

__all__ = ["Acknowledgement", "Event", "Steuerbox"]

# SPINE error numbers a Controllable System answers with (SPINE, resultData).
_ERRORS = {
    1: "general error",
    2: "timeout",
    3: "overload",
    4: "destination unknown",
    5: "destination unreachable",
    6: "command not supported",
    7: "command rejected",
    8: "restricted function exchange not supported",
    9: "binding required",
}


@dataclass(frozen=True, slots=True)
class Acknowledgement:
    """A limit the HEMS acknowledged."""

    active: bool
    kw: float
    duration_s: float | None
    after_s: float
    """Seconds from the write to the acknowledgement."""


@dataclass(frozen=True, slots=True)
class Event:
    """Something the box saw."""

    at: datetime
    kind: str
    detail: str

    def __str__(self) -> str:
        return f"{self.at:%H:%M:%S}  {self.kind:<18} {_report.printable(self.detail)}"


class Steuerbox:
    """A § 14a control box that holds a HEMS to power limits over EEBUS LPC.

    Give it the HEMS's SKI with ``trust=`` (a SHIP SKI, as printed on the
    device or in its setup), or ``accept_first=True`` to take whichever peer
    completes TLS first on this machine. ``identity=`` keeps the box's
    certificate in a file (owner-only) so its SKI, which the HEMS has to trust,
    stays the same across runs; without it every box is new.
    """

    def __init__(
        self,
        *,
        trust: str | None = None,
        accept_first: bool = False,
        identity: str | os.PathLike[str] | None = None,
    ) -> None:
        self._native = _native.NativeSteuerbox(
            identity=None if identity is None else os.fspath(identity),
            trust=trust,
            accept_first=accept_first,
        )
        self._open = True
        self._last_write: float | None = None

    @property
    def ski(self) -> str:
        """The box's SKI: give this to the HEMS to trust."""
        return self._native.ski

    @property
    def connected(self) -> bool:
        """A SHIP session is up."""
        return self._native.status()[0]

    @property
    def ready(self) -> bool:
        """The HEMS's Controllable System is bound; a limit can be written."""
        return self._native.status()[1]

    @property
    def peer(self) -> str | None:
        """The HEMS's SKI, once TLS has proven it."""
        return self._native.status()[2]

    @property
    def events(self) -> list[Event]:
        """What the box saw, oldest first."""
        return [
            Event(datetime.fromtimestamp(at, UTC), kind, detail)
            for at, kind, detail in self._native.events()
        ]

    # ── connecting ──────────────────────────────────────────────────────────

    def connect(self, address: str, *, timeout: Seconds = 20.0) -> Steuerbox:
        """Dial the HEMS's SHIP address and wait until its Controllable System is
        bound. Redials while the session is down."""
        self._native.dial(address)
        return self.wait_ready(timeout=timeout)

    def listen(self, *, host: str = "127.0.0.1", port: int = 0, exposed: bool = False) -> str:
        """Listen for the HEMS to dial; returns ``host:port``. Then :meth:`wait_ready`."""
        return self._native.listen(host, port, exposed)

    def wait_ready(self, *, timeout: Seconds = 60.0) -> Steuerbox:
        """Wait until the HEMS's Controllable System is bound."""
        if not self._native.wait_ready(_timeout(timeout)):
            raise NotConnected(self._why_not_ready(timeout), self._evidence())
        return self

    def _why_not_ready(self, timeout: Seconds | None = None) -> str:
        connected, _, peer, failure, silenced = self._native.status()
        within = "" if timeout is None else f" within {_seconds(timeout, 'timeout'):g} s"
        if silenced:
            return "the box has been silenced"
        if failure and not connected:
            return f"no SHIP session{within}: {_report.printable(failure)}"
        if connected:
            return (
                f"connected to {peer}, but no LPC Controllable System was bound{within} — "
                f"does the HEMS offer LPC, and does it trust the box ({self.ski})?"
            )
        return f"no SHIP session{within} — is the HEMS listening, and does it trust {self.ski}?"

    # ── limits ──────────────────────────────────────────────────────────────

    def limit(
        self,
        kw: float | Decimal,
        *,
        duration: Seconds | None = None,
        timeout: Seconds = 10.0,
    ) -> Acknowledgement:
        """Write an active limit of ``kw`` and return the HEMS's acknowledgement.

        Raises :class:`LimitRefused` when it refuses, :class:`NoAnswer` when it
        says nothing in ``timeout`` s, :class:`NotConnected` without a session.
        """
        value = _kw(kw, "kw")
        if value < 0:
            raise ValueError(f"a limit is ≥ 0 kW, not {kw!r}")
        span = None if duration is None else _seconds(duration, "duration")
        if span == 0:
            raise ValueError("a duration of 0 s ends the limit as it starts; leave it out")
        return self._write(value * 1000, span, timeout, f"a limit of {value:g} kW")

    def clear(self, *, timeout: Seconds = 10.0) -> Acknowledgement:
        """Deactivate the limit and return the HEMS's acknowledgement."""
        return self._write(None, None, timeout, "the deactivation")

    def next_write_in(self) -> float:
        """Seconds until the box may write another limit (0 when it may now).

        LPC lets an Energy Guard write a limit at most once every five minutes
        (implementation guide §2.10); the box keeps to that, as a real one does.
        """
        if self._last_write is None:
            return 0.0
        return max(0.0, _native.MIN_WRITE_INTERVAL_S - (time.monotonic() - self._last_write))

    def _write(
        self, watts: float | None, duration: float | None, timeout: Seconds, what: str
    ) -> Acknowledgement:
        seconds = _timeout(timeout)
        held = self.next_write_in()
        if held > seconds:
            raise ValueError(
                f"LPC lets a box write a limit at most once every "
                f"{_native.MIN_WRITE_INTERVAL_S / 60:g} minutes (implementation guide §2.10), "
                f"and the last went out {_native.MIN_WRITE_INTERVAL_S - held:.0f} s ago: "
                f"{what} can go out in {held:.0f} s. Give timeout={held + 10:.0f} to wait for it, "
                f"or start a new Steuerbox."
            )
        sent = time.monotonic()
        kind, active, written, span, error = self._native.limit(watts, duration, seconds)
        after = time.monotonic() - sent
        if kind in ("accepted", "refused", "unresponsive"):
            self._last_write = time.monotonic()
        if kind == "accepted":
            return Acknowledgement(active, written / 1000, span, round(after, 3))
        if kind == "refused":
            meaning = _ERRORS.get(error, "an error this kit does not know")
            raise LimitRefused(
                f"the HEMS refused {what}: SPINE error {error} ({meaning})",
                self._evidence(),
                error=error,
            )
        if kind == "not-ready":
            raise NotConnected(
                f"{what} could not be written: {self._why_not_ready()}", self._evidence()
            )
        if kind == "unresponsive":
            raise NoAnswer(
                f"the HEMS never answered {what} (SPINE escalation exhausted)", self._evidence()
            )
        raise NoAnswer(
            f"the HEMS did not acknowledge {what} within {_seconds(timeout, 'timeout'):g} s",
            self._evidence(),
        )

    def failsafe(self, kw: float | Decimal, *, duration: Seconds, timeout: Seconds = 10.0) -> None:
        """Write the failsafe limit and the failsafe duration minimum (2–24 h).

        Raises :class:`LimitRefused` when the HEMS refuses either value.
        """
        value = _kw(kw, "kw")
        span = _seconds(duration, "duration")
        limit = _timeout(timeout)
        deadline = time.monotonic() + limit
        while True:
            left = max(deadline - time.monotonic(), 0.001)
            kind, a, b = self._native.failsafe(value * 1000, span, left)
            # A bound HEMS describes its failsafe keys a moment after the
            # binding; wait for them within the timeout rather than fail.
            if kind != "not-ready" or not self.ready or time.monotonic() >= deadline:
                break
            time.sleep(0.05)
        if kind == "not-ready":
            why = (
                "has not described its failsafe keys"
                if self.ready
                else "is not bound — call connect() or listen() first"
            )
            raise NotConnected(
                f"the failsafe values could not be written: the HEMS {why}",
                self._evidence(),
            )
        if kind == "timeout":
            raise NoAnswer(
                f"the HEMS did not answer the failsafe writes within "
                f"{_seconds(timeout, 'timeout'):g} s",
                self._evidence(),
            )
        if a or b:
            error = a or b
            which = "limit" if a else "duration"
            raise LimitRefused(
                f"the HEMS refused the failsafe {which}: SPINE error {error} "
                f"({_ERRORS.get(error, 'unknown')})",
                self._evidence(),
                error=error,
            )

    # ── failing ─────────────────────────────────────────────────────────────

    def silence(self, *, close: bool = True) -> None:
        """Fall silent: no more heartbeats or writes.

        ``close=True`` drops the connection, as a box that fails does;
        ``close=False`` holds it open and says nothing more, as a line cut
        beyond the box does — the HEMS then has only the missing heartbeat to
        go by.
        """
        if self._open:
            self._native.silence(close)
            self._open = False

    def _evidence(self) -> str:
        return f"  what the box saw:\n{_report.events(self.events)}"

    # ── lifecycle ───────────────────────────────────────────────────────────

    def close(self) -> None:
        """Stop the box (closing its connection). Safe to call twice."""
        self.silence(close=True)

    def __enter__(self) -> Steuerbox:
        return self

    def __exit__(self, *_: object) -> None:
        self.close()

    def __repr__(self) -> str:
        if not hasattr(self, "_native"):
            return "<Steuerbox, not started>"
        state = "ready" if self.ready else "connected" if self.connected else "idle"
        return f"<Steuerbox {self.ski} {state}>"


def _timeout(value: Seconds) -> float:
    seconds = _seconds(value, "timeout")
    if seconds == 0:
        raise ValueError("timeout must be > 0 s")
    return seconds
