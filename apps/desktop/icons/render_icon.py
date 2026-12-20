"""Render `icon.ico` from the in-app Apollo mark (standard library only).

The mark has one source: its geometry in `ui/js/dom.js`, stroke widths in `ui/app.css` and the
brand colour of the Light theme in `ui/tokens.css`. After changing any of them, run

    python apps/desktop/icons/render_icon.py          # rewrite icon.ico
    python apps/desktop/icons/render_icon.py --check  # fail when icon.ico is out of date

`--png DIR` also writes each frame as a PNG for inspection.
"""

import math
import re
import struct
import sys
import zlib
from pathlib import Path

DESKTOP = Path(__file__).resolve().parent.parent
ICO = DESKTOP / "icons" / "icon.ico"
# 100-200 % sizes of the title bar, taskbar and Explorer; 256 is the large Explorer view.
SIZES = (16, 20, 24, 32, 40, 48, 64, 96, 256)
# Frames up to this size snap the horizon to whole pixels so that it stays a solid line.
HINTED = 48
SAMPLES = 8  # per pixel and axis


def source(name):
    return (DESKTOP / "ui" / name).read_text(encoding="utf-8")


def found(pattern, text, what):
    match = re.search(pattern, text)
    if not match:
        raise SystemExit(f"render_icon: cannot read {what}")
    return match.group(1)


def mark():
    """Brand colour, corner radius, sun (cx, cy, r) and stroked segments, in 32-unit space."""
    dom, css = source("js/dom.js"), source("app.css")
    colour = found(r":root\s*\{[^}]*?--brand:\s*#([0-9A-Fa-f]{6});", source("tokens.css"), "--brand")
    radius = float(found(r'"rect",\s*\{[^}]*rx:\s*"([\d.]+)"', dom, "the tile radius"))
    paths = {kind: found(rf'class:\s*"{kind}",\s*d:\s*"([^"]+)"', dom, f"the {kind} path")
             for kind in ("sun", "horizon", "ray")}
    # The sun is the upper half disc: M x y a r r 0 0 1 2r 0 z
    x, y, r = found(r"^M([\d.]+ [\d.]+a[\d.]+) ", paths["sun"], "the sun arc").replace("a", " ").split()
    sun = (float(x) + float(r), float(y), float(r))
    strokes = []
    for kind in ("horizon", "ray"):
        width = float(found(rf"\.mark \.{kind} \{{[^}}]*stroke-width:\s*([\d.]+)", css, f"the {kind} width"))
        for segment in segments(paths[kind]):
            strokes.append((kind, segment, width))
    return tuple(bytes.fromhex(colour)), radius, sun, strokes


def segments(path):
    """Straight segments of a path written with M, h, v and l."""
    point, result = (0.0, 0.0), []
    for command, arguments in re.findall(r"([A-Za-z])([^A-Za-z]*)", path):
        values = [float(v) for v in re.findall(r"-?(?:\d+(?:\.\d*)?|\.\d+)", arguments)]
        if command == "M":
            point = (values[0], values[1])
            continue
        if command == "h":
            end = (point[0] + values[0], point[1])
        elif command == "v":
            end = (point[0], point[1] + values[0])
        elif command == "l":
            end = (point[0] + values[0], point[1] + values[1])
        else:
            raise SystemExit(f"render_icon: unsupported path command {command}")
        result.append((point, end))
        point = end
    return result


def near(px, py, segment, half):
    (ax, ay), (bx, by) = segment
    dx, dy = bx - ax, by - ay
    t = max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)))
    return math.hypot(px - ax - t * dx, py - ay - t * dy) <= half


def render(size):
    """One frame as top-down RGBA rows."""
    colour, radius, (cx, cy, r), strokes = mark()
    scale = size / 32
    shift, horizon_width = 0.0, None
    if size <= HINTED:
        (_, ((_, y), _), width) = next(s for s in strokes if s[0] == "horizon")
        pixels = max(1, round(width * scale))
        top = round(y * scale - pixels / 2)
        shift = (top + pixels / 2) / scale - y  # the sun and rays move with the horizon
        horizon_width = pixels / scale
    shapes = []
    for kind, ((ax, ay), (bx, by)), width in strokes:
        if kind == "horizon" and horizon_width:
            width = horizon_width
        elif kind == "ray" and size <= HINTED:
            width = max(width, 1.5 / scale)  # a 1 px ray fades into the tile
        shapes.append((((ax, ay + shift), (bx, by + shift)), width / 2))
    cy += shift

    def white(x, y):
        if y <= cy and math.hypot(x - cx, y - cy) <= r:
            return True
        return any(near(x, y, segment, half) for segment, half in shapes)

    def inside(x, y):
        return math.hypot(x - min(max(x, radius), 32 - radius), y - min(max(y, radius), 32 - radius)) <= radius

    rows = []
    for row in range(size):
        line = bytearray()
        for column in range(size):
            covered = lit = 0
            for j in range(SAMPLES):
                y = (row + (j + 0.5) / SAMPLES) / scale
                for i in range(SAMPLES):
                    x = (column + (i + 0.5) / SAMPLES) / scale
                    if inside(x, y):
                        covered += 1
                        lit += white(x, y)
            if covered:
                mix = lit / covered
                line += bytes(round(c + (255 - c) * mix) for c in colour)
            else:
                line += b"\0\0\0"
            line.append(round(255 * covered / SAMPLES**2))
        rows.append(bytes(line))
    return rows


def png(size, rows):
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    body = zlib.compress(b"".join(b"\0" + row for row in rows), 9)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", body) + chunk(b"IEND", b"")


def dib(size, rows):
    """A 32-bit icon bitmap: header with doubled height, bottom-up BGRA, then the 1-bit mask."""
    header = struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, 0, 0, 0, 0, 0)
    pixels, mask = bytearray(), bytearray()
    for row in reversed(rows):
        bits = bytearray((size + 31) // 32 * 4)
        for x in range(size):
            red, green, blue, alpha = row[x * 4 : x * 4 + 4]
            pixels += bytes((blue, green, red, alpha))
            if not alpha:
                bits[x // 8] |= 0x80 >> (x % 8)
        mask += bits
    return header + bytes(pixels) + bytes(mask)


def ico(frames):
    directory = struct.pack("<HHH", 0, 1, len(frames))
    offset, body = 6 + 16 * len(frames), b""
    for size, data in frames:
        directory += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
        body += data
    return directory + body


def main(arguments):
    rendered = [(size, render(size)) for size in SIZES]
    data = ico([(size, png(size, rows) if size == 256 else dib(size, rows)) for size, rows in rendered])
    if "--png" in arguments:
        folder = Path(arguments[arguments.index("--png") + 1])
        folder.mkdir(parents=True, exist_ok=True)
        for size, rows in rendered:
            (folder / f"icon-{size}.png").write_bytes(png(size, rows))
    if "--check" in arguments:
        if not ICO.is_file() or ICO.read_bytes() != data:
            raise SystemExit("icon.ico is out of date: run python apps/desktop/icons/render_icon.py")
        print("icon.ico matches the mark")
        return
    ICO.write_bytes(data)
    print(f"wrote {ICO.name}: {len(data)} bytes, frames {', '.join(map(str, SIZES))}")


if __name__ == "__main__":
    main(sys.argv[1:])
