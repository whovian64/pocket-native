//! Pocket Native's game on Android: the NativeActivity the launcher starts
//! in a process of its own for one game, whose window the screens go to and
//! whose key and motion events become the pad's buttons, sticks and touch.
//! Quitting ends the process, which leaves the launcher showing again.
//!
//! The launcher names the game's build folder in the intent's "game" extra,
//! its sysdata/ and vertex/, and the folder on shared storage it is in, laid
//! out as recompiler/abi/src/folders.rs says, in "root": the ROM in roms/, the
//! saves and the log in saves/<title id>/. The game's code is code/<title id>.so in the app's own
//! storage, the one place Android loads code from, and the profiles,
//! settings and the shader cache are beside it.
//!
//! On a handheld with a second display, the RG DS's bottom panel, one of
//! the screens goes there by itself: SecondScreen.java shows a Presentation
//! on it, whose surface and touches come back here through JNI. Under
//! GammaOS's DualStack the window is both panels stacked, and the screens go
//! on its halves, with no Presentation.

#![cfg(target_os = "android")]

mod builder;
mod keys;

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use android_activity::input::{Axis, InputEvent, KeyAction, Keycode, MotionAction};
use android_activity::{AndroidApp, InputStatus, MainEvent, PollEvent};
use jni::objects::{JClass, JObject, JObjectArray, JString, JValue};
use jni::sys::{jboolean, jfloat, jint, JNI_TRUE};
use recomp3ds::abi::folders::Folders;
use jni::{JNIEnv, JavaVM, NativeMethod};

use pocket_native::input::{self, Pad, A, B, DOWN, FN, L1, L2, L3, LEFT, R1, R2, R3, RIGHT, SELECT, START, UP, X, Y};

/// how far the frontend's sticks go, as input::stick takes them.
const STICK: f32 = 1800.0;
/// AINPUT_SOURCE_CLASS_JOYSTICK and AINPUT_SOURCE_TOUCHSCREEN's bits.
const JOYSTICK: u32 = 0x0000_0010;
const TOUCHSCREEN: u32 = 0x0000_1002;

