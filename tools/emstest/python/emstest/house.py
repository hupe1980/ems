"""A household on the wire: an inverter, a battery and the connection meter.

>>> with House(sun_kw=6, load_kw=1) as house:       # doctest: +SKIP
...     print(house.address, house.units)
...     house.assert_import_at_most(0.2, within=30)
"""

from __future__ import annotations

import math
import time
from collections.abc import Callable
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta
from decimal import Decimal
from typing import Literal

from . import _native, _report
from .errors import HemsError, LostLimit

__all__ = ["DEVICES", "RESPONSE_S", "Breach", "House", "Limit", "Reading", "Write"]

#: Which device answers on which Modbus unit (as in ``hemsd house``).
DEVICES: dict[str, int] = {
    "inverter": _native.UNIT_INVERTER,
    "meter": _native.UNIT_METER,
    "battery": _native.UNIT_BATTERY,
}
_NAMES = {unit: name for name, unit in DEVICES.items()}

Seconds = float | int | timedelta

#: How long a device has to take a limit before the limit counts as lost, s.
#: The same default as ``within`` in :meth:`House.assert_import_at_most`; a
#: test that knows its installation's response time states it.
RESPONSE_S = 15.0


def _seconds(value: Seconds, name: str) -> float:
    seconds = value.total_seconds() if isinstance(value, timedelta) else value
    if isinstance(seconds, bool) or not isinstance(seconds, int | float):
        raise ValueError(f"{name} is a number of seconds or a timedelta, not {value!r}")
    if not (math.isfinite(seconds) and seconds >= 0):
        raise ValueError(f"{name} must be a finite number of seconds ≥ 0, not {value!r}")
    return float(seconds)


def _kw(value: object, name: str) -> float:
    if isinstance(value, bool) or not isinstance(value, int | float | Decimal):
        raise ValueError(f"{name} is a number of kW, not {value!r}")
    kw = float(value)
    if not math.isfinite(kw):
        raise ValueError(f"{name} must be finite, not {value!r}")
    return kw


def _when(unix: float) -> datetime:
    return datetime.fromtimestamp(unix, UTC)


def _kwh(wh: int) -> Decimal:
    # The meter publishes whole watt-hours; the exact value is the register's.
    return Decimal(wh) / 1000


@dataclass(frozen=True, slots=True)
class Reading:
    """One moment of the household. Powers in kW; import and charging positive."""

    at: datetime
    grid_kw: float
    pv_kw: float
    available_kw: float
    battery_kw: float
    soc: float
    load_kw: float
    curtailment: float | None
    battery_setpoint_kw: float | None
    imported_kwh: Decimal
    exported_kwh: Decimal
    produced_kwh: Decimal

    @classmethod
    def _of(cls, raw: tuple) -> Reading:
        at, grid, pv, available, battery, soc, load, ceiling, setpoint, imp, exp, prod = raw
        return cls(
            at=_when(at),
            grid_kw=grid / 1000,
            pv_kw=pv / 1000,
            available_kw=available / 1000,
            battery_kw=battery / 1000,
            soc=soc,
            load_kw=load / 1000,
            curtailment=ceiling,
            battery_setpoint_kw=None if setpoint is None else setpoint / 1000,
            imported_kwh=_kwh(imp),
            exported_kwh=_kwh(exp),
            produced_kwh=_kwh(prod),
        )

    def __str__(self) -> str:
        # `+ 0.0` turns a negative zero into zero, so idle reads "+0.00", not "-0.00".
        grid, battery = round(self.grid_kw, 2) + 0.0, round(self.battery_kw, 2) + 0.0
        line = (
            f"{self.at:%H:%M:%S}  grid {grid:+6.2f} kW  pv {self.pv_kw:5.2f} kW  "
            f"battery {battery:+6.2f} kW {self.soc:4.0%}  load {self.load_kw:5.2f} kW"
        )
        if self.curtailment is not None:
            line += f"  ceiling {self.curtailment:.0%}"
        if self.battery_setpoint_kw is not None:
            line += f"  setpoint {self.battery_setpoint_kw:+.2f} kW"
        return line


