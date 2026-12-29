"""Writes a placeholder 64x64 server-icon.png (stdlib only). Replace it with your own art.

    python bench/make_icon.py [output.png]
"""

import struct
import sys
import zlib
from pathlib import Path


def chunk(kind: bytes, data: bytes) -> bytes:
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)


def pixel(x: int, y: int) -> tuple[int, int, int, int]:
    # Rounded dark tile with a blocky "K".
    cx, cy = min(x, 63 - x), min(y, 63 - y)
    if cx < 4 and cy < 4 and (4 - cx) ** 2 + (4 - cy) ** 2 > 16:
        return (0, 0, 0, 0)
    bx, by = x // 8, y // 8
    k = {(2, 1), (2, 2), (2, 3), (2, 4), (2, 5), (2, 6), (3, 3), (3, 4), (4, 2), (4, 5), (5, 1), (5, 6)}
    if (bx, by) in k:
        return (90, 200, 255, 255)
    shade = 30 + (x + y) // 6
    return (shade // 2, shade // 2 + 6, shade, 255)


def main() -> None:
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parent.parent / "server-icon.png"
    raw = b"".join(b"\x00" + b"".join(bytes(pixel(x, y)) for x in range(64)) for y in range(64))
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 64, 64, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
    out.write_bytes(png)
    print(f"wrote {out} ({len(png)} bytes)")


if __name__ == "__main__":
    main()
