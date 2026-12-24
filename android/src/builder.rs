//! building a game on the phone, for Builder.java in a process of its own:
//! the kit's build of the game's folder alone, translated without a compiler.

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

/// the updates and mods beside the games in a picked folder. entries a line
/// each, the path, D for a folder or F and what opens the file. answers the
/// game's path and the kit's line for each, and "skip" and the path for an
/// update or DLC taken for a game.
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

/// builds the game at paths[0] into paths[1]'s "Pocket Native", with the titles
/// at paths[2], working in paths[3], and the keys at paths[4] when not empty.
/// answers the error, or null when it built.
#[no_mangle]
extern "system" fn Java_io_github_pocketnative_Builder_build<'a>(mut env: JNIEnv<'a>, _class: JClass<'a>, paths: JObjectArray<'a>, jobs: jint, precache: jboolean, listener: JObject<'a>) -> jstring {
    let outcome = (|| -> Result<(), String> {
        let mut path = |i| -> Result<String, String> {
            let item = env.get_object_array_element(&paths, i).map_err(|e| e.to_string())?;
            env.get_string(&JString::from(item)).map(String::from).map_err(|e| e.to_string())
        };
        let [rom, out, kit, work, keys, extras] = [path(0)?, path(1)?, path(2)?, path(3)?, path(4)?, path(5)?];
        // the updates and mods ticked, or for a game built again none given
        let picked = match extras.as_str() {
            "" => None,
            file => Some(std::fs::read_to_string(file).map(|text| zakuro_fs::extras::from_lines(&text)).map_err(|e| format!("{file}, {e}"))?),
        };
        std::env::set_var("RECOMP_JOBS", jobs.max(1).to_string());
        std::env::set_var("RECOMP_FAR", "1");
        // the app keeps a game's code as one file
        std::env::set_var("RECOMP_PIECE", usize::MAX.to_string());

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
        let events = |event: Event| {
            if let Event::Note(note) = event {
                tell(note);
            }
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
            on_card: false,
            moves: false,
        };
        let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
        tell(format!("this phone: {}", phone::judge(&read("/proc/cpuinfo"), &read("/proc/meminfo")).cores));
        recomp3ds::kit::translated(&kit, &events).map(drop)
    })();
    match outcome {
        Ok(()) => std::ptr::null_mut(),
        Err(error) => text(env, &error),
    }
}

/// what a game's code doesn't have, translated beside it.
pub fn translate(rom: &Path, library: &Path, jobs: usize, low: bool) -> Result<(), String> {
    let update = Some(rom.with_extension("update.3ds")).filter(|update| update.is_file());
    let options = recomp3ds::bare::Options { jobs, far: !low, ..recomp3ds::bare::Options::from_env() };
    recomp3ds::bare::build(rom, update.as_deref(), library, &options, &|line| log::debug!("{line}"))
}
