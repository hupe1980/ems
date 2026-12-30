#!/usr/bin/env python3
"""Schedule the same household days with ems and with FlexMeasures.

`hemsd benchmark` replays a scenario and writes ems's quarter-hour dispatch. This
script gives FlexMeasures' own `StorageScheduler` the same house, prices, load,
PV, limits, re-planning interval and 24-hour horizon, carries its state of charge
from plan to plan, and settles both dispatches with one evaluator.

    uv venv --python 3.12 .venv
    uv pip install --python .venv/bin/python flexmeasures==1.2.2 \\
        highspy==1.16.1 fakeredis 'testcontainers[postgres]'
    .venv/bin/python compare.py --hemsd ../../target/release/hemsd

FlexMeasures needs a PostgreSQL. The script starts a throwaway one in a container
and removes it.
"""

from __future__ import annotations

import argparse
import contextlib
import csv
import json
import logging
import os
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
FIXTURE = REPO / "services/hemsd/tests/fixtures/benchmark"
SLOT = timedelta(minutes=15)
PER_DAY = 96
HORIZON = 96
# Power below this is rounding, not a breach.
TOLERANCE_KW = 0.002


@dataclass
class House:
    """The scenario, as `hemsd benchmark` reads it."""

    capacity: float
    charge_kw: float
    discharge_kw: float
    charge_eff: float
    discharge_eff: float
    soc_min: float
    soc_max: float
    soc_start: float
    feed_in_kw: float | None

    @classmethod
    def read(cls, path: Path, feed_in_kw: float | None) -> House:
        ess = json.loads(path.read_text())["ess"]
        return cls(
            ess["capacity"],
            ess["max_charge_power"],
            ess["max_discharge_power"],
            ess["charge_efficiency"],
            ess["discharge_efficiency"],
            ess["min_soc"],
            ess["max_soc"],
            ess["initial_soc"],
            feed_in_kw,
        )


@dataclass
class Series:
    """What both schedulers are told, one value per quarter hour."""

    at: list[datetime]
    load: list[float]
    pv: list[float]
    buy: list[float]
    sell: list[float]


@dataclass
class Dispatch:
    """What one of them did: kW, charging positive, and the state after."""

    battery: list[float]
    pv: list[float]
    soc: list[float]


def read_dispatch(path: Path) -> tuple[list[datetime], list[dict[str, float]]]:
    with path.open() as f:
        rows = list(csv.DictReader(f))
    at = [datetime.fromisoformat(r.pop("report_time")).replace(tzinfo=UTC) for r in rows]
    return at, [{k: float(v) for k, v in r.items()} for r in rows]


def run_ems(
    hemsd: Path, days: int, house: House, feed_in_kw: float | None
) -> tuple[Series, dict[str, Dispatch]]:
    """ems's dispatch as a box and with foresight, and the series it read."""
    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp) / "ems.csv"
        command = [
            str(hemsd), "benchmark", "--perfect-foresight", "--json",
            "--days", str(days), "--dispatch", str(out),
        ]  # fmt: skip
        for name in ("scenario.json", "load.csv", "pv.csv", "prices.csv"):
            command += [f"--{Path(name).stem}", str(FIXTURE / name)]
        # The PV that was there to use is read from a run nothing limits.
        subprocess.run(command, check=True, capture_output=True)
        at, free = read_dispatch(out)
        if feed_in_kw is not None:
            subprocess.run(
                [*command, "--feed-in-limit", str(feed_in_kw)], check=True, capture_output=True
            )
        runs = {
            "ems": read_dispatch(out)[1],
            "ems, foresight": read_dispatch(out.with_suffix(".bound.csv"))[1],
        }
    pv = [r["pv_kw"] for r in free]
    load = [r["grid_import_kw"] - r["grid_export_kw"] + r["pv_kw"] - r["battery_kw"] for r in free]
    price = {}
    with (FIXTURE / "prices.csv").open() as f:
        for r in csv.DictReader(f):
            price[datetime.fromisoformat(r["report_time"]).replace(tzinfo=UTC)] = (
                float(r["Agile Import price (pence/kWh)"]) / 100,
                float(r["Agile Export price (pence/kWh)"]) / 100,
            )
    half_hour = [price[t - timedelta(minutes=t.minute % 30)] for t in at]
    series = Series(at, load, pv, [p[0] for p in half_hour], [p[1] for p in half_hour])
    return series, {
        name: Dispatch(
            [r["battery_kw"] for r in rows], [r["pv_kw"] for r in rows], [r["soc"] for r in rows]
        )
        for name, rows in runs.items()
    }


