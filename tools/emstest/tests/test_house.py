"""The household on the wire, read and commanded through its socket."""

from __future__ import annotations

import socket
import time
import tomllib
from decimal import Decimal
from pathlib import Path

import pytest

import emstest as et
from emstest import sunspec_offset as at

from conftest import charge, signed

ROOT = Path(__file__).resolve().parents[3]


def watts(word_high: int, word_low: int) -> int:
    value = (word_high << 16) | word_low
    return value - (1 << 32) if value & 0x8000_0000 else value


def test_the_version_is_the_workspaces():
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text())
    assert et.__version__ == workspace["workspace"]["package"]["version"]


def test_it_starts_at_once_on_a_free_loopback_port():
    started = time.monotonic()
    with et.House() as house:
        assert time.monotonic() - started < 1.0
        host, port = house.address.rsplit(":", 1)
        assert host == "127.0.0.1" and int(port) > 0
        assert house.units == {"inverter": 1, "meter": 2, "battery": 3}


def test_the_devices_publish_their_model_chains(modbus):
    with et.House() as house:
        client = modbus(house.address)
        assert list(client.models(1)) == [1, 103, 123, 701]
        assert list(client.models(2)) == [1, 203]
        assert list(client.models(3)) == [1, 802, 704, 701]


def test_the_meter_shows_what_crosses_the_connection(modbus):
    with et.House(clock="manual", battery_kwh=0, load_kw=2.0) as house:
        client = modbus(house.address)
        house.wait(3600)
        body = client.models(2)[203]
        assert signed(client.read(2, body + at(203, "W"), 1)[0]) == 2000
        high, low = client.read(2, body + at(203, "TotWhImp"), 2)
        assert (high << 16) | low == 2000
        assert house.reading.imported_kwh == Decimal("2")


def test_the_battery_stores_the_surplus_by_itself():
    with et.House(clock="manual", sun_kw=6, load_kw=1) as house:
        house.wait(600)
        r = house.reading
        assert r.battery_kw == pytest.approx(5.0, abs=0.01)
        assert abs(r.grid_kw) < 0.01
        assert r.soc > 0.5
        assert r.battery_setpoint_kw is None


def test_a_setpoint_is_obeyed_and_lapses_unless_renewed(modbus):
    with et.House(clock="manual", load_kw=0.5) as house:
        client = modbus(house.address)
        control = client.models(3)[704] + at(704, "WSetEna")
        assert client.write(3, control, charge(3.0)) == 0
        house.wait(10)
        r = house.reading
        assert r.battery_setpoint_kw == pytest.approx(3.0)
        assert r.battery_kw == pytest.approx(3.0, abs=0.01)
        assert r.grid_kw == pytest.approx(3.5, abs=0.01)
        house.wait(25)
        assert house.reading.battery_setpoint_kw is None, "model 704 reverts after 30 s"
        write = house.writes[-1]
        assert (
            write.ok
            and write.device == "battery"
            and (write.model, write.offset) == (704, at(704, "WSetEna"))
        )


def test_a_ceiling_holds_the_roof_down(modbus):
    with et.House(clock="manual", sun_kw=8, battery_kwh=0) as house:
        client = modbus(house.address)
        limit = client.models(1)[123] + at(123, "WMaxLimPct")
        assert client.write(1, limit, [50, 0, 0, 0, 1]) == 0
        house.wait(30)
        assert house.reading.pv_kw == pytest.approx(4.0, abs=0.01)
        assert house.reading.curtailment == 0.5


def test_a_write_a_device_refuses_is_answered_and_recorded(modbus):
    with et.House() as house:
        client = modbus(house.address)
        assert client.write(2, 40_010, [1]) == 0x02, "illegal data address"
        limit = client.models(1)[123] + at(123, "WMaxLimPct")
        assert client.write(1, limit, [140]) == 0x03, "illegal data value"
        assert client.write(9, 40_000, [1]) == 0x0B, "no device behind unit 9"
        assert [w.ok for w in house.writes] == [False, False, False]
        assert "illegal data address" in str(house.writes[0])


