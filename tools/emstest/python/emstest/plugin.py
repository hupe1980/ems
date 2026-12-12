"""pytest plugin, loaded automatically once emstest is installed.

Fixtures:

- ``house``: a started :class:`~emstest.House`, stopped after the test.
- ``make_house``: a factory for households with other settings; all are
  stopped after the test.
- ``steuerbox``: a :class:`~emstest.Steuerbox` connected to the HEMS named by
  ``--emstest-hems``; the test is skipped, with the reason, without one.
- ``make_steuerbox``: a factory for boxes; all are closed after the test.

Point a HEMS at the household once with ``--emstest-port 1502`` (every
household then listens there) and trust the box's SKI, which the report
header prints. It is kept in ``~/.emstest/steuerbox.pem`` (or
``$EMSTEST_IDENTITY``), the same one ``emstest ski`` prints, so it stays the
same across runs and between the command line and pytest.
"""

from __future__ import annotations

from collections.abc import Callable, Iterator
from pathlib import Path
from typing import Any

import pytest

from . import __version__, _native
from .cli import default_identity
from .house import House
from .steuerbox import Steuerbox

_OPTIONS = [
    ("port", "every household listens on this port (default: a free one)", None),
    ("host", "bind households here (non-loopback implies exposed)", "127.0.0.1"),
    ("clock", "default household clock: wall or manual", "wall"),
    ("hems", "SHIP address HOST:PORT the `steuerbox` fixture dials", None),
    ("hems-ski", "SKI of the HEMS the box trusts (default: the first peer, loopback only)", None),
    ("identity", "the box's identity file (default: ~/.emstest/steuerbox.pem, as the CLI's)", None),
]


def pytest_addoption(parser: pytest.Parser) -> None:
    group = parser.getgroup("emstest", "emstest: a household and a Steuerbox for a HEMS")
    for name, help_, default in _OPTIONS:
        group.addoption(f"--emstest-{name}", dest=f"emstest_{name.replace('-', '_')}", help=help_)
        parser.addini(f"emstest_{name.replace('-', '_')}", help_, default=default)


def _option(config: pytest.Config, name: str) -> str | None:
    key = f"emstest_{name}"
    value = config.getoption(key)
    if value is None:
        value = config.getini(key)
    return value or None


def _identity(config: pytest.Config) -> str:
    return _option(config, "identity") or str(default_identity())


def pytest_report_header(config: pytest.Config) -> list[str]:
    port = _option(config, "port") or "a free port each"
    lines = [f"emstest {__version__}: households on {_option(config, 'host')}:{port}"]
    hems = _option(config, "hems")
    identity = _identity(config)
    # Only a run that talks to a HEMS makes the identity; any other run that
    # merely has emstest installed leaves the home directory alone.
    if hems or Path(identity).exists():
        try:
            lines.append(f"emstest: the Steuerbox's SKI is {_native.identity_ski(identity)}")
        except (OSError, ValueError) as error:
            lines.append(f"emstest: no Steuerbox identity ({error})")
    if hems:
        lines.append(f"emstest: the Steuerbox dials the HEMS at {hems}")
    return lines


@pytest.fixture
def make_house(request: pytest.FixtureRequest) -> Iterator[Callable[..., House]]:
    """Make households; keyword arguments as for :class:`~emstest.House`."""
    config = request.config
    made: list[House] = []

    def make(**kwargs: Any) -> House:
        host = _option(config, "host") or "127.0.0.1"
        kwargs.setdefault("host", host)
        kwargs.setdefault("clock", _option(config, "clock"))
        if (port := _option(config, "port")) is not None:
            kwargs.setdefault("port", int(port))
        if host not in ("127.0.0.1", "::1", "localhost"):
            kwargs.setdefault("exposed", True)
        house = House(**kwargs)
        made.append(house)
        return house

    yield make
    for house in made:
        house.close()


@pytest.fixture
def house(make_house: Callable[..., House]) -> House:
    """A household as :class:`~emstest.House` makes it by default, started."""
    return make_house()


@pytest.fixture
def make_steuerbox(request: pytest.FixtureRequest) -> Iterator[Callable[..., Steuerbox]]:
    """Make boxes. Without ``trust``/``accept_first`` they trust ``--emstest-hems-ski``,
    or the first peer; without ``identity`` they share the run's kept identity."""
    config = request.config
    made: list[Steuerbox] = []

    def make(**kwargs: Any) -> Steuerbox:
        if "trust" not in kwargs and "accept_first" not in kwargs:
            ski = _option(config, "hems_ski")
            kwargs["trust" if ski else "accept_first"] = ski or True
        kwargs.setdefault("identity", _identity(config))
        box = Steuerbox(**kwargs)
        made.append(box)
        return box

    yield make
    for box in made:
        box.close()


@pytest.fixture
def steuerbox(
    request: pytest.FixtureRequest, make_steuerbox: Callable[..., Steuerbox]
) -> Steuerbox:
    """A box connected to ``--emstest-hems``, its Controllable System bound."""
    hems = _option(request.config, "hems")
    if not hems:
        pytest.skip("no HEMS to dial: pass --emstest-hems HOST:PORT (and --emstest-hems-ski)")
    return make_steuerbox().connect(hems)
