"""emstest against ems's own HEMS: ``hemsd`` reads the household, obeys its
roof's statutory ceiling and answers the Steuerbox.

Runs where ``EMSTEST_HEMSD`` names a ``hemsd`` binary (``just emstest-ems``
builds one); skipped otherwise. Needs port 1502 free, the only Modbus ports
``hemsd device read`` accepts besides 502.
"""

from __future__ import annotations

import os
import socket
import subprocess
import threading
import time
from pathlib import Path

import pytest

import emstest as et

HEMSD = os.environ.get("EMSTEST_HEMSD")
pytestmark = pytest.mark.skipif(not HEMSD, reason="set EMSTEST_HEMSD to a hemsd binary")

# A household as `hemsd house` describes one: an 8 kW inverter behind a 9.8 kWp
# roof commissioned in 2025, so § 9 EEG caps its feed-in at 60 % (5.88 kW).
SITE = """
[site]
latitude = 52.52
longitude = 13.4
altitude_m = 34.0
pv_ac_kw = 8.0
pv_planes = [{ kwp = 9.8, tilt_deg = 35.0, azimuth_deg = 180.0 }]
battery_kwh = 10.0
battery_kw = 5.0
reserve_soc = 0.1
battery_wear_eur_per_kwh = 0.08
fuse_a = 35.0
heat_pump_kw = 0.0
dhw_litres = 0.0
evse_max_a = 0.0
evse_bidirectional = false
evse_switchable = false
dishwasher_kw_steps = []

[site.para9]
imsys_control_device = false
imsys_since = "2024-06-01"
legacy_70_percent = false
steckersolargeraet = false
"""
DECLARED = """
[site.declared.{asset}]
commissioned = "2025-03-01"
legacy_status = "none"
switched_voluntarily = false
"""
FEED_IN_CAP_KW = 5.88


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def configuration(house: et.House, ship: int, box_ski: str) -> str:
    def device(asset: str, unit: int, extra: str = "") -> str:
        return (
            f'\n[[drivers]]\nkind = "sunspec"\nasset = "{asset}"\n'
            f'address = "{house.address}"\nunit = {unit}\n{extra}'
        )

    declared = "".join(
        DECLARED.format(asset=a) for a in ("pv", "battery", "haushalt", "netzanschluss-zaehler")
    )
    return (
        f'[service]\nlisten = "127.0.0.1:{free_port()}"\n{SITE}{declared}'
        + device("pv", house.units["inverter"], "rating_kw = 8\n")
        + device("netzanschluss-zaehler", house.units["meter"], "listens_only = true\n")
        + device("battery", house.units["battery"])
        + f'\n[ship]\nlisten = "127.0.0.1:{ship}"\ntrust = ["{box_ski}"]\nannounce = false\n'
        + '\n[[drivers]]\nkind = "eebus-lpc"\nasset = "netzanschluss"\n'
    )


@pytest.fixture
def hemsd(tmp_path: Path):
    """Start hemsd on a household; yields (house, box, ship address)."""
    with socket.socket() as probe:
        if probe.connect_ex(("127.0.0.1", 1502)) == 0:
            pytest.skip("port 1502 is taken")
    house = et.House(port=1502, sun_kw=8, load_kw=0.5, soc=1.0)
    # hemsd without a store makes a new SKI each start: trust the first peer.
    box = et.Steuerbox(identity=tmp_path / "box.pem", accept_first=True)
    ship = free_port()
    config = tmp_path / "hemsd.toml"
    config.write_text(configuration(house, ship, box.ski))
    log = (tmp_path / "hemsd.log").open("w")
    process = subprocess.Popen(
        [HEMSD, "run", "--config", str(config)], cwd=tmp_path, stdout=log, stderr=subprocess.STDOUT
    )
    try:
        yield house, box, f"127.0.0.1:{ship}"
    finally:
        process.terminate()
        process.wait(20)
        box.close()
        house.close()
        log.close()
        if process.returncode not in (0, -15):
            print((tmp_path / "hemsd.log").read_text()[-4000:])