def test_a_household_without_a_battery_has_no_unit_3(modbus):
    with et.House(battery_kwh=0) as house:
        assert "battery" not in house.units
        assert modbus(house.address).read(3, 40_000, 2) == 0x0B


def test_a_manual_day_runs_in_seconds():
    with et.House(clock="manual", sun_kw=3) as house:
        started = time.monotonic()
        house.wait(86_400)
        assert time.monotonic() - started < 10
        assert len(house.history()) == 86_400


def test_a_wall_clock_moves_by_itself():
    with et.House(speed=60) as house:
        before = house.now
        time.sleep(0.5)
        assert (house.now - before).total_seconds() >= 20


@pytest.mark.parametrize(
    "kwargs",
    [
        {"pv_kw": 0},
        {"soc": 1.5},
        {"load_kw": float("nan")},
        {"sun_kw": -1},
        {"clock": "sundial"},
        {"clock": "manual", "speed": 2},
        {"port": 70_000},
        {"load_kw": "2"},
    ],
)
def test_a_household_no_one_has_is_refused(kwargs):
    with pytest.raises(ValueError):
        et.House(**kwargs)


def test_the_scenario_refuses_nonsense():
    with et.House() as house, pytest.raises(ValueError, match="finite"):
        house.load_kw = float("inf")


def test_SR_001_other_machines_need_an_explicit_opt_in():
    with socket.socket() as probe:
        probe.bind(("0.0.0.0", 0))
        port = probe.getsockname()[1]
    with pytest.raises(ValueError, match="exposed=True"):
        et.House(host="0.0.0.0", port=port)
    with socket.socket() as probe:
        probe.bind(("0.0.0.0", port))  # nothing was left listening there
    with et.House(host="0.0.0.0", exposed=True) as house:
        assert house.address.startswith("0.0.0.0:")


def test_a_taken_port_says_so():
    with et.House() as first, pytest.raises(OSError, match="taken"):
        et.House(port=first.port)


def test_SR_004_a_broken_connection_does_not_take_the_others_down(modbus):
    with et.House() as house:
        host, port = house.address.rsplit(":", 1)
        with (
            socket.create_connection((host, int(port))) as garbage,
            socket.create_connection((host, int(port))) as stalled,
        ):
            garbage.sendall(b"\x00\x01\x00\x00\xff\xff\x01" + b"\xaa" * 300)
            stalled.sendall(b"\x00\x02\x00\x00\x00\x06")  # half a header, never finished
            assert modbus(house.address).read(2, 40_000, 2) == [0x5375, 0x6E53]


def test_SR_004_connections_beyond_the_cap_are_closed(modbus):
    with et.House() as house:
        host, port = house.address.rsplit(":", 1)
        held = [modbus(house.address) for _ in range(16)]
        assert held[0].read(2, 40_000, 2) == [0x5375, 0x6E53]
        with socket.create_connection((host, int(port)), timeout=2) as extra:
            extra.sendall(b"\x00\x01\x00\x00\x00\x06\x02\x03\x9c\x40\x00\x02")
            try:
                answer = extra.recv(64)
            except ConnectionResetError:
                answer = b""  # dropped with the request unread: refused all the same
            assert answer == b"", "closed rather than served"
        assert held[-1].read(2, 40_000, 2) == [0x5375, 0x6E53]


def test_the_offset_lookup_names_what_it_cannot_find():
    assert at(203, "W") >= 0
    with pytest.raises(ValueError, match="no point"):
        at(203, "Wats")


def test_a_silent_device_answers_nobody_and_the_household_runs_on(modbus):
    with et.House(clock="manual", sun_kw=5, load_kw=1) as house:
        client = modbus(house.address)
        house.silence("meter")
        assert client.read(house.units["meter"], 40_000, 2) == 0x0B
        assert client.read(house.units["inverter"], 40_000, 2) == [0x5375, 0x6E53]
        house.wait(5)
        assert house.reading.load_kw == 1
        house.answer("meter")
        assert client.read(house.units["meter"], 40_000, 2) == [0x5375, 0x6E53]
        with pytest.raises(ValueError, match="no device 'wallbox'"):
            house.silence("wallbox")
