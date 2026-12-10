# Desktop icons

The kit's Windows executable embeds `assets/logo/pocket-native.ico` during
the Cargo build. The MinGW release container provides `windres`; native
MSVC builds need the Windows SDK's `rc.exe` on PATH. `WINDRES` or `RC` can
override the resource compiler. Linux and Android builds do not invoke it.

To package the Linux kit with its logo, install `appimagetool` and run:

```sh
bash kit/build-release.sh out
bash kit/build-appimage.sh out/pocket-native-kit out/Pocket_Native_Kit-0.6.6-x86_64.AppImage
```

`APPIMAGETOOL` can name an alternative appimagetool executable. This wrapper
packages the x86_64 Linux binary and its desktop metadata; it retains the
release binary's existing system library requirements.

After replacing `assets/logo/pocket-native.png`, regenerate the checked-in
Windows ICO and square AppImage PNG with Python 3 and Pillow:

```sh
python3 tools/bake_desktop_icons.py
```

These images use the existing logo, whose terms are in `LICENSE`.