#[no_mangle]
fn android_main(app: AndroidApp) {
    let own = app.internal_data_path().unwrap_or_else(|| PathBuf::from("/data/local/tmp/pocket-native"));
    let (folder, root) = match (extra(&app, "game"), extra(&app, "root")) {
        (Ok(Some(folder)), Ok(Some(root))) => (PathBuf::from(folder), Folders::new(root)),
        // started without a game, from a shortcut to this activity
        _ => std::process::exit(2),
    };
    let id = folder.file_name().map(|id| id.to_string_lossy().into_owned()).unwrap_or_default();
    let data = root.saves(&id);
    let _ = std::fs::create_dir_all(&data);
    let _ = std::fs::create_dir_all(own.join("config"));
    let _ = KEYBOARD.set(keys::read(&own.join("config").join("keyboard.txt")));
    set_up(&own, &folder, &root, &data);
    unpack_drivers(&app, &own);
    let panicked = data.join("panic.txt");
    std::panic::set_hook(Box::new(move |info| {
        log::error!("{info}");
        let _ = std::fs::write(&panicked, info.to_string());
    }));

    // the screens can only go up once the activity has its window
    let mut window = None;
    while window.is_none() {
        app.poll_events(Some(Duration::from_millis(100)), |event| {
            if let PollEvent::Main(MainEvent::InitWindow { .. }) = event {
                window = app.native_window();
            }
        });
    }
    let window = window.unwrap();
    let (window_width, window_height) = (window.width(), window.height());
    // a window half again taller than wide is both panels stacked, as
    // GammaOS's DualStack gives it to an app on its list: 640x960 on the RG
    // DS, where the app's own is 640x480. A phone held upright is taller still
    let stacked = window_height * 2 == window_width * 3;
    zakuro_gpu::set_stacked(stacked);
    zakuro_gpu::set_window(window.ptr().as_ptr().cast());
    let refresh = display_refresh(&app);
    if refresh > 0.0 {
        log::info!("the display refreshes up to {refresh:.0} Hz");
        zakuro_gpu::set_refresh_rate(refresh as f64);
    }
    for axis in [Axis::Z, Axis::Rz, Axis::Rx, Axis::Ry, Axis::HatX, Axis::HatY, Axis::Ltrigger, Axis::Rtrigger, Axis::Gas, Axis::Brake] {
        app.enable_motion_axis(axis);
    }

    let pad = input::share();
    if stacked {
        log::info!("a {window_width}x{window_height} window, both panels stacked by GammaOS's DualStack");
    } else if !own.join("config").join("one-screen").exists() {
        match show_second_screen(&app) {
            Ok(true) => log::info!("asked for the second screen"),
            Ok(false) => log::info!("no second display, both screens on this one"),
            Err(error) => log::warn!("could not show the second screen, {error}"),
        }
    }
    ACTIVITY.store(app.activity_as_ptr(), Ordering::Relaxed);
    VM.store(app.vm_as_ptr(), Ordering::Relaxed);
    let _ = pocket_native::BEFORE_EXIT.set(finish);
    let _ = pocket_native::CLIPBOARD.set(clipboard);
    let _ = pocket_native::WIRELESS.set(wireless);
    match register_picker(&app) {
        Ok(()) => {
            let _ = pocket_native::PICK_DRIVER.set(pick_driver);
        }
        Err(error) => log::warn!("no driver picker, {error}"),
    }
    {
        let pad = pad.clone();
        let _ = std::thread::Builder::new().name("motion".into()).spawn(move || read_motion(&pad));
    }
    // Download Play's folder has no game of its own, the frontend takes the folder
    let rom = Some(root.rom(&id)).filter(|rom| rom.is_file()).unwrap_or_else(|| folder.clone()).to_string_lossy().into_owned();
    let game = std::thread::Builder::new().name("game".into()).spawn(move || pocket_native::run(vec![rom])).expect("a thread for the game");

    let mut window = Some(window);
    let (mut last_size, mut last_turn) = (None, std::time::Instant::now());
    // the frame rate the window was asked for, the game's wish
    let mut asked = (0.0, std::ptr::null_mut());
    loop {
        app.poll_events(Some(Duration::from_millis(8)), |event| match event {
            // the app away holds the game still, back it goes on
            PollEvent::Main(MainEvent::Pause) => input::PAUSED.store(true, Ordering::Relaxed),
            PollEvent::Main(MainEvent::Resume { .. }) => input::PAUSED.store(false, Ordering::Relaxed),
            // its window goes while it is away, the renderer letting go of it
            // first, and a new one comes back
            PollEvent::Main(MainEvent::TerminateWindow { .. }) => {
                zakuro_gpu::set_window(std::ptr::null_mut());
                window = None;
            }
            PollEvent::Main(MainEvent::InitWindow { .. }) => {
                window = app.native_window();
                if let Some(window) = &window {
                    zakuro_gpu::set_window(window.ptr().as_ptr().cast());
                }
            }
            // closed for good, which ends the game as quitting from the menu does
            PollEvent::Main(MainEvent::Destroy) => input::QUIT.store(true, Ordering::Relaxed),
            _ => {}
        });
        // the refresh rate the game wants, interpolating above 60, asked
        // of the window, again of a new one
        let wanted = (zakuro_gpu::asked_frame_rate(), window.as_ref().map_or(std::ptr::null_mut(), |window| window.ptr().as_ptr()));
        if wanted != asked && !wanted.1.is_null() {
            if wanted.0 > 0.0 || asked.0 > 0.0 {
                // SAFETY: the activity's window, which it keeps while it is
                // ours; 0 is the default compatibility
                let result = unsafe { ANativeWindow_setFrameRate(wanted.1, wanted.0 as f32, 0) };
                log::info!("asked the display for {} fps, {result}", wanted.0);
                refresh_at(wanted.0 as f32);
            }
            asked = wanted;
        }
        // the window's size now, which turns with the phone
        let size = window.as_ref().map(|window| (window.width(), window.height()));
        // which way the device is turned, for the motion sensors' axes: upside
        // down the window keeps its size
        let turned = input::MOTION.load(Ordering::Relaxed) && last_turn.elapsed() > Duration::from_secs(1);
        if let Some((width, height)) = size.filter(|&size| turned || last_size != Some(size)) {
            (last_size, last_turn) = (size, std::time::Instant::now());
            PORTRAIT.store(height > width, Ordering::Relaxed);
            ROTATION.store(display_rotation(&app), Ordering::Relaxed);
        }
        if let (Ok(mut events), Some(size)) = (app.input_events_iter(), size) {
            while events.next(|event| handle(event, &pad, size)) {}
        }
        // run only returns when it panicked, it ends the process otherwise
        if game.is_finished() {
            finish(1);
            std::process::exit(1);
        }
    }
}

