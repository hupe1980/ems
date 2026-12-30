"""Other people's HEMS, run against the kit from a pinned container image.

A peer is started for one :class:`~emstest.House`: it is configured to read
that household and to accept one :class:`~emstest.Steuerbox`, made here and
trusting the peer's SKI, so nothing is typed by hand::

    with et.House(sun_kw=3) as house, Evcc(house) as evcc:
        evcc.box.limit(4.2)
        evcc.observe().limit_kw          # 4.2, as evcc reports it

The peer runs on the container runtime's bridge network with its ports
published on 127.0.0.1 only; its key is made for the run in a private
directory and removed with it.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import tempfile
import time
import urllib.request
from dataclasses import dataclass
from datetime import UTC, datetime
from pathlib import Path
from typing import Protocol

from . import _native
from .errors import NotConnected, PeerFailed, PeerUnavailable
from .house import House
from .steuerbox import Steuerbox

__all__ = [
    "EVCC_IMAGE",
    "JEEBUS_IMAGE",
    "PEERS",
    "Evcc",
    "Image",
    "Jeebus",
    "Observation",
    "Peer",
    "container_house",
    "jeebus_observation",
]

EVCC_IMAGE = (
    "evcc/evcc:0.321.0@sha256:22e4fa39d341002b0e6428702c58f0cc61f124bd53b160222aeecad2634f3e08"
)

_IMAGE = re.compile(r"^(?P<name>[a-z0-9][a-z0-9._/-]*):(?P<tag>[\w][\w.-]*)@sha256:[0-9a-f]{64}$")
_MAX_STATE = 1 << 20


@dataclass(frozen=True)
class Image:
    """A container image by tag **and** digest: a tag alone can be moved."""

    reference: str

    def __post_init__(self) -> None:
        if not _IMAGE.match(self.reference):
            raise ValueError(
                f"a peer image needs a tag and its sha256 digest (name:tag@sha256:…), "
                f"not {self.reference!r}"
            )

    @property
    def tag(self) -> str:
        """The version the record names: the tag the digest belongs to."""
        match = _IMAGE.match(self.reference)
        assert match is not None
        return match["tag"]


@dataclass(frozen=True)
class Observation:
    """What a peer says about itself. ``None``: it does not show this."""

    at: datetime
    grid_kw: float | None
    pv_kw: float | None
    limited: bool | None
    limit_kw: float | None
    offered_kw: float | None


class Peer(Protocol):
    """A HEMS under test from outside: what the interop suite needs of one."""

    name: str
    version: str
    box: Steuerbox

    def connect(self, timeout: float = 30.0) -> None: ...

    def observe(self) -> Observation: ...

    def logs(self, lines: int = 40) -> str: ...


def _docker() -> object:
    """A client for the container engine, or :class:`PeerUnavailable` saying why not.

    Docker, or Podman through ``DOCKER_HOST``: testcontainers talks to either.
    """
    try:
        import docker
        import testcontainers  # noqa: F401  (the runner below needs it)
    except ImportError as e:
        raise PeerUnavailable(
            "peers run through testcontainers: pip install 'emstest[peers]'"
        ) from e
    try:
        client = docker.from_env()
        client.ping()
    except Exception as e:
        raise PeerUnavailable(
            "no container engine: start Docker, or point DOCKER_HOST at Podman's socket"
        ) from e
    return client


def get_json(url: str, *, timeout: float = 5.0, limit: int = _MAX_STATE) -> object:
    """GET ``url`` as JSON within ``timeout`` seconds, refusing more than ``limit`` bytes."""
    deadline = time.monotonic() + timeout
    with urllib.request.urlopen(url, timeout=timeout) as response:
        body = bytearray()
        while chunk := response.read(64 * 1024):
            body += chunk
            if len(body) > limit:
                raise ValueError(f"the peer's state is larger than {limit} bytes")
            if time.monotonic() > deadline:
                raise TimeoutError(f"the peer's state took longer than {timeout:g} s")
    return json.loads(body)


def _household_host() -> tuple[str, str]:
    """Where a household listens for a container, and how the container names it.

    Docker Desktop forwards ``host.docker.internal`` to the host's loopback.
    A Linux engine reaches the host on the bridge's gateway address, which
    only the host and its containers share.
    """
    client = _docker()
    if "Docker Desktop" in str(client.info().get("OperatingSystem", "")):  # type: ignore[attr-defined]
        return "127.0.0.1", "host.docker.internal"
    config = client.networks.get("bridge").attrs.get("IPAM", {}).get("Config") or []  # type: ignore[attr-defined]
    gateway = next((c["Gateway"] for c in config if c.get("Gateway")), None)
    if not gateway:
        raise PeerUnavailable("the container engine names no gateway for its bridge network")
    return gateway, "host.docker.internal"


def container_house(**kwargs: object) -> House:
    """A :class:`~emstest.House` a peer container can reach, and nothing beyond the host."""
    listen, _ = _household_host()
    return House(host=listen, exposed=listen != "127.0.0.1", **kwargs)  # type: ignore[arg-type]


_ANSI = re.compile(r"\x1b\[[0-9;]*m")


class _Container:
    """One peer container on the bridge network, its ports on 127.0.0.1 only.

    testcontainers starts it, and its reaper (Ryuk) removes it when this
    process ends, however it ends: a run killed mid-test leaves nothing behind.
    The engine picks each host port, so two runs never race for one.
    """

    def __init__(self, image: str) -> None:
        self.image = image
        self.ports: dict[int, int] = {}
        self._running: object | None = None

    def household_host(self) -> tuple[str, str]:
        return _household_host()

    def start(self, mounts: dict[Path, str], ports: list[int], command: list[str]) -> None:
        import docker.errors
        from testcontainers.core.container import DockerContainer

        _docker()
        container = DockerContainer(self.image).with_command(command)
        container.with_kwargs(extra_hosts={"host.docker.internal": "host-gateway"})
        for inside in ports:
            # `with_bind_ports` takes a port number only; the engine takes an
            # address with it, and loopback is the point.
            container.ports[f"{inside}/tcp"] = ("127.0.0.1", None)
        for source, target in mounts.items():
            container.with_volume_mapping(str(source), target, "ro")
        try:
            container.start()
        except docker.errors.ImageNotFound as e:
            raise PeerUnavailable(f"the image {self.image} cannot be pulled") from e
        except docker.errors.APIError as e:
            raise PeerFailed(f"the container engine could not start {self.image}: {e}") from e
        self._running = container
        self.ports = {inside: int(container.get_exposed_port(inside)) for inside in ports}

    def bindings(self) -> dict[str, object]:
        """Network mode and port bindings, as the engine reports them."""
        assert self._running is not None
        wrapped = self._running.get_wrapped_container()  # type: ignore[attr-defined]
        wrapped.reload()
        host = wrapped.attrs["HostConfig"]
        return {"mode": host["NetworkMode"], "ports": host["PortBindings"] or {}}

    def logs(self, lines: int) -> str:
        if self._running is None:
            return ""
        out, err = self._running.get_logs()  # type: ignore[attr-defined]
        text = _ANSI.sub("", (out + err).decode(errors="replace"))
        return _no_pem("\n".join(text.splitlines()[-lines:]))

    def stop(self) -> None:
        if self._running is not None:
            self._running.stop()  # type: ignore[attr-defined]
            self._running = None


def _pem(kind: str, text: str) -> re.Match[str] | None:
    return re.search(f"-----BEGIN {kind}-----.*?-----END {kind}-----", text, re.S)


def _no_pem(text: str) -> str:
    return re.sub(
        r"-----BEGIN [A-Z ]+-----.*?-----END [A-Z ]+-----", "[PEM removed]", text, flags=re.S
    )


def _indent(text: str, spaces: int) -> str:
    return "\n".join(" " * spaces + line for line in text.strip().splitlines())


# Ports inside the container: evcc's SHIP listener and its API.
_SHIP, _API = 4712, 7070

EVCC_FAILSAFE_W = 4200
# evcc refuses 0 W as missing (FEEDBACK_evcc.md); 8 kW is the roof's rating.
EVCC_FAILSAFE_PRODUCTION_W = 8000


def evcc_configuration(
    *, certificate: str, key: str, box_ski: str, household: str, units: dict[str, int]
) -> str:
    """evcc's YAML for a household at ``household`` (``host:port``) and one box."""
    host, port = household.rsplit(":", 1)
    meter = (
        "  - name: {name}\n    type: template\n    template: {template}\n    usage: {usage}\n"
        "    modbus: tcpip\n    id: {unit}\n    host: {host}\n    port: {port}\n"
    )
    return (
        f"network:\n  port: {_API}\nlog: info\n"
        f"eebus:\n  port: {_SHIP}\n  certificate:\n"
        f"    public: |\n{_indent(certificate, 6)}\n    private: |\n{_indent(key, 6)}\n"
        f"hems:\n  type: template\n  template: fnn-eebus\n  ski: {box_ski}\n"
        f"  failsafeconsumptionpower: {EVCC_FAILSAFE_W}\n"
        f"  failsafeproductionpower: {EVCC_FAILSAFE_PRODUCTION_W}\n"
        "meters:\n"
        + meter.format(
            name="grid",
            template="sunspec-meter",
            usage="grid",
            unit=units["meter"],
            host=host,
            port=port,
        )
        + meter.format(
            name="pv",
            template="sunspec-inverter",
            usage="pv",
            unit=units["inverter"],
            host=host,
            port=port,
        )
        # A circuit is what evcc applies the § 14a limit to; without one the
        # loadpoint keeps its full current while evcc reports itself dimmed.
        + "circuits:\n  - name: main\n    title: main\n"
        "chargers:\n  - name: wallbox\n    type: template\n    template: demo-charger\n"
        "    status: C\n    power: 11000\n    enabled: true\n"
        "loadpoints:\n  - title: Garage\n    charger: wallbox\n    circuit: main\n    mode: now\n"
        "site:\n  title: emstest\n  meters:\n    grid: grid\n    pv: [pv]\n"
    )


