#!/bin/bash
# inside.sh <out.apk> <keystore> [package]: the Android app, built in the
# container: /src the repository, read only, /work the scratch space kept
# between builds.
set -euo pipefail
out="$1" keystore="$2" package="${3:-io.github.pocketnative}"
cd /src
cargo build --release --locked --target aarch64-linux-android -p pocket-native-android
"$NDK_BIN/llvm-strip" -o /work/libpocketnative.so "$CARGO_TARGET_DIR/aarch64-linux-android/release/libpocketnative.so"
# the titles: profiles, and the overrides and shader lists a game built
# on the phone takes
rm -rf /work/assets && mkdir -p /work/assets
cp -r titles /work/assets/
# the licenses, as the kit puts them beside the program
python3 tools/third_party.py /work/assets/THIRD_PARTY_LICENSES.txt pocket-native-android aarch64-linux-android >/dev/null
cp LICENSE CREDITS.md assets/fonts/OFL.txt /work/assets/
# the compiler a game is built with on the phone
cp /work/llvm-*-android.tar.zst /work/assets/
# the Turnip the app carries and libadrenotools' hooks, which the game
# unpacks into its own storage when a game draws with them, and
# libadrenotools as a library the engine opens, only adrenotools_* showing
mkdir -p /work/assets/drivers/turnip /work/assets/adrenotools
unzip -q -o /work/turnip.zip meta.json libvulkan_freedreno.so -d /work/assets/drivers/turnip
cp /work/adrenotools/hooks/arm64-v8a/libhook_impl.so /work/adrenotools/hooks/arm64-v8a/libmain_hook.so /work/assets/adrenotools/
printf '{ global: adrenotools_*; local: *; };\n' > /work/adrenotools.map
"$NDK_BIN/aarch64-linux-android${ANDROID_API}-clang++" -shared -o /work/libadrenotools.so -Wl,-soname,libadrenotools.so \
    -Wl,--version-script,/work/adrenotools.map -Wl,--gc-sections -Wl,-u,adrenotools_open_libvulkan \
    /work/adrenotools/lib/libadrenotools.a /work/adrenotools/lib/liblinkernsbypass.a -static-libstdc++ -landroid -ldl -llog
"$NDK_BIN/llvm-strip" --strip-unneeded /work/libadrenotools.so
cat scripts/android/driver-licenses.txt >> /work/assets/THIRD_PARTY_LICENSES.txt
label="Pocket Native"
[ "$package" = io.github.pocketnative ] || label="Pocket Native (test)"
bash scripts/android/make_apk.sh "$package" "$label" /work/libpocketnative.so /work/assets "$out" "$keystore" /work/libadrenotools.so
