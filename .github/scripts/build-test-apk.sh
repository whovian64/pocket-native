#!/bin/bash
# Build and package with the hosted runner's SDK/NDK, using no release key.
# Mirrors scripts/android/inside.sh, with LLVM, Turnip and libadrenotools
# taken from the pinned release APK by android-prebuilts.py.
set -euo pipefail
repo="$(cd "$(dirname "$0")/../.." && pwd)"
out="$(realpath -m "${1:?output directory}")"
cd "$repo"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
ndk="${ANDROID_NDK_LATEST_HOME:?runner Android NDK}/toolchains/llvm/prebuilt/linux-x86_64/bin"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$ndk/aarch64-linux-android30-clang"
export CC_aarch64_linux_android="$ndk/aarch64-linux-android30-clang"
export AR_aarch64_linux_android="$ndk/llvm-ar"
export BUILD_TOOLS_BIN="${ANDROID_HOME:?runner Android SDK}/build-tools/34.0.0"
export ANDROID_JAR="$ANDROID_HOME/platforms/android-34/android.jar"
cargo build --release --locked --target aarch64-linux-android -p pocket-native-android
"$ndk/llvm-strip" -o "$work/libpocketnative.so" "${CARGO_TARGET_DIR:-target}/aarch64-linux-android/release/libpocketnative.so"
mkdir -p "$work/assets" "$work/lib" "$out"
cp -r titles "$work/assets/"
python3 tools/third_party.py "$work/assets/THIRD_PARTY_LICENSES.txt" pocket-native-android aarch64-linux-android
cp LICENSE CREDITS.md assets/fonts/OFL.txt "$work/assets/"
python3 .github/scripts/android-prebuilts.py "$work/assets" "$work/lib"
cat scripts/android/driver-licenses.txt >> "$work/assets/THIRD_PARTY_LICENSES.txt"
KEYSTORE_PASS=android bash scripts/android/make_apk.sh io.github.pocketnative.test 'Pocket Native (test)' \
    "$work/libpocketnative.so" "$work/assets" "$out/pocket-native-test.apk" "$work/test.keystore" "$work/lib/libadrenotools.so"
"$BUILD_TOOLS_BIN/apksigner" verify "$out/pocket-native-test.apk"