def evcc_observation(state: object) -> Observation:
    """Reduce evcc's ``/api/state`` to an :class:`Observation`: numbers and booleans only."""
    root = state.get("result", state) if isinstance(state, dict) else {}

    def number(value: object) -> float | None:
        if isinstance(value, bool) or not isinstance(value, int | float):
            return None
        return float(value)

    def path(*keys: str) -> object:
        node: object = root
        for key in keys:
            if not isinstance(node, dict):
                return None
            node = node.get(key)
        return node

    dimmed = path("hems", "status", "dimmed")
    limit = number(path("hems", "status", "maxConsumptionPower"))
    grid = number(path("grid", "power"))
    if grid is None:
        grid = number(path("gridPower"))
    loadpoints = path("loadpoints")
    offered = None
    if isinstance(loadpoints, list) and loadpoints and isinstance(loadpoints[0], dict):
        current = number(loadpoints[0].get("offeredCurrent"))
        phases = number(loadpoints[0].get("phasesActive")) or 3.0
        offered = None if current is None else current * phases * 230.0 / 1000
    return Observation(
        at=datetime.now(UTC),
        grid_kw=None if grid is None else grid / 1000,
        pv_kw=None if number(path("pvPower")) is None else number(path("pvPower")) / 1000,  # type: ignore[operator]
        limited=dimmed if isinstance(dimmed, bool) else None,
        limit_kw=None if limit is None else limit / 1000,
        offered_kw=offered,
    )


