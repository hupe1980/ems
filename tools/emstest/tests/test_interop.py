"""The interop suite against each peer in its container.

Runs with ``EMSTEST_PEERS=evcc,jeebus`` and a container runtime; a peer not
named is skipped. evcc takes about four minutes: the silent-box step waits out
its two-minute heartbeat timeout. Each test checks the container is gone after.
"""

from __future__ import annotations

import stat
import time

import pytest

from emstest import interop
from emstest.peers import EVCC_IMAGE, Image


def test_evcc_goes_through_every_step(evcc):
    # evcc's key lives in a directory only the test's user can read.
    directory = evcc._dir
    assert stat.S_IMODE(directory.stat().st_mode) == 0o700
    bindings = evcc.bindings()
    assert bindings["mode"] != "host"
    assert all(
        b["HostIp"] == "127.0.0.1" for published in bindings["ports"].values() for b in published
    )
    record = interop.run(evcc, evcc.house)
    print(record.markdown())
    assert [r.step for r in record.results] == list(interop.STEPS)
    assert record.passed, record.markdown()
    container = evcc._container._running.get_wrapped_container().id
    evcc.close()  # the fixture's close after this is a no-op
    assert not directory.exists()
    assert _gone(container)


@pytest.mark.skipif(
    tuple(map(int, Image(EVCC_IMAGE).tag.split("."))) <= (0, 321, 1),
    reason="evcc limits a charger without its grid meter from the release after 0.321.1 (PR 37483)",
)
def test_evcc_limits_its_charger_while_the_grid_meter_is_silent(evcc):
    evcc.connect()
    offered = interop._wait(evcc, lambda o: (o.offered_kw or 0) > interop.LIMIT_KW, 60)
    assert offered[1], "the charger runs before the limit"
    evcc.house.silence("meter")
    time.sleep(interop.CYCLE_S)
    evcc.box.limit(interop.LIMIT_KW, duration=600, timeout=30)
    seen, limited, _ = interop._wait(
        evcc,
        lambda o: None if o.offered_kw is None else o.offered_kw <= interop.LIMIT_KW + 0.05,
        2 * interop.CYCLE_S,
    )
    assert limited, f"the charger is still offered {seen.offered_kw} kW"


def test_jeebus_falls_back_to_the_wrong_failsafe_value(jeebus):
    bindings = jeebus.bindings()
    assert all(
        b["HostIp"] == "127.0.0.1" for published in bindings["ports"].values() for b in published
    )
    record = interop.run(jeebus, jeebus.house)
    print(record.markdown())
    assert [r.step for r in record.results] == list(interop.STEPS)
    *others, silence = record.results
    assert all(r.outcome == "passed" for r in others), record.markdown()
    # jEEBus 1.1.0 falls back to the feed-in side's failsafe value, which the
    # box sets to 0 W. When it takes its own, so does this.
    assert silence.outcome == "failed"
    assert silence.observed == "falls back to 0.0 kW, not to the failsafe 4.2 kW"
    container = jeebus._container._running.get_wrapped_container().id
    jeebus.close()
    assert _gone(container)


def _gone(container_id: str) -> bool:
    import docker
    import docker.errors

    try:
        docker.from_env().containers.get(container_id)
    except docker.errors.NotFound:
        return True
    return False
