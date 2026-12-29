"""Minimal Minecraft server-list-ping client (handshake -> status -> ping/pong).

Works against any Java Edition server, so the same benchmarks can be run against
vanilla/Paper for comparison.
"""

from __future__ import annotations

import asyncio
import json
import socket
import struct
import sys
import time
from dataclasses import dataclass

DEFAULT_PROTOCOL = 770


def encode_varint(value: int) -> bytes:
    value &= 0xFFFFFFFF
    out = bytearray()
    while True:
        if value & ~0x7F == 0:
            out.append(value)
            return bytes(out)
        out.append((value & 0x7F) | 0x80)
        value >>= 7


def decode_varint(buf: bytes, pos: int = 0) -> tuple[int, int]:
    """Returns (value, new_pos). Raises ValueError if incomplete."""
    value = 0
    for i in range(5):
        if pos + i >= len(buf):
            raise ValueError("incomplete varint")
        b = buf[pos + i]
        value |= (b & 0x7F) << (7 * i)
        if not b & 0x80:
            if value & 0x80000000:
                value -= 1 << 32
            return value, pos + i + 1
    raise ValueError("varint too long")


def frame(packet_id: int, body: bytes = b"") -> bytes:
    data = encode_varint(packet_id) + body
    return encode_varint(len(data)) + data


def handshake(host: str, port: int, protocol: int = DEFAULT_PROTOCOL, next_state: int = 1) -> bytes:
    addr = host.encode()
    body = encode_varint(protocol) + encode_varint(len(addr)) + addr + struct.pack(">H", port) + encode_varint(next_state)
    return frame(0x00, body)


STATUS_REQUEST = frame(0x00)


def ping_request(payload: int) -> bytes:
    return frame(0x01, struct.pack(">q", payload))


@dataclass
class PingResult:
    status: dict
    total_ms: float  # connect -> pong received
    connect_ms: float  # TCP connect
    status_ms: float  # status request -> status response
    rtt_ms: float  # ping request -> pong


# SO_LINGER {on, 0 s}: close() sends RST instead of FIN, so neither side keeps the
# connection in TIME_WAIT. Lets a benchmark open 100k+ connections without filling
# the TCP table (and the ephemeral port range) and measuring that instead of the server.
_LINGER_ABORT = struct.pack("HH" if sys.platform == "win32" else "ii", 1, 0)


# ---------- blocking client (startup probing, smoke tests) ----------


def _recv_exact(sock: socket.socket, n: int) -> bytes:
    buf = bytearray()
    while len(buf) < n:
        chunk = sock.recv(n - len(buf))
        if not chunk:
            raise ConnectionError("connection closed early")
        buf += chunk
    return bytes(buf)


def _recv_varint(sock: socket.socket) -> int:
    raw = b""
    for _ in range(5):
        raw += _recv_exact(sock, 1)
        if not raw[-1] & 0x80:
            return decode_varint(raw)[0]
    raise ValueError("varint too long")


def _recv_frame(sock: socket.socket) -> tuple[int, bytes]:
    length = _recv_varint(sock)
    data = _recv_exact(sock, length)
    pid, pos = decode_varint(data)
    return pid, data[pos:]


def ping(
    host: str, port: int, timeout: float = 5.0, protocol: int = DEFAULT_PROTOCOL, abortive: bool = False
) -> PingResult:
    t0 = time.perf_counter()
    with socket.create_connection((host, port), timeout=timeout) as sock:
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        if abortive:
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, _LINGER_ABORT)
        t1 = time.perf_counter()
        sock.sendall(handshake(host, port, protocol) + STATUS_REQUEST)
        pid, body = _recv_frame(sock)
        t2 = time.perf_counter()
        if pid != 0x00:
            raise ValueError(f"expected status response, got 0x{pid:02x}")
        slen, pos = decode_varint(body)
        status = json.loads(body[pos : pos + slen].decode())
        payload = time.time_ns() & 0x7FFFFFFFFFFFFFFF
        sock.sendall(ping_request(payload))
        pid, body = _recv_frame(sock)
        t3 = time.perf_counter()
        if pid != 0x01 or struct.unpack(">q", body[:8])[0] != payload:
            raise ValueError("bad pong")
    return PingResult(status, (t3 - t0) * 1e3, (t1 - t0) * 1e3, (t2 - t1) * 1e3, (t3 - t2) * 1e3)


