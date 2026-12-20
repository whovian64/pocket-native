#!/usr/bin/env python3
"""Reuse the parts the official APK carries prebuilt instead of rebuilding them.

The test APK takes LLVM, Turnip and libadrenotools (its library and hooks)
from the published release APK, as scripts/android/inside.sh packs them, so
the test app draws with the same drivers as the real one. The release APK is
pinned by digest; the compiler is also checked against Builder.java and
Turnip's version against Drivers.java. Bump URL and SHA256 with each release.
"""
import hashlib
import json
from pathlib import Path
import re
import shutil
import sys
import tempfile
import urllib.request
import zipfile

URL = "https://github.com/whovian64/pocket-native/releases/download/v0.7.1/pocket-native.apk"
SHA256 = "73def4df0766ac402c75cdea2f16305421b3bde6c1b99e08c01db75480bfca7b"
JAVA = "android/app/java/io/github/pocketnative"


def constant(source, name):
    return re.search(rf'{name} = "([^"]+)"', source)[1]


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def main():
    root = Path(__file__).resolve().parents[2]
    builder = (root / JAVA / "Builder.java").read_text()
    drivers = (root / JAVA / "Drivers.java").read_text()
    llvm, llvm_sha256 = constant(builder, "String LLVM"), constant(builder, "LLVM_SHA256")
    turnip = constant(drivers, "String TURNIP")
    assets, libs = Path(sys.argv[1]), Path(sys.argv[2])
    compiler = f"assets/llvm-{llvm}-android.tar.zst"
    # Where inside.sh puts each part, relative to the APK and to the assets
    # and library folders the test build packs.
    parts = {
        compiler: assets / Path(compiler).name,
        "assets/drivers/turnip/meta.json": assets / "drivers/turnip/meta.json",
        "assets/drivers/turnip/libvulkan_freedreno.so": assets / "drivers/turnip/libvulkan_freedreno.so",
        "assets/adrenotools/libhook_impl.so": assets / "adrenotools/libhook_impl.so",
        "assets/adrenotools/libmain_hook.so": assets / "adrenotools/libmain_hook.so",
        "lib/arm64-v8a/libadrenotools.so": libs / "libadrenotools.so",
    }
    with tempfile.TemporaryDirectory() as work:
        apk = Path(work) / "published.apk"
        with urllib.request.urlopen(URL, timeout=60) as response, apk.open("wb") as dest:
            shutil.copyfileobj(response, dest)
        if digest(apk) != SHA256:
            raise ValueError("published APK digest mismatch")
        with zipfile.ZipFile(apk) as archive:
            for name, target in parts.items():
                target.parent.mkdir(parents=True, exist_ok=True)
                with archive.open(name) as source, target.open("wb") as dest:
                    shutil.copyfileobj(source, dest)
    if digest(parts[compiler]) != llvm_sha256:
        raise ValueError("published compiler differs from Builder.java; update the source APK")
    meta = json.loads(parts["assets/drivers/turnip/meta.json"].read_text())
    if meta.get("driverVersion") != turnip:
        raise ValueError("published Turnip differs from Drivers.java; update the source APK")
    for target in parts.values():
        print(target)


if __name__ == "__main__":
    main()
