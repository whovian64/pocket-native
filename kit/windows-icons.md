# Windows icon

The kit's Windows executable embeds `assets/logo/pocket-native.ico` during
the Cargo build. The MinGW release container provides `windres`; native
MSVC builds need the Windows SDK's `rc.exe` on PATH. `WINDRES` or `RC` can
override the resource compiler. Linux and Android builds do not invoke it.

After replacing `assets/logo/pocket-native.png`, regenerate the checked-in
Windows ICO with Python 3 and Pillow:

```sh
python3 tools/bake_desktop_icons.py
```

The logo script also regenerates the ICO automatically. Ordinary builds
do not need Python or Pillow. The logo's terms are in `LICENSE`.
