//! building a game on the phone, for Builder.java in a process of its own:
//! the kit's build of the game's folder alone, compiled by the LLVM the app
//! downloaded, which runs through the system's loader as Android runs no
//! program an app downloaded itself.

use std::path::Path;

use jni::objects::{JByteArray, JClass, JObject, JObjectArray, JString, JValue};
use jni::sys::{jboolean, jint, jstring};
use jni::JNIEnv;
use recomp3ds::build::Event;
use recomp3ds::phone::{self, Tier};

/// whether the phone can build: its tier, how many files at once, and why
/// not, a line each.
#[no_mangle]
extern "system" fn Java_io_github_pocketnative_Builder_judge(env: JNIEnv, _class: JClass) -> jstring {
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    let verdict = phone::judge(&read("/proc/cpuinfo"), &read("/proc/meminfo"));
    let tier = match verdict.tier {
        Tier::Blocked => "blocked",
        Tier::Warned => "warned",
        Tier::Fine => "fine",
    };
    text(env, &format!("{tier}\n{}\n{}", verdict.jobs, verdict.why))
}

/// the updates and mods beside the games in a picked folder, the folder as
/// Launcher lists it: roms by their paths in it, entries a line each, the
/// path, D for a folder or F and what opens the file. Answers a line for each
/// game's update or mod, the game's path then the kit's line for it, and
/// "skip" and the path for an update or DLC taken for a game.
#[no_mangle]
extern "system" fn Java_io_github_pocketnative_Builder_extras<'a>(mut env: JNIEnv<'a>, _class: JClass<'a>, roms: JObjectArray<'a>, entries: JObjectArray<'a>) -> jstring {
    let mut strings = |array: &JObjectArray<'a>| -> Vec<String> {
        let count = env.get_array_length(array).unwrap_or(0);
        (0..count)
            .filter_map(|i| {
                let item = env.get_object_array_element(array, i).ok()?;
                env.get_string(&JString::from(item)).ok().map(String::from)
            })
            .collect()
    };
    let (roms, entries) = (strings(&roms), strings(&entries));
    let listing = zakuro_fs::extras::Listing::new(entries.iter().filter_map(|line| {
        let mut parts = line.split('\t');
        let path = std::path::PathBuf::from(parts.next()?);
        let folder = parts.next()? == "D";
        let opener = parts.next().filter(|opener| !opener.is_empty()).map(std::path::PathBuf::from);
        Some((path, folder, opener))
    }));
    let openers: std::collections::HashMap<&str, &str> = entries.iter().filter_map(|line| {
        let mut parts = line.split('\t');
        let path = parts.next()?;
        (parts.next()? == "F").then_some(())?;
        Some((path, parts.next().filter(|opener| !opener.is_empty())?))
    }).collect();
    let mut answer = String::new();
    let mut games = Vec::new();
    for rom in &roms {
        match openers.get(rom.as_str()).and_then(|opener| zakuro_fs::extras::title_of(Path::new(opener))) {
            Some((id, _)) if matches!(id >> 32, 0x0004_000E | 0x0004_008C) => answer += &format!("skip\t{rom}\n"),
            Some((id, _)) => games.push((id, std::path::PathBuf::from(rom))),
            None => {}
        }
    }
    for extra in zakuro_fs::extras::scan_listed(&games, &listing) {
        for (id, rom) in games.iter().filter(|(id, _)| extra.games.contains(id)) {
            answer += &format!("{}\t{}", rom.display(), zakuro_fs::extras::lines(&[(*id, &extra)]));
        }
    }
    text(env, &answer)
}

fn text(env: JNIEnv, text: &str) -> jstring {
    env.new_string(text).map_or(std::ptr::null_mut(), JString::into_raw)
}