def run_flexmeasures(series: Series, house: House, slots: int, every: int) -> Dispatch:
    """The same span through FlexMeasures' storage scheduler."""
    from testcontainers.community.postgres import PostgresContainer

    # FlexMeasures writes a log file into the directory it runs in.
    with (
        tempfile.TemporaryDirectory() as tmp,
        contextlib.chdir(tmp),
        PostgresContainer("postgres:18-alpine", driver="psycopg2") as postgres,
    ):
        # FlexMeasures reads its test configuration from this variable alone, so
        # nothing in the home directory changes the run.
        os.environ["SQLALCHEMY_TEST_DATABASE_URI"] = postgres.get_connection_url()
        from flexmeasures.app import create

        app = create(env="testing")
        app.logger.setLevel(logging.ERROR)
        with app.app_context():
            return _roll(series, house, slots, every)


def _roll(series: Series, house: House, slots: int, every: int) -> Dispatch:
    import pandas as pd
    import timely_beliefs as tb
    from flexmeasures.data import db
    from flexmeasures.data.models.data_sources import DataSource
    from flexmeasures.data.models.generic_assets import GenericAsset, GenericAssetType
    from flexmeasures.data.models.planning.storage import StorageScheduler
    from flexmeasures.data.models.time_series import Sensor, TimedBelief
    from flexmeasures.data.models.user import Account
    from sqlalchemy import text

    for extension in ("cube", "earthdistance"):
        db.session.execute(text(f"CREATE EXTENSION IF NOT EXISTS {extension}"))
    db.session.commit()
    db.create_all()

    kind = GenericAssetType(name="building")
    home = GenericAsset(name="home", generic_asset_type=kind, owner=Account(name="home"))
    source = DataSource(name="hemsd benchmark", type="demo script")
    db.session.add_all([home, source])

    def sensor(name: str, unit: str, values: list[float] | None) -> Sensor:
        made = Sensor(
            name=name, unit=unit, event_resolution=SLOT, generic_asset=home, timezone="UTC"
        )
        db.session.add(made)
        db.session.flush()
        if values is not None:
            events = pd.Series(
                values, index=pd.DatetimeIndex(series.at, name="event_start"), name="event_value"
            )
            beliefs = tb.BeliefsDataFrame(
                events, sensor=made, source=source, belief_time=series.at[0] - timedelta(days=1)
            )
            TimedBelief.add(beliefs)
        return made

    buy = sensor("buy", "EUR/kWh", series.buy)
    sell = sensor("sell", "EUR/kWh", series.sell)
    load = sensor("load", "kW", series.load)
    roof = sensor("roof", "kW", series.pv)
    battery = sensor("battery", "kW", None)
    pv = sensor("pv", "kW", None)
    db.session.commit()

    context = {
        "consumption-price": {"sensor": buy.id},
        "production-price": {"sensor": sell.id},
        "site-power-capacity": "100 kW",
        "inflexible-consumption": [{"sensor": load.id}],
    }
    if house.feed_in_kw is not None:
        context["site-production-capacity"] = f"{house.feed_in_kw} kW"

    done = Dispatch([], [], [])
    energy = house.soc_start * house.capacity
    for first in range(0, slots, every):
        start = series.at[first]
        model = [
            {
                "sensor": battery.id,
                "soc-at-start": f"{energy} kWh",
                "soc-min": f"{house.soc_min * house.capacity} kWh",
                "soc-max": f"{house.soc_max * house.capacity} kWh",
                "power-capacity": f"{max(house.charge_kw, house.discharge_kw)} kW",
                "consumption-capacity": f"{house.charge_kw} kW",
                "production-capacity": f"{house.discharge_kw} kW",
                "charging-efficiency": f"{house.charge_eff * 100} %",
                "discharging-efficiency": f"{house.discharge_eff * 100} %",
            },
            {
                # The roof can be held back, as ems holds it back.
                "sensor": pv.id,
                "power-capacity": "100 kW",
                "consumption-capacity": "0 kW",
                "production-capacity": {"sensor": roof.id},
            },
        ]
        result = StorageScheduler(
            asset_or_sensor=home,
            start=start,
            end=start + HORIZON * SLOT,
            resolution=SLOT,
            belief_time=start,
            flex_model=model,
            flex_context=context,
            return_multiple=True,
        ).compute()
        plan = {
            r["sensor"].id: r["data"] * (1000 if r.get("unit") == "MW" else 1)
            for r in result
            if r["name"] == "storage_schedule"
        }
        for i in range(first, min(first + every, slots)):
            charge = float(plan[battery.id].loc[series.at[i]])
            energy += charge / 4 * (house.charge_eff if charge > 0 else 1 / house.discharge_eff)
            done.battery.append(charge)
            done.pv.append(-float(plan[pv.id].loc[series.at[i]]))
            done.soc.append(energy / house.capacity)
    return done


