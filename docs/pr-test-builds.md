# Downloadable PR test builds

The **PR test builds** workflow packages the tested PR merge commit as a
Windows EXE, Linux x86_64 AppImage, or Android ARM64 APK. Open the workflow
run under the PR's **Checks**, then download its **Artifacts**. Downloads
require a GitHub login and expire after **one day**, the minimum supported
artifact retention. Re-run the workflow if a download has expired. After
downloading an AppImage, make it executable (`chmod +x *.AppImage`).

Only affected platforms are packaged:

| Change | Builds |
| --- | --- |
| Shared Rust code, engine shaders, Cargo manifests/lockfile, compiler configuration, embedded frontend fonts/logo | All three |
| Game profiles, overrides and shader lists bundled with the kit/APK | All three |
| Desktop kit UI, embedded desktop logo or the PanVK build both kits carry | EXE and AppImage |
| Windows scripts, resource icon or Windows build container | EXE |
| Linux scripts, desktop metadata or AppImage PNG | AppImage |
| Android Rust, Java, manifest, resources or APK packaging | APK |
| Docs, repository settings, web-only changes, source artwork or offline asset generators | None |

The small selection job still runs on every PR and tests the path rules.
Deleted files and both sides of a rename are considered. Existing **CI**
builds/tests are separate and unchanged. When introducing another compiled
input type or packaging path, update `.github/scripts/pr-builds.py` and its
tests so future PRs select it.

Once the workflow exists on the repository's default branch, **Actions →
PR test builds → Run workflow** can package any selected branch. Choose
all platforms or one. This is also useful if the automatic filters miss a
new input. New PR commits cancel obsolete builds for that PR.

These are unsigned desktop test builds, not releases. They carry the kit
and its freshly built recompiler and handheld engine. The APK uses
`io.github.pocketnative.test` and the name **Pocket Native (test)**, so it
installs beside the official app. Each run creates a temporary test key:
updating a previous test APK may require uninstalling it, removing its app
data. No release keys or other secrets are used.

The APK carries what the release APK does: besides the app, the LLVM
compiler, Turnip and libadrenotools (its library and the hooks it loads).
These are taken from the pinned official v0.7.2 APK rather than rebuilt,
checking that APK's digest, the compiler's digest against `Builder.java`
and Turnip's version against `Drivers.java`. It rebuilds the app, not LLVM
or Mesa. Bump the release URL and digest in
`.github/scripts/android-prebuilts.py` with each release.
Java compilation and D8 use Java 17, matching the Android build container;
the SDK's Build Tools 34 are not compatible with all newer javac metadata.

The workflow uses `pull_request`, a read-only repository token, and hosted
runners. Fork PRs may need maintainer approval before Actions runs. Only
the final EXE, AppImage and test APK are uploaded; no signing keys, build
directories or GitHub Releases are published.

For local desktop packaging, `bash kit/build-release.sh out linux` or
`bash kit/build-release.sh out windows` builds only that system's kit.
Omitting the platform retains the usual two-platform release build.
