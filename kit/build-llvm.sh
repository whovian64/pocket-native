#!/bin/bash
# kit/build-llvm.sh <out dir> [android] [wasi] [linux]: the C compiler for building
# games where neither zig nor a container runs, on a phone, in a web page
# and, for updates, on a handheld. LLVM 18.1.8's clang and lld, the LLVM zig 0.13 has, AArch64 their
# only target, as one program, llvm, that is clang, ld.lld or llvm-objcopy
# by the name it runs under. Android's runs through the system's loader,
# which runs a program an app downloaded when the app itself can't; the
# page's is llvm.wasm. Needs cmake, ninja and a C++ compiler. LLVM's source
# and wasi-sdk are downloaded once into the out dir and checked, the NDK
# comes from the Android build image. Leaves llvm-18.1.8-android.zip,
# whose SHA-256 Builder.java checks, and llvm-18.1.8-wasi.zip in the out dir.
# linux needs ld.lld-18, or LLD, too and leaves llvm-18.1.8-linux.tar.zst, for
# LLVM_HANDHELD of kit/build-release.sh
set -euo pipefail
out="$(realpath -m "${1:?usage: kit/build-llvm.sh <out dir> [android] [wasi] [linux]}")"
shift
[ $# -gt 0 ] || set -- android wasi-fast
# wasi-fast, the page's compiler: Release with WebAssembly SIMD, 15% faster
# on a DKCR file than wasi, YoWASP's MinSizeRel, for 93 MB against 60
repo="$(cd "$(dirname "$0")/.." && pwd)"
jobs=${JOBS:-$(nproc)}
version=18.1.8
src="$out/src/llvm-project-$version.src"
mkdir -p "$out/dl"

get() {
    [ -f "$out/dl/$1" ] || { curl -fSL "$2" -o "$out/dl/$1.part" && mv "$out/dl/$1.part" "$out/dl/$1"; }
    echo "$3  $out/dl/$1" | sha256sum -c --quiet - || { rm -f "$out/dl/$1"; echo "$1 isn't the file it should be"; exit 1; }
}
get "llvm-project-$version.src.tar.xz" "https://github.com/llvm/llvm-project/releases/download/llvmorg-$version/llvm-project-$version.src.tar.xz" 0b58557a6d32ceee97c8d533a59b9212d87e0fc4d2833924eb6c611247db2f2a
if [ ! -f "$src/.unpacked" ]; then
    rm -rf "$out/src" && mkdir -p "$out/src"
    tar -xJf "$out/dl/llvm-project-$version.src.tar.xz" -C "$out/src" "llvm-project-$version.src/"{llvm,clang,lld,cmake,third-party,libunwind}
    touch "$src/.unpacked"
fi
# the patches not in yet: WASI support, and every job of a compile in clang's
# own process
for change in "$repo/kit/llvm/"*.patch; do
    patch -d "$src" -p1 -R -s -f --dry-run < "$change" >/dev/null 2>&1 || patch -d "$src" -p1 -s < "$change"
done

common=(-G Ninja -S "$src/llvm" -DCMAKE_BUILD_TYPE=Release
    -DLLVM_ENABLE_PROJECTS="clang;lld" -DLLVM_TARGETS_TO_BUILD=AArch64 -DLLVM_DEFAULT_TARGET_TRIPLE=aarch64-linux-gnu
    -DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_EXAMPLES=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF -DLLVM_INCLUDE_DOCS=OFF
    -DLLVM_INCLUDE_UTILS=OFF -DLLVM_BUILD_UTILS=OFF -DLLVM_INCLUDE_RUNTIMES=OFF -DLLVM_BUILD_RUNTIME=OFF
    -DCLANG_INCLUDE_TESTS=OFF -DCLANG_INCLUDE_DOCS=OFF -DCLANG_BUILD_EXAMPLES=OFF -DCLANG_ENABLE_ARCMT=OFF -DCLANG_ENABLE_STATIC_ANALYZER=OFF
    -DLLVM_ENABLE_ZLIB=OFF -DLLVM_ENABLE_ZSTD=OFF -DLLVM_ENABLE_LIBXML2=OFF -DLLVM_ENABLE_TERMINFO=OFF -DLLVM_ENABLE_LIBEDIT=OFF -DLLVM_ENABLE_LIBPFM=OFF)
# what runs on the other system: one program of clang, lld and objcopy,
# the other tools that would join it left out
cross=(-DLLVM_TOOL_LLVM_DRIVER_BUILD=ON -DLLVM_BUILD_TOOLS=OFF -DCLANG_TOOL_CLANG_SCAN_DEPS_BUILD=OFF
    -DLLVM_NATIVE_TOOL_DIR="$out/build-host/bin" -DLLVM_TABLEGEN="$out/build-host/bin/llvm-tblgen" -DCLANG_TABLEGEN="$out/build-host/bin/clang-tblgen")
for tool in dsymutil llvm-ar llvm-cxxfilt llvm-debuginfod llvm-dwp llvm-gsymutil llvm-ifs llvm-libtool-darwin llvm-lipo llvm-ml llvm-mt \
    llvm-nm llvm-objdump llvm-profdata llvm-rc llvm-readobj llvm-size llvm-symbolizer sancov; do
    tool=${tool//-/_}
    cross+=("-DLLVM_TOOL_${tool^^}_BUILD=OFF")
done

# the generators the build runs here, and the compiler's own headers
cmake -B "$out/build-host" "${common[@]}" -DLLVM_BUILD_TOOLS=OFF >/dev/null
ninja -C "$out/build-host" -j "$jobs" llvm-min-tblgen llvm-tblgen clang-tblgen clang-resource-headers

# a build's program with the headers a game's C takes, those a compiler
# has for itself, and the licences
pack() {
    local dir="$out/llvm-$1"
    rm -rf "$dir" && mkdir -p "$dir/bin" "$dir/include"
    cp "$2" "$dir/bin/$3"
    for header in stdint.h stddef.h __stddef_*.h stdbool.h stdarg.h __stdarg_*.h float.h limits.h stdalign.h; do
        cp "$out/build-host/lib/clang/18/include/"$header "$dir/include/"
    done
    for part in llvm clang lld; do cp "$src/$part/LICENSE.TXT" "$dir/LICENSE-$part.txt"; done
    [ "$1" != linux ] || cp "$src/LICENSE-musl.txt" "$dir/"
    # the app's in zstd, a third smaller than a zip, the page's a zip
    local packed="$out/llvm-$version-$1.zip"
    rm -f "$packed"
    if [ "$1" != wasi ] && [ "$1" != wasi-fast ]; then
        packed="$out/llvm-$version-$1.tar.zst"
        rm -f "$packed"
        tar -C "$dir" --sort=name --owner=0 --group=0 --numeric-owner --mode=a+rX,u+w,go-w --mtime=@0 --format=ustar -cf - . | zstd -q --ultra -22 --long=27 -o "$packed"
    else
        (cd "$dir" && zip -qr -9 "$packed" .)
    fi
    ls -l "$dir/bin/$3" "$packed"
    sha256sum "$packed"
}

for target in "$@"; do
    case $target in
    android)
        ndk=${ANDROID_NDK:-$out/ndk}
        if [ ! -d "$ndk" ]; then
            engine=$(command -v podman || command -v docker)
            image=pocket-native-android:$(sha256sum "$repo/scripts/android/Containerfile" | cut -c1-12)
            "$engine" image exists "$image" 2>/dev/null || "$engine" build -t "$image" -f "$repo/scripts/android/Containerfile" "$repo/scripts/android"
            box=$("$engine" create "$image")
            "$engine" cp "$box:/opt/ndk" "$ndk.part" && "$engine" rm "$box" >/dev/null && mv "$ndk.part" "$ndk"
        fi
        # Android 11, as the app, its C++ library inside the program; ThinLTO,
        # and tuned for the big cores a phone needs to build at all, still
        # running on any ARMv8, as an allowed Exynos 9810's M3 is
        cmake -B "$out/build-android" "${common[@]}" "${cross[@]}" -DCMAKE_TOOLCHAIN_FILE="$ndk/build/cmake/android.toolchain.cmake" \
            -DANDROID_ABI=arm64-v8a -DANDROID_PLATFORM=android-30 -DANDROID_STL=c++_static -DLLVM_HOST_TRIPLE=aarch64-linux-android \
            -DLLVM_ENABLE_LTO=Thin -DLLVM_PARALLEL_LINK_JOBS=1 -DCMAKE_C_FLAGS=-mtune=cortex-a76 -DCMAKE_CXX_FLAGS=-mtune=cortex-a76 >/dev/null
        ninja -C "$out/build-android" -j "$jobs" llvm-driver
        "$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-strip" -o "$out/build-android/llvm.stripped" "$out/build-android/bin/llvm"
        pack android "$out/build-android/llvm.stripped" llvm
        ;;
    wasi | wasi-fast)
        get wasi-sdk-22.0-linux.tar.gz https://github.com/WebAssembly/wasi-sdk/releases/download/wasi-sdk-22/wasi-sdk-22.0-linux.tar.gz fa46b8f1b5170b0fecc0daf467c39f44a6d326b80ced383ec4586a50bc38d7b8
        sdk="$out/wasi-sdk-22.0"
        [ -d "$sdk" ] || tar -xzf "$out/dl/wasi-sdk-22.0-linux.tar.gz" -C "$out"
        # as YoWASP builds it: threads in the build, LLVM's threading being
        # off is broken, taken out again by LTO as nothing starts one; mmap
        # emulated for calls never made; room to compile a big file
        flags="--sysroot $sdk/share/wasi-sysroot -pthread -D_WASI_EMULATED_MMAN -flto"
        kind=MinSizeRel
        [ "$target" = wasi-fast ] && { flags="$flags -msimd128"; kind=Release; }
        cat > "$out/$target.cmake" <<END
