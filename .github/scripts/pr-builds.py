#!/usr/bin/env python3
"""Select downloadable PR builds from inputs that are actually shipped or compiled."""
import json
import os
from pathlib import Path, PurePosixPath
import subprocess

PLATFORMS = {"windows", "linux", "android"}
DESKTOP = {"windows", "linux"}


def affected_platforms(paths):
    selected = set()
    for name in paths:
        path = PurePosixPath(name)
        # Manifests, compiler flags, embedded assets and packaging metadata.
        if name in {"Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "LICENSE", "CREDITS.md", "tools/third_party.py", "assets/fonts/OFL.txt"} or (name.startswith(".cargo/") and path.suffix == ".toml"):
            selected |= PLATFORMS
        elif name in {".github/workflows/pr-builds.yml", ".github/scripts/pr-builds.py", ".github/scripts/test_pr_builds.py"}:
            selected |= PLATFORMS
        elif name in {".github/scripts/build-test-apk.sh", ".github/scripts/android-prebuilts.py"}:
            selected.add("android")
        elif name == ".github/scripts/package-appimage.sh":
            selected.add("linux")
        elif name.startswith(("engine/", "frontend/", "recompiler/")) and path.suffix in {".rs", ".toml", ".c", ".h", ".frag", ".vert", ".glsl"}:
            selected |= PLATFORMS
        elif (name.startswith("assets/fonts/") and path.suffix == ".font") or name == "assets/logo/mono.alpha":
            selected |= PLATFORMS
        elif name.startswith("titles/") and (path.suffix in {".toml", ".c", ".h"} or path.name == "shaders.txt"):
            # These settings are bundled, so a new APK/kit must include them.
            selected |= PLATFORMS
        elif name == "kit/Cargo.toml" or (name.startswith("kit/") and path.suffix == ".rs") or name in {"kit/build-release.sh", "assets/logo/colour.rgba"}:
            selected |= DESKTOP
        elif name == "kit/build-panvk.sh" or (name.startswith("kit/panvk/") and path.suffix != ".md"):
            # PanVK is built by build-release.sh and carried in both kits.
            selected |= DESKTOP
        elif name == "kit/Containerfile.windows" or name == "assets/logo/pocket-native.ico":
            selected.add("windows")
        elif name == "assets/logo/pocket-native.png":
            selected.add("linux")
        elif name.startswith("android/") and path.suffix in {".rs", ".toml", ".java", ".xml", ".png"}:
            selected.add("android")
        elif name.startswith("scripts/android/") and (path.suffix == ".sh" or path.name in {"Containerfile", "driver-licenses.txt"}):
            selected.add("android")
        elif name.startswith(("scripts/container/", "scripts/device/")) and (path.suffix == ".sh" or path.name == "Containerfile"):
            selected |= DESKTOP
        elif (name.startswith("scripts/") and path.suffix == ".ps1") or (len(path.parts) == 1 and path.suffix == ".bat"):
            selected.add("windows")
        elif (name.startswith("scripts/") and path.suffix == ".sh") or (len(path.parts) == 1 and path.suffix == ".desktop"):
            selected.add("linux")
        elif name.startswith("tools/") and path.suffix == ".py" and not path.name.startswith("bake_"):
            selected |= DESKTOP
    return selected


def main():
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
    if os.environ["GITHUB_EVENT_NAME"] == "workflow_dispatch":
        platform = event.get("inputs", {}).get("platform", "all")
        selected = PLATFORMS if platform == "all" else {platform}
        if not selected <= PLATFORMS:
            raise ValueError(f"unknown platform: {platform}")
    else:
        # HEAD is GitHub's tested merge commit. --no-renames lists both paths
        # of a rename, including files removed from a platform's inputs.
        base = event["pull_request"]["base"]["sha"]
        changed = subprocess.check_output(["git", "diff", "--no-renames", "--name-only", "-z", base, "HEAD"])
        paths = changed.decode("utf-8", errors="surrogateescape").rstrip("\0").split("\0")
        selected = affected_platforms(paths)
    outputs = {
        "desktop": json.dumps(sorted(selected & DESKTOP)),
        "android": str("android" in selected).lower(),
    }
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as out:
        for key, value in outputs.items():
            print(f"{key}={value}", file=out)
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
        print("Downloadable builds: " + (", ".join(sorted(selected)) or "skipped (no build inputs changed)") + ". Artifacts expire after one day.", file=summary)


if __name__ == "__main__":
    main()
