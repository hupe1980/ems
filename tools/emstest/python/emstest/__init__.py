"""emstest: test a home energy manager against a household and a grid operator.

A :class:`House` is an inverter, a battery and the connection meter as SunSpec
devices over Modbus TCP, running ems's physics. A :class:`Steuerbox` is the
network operator's control box, sending § 14a limits over EEBUS LPC. Point any
HEMS at them, then assert on what the household did::

    import emstest as et

    with et.House(sun_kw=6, load_kw=1) as house:
        ...                                    # the HEMS reads and commands house.address
        house.assert_import_at_most(4.2, within=15, hold=60)

``AssertionError`` (:class:`HemsError`) means the HEMS is wrong, ``ValueError``
means the test is.
"""

from ._native import __version__, sunspec_offset
from .errors import HemsError, LimitRefused, NoAnswer, NotConnected
from .house import DEVICES, House, Reading, Write
from .steuerbox import Acknowledgement, Event, Steuerbox

__all__ = [
    "DEVICES",
    "Acknowledgement",
    "Event",
    "HemsError",
    "House",
    "LimitRefused",
    "NoAnswer",
    "NotConnected",
    "Reading",
    "Steuerbox",
    "Write",
    "__version__",
    "sunspec_offset",
]
