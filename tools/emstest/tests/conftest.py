"""A Modbus TCP client from the standard library: the suite reads the
household the way any HEMS does, through its socket and nothing else."""

from __future__ import annotations

import itertools
import os
import socket
import struct
import tempfile

import pytest

BASE = 40_000

# The suite's boxes keep their identity here, never in the home directory.
os.environ["EMSTEST_IDENTITY"] = os.path.join(tempfile.mkdtemp(prefix="emstest-"), "box.pem")
_ids = itertools.count(1)


class Modbus:
    """One connection; ``read``/``write`` return the registers, or the
    exception code a device answered with."""

    def __init__(self, address: str) -> None:
        host, port = address.rsplit(":", 1)
        self.sock = socket.create_connection((host, int(port)), timeout=5)

    def close(self) -> None:
        self.sock.close()

    def _exchange(self, unit: int, pdu: bytes) -> bytes:
        tid = next(_ids) & 0xFFFF
        self.sock.sendall(struct.pack(">HHHB", tid, 0, len(pdu) + 1, unit) + pdu)
        header = self._exactly(7)
        _, _, length, _ = struct.unpack(">HHHB", header)
        return self._exactly(length - 1)

    def _exactly(self, n: int) -> bytes:
        data = b""
        while len(data) < n:
            chunk = self.sock.recv(n - len(data))
            if not chunk:
                raise ConnectionError("closed")
            data += chunk
        return data

    def read(self, unit: int, address: int, count: int) -> list[int] | int:
        reply = self._exchange(unit, struct.pack(">BHH", 3, address, count))
        if reply[0] & 0x80:
            return reply[1]
        return list(struct.unpack(f">{count}H", reply[2 : 2 + 2 * count]))

    def write(self, unit: int, address: int, values: list[int]) -> int:
        n = len(values)
        pdu = struct.pack(f">BHHB{n}H", 16, address, n, 2 * n, *values)
        reply = self._exchange(unit, pdu)
        return reply[1] if reply[0] & 0x80 else 0

    def models(self, unit: int) -> dict[int, int]:
        """Model id → address of its body, walking the chain."""
        assert self.read(unit, BASE, 2) == [0x5375, 0x6E53], "the SunS marker"
        found: dict[int, int] = {}
        at = BASE + 2
        while True:
            model, length = self.read(unit, at, 2)
            if model == 0xFFFF:
                return found
            found.setdefault(model, at + 2)
            at += 2 + length


def charge(kw: float) -> list[int]:
    """A model 704 watt-mode request for ``kw`` of charging; negative discharges.
    ``WSet`` counts discharge positive."""
    w = round(-kw * 1000) & 0xFFFF_FFFF
    return [1, 1, w >> 16, w & 0xFFFF]


def signed(word: int) -> int:
    return word - 0x10000 if word & 0x8000 else word


@pytest.fixture
def modbus():
    made: list[Modbus] = []

    def connect(address: str) -> Modbus:
        client = Modbus(address)
        made.append(client)
        return client

    yield connect
    for client in made:
        client.close()
