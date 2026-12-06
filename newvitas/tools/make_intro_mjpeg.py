#!/usr/bin/env python3
"""Converts the cooked intro film (cooked/video/intro.mp4, the player's own FNVIntro.bik run through
ffmpeg: personal use, never distributed) into cooked/video/intro.nvj, the file the Vita's film player
reads (`nvv_game::jpeg::Film`): `NVJ1`, width, height, frames a second x 1000, the number of pictures
(u32 little endian), per picture its offset and length, then the JPEGs (baseline, 4:2:0).

    python tools/make_intro_mjpeg.py <ffmpeg.exe> <cooked dir> [work dir] [fps] [quality]

The system's AvPlayer never showed a picture on the device (2026-11-29), so the film is decoded by
New Vitas itself, a picture at a time, on a thread of its own; the pictures a slow frame misses are
skipped, the sound (cooked/video/intro.ogg) keeping the time.
"""
import glob
import os
import struct
import subprocess
import sys

W, H = 480, 272


def main():
    ffmpeg, cooked = sys.argv[1], sys.argv[2]
    work = sys.argv[3] if len(sys.argv) > 3 else os.path.join(cooked, "..", "newvitas-intro-work")
    fps = int(sys.argv[4]) if len(sys.argv) > 4 else 24
    quality = sys.argv[5] if len(sys.argv) > 5 else "7"
    src = os.path.join(cooked, "video", "intro.mp4")
    os.makedirs(work, exist_ok=True)
    for old in glob.glob(os.path.join(work, "f*.jpg")):
        os.remove(old)
    subprocess.check_call([
        ffmpeg, "-v", "error", "-y", "-i", src, "-an",
        "-vf", f"fps={fps},scale={W}:{H}:flags=lanczos",
        "-q:v", quality, "-pix_fmt", "yuvj420p", os.path.join(work, "f%06d.jpg"),
    ])
    frames = sorted(glob.glob(os.path.join(work, "f*.jpg")))
    n = len(frames)
    table, data, off = [], [], 20 + 8 * n
    for f in frames:
        b = open(f, "rb").read()
        table.append(struct.pack("<II", off, len(b)))
        data.append(b)
        off += len(b)
    out = os.path.join(cooked, "video", "intro.nvj")
    with open(out, "wb") as o:
        o.write(b"NVJ1" + struct.pack("<IIII", W, H, fps * 1000, n))
        o.write(b"".join(table))
        o.write(b"".join(data))
    print(f"{n} pictures {W}x{H} at {fps} fps ({n / fps:.1f} s), {off / 1048576:.1f} MiB -> {out}")
    for f in frames:
        os.remove(f)


if __name__ == "__main__":
    main()