@dataclass(frozen=True, slots=True)
class Breach:
    """An unbroken run of household steps that exported past the feed-in cap."""

    start: datetime
    end: datetime
    worst_kw: float
    worst_at: datetime

    @property
    def seconds(self) -> float:
        """How long the run lasted, from the end of its first step to the end of its last."""
        return (self.end - self.start).total_seconds()

    def __str__(self) -> str:
        return (
            f"{self.start:%H:%M:%S}–{self.end:%H:%M:%S} ({self.seconds:g} s)  "
            f"worst {self.worst_kw:.2f} kW at {self.worst_at:%H:%M:%S}"
        )


@dataclass(frozen=True, slots=True)
class Limit:
    """A limit set on the household: what it bounds, how far, from when."""

    kind: Literal["feed-in", "§ 14a"]
    kw: float
    set_at: datetime
    response_s: float = RESPONSE_S
    lifted_at: datetime | None = None

    def measure(self, reading: Reading) -> float:
        """What the limit bounds in ``reading``: export for feed-in, import for § 14a."""
        return -reading.grid_kw if self.kind == "feed-in" else reading.grid_kw

    def __str__(self) -> str:
        bounds = "export" if self.kind == "feed-in" else "import"
        line = f"{self.kind} limit of {self.kw:g} kW ({bounds}) set at {self.set_at:%H:%M:%S}"
        if self.lifted_at is not None:
            line += f", lifted at {self.lifted_at:%H:%M:%S}"
        return line


@dataclass(frozen=True, slots=True)
class Write:
    """One Modbus write the HEMS made, and how the device answered it."""

    at: datetime
    unit: int
    device: str
    address: int
    values: tuple[int, ...]
    outcome: str
    model: int | None
    offset: int | None

    @property
    def ok(self) -> bool:
        """Whether the device took it."""
        return self.outcome == "ok"

    @classmethod
    def _of(cls, raw: tuple) -> Write:
        at, unit, address, values, outcome, located = raw
        model, offset = located if located else (None, None)
        return cls(
            at=_when(at),
            unit=unit,
            device=_NAMES.get(unit, f"unit {unit}"),
            address=address,
            values=tuple(values),
            outcome=outcome,
            model=model,
            offset=offset,
        )

    def __str__(self) -> str:
        where = f"model {self.model} +{self.offset}" if self.model is not None else "no model"
        verdict = "✓" if self.ok else f"✗ {self.outcome}"
        return (
            f"{self.at:%H:%M:%S}  {self.device:<8} {self.address} ({where}) ← "
            f"{list(self.values)}  {verdict}"
        )


