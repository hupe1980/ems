"""The assertions judge the household, and say why when it fails."""

from __future__ import annotations

import pytest

import emstest as et
from emstest import sunspec_offset as at

from conftest import charge


def discharge(house: et.House, modbus, kw: float) -> None:
    """Request ``kw`` of discharge, as a HEMS does through model 704."""
    client = modbus(house.address)
    control = client.models(3)[704] + at(704, "WSetEna")
    assert client.write(3, control, charge(-kw)) == 0


def test_a_bound_met_in_time_returns_the_readings_judged(modbus):
    with et.House(clock="manual", load_kw=6, battery_kw=2, soc=0.9) as house:
        house.wait(2)
        assert house.reading.grid_kw == pytest.approx(4.0, abs=0.01), "2 kW covered by itself"
        discharge(house, modbus, 2)  # the HEMS's request: what the battery does anyway
        judged = house.assert_import_at_most(4.2, within=5, hold=10)
        assert all(r.grid_kw <= 4.2 for r in judged)
        assert (judged[-1].at - judged[0].at).total_seconds() >= 10


def test_a_bound_never_reached_fails_with_the_evidence():
    with et.House(clock="manual", load_kw=6, battery_kwh=0) as house:
        with pytest.raises(et.HemsError) as failed:
            house.assert_import_at_most(4.2, within=5)
        error = failed.value
        assert isinstance(error, AssertionError), "a failing HEMS fails the test, not errors it"
        assert "grid import ≤ 4.20 kW was not reached within 5 s" in error.message
        assert "at worst" in error.message
        assert "readings:" in error.evidence and "writes from the HEMS:" in error.evidence
        assert error.message in str(error) and error.evidence in str(error)


def test_a_bound_broken_while_it_must_hold_names_the_first_breach():
    # 0.2 kWh at 5 kW: the battery runs dry within the three minutes.
    with et.House(clock="manual", load_kw=6, battery_kwh=1, soc=0.2) as house:
        with pytest.raises(et.HemsError, match="broken during the 180 s it had to hold — first at"):
            house.assert_import_at_most(4.2, within=5, hold=180)


def test_export_is_bounded_the_same_way():
    with et.House(clock="manual", sun_kw=8, load_kw=0.5, battery_kwh=0) as house:
        house.wait(10)  # the inverter ramps up
        with pytest.raises(et.HemsError, match=r"grid export ≤ 3\.00 kW"):
            house.assert_export_at_most(3, within=3)
        house.sun_kw = 2
        house.assert_export_at_most(3, within=3, hold=3)


@pytest.mark.parametrize(
    ("call", "match"),
    [
        (lambda h: h.assert_import_at_most(-1), "≥ 0 kW"),
        (lambda h: h.assert_import_at_most(float("nan")), "kw"),
        (lambda h: h.assert_import_at_most(4.2, within=-1), "within"),
        (lambda h: h.assert_export_at_most(4.2, hold="ten"), "hold"),
        (lambda h: h.wait(-5), "seconds"),
    ],
)
def test_a_wrong_test_is_a_value_error_not_a_failing_hems(call, match):
    with et.House(clock="manual") as house:
        with pytest.raises(ValueError, match=match):
            call(house)


def test_wait_until_names_the_condition_that_did_not_hold():
    with et.House(clock="manual", load_kw=1) as house:

        def battery_full(r: et.Reading) -> bool:
            return r.soc >= 1.0

        with pytest.raises(et.HemsError, match="battery_full did not hold within 2 s"):
            house.wait_until(battery_full, within=2)
        assert house.wait_until(lambda r: r.load_kw > 0, within=1).load_kw == pytest.approx(1)