/// the frontend's places and switches, as engine/run gives them on ArkOS.
fn set_up(own: &Path, folder: &Path, root: &Folders, data: &Path) {
    let _ = std::env::set_current_dir(folder);
    std::env::set_var("POCKET_NATIVE_LOG", data.join("log.txt"));
    std::env::set_var("ZAKURO_FAST", "1");
    std::env::set_var("ZAKURO_ROOT", root.root());
    std::env::set_var("ZAKURO_DATA", data);
    if let Some(id) = folder.file_name() {
        std::env::set_var("ZAKURO_RECOMPILED", own.join("code").join(id).with_extension("so"));
    }
    // where the game ran code its build missed, in its folder on the card as
    // on ArkOS, which the kit's rebuild takes from games/<title id>: beside
    // the code, in the app's own storage, nobody could copy it out
    let hints = folder.join("title.hints");
    if let Some(id) = folder.file_name() {
        // what a game wrote beside its code before, copied over once
        let before = own.join("code").join(id).with_extension("hints");
        if !hints.exists() && std::fs::read(&before).and_then(|bytes| std::fs::write(&hints, bytes)).is_ok() {
            let _ = std::fs::remove_file(&before);
        }
    }
    std::env::set_var("ZAKURO_HINTS", hints);
    std::env::set_var("ZAKURO_SHADER_MANIFEST", data.join("shaders.txt"));
    std::env::set_var("ZAKURO_VERTEX_LIST", folder.join("vertex").join("vertex.txt"));
    std::env::set_var("POCKET_NATIVE_TITLES", own.join("titles"));
    std::env::set_var("POCKET_NATIVE_CONFIG", own.join("config"));
    std::env::set_var("POCKET_NATIVE_DRIVERS", own.join("drivers"));
    let drops = data.join("drops.txt");
    if let Ok(rules) = std::fs::read_to_string(drops) {
        std::env::set_var("ZAKURO_DROP_DRAWS", rules.trim());
    }
    // the temporary directory, where profiles and screenshots go, is the
    // data directory: an app may not write the system's
    std::env::set_var("TMPDIR", data);
    // the cache, where the renderer keeps the shaders the GPU's driver
    // compiled for the next run. an app has no HOME, without this every run
    // compiled every shader again, the driver's compiler busy for minutes
    // and new effects late to show up
    std::env::set_var("XDG_CACHE_HOME", own.join("cache"));
    // Mesa keeps no cache on Android unless told, so Turnip compiled every
    // pipeline again each run: Zelda's file select ran at 78% on a Thor
    std::env::set_var("MESA_SHADER_CACHE_DISABLE", "false");
    // env.txt in the saves, NAME=value a line, sets the switches a shell would, for
    // trying one without a new build: ZAKURO_HOST_PROFILE=1800,600 and the like
    let env = data.join("env.txt");
    let read = std::fs::read_to_string(&env);
    if let Err(error) = &read {
        // one adb wrote as root with no read for others, which the app may
        // not open: the log says so rather than nothing
        if env.exists() {
            std::env::set_var("POCKET_NATIVE_NOTE", format!("switches from saves/{}/env.txt: none, it could not be read ({error}); adb shell chmod 666 it", id(data)));
        }
    }
    if let Ok(text) = read {
        let mut taken = Vec::new();
        for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
            if let Some((name, value)) = line.split_once('=') {
                std::env::set_var(name.trim(), value.trim());
                taken.push(format!("{}={}", name.trim(), value.trim()));
            }
        }
        std::env::set_var("POCKET_NATIVE_NOTE", format!("switches from saves/{}/env.txt: {}", id(data), taken.join(", ")));
    }
}

