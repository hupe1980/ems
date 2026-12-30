"""The peer profile and the interop record, without a container."""

from __future__ import annotations

import dataclasses
import hashlib
import http.server
import re
import threading
from datetime import UTC, date, datetime
from pathlib import Path

import pytest

from emstest import interop
from emstest.peers import (
    EVCC_IMAGE,
    JEEBUS_IMAGE,
    Image,
    _no_pem,
    evcc_configuration,
    evcc_observation,
    get_json,
    jeebus_observation,
)

PEM = "-----BEGIN PRIVATE KEY-----\nMIGHAgEAMBMG\n-----END PRIVATE KEY-----"


def test_the_evcc_image_is_pinned_by_digest():
    assert Image(EVCC_IMAGE).tag == "0.321.0"
    with pytest.raises(ValueError, match="sha256 digest"):
        Image("evcc/evcc:0.321.0")
    with pytest.raises(ValueError, match="sha256 digest"):
        Image("evcc/evcc:latest@sha256:abc")


def test_the_configuration_names_both_skis_a_circuit_and_no_zero_failsafe():
    yaml = evcc_configuration(
        certificate="-----BEGIN CERTIFICATE-----\nAA\n-----END CERTIFICATE-----",
        key=PEM,
        box_ski="ab" * 20,
        household="host.docker.internal:15020",
        units={"inverter": 1, "meter": 2, "battery": 3},
    )
    assert f"ski: {'ab' * 20}" in yaml
    assert "circuit: main" in yaml and "circuits:" in yaml
    assert "failsafeproductionpower: 0\n" not in yaml
    assert "host: host.docker.internal\n    port: 15020" in yaml
    assert "id: 2" in yaml and "id: 1" in yaml


def test_evccs_state_becomes_an_observation():
    seen = evcc_observation(
        {
            "hems": {"status": {"dimmed": True, "maxConsumptionPower": 4200}},
            "grid": {"power": -1500},
            "pvPower": 3000,
            "loadpoints": [{"offeredCurrent": 6, "phasesActive": 3}],
        }
    )
    assert seen.limited is True and seen.limit_kw == 4.2
    assert seen.grid_kw == -1.5 and seen.pv_kw == 3.0
    assert seen.offered_kw == pytest.approx(4.14)


def test_what_the_peer_does_not_show_is_none():
    seen = evcc_observation({"result": {"hems": {"status": {"dimmed": "yes"}}}})
    assert seen.limited is None and seen.limit_kw is None and seen.grid_kw is None


def test_a_failure_message_carries_no_key():
    assert "PRIVATE KEY" not in _no_pem(f"evcc said:\n{PEM}\nthen stopped")


class _Server(http.server.BaseHTTPRequestHandler):
    body = b"{}"
    stall = False

    def do_GET(self) -> None:
        if self.stall:
            threading.Event().wait(3)
        try:
            self.send_response(200)
            self.end_headers()
            self.wfile.write(self.body)
        except OSError:
            pass  # the client gave up first, as it should

    def log_message(self, *_: object) -> None:
        pass


@pytest.fixture
def serve():
    servers = []

    def start(body: bytes = b"{}", stall: bool = False) -> str:
        handler = type("H", (_Server,), {"body": body, "stall": stall})
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        servers.append(server)
        return f"http://127.0.0.1:{server.server_address[1]}/"

    yield start
    for server in servers:
        server.shutdown()
        server.server_close()


def test_a_stalled_peer_times_out(serve):
    with pytest.raises(TimeoutError):
        get_json(serve(stall=True), timeout=1)


def test_an_oversized_state_is_refused(serve):
    with pytest.raises(ValueError, match="larger than"):
        get_json(serve(body=b'"' + b"x" * (2 << 20) + b'"'))


def _record(outcome: str = "passed", observed: str = "lifts the limit") -> interop.Record:
    record = interop.Record("evcc", "0.321.0", date(2026, 12, 13))
    for step in interop.STEPS:
        record.results.append(interop.StepResult(step, outcome, observed, seconds=1.0))  # type: ignore[arg-type]
    return record


def test_the_table_holds_the_suites_words_only():
    text = _record().markdown()
    assert "<script" not in text and "| expiry | ✅ passed | lifts the limit |" in text
    assert "**evcc 0.321.0**" in text


def test_peer_markup_cannot_reach_the_table():
    # The record is built from the suite's words; a peer's strings are never
    # read into an Observation, so markup in them has nowhere to go.
    seen = evcc_observation(
        {
            "hems": {"status": {"dimmed": "<script>alert(1)</script>"}},
            "siteTitle": "<img src=x onerror=alert(1)>",
        }
    )
    assert all(not isinstance(v, str) for v in vars(seen).values())


def test_check_names_a_changed_outcome_and_ignores_timings(tmp_path: Path):
    page = tmp_path / "interop.md"
    page.write_text("# Interop\n")
    interop.write(page, _record())
    assert interop.check(page, _record()) == []
    again = _record()
    again.results = [
        interop.StepResult(r.step, r.outcome, r.observed, seconds=99.0) for r in again.results
    ]
    assert interop.check(page, again) == []
    broken = _record()
    at = interop.STEPS.index("expiry")
    broken.results[at] = interop.StepResult("expiry", "failed", "still reports the limit")
    assert any("expiry" in d for d in interop.check(page, broken))


