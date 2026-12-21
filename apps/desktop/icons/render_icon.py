"""Render the Apollo executable icons from the in-app Apollo mark (standard library only).

The mark has one source: its geometry in `ui/js/dom.js`, stroke widths in `ui/app.css` and the
colours of the Light theme in `ui/tokens.css`. Desktop `apollo.exe` keeps the orange sunrise in
`icon.ico`. The runner `apollo-runner.exe` uses the same tile and sunrise on a slate field with a
second horizon in `apps/cli/icons/apollo-runner.ico`, so it differs in shape as well as colour.
After changing any source, run

    python apps/desktop/icons/render_icon.py          # rewrite both icons
    python apps/desktop/icons/render_icon.py --check  # fail when an icon is out of date or illegible

`--png DIR` also writes each frame as a PNG for inspection. `--verify-exe VARIANT EXE` fails unless
the first icon group embedded in EXE is exactly that variant (Windows only).
"""

import math
import re
import struct
import sys
import zlib
from pathlib import Path

DESKTOP = Path(__file__).resolve().parent.parent
REPO = DESKTOP.parent.parent
# Icon file, colour token and any horizon added to the mark, per executable.
VARIANTS = {
    "desktop": (DESKTOP / "icons" / "icon.ico", "--brand", ()),
    "runner": (REPO / "apps" / "cli" / "icons" / "apollo-runner.ico", "--text-2", ("M9.5 26.5h13",)),
}
# 100-200 % sizes of the title bar, taskbar and Explorer; 256 is the large Explorer view.
SIZES = (16, 20, 24, 32, 40, 48, 64, 96, 256)
# Frames up to this size snap each horizon to whole pixels so that it stays a solid line.
HINTED = 48
SAMPLES = 8  # per pixel and axis
# Explorer small and medium icons, where every horizon must stay a separate line.
LEGIBLE = (16, 32)


def source(name):
    return (DESKTOP / "ui" / name).read_text(encoding="utf-8")


def found(pattern, text, what):
    match = re.search(pattern, text)
    if not match:
        raise SystemExit(f"render_icon: cannot read {what}")
    return match.group(1)


def mark(variant):
    """Field colour, corner radius, sun (cx, cy, r) and stroked segments, in 32-unit space."""
    _, token, extra = VARIANTS[variant]
    dom, css = source("js/dom.js"), source("app.css")
    colour = found(rf":root\s*\{{[^}}]*?{re.escape(token)}:\s*#([0-9A-Fa-f]{{6}});", source("tokens.css"), token)
    radius = float(found(r'"rect",\s*\{[^}]*rx:\s*"([\d.]+)"', dom, "the tile radius"))
    paths = {kind: found(rf'class:\s*"{kind}",\s*d:\s*"([^"]+)"', dom, f"the {kind} path")
             for kind in ("sun", "horizon", "ray")}
    paths["horizon"] += "".join(extra)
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


def render(variant, size):
    """One frame as top-down RGBA rows."""
    colour, radius, (cx, cy, r), strokes = mark(variant)
    scale = size / 32
    shift, shapes = None, []
    for kind, ((ax, ay), (bx, by)), width in strokes:
        offset = shift or 0.0
        if kind == "horizon" and size <= HINTED:
            pixels = max(1, round(width * scale))
            top = round(ay * scale - pixels / 2)
            offset = (top + pixels / 2) / scale - ay
            width = pixels / scale
        elif kind == "ray" and size <= HINTED:
            width = max(width, 1.5 / scale)  # a 1 px ray fades into the tile
        if shift is None and kind == "horizon":
            shift = offset  # the sun and rays move with the first horizon
        shapes.append((((ax, ay + offset), (bx, by + offset)), width / 2))
    cy += shift or 0.0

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


def legibility(variant, size, rows):
    """Problems with the horizons down the centre column, which must stay separate solid lines."""
    colour, _, _, strokes = mark(variant)
    horizons = sum(kind == "horizon" for kind, _, _ in strokes)
    base, column = sum(colour), size // 2
    lit = [(sum(row[column * 4 : column * 4 + 3]) - base) / (765 - base) for row in rows]
    runs, start = [], None
    for index, value in enumerate(lit + [0.0]):
        if value >= 0.5 and start is None:
            start = index
        elif value < 0.5 and start is not None:
            runs.append((start, index))
            start = None
    # The rays, the sun standing on the first horizon, then each further horizon.
    if len(runs) != horizons + 1:
        return [f"{variant} {size}px: {len(runs)} lit runs down the centre, expected {horizons + 1}"]
    problems = []
    for (_, end), (begin, last) in zip(runs[1:], runs[2:]):
        if min(lit[end:begin]) > 0.2:
            problems.append(f"{variant} {size}px: horizons {end - 1} and {begin} are not separated")
        if max(lit[begin:last]) < 0.9:
            problems.append(f"{variant} {size}px: the horizon at row {begin} is not solid")
    return problems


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