/// the title id of a game's saves folder.
fn id(data: &Path) -> String {
    data.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// the Turnip the app carries, and libadrenotools' hooks, out of the APK
/// into the app's own storage, where a driver loads from, the first time a
/// game may draw with a driver of its own: by default on a Qualcomm GPU, as
/// its kernel driver shows before GL names it.
fn unpack_drivers(app: &AndroidApp, own: &Path) {
    let (Some(folder), drivers) = pocket_native::vulkan_driver(Path::new("/dev/kgsl-3d0").exists()) else { return };
    let hooks = own.join("adrenotools");
    let mut notes = Vec::new();
    match unpack(app, "adrenotools", &["libhook_impl.so", "libmain_hook.so"], &hooks) {
        Ok(()) => std::env::set_var("ZAKURO_ADRENOTOOLS_HOOKS", hooks),
        Err(error) => notes.push(format!("libadrenotools' hooks did not unpack, {error}")),
    }
    if folder == drivers.join("turnip") {
        if let Err(error) = unpack(app, "drivers/turnip", &["meta.json", "libvulkan_freedreno.so"], &folder) {
            notes.push(format!("the Turnip in the app did not unpack, {error}"));
        }
    }
    if !notes.is_empty() {
        let before = std::env::var("POCKET_NATIVE_NOTE").map(|note| note + "; ").unwrap_or_default();
        std::env::set_var("POCKET_NATIVE_NOTE", before + &notes.join("; "));
    }
}

/// the assets in the APK's folder into the folder, unless it has them
/// already: a new folder beside it, put in its place once whole.
fn unpack(app: &AndroidApp, dir: &str, names: &[&str], to: &Path) -> Result<(), String> {
    use std::io::Read;
    let assets = app.asset_manager();
    let open = |name: &str| std::ffi::CString::new(format!("{dir}/{name}")).ok().and_then(|path| assets.open(&path)).ok_or_else(|| format!("no {dir}/{name} in the app"));
    // the small ones byte for byte, the driver by its size
    let same = names.iter().all(|name| {
        let Ok(mut asset) = open(name) else { return false };
        let (length, mut bytes) = (asset.length(), Vec::new());
        std::fs::metadata(to.join(name)).is_ok_and(|file| file.len() == length as u64)
            && (length > 1 << 20 || (asset.read_to_end(&mut bytes).is_ok() && std::fs::read(to.join(name)).is_ok_and(|file| file == bytes)))
    });
    if same {
        return Ok(());
    }
    let part = to.with_file_name(format!(".{}.part", to.file_name().and_then(|name| name.to_str()).unwrap_or("unpacking")));
    let _ = std::fs::remove_dir_all(&part);
    std::fs::create_dir_all(&part).map_err(|error| error.to_string())?;
    for name in names {
        let mut asset = open(name)?;
        let mut file = std::fs::File::create(part.join(name)).map_err(|error| error.to_string())?;
        std::io::copy(&mut asset, &mut file).and_then(|_| file.sync_all()).map_err(|error| format!("{name}, {error}"))?;
    }
    let _ = std::fs::remove_dir_all(to);
    std::fs::rename(&part, to).map_err(|error| error.to_string())
}

/// one event into the pad, handled when it was the gamepad's or the touch
/// screen's, so that the system does not take B for back.
fn handle(event: &InputEvent, pad: &std::sync::Mutex<Pad>, size: (i32, i32)) -> InputStatus {
    match event {
        InputEvent::KeyEvent(key) => {
            let Some(code) = button(key.key_code(), key.source().into()) else { return InputStatus::Unhandled };
            let mut pad = pad.lock().unwrap();
            // a phone's own back and menu keys leave the touch controls up
            pad.pad_used |= !matches!(key.key_code(), Keycode::Back | Keycode::Menu);
            // the circle pad's keys push the left stick all the way
            if let Some(way) = input::LEFT_STICK.iter().position(|&stick| stick == code) {
                let bit = 1 << way;
                let held = match key.action() {
                    KeyAction::Down => KEY_STICK.fetch_or(bit, Ordering::Relaxed) | bit,
                    KeyAction::Up => KEY_STICK.fetch_and(!bit, Ordering::Relaxed) & !bit,
                    _ => KEY_STICK.load(Ordering::Relaxed),
                };
                let push = |less: u8, more: u8| (i32::from(held & more != 0) - i32::from(held & less != 0)) * STICK as i32;
                pad.axes[0] = push(4, 8);
                pad.axes[1] = push(1, 2);
                return InputStatus::Handled;
            }
            match key.action() {
                KeyAction::Down => {
                    pad.keys.insert(code);
                }
                KeyAction::Up => {
                    pad.keys.remove(&code);
                    pad.let_go.insert(code);
                }
                _ => {}
            }
            InputStatus::Handled
        }
        InputEvent::MotionEvent(motion) => {
            let source: u32 = motion.source().into();
            let mut pad = pad.lock().unwrap();
            if source & TOUCHSCREEN == TOUCHSCREEN {
                let at = |index: usize| {
                    let pointer = motion.pointer_at_index(index);
                    let (x, y) = to_layout(pointer.x(), pointer.y(), size);
                    (pointer.pointer_id(), x, y)
                };
                // every finger down but the one going up
                let leaving = match motion.action() {
                    MotionAction::Up | MotionAction::PointerUp => Some(motion.pointer_index()),
                    _ => None,
                };
                pad.fingers = match motion.action() {
                    MotionAction::Cancel => Vec::new(),
                    _ => (0..motion.pointer_count()).filter(|&index| Some(index) != leaving).map(at).collect(),
                };
                if let Some(index) = leaving {
                    pad.lifted.push(at(index));
                }
                pad.pad_used = false;
                InputStatus::Handled
            } else if source & JOYSTICK == JOYSTICK {
                let pointer = motion.pointer_at_index(0);
                let axis = |axis: Axis| pointer.axis_value(axis);
                // the right stick is Z and RZ on most Android pads, RX and RY on some
                let (right_x, right_y) = if axis(Axis::Z) == 0.0 && axis(Axis::Rz) == 0.0 {
                    (axis(Axis::Rx), axis(Axis::Ry))
                } else {
                    (axis(Axis::Z), axis(Axis::Rz))
                };
                pad.pad_used |= [Axis::X, Axis::Y, Axis::HatX, Axis::HatY].iter().any(|&moved| axis(moved).abs() > 0.5);
                if KEY_STICK.load(Ordering::Relaxed) == 0 {
                    pad.axes[0] = (axis(Axis::X) * STICK) as i32;
                    pad.axes[1] = (axis(Axis::Y) * STICK) as i32;
                }
                pad.axes[3] = (right_x * STICK) as i32;
                pad.axes[4] = (right_y * STICK) as i32;
                // triggers and a d-pad that come as axes, as buttons
                let held = [
                    (L2, axis(Axis::Ltrigger).max(axis(Axis::Brake)) > 0.5),
                    (R2, axis(Axis::Rtrigger).max(axis(Axis::Gas)) > 0.5),
                    (LEFT, axis(Axis::HatX) < -0.5),
                    (RIGHT, axis(Axis::HatX) > 0.5),
                    (UP, axis(Axis::HatY) < -0.5),
                    (DOWN, axis(Axis::HatY) > 0.5),
                ];
                for (code, down) in held {
                    if down {
                        pad.keys.insert(code);
                    } else if !HATS_AS_KEYS.load(Ordering::Relaxed) {
                        pad.keys.remove(&code);
                    }
                }
                InputStatus::Handled
            } else {
                InputStatus::Unhandled
            }
        }
        _ => InputStatus::Unhandled,
    }
}

/// set once the d-pad has come as keys, after which the hat's axes no
/// longer let go of keys the d-pad holds.
static HATS_AS_KEYS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// the circle pad's keys held, up, down, left and right's bits.
static KEY_STICK: AtomicU8 = AtomicU8::new(0);

/// a keyboard's keys, keycode and input, read as the game starts.
static KEYBOARD: OnceLock<HashMap<u32, usize>> = OnceLock::new();

/// what each of keys::INPUTS presses.
const PRESSES: [u16; 19] = [A, B, X, Y, L1, R1, L2, R2, START, SELECT, UP, DOWN, LEFT, RIGHT, input::LEFT_STICK[0], input::LEFT_STICK[1], input::LEFT_STICK[2], input::LEFT_STICK[3], FN];

/// AINPUT_SOURCE_KEYBOARD's and AINPUT_SOURCE_GAMEPAD's own bits.
const KEYBOARD_SOURCE: u32 = 0x100;
const GAMEPAD_SOURCE: u32 = 0x400;

/// an Android key as the R36S numbers it, which the frontend goes by: a
/// gamepad's as it is, a keyboard's as the Keyboard keys page has it.
fn button(key: Keycode, source: u32) -> Option<u16> {
    let typed = source & KEYBOARD_SOURCE != 0 && source & GAMEPAD_SOURCE == 0;
    if matches!(key, Keycode::DpadUp | Keycode::DpadDown | Keycode::DpadLeft | Keycode::DpadRight) {
        HATS_AS_KEYS.store(true, Ordering::Relaxed);
    }
    let code = match key {
        Keycode::ButtonA => A,
        Keycode::ButtonB => B,
        Keycode::ButtonX => X,
        Keycode::ButtonY => Y,
        Keycode::ButtonL1 => L1,
        Keycode::ButtonR1 => R1,
        Keycode::ButtonL2 => L2,
        Keycode::ButtonR2 => R2,
        Keycode::ButtonThumbl => L3,
        Keycode::ButtonThumbr => R3,
        Keycode::ButtonSelect => SELECT,
        Keycode::ButtonStart => START,
        // Back too, which a phone has in place of FN
        Keycode::ButtonMode | Keycode::Menu | Keycode::Back | Keycode::Escape => FN,
        Keycode::DpadUp if !typed => UP,
        Keycode::DpadDown if !typed => DOWN,
        Keycode::DpadLeft if !typed => LEFT,
        Keycode::DpadRight if !typed => RIGHT,
        _ => return KEYBOARD.get_or_init(keys::defaults).get(&u32::from(key)).map(|&input| PRESSES[input]),
    };
    Some(code)
}

/// a place in the window in the layout's size, which the renderer scales to
/// fit the window and centres.
fn to_layout(x: f32, y: f32, (width, height): (i32, i32)) -> (f32, f32) {
    let (layout_width, layout_height) = zakuro_gpu::layout_size();
    let scale = (width as f32 / layout_width as f32).min(height as f32 / layout_height as f32);
    let left = (width as f32 - layout_width as f32 * scale) / 2.0;
    let top = (height as f32 - layout_height as f32 * scale) / 2.0;
    ((x - left) / scale, (y - top) / scale)
}

/// the second display's window, acquired from its surface, null for none.
static SECOND: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

/// the activity and its VM, for finishing it from the game's thread.
static ACTIVITY: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static VM: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

/// finishes the activity with the game's exit code: 3 has the launcher start
/// the game again.
fn finish(code: i32) {
    let (vm, activity) = (VM.load(Ordering::Relaxed), ACTIVITY.load(Ordering::Relaxed));
    if vm.is_null() || activity.is_null() {
        return;
    }
    // SAFETY: the VM and activity android_main was given, which live as long
    // as the app
    let Ok(vm) = (unsafe { JavaVM::from_raw(vm.cast()) }) else { return };
    let Ok(mut env) = vm.attach_current_thread_permanently() else { return };
    let activity = unsafe { JObject::from_raw(activity.cast()) };
    let _ = env.call_method(&activity, "finishWith", "(I)V", &[JValue::Int(code)]);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

/// the clipboard's text, for the keyboard's Paste: none where it has none,
/// or the app may not read it.
fn clipboard() -> Option<String> {
    let (vm, activity) = (VM.load(Ordering::Relaxed), ACTIVITY.load(Ordering::Relaxed));
    if vm.is_null() || activity.is_null() {
        return None;
    }
    // SAFETY: the VM and activity android_main was given, which live as long
    // as the app
    let vm = unsafe { JavaVM::from_raw(vm.cast()) }.ok()?;
    let mut env = vm.attach_current_thread_permanently().ok()?;
    let activity = unsafe { JObject::from_raw(activity.cast()) };
    // the references made go with the frame, this thread staying attached
    let text = env.with_local_frame(16, |env| -> jni::errors::Result<Option<String>> {
        let name = env.new_string("clipboard")?;
        let manager = env.call_method(&activity, "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", &[JValue::Object(&name)])?.l()?;
        if manager.is_null() {
            return Ok(None);
        }
        let clip = env.call_method(&manager, "getPrimaryClip", "()Landroid/content/ClipData;", &[])?.l()?;
        if clip.is_null() || env.call_method(&clip, "getItemCount", "()I", &[])?.i()? < 1 {
            return Ok(None);
        }
        let item = env.call_method(&clip, "getItemAt", "(I)Landroid/content/ClipData$Item;", &[JValue::Int(0)])?.l()?;
        let text = env.call_method(&item, "coerceToText", "(Landroid/content/Context;)Ljava/lang/CharSequence;", &[JValue::Object(&activity)])?.l()?;
        if text.is_null() {
            return Ok(None);
        }
        let text = env.call_method(&text, "toString", "()Ljava/lang/String;", &[])?.l()?;
        Ok(Some(env.get_string(&text.into())?.into()))
    });
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    text.ok().flatten()
}

/// registers Game's driverPicked, which the menu's Import driver waits on.
fn register_picker(app: &AndroidApp) -> Result<(), String> {
    // SAFETY: the activity's VM and activity, which live as long as the app
    let (vm, activity) = unsafe { (JavaVM::from_raw(app.vm_as_ptr().cast()).map_err(|e| e.to_string())?, JObject::from_raw(app.activity_as_ptr().cast())) };
    let mut env = vm.attach_current_thread_permanently().map_err(|e| e.to_string())?;
    let done = (|| -> jni::errors::Result<()> {
        let class = env.get_object_class(&activity)?;
        let method = NativeMethod { name: "driverPicked".into(), sig: "(ILjava/lang/String;)V".into(), fn_ptr: driver_picked as *mut c_void };
        env.register_native_methods(&class, &[method])
    })();
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    done.map_err(|e| e.to_string())
}

/// Game's lock that lets Wi-Fi broadcasts in, held while local wireless is on.
fn wireless(on: bool) {
    let (vm, activity) = (VM.load(Ordering::Relaxed), ACTIVITY.load(Ordering::Relaxed));
    if vm.is_null() || activity.is_null() {
        return;
    }
    // SAFETY: the VM and activity android_main was given, which live as long
    // as the app
    let Ok(vm) = (unsafe { JavaVM::from_raw(vm.cast()) }) else { return };
    let Ok(mut env) = vm.attach_current_thread_permanently() else { return };
    let activity = unsafe { JObject::from_raw(activity.cast()) };
    if env.call_method(&activity, "wireless", "(Z)V", &[JValue::Bool(on.into())]).is_err() || env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
        log::warn!("wireless: no lock for broadcasts");
    }
}

/// the display's mode set to refresh so many times a second, 0 for the one
/// the system picks, where a window's frame rate alone leaves it at 60.
fn refresh_at(rate: f32) {
    let (vm, activity) = (VM.load(Ordering::Relaxed), ACTIVITY.load(Ordering::Relaxed));
    if vm.is_null() || activity.is_null() {
        return;
    }
    // SAFETY: the VM and activity android_main was given, which live as long
    // as the app
    let Ok(vm) = (unsafe { JavaVM::from_raw(vm.cast()) }) else { return };
    let Ok(mut env) = vm.attach_current_thread_permanently() else { return };
    let activity = unsafe { JObject::from_raw(activity.cast()) };
    let _ = env.call_method(&activity, "refreshAt", "(F)V", &[rate.into()]);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

/// the system's file picker for a driver, over the game, which goes on at
/// once: false where it could not be asked.
fn pick_driver() -> bool {
    let (vm, activity) = (VM.load(Ordering::Relaxed), ACTIVITY.load(Ordering::Relaxed));
    if vm.is_null() || activity.is_null() {
        return false;
    }
    // SAFETY: the VM and activity android_main was given, which live as long
    // as the app
    let Ok(vm) = (unsafe { JavaVM::from_raw(vm.cast()) }) else { return false };
    let Ok(mut env) = vm.attach_current_thread_permanently() else { return false };
    let activity = unsafe { JObject::from_raw(activity.cast()) };
    let asked = env.call_method(&activity, "pickDriver", "()V", &[]).is_ok();
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
        return false;
    }
    asked
}

/// how Game's picker went: nothing picked, the driver going in, in under its
/// folder's name, not a driver, or failed.
extern "system" fn driver_picked(mut env: JNIEnv, _class: JClass, outcome: jint, name: JString) {
    let name: Option<String> = if name.is_null() { None } else { env.get_string(&name).ok().map(Into::into) };
    let picked = match (outcome, name) {
        (0, _) => pocket_native::Picked::Nothing,
        (1, _) => pocket_native::Picked::Installing,
        (2, Some(name)) => pocket_native::Picked::Installed(name),
        (3, _) => pocket_native::Picked::NotDriver,
        _ => pocket_native::Picked::Failed,
    };
    log::info!("driver picked: {picked:?}");
    pocket_native::driver_picked(picked);
}

/// one of the intent's extras: "game", the build folder of the game to
/// play, or "root", the folder it is in.
fn extra(app: &AndroidApp, name: &str) -> Result<Option<String>, String> {
    // SAFETY: the activity's VM and activity, which live as long as the app
    let (vm, activity) = unsafe { (JavaVM::from_raw(app.vm_as_ptr().cast()).map_err(|e| e.to_string())?, JObject::from_raw(app.activity_as_ptr().cast())) };
    let mut env = vm.attach_current_thread_permanently().map_err(|e| e.to_string())?;
    let extra = (|| -> jni::errors::Result<Option<String>> {
        let intent = env.call_method(&activity, "getIntent", "()Landroid/content/Intent;", &[])?.l()?;
        let key = env.new_string(name)?;
        let value = env.call_method(&intent, "getStringExtra", "(Ljava/lang/String;)Ljava/lang/String;", &[JValue::Object(&key)])?.l()?;
        if value.is_null() {
            return Ok(None);
        }
        Ok(Some(env.get_string(&value.into())?.into()))
    })();
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    extra.map_err(|e| e.to_string())
}

/// registers SecondScreen's native methods and has it show the second
/// screen, false when there is no second display.
fn show_second_screen(app: &AndroidApp) -> Result<bool, String> {
    // SAFETY: the activity's VM and activity, which live as long as the app
    let (vm, activity) = unsafe { (JavaVM::from_raw(app.vm_as_ptr().cast()).map_err(|e| e.to_string())?, JObject::from_raw(app.activity_as_ptr().cast())) };
    let mut env = vm.attach_current_thread_permanently().map_err(|e| e.to_string())?;
    let found = (|| -> jni::errors::Result<bool> {
        // the app's own classes come from the activity's class loader, not the
        // one a thread attached from native code has
        let loader = env.call_method(&activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?.l()?;
        let name = env.new_string("io.github.pocketnative.SecondScreen")?;
        let class: JClass = env.call_method(&loader, "loadClass", "(Ljava/lang/String;)Ljava/lang/Class;", &[JValue::Object(&name)])?.l()?.into();
        let methods = [
            NativeMethod { name: "surfaceReady".into(), sig: "(Landroid/view/Surface;)V".into(), fn_ptr: surface_ready as *mut c_void },
            NativeMethod { name: "surfaceGone".into(), sig: "()V".into(), fn_ptr: surface_gone as *mut c_void },
            NativeMethod { name: "touched".into(), sig: "(ZFFII)V".into(), fn_ptr: touched as *mut c_void },
        ];
        env.register_native_methods(&class, &methods)?;
        env.call_static_method(&class, "show", "(Landroid/app/Activity;)Z", &[JValue::Object(&activity)])?.z()
    })();
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    found.map_err(|e| e.to_string())
}

/// SecondScreen's surface, new or changed: its window goes to the renderer.
extern "system" fn surface_ready(env: JNIEnv, _class: JClass, surface: JObject) {
    // SAFETY: the surface the SurfaceView's holder gives, valid in this call;
    // the window comes acquired, and is released once the renderer let it go
    let window = unsafe { android_activity::ndk_sys::ANativeWindow_fromSurface(env.get_raw().cast(), surface.as_raw().cast()) };
    if window.is_null() {
        return;
    }
    let old = SECOND.swap(window.cast(), Ordering::AcqRel);
    if old == window.cast() {
        // the same window again, a size or format change the renderer finds itself
        // SAFETY: the reference fromSurface added
        unsafe { android_activity::ndk_sys::ANativeWindow_release(window) };
        return;
    }
    if !old.is_null() {
        zakuro_gpu::set_second_window(std::ptr::null_mut());
        // SAFETY: the window acquired for it before, which the renderer let go
        unsafe { android_activity::ndk_sys::ANativeWindow_release(old.cast()) };
    }
    zakuro_gpu::set_second_window(window.cast());
}

/// SecondScreen's surface going away: the renderer lets go of it first.
extern "system" fn surface_gone(_env: JNIEnv, _class: JClass) {
    let old = SECOND.swap(std::ptr::null_mut(), Ordering::AcqRel);
    zakuro_gpu::set_second_window(std::ptr::null_mut());
    if !old.is_null() {
        // SAFETY: as in surface_ready
        unsafe { android_activity::ndk_sys::ANativeWindow_release(old.cast()) };
    }
    input::share().lock().unwrap().second_touch = None;
}

/// a finger on SecondScreen's view, at x and y of its width and height,
/// across and down the screen it shows, fitted into the view as the renderer
/// fits it.
extern "system" fn touched(_env: JNIEnv, _class: JClass, pressed: jboolean, x: jfloat, y: jfloat, width: jint, height: jint) {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (width / 320.0).min(height / 240.0);
    let (left, top) = ((width - 320.0 * scale) / 2.0, (height - 240.0 * scale) / 2.0);
    let at = ((x - left) / (320.0 * scale), (y - top) / (240.0 * scale));
    input::share().lock().unwrap().second_touch = (pressed == JNI_TRUE).then_some(at);
}

/// the display's quarter turns from the device's natural orientation, which
/// its sensors' axes keep to, and whether the window is upright.
static ROTATION: AtomicU8 = AtomicU8::new(0);
static PORTRAIT: AtomicBool = AtomicBool::new(false);

/// the display's rotation, Display.getRotation, 0 when it cannot be asked.
fn display_rotation(app: &AndroidApp) -> u8 {
    // SAFETY: the activity's VM and activity, which live as long as the app
    let Ok(vm) = (unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }) else { return 0 };
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
    let Ok(mut env) = vm.attach_current_thread_permanently() else { return 0 };
    let rotation = (|| -> jni::errors::Result<i32> {
        let manager = env.call_method(&activity, "getWindowManager", "()Landroid/view/WindowManager;", &[])?.l()?;
        let display = env.call_method(&manager, "getDefaultDisplay", "()Landroid/view/Display;", &[])?.l()?;
        env.call_method(&display, "getRotation", "()I", &[])?.i()
    })();
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    rotation.unwrap_or(0) as u8
}

/// the highest refresh rate the display has at its resolution, 0 when not
/// known: a 120 Hz phone's, which goes there when asked.
fn display_refresh(app: &AndroidApp) -> f32 {
    // SAFETY: the activity's VM and activity, which live as long as the app
    let Ok(vm) = (unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }) else { return 0.0 };
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
    let Ok(mut env) = vm.attach_current_thread_permanently() else { return 0.0 };
    let rate = (|| -> jni::errors::Result<f32> {
        let manager = env.call_method(&activity, "getWindowManager", "()Landroid/view/WindowManager;", &[])?.l()?;
        let display = env.call_method(&manager, "getDefaultDisplay", "()Landroid/view/Display;", &[])?.l()?;
        let mode = env.call_method(&display, "getMode", "()Landroid/view/Display$Mode;", &[])?.l()?;
        let size = |env: &mut JNIEnv, mode: &JObject| -> jni::errors::Result<(i32, i32)> {
            Ok((env.call_method(mode, "getPhysicalWidth", "()I", &[])?.i()?, env.call_method(mode, "getPhysicalHeight", "()I", &[])?.i()?))
        };
        let current = size(&mut env, &mode)?;
        let mut most = env.call_method(&mode, "getRefreshRate", "()F", &[])?.f()?;
        let modes = JObjectArray::from(env.call_method(&display, "getSupportedModes", "()[Landroid/view/Display$Mode;", &[])?.l()?);
        for index in 0..env.get_array_length(&modes)? {
            let other = env.get_object_array_element(&modes, index)?;
            if size(&mut env, &other)? == current {
                most = most.max(env.call_method(&other, "getRefreshRate", "()F", &[])?.f()?);
            }
        }
        Ok(most)
    })();
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    rate.unwrap_or(0.0)
}