set(WASI TRUE)
set(CMAKE_SYSTEM_NAME Generic)
set(CMAKE_SYSTEM_VERSION 1)
set(CMAKE_SYSTEM_PROCESSOR wasm32)
set(CMAKE_EXECUTABLE_SUFFIX ".wasm")
set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)
set(CMAKE_C_COMPILER $sdk/bin/clang)
set(CMAKE_CXX_COMPILER $sdk/bin/clang++)
set(CMAKE_C_COMPILER_TARGET wasm32-wasip1-threads)
set(CMAKE_CXX_COMPILER_TARGET wasm32-wasip1-threads)
set(CMAKE_LINKER $sdk/bin/wasm-ld CACHE STRING "")
set(CMAKE_AR $sdk/bin/ar CACHE STRING "")
set(CMAKE_RANLIB $sdk/bin/ranlib CACHE STRING "")
set(CMAKE_C_FLAGS "$flags" CACHE STRING "")
set(CMAKE_CXX_FLAGS "$flags" CACHE STRING "")
set(CMAKE_EXE_LINKER_FLAGS "-lwasi-emulated-mman -Wl,--max-memory=4294967296 -Wl,-z,stack-size=1048576 -Wl,--stack-first -flto -Wl,--strip-all" CACHE STRING "")
END
        cmake -B "$out/build-$target" "${common[@]}" "${cross[@]}" -DCMAKE_TOOLCHAIN_FILE="$out/$target.cmake" -DCMAKE_BUILD_TYPE=$kind \
            -DLLVM_HOST_TRIPLE=wasm32-wasip1 -DLLVM_ENABLE_THREADS=OFF -DLLVM_ENABLE_PIC=OFF -DLLVM_BUILD_STATIC=ON >/dev/null
        ninja -C "$out/build-$target" -j "$jobs" llvm-driver
        pack "$target" "$(ls "$out/build-$target/bin/llvm.wasm" "$out/build-$target/bin/llvm" 2>/dev/null | head -1)" llvm.wasm
        ;;
    linux)
        # one static program for any ARMv8 handheld, zig's musl and libc++ in
        # it, all of it downloaded: no unwind tables, no objcopy, of lld ELF's
        # alone, and O2, as Os took a third longer over a game's C. linked by
        # lld itself, zig's can't fold the functions that are the same
        zig="${ZIG_DIR:?zig 0.13.0, as kit/build-panvk.sh takes it}/zig"
        for tool in "cc:cc -target aarch64-linux-musl" "c++:c++ -target aarch64-linux-musl" "ar:ar" "ranlib:ranlib"; do
            printf '#!/bin/bash\nexec "%s" %s "$@"\n' "$zig" "${tool#*:}" > "$out/zig-${tool%%:*}" && chmod +x "$out/zig-${tool%%:*}"
        done
        cat > "$out/linux.cmake" <<END
