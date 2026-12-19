#!/bin/bash
# kit/build-panvk.sh <dir>: PanVK, Mesa's Vulkan driver for Mali, for Linux
# handhelds with a Bifrost GPU (G31, G52) on Arm's kernel driver or
# Panfrost. mali-panvk (Mesa 27.0.0-devel with a backend for Arm's kernel
# driver) is cloned at its pinned commit and kit/panvk/pocket-native.patch
# applied; built in a container with Mesa's host tools, zig as the cross
# compiler for glibc 2.27. ZIG_DIR names an unpacked zig instead of the
# download. Leaves <dir>/out/panvk: the library and the meta.json the engine
# reads.
set -euo pipefail
dir="$(realpath -m "${1:?usage: kit/build-panvk.sh <dir>}")"
repo="$(cd "$(dirname "$0")/.." && pwd)"
commit=58f2c55854bd48b18df756edb11f187af9cd2fde
meson_version=1.12.1
zig_version=0.13.0
image=localhost/pocket-native-panvk
mkdir -p "$dir/dl" "$dir/src" "$dir/out/panvk"

get() {
    [ -f "$dir/dl/$1" ] || { curl -fSL "$2" -o "$dir/dl/$1.part" && mv "$dir/dl/$1.part" "$dir/dl/$1"; }
    echo "$3  $dir/dl/$1" | sha256sum -c --quiet - || { rm -f "$dir/dl/$1"; echo "$1 isn't the file it should be"; exit 1; }
}
get "meson-$meson_version.tar.gz" "https://files.pythonhosted.org/packages/f9/c9/8c9983f4f3d9c4e22fd76bcf8cd053e4472aefae45fd044669b6daa34b53/meson-$meson_version.tar.gz" ab0a6ca09f8ef70c564c8241fb5a23957886a0b53fb58412b5e07eaf07dba743
[ -d "$dir/meson-$meson_version" ] || tar -xzf "$dir/dl/meson-$meson_version.tar.gz" -C "$dir"
zig="${ZIG_DIR:-}"
if [ -z "$zig" ]; then
    get "zig-linux-x86_64-$zig_version.tar.xz" "https://ziglang.org/download/$zig_version/zig-linux-x86_64-$zig_version.tar.xz" d45312e61ebcc48032b77bc4cf7fd6915c11fa16e4aad116b66c9468211230ea
    [ -d "$dir/zig-linux-x86_64-$zig_version" ] || tar -xJf "$dir/dl/zig-linux-x86_64-$zig_version.tar.xz" -C "$dir"
    zig="$dir/zig-linux-x86_64-$zig_version"
fi
[ "$("$zig/zig" version)" = "$zig_version" ] || { echo "zig isn't $zig_version"; exit 1; }

src="$dir/src/mali-panvk"
if [ ! -d "$src" ]; then
    git init -q "$src"
    git -C "$src" fetch -q --depth 1 https://github.com/JimVulkan/mali-panvk.git "$commit"
    git -C "$src" checkout -q FETCH_HEAD
    git -C "$src" apply "$repo/kit/panvk/pocket-native.patch"
fi
[ "$(git -C "$src" rev-parse HEAD)" = "$commit" ] || { echo "mali-panvk isn't at $commit"; exit 1; }
git -C "$src" diff | cmp -s - "$repo/kit/panvk/pocket-native.patch" || { echo "$src has changes other than the patch"; exit 1; }
podman image exists "$image" || podman build -q -t "$image" "$repo/kit/panvk"

# the driver keys its shader cache on its build id, which zig makes none of:
# one from the commit and the patch, so a new build starts a new cache
id=$(printf '%s %s' "$commit" "$(sha1sum < "$repo/kit/panvk/pocket-native.patch")" | sha1sum | cut -c1-40)
cat > "$dir/inside.sh" <<'END'
set -euo pipefail
cd /w/src/mali-panvk
meson=(python3 /w/meson/meson.py)
[ -f /w/build-host/build.ninja ] || PATH=/usr/lib/llvm-18/bin:$PATH "${meson[@]}" setup /w/build-host . -Dbuildtype=debugoptimized -Dmesa-clc=enabled -Dprecomp-compiler=enabled \
  -Dvulkan-drivers=panfrost -Dgallium-drivers= -Dplatforms= -Dllvm=enabled -Dgles1=disabled -Dgles2=disabled -Degl=disabled -Dglx=disabled -Dgbm=disabled \
  -Dtools= -Dvideo-codecs= -Dallow-fallback-for=libdrm --force-fallback-for=libdrm,expat,zlib -Dlibdrm:default_library=static
