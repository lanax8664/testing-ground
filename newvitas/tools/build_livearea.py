"""Build default Vita LiveArea images when no local artwork has been supplied."""

from pathlib import Path
import struct
import sys
import zlib


GLYPHS = {
    "A": (2, 5, 7, 5, 5),
    "D": (6, 5, 5, 5, 6),
    "M": (5, 7, 7, 5, 5),
    "N": (5, 7, 7, 7, 5),
    "O": (2, 5, 5, 5, 2),
    "R": (6, 5, 6, 5, 5),
    "S": (3, 4, 2, 1, 6),
    "T": (7, 2, 2, 2, 2),
    "V": (5, 5, 5, 5, 2),
}


def chunk(tag, payload):
    return (
        struct.pack(">I", len(payload))
        + tag
        + payload
        + struct.pack(">I", zlib.crc32(tag + payload))
    )


def image(width, height, label):
    rows = [bytearray(width) for _ in range(height)]
    if label:
        scale = min(height // 8, width // (4 * len(label) + 3))
        left = (width - (4 * len(label) - 1) * scale) // 2
        top = (height - 5 * scale) // 2
        for index, letter in enumerate(label):
            for y, bits in enumerate(GLYPHS[letter]):
                for x in range(3):
                    if bits & (4 >> x):
                        start = left + (index * 4 + x) * scale
                        for row in rows[top + y * scale : top + (y + 1) * scale]:
                            row[start : start + scale] = bytes([1]) * scale
    header = struct.pack(">IIBBBBB", width, height, 8, 3, 0, 0, 0)
    palette = bytes([28, 26, 22, 241, 189, 110])
    pixels = b"".join(b"\0" + row for row in rows)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"PLTE", palette)
        + chunk(b"IDAT", zlib.compress(pixels))
        + chunk(b"IEND", b"")
    )


def main():
    root = Path(sys.argv[1]) / "sce_sys"
    entries = (
        ("icon0.png", 128, 128, "NV"),
        ("livearea/contents/bg.png", 840, 500, ""),
        ("livearea/contents/startup.png", 280, 158, "START"),
        ("livearea/contents/mods.png", 260, 260, "MODS"),
    )
    for filename, width, height, label in entries:
        path = root / filename
        if not path.exists():
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(image(width, height, label))


if __name__ == "__main__":
    main()