/// unpacks the compiler the app came with, a tar in zstd at from, into to,
/// its files read-only as Android runs code only from those. Answers the
/// error, or null when it's unpacked.
#[no_mangle]
extern "system" fn Java_io_github_pocketnative_Builder_unpack<'a>(mut env: JNIEnv<'a>, _class: JClass<'a>, from: JString<'a>, to: JString<'a>) -> jstring {
    let outcome = (|| -> Result<(), String> {
        let from: String = env.get_string(&from).map_err(|e| e.to_string())?.into();
        let to: String = env.get_string(&to).map_err(|e| e.to_string())?.into();
        let file = std::fs::File::open(&from).map_err(|e| format!("{from}, {e}"))?;
        let mut tar = ruzstd::decoding::StreamingDecoder::new(std::io::BufReader::new(file)).map_err(|e| e.to_string())?;
        untar(&mut tar, Path::new(&to))
    })();
    match outcome {
        Ok(()) => std::ptr::null_mut(),
        Err(error) => text(env, &error),
    }
}

fn untar(tar: &mut impl std::io::Read, to: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let failed = |e: std::io::Error| format!("unpacking the compiler, {e}");
    fn at(path: &Path) -> impl Fn(std::io::Error) -> String + '_ {
        move |e| format!("unpacking the compiler, {}, {e}", path.display())
    }
    let mut header = [0u8; 512];
    loop {
        tar.read_exact(&mut header).map_err(failed)?;
        if header.iter().all(|&b| b == 0) {
            return Ok(());
        }
        let field = |at: std::ops::Range<usize>| {
            let field = &header[at];
            String::from_utf8_lossy(&field[..field.iter().position(|&b| b == 0).unwrap_or(field.len())]).trim().to_owned()
        };
        let octal = |at| u64::from_str_radix(&field(at), 8).map_err(|_| "a size in the compiler's archive isn't a number".to_owned());
        let name = match field(345..500) {
            prefix if prefix.is_empty() => field(0..100),
            prefix => format!("{prefix}/{}", field(0..100)),
        };
        if !Path::new(&name).components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir)) {
            return Err(format!("the compiler's archive names {name}, outside it"));
        }
        let path = to.join(Path::new(&name).components().filter(|c| matches!(c, std::path::Component::Normal(_))).collect::<std::path::PathBuf>());
        let (size, mode) = (octal(124..136)?, octal(100..108)? as u32);
        match header[156] {
            b'5' => std::fs::create_dir_all(&path).map_err(at(&path))?,
            b'0' | 0 => {
                std::fs::create_dir_all(path.parent().unwrap_or(to)).map_err(at(&path))?;
                let mut file = std::fs::File::create(&path).map_err(at(&path))?;
                if std::io::copy(&mut std::io::Read::take(&mut *tar, size), &mut file).map_err(failed)? != size {
                    return Err("the compiler's archive is cut short".to_owned());
                }
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode & 0o555)).map_err(at(&path))?;
            }
            kind => return Err(format!("the compiler's archive holds {name} of a kind not unpacked, {kind}")),
        }
        std::io::copy(&mut std::io::Read::take(&mut *tar, (512 - size % 512) % 512), &mut std::io::sink()).map_err(failed)?;
    }
}

