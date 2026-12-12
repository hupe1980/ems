"""What a failed test means.

``AssertionError`` (and :class:`HemsError`, a subclass) says the system under
test is wrong; ``ValueError`` says the test is; ``OSError`` says the machine
is (a port taken). pytest shows the first as a test failure, the others as
errors, which is the distinction a reader of a red run needs first.
"""

from __future__ import annotations

__all__ = ["HemsError", "LimitRefused", "NoAnswer", "NotConnected"]


class HemsError(AssertionError):
    """The HEMS under test did something it should not have, or nothing.

    ``evidence`` holds what the kit saw: readings, writes, protocol events.
    """

    def __init__(self, message: str, evidence: str = "") -> None:
        super().__init__(f"{message}\n\n{evidence}".rstrip())
        self.message = message
        self.evidence = evidence


class LimitRefused(HemsError):
    """The HEMS answered a limit write with a refusal (LPC NACK).

    ``error`` is the SPINE error number it sent: 7 is "command rejected".
    """

    def __init__(self, message: str, evidence: str = "", *, error: int = 0) -> None:
        super().__init__(message, evidence)
        self.error = error


class NoAnswer(HemsError):
    """The HEMS did not answer in time."""


class NotConnected(HemsError):
    """The box has no SHIP session with a Controllable System to write to."""
