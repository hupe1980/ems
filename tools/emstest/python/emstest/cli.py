"""``emstest``: a household on the desk, the box's SKI, the version."""

from __future__ import annotations

import argparse
import contextlib
import os
import sys
import time
from pathlib import Path

from . import __version__, _native
from ._report import printable
from .errors import HemsError
from .house import House, Write
from .steuerbox import Steuerbox


def default_identity() -> Path:
    """Where the box keeps its identity unless told otherwise: one SKI for the
    command line and for pytest, so a HEMS is set up to trust it once."""
    if env := os.environ.get("EMSTEST_IDENTITY"):
        return Path(env)
    return Path.home() / ".emstest" / "steuerbox.pem"


class _Paint:
    def __init__(self, enabled: bool) -> None:
        self.enabled = enabled

    def __call__(self, text: str, code: str) -> str:
        return f"\x1b[{code}m{text}\x1b[0m" if self.enabled else text


def _status(house: House, box: Steuerbox | None, limit: str, last: Write | None, p: _Paint) -> str:
    r = house.reading
    grid = (
        p(f"▲ {r.grid_kw:5.2f} kW", "31")
        if r.grid_kw > 0.005
        else p(f"▼ {-r.grid_kw:5.2f} kW", "32")
        if r.grid_kw < -0.005
        else f"  {0:5.2f} kW"
    )
    battery = (
        f"▲ {r.battery_kw:5.2f}"
        if r.battery_kw > 0.005
        else f"▼ {-r.battery_kw:5.2f}"
        if r.battery_kw < -0.005
        else f"  {0:5.2f}"
    )
    parts = [
        p(f"{r.at:%H:%M:%S}", "2"),
        f"grid {grid}",
        f"pv {r.pv_kw:5.2f} kW",
        f"battery {battery} kW {r.soc:4.0%}",
        f"load {r.load_kw:5.2f} kW",
    ]
    if last is not None:
        mark = p("✓", "32") if last.ok else p("✗", "31")
        parts.append(f"last write {last.device} model {last.model} {mark}")
    if box is not None:
        state = "ready" if box.ready else "connected" if box.connected else "waiting"
        parts.append(f"§ 14a {limit or state}")
    return "  ".join(parts)


def _keys() -> contextlib.AbstractContextManager[object]:
    """Single keystrokes from a POSIX terminal; nothing elsewhere."""
    if not sys.stdin.isatty():
        return contextlib.nullcontext(None)
    try:
        import termios
        import tty
    except ImportError:
        return contextlib.nullcontext(None)

    @contextlib.contextmanager
    def raw() -> object:
        fd = sys.stdin.fileno()
        saved = termios.tcgetattr(fd)
        tty.setcbreak(fd)
        try:
            yield fd
        finally:
            termios.tcsetattr(fd, termios.TCSADRAIN, saved)

    return raw()


def _key(fd: object, wait: float) -> str | None:
    if fd is None:
        time.sleep(wait)
        return None
    import select

    ready, _, _ = select.select([sys.stdin], [], [], wait)
    return sys.stdin.read(1) if ready else None


def _house(args: argparse.Namespace) -> int:
    paint = _Paint(sys.stdout.isatty() and "NO_COLOR" not in os.environ)
    try:
        house = House(
            pv_kw=args.pv,
            battery_kwh=args.battery,
            battery_kw=args.battery_kw,
            soc=args.soc / 100,
            sun_kw=args.sun,
            load_kw=args.load,
            speed=args.speed,
            host=args.host,
            port=args.port,
            exposed=args.exposed,
        )
    except ValueError as error:
        # The native layer speaks Python; on the command line the switch is a flag.
        message = str(error).replace("exposed=True", "--exposed")
        print(f"emstest: {message}", file=sys.stderr)
        return 2
    except OSError as error:
        print(f"emstest: {str(error).replace('port=0', '--port 0')}", file=sys.stderr)
        return 1
    box = None
    status = 0
    limit = ""
    with house:
        units = "  ".join(f"{name} = unit {unit}" for name, unit in house.units.items())
        print(f"{paint('household', '1')} on {paint(house.address, '1;36')}   {units}")
        if args.steuerbox or args.steuerbox_listen is not None:
            try:
                box = Steuerbox(
                    trust=args.trust,
                    accept_first=args.accept_first or not args.trust,
                    identity=args.identity,
                )
            except ValueError as error:
                print(f"emstest: {error}", file=sys.stderr)
                return 2
            print(
                f"{paint('steuerbox', '1')} SKI {paint(box.ski, '1;33')}  (trust this in the HEMS)"
            )
            if args.steuerbox:
                box._native.dial(args.steuerbox)
                print(f"steuerbox dials {args.steuerbox}")
            else:
                at = box.listen(port=args.steuerbox_listen)
                print(f"steuerbox listens on {paint(at, '1;36')}")
        keys = "s/S sun −/+1 kW · l/L load −/+0.5 kW · q quit" if sys.stdin.isatty() else ""
        print(paint(f"Ctrl-C to stop{'  ·  ' + keys if keys else ''}", "2"))
        try:
            with _keys() as fd:
                while True:
                    if box is not None and args.limit is not None and box.ready and not limit:
                        try:
                            ack = box.limit(args.limit)
                            limit = paint(f"{ack.kw:.2f} kW ✓ acknowledged", "32")
                        except HemsError as failure:
                            limit = paint(printable(failure.message), "31")
                            status = 1
                    writes = house.writes
                    line = _status(house, box, limit, writes[-1] if writes else None, paint)
                    sys.stdout.write("\r\x1b[2K" + line if paint.enabled else line + "\n")
                    sys.stdout.flush()
                    key = _key(fd, 1.0)
                    step = {
                        "s": ("sun", -1.0),
                        "S": ("sun", 1.0),
                        "l": ("load", -0.5),
                        "L": ("load", 0.5),
                    }.get(key or "")
                    if step:
                        name, delta = step
                        current = house.sun_kw if name == "sun" else house.load_kw
                        value = max(0.0, round(current + delta, 2))
                        with contextlib.suppress(ValueError):
                            setattr(house, f"{name}_kw", value)
                    if key == "q":
                        break
        except KeyboardInterrupt:
            pass
        finally:
            if box is not None:
                box.close()
        r = house.reading
        writes = house.writes
        refused = sum(not w.ok for w in writes)
        print(
            f"\nstopped: imported {r.imported_kwh} kWh, exported {r.exported_kwh} kWh, "
            f"{len(writes)} writes from the HEMS ({refused} refused)"
        )
    return status


