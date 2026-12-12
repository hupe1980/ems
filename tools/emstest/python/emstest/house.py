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
from .errors import HemsError

__all__ = ["DEVICES", "House", "Reading", "Write"]

#: Which device answers on which Modbus unit (as in ``hemsd house``).
DEVICES: dict[str, int] = {
    "inverter": _native.UNIT_INVERTER,
    "meter": _native.UNIT_METER,
    "battery": _native.UNIT_BATTERY,
}
_NAMES = {unit: name for name, unit in DEVICES.items()}

Seconds = float | int | timedelta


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

    # ── what happened ───────────────────────────────────────────────────────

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

    def __exit__(self, *_: object) -> None:
        self.close()

    def __repr__(self) -> str:
        if not hasattr(self, "_native"):
            return "<House, not started>"
        state = "running" if self._open else "stopped"
        return f"<House {self.address} {self.clock} clock, {state}: {self.reading}>"
