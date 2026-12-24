#!/bin/bash
# kit/build-panfrost.sh <dir>: Mesa's OpenGL ES driver for Mali Bifrost GPUs
# (G31, G52) on the kernel's Panfrost, for Linux handhelds. Mesa's release is
# downloaded and kit/panfrost/pocket-native.patch applied, built with what
# kit/build-panvk.sh left in the same folder and with kit/panfrost/games.profdata.xz,
# which says how often games go through each part of it. Leaves
# <dir>/out/panfrost: the libraries the engine loads in place of the device's.
set -euo pipefail
dir="$(realpath "${1:?usage: kit/build-panfrost.sh <dir kit/build-panvk.sh built in>}")"
repo="$(cd "$(dirname "$0")/.." && pwd)"
version=25.0.7
[ -f "$dir/cross.ini" ] || { echo "kit/build-panvk.sh $dir first"; exit 1; }
zig="${ZIG_DIR:-$dir/zig-linux-x86_64-0.13.0}"

tar="$dir/dl/mesa-$version.tar.xz"
[ -f "$tar" ] || { curl -fSL "https://archive.mesa3d.org/mesa-$version.tar.xz" -o "$tar.part" && mv "$tar.part" "$tar"; }
echo "592272df3cf01e85e7db300c449df5061092574d099da275d19e97ef0510f8a6  $tar" | sha256sum -c --quiet - || { rm -f "$tar"; echo "$tar isn't the file it should be"; exit 1; }

# the driver keys its shader cache on its build id, and a changed patch or
# profile starts from Mesa's own files again
id=$(cat "$repo/kit/panfrost/pocket-native.patch" "$repo/kit/panfrost/games.profdata.xz" "$repo/kit/build-panfrost.sh" | sha1sum | cut -c1-40)
src="$dir/src/mesa-$version-${id:0:12}"
if [ ! -f "$src/patched" ]; then
    mkdir -p "$src"
    tar -xJf "$tar" -C "$src" --strip-components=1
    patch -s -p1 -d "$src" < "$repo/kit/panfrost/pocket-native.patch"
    xz -dc "$repo/kit/panfrost/games.profdata.xz" > "$src/games.profdata"
    touch "$src/patched"
fi

mkdir -p "$dir/wrap-gl"
cp "$dir/wrap/"* "$dir/wrap-gl/"
sed -i 's,/w/wrap/,/w/wrap-gl/,g' "$dir/wrap-gl/c++"
sed -i "s/^\.byte .*/.byte $(echo "$id" | sed 's/../0x&,/g; s/,$//')/" "$dir/wrap-gl/id.S"
sed 's,/w/wrap/,/w/wrap-gl/,' "$dir/cross.ini" > "$dir/cross-gl.ini"
cat > "$dir/inside-gl.sh" <<'END'
set -euo pipefail
cd "/w/src/$SRC"
build="/w/build-$SRC" out=/w/out/panfrost
export ZIG_GLOBAL_CACHE_DIR=/w/zigcache ZIG_LOCAL_CACHE_DIR=/w/zigcache
profile="-fprofile-instr-use=$PWD/games.profdata -Wno-profile-instr-out-of-date -Wno-profile-instr-unprofiled"
[ -f "$build/build.ninja" ] || python3 /w/meson/meson.py setup "$build" . --cross-file /w/cross-gl.ini \
  -Dbuildtype=release -Db_ndebug=true -Dplatforms= -Dvulkan-drivers= -Dgallium-drivers=panfrost -Dvulkan-layers= -Dtools= \
  -Dllvm=disabled -Dzstd=disabled -Dlmsensors=disabled -Dperfetto=false -Dlibunwind=disabled -Dvalgrind=disabled \
  -Dglx=disabled -Dgbm=enabled -Degl=enabled -Dgles1=disabled -Dgles2=enabled -Dopengl=true -Dglvnd=disabled -Dgallium-va=disabled -Dgallium-vdpau=disabled -Dshared-glapi=enabled \
  "-Dc_args=$profile" "-Dcpp_args=$profile" \
  --force-fallback-for=expat,libdrm,zlib -Dlibdrm:default_library=static -Dexpat:default_library=static -Dzlib:default_library=static
ninja -C "$build"
rm -rf "$out" && mkdir -p "$out/gbm"
take() { aarch64-linux-gnu-strip -o "$out/$2" "$build/src/$1"; }
gallium=$(basename "$build"/src/gallium/targets/dri/libgallium-*.so)
take "gallium/targets/dri/$gallium" "$gallium"
take egl/libEGL.so.1.0.0 libEGL.so.1
take gbm/libgbm.so.1.0.0 libgbm.so.1
take mapi/es2api/libGLESv2.so.2.0.0 libGLESv2.so.2
take gbm/backends/dri/dri_gbm.so gbm/dri_gbm.so
{
    echo "== Mesa 25.0.7 (MIT) =="
    echo "https://mesa3d.org"
    echo
    echo "The OpenGL ES driver for Mali Bifrost GPUs the handheld engine carries in"
    echo "drivers/panfrost, built with Pocket Native's changes in"
    echo "kit/panfrost/pocket-native.patch. Copyright the Mesa contributors."
    echo
    cat docs/license.rst
    echo
    for part in "expat COPYING" "zlib LICENSE"; do
        set -- $part
        found=$(ls -d subprojects/$1-*/)
        echo "== $(basename "$found"), built into it =="
        echo
        cat "$found$2"
        echo
    done
    drm=$(ls -d subprojects/libdrm-*/)
    echo "== $(basename "$drm") (MIT), built into it =="
    echo
    awk '/Copyright 1999 Precision/{p=1} p{sub(/^ \* ?/, ""); print} /DEALINGS IN THE SOFTWARE/{if(p){exit}}' "${drm}xf86drm.c"
} > "$out/LICENSES.txt"
END
podman run --rm --userns=keep-id -v "$dir:/w" -v "$(realpath "$zig"):/zig:ro" -e SRC="$(basename "$src")" -e SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-0}" localhost/pocket-native-panvk bash /w/inside-gl.sh
ls -lR "$dir/out/panfrost"
