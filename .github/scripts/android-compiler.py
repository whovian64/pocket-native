#!/usr/bin/env python3
"""Reuse the published compiler inside the official APK instead of rebuilding LLVM."""
import hashlib
from pathlib import Path
import re
import shutil
import sys
import tempfile
import urllib.request
import zipfile

# A fixed release and APK digest; the embedded zip is also checked against
# Builder.java. Updating the compiler requires updating this source release.
URL = "https://github.com/whovian64/pocket-native/releases/download/v0.6.6/pocket-native.apk"
SHA256 = "1844f355368ee5a658f236db2907265365bf74e39762c5b0c62e2d55fef86bba"


def main():
    root = Path(__file__).resolve().parents[2]
    builder = (root / "scripts/android/java/io/github/pocketnative/Builder.java").read_text()
    version = re.search(r'String LLVM = "([^"]+)"', builder)[1]
    expected = re.search(r'LLVM_SHA256 = "([0-9a-f]{64})"', builder)[1]
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    target = out / f"llvm-{version}-android.zip"
    with tempfile.TemporaryDirectory() as work:
        apk = Path(work) / "published.apk"
        with urllib.request.urlopen(URL, timeout=60) as response, apk.open("wb") as dest:
            shutil.copyfileobj(response, dest)
        with apk.open("rb") as source:
            if hashlib.file_digest(source, "sha256").hexdigest() != SHA256:
                raise ValueError("published APK digest mismatch")
        with zipfile.ZipFile(apk) as archive, archive.open(f"assets/{target.name}") as source, target.open("wb") as dest:
            shutil.copyfileobj(source, dest)
    with target.open("rb") as source:
        if hashlib.file_digest(source, "sha256").hexdigest() != expected:
            raise ValueError("published compiler differs from Builder.java; update the source APK")
    print(target)


if __name__ == "__main__":
    main()
