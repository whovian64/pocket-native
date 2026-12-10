#!/bin/bash
# build.sh [--out dir] [--test]: builds Pocket Native's Android app,
# pocket-native.apk in the output directory (build/ by default), inside a
# container (podman or docker). --test makes io.github.pocketnative.test,
# signed with a test key, which installs beside the real app. The real app is
# signed with the keystore in KEYSTORE (its password in KEYSTORE_PASS), kept
# by whoever releases it. LLVM_PACK names the compiler the app builds games
# with, llvm-<version>-android.tar.zst from kit/build-llvm.sh, packed in it.
# TURNIP_PACK names the Vulkan driver it carries, pocket-native-turnip-
# <version>.zip as adrenotools packs drivers, and ADRENOTOOLS the folder of
# libadrenotools built for Android that it loads drivers with
# (lib/libadrenotools.a and liblinkernsbypass.a, and
# hooks/arm64-v8a/libhook_impl.so and libmain_hook.so).
set -euo pipefail

repo="$(cd "$(dirname "$0")/../.." && pwd)"
out="$repo/build" test=0
while [ $# -gt 0 ]; do
    case "$1" in
        --out) out="$(realpath -m "$2")"; shift 2 ;;
        --test) test=1; shift ;;
        -h|--help) sed -n '2,8p' "$0"; exit 0 ;;
        *) echo "unknown option $1"; exit 2 ;;
    esac
done
engine=$(command -v podman || command -v docker) || { echo "the build needs podman or docker"; exit 1; }
image=pocket-native-android:$(sha256sum "$repo/scripts/android/Containerfile" | cut -c1-12)
if ! "$engine" image inspect "$image" >/dev/null 2>&1; then
    echo "== making the Android build container, once (the NDK is about 1 GB)"
    "$engine" build -f "$repo/scripts/android/Containerfile" -t "$image" "$repo/scripts/android"
fi
mkdir -p "$out/.work-android"
llvm=$(sed -n 's/.*String LLVM = "\(.*\)";/\1/p' "$repo/scripts/android/java/io/github/pocketnative/Builder.java")
sum=$(sed -n 's/.*LLVM_SHA256 = "\(.*\)";/\1/p' "$repo/scripts/android/java/io/github/pocketnative/Builder.java")
[ -n "${LLVM_PACK:-}" ] && [ -f "$LLVM_PACK" ] || { echo "LLVM_PACK names llvm-$llvm-android.tar.zst, which kit/build-llvm.sh android makes"; exit 2; }
[ "$(sha256sum "$LLVM_PACK" | cut -c1-64)" = "$sum" ] || { echo "$LLVM_PACK isn't the compiler Builder.java expects (LLVM_SHA256)"; exit 2; }
cp "$LLVM_PACK" "$out/.work-android/llvm-$llvm-android.tar.zst"
drivers="$repo/scripts/android/java/io/github/pocketnative/Drivers.java"
turnip=$(sed -n 's/.*String TURNIP = "\(.*\)";/\1/p' "$drivers")
sum=$(sed -n 's/.*TURNIP_SHA256 = "\(.*\)";/\1/p' "$drivers")
[ -n "${TURNIP_PACK:-}" ] && [ -f "$TURNIP_PACK" ] || { echo "TURNIP_PACK names pocket-native-turnip-$turnip.zip, which kit/build-turnip.sh makes"; exit 2; }
[ "$(sha256sum "$TURNIP_PACK" | cut -c1-64)" = "$sum" ] || { echo "$TURNIP_PACK isn't the Turnip Drivers.java expects (TURNIP_SHA256)"; exit 2; }
cp "$TURNIP_PACK" "$out/.work-android/turnip.zip"
[ -n "${ADRENOTOOLS:-}" ] && [ -f "$ADRENOTOOLS/lib/libadrenotools.a" ] && [ -f "$ADRENOTOOLS/hooks/arm64-v8a/libmain_hook.so" ] || { echo "ADRENOTOOLS names libadrenotools' folder from kit/build-turnip.sh"; exit 2; }
rm -rf "${out:?}/.work-android/adrenotools"
mkdir -p "$out/.work-android/adrenotools"
cp -r "$ADRENOTOOLS/lib" "$ADRENOTOOLS/hooks" "$out/.work-android/adrenotools/"
user=(--user "$(id -u):$(id -g)")
[ "$(basename "$engine")" = podman ] && user=(--userns=keep-id)
mounts=(-v "$repo:/src:ro" -v "$out/.work-android:/work" -v "$out:/out")
if [ $test = 1 ]; then
    args=(/out/pocket-native-test.apk /work/test.keystore io.github.pocketnative.test)
else
    [ -n "${KEYSTORE:-}" ] && [ -f "$KEYSTORE" ] || { echo "KEYSTORE names the release keystore; --test builds without it"; exit 2; }
    mounts+=(-v "$(dirname "$(realpath "$KEYSTORE")"):/keys")
    args=(/out/pocket-native.apk "/keys/$(basename "$KEYSTORE")")
fi
"$engine" run --rm "${user[@]}" "${mounts[@]}" -e CARGO_HOME=/work/cargo -e CARGO_TARGET_DIR=/work/target -e HOME=/work \
    -e KEYSTORE_PASS="${KEYSTORE_PASS:-android}" "$image" bash /src/scripts/android/inside.sh "${args[@]}"
echo "== $out/$(basename "${args[0]}")"