def test_writing_twice_replaces_the_block(tmp_path: Path):
    page = tmp_path / "interop.md"
    page.write_text("# Interop\n\nIntro.\n")
    interop.write(page, _record())
    interop.write(page, _record())
    assert page.read_text().count("<!-- emstest:interop:evcc -->") == 1
    assert datetime.now(UTC)  # the date in the header is not compared


# jEEBus 1.1.0's own lines, ANSI colour already stripped by the runner.
_MAIN = "10:20:01 INFO  o.o.j.u.p.controllablesystem.demo.Main   - "
JEEBUS_LOG = "\n".join(
    [
        _MAIN + "Initial Limit: 1.2E7 W, active for PT2H",
        _MAIN + "Event LIMIT_DEACTIVATED was fired resulting in State: CONTROLLED; "
        "Active LPC limit: null",
        _MAIN + "Event ACTIVE_LIMIT_RECEIVED was fired resulting in State: LIMITED; "
        "Active LPC limit: 4200.0 W, active for PT1M30S",
    ]
)


def test_jeebus_reports_its_last_lpc_event():
    seen = jeebus_observation(JEEBUS_LOG)
    assert seen.limited is True and seen.limit_kw == pytest.approx(4.2)
    assert seen.grid_kw is None and seen.offered_kw is None, "it reads no household"
    lifted = JEEBUS_LOG + (
        "\nEvent LIMIT_DEACTIVATED was fired resulting in State: CONTROLLED; Active LPC limit: null"
    )
    assert jeebus_observation(lifted).limited is False
    assert jeebus_observation(lifted).limit_kw is None
    feed_in = JEEBUS_LOG + (
        "\nEvent LIMIT_DEACTIVATED was fired resulting in State: CONTROLLED; Active LPP limit: null"
    )
    assert jeebus_observation(feed_in).limited is True, "the feed-in side says nothing about it"


def test_jeebus_before_its_first_event_shows_nothing():
    seen = jeebus_observation(JEEBUS_LOG.splitlines()[0])
    assert seen.limited is None and seen.limit_kw is None


class _Unreachable:
    """A peer whose handshake fails."""

    name, version = "jEEBus", "1.1.0"
    box = None

    def connect(self, timeout: float = 30.0) -> None:
        from emstest.errors import NotConnected

        raise NotConnected("the TLS handshake fails: no cipher suite in common", "evidence")

    def observe(self):  # pragma: no cover - never reached
        raise AssertionError("a peer without a session is not observed")

    def logs(self, lines: int = 40) -> str:
        return ""


def test_a_peer_without_a_session_gets_one_row_saying_why():
    record = interop.run(_Unreachable(), house=None)  # type: ignore[arg-type]
    [row] = record.results
    assert row.step == "connection" and row.outcome == "failed"
    assert row.observed == "no SHIP session: the TLS handshake fails (no cipher suite in common)"
    assert not record.passed


@pytest.mark.parametrize(
    ("limited", "kw", "verdict"),
    [
        (None, None, None),
        (False, None, False),
        (True, None, None),
        (True, 4.2, True),
        (True, 5, False),
    ],
)
def test_an_unlimited_peer_is_waited_for_and_an_unreadable_one_is_not(limited, kw, verdict):
    seen = jeebus_observation("")
    seen = dataclasses.replace(seen, limited=limited, limit_kw=kw)
    assert interop._limited_at(4.2)(seen) is verdict


def test_every_peer_is_built_from_pinned_inputs():
    # A tag or a branch can be moved under a peer; a digest and a commit cannot.
    Image(EVCC_IMAGE)
    recipe = (Path(interop.__file__).parent / "jeebus.Dockerfile").read_text()
    bases = re.findall(r"^FROM (\S+)", recipe, re.M)
    assert bases
    assert all(re.search(r"@sha256:[0-9a-f]{64}$", base) for base in bases), bases
    assert re.search(r"checkout -q [0-9a-f]{40}\b", recipe)
    digest = hashlib.sha256(recipe.encode()).hexdigest()[:12]
    assert JEEBUS_IMAGE.endswith(f"-{digest}"), "the image tag names the recipe"


class _Gate:
    """The CLI's container house, without a container."""

    def __enter__(self):
        return None

    def __exit__(self, *_: object) -> None:
        pass


def test_a_page_that_records_a_failure_passes_its_check(tmp_path, monkeypatch, capsys):
    from emstest import cli, peers

    class Peer(_Unreachable):
        def __init__(self, house: object) -> None:
            pass

        def __enter__(self):
            return self

        def __exit__(self, *_: object) -> None:
            pass

    monkeypatch.setattr(peers, "container_house", lambda **_: _Gate())
    monkeypatch.setitem(peers.PEERS, "jeebus", Peer)
    page = tmp_path / "interop.md"
    page.write_text("# Interop\n")

    def run(*args: str) -> int:
        return cli.main(["interop", "jeebus", *args])

    # Only the run says whether the peer passed; a page asks whether it says so.
    assert run() == 1
    assert run("--write", str(page)) == 0
    assert "no cipher suite in common" in page.read_text()
    assert run("--check", str(page)) == 0
    page.write_text(page.read_text().replace("❌ failed", "✅ passed"))
    assert run("--check", str(page)) == 1
    assert "differs" in capsys.readouterr().err
