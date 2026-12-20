#!/usr/bin/env python3
"""Draw the application icon and write the PNGs, mindset.ico and mindset.res.

No dependencies; run it again only to change the icon. The macOS .icns is
made from icon.png by macos.sh. mindset.res is a compiled Windows resource
holding the same pictures as mindset.ico (build.rs links it into the .exe).
"""
import struct
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent

# The picture: the front of a Mindset (monitor, disk unit on top of the main
# unit, keyboard) as 64x64 pixel art on a rounded tile.
N = 64
LIGHT, CASE, SHADE, DARK, SLOT = (
    (246, 243, 230), (222, 217, 198), (184, 178, 158), (134, 129, 114), (44, 42, 40))
LOGO = {
    "M": ["#...#", "##.##", "#.#.#", "#.#.#", "#...#", "#...#", "#...#"],
    "I": ["#"] * 7,
    "N": ["#..#", "##.#", "##.#", "#.##", "#.##", "#..#", "#..#"],
    "D": ["###.", "#..#", "#..#", "#..#", "#..#", "#..#", "###."],
    "S": ["###", "#..", "#..", "###", "..#", "..#", "###"],
    "E": ["###", "#..", "#..", "###", "#..", "#..", "###"],
    "T": ["###", ".#.", ".#.", ".#.", ".#.", ".#.", ".#."],
}


def picture():
    art = {}

    def rect(x0, y0, x1, y1, c):
        """Fill columns x0-x1 and rows y0-y1 (both ends included)."""
        for y in range(y0, y1 + 1):
            for x in range(x0, x1 + 1):
                art[x, y] = c

    def case(x0, y0, x1, y1):
        """A plastic box lit from the top left."""
        rect(x0, y0, x1, y1, CASE)
        rect(x0, y0, x1, y0, LIGHT)
        rect(x0, y0, x0, y1, LIGHT)
        rect(x1, y0 + 1, x1, y1, SHADE)
        rect(x0, y1, x1, y1, SHADE)

    # Monitor: bezel, dark tube and the start-up logo.
    case(13, 8, 50, 29)
    for x in (13, 50):
        del art[x, 8], art[x, 29]
    rect(15, 10, 48, 26, SHADE)
    rect(16, 11, 48, 26, LIGHT)
    rect(16, 11, 47, 25, (16, 24, 30))
    rect(17, 12, 24, 12, (44, 60, 70))
    rect(17, 13, 17, 15, (44, 60, 70))
    rect(16, 28, 22, 28, DARK)
    rect(44, 28, 45, 28, (90, 200, 90))
    x = 17
    for n, ch in enumerate("MINDSET"):
        for r, line in enumerate(LOGO[ch]):
            for k, dot in enumerate(line):
                if dot == "#":
                    art[x + k + 1, 16 + r] = (14, 58, 46)
        x += len(LOGO[ch][0]) + 1
    x = 17
    for n, ch in enumerate("MINDSET"):
        for r, line in enumerate(LOGO[ch]):
            for k, dot in enumerate(line):
                if dot == "#":
                    art[x + k, 15 + r] = (64, 226, 120) if n < 4 else (236, 226, 70)
        x += len(LOGO[ch][0]) + 1
    rect(18, 30, 45, 30, DARK)

    def notch(x, y0, y1):
        """The half-round finger hollows over every slot."""
        rect(x, y0, x + 3, y1, SHADE)
        rect(x, y0, x, y1, DARK)
        rect(x + 3, y0, x + 3, y1, LIGHT)

    # Disk unit: two drives with their levers.
    case(9, 31, 54, 38)
    for x in (11, 37):
        notch(x + 6, 31, 38)
        rect(x, 35, x + 15, 35, SLOT)
        rect(x + 2, 33, x + 6, 33, LIGHT)
        rect(x + 2, 34, x + 6, 34, DARK)
        art[x + 6, 33] = (214, 60, 50)
        rect(x, 37, x + 1, 37, DARK)
    # Main unit: two cartridge doors, lamps and the name plate.
    case(9, 39, 54, 46)
    for x in (12, 26):
        notch(x + 4, 39, 46)
        rect(x, 41, x + 11, 44, DARK)
        rect(x, 41, x + 10, 43, LIGHT)
        rect(x + 1, 42, x + 10, 43, CASE)
    art[10, 44] = (230, 70, 50)
    art[40, 44] = (90, 200, 90)
    art[42, 44] = (236, 190, 60)
    rect(45, 42, 52, 42, DARK)
    rect(49, 43, 52, 43, DARK)
    rect(11, 47, 52, 47, (20, 22, 36))

    # Keyboard: function keys, main block and cursor pad.
    case(9, 49, 54, 56)
    rect(10, 50, 53, 55, SHADE)
    for r, y in enumerate((50, 52, 54)):
        for x in range(11, 53, 2):
            if x in (41, 43) or (r == 0 and x in (21, 23, 33, 35)):
                rect(x, y, x + 1, y, CASE)
            else:
                art[x, y] = LIGHT
                art[x, y + 1] = DARK
    rect(17, 54, 35, 54, LIGHT)
    rect(17, 55, 35, 55, DARK)
    art[51, 50] = (214, 60, 50)
    return {(x, y - 2): c for (x, y), c in art.items()}


ART = picture()


def box(x, y, x0, y0, x1, y1, r):
    """Distance to a rounded box (negative inside)."""
    dx = max(x0 + r - x, x - (x1 - r), 0)
    dy = max(y0 + r - y, y - (y1 - r), 0)
    return (dx * dx + dy * dy) ** 0.5 - r


def draw(n):
    # Whole pixels where the size allows it, otherwise the average.
    sub = 1 if n % N == 0 else 8
    rows = []
    for j in range(n):
        row = bytearray([0])
        back = (74 - 40 * j / n, 92 - 48 * j / n, 150 - 70 * j / n)
        for i in range(n):
            edge = box((i + 0.5) / n, (j + 0.5) / n, 0.07, 0.07, 0.93, 0.93, 0.19)
            alpha = min(max(0.5 - edge * n, 0), 1)
            sums = [0, 0, 0]
            for sy in range(sub):
                for sx in range(sub):
                    x = int((i + (sx + 0.5) / sub) * N / n)
                    y = int((j + (sy + 0.5) / sub) * N / n)
                    c = ART.get((x, y), back)
                    for k in range(3):
                        sums[k] += c[k]
            row += bytes(round(v / sub**2) for v in sums) + bytes([round(255 * alpha)])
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
(HERE / "icon-256.png").write_bytes(draw(256))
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