/// the device's accelerometer and gyroscope into the pad, on the 3DS's axes,
/// while the game has one on: its motion sensors read them in place of
/// tilting with L2 and the right stick. Nothing happens on a device without.
fn read_motion(pad: &std::sync::Mutex<Pad>) {
    use android_activity::ndk_sys as sys;
    // SAFETY: the NDK's sensor calls on a looper of this thread's own, the
    // queue read into an event that outlives each call
    unsafe {
        #[allow(deprecated)]
        let manager = sys::ASensorManager_getInstance();
        let looper = sys::ALooper_prepare(sys::ALOOPER_PREPARE_ALLOW_NON_CALLBACKS as i32);
        if manager.is_null() || looper.is_null() {
            return;
        }
        let queue = sys::ASensorManager_createEventQueue(manager, looper, 0, None, std::ptr::null_mut());
        if queue.is_null() {
            return;
        }
        let mut sensors = [sys::ASENSOR_TYPE_ACCELEROMETER, sys::ASENSOR_TYPE_GYROSCOPE].map(|kind| sys::ASensorManager_getDefaultSensor(manager, kind as i32)).to_vec();
        sensors.retain(|sensor| !sensor.is_null());
        log::info!("motion sensors: {} of the accelerometer and gyroscope", sensors.len());
        if sensors.is_empty() {
            return;
        }
        let mut on = false;
        let (mut acceleration, mut rotation) = ([0.0, -1.0, 0.0], [0.0; 3]);
        let mut event: sys::ASensorEvent = std::mem::zeroed();
        loop {
            let wanted = input::MOTION.load(Ordering::Relaxed) && !input::PAUSED.load(Ordering::Relaxed);
            if wanted != on {
                on = wanted;
                for &sensor in &sensors {
                    if on {
                        sys::ASensorEventQueue_registerSensor(queue, sensor, sys::ASensor_getMinDelay(sensor).max(10_000), 0);
                    } else {
                        sys::ASensorEventQueue_disableSensor(queue, sensor);
                    }
                }
            }
            sys::ALooper_pollOnce(250, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            let (turned, portrait) = (ROTATION.load(Ordering::Relaxed), PORTRAIT.load(Ordering::Relaxed));
            let mut changed = false;
            while sys::ASensorEventQueue_getEvents(queue, &mut event, 1) > 0 {
                let [x, y, z, ..] = event.__bindgen_anon_1.__bindgen_anon_1.data;
                let axes = input::to_3ds([x, y, z], turned, portrait);
                if event.type_ == sys::ASENSOR_TYPE_ACCELEROMETER as i32 {
                    // m/s² to g, the reaction to gravity the other way round
                    acceleration = axes.map(|c| c / -sys::ASENSOR_STANDARD_GRAVITY as f32);
                    changed = true;
                } else if event.type_ == sys::ASENSOR_TYPE_GYROSCOPE as i32 {
                    rotation = axes.map(f32::to_degrees);
                    changed = true;
                }
            }
            if changed {
                pad.lock().unwrap().motion = Some((acceleration, rotation));
            }
        }
    }
}

// in libnativewindow, which an app has to name: libandroid doesn't carry it
// in the app's namespace, and nothing loaded without it
#[link(name = "nativewindow")]
unsafe extern "C" {
    fn ANativeWindow_setFrameRate(window: *mut android_activity::ndk_sys::ANativeWindow, frame_rate: f32, compatibility: i8) -> i32;
}