set(CMAKE_SYSTEM_NAME Linux)
set(CMAKE_SYSTEM_PROCESSOR aarch64)
set(CMAKE_C_COMPILER $out/zig-cc)
set(CMAKE_CXX_COMPILER $out/zig-c++)
set(CMAKE_AR $out/zig-ar CACHE FILEPATH "")
set(CMAKE_RANLIB $out/zig-ranlib CACHE FILEPATH "")
set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
set(CMAKE_EXE_LINKER_FLAGS "-static" CACHE STRING "")
END
        flags="-Xclang -tune-cpu -Xclang cortex-a55 -fno-unwind-tables -fno-asynchronous-unwind-tables -g0 -DLLD_ELF_ALONE"
        cmake -B "$out/build-linux" "${common[@]}" "${cross[@]}" -DCMAKE_TOOLCHAIN_FILE="$out/linux.cmake" -DCMAKE_C_FLAGS_RELEASE="-O2 -DNDEBUG" -DCMAKE_CXX_FLAGS_RELEASE="-O2 -DNDEBUG" \
            -DLLVM_HOST_TRIPLE=aarch64-linux-musl -DLLVM_ENABLE_PIC=OFF -DLLVM_ENABLE_UNWIND_TABLES=OFF -DLLVM_ENABLE_PLUGINS=OFF -DCLANG_PLUGIN_SUPPORT=OFF \
            -DLLVM_TOOL_LLVM_OBJCOPY_BUILD=OFF -DLLVM_PARALLEL_LINK_JOBS=1 -DCMAKE_C_FLAGS="$flags" -DCMAKE_CXX_FLAGS="$flags" >/dev/null
        ninja -C "$out/build-linux" -j "$jobs" llvm-driver
        link=$(cd "$out/build-linux" && ninja -t commands llvm-driver | tail -1 | sed 's/^: && //; s/ && cd .*//; s|-o bin/llvm|-o llvm.zig|')
        link=$(cd "$out/build-linux" && ZIG_VERBOSE_LINK=1 bash -c "$link" 2>&1 | grep '^ld.lld ' | sed 's/^ld.lld //; s/-o llvm.zig/-o llvm.stripped/')
        (cd "$out/build-linux" && "${LLD:-ld.lld-18}" $link --icf=safe -s)
        cp "${zig%/zig}/lib/libc/musl/COPYRIGHT" "$src/LICENSE-musl.txt"
        pack linux "$out/build-linux/llvm.stripped" llvm
        ;;
    *) echo "no such build: $target"; exit 2 ;;
    esac
done
