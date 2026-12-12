"""The pytest plugin, as a user's suite meets it."""

from __future__ import annotations

import socket

import pytest


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def test_the_fixtures_start_and_stop_households(pytester: pytest.Pytester):
    pytester.makepyfile(
        """
        import socket

        seen = []

        def test_house(house):
            assert house.reading.load_kw == 0.5
            seen.append(house.address)

        def test_make_house(make_house):
            a = make_house(clock="manual", load_kw=2)
            b = make_house(battery_kwh=0)
            assert a.reading.load_kw == 2 and a.address != b.address
            seen.append(a.address)

        def test_they_were_stopped():
            for address in seen:
                host, port = address.rsplit(":", 1)
                with socket.socket() as s:
                    assert s.connect_ex((host, int(port))) != 0, f"{address} still answers"
        """
    )
    pytester.runpytest().assert_outcomes(passed=3)


def test_a_fixed_port_and_clock_apply_to_every_household(pytester: pytest.Pytester):
    port = free_port()
    pytester.makepyfile(
        f"""
        def test_port(house):
            assert house.port == {port} and house.clock == "manual"
        """
    )
    pytester.runpytest(f"--emstest-port={port}", "--emstest-clock=manual").assert_outcomes(passed=1)


def test_the_ini_file_sets_the_same(pytester: pytest.Pytester):
    pytester.makeini("[pytest]\nemstest_clock = manual\n")
    pytester.makepyfile("def test_clock(house):\n    assert house.clock == 'manual'\n")
    pytester.runpytest().assert_outcomes(passed=1)


def test_the_steuerbox_fixture_skips_with_the_reason_without_a_hems(pytester: pytest.Pytester):
    pytester.makepyfile("def test_box(steuerbox):\n    pass\n")
    result = pytester.runpytest("-rs")
    result.assert_outcomes(skipped=1)
    result.stdout.fnmatch_lines(["*no HEMS to dial: pass --emstest-hems HOST:PORT*"])


def test_the_header_names_the_box_once_a_hems_is_named(pytester: pytest.Pytester, tmp_path):
    identity = tmp_path / "box.pem"
    pytester.makepyfile("def test_nothing():\n    pass\n")
    quiet = pytester.runpytest(f"--emstest-identity={identity}")
    quiet.stdout.fnmatch_lines(["emstest *: households on 127.0.0.1:a free port each"])
    assert "SKI" not in quiet.stdout.str() and not identity.exists(), "a plain run makes no key"
    named = pytester.runpytest(f"--emstest-identity={identity}", "--emstest-hems=127.0.0.1:4712")
    named.stdout.fnmatch_lines(
        [
            "emstest: the Steuerbox's SKI is *",
            "emstest: the Steuerbox dials the HEMS at 127.0.0.1:4712",
        ]
    )
    assert identity.exists()


def test_a_failing_hems_fails_the_test_rather_than_erroring_it(pytester: pytest.Pytester):
    pytester.makepyfile(
        """
        def test_bound(make_house):
            house = make_house(clock="manual", load_kw=6, battery_kwh=0)
            house.assert_import_at_most(4.2, within=2)
        """
    )
    result = pytester.runpytest()
    result.assert_outcomes(failed=1)
    result.stdout.fnmatch_lines(
        ["*grid import ≤ 4.20 kW was not reached within 2 s*", "*readings:*"]
    )
