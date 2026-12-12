"""``emstest`` on the command line."""

from __future__ import annotations

import os
import re
import signal
import socket
import subprocess
import sys
import time

import pytest

import emstest as et
from emstest._report import printable

SKI = re.compile(r"^[0-9a-f]{40}$")
posix = pytest.mark.skipif(os.name != "posix", reason="file modes and SIGINT are POSIX")


def emstest(*args: str, **kwargs) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, "-m", "emstest", *args],
        capture_output=True,
        text=True,
        timeout=30,
        **kwargs,
    )


def test_version():
    run = emstest("--version")
    assert run.returncode == 0 and run.stdout.strip() == f"emstest {et.__version__}"


@posix
def test_ski_makes_the_identity_once_and_keeps_it(tmp_path):
    identity = tmp_path / "box.pem"
    first = emstest("ski", "--identity", str(identity))
    assert first.returncode == 0 and SKI.match(first.stdout.strip())
    assert identity.stat().st_mode & 0o077 == 0, "the key is private to its owner"
    assert "PRIVATE" not in first.stdout + first.stderr
    assert emstest("ski", "--identity", str(identity)).stdout == first.stdout


@posix
def test_ski_refuses_a_key_others_can_read(tmp_path):
    identity = tmp_path / "box.pem"
    emstest("ski", "--identity", str(identity))
    identity.chmod(0o644)
    run = emstest("ski", "--identity", str(identity))
    assert run.returncode == 1 and "chmod 600" in run.stderr


@pytest.fixture
def running(tmp_path):
    started: list[subprocess.Popen[str]] = []

    def start(*args: str) -> subprocess.Popen[str]:
        env = {**os.environ, "NO_COLOR": "1", "EMSTEST_IDENTITY": str(tmp_path / "box.pem")}
        process = subprocess.Popen(
            [sys.executable, "-m", "emstest", "house", *args],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env=env,
        )
        started.append(process)
        return process

    yield start
    for process in started:
        if process.poll() is None:
            process.kill()
        process.communicate()


@posix
def test_house_runs_until_interrupted_and_sums_up(running):
    process = running("--port", "0", "--load", "2")
    first = process.stdout.readline()
    assert first.startswith("household on 127.0.0.1:"), first
    assert "inverter = unit 1" in first and "battery = unit 3" in first
    address = first.split()[2]
    host, port = address.rsplit(":", 1)
    with socket.create_connection((host, int(port)), timeout=5):
        pass
    deadline = time.monotonic() + 10
    line = ""
    while "grid" not in line and time.monotonic() < deadline:
        line = process.stdout.readline()
    assert "load  2.00 kW" in line, line
    process.send_signal(signal.SIGINT)
    out, err = process.communicate(timeout=10)
    assert process.returncode == 0, err
    assert re.search(r"stopped: imported [\d.]+ kWh, exported [\d.]+ kWh, 0 writes", out), out


def test_a_wrong_argument_is_exit_2_with_the_reason():
    run = emstest("house", "--soc", "150")
    assert run.returncode == 2 and "soc" in run.stderr and "Traceback" not in run.stderr


def test_a_taken_port_is_exit_1_with_the_remedy():
    with socket.socket() as taken:
        taken.bind(("127.0.0.1", 0))
        taken.listen()
        port = taken.getsockname()[1]
        run = emstest("house", "--port", str(port))
    assert run.returncode == 1
    assert f"port {port} is taken" in run.stderr and "--port 0" in run.stderr
    assert "Traceback" not in run.stderr


def test_a_public_address_needs_to_be_meant():
    run = emstest("house", "--host", "0.0.0.0", "--port", "0")
    assert run.returncode == 2
    assert "reachable from other machines" in run.stderr and "pass --exposed" in run.stderr


@pytest.mark.parametrize(
    ("raw", "shown"),
    [
        ("plain", "plain"),
        ("\x1b[2J\x1b[Hcleared", "cleared"),
        ("title\x1b]0;owned\x07 here", "title here"),
        ("over\rwrite", "overwrite"),
        ("bell\x07 and \x9b31m C1", "bell and 31m C1"),
        ("tabs\tand\nnewlines stay", "tabs\tand\nnewlines stay"),
    ],
)
def test_SR_006_text_from_a_hems_cannot_steer_the_terminal(raw, shown):
    assert printable(raw) == shown
