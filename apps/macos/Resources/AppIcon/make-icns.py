#!/usr/bin/env python3
"""Rebuild AppIcon.icns from AppIcon.svg.

    python3 apps/macos/Resources/AppIcon/make-icns.py

Needs rsvg-convert (librsvg). The .icns holds PNG images, which macOS reads
for every size; it is committed so the app build does not need librsvg.
"""
import pathlib
import struct
import subprocess
import tempfile

HERE = pathlib.Path(__file__).resolve().parent
# ICNS type -> pixel size (the @2x types repeat sizes on purpose).
TYPES = [
    ("icp4", 16), ("ic11", 32), ("icp5", 32), ("ic12", 64),
    ("ic07", 128), ("ic13", 256), ("ic08", 256), ("ic14", 512),
    ("ic09", 512), ("ic10", 1024),
]


def render(px: int, tmp: pathlib.Path) -> bytes:
    out = tmp / f"{px}.png"
    if not out.exists():
        subprocess.run(["rsvg-convert", "-w", str(px), "-h", str(px), str(HERE / "AppIcon.svg"), "-o", str(out)], check=True)
    return out.read_bytes()


def main() -> None:
    with tempfile.TemporaryDirectory() as t:
        tmp = pathlib.Path(t)
        body = b"".join(kind.encode() + struct.pack(">I", 8 + len(png)) + png for kind, png in ((k, render(px, tmp)) for k, px in TYPES))
    data = b"icns" + struct.pack(">I", 8 + len(body)) + body
    (HERE.parent / "AppIcon.icns").write_bytes(data)
    print(f"wrote AppIcon.icns ({len(data)} bytes)")


if __name__ == "__main__":
    main()