/// builds the game at paths[0], its folder going in paths[1]'s "Pocket
/// Native", with the kit's titles at paths[2], working in paths[3], with
/// the keys at paths[4] when not empty and the compiler in paths[5], the
/// shaders the game's models need listed when precache,
/// telling listener how it goes and asking it for downloads. Answers the
/// error, or null when it built.
#[no_mangle]
extern "system" fn Java_io_github_pocketnative_Builder_build<'a>(mut env: JNIEnv<'a>, _class: JClass<'a>, paths: JObjectArray<'a>, jobs: jint, precache: jboolean, listener: JObject<'a>) -> jstring {
    let outcome = (|| -> Result<(), String> {
        let mut path = |i| -> Result<String, String> {
            let item = env.get_object_array_element(&paths, i).map_err(|e| e.to_string())?;
            env.get_string(&JString::from(item)).map(String::from).map_err(|e| e.to_string())
        };
        let [rom, out, kit, work, keys, tools, extras] = [path(0)?, path(1)?, path(2)?, path(3)?, path(4)?, path(5)?, path(6)?];
        // the updates and mods ticked, or for a game built again none given
        let picked = match extras.as_str() {
            "" => None,
            file => Some(std::fs::read_to_string(file).map(|text| zakuro_fs::extras::from_lines(&text)).map_err(|e| format!("{file}, {e}"))?),
        };
        let tools = Path::new(&tools);
        std::env::set_var("RECOMP_LOADER", "/system/bin/linker64");
        std::env::set_var("CC", tools.join("bin/clang"));
        std::env::set_var("RECOMP_LD", tools.join("bin/ld.lld"));
        std::env::set_var("RECOMP_TARGET", "aarch64-linux-gnu");
        std::env::set_var("RECOMP_A64", "1");
        std::env::set_var("RECOMP_CFLAGS", format!("-DRECOMP_FASTMEM -ffreestanding -nostdlibinc -isystem {}", tools.join("include").display()));
        std::env::set_var("RECOMP_JOBS", jobs.max(1).to_string());
        // Android has no /tmp, where clang puts an assembly file preprocessed
        let tmp = Path::new(&work).join("tmp");
        std::fs::create_dir_all(&tmp).map_err(|e| format!("{}, {e}", tmp.display()))?;
        std::env::set_var("TMPDIR", &tmp);

        let vm = env.get_java_vm().map_err(|e| e.to_string())?;
        let listener = env.new_global_ref(&listener).map_err(|e| e.to_string())?;
        // the build's threads say how it goes too, each attached for it
        let tell = |line: String| {
            if let Ok(mut env) = vm.attach_current_thread() {
                if let Ok(line) = env.new_string(line) {
                    let _ = env.call_method(listener.as_obj(), "note", "(Ljava/lang/String;)V", &[JValue::Object(&line)]);
                }
            }
        };
        let events = |event: Event| match event {
            Event::Generated { files, bytes, .. } => tell(format!("wrote {files} files, {} MiB of C", bytes >> 20)),
            Event::Note(note) => tell(note),
            Event::Compiled { done, total } => {
                if let Ok(mut env) = vm.attach_current_thread() {
                    let _ = env.call_method(listener.as_obj(), "compiled", "(II)V", &[JValue::Int(done as i32), JValue::Int(total as i32)]);
                }
            }
            Event::Built { took, .. } => tell(format!("compiled in {took:.0?}")),
            Event::Installed(_) => {}
        };
        let fetch = |url: &str| -> Result<Vec<u8>, String> {
            let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
            let url = env.new_string(url).map_err(|e| e.to_string())?;
            let got = env.call_method(listener.as_obj(), "fetch", "(Ljava/lang/String;)[B", &[JValue::Object(&url)]).and_then(|value| value.l());
            match got {
                Ok(bytes) if !bytes.is_null() => env.convert_byte_array(JByteArray::from(bytes)).map_err(|e| e.to_string()),
                _ => {
                    let _ = env.exception_clear();
                    Err(format!("could not download {}", env.get_string(&url).map(String::from).unwrap_or_default()))
                }
            }
        };
        let keys = (!keys.is_empty()).then(|| Path::new(&keys));
        let kit = recomp3ds::kit::Kit {
            rom: Path::new(&rom),
            out: Path::new(&out),
            kit: Path::new(&kit),
            work: Path::new(&work),
            precache: precache != 0,
            keys,
            game_only: true,
            fetch: Some(&fetch),
            extras: picked.as_deref(),
        };
        let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
        tell(format!("this phone: {}", phone::judge(&read("/proc/cpuinfo"), &read("/proc/meminfo")).cores));
        recomp3ds::kit::run(&kit, &events)
    })();
    match outcome {
        Ok(()) => std::ptr::null_mut(),
        Err(error) => text(env, &error),
    }
}
