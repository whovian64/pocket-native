import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("pr_builds", Path(__file__).with_name("pr-builds.py"))
builds = importlib.util.module_from_spec(spec)
spec.loader.exec_module(builds)


class BuildSelection(unittest.TestCase):
    def test_skip_non_inputs(self):
        for path in ["README.md", "docs/settings.md", "engine/core/README.md", "kit/windows-icons.md", "kit/build-turnip.sh", "kit/build-llvm.sh", ".github/FUNDING.yml", ".github/settings.yml", ".github/workflows/ci.yml", "web/main.js", "assets/logo/source/pocket-native.svg", "tools/bake_logo.py", "kit/llvm/in-process.patch"]:
            with self.subTest(path=path):
                self.assertEqual(builds.affected_platforms([path]), set())

    def test_shared_compiled_and_bundled_inputs(self):
        for path in ["Cargo.lock", "Cargo.toml", "rust-toolchain.toml", ".cargo/config.toml", "engine/core/src/lib.rs", "engine/gpu/shaders/raster.frag", "frontend/src/settings.rs", "recompiler/abi/recomp.h", "titles/0004000000030800/profile.toml", "titles/0004000000030800/shaders.txt", "titles/0004000000030800/overrides/memcpy.c", "assets/fonts/menu.font", "assets/logo/mono.alpha"]:
            with self.subTest(path=path):
                self.assertEqual(builds.affected_platforms([path]), builds.PLATFORMS)

    def test_platform_specific_inputs(self):
        cases = {
            "kit/src/main.rs": {"windows", "linux"},
            "kit/build.rs": {"windows", "linux"},
            "kit/Cargo.toml": {"windows", "linux"},
            "assets/logo/colour.rgba": {"windows", "linux"},
            "kit/build-release.sh": {"windows", "linux"},
            "scripts/device/run.sh": {"windows", "linux"},
            "scripts/container/Containerfile": {"windows", "linux"},
            "scripts/build.ps1": {"windows"},
            "Build a game.bat": {"windows"},
            "assets/logo/pocket-native.ico": {"windows"},
            "kit/Containerfile.windows": {"windows"},
            "scripts/build.sh": {"linux"},
            "kit/build-panvk.sh": {"windows", "linux"},
            "kit/panvk/pocket-native.patch": {"windows", "linux"},
            "assets/logo/pocket-native.png": {"linux"},
            ".github/scripts/package-appimage.sh": {"linux"},
            "android/src/builder.rs": {"android"},
            "android/Cargo.toml": {"android"},
            "android/app/java/io/github/pocketnative/Launcher.java": {"android"},
            "android/app/java/io/github/pocketnative/Drivers.java": {"android"},
            "android/app/AndroidManifest.xml": {"android"},
            "android/app/res/mipmap-mdpi/ic_launcher.png": {"android"},
            "scripts/android/inside.sh": {"android"},
            "scripts/android/driver-licenses.txt": {"android"},
            ".github/scripts/build-test-apk.sh": {"android"},
            ".github/scripts/android-prebuilts.py": {"android"},
        }
        for path, expected in cases.items():
            with self.subTest(path=path):
                self.assertEqual(builds.affected_platforms([path]), expected)

    def test_mixed_changes(self):
        self.assertEqual(builds.affected_platforms(["docs/compatibility.md", "scripts/build.ps1", "android/src/lib.rs"]), {"windows", "android"})

    def test_workflow_change_exercises_all_jobs(self):
        self.assertEqual(builds.affected_platforms([".github/workflows/pr-builds.yml"]), builds.PLATFORMS)

    def test_event_diff_and_manual_selection(self):
        # Exercise real git diffs: deleting a compiled input still rebuilds;
        # moving it out of its source directory also cannot evade detection.
        script = Path(__file__).with_name("pr-builds.py").resolve()
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            def git(*args):
                return subprocess.check_output(["git", "-c", "user.name=CI test", "-c", "user.email=ci@example.invalid", *args], cwd=root).decode().strip()
            git("init", "-q")
            source = root / "android/src/lib.rs"
            source.parent.mkdir(parents=True)
            source.write_text("// compiled input\n")
            git("add", ".")
            git("commit", "-qm", "base")
            base = git("rev-parse", "HEAD")
            source.rename(root / "saved-source.txt")
            git("add", "-A")
            git("commit", "-qm", "move input out of source tree")
            event = root / "event.json"
            output = root / "output.txt"
            summary = root / "summary.md"
            env = dict(os.environ, GITHUB_EVENT_PATH=str(event), GITHUB_OUTPUT=str(output), GITHUB_STEP_SUMMARY=str(summary))
            for kind, payload, expected in [
                ("pull_request", {"pull_request": {"base": {"sha": base}}}, 'desktop=[]\nandroid=true\n'),
                ("workflow_dispatch", {"inputs": {"platform": "windows"}}, 'desktop=["windows"]\nandroid=false\n'),
                ("workflow_dispatch", {"inputs": {"platform": "all"}}, 'desktop=["linux", "windows"]\nandroid=true\n'),
            ]:
                with self.subTest(event=kind, payload=payload):
                    event.write_text(json.dumps(payload))
                    output.write_text("")
                    subprocess.run([sys.executable, str(script)], cwd=root, env=dict(env, GITHUB_EVENT_NAME=kind), check=True)
                    self.assertEqual(output.read_text(), expected)


if __name__ == "__main__":
    unittest.main()