@pytest.mark.parametrize(
    ("device", "says"), [("inverter", "pv"), ("meter", "meter"), ("battery", "battery")]
)
def test_hemsd_recognises_each_device(device, says):
    with socket.socket() as probe:
        if probe.connect_ex(("127.0.0.1", 1502)) == 0:
            pytest.skip("port 1502 is taken")
    with et.House(port=1502, sun_kw=3) as house:
        run = subprocess.run(
            [
                HEMSD,
                "device",
                "read",
                "127.0.0.1",
                "--port",
                "1502",
                "--unit",
                str(house.units[device]),
            ],
            capture_output=True,
            text=True,
            timeout=30,
        )
    assert run.returncode == 0, run.stderr
    assert "SunSpec" in run.stdout and run.stdout.splitlines()[3].startswith(says)


def test_hemsd_holds_the_roofs_statutory_feed_in_cap(hemsd):
    house, _, _ = hemsd
    house.wait(10)  # the roof ramps up first; a bound met before that says nothing
    house.assert_export_at_most(FEED_IN_CAP_KW, within=60, hold=20)
    assert any(w.device == "inverter" and w.model == 123 and w.ok for w in house.writes)
    # From here every step counts: cloud edges and a kettle, and the cap holds
    # through each, not only once the HEMS has caught up.
    house.feed_in_cap_kw = FEED_IN_CAP_KW
    for sun, load in ((3, 0.5), (8, 0.5), (8, 2.5), (8, 0.3), (5, 0.3), (8, 0.5)):
        house.sun_kw, house.load_kw = sun, load
        house.wait(15)
    house.assert_feed_in_cap_held()


def test_hemsd_keeps_the_cap_while_the_grid_meter_is_silent(hemsd):
    house, _, _ = hemsd
    house.wait(10)
    house.assert_export_at_most(FEED_IN_CAP_KW, within=60, hold=5)
    house.silence("meter")
    house.wait(60)  # past the age at which a reading still counts
    house.feed_in_cap_kw = FEED_IN_CAP_KW
    for sun in (3, 8, 5, 8):
        house.sun_kw = sun
        house.wait(15)
    house.assert_feed_in_cap_held()


def test_hemsd_acknowledges_a_limit_and_the_failsafe_values(hemsd):
    house, box, ship = hemsd
    box.watch(house).connect(ship, timeout=30)
    ack = box.limit(4.2)
    assert ack.active and ack.kw == pytest.approx(4.2)
    box.failsafe(4.2, duration=7200)
    # Acknowledged is not taken: the meter has to agree.
    house.wait(20)
    house.assert_limits_taken()


def test_a_box_nobody_approved_keeps_neither_the_steuerbox_nor_a_shutdown_waiting(hemsd):
    """A device of the neighbour's, or a mistyped SKI: it may wait for minutes."""
    _, box, ship = hemsd
    refused = []

    def wait_for_approval(stranger: et.Steuerbox) -> None:
        try:
            stranger.connect(ship, timeout=60)
        except et.NotConnected as error:
            refused.append(error)

    with et.Steuerbox(accept_first=True) as first, et.Steuerbox(accept_first=True) as late:
        waiting = [threading.Thread(target=wait_for_approval, args=(s,)) for s in (first, late)]
        # hemsd listens a moment after it starts, so the box's own connect says when.
        waiting[0].start()
        time.sleep(5)
        started = time.monotonic()
        box.connect(ship, timeout=30)
        assert box.limit(4.2).active
        assert time.monotonic() - started < 10
        box.close()
        # The place is free again, and the next stranger takes nothing but a wait.
        waiting[1].start()
        time.sleep(5)
    for thread in waiting:
        thread.join(90)
    assert len(refused) == 2, "neither was let in"
