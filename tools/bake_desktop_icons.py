#!/usr/bin/env python3
"""Generate Windows and AppImage icons from assets/logo/pocket-native.png.

Run with Python 3 and Pillow after changing the colour logo. The generated
files are checked in, so ordinary builds do not need Python or Pillow.
"""
from pathlib import Path

from PIL import Image

from bake_logo import square

ROOT = Path(__file__).resolve().parent.parent


def main():
    folder = ROOT / "assets" / "logo"
    with Image.open(folder / "pocket-native.png") as source:
        icon = square(source.convert("RGBA"), 512)
    icon.save(folder / "pocket-native-icon.png", optimize=True)
    icon.save(folder / "pocket-native.ico", sizes=[
        (size, size) for size in (16, 24, 32, 48, 64, 128, 256)
    ])


if __name__ == "__main__":
    main()
