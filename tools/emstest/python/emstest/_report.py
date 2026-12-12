"""How evidence is written down: for a failure message and for a terminal."""

from __future__ import annotations

import re
from collections.abc import Iterable, Sequence
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from .house import Reading, Write
    from .steuerbox import Event

# ANSI/VT escape sequences (CSI, OSC and two-byte ESC forms), then any C0 or C1
# control except tab and newline. Text from a HEMS (an error description, a
# device name) is printed with these removed, so it cannot move the cursor,
# rewrite the status line or set the terminal's title [SR-006].
_ESCAPES = re.compile(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[@-Z\\-_])")
_CONTROLS = re.compile(r"[\x00-\x08\x0b-\x1f\x7f-\x9f]")


def printable(text: str) -> str:
    """``text`` without terminal control sequences or control characters."""
    return _CONTROLS.sub("", _ESCAPES.sub("", text))


def readings(rows: Sequence[Reading], *, last: int = 8, around: int | None = None) -> str:
    """The last ``last`` readings, one per line; with ``around``, the readings
    leading up to that index and just after it, marked ``▶``."""
    if not rows:
        return "    (no readings)"
    if around is None:
        start, end = max(len(rows) - last, 0), len(rows)
    else:
        start = max(around - (last - 2), 0)
        end = min(around + 2, len(rows))
    lines = [f"  {'▶' if i == around else ' '} {rows[i]}" for i in range(start, end)]
    if start:
        lines.insert(0, f"    … {start} earlier readings")
    if end < len(rows):
        lines.append(f"    … {len(rows) - end} later readings")
    return "\n".join(lines)


def writes(rows: Sequence[Write], *, last: int = 6) -> str:
    """The last ``last`` writes the HEMS made."""
    if not rows:
        return "    (the HEMS wrote nothing)"
    shown = rows[-last:]
    lines = [f"    {w}" for w in shown]
    if len(rows) > len(shown):
        lines.insert(0, f"    … {len(rows) - len(shown)} earlier writes")
    return "\n".join(lines)


def events(rows: Iterable[Event], *, last: int = 10) -> str:
    """The box's last events."""
    rows = list(rows)[-last:]
    if not rows:
        return "    (nothing happened)"
    return "\n".join(f"    {e}" for e in rows)