class Evcc:
    """evcc, the most widely used open-source HEMS, from its pinned image."""

    name = "evcc"

    def __init__(
        self,
        house: House,
        *,
        image: str = EVCC_IMAGE,
        timeout: float = 90.0,
    ) -> None:
        self.image = Image(image)
        self.version = self.image.tag
        self.house = house
        self._dir = Path(tempfile.mkdtemp(prefix="emstest-evcc-"))
        os.chmod(self._dir, 0o700)
        self._container = _Container(self.image.reference)
        try:
            pem = self._dir / "evcc.pem"
            self.ski = _native.identity_ski(str(pem))
            text = pem.read_text()
            certificate = _pem("CERTIFICATE", text)
            key = _pem("PRIVATE KEY", text)
            if not (certificate and key):
                raise PeerFailed("the peer identity holds no certificate and PKCS#8 key")
            self.box = Steuerbox(trust=self.ski)
            listen, reach = self._container.household_host()
            if listen != "127.0.0.1" and not house.address.startswith(listen + ":"):
                raise ValueError(
                    f"a Linux container engine reaches the household on {listen}: "
                    f"start it with House(host={listen!r}, exposed=True)"
                )
            port = house.address.rsplit(":", 1)[1]
            config = self._dir / "evcc.yaml"
            config.write_text(
                evcc_configuration(
                    certificate=certificate.group(0),
                    key=key.group(0),
                    box_ski=self.box.ski,
                    household=f"{reach}:{port}",
                    units=house.units,
                )
            )
            config.chmod(0o600)
            # The container's user may differ from ours: readable inside only
            # through the read-only mount of a private directory.
            config.chmod(0o644)
            self._container.start(
                {config: "/etc/evcc.yaml"}, [_SHIP, _API], ["evcc", "--config", "/etc/evcc.yaml"]
            )
            self._ready(timeout)
        except BaseException:
            self.close()
            raise

    @property
    def ship(self) -> str:
        return f"127.0.0.1:{self._container.ports[_SHIP]}"

    @property
    def api(self) -> str:
        return f"http://127.0.0.1:{self._container.ports[_API]}"

    def _ready(self, timeout: float) -> None:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                if self.observe().grid_kw is not None:
                    break
            except (OSError, ValueError):
                pass
            # evcc keeps running after a configuration it refuses, and only
            # retries in 15 minutes: its log says so at once.
            if "FATAL" in self.logs(20):
                raise PeerFailed(f"evcc refused its configuration\n\n{self.logs()}")
            time.sleep(1)
        else:
            raise PeerFailed(
                f"evcc did not report the household's grid power within {timeout:g} s\n\n"
                + self.logs()
            )

    def connect(self, timeout: float = 30.0) -> None:
        """Open the box's SHIP session to evcc; :class:`NotConnected` says why not."""
        self.box.connect(self.ship, timeout=timeout)

    def observe(self) -> Observation:
        return evcc_observation(get_json(f"{self.api}/api/state"))

    def logs(self, lines: int = 40) -> str:
        return self._container.logs(lines)

    def bindings(self) -> dict[str, object]:
        return self._container.bindings()

    def close(self) -> None:
        if getattr(self, "box", None) is not None:
            self.box.close()
        self._container.stop()
        shutil.rmtree(self._dir, ignore_errors=True)

    def __enter__(self) -> Evcc:
        return self

    def __exit__(self, *_: object) -> None:
        self.close()