def settle(series: Series, house: House, run: Dispatch, day: int) -> dict[str, float | int]:
    """One day of one dispatch, by the same arithmetic for every scheduler."""
    window = range(day * PER_DAY, (day + 1) * PER_DAY)
    grid = {i: series.load[i] - run.pv[i] + run.battery[i] for i in window}
    cost = sum(g / 4 * (series.buy[i] if g > 0 else series.sell[i]) for i, g in grid.items())
    limit = float("inf") if house.feed_in_kw is None else house.feed_in_kw
    breaches = sum(
        -grid[i] > limit + TOLERANCE_KW
        or run.battery[i] > house.charge_kw + TOLERANCE_KW
        or -run.battery[i] > house.discharge_kw + TOLERANCE_KW
        or not house.soc_min - 1e-3 <= run.soc[i] <= house.soc_max + 1e-3
        for i in window
    )
    return {
        "cost": round(cost, 3),
        "breaches": breaches,
        "import_kwh": round(sum(max(g, 0) for g in grid.values()) / 4, 2),
        "export_kwh": round(sum(max(-g, 0) for g in grid.values()) / 4, 2),
        "peak_feed_in_kw": round(max(-g for g in grid.values()), 2),
        "curtailed_kwh": round(sum(series.pv[i] - run.pv[i] for i in window) / 4, 2),
        "charged_kwh": round(sum(max(run.battery[i], 0) for i in window) / 4, 2),
        "closing_soc": round(run.soc[window[-1]], 3),
    }


def main() -> None:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--hemsd", type=Path, required=True, help="a built hemsd")
    parser.add_argument("--days", type=int, default=3)
    parser.add_argument("--feed-in-limit", type=float, help="kW at the connection point")
    parser.add_argument(
        "--dispatch",
        type=lambda p: Path(p).resolve(),
        help="write every quarter hour of every run here",
    )
    args = parser.parse_args()

    house = House.read(FIXTURE / "scenario.json", args.feed_in_limit)
    # One day more than is compared, so every plan has its full horizon.
    series, runs = run_ems(args.hemsd, args.days + 1, house, args.feed_in_limit)
    # FlexMeasures logs to stdout, which is the report's.
    with contextlib.redirect_stdout(sys.stderr):
        runs["FlexMeasures, foresight"] = run_flexmeasures(series, house, args.days * PER_DAY, 4)

    print(json.dumps(
        [
            {
                "day": series.at[d * PER_DAY].date().isoformat(),
                "scheduler": name,
                **settle(series, house, run, d),
            }
            for d in range(args.days)
            for name, run in runs.items()
        ],
        indent=1,
    ))  # fmt: skip
    if args.dispatch:
        with args.dispatch.open("w", newline="") as f:
            out = csv.writer(f)
            out.writerow(
                [
                    "at",
                    "load",
                    "pv",
                    "buy",
                    "sell",
                    *(f"{n}: {c}" for n in runs for c in ("battery", "soc")),
                ]
            )
            for i in range(args.days * PER_DAY):
                shared = [
                    series.at[i].isoformat(),
                    series.load[i],
                    series.pv[i],
                    series.buy[i],
                    series.sell[i],
                ]
                out.writerow(
                    [*shared, *(v for r in runs.values() for v in (r.battery[i], r.soc[i]))]
                )


if __name__ == "__main__":
    main()