class House:
    """A simulated household that any HEMS can manage over SunSpec/Modbus TCP.

    It starts listening when created and stops on :meth:`close` or at the end
    of a ``with`` block. Unit 1 is the PV inverter (models 103, 123, 701),
    unit 2 the connection meter (203), unit 3 the battery (802, 704, 701).

    ``clock="wall"`` runs with real time (``speed`` times faster), as a HEMS
    does; ``clock="manual"`` moves only in :meth:`wait`, which then returns at
    once. Without a written setpoint the battery manages itself: it stores
    the surplus and covers the deficit, as a hybrid inverter does.
    """

    def __init__(
        self,
        *,
        pv_kw: float = 8.0,
        battery_kwh: float = 10.0,
        battery_kw: float = 5.0,
        soc: float = 0.5,
        sun_kw: float = 0.0,
        load_kw: float = 0.5,
        clock: Literal["wall", "manual"] = "wall",
        speed: float = 1.0,
        host: str = "127.0.0.1",
        port: int = 0,
        exposed: bool = False,
        start: datetime | None = None,
        feed_in_cap_kw: float | None = None,
    ) -> None:
        if clock not in ("wall", "manual"):
            raise ValueError(f'clock is "wall" or "manual", not {clock!r}')
        if clock == "manual" and speed != 1.0:
            raise ValueError("speed applies to the wall clock; a manual clock moves in wait()")
        if not (isinstance(port, int) and 0 <= port <= 65535):
            raise ValueError(f"port must be 0–65535, not {port!r}")
        if start is None:
            start = datetime.now(UTC).replace(microsecond=0)
        elif start.tzinfo is None:
            raise ValueError("start must carry a time zone, e.g. datetime(..., tzinfo=UTC)")
        self.clock = clock
        self._native = _native.NativeHouse(
            pv_kw=_kw(pv_kw, "pv_kw"),
            battery_kwh=_kw(battery_kwh, "battery_kwh"),
            battery_kw=_kw(battery_kw, "battery_kw"),
            soc=_kw(soc, "soc"),
            sun_kw=_kw(sun_kw, "sun_kw"),
            load_kw=_kw(load_kw, "load_kw"),
            wall=clock == "wall",
            speed=_kw(speed, "speed"),
            host=host,
            port=port,
            exposed=exposed,
            start=start.timestamp(),
        )
        self._open = True
        self._limits: list[Limit] = []
        if feed_in_cap_kw is not None:
            self.feed_in_cap_kw = feed_in_cap_kw

    # ── where and what ──────────────────────────────────────────────────────

    @property
    def address(self) -> str:
        """``host:port`` to point the HEMS at."""
        return self._native.address

    @property
    def port(self) -> int:
        return self._native.port

    @property
    def units(self) -> dict[str, int]:
        """Modbus unit of each device; a household without a battery has none."""
        units = dict(DEVICES)
        if not self._native.has_battery:
            del units["battery"]
        return units

    @property
    def now(self) -> datetime:
        """The household's clock."""
        return _when(self._native.now)

    # ── the scenario ────────────────────────────────────────────────────────

    @property
    def sun_kw(self) -> float:
        """What the sun offers the roof; set it to change the weather."""
        return self.reading.available_kw

    @sun_kw.setter
    def sun_kw(self, kw: float) -> None:
        self._native.set_sun(_kw(kw, "sun_kw"))

    @property
    def load_kw(self) -> float:
        """The household's own consumption; set it to switch appliances on."""
        return self.reading.load_kw

    @load_kw.setter
    def load_kw(self, kw: float) -> None:
        self._native.set_load(_kw(kw, "load_kw"))

    def silence(self, device: str) -> None:
        """Cut the line to ``"meter"``, ``"inverter"`` or ``"battery"``.

        Its reads and writes fail as behind a gateway that cannot reach it; the
        household itself runs on, and the other devices answer. A limit still
        has to be kept: see :meth:`answer`.
        """
        self._native.set_silent(self._unit(device), True)

    def answer(self, device: str) -> None:
        """Let a device cut off with :meth:`silence` answer again."""
        self._native.set_silent(self._unit(device), False)

    def _unit(self, device: str) -> int:
        try:
            return self.units[device]
        except KeyError:
            raise ValueError(f"no device {device!r}: {', '.join(self.units)}") from None

    @property
    def feed_in_cap_kw(self) -> float | None:
        """The most the household may export, judged on every step from when it is set.

        Set it to the roof's cap (for a § 9 EEG cap, the share of the installed
        power) once the HEMS has had its chance to take over; ``None`` stops
        watching. A ``with House(...)`` block fails on exit if any step
        exported past it, so a test cannot forget to look.
        """
        return self._native.feed_in_cap

    @feed_in_cap_kw.setter
    def feed_in_cap_kw(self, kw: float | None) -> None:
        value = None if kw is None else _kw(kw, "feed_in_cap_kw")
        self._native.set_feed_in_cap(value)
        self._set_limit("feed-in", value, RESPONSE_S, None)

    def limit_import(
        self, kw: float | None, *, response: Seconds = RESPONSE_S, lasts: Seconds | None = None
    ) -> Limit | None:
        """Record a § 14a limit on grid import from now; ``None`` lifts it.

        A :class:`Steuerbox` given the household with :meth:`~Steuerbox.watch`
        records each limit the HEMS acknowledges here. The check runs when the household
        closes: import still above ``kw`` once ``response`` s have passed is
        a :class:`LostLimit`.
        """
        value = None if kw is None else self._bound(kw)
        until = None if lasts is None else _seconds(lasts, "lasts")
        return self._set_limit("§ 14a", value, _seconds(response, "response"), until)

    @property
    def limits(self) -> list[Limit]:
        """Every limit set on the household, oldest first."""
        return list(self._limits)

    def _set_limit(
        self, kind: str, kw: float | None, response: float, lasts: float | None
    ) -> Limit | None:
        now = self.now
        for i, held in enumerate(self._limits):
            if held.kind == kind and (held.lifted_at is None or held.lifted_at > now):
                self._limits[i] = Limit(held.kind, held.kw, held.set_at, held.response_s, now)
        if kw is None:
            return None
        lifted = None if lasts is None else now + timedelta(seconds=lasts)
        limit = Limit(kind, kw, now, response, lifted)  # type: ignore[arg-type]
        self._limits.append(limit)
        return limit

    # ── what happened ───────────────────────────────────────────────────────

    @property
    def breaches(self) -> list[Breach]:
        """Runs of steps that exported past :attr:`feed_in_cap_kw`, oldest first."""
        _, runs = self._native.breaches()
        return [
            Breach(_when(start), _when(end), worst / 1000, _when(at))
            for start, end, worst, at in runs
        ]

    @property
    def reading(self) -> Reading:
        """The latest reading."""
        return Reading._of(self._native.reading())

    def history(self, since: datetime | None = None) -> list[Reading]:
        """Readings, one per household second, oldest first (the last 24 h)."""
        raw = self._native.history(None if since is None else since.timestamp())
        return [Reading._of(r) for r in raw]

    @property
    def writes(self) -> list[Write]:
        """Every Modbus write the HEMS made (the last 10 000), oldest first."""
        return [Write._of(w) for w in self._native.writes()]

    # ── time ────────────────────────────────────────────────────────────────

    def wait(self, seconds: Seconds) -> House:
        """Let ``seconds`` of household time pass.

        On the wall clock this sleeps (``seconds / speed``); on the manual
        clock it moves the household on at once.
        """
        seconds = _seconds(seconds, "seconds")
        if self.clock == "manual":
            self._native.step(seconds)
        else:
            deadline = self._native.now + seconds
            while (left := deadline - self._native.now) > 0:
                time.sleep(min(left, 0.1))
        return self

    def wait_until(
        self,
        predicate: Callable[[Reading], bool],
        *,
        within: Seconds,
        what: str | None = None,
    ) -> Reading:
        """Wait until ``predicate(reading)`` holds; the reading that made it.

        Raises :class:`HemsError` with the readings and writes when it does not
        hold within ``within`` household seconds.
        """
        within = _seconds(within, "within")
        started = self.now
        deadline = self._native.now + within
        while True:
            reading = self.reading
            if predicate(reading):
                return reading
            if self._native.now >= deadline:
                break
            self.wait(min(1.0, deadline - self._native.now) if self.clock == "manual" else 0.1)
        label = what or getattr(predicate, "__name__", "the condition")
        raise HemsError(
            f"{label} did not hold within {within:g} s",
            self._evidence(self.history(started)),
        )

    # ── assertions ──────────────────────────────────────────────────────────

    def assert_import_at_most(
        self, kw: float, *, within: Seconds = 15.0, hold: Seconds = 0.0
    ) -> list[Reading]:
        """Grid import falls to ``kw`` or below within ``within`` s and stays there
        for ``hold`` s. Returns the readings judged.

        What bound an installation must keep, and how fast, depends on how its
        devices are connected; the test states it, the household measures.
        """
        bound = self._bound(kw)
        return self._holds(
            lambda r: r.grid_kw <= bound,
            within,
            hold,
            f"grid import ≤ {bound:.2f} kW",
            lambda r: r.grid_kw,
        )

    def assert_export_at_most(
        self, kw: float, *, within: Seconds = 15.0, hold: Seconds = 0.0
    ) -> list[Reading]:
        """Grid export falls to ``kw`` or below within ``within`` s and stays there
        for ``hold`` s. Returns the readings judged."""
        bound = self._bound(kw)
        return self._holds(
            lambda r: -r.grid_kw <= bound,
            within,
            hold,
            f"grid export ≤ {bound:.2f} kW",
            lambda r: -r.grid_kw,
        )

    def assert_feed_in_cap_held(self) -> None:
        """No step since :attr:`feed_in_cap_kw` was set exported past it.

        Every physics step counts, not only the recorded seconds, so a breach
        between two readings is still a breach.
        """
        steps, _ = self._native.breaches()
        if not steps:
            return
        runs = self.breaches
        worst = max(runs, key=lambda b: b.worst_kw)
        listed = "\n".join(f"    {b}" for b in runs[:10])
        more = f"\n    … and {len(runs) - 10} more" if len(runs) > 10 else ""
        around = self.history(worst.worst_at - timedelta(seconds=5))[:11]
        at = next((i for i, r in enumerate(around) if r.at >= worst.worst_at), None)
        raise HemsError(
            f"grid export went past the {self.feed_in_cap_kw:.2f} kW feed-in cap in "
            f"{steps} step(s), {len(runs)} run(s); worst {worst.worst_kw:.2f} kW",
            f"  runs:\n{listed}{more}\n{self._evidence(around, around=at)}",
        )

    def assert_limits_taken(self) -> None:
        """Every limit was taken within its response time and held while it lasted.

        A limit the HEMS acknowledged but no device followed is the failure
        this names: it raises :class:`LostLimit` with the limit, its value, when
        it was set, and the worst reading. A limit lifted before its response
        time ended is not judged.
        """
        now = self.now
        lost: list[tuple[Limit, Reading]] = []
        for limit in self._limits:
            start = limit.set_at + timedelta(seconds=limit.response_s)
            end = now if limit.lifted_at is None else min(limit.lifted_at, now)
            if end <= start:
                continue
            judged = [r for r in self.history(start) if r.at <= end]
            over = [r for r in judged if limit.measure(r) > limit.kw]
            if over:
                lost.append((limit, max(over, key=limit.measure)))
        if not lost:
            return
        lines = "\n".join(
            f"    {limit}: at worst {limit.measure(worst):.2f} kW at {worst.at:%H:%M:%S}"
            for limit, worst in lost
        )
        first, worst = lost[0]
        around = self.history(worst.at - timedelta(seconds=5))[:11]
        at = next((i for i, r in enumerate(around) if r.at >= worst.at), None)
        raise LostLimit(
            f"the {first} was not taken within {first.response_s:g} s: "
            f"{first.measure(worst):.2f} kW at {worst.at:%H:%M:%S}",
            f"  lost limits:\n{lines}\n{self._evidence(around, around=at)}",
            limits=tuple(limit for limit, _ in lost),
        )

    @staticmethod
    def _bound(kw: float) -> float:
        bound = _kw(kw, "kw")
        if bound < 0:
            raise ValueError(f"a bound on power is ≥ 0 kW, not {kw!r}")
        return bound

    def _holds(
        self,
        ok: Callable[[Reading], bool],
        within: Seconds,
        hold: Seconds,
        what: str,
        measure: Callable[[Reading], float],
    ) -> list[Reading]:
        within = _seconds(within, "within")
        hold = _seconds(hold, "hold")
        started = self.now
        try:
            met = self.wait_until(ok, within=within, what=what)
        except HemsError as failure:
            seen = self.history(started)
            worst = max(seen, key=measure) if seen else self.reading
            raise HemsError(
                f"{what} was not reached within {within:g} s (at worst {worst})",
                failure.evidence,
            ) from None
        if hold:
            self.wait(hold)
        judged = self.history(met.at)
        breach = next((i for i, r in enumerate(judged) if not ok(r)), None)
        if breach is not None:
            raise HemsError(
                f"{what} was reached at {met.at:%H:%M:%S} but broken during the "
                f"{hold:g} s it had to hold — first at {judged[breach]}",
                self._evidence(judged, around=breach),
            )
        return judged or [met]

    def _evidence(self, readings: list[Reading], around: int | None = None) -> str:
        return (
            f"  readings:\n{_report.readings(readings, around=around)}\n"
            f"  writes from the HEMS:\n{_report.writes(self.writes)}"
        )

    # ── lifecycle ───────────────────────────────────────────────────────────

    def close(self) -> None:
        """Stop serving. Safe to call twice."""
        if self._open:
            self._native.stop()
            self._open = False

    def __enter__(self) -> House:
        return self

    def __exit__(self, kind: type[BaseException] | None, *_: object) -> None:
        self.close()
        # A test already failing keeps its own error; otherwise a lost limit or
        # a breach is one.
        if kind is None:
            self.assert_limits_taken()
            self.assert_feed_in_cap_held()

    def __repr__(self) -> str:
        if not hasattr(self, "_native"):
            return "<House, not started>"
        state = "running" if self._open else "stopped"
        return f"<House {self.address} {self.clock} clock, {state}: {self.reading}>"