# jEEBus's Controllable System demo, built from the commit `jeebus.Dockerfile`
# pins. Its keystore is committed with the project, so its SKI is fixed.
JEEBUS_VERSION = "1.1.0"
_JEEBUS_DOCKERFILE = Path(__file__).with_name("jeebus.Dockerfile")
# Tagged by the recipe, so an edited Dockerfile never reuses an old build.
JEEBUS_IMAGE = (
    f"emstest-jeebus:{JEEBUS_VERSION}-"
    f"{hashlib.sha256(_JEEBUS_DOCKERFILE.read_bytes()).hexdigest()[:12]}"
)
JEEBUS_SKI = "6aa14a9eb0053e431fad62f14489a486c06927de"
_JEEBUS_SHIP = 4712
_JEEBUS_EVENT = re.compile(
    r"Event (?P<event>\w+) was fired resulting in State: (?P<state>\w+); "
    r"Active LPC limit: (?:null|(?P<value>[-0-9.Ee+]+) (?P<unit>\w+), active .+)$"
)
# Words the suite uses for what a peer's log says, never the log itself.
_TLS_CAUSES = {"no cipher suites in common": "no cipher suite in common"}


def jeebus_observation(log: str) -> Observation:
    """Reduce jEEBus's log to an :class:`Observation`: its last LPC event.

    The demo shows its state only in its log. Before its first event it shows
    nothing, which is ``None``, not "unlimited".
    """
    limited = limit_kw = None
    for line in log.splitlines():
        if match := _JEEBUS_EVENT.search(line):
            limited = match["state"] in ("LIMITED", "FAILSAFE")
            limit_kw = float(match["value"]) / 1000 if match["unit"] == "W" else None
    return Observation(
        at=datetime.now(UTC),
        grid_kw=None,
        pv_kw=None,
        limited=limited,
        limit_kw=limit_kw if limited else None,
        offered_kw=None,
    )