PATH=/usr/lib/llvm-18/bin:$PATH ninja -C /w/build-host src/compiler/clc/mesa_clc src/compiler/spirv/vtn_bindgen2 src/panfrost/clc/panfrost_compile
mkdir -p /w/hosttools /w/wrap /w/pkgempty /w/zigcache
cp /w/build-host/src/compiler/clc/mesa_clc /w/build-host/src/compiler/spirv/vtn_bindgen2 /w/build-host/src/panfrost/clc/panfrost_compile /w/hosttools/
printf '#!/bin/sh\nexec /zig/zig cc -target aarch64-linux-gnu.2.27 -mcpu=cortex_a35 "$@"\n' > /w/wrap/cc
note=$(echo "$PANVK_ID" | sed 's/../0x&,/g; s/,$//')
cat > /w/wrap/c++ <<WRAP
#!/bin/bash
# zig wants the version script in one word and makes no build id, which the
# driver reads of itself: a note of our own takes its place
args=() id=(); for a; do case "\$a" in -Wl,--version-script) v=1;; -Wl,--version-script,*) args+=("-Wl,--version-script=\${a#-Wl,--version-script,}");; -Wl,--build-id*) ;; -Wl,*) if [ -n "\$v" ]; then args+=("-Wl,--version-script=\${a#-Wl,}"); v=; else args+=("\$a"); fi;; -shared) args+=("\$a"); id=(/w/wrap/id.S);; *) if [ -n "\$v" ]; then args+=("-Wl,--version-script=\$a"); v=; else args+=("\$a"); fi;; esac; done
exec /zig/zig c++ -target aarch64-linux-gnu.2.27 -mcpu=cortex_a35 "\${args[@]}" "\${id[@]}"
WRAP
printf '.section .note.gnu.pn,"aR",@note\n.balign 4\n.long 4, 20, 3\n.asciz "GNU"\n.byte %s\n' "$note" > /w/wrap/id.S
for t in ar ranlib; do printf '#!/bin/sh\nexec /zig/zig %s "$@"\n' $t > /w/wrap/$t; done
chmod +x /w/wrap/*
cat > /w/cross.ini <<INI
[binaries]
c = '/w/wrap/cc'
cpp = '/w/wrap/c++'
ar = '/w/wrap/ar'
ranlib = '/w/wrap/ranlib'
strip = 'aarch64-linux-gnu-strip'
pkg-config = 'pkg-config'
[properties]
pkg_config_libdir = ['/w/pkgempty']
[host_machine]
system = 'linux'
cpu_family = 'aarch64'
cpu = 'cortex-a35'
endian = 'little'
INI
export PATH=/w/hosttools:$PATH ZIG_GLOBAL_CACHE_DIR=/w/zigcache ZIG_LOCAL_CACHE_DIR=/w/zigcache
[ -f /w/build/build.ninja ] || "${meson[@]}" setup /w/build . --cross-file /w/cross.ini \
  -Dbuildtype=release -Db_ndebug=true -Dplatforms= -Dvulkan-drivers=panfrost -Dgallium-drivers= -Dvulkan-layers= -Dtools= -Dvideo-codecs= \
  -Dmesa-clc=system -Dprecomp-compiler=system -Dllvm=disabled -Dzstd=disabled -Dlmsensors=disabled -Dperfetto=false -Dlibunwind=disabled -Dvalgrind=disabled \
  -Dglx=disabled -Dgbm=disabled -Degl=disabled -Dgles1=disabled -Dgles2=disabled \
  -Dallow-fallback-for=libdrm,perfetto --force-fallback-for=expat,libdrm,zlib -Dlibdrm:default_library=static -Dexpat:default_library=static -Dzlib:default_library=static
ninja -C /w/build src/panfrost/vulkan/libvulkan_panfrost.so
aarch64-linux-gnu-strip -o /w/out/panvk/libvulkan_panfrost.so /w/build/src/panfrost/vulkan/libvulkan_panfrost.so
{
    echo "== PanVK, Mesa 27.0.0-devel by way of mali-panvk (MIT) =="
    echo "https://github.com/JimVulkan/mali-panvk"
    echo
    echo "The Vulkan driver for Mali Bifrost GPUs the handheld engine carries in"
    echo "drivers/panvk, libvulkan_panfrost.so, built from Mesa with Pocket Native's"
    echo "changes in kit/panvk/pocket-native.patch. Copyright the Mesa contributors."
    echo
    cat docs/license.rst
    echo
    echo "== Expat 2.5.0 (MIT), built into PanVK =="
    echo
    cat subprojects/expat-2.5.0/COPYING
    echo
    echo "== zlib 1.3.1 (Zlib), built into PanVK =="
    echo
    cat subprojects/zlib-1.3.1/LICENSE
    echo
    echo "== libdrm 2.4.133 (MIT), built into PanVK =="
    echo
    awk '/Copyright 1999 Precision/{p=1} p{sub(/^ \* ?/, ""); print} /DEALINGS IN THE SOFTWARE/{if(p){exit}}' subprojects/libdrm-2.4.133/xf86drm.c
} > /w/out/panvk/LICENSES.txt
END
ln -sfn "meson-$meson_version" "$dir/meson"
podman run --rm --userns=keep-id -v "$dir:/w" -v "$(realpath "$zig"):/zig:ro" -e PANVK_ID="$id" -e SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-0}" "$image" bash /w/inside.sh
printf '{"schemaVersion":1,"name":"PanVK","description":"Mesa PanVK for Mali Bifrost, built for Pocket Native","author":"Mesa","packageVersion":"%s","vendor":"Mesa","driverVersion":"27.0.0-devel","minApi":27,"libraryName":"libvulkan_panfrost.so"}\n' "${id:0:12}" > "$dir/out/panvk/meta.json"
ls -l "$dir/out/panvk"