def _ski(args: argparse.Namespace) -> int:
    try:
        print(_native.identity_ski(str(args.identity)))
    except (OSError, ValueError) as error:
        print(f"emstest: {error}", file=sys.stderr)
        return 1
    return 0


def parser() -> argparse.ArgumentParser:
    top = argparse.ArgumentParser(
        prog="emstest",
        description="A household and a § 14a Steuerbox for testing a home energy manager.",
    )
    top.add_argument("--version", action="version", version=f"emstest {__version__}")
    commands = top.add_subparsers(dest="command", required=True)

    house = commands.add_parser(
        "house",
        help="run a household to point a HEMS at",
        description="Run a household (inverter unit 1, meter unit 2, battery unit 3) over "
        "Modbus TCP, and optionally a Steuerbox, with a live status line.",
    )
    house.add_argument("--port", type=int, default=1502, help="Modbus TCP port (default 1502)")
    house.add_argument("--host", default="127.0.0.1", help="bind address (default loopback)")
    house.add_argument(
        "--exposed",
        action="store_true",
        help="allow a non-loopback address: the devices take writes without authentication",
    )
    house.add_argument("--pv", type=float, default=8.0, help="inverter rating, kW")
    house.add_argument(
        "--battery", type=float, default=10.0, help="battery capacity, kWh (0: none)"
    )
    house.add_argument("--battery-kw", type=float, default=5.0, help="battery power, kW")
    house.add_argument("--soc", type=float, default=50.0, help="state of charge at start, %%")
    house.add_argument("--sun", type=float, default=0.0, help="what the sun offers, kW")
    house.add_argument("--load", type=float, default=0.5, help="household consumption, kW")
    house.add_argument("--speed", type=float, default=1.0, help="how much faster than real time")
    where = house.add_mutually_exclusive_group()
    where.add_argument("--steuerbox", metavar="HOST:PORT", help="a Steuerbox dials the HEMS here")
    where.add_argument(
        "--steuerbox-listen",
        metavar="PORT",
        type=int,
        help="a Steuerbox listens here for the HEMS to dial",
    )
    trust = house.add_mutually_exclusive_group()
    trust.add_argument("--trust", metavar="SKI", help="the HEMS's SKI the box trusts")
    trust.add_argument(
        "--accept-first",
        action="store_true",
        help="trust the first peer (the default without --trust; loopback only)",
    )
    house.add_argument(
        "--identity",
        type=Path,
        default=default_identity(),
        help="the box's identity file (default ~/.emstest/steuerbox.pem)",
    )
    house.add_argument("--limit", type=float, metavar="KW", help="write this limit once ready")
    house.set_defaults(run=_house)

    ski = commands.add_parser(
        "ski", help="print the Steuerbox's SKI (making its identity if absent)"
    )
    ski.add_argument(
        "--identity",
        type=Path,
        default=default_identity(),
        help="the box's identity file (default ~/.emstest/steuerbox.pem)",
    )
    ski.set_defaults(run=_ski)
    return top


def main(argv: list[str] | None = None) -> int:
    args = parser().parse_args(argv)
    return args.run(args)