def _build_jeebus() -> None:
    """Build the jEEBus image once; later runs reuse it."""
    import docker.errors
    from testcontainers.core.image import DockerImage

    client = _docker()
    try:
        client.images.get(JEEBUS_IMAGE)  # type: ignore[attr-defined]
        return
    except docker.errors.ImageNotFound:
        pass
    # The recipe fetches everything itself: the context is the Dockerfile alone.
    with tempfile.TemporaryDirectory(prefix="emstest-jeebus-") as context:
        shutil.copy(_JEEBUS_DOCKERFILE, Path(context, "Dockerfile"))
        try:
            DockerImage(path=context, tag=JEEBUS_IMAGE, clean_up=False).build()
        except docker.errors.BuildError as e:
            tail = "".join(
                line.get("stream", "") for line in list(e.build_log)[-40:] if isinstance(line, dict)
            )
            raise PeerFailed(
                f"jEEBus did not build from its pinned commit: {e.msg}\n{_ANSI.sub('', tail)}"
            ) from e


class Jeebus:
    """Fraunhofer ISE's jEEBus, its Controllable System for LPC and LPP.

    Not a HEMS: it reads no household and offers no load, so the limit's effect
    on a load is not observable, only the LPC state it reports.
    """

    name = "jEEBus"
    version = JEEBUS_VERSION

    def __init__(self, house: House, *, timeout: float = 600.0) -> None:
        self.house = house
        self._container = _Container(JEEBUS_IMAGE)
        try:
            _build_jeebus()
            # Its LPC and LPP share one LoadControl feature, and each checks
            # every write against its own partner's heartbeat: a box that
            # speaks LPC alone has every limit refused.
            self.box = Steuerbox(trust=JEEBUS_SKI, feed_in=True)
            own = self.box.ski.replace(" ", "").replace(":", "").lower()
            self._container.start({}, [_JEEBUS_SHIP], ["0.0.0.0", str(_JEEBUS_SHIP), own])
            deadline = time.monotonic() + timeout
            while "Key Management initialized" not in self.logs(200):
                if time.monotonic() > deadline:
                    raise PeerFailed(f"jEEBus did not start within {timeout:g} s\n\n{self.logs()}")
                time.sleep(0.5)
        except BaseException:
            self.close()
            raise

    @property
    def ship(self) -> str:
        return f"127.0.0.1:{self._container.ports[_JEEBUS_SHIP]}"

    def connect(self, timeout: float = 30.0) -> None:
        """Open the box's SHIP session; a refused handshake names its cause."""
        try:
            self.box.connect(self.ship, timeout=timeout)
        except NotConnected as e:
            log = self.logs(400)
            cause = next((ours for theirs, ours in _TLS_CAUSES.items() if theirs in log), None)
            if cause is None:
                raise
            raise NotConnected(f"the TLS handshake fails: {cause}", e.evidence) from e

    def observe(self) -> Observation:
        return jeebus_observation(self.logs(2000))

    def logs(self, lines: int = 40) -> str:
        return self._container.logs(lines)

    def bindings(self) -> dict[str, object]:
        return self._container.bindings()

    def close(self) -> None:
        if getattr(self, "box", None) is not None:
            self.box.close()
        self._container.stop()

    def __enter__(self) -> Jeebus:
        return self

    def __exit__(self, *_: object) -> None:
        self.close()


PEERS: dict[str, type[Evcc] | type[Jeebus]] = {"evcc": Evcc, "jeebus": Jeebus}