# ---------- asyncio client (load generation) ----------


async def _a_read_frame(reader: asyncio.StreamReader) -> tuple[int, bytes]:
    raw = b""
    for _ in range(5):
        raw += await reader.readexactly(1)
        if not raw[-1] & 0x80:
            break
    length = decode_varint(raw)[0]
    data = await reader.readexactly(length)
    pid, pos = decode_varint(data)
    return pid, data[pos:]


def _tune(writer: asyncio.StreamWriter, abortive: bool) -> None:
    sock = writer.get_extra_info("socket")
    if sock is None:
        return
    sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    if abortive:
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, _LINGER_ABORT)


async def _a_status(reader, writer, host: str, port: int, protocol: int, parse_json: bool) -> dict:
    writer.write(handshake(host, port, protocol) + STATUS_REQUEST)
    pid, body = await _a_read_frame(reader)
    if pid != 0x00:
        raise ValueError(f"expected status response, got 0x{pid:02x}")
    if not parse_json:
        return {}
    slen, pos = decode_varint(body)
    return json.loads(body[pos : pos + slen].decode())


async def _a_ping(reader, writer, payload: int) -> None:
    writer.write(ping_request(payload))
    pid, body = await _a_read_frame(reader)
    if pid != 0x01 or struct.unpack(">q", body[:8])[0] != payload:
        raise ValueError("bad pong")


async def aping(
    host: str, port: int, protocol: int = DEFAULT_PROTOCOL, parse_json: bool = False, abortive: bool = True
) -> PingResult:
    """One full server-list ping on a fresh connection, closed by the client after the pong
    (abortive=True: RST, no TIME_WAIT; False: normal FIN like a real client)."""
    t0 = time.perf_counter()
    reader, writer = await asyncio.open_connection(host, port)
    try:
        _tune(writer, abortive)
        t1 = time.perf_counter()
        status = await _a_status(reader, writer, host, port, protocol, parse_json)
        t2 = time.perf_counter()
        await _a_ping(reader, writer, 0x1234_5678_9ABC)
        t3 = time.perf_counter()
    finally:
        writer.close()
    return PingResult(status, (t3 - t0) * 1e3, (t1 - t0) * 1e3, (t2 - t1) * 1e3, (t3 - t2) * 1e3)


async def aconnect_only(host: str, port: int, abortive: bool = True) -> float:
    """TCP connect + close, no protocol: the raw network cost of one connection (ms)."""
    t0 = time.perf_counter()
    reader, writer = await asyncio.open_connection(host, port)
    _tune(writer, abortive)
    t1 = time.perf_counter()
    writer.close()
    return (t1 - t0) * 1e3


class PersistentPinger:
    """Handshake + status once, then any number of ping/pong round trips on one connection.
    The server answers repeated pings until its connection timeout closes the socket."""

    def __init__(self, host: str, port: int, protocol: int = DEFAULT_PROTOCOL, abortive: bool = True):
        self.host, self.port, self.protocol, self.abortive = host, port, protocol, abortive
        self.reader = self.writer = None
        self.payload = 0

    async def open(self) -> None:
        self.reader, self.writer = await asyncio.open_connection(self.host, self.port)
        _tune(self.writer, self.abortive)
        await _a_status(self.reader, self.writer, self.host, self.port, self.protocol, False)

    async def ping(self) -> float:
        """One round trip in ms."""
        self.payload += 1
        t0 = time.perf_counter()
        await _a_ping(self.reader, self.writer, self.payload)
        return (time.perf_counter() - t0) * 1e3

    def close(self) -> None:
        if self.writer is not None:
            self.writer.close()
            self.writer = None


if __name__ == "__main__":
    import argparse

    ap = argparse.ArgumentParser(description="Ping a Minecraft server once and print its status JSON.")
    ap.add_argument("host", nargs="?", default="127.0.0.1")
    ap.add_argument("port", nargs="?", type=int, default=25565)
    a = ap.parse_args()
    r = ping(a.host, a.port)
    st = dict(r.status)
    if "favicon" in st:
        st["favicon"] = st["favicon"][:40] + f"... ({len(r.status['favicon'])} chars)"
    print(json.dumps(st, indent=2, ensure_ascii=False))
    print(f"connect {r.connect_ms:.2f} ms | status {r.status_ms:.2f} ms | ping rtt {r.rtt_ms:.2f} ms | total {r.total_ms:.2f} ms")
