"""The box against an independent Controllable System, over SHIP with TLS."""

from __future__ import annotations

import os
import stat
import time

import pytest

import emstest as et
from emstest._native import ControllableSystem


@pytest.fixture
def hems():
    """A Controllable System that refuses active limits below 3 kW."""
    peer = ControllableSystem(refuse_below_kw=3.0)
    yield peer
    peer.stop()


def test_a_limit_is_acknowledged(hems):
    with et.Steuerbox(trust=hems.ski) as box:
        box.connect(hems.address)
        ack = box.limit(4.2, duration=3600)
        assert ack == et.Acknowledgement(True, 4.2, 3600.0, ack.after_s)
        assert ack.after_s < 5
        assert hems.seen()[1] == (True, 4200.0)


def test_a_box_that_also_serves_feed_in_limits_a_hems_without_it(hems):
    with et.Steuerbox(trust=hems.ski, feed_in=True) as box:
        box.connect(hems.address)
        assert box.limit(4.2, duration=3600).kw == 4.2
        assert any("no Controllable System for LPP" in e.detail for e in box.events)


def test_a_refusal_is_reported_with_its_error_number(hems):
    with et.Steuerbox(trust=hems.ski) as box:
        box.connect(hems.address)
        with pytest.raises(et.LimitRefused) as refused:
            box.limit(2.0)
        assert refused.value.error == 7
        assert "a limit of 2 kW" in str(refused.value) and "command rejected" in str(refused.value)
        assert "limit-refused" in str(refused.value), "the evidence is attached"


def test_SR_005_nobody_listening_fails_in_time():
    with et.Steuerbox(accept_first=True) as box:
        listener = __import__("socket").socket()
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
        listener.close()
        started = time.monotonic()
        with pytest.raises(et.NotConnected, match="no SHIP session") as failure:
            box.connect(f"127.0.0.1:{port}", timeout=2)
        assert isinstance(failure.value, AssertionError)
        assert f"127.0.0.1:{port}" in str(failure.value), "names where it dialled"
        assert time.monotonic() - started < 4


def test_SR_002_a_hems_with_another_ski_gets_no_limit(hems):
    stranger = ControllableSystem()
    try:
        with et.Steuerbox(trust=stranger.ski) as box:
            with pytest.raises(et.NotConnected) as failure:
                box.connect(hems.address, timeout=5)
            assert hems.seen()[1] is None
            assert stranger.ski in str(failure.value), "the SKI the box trusts"
            assert hems.ski in str(failure.value), "the SKI the HEMS presented"
    finally:
        stranger.stop()


def test_SR_002_the_first_peer_is_only_taken_on_loopback():
    with et.Steuerbox(accept_first=True) as box, pytest.raises(ValueError, match="loopback"):
        box.listen(host="0.0.0.0", exposed=True)


def test_the_hems_can_dial_the_box():
    peer = ControllableSystem()
    try:
        with et.Steuerbox(accept_first=True) as box:
            peer.dial(box.listen())
            box.wait_ready(timeout=20)
            assert box.limit(4.2).active
            assert box.peer == peer.ski
    finally:
        peer.stop()


def test_failsafe_values_are_answered(hems):
    with et.Steuerbox(trust=hems.ski) as box:
        box.connect(hems.address)
        # The peer starts at 4.2 kW for 2 h; 5 kW is a value it does not hold.
        # The box writes the limit it holds first (§2.11), then the values.
        box.failsafe(5.0, duration=7200)
        box.failsafe(5.0, duration=7200)  # held already: not written again
        with pytest.raises(ValueError, match="once every 5 minutes"):
            box.failsafe(3.0, duration=7200)
        with pytest.raises(ValueError, match="2 and 24 hours"):
            box.failsafe(4.2, duration=60)


def test_silence_drops_the_connection(hems):
    box = et.Steuerbox(trust=hems.ski)
    box.connect(hems.address)
    box.silence()
    deadline = time.monotonic() + 5
    while hems.seen()[0] and time.monotonic() < deadline:
        time.sleep(0.05)
    assert not hems.seen()[0]


def test_a_second_write_inside_lpcs_interval_is_explained(hems):
    with et.Steuerbox(trust=hems.ski) as box:
        box.connect(hems.address)
        box.limit(4.2)
        assert box.next_write_in() == 0
        with pytest.raises(ValueError, match="once every 5 minutes"):
            box.clear()
        assert box.next_write_in() > 250


def test_SR_003_a_kept_identity_keeps_its_ski_and_its_secret(tmp_path):
    path = tmp_path / "box.pem"
    first = et.Steuerbox(accept_first=True, identity=path)
    second = et.Steuerbox(accept_first=True, identity=path)
    assert first.ski == second.ski
    if os.name == "posix":
        assert stat.S_IMODE(path.stat().st_mode) == 0o600
    assert "PRIVATE" not in repr(first)
    first.close()
    second.close()


@pytest.mark.skipif(os.name != "posix", reason="file modes are POSIX")
def test_SR_003_a_key_others_can_read_is_refused(tmp_path):
    path = tmp_path / "box.pem"
    et.Steuerbox(accept_first=True, identity=path).close()
    path.chmod(0o644)
    with pytest.raises(ValueError, match="chmod 600") as refused:
        et.Steuerbox(accept_first=True, identity=path)
    assert str(path) in str(refused.value)


@pytest.mark.parametrize(
    "kwargs, match",
    [
        ({}, "whom to trust"),
        ({"trust": "nope"}, "not a SKI"),
        ({"trust": "00" * 20, "accept_first": True}, "contradict"),
    ],
)
def test_a_box_without_a_trust_decision_is_refused(kwargs, match):
    with pytest.raises(ValueError, match=match):
        et.Steuerbox(**kwargs)


def test_a_limit_must_be_a_power(hems):
    with et.Steuerbox(trust=hems.ski) as box:
        for bad in (-1, float("nan"), "4.2"):
            with pytest.raises(ValueError):
                box.limit(bad)
