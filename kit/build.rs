//! the kit packed by kit/build-release.sh, carried in the program when
//! POCKET_NATIVE_KIT_PACK names it, nothing otherwise.

fn main() {
    windows_icon();
    println!("cargo:rerun-if-env-changed=POCKET_NATIVE_KIT_PACK");
    let out = std::path::Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("kit.pack");
    match std::env::var_os("POCKET_NATIVE_KIT_PACK") {
        Some(pack) => {
            println!("cargo:rerun-if-changed={}", pack.to_string_lossy());
            std::fs::copy(&pack, &out).expect("the kit's pack");
        }
        None => std::fs::write(&out, []).unwrap(),
    }
}

// Use the target's resource compiler, including when cross-building the
// Windows release in kit/Containerfile.windows. No icon tools are needed
// for Linux builds.
fn windows_icon() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=../assets/logo/pocket-native.ico");
    println!("cargo:rerun-if-env-changed=WINDRES");
    println!("cargo:rerun-if-env-changed=RC");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let icon = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../assets/logo/pocket-native.ico");
    let rc = out.join("icon.rc");
    // Forward slashes also work with rc.exe and avoid RC string escapes.
    std::fs::write(
        &rc,
        format!(
            "1 ICON \"{}\"\n",
            icon.display().to_string().replace('\\', "/")
        ),
    )
    .expect("write the icon resource");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let resource = out.join(if msvc { "icon.res" } else { "icon.o" });
    let mut command = if msvc {
        let mut command =
            std::process::Command::new(std::env::var_os("RC").unwrap_or_else(|| "rc.exe".into()));
        command.arg("/nologo").arg("/fo").arg(&resource).arg(&rc);
        command
    } else {
        let target = std::env::var("TARGET").unwrap();
        let compiler = match target.as_str() {
            "x86_64-pc-windows-gnu" => "x86_64-w64-mingw32-windres",
            "i686-pc-windows-gnu" => "i686-w64-mingw32-windres",
            _ => panic!("set WINDRES for Windows target {target}"),
        };
        let mut command = std::process::Command::new(
            std::env::var_os("WINDRES").unwrap_or_else(|| compiler.into()),
        );
        command
            .arg("--input")
            .arg(&rc)
            .arg("--output")
            .arg(&resource)
            .arg("--output-format=coff");
        command
    };
    assert!(
        command
            .status()
            .expect("run the Windows resource compiler")
            .success(),
        "compile the Windows icon"
    );
    println!(
        "cargo:rustc-link-arg-bin=pocket-native-kit={}",
        resource.display()
    );
}
