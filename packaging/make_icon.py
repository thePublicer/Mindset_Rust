#!/usr/bin/env python3
"""Draw the application icon and write icon.png, mindset.ico and mindset.res.

No dependencies; run it again only to change the icon. The macOS .icns is
made from icon.png by macos.sh. mindset.res is a compiled Windows resource
holding the same pictures as mindset.ico (build.rs links it into the .exe).
"""
import struct
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
M = ["#...#", "##.##", "#.#.#", "#...#", "#...#"]
STRIPES = [(255, 92, 92), (255, 160, 64), (255, 220, 80), (96, 214, 128), (84, 160, 255)]


def box(x, y, x0, y0, x1, y1, r):
    """Distance to a rounded box (negative inside)."""
    dx = max(x0 + r - x, x - (x1 - r), 0)
    dy = max(y0 + r - y, y - (y1 - r), 0)
    return (dx * dx + dy * dy) ** 0.5 - r


def draw(n):
    px = 1 / n
    rows = []
    for j in range(n):
        row = bytearray([0])
        for i in range(n):
            x, y = (i + 0.5) * px, (j + 0.5) * px

            def over(c, d, under):
                a = min(max(0.5 - d / px, 0), 1)
                return tuple(c[k] * a + under[k] * (1 - a) for k in range(3))

            edge = box(x, y, 0.09, 0.09, 0.91, 0.91, 0.185)
            alpha = min(max(0.5 - edge / px, 0), 1)
            c = (58 - 26 * y, 64 - 28 * y, 96 - 40 * y)
            c = over((14, 16, 28), box(x, y, 0.18, 0.2, 0.82, 0.72, 0.05), c)
            for r, line in enumerate(M):
                for k, ch in enumerate(line):
                    if ch == "#":
                        x0, y0 = 0.28 + k * 0.088, 0.25 + r * 0.084
                        c = over(STRIPES[r], box(x, y, x0, y0, x0 + 0.09, y0 + 0.074, 0.006), c)
            c = over((150, 160, 190), box(x, y, 0.3, 0.79, 0.7, 0.82, 0.015), c)
            row += bytes(round(v) for v in (*c, 255 * alpha))
        rows.append(bytes(row))
    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))

    head = struct.pack(">IIBBBBB", n, n, 8, 6, 0, 0, 0)
    data = zlib.compress(b"".join(rows), 9)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", data) + chunk(b"IEND", b"")


def resource(kind, name, data):
    head = struct.pack("<IIHHHHIHHII", len(data), 32, 0xFFFF, kind, 0xFFFF, name, 0, 0x1010, 0x409, 0, 0)
    return head + data + b"\0" * (-len(data) % 4)


(HERE / "icon.png").write_bytes(draw(1024))
sizes = [16, 32, 48, 256]
pngs = [draw(n) for n in sizes]
ico = struct.pack("<HHH", 0, 1, len(sizes))
group = ico
at = 6 + 16 * len(sizes)
for i, (n, p) in enumerate(zip(sizes, pngs)):
    entry = struct.pack("<BBBBHHI", n % 256, n % 256, 0, 0, 1, 32, len(p))
    ico += entry + struct.pack("<I", at)
    group += entry + struct.pack("<H", i + 1)
    at += len(p)
(HERE / "mindset.ico").write_bytes(ico + b"".join(pngs))
res = struct.pack("<IIHHHHIHHII", 0, 32, 0xFFFF, 0, 0xFFFF, 0, 0, 0, 0, 0, 0)
for i, p in enumerate(pngs):
    res += resource(3, i + 1, p)
(HERE / "mindset.res").write_bytes(res + resource(14, 1, group))