def frames_of(data):
    """(width, image) of each frame in an .ico file, in directory order."""
    _, _, count = struct.unpack_from("<HHH", data)
    result = []
    for index in range(count):
        width, _, _, _, _, _, length, offset = struct.unpack_from("<BBBBHHII", data, 6 + 16 * index)
        result.append((width, data[offset : offset + length]))
    return result


def embedded(exe):
    """(width, image) of each frame of the first icon group in a PE image, the one Explorer shows."""
    import ctypes
    from ctypes import wintypes

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.LoadLibraryExW.argtypes = (wintypes.LPCWSTR, wintypes.HANDLE, wintypes.DWORD)
    kernel.LoadLibraryExW.restype = wintypes.HMODULE
    kernel.FindResourceW.argtypes = (wintypes.HMODULE, ctypes.c_void_p, ctypes.c_void_p)
    kernel.FindResourceW.restype = ctypes.c_void_p
    kernel.LoadResource.argtypes = (wintypes.HMODULE, ctypes.c_void_p)
    kernel.LoadResource.restype = ctypes.c_void_p
    kernel.LockResource.argtypes = (ctypes.c_void_p,)
    kernel.LockResource.restype = ctypes.c_void_p
    kernel.SizeofResource.argtypes = (wintypes.HMODULE, ctypes.c_void_p)
    kernel.SizeofResource.restype = wintypes.DWORD
    kernel.FreeLibrary.argtypes = (wintypes.HMODULE,)
    callback_type = ctypes.WINFUNCTYPE(
        wintypes.BOOL, wintypes.HMODULE, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p
    )
    kernel.EnumResourceNamesW.argtypes = (wintypes.HMODULE, ctypes.c_void_p, callback_type, ctypes.c_void_p)
    rt_icon, rt_group_icon = 3, 14

    module = kernel.LoadLibraryExW(str(exe), None, 0x2 | 0x20)  # as a data file and image resource
    if not module:
        raise SystemExit(f"render_icon: cannot load {exe} (error {ctypes.get_last_error()})")
    try:

        def read(name, kind):
            found_ = kernel.FindResourceW(module, name, kind)
            if not found_:
                raise SystemExit(f"render_icon: {exe} lacks resource {name} of type {kind}")
            pointer = kernel.LockResource(kernel.LoadResource(module, found_))
            return ctypes.string_at(pointer, kernel.SizeofResource(module, found_))

        groups = []

        def first(_module, _kind, name, _param):
            groups.append(read(name, rt_group_icon))
            return False

        kernel.EnumResourceNamesW(module, rt_group_icon, callback_type(first), None)
        if not groups:
            raise SystemExit(f"render_icon: {exe} has no icon resource")
        group = groups[0]
        _, _, count = struct.unpack_from("<HHH", group)
        result = []
        for index in range(count):
            width, *_, ident = struct.unpack_from("<BBBBHHIH", group, 6 + 14 * index)
            result.append((width, read(ident, rt_icon)))
        return result
    finally:
        kernel.FreeLibrary(module)


def build(variant):
    rendered = [(size, render(variant, size)) for size in SIZES]
    data = ico([(size, png(size, rows) if size == 256 else dib(size, rows)) for size, rows in rendered])
    return rendered, data


def main(arguments):
    if "--verify-exe" in arguments:
        at = arguments.index("--verify-exe")
        variant, exe = arguments[at + 1], Path(arguments[at + 2])
        expected = frames_of(VARIANTS[variant][0].read_bytes())
        if sorted(embedded(exe)) != sorted(expected):
            raise SystemExit(f"{exe.name} does not embed the {variant} icon as its first icon group")
        print(f"{exe.name} embeds the {variant} icon: frames {', '.join(str(w or 256) for w, _ in expected)}")
        return
    problems = []
    for variant, (path, _, _) in VARIANTS.items():
        rendered, data = build(variant)
        for size, rows in rendered:
            if size in LEGIBLE:
                problems += legibility(variant, size, rows)
        if "--png" in arguments:
            folder = Path(arguments[arguments.index("--png") + 1])
            folder.mkdir(parents=True, exist_ok=True)
            for size, rows in rendered:
                (folder / f"{path.stem}-{size}.png").write_bytes(png(size, rows))
        if "--check" in arguments:
            if not path.is_file() or path.read_bytes() != data:
                problems.append(f"{path.name} is out of date: run python apps/desktop/icons/render_icon.py")
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        print(f"wrote {path.name}: {len(data)} bytes, frames {', '.join(map(str, SIZES))}")
    if problems:
        raise SystemExit("\n".join(problems))
    if "--check" in arguments:
        print("icons match the mark and keep their horizons legible at 16 and 32 px")


if __name__ == "__main__":
    main(sys.argv[1:])
