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
from .house import House, Seconds, _kw, _seconds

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

# What holds a limit write back, as eebus's guard names it.
_HOLDS = {
    "rate-limit": "LPC lets a box write each value at most once every 5 minutes "
    "(implementation guide §2.10)",
    "refusal-backoff": "the HEMS refused the last write, and each refusal adds a minute "
    "(implementation guide §2.5)",
    "subscription-grace": "the HEMS has not subscribed to the heartbeat yet "
    "(implementation guide §2.11)",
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

    ``feed_in=True`` makes it the Energy Guard of LPP too, as a box that also
    serves § 9 EEG is. It keeps the heartbeat for both and limits consumption
    only; what the feed-in side answers is in :attr:`events`.
    """

    def __init__(
        self,
        *,
        trust: str | None = None,
        accept_first: bool = False,
        identity: str | os.PathLike[str] | None = None,
        feed_in: bool = False,
    ) -> None:
        self._native = _native.NativeSteuerbox(
            identity=None if identity is None else os.fspath(identity),
            trust=trust,
            accept_first=accept_first,
            feed_in=feed_in,
        )
        self._open = True
        self._house: House | None = None

    def watch(self, house: House) -> Steuerbox:
        """Record each limit the HEMS acknowledges on ``house``.

        The household then fails the test with :class:`LostLimit` when its
        import stays above an acknowledged limit past the response time: an
        acknowledgement says the HEMS heard, the meter says whether a device
        followed.
        """
        self._house = house
        return self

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
        """Seconds until the limit last required goes out (0 when nothing holds it).

        ``eebus``'s guard decides it: at most one write every five minutes
        (implementation guide §2.10), a minute more for each refusal (§2.5), and
        up to ten seconds' grace for the HEMS to subscribe to the heartbeat (§2.11).
        """
        held = self._native.next_write()
        return 0.0 if held is None else held[0]

    def _write(
        self, watts: float | None, duration: float | None, timeout: Seconds, what: str
    ) -> Acknowledgement:
        seconds = _timeout(timeout)
        sent = time.monotonic()
        kind, active, written, span, error, held_by = self._native.limit(watts, duration, seconds)
        after = time.monotonic() - sent
        if kind == "accepted":
            if self._house is not None:
                self._house.limit_import(written / 1000 if active else None, lasts=span)
            return Acknowledgement(active, written / 1000, span, round(after, 3))
        if kind == "held":
            raise ValueError(
                f"{what} goes out in {written:.0f} s: {_HOLDS.get(held_by, held_by)}. "
                f"The box holds it and writes it then; give timeout={written + 10:.0f} "
                f"to wait for it, or start a new Steuerbox."
            )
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
        """Require the failsafe limit and the failsafe duration minimum (2–24 h),
        and wait until both are in force on the HEMS.

        The values follow an acknowledged limit (implementation guide §2.11):
        without one, the box first writes the limit it holds. A value the
        HEMS already holds is not written again, and a changed one at most once
        every five minutes (§2.10). Raises :class:`LimitRefused`
        when the HEMS refuses either value.
        """
        value = _kw(kw, "kw")
        span = _seconds(duration, "duration")
        kind, which, error, after = self._native.failsafe(value * 1000, span, _timeout(timeout))
        if kind == "in-force":
            return
        if kind == "held":
            raise ValueError(
                f"the failsafe values go out in {after:.0f} s: "
                f"{_HOLDS.get(which or '', which)}. The box holds them and writes them then; "
                f"give timeout={after + 10:.0f} to wait for them, or start a new Steuerbox."
            )
        if kind == "refused":
            raise LimitRefused(
                f"the HEMS refused the failsafe {which}: SPINE error {error} "
                f"({_ERRORS.get(error, 'an error this kit does not know')})",
                self._evidence(),
                error=error,
            )
        if kind == "awaiting-limit":
            raise ValueError(
                "the box writes the failsafe values only after the HEMS has acknowledged a "
                "limit (implementation guide §2.11): call limit() or clear() first. "
                "The box keeps them and writes them then."
            )
        if kind == "unavailable":
            raise NotConnected(
                "the failsafe values could not be written: the HEMS describes no failsafe keys",
                self._evidence(),
            )
        if kind == "not-ready":
            raise NotConnected(
                f"the failsafe values could not be written: {self._why_not_ready()}",
                self._evidence(),
            )
        if kind == "unresponsive":
            raise NoAnswer(
                "the HEMS never answered a failsafe write (SPINE escalation exhausted)",
                self._evidence(),
            )
        raise NoAnswer(
            f"the failsafe values were not in force on the HEMS within "
            f"{_seconds(timeout, 'timeout'):g} s",
            self._evidence(),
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
