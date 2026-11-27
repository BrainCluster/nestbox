"""Nestbox's boot animation (card R7): a nest box that fades in, then three
dots that pulse under it until the guest has booted. Drawn here, without
image libraries, into a bootanimation.zip in the format of AOSP 7.1's
frameworks/base/cmds/bootanimation (desc.txt, one folder of PNG frames per
part, stored uncompressed). guest/build.sh runs it before make.

Usage: make.py OUT.zip
"""
import math
import struct
import sys
import zlib
import zipfile

SIZE = 256
FPS = 20
SS = 3  # supersampling per axis, for smooth edges
BG = (0x10, 0x14, 0x18)
FG = (0x4f, 0xb3, 0xa9)
HOLE = (0x10, 0x14, 0x18)
DOT = (0x8a, 0x96, 0xa0)


def png(rgb_rows) -> bytes:
    """An 8-bit RGB PNG of the rows (each a bytes of width*3)."""
    h = len(rgb_rows)
    w = len(rgb_rows[0]) // 3
    raw = b"".join(b"\0" + r for r in rgb_rows)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def coverage(inside) -> list:
    """Per pixel, the fraction of samples for which inside(x, y) holds."""
    out = []
    for py in range(SIZE):
        row = []
        for px in range(SIZE):
            n = 0
            for sy in range(SS):
                for sx in range(SS):
                    if inside(px + (sx + 0.5) / SS, py + (sy + 0.5) / SS):
                        n += 1
            row.append(n / (SS * SS))
        out.append(row)
    return out


# The nest box: a body under a roof, and a round entrance hole.
CX = SIZE / 2


def in_house(x, y):
    body = 78 <= x <= 178 and 104 <= y <= 196
    # Roof: a triangle from (64, 110) over the apex (128, 52) to (192, 110).
    roof = 52 <= y <= 110 and abs(x - CX) <= (y - 52) * (64 / 58)
    return body or roof


def in_hole(x, y):
    return (x - CX) ** 2 + (y - 136) ** 2 <= 17 ** 2


def dot_center(i):
    return (CX - 24 + 24 * i, 226)


def in_dot(i):
    cx, cy = dot_center(i)
    return lambda x, y: (x - cx) ** 2 + (y - cy) ** 2 <= 6 ** 2


def mix(a, b, t):
    return tuple(round(a[k] + (b[k] - a[k]) * t) for k in range(3))


def frame(house_alpha, dot_levels, house, hole, dots):
    rows = []
    for y in range(SIZE):
        r = bytearray()
        for x in range(SIZE):
            c = BG
            a = house[y][x] * house_alpha
            if a:
                c = mix(c, FG, a)
                h = hole[y][x] * house_alpha
                if h:
                    c = mix(c, HOLE, h)
            for i, lvl in enumerate(dot_levels):
                d = dots[i][y][x] * lvl
                if d:
                    c = mix(c, DOT, d)
            r += bytes(c)
        rows.append(bytes(r))
    return png(rows)


def main() -> None:
    out = sys.argv[1]
    house, hole = coverage(in_house), coverage(in_hole)
    dots = [coverage(in_dot(i)) for i in range(3)]
    files = {"desc.txt": f"{SIZE} {SIZE} {FPS}\np 1 0 part0 #{'%02x%02x%02x' % BG}\n"
                         f"p 0 0 part1 #{'%02x%02x%02x' % BG}\n".encode()}
    # part0: half a second of fade-in.
    n0 = FPS // 2
    for i in range(n0):
        t = (i + 1) / n0
        files[f"part0/{i:03d}.png"] = frame(t * t * (3 - 2 * t), [0.25] * 3, house, hole, dots)
    # part1: the dots pulse in turn, one second per cycle, looped.
    for i in range(FPS):
        ph = i / FPS
        lv = [0.25 + 0.75 * max(0.0, math.cos(2 * math.pi * (ph - k / 3))) ** 2 for k in range(3)]
        files[f"part1/{i:03d}.png"] = frame(1.0, lv, house, hole, dots)
    with zipfile.ZipFile(out, "w", zipfile.ZIP_STORED) as z:
        for name in sorted(files, key=lambda n: (n != "desc.txt", n)):
            info = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_STORED
            z.writestr(info, files[name])
    print(f"make.py: {out}, {len(files) - 1} frames")


if __name__ == "__main__":
    main()
