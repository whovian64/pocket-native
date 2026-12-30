//! Pocket Native: a recompiled Nintendo 3DS game on a handheld without a
//! window system, an R36S under ArkOS: the screens on the panel through KMS,
//! the buttons from evdev, the sound through ALSA.
//!
//! ZAKURO_KMS=1 ZAKURO_ROOT="Pocket Native" ZAKURO_RECOMPILED=title.so pocket-native <rom>
//!
//! ZAKURO_ROOT is the folder whose layout recompiler/abi/src/folders.rs
//! gives, the current one where it isn't set: the game's saves in
//! saves/<title id> unless ZAKURO_DATA names another folder, its mods,
//! cheats and texture pack, the amiibo and the filters.
//!
//! A tap of FN, or L3 and R2 together, opens the menu, FN+Start quits (Select+Start on the RG351P/M), a tap
//! of L2 or FN+L1 swaps the screens, FN+R1 shows both or one big, FN+Select
//! turns the d-pad into the circle pad or the touch cursor, L3 doing for FN
//! in these, the right stick moves the touch cursor and R2 touches, or tilts
//! the console with L2 held, and R3 makes it the C-stick with L2 and R2 as
//! ZL and ZR, and back. Reset in the menu exits with 3, for the
//! launcher to start the game again.
//!
//! pocket-native --probe <rom> [frames] tries a game as fast as it runs and
//! writes a report of how it went, see probe.rs.
//!
//! pocket-native --shaders <rom> builds the game's shaders with nothing on
//! the panel and prints how far along it is, for the app, manage.rs.

mod amiibo;
mod busy;
mod cheats;
mod crash;
mod download_play;
mod filters;
mod font;
mod hint;
#[cfg(target_os = "linux")]
mod installed;
pub mod input;
mod keyboard;
mod layout;
#[cfg(target_os = "linux")]
mod manage;
mod menu;
mod mods;
mod pacing;
mod probe;
mod profile;
mod profiler;
mod readahead;
mod report;
mod settings;
pub use settings::drew_vulkan;
mod sound;
mod touch;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use zakuro_core::folders::Folders;
use zakuro_core::services::hid::{parse_input_script, scripted_input, InputState};
use zakuro_core::{loader, Config, FrameOutcome, System};
use zakuro_gpu::Overlay;

use crate::font::{Canvas, Font};
use crate::input::{Pad, Shortcut, B, FN, START};
use crate::menu::{Action, Menu, Status};
use crate::profile::Profile;
use crate::settings::{Advanced, Cursor, Dpad, GameSettings, Layout, Power, RightStick, RoomMode, Rotation, Settings};

/// the exit code that asks the launcher to start the game again.
const RESET: i32 = 3;
/// Download Play started a child, which its folder's next names.
const NEXT: i32 = 4;

/// Download Play, which has local wireless on for itself.
const DOWNLOAD_PLAY_NAME: &str = "Download Play";
static DOWNLOAD_PLAY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const PANEL: (u32, u32) = (640, 480);
/// frames drawn a quarter step smaller before the set resolution is tried
/// again, where nothing tells how long the GPU was at work.
const SMALLER_FRAMES: u64 = 1800;

/// takes up the game's options: the draws they leave out, on top of
/// ZAKURO_DROP_DRAWS, the bottom screen's rate and skipping, and the right
/// eye's.
fn apply_options(system: &mut System, game: &GameSettings, profile: &Profile, base: &str) {
    let mut rules = vec![base.to_owned()];
    let mut full_rate = false;
    for option in &profile.options {
        let on = game.options.get(&option.name).copied().unwrap_or(option.default);
        if !on {
            rules.extend(option.drops_when_off.iter().cloned());
        }
        full_rate |= on && option.bottom_full_rate_when_on;
    }
    zakuro_gpu::set_drops(&rules.join(","));
    system.set_bottom_full_rate(full_rate);
    let advanced = Advanced::of(game, profile);
    system.set_skip_bottom(advanced.skip_bottom);
    system.set_skip_right_eye(advanced.skip_right_eye);
}

/// Tailscale's devices that are on, every 15 s while local wireless is, for
/// hellos to find the ones playing over it; the watch ends without Tailscale.
fn watch_tailnet(on: bool) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static ON: AtomicBool = AtomicBool::new(false);
    static STARTED: std::sync::Once = std::sync::Once::new();
    ON.store(on, Ordering::Relaxed);
    if on && !cfg!(target_os = "android") {
        STARTED.call_once(|| {
            std::thread::spawn(|| loop {
                if ON.load(Ordering::Relaxed) {
                    let Some(addresses) = tailnet() else { return };
                    zakuro_core::wireless::set_tailnet(addresses);
                }
                std::thread::sleep(Duration::from_secs(15));
            });
        });
    }
}

/// the addresses of the Tailscale devices that are on, none when Tailscale
/// isn't installed.
fn tailnet() -> Option<Vec<std::net::IpAddr>> {
    let mut command = std::process::Command::new("tailscale");
    command.args(["status", "--json"]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    let output = command.output().ok()?;
    let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
    let online = status["Peer"].as_object().into_iter().flat_map(|peers| peers.values()).filter(|peer| peer["Online"] == true);
    Some(online.flat_map(|peer| peer["TailscaleIPs"].as_array().cloned().unwrap_or_default()).filter_map(|ip| ip.as_str()?.parse().ok()).collect())
}

/// local wireless from the settings, ZAKURO_WIRELESS=0 or 1 over them, and
/// ZAKURO_WIRELESS_PORT and ZAKURO_WIRELESS_PEERS for tests, ZAKURO_ROOM
/// (an address to join), ZAKURO_ROOM_HOST (a port to open one on) and
/// ZAKURO_ROOM_PASSWORD for a room. the device's address is made once and
/// kept with the settings.
fn wireless(settings: &mut Settings, path: &std::path::Path, game: &str, title: u64) -> Option<zakuro_core::wireless::Settings> {
    let on = std::env::var("ZAKURO_WIRELESS").map_or(settings.local_wireless, |value| value != "0") || DOWNLOAD_PLAY.load(std::sync::atomic::Ordering::Relaxed);
    if let Some(wireless) = WIRELESS.get() {
        wireless(on);
    }
    watch_tailnet(on);
    if !on {
        return None;
    }
    let mut wireless = zakuro_core::wireless::Settings::default();
    let mac = settings.wireless_mac.as_deref().and_then(zakuro_core::wireless::parse_mac).unwrap_or_else(|| {
        let mac = zakuro_core::wireless::new_mac();
        settings.wireless_mac = Some(zakuro_core::wireless::mac_string(&mac));
        settings::save(path, settings);
        mac
    });
    (wireless.mac, wireless.port, wireless.name, wireless.game) = (Some(mac), settings.wireless_port, settings.name.clone(), game.to_owned());
    wireless.blocked = settings.blocked.iter().filter_map(|player| zakuro_core::wireless::parse_mac(&player.id)).collect();
    if let Some(port) = std::env::var("ZAKURO_WIRELESS_PORT").ok().and_then(|port| port.parse().ok()) {
        wireless.port = port;
    }
    wireless.parse_peers(&settings.wireless_peers.join(","));
    // a favorite found again where it was last, on a VPN too
    wireless.parse_peers(&settings.favorites.iter().map(|player| player.address.as_str()).collect::<Vec<_>>().join(","));
    wireless.parse_peers(&std::env::var("ZAKURO_WIRELESS_PEERS").unwrap_or_default());
    wireless.title = title;
    let password = std::env::var("ZAKURO_ROOM_PASSWORD").unwrap_or_else(|_| settings.room_password.clone());
    wireless.room = match (std::env::var("ZAKURO_ROOM").ok(), std::env::var("ZAKURO_ROOM_HOST").ok().and_then(|port| port.parse().ok())) {
        (_, Some(port)) => Some(zakuro_core::wireless::Room::Host { port, password }),
        (Some(address), _) => Some(zakuro_core::wireless::Room::Join { address, password }),
        _ => match settings.room {
            RoomMode::Join if !settings.room_address.trim().is_empty() => Some(zakuro_core::wireless::Room::Join { address: settings.room_address.trim().to_owned(), password }),
            RoomMode::Host => Some(zakuro_core::wireless::Room::Host { port: zakuro_core::room::PORT, password }),
            _ => None,
        },
    };
    Some(wireless)
}

/// a game's settings. one made only for Europe or Australia starts on a console
/// of its own region, one only for Korea, China or Taiwan in its language too.
fn game_settings(path: &std::path::Path, rom: &std::path::Path) -> GameSettings {
    let mut game: GameSettings = settings::load(path);
    let told = settings::told(path);
    if let (false, Some(regions)) = (told.1, loader::region_lockout(rom)) {
        let (region, language, name) = match regions {
            _ if regions & 2 != 0 => (game.region, game.language, ""),
            _ if regions & 0xC != 0 => (zakuro_core::services::cfg::REGION_EUROPE, game.language, "Europe"),
            _ if regions & 1 != 0 => (game.region, game.language, ""),
            _ if regions & 0x20 != 0 => (5, 7, "Korea"),
            _ if regions & 0x10 != 0 => (4, 6, "China"),
            _ if regions & 0x40 != 0 => (6, 11, "Taiwan"),
            _ => (game.region, game.language, ""),
        };
        if !name.is_empty() {
            game.region = region;
            if !told.0 {
                game.language = language;
            }
            log::info!("a game for {name}, it starts on a console of its region");
        }
    }
    game
}

/// the game's name, its profile's, else its title ID.
fn game_name(profile: &profile::Profile, title_id: u64) -> String {
    if profile.name.is_empty() { format!("{title_id:016X}") } else { profile.name.clone() }
}

/// a .3ds/.cci image's title id from its header, 0 for anything else.
fn title_id_of(path: &str) -> u64 {
    let mut header = [0u8; 0x110];
    let read = std::fs::File::open(path).and_then(|mut file| std::io::Read::read_exact(&mut file, &mut header));
    if read.is_err() || &header[0x100..0x104] != b"NCSD" {
        return 0;
    }
    u64::from_le_bytes(header[0x108..0x110].try_into().unwrap())
}

/// POCKET_NATIVE_POWER names a program the launcher gives for the system's
/// CPU and GPU speeds, run with saver, balanced or performance.
fn apply_power(power: Power) {
    let Some(program) = std::env::var_os("POCKET_NATIVE_POWER") else { return };
    let mode = match power {
        Power::Saver => "saver",
        Power::Balanced => "balanced",
        Power::Performance => "performance",
    };
    if let Err(error) = std::process::Command::new(&program).arg(mode).spawn() {
        log::warn!("could not run {}, {error}", program.to_string_lossy());
    }
}

/// what the player is told when the code mods on aren't those the game
/// was built with.
const MODS_NOTE: &str = if cfg!(target_os = "android") { "Code mods changed, rebuild the game" } else { "Code mods changed, rebuild on the PC" };
/// and when one on changes code the interpreter runs instead: it took Ocarina
/// from 30 fps to 16 (#163).
const SLOW_MODS_NOTE: &str = "Mods run faster after a rebuild";
const LEFT_OUT_NOTE: &str = "A code mod was left out, see log.txt";

/// runs the frontend with the program's arguments, the ROM first, or
/// --probe, the ROM and frames. Ends the process when the game is done.
pub fn run(mut args: Vec<String>) {
    let probing = args.first().is_some_and(|arg| arg == "--probe");
    let building = args.first().is_some_and(|arg| arg == SHADERS);
    if building {
        args.remove(0);
        zakuro_gpu::stay_off_screen();
    }
    if probing {
        args.remove(0);
        probe::start_logging();
        crash::watch(None);
    } else {
        let mut logger = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
        // POCKET_NATIVE_LOG=file logs there in place of standard error, which
        // goes nowhere in an Android app
        // the last run's kept beside it, a crash's lines not lost to a restart
        let file = std::env::var_os("POCKET_NATIVE_LOG").and_then(|path| {
            let path = std::path::PathBuf::from(path);
            let _ = std::fs::rename(&path, path.with_extension("prev.txt"));
            std::fs::File::create(path).ok()
        });
        let crash_log = file.as_ref().and_then(|file| file.try_clone().ok()).map(std::os::fd::IntoRawFd::into_raw_fd);
        if let Some(file) = file {
            logger.target(env_logger::Target::Pipe(Box::new(file)));
        }
        logger.init();
        crash::watch(crash_log);
        // a note from a program around the frontend, which has no log of its own
        if let Ok(note) = std::env::var("POCKET_NATIVE_NOTE") {
            log::info!("{note}");
        }
    }
    let Some(path) = args.first().cloned() else {
        eprintln!("usage: pocket-native <rom>, or pocket-native --probe <rom> [frames]");
        std::process::exit(2);
    };
    #[cfg(target_os = "linux")]
    if !probing && std::path::Path::new("/sys/module/pvrsrvkm").exists() {
        powervr_settings(std::path::Path::new("."));
    }
    // Download Play's folder in place of a game, the children it can start in it
    let download_play = std::path::Path::new(&path).is_dir();
    let app = path == "--manage";
    zakuro_gpu::NO_GAME.store(app, std::sync::atomic::Ordering::Relaxed);
    let no_rom = !probing && !std::path::Path::new(&path).exists();
    let folders = Folders::from_env().unwrap_or_else(|| Folders::new("."));
    // the game's id as its folders go by it
    let id = if download_play { zakuro_core::folders::DOWNLOAD_PLAY.to_owned() } else { zakuro_core::folders::id(title_id_of(&path)) };
    let data = std::env::var_os("ZAKURO_DATA").map_or_else(|| folders.saves(&id), PathBuf::from);
    // a child Download Play started, where its host is
    let rebooted: Option<[u8; 16]> = std::fs::read(data.join("wireless-reboot")).ok().and_then(|info| info.try_into().ok());
    let _ = std::fs::remove_file(data.join("wireless-reboot"));
    DOWNLOAD_PLAY.store(download_play || rebooted.is_some(), std::sync::atomic::Ordering::Relaxed);
    let game_path = data.join("settings.toml");
    let mut game = game_settings(&game_path, std::path::Path::new(&path));
    layout::set_flat(game.flat == Some(true));
    let profile = profile::find(&profile::titles_dir(), title_id_of(&path)).unwrap_or_default();
    zakuro_gpu::title_lists(profile::titles_dir(), format!("{:016X}", title_id_of(&path)));
    let advanced = Advanced::of(&game, &profile);
    advanced.export();
    let config_dir = settings::config_dir();
    let settings_path = config_dir.join("settings.toml");
    let mut settings: Settings = settings::load(&settings_path);
    settings.upgrade();
    // what draws, once GL names the GPU, Vulkan marked as it starts so that
    // a crash shows at the next start, which draws with OpenGL ES, a player's
    // own choice of Vulkan turned back too for the game to start at all
    if settings::crashed() == settings::Crashed::LastTime {
        log::warn!("Vulkan crashed last time, OpenGL ES by default from now on");
        if settings.renderer == Some(settings::Renderer::Vulkan) {
            settings.renderer = Some(settings::Renderer::Gles);
            settings::save(&settings_path, &settings);
        }
    }
    let (chosen, marks, crashed) = (settings.clone(), config_dir.clone(), settings::crashed() != settings::Crashed::No);
    zakuro_gpu::choose_vulkan(move |gpu| {
        settings::set_gpu(gpu);
        let defaults = settings::Defaults::of(cfg!(target_os = "android"), gpu, crashed);
        settings::set_defaults(defaults);
        // the app's own few boxes, whatever the games draw with
        if app {
            return None;
        }
        let vulkan = chosen.vulkan(defaults);
        if vulkan.is_some() && std::env::var_os("ZAKURO_VULKAN").is_none() {
            settings::starting_in(&marks);
        }
        settings::drew_in(&marks, vulkan.is_some());
        vulkan
    });
    // the old default, which games put in every name field
    if settings.name == "Zakuro" {
        settings.name = "Player".into();
    }
    settings.show_screens_of(&mut game);
    // the menu's rotation over ZAKURO_PANEL_ROTATE, before the panel starts
    let rotate = match settings.rotation {
        Rotation::Auto => None,
        Rotation::Clockwise => Some("90"),
        Rotation::CounterClockwise => Some("270"),
        Rotation::UpsideDown => Some("180"),
        Rotation::Off => Some("0"),
    };
    if let Some(rotate) = rotate {
        std::env::set_var("ZAKURO_PANEL_ROTATE", rotate);
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    quicker_amd_shaders();
    if let Some(dir) = settings::carried_gl().filter(|_| settings.carried_gl) {
        carried_gl(dir, &config_dir);
    }
    // the mods that are on, laid over the game's RomFS
    let mods = mods::Mods::load(&folders, title_id_of(&path));
    let (romfs_mods, exheader) = (mods.romfs(), zakuro_core::mods::exheader(&folders, title_id_of(&path)));
    mods::set(mods);
    let translator = translator(&folders, std::path::Path::new(&path));
    let config = Config {
        translator,
        romfs_mods,
        exheader,
        recompiled: std::env::var("ZAKURO_RECOMPILED").ok().filter(|_| advanced.recompiled).map(Into::into),
        hardware_renderer: true,
        software_draws: !advanced.gpu_drawing,
        data_dir: Some(data.clone()),
        language: game.language,
        region: game.region,
        user_name: settings.name.clone(),
        new3ds: advanced.new3ds,
        // ZAKURO_RESOLUTION=2.5 over the menu's, for trying one
        resolution: std::env::var("ZAKURO_RESOLUTION").ok().and_then(|v| v.parse().ok()).unwrap_or(settings.resolution),
        // ZAKURO_CLOCK=milliseconds since 1900 starts the clock there, as boot
        // takes it, so that a scripted run meets the same encounters
        clock: std::env::var("ZAKURO_CLOCK").ok().and_then(|v| v.parse().ok()),
        play_coins: settings.play_coins.unwrap_or(zakuro_core::services::fs::FIRST_PLAY_COINS),
        wireless: wireless(&mut settings, &settings_path, &if download_play { DOWNLOAD_PLAY_NAME.to_owned() } else { game_name(&profile, title_id_of(&path)) }, title_id_of(&path)),
        identity: settings.wireless_mac.as_deref().and_then(zakuro_core::wireless::parse_mac),
        ..Config::default()
    };
    // the play coins every game shares once the menu set them
    match settings.play_coins {
        Some(coins) => zakuro_core::services::fs::set_play_coins(&data, coins),
        None => menu::set_play_coins(zakuro_core::services::fs::play_coins(&data)),
    }
    let mut system = if download_play || no_rom {
        loader::empty(config)
    } else {
        match loader::load(&path, config) {
            Ok(system) => system,
            Err(error) => {
                eprintln!("failed to load {path}: {error}");
                std::process::exit(1);
            }
        }
    };

    if let Some(info) = rebooted {
        system.services.apt.wireless_reboot = info;
    }

    // a Citra or Azahar texture pack in textures/<title id>, what the pack
    // puts in load/textures/<title id>/
    let pack_dir = folders.textures(&id);
    let mut pack_note = None;
    if let Some(pack) = zakuro_gpu::pack::Pack::open(&pack_dir) {
        if system.gpu.set_texture_pack(Some(std::sync::Arc::new(pack))) {
            log::info!("texture pack from {}", pack_dir.display());
        } else {
            log::warn!("a texture pack in {} needs the GPU drawing", pack_dir.display());
            pack_note = Some("Texture packs need GPU drawing");
        }
    }
    if zakuro_gpu::pack::unread() > 0 {
        pack_note = Some("Texture pack: only PNG loads, not DDS or KTX");
    }

    let title_id = system.title.as_ref().map_or(0, |title| title.program_id());
    let title = if download_play { DOWNLOAD_PLAY_NAME.to_owned() } else { game_name(&profile, title_id) };
    log::info!("Pocket Native {}, {title}, {} options", env!("CARGO_PKG_VERSION"), profile.options.len());
    log::info!("{}", settings::changed(&settings, &game, &profile));
    let base_drops = std::env::var("ZAKURO_DROP_DRAWS").unwrap_or_default();
    apply_options(&mut system, &game, &profile, &base_drops);
    let mut probe = probing.then(|| probe::Probe::new(title_id, args.get(1).and_then(|frames| frames.parse().ok()).unwrap_or(3600)));
    let looks = std::env::var_os("ZAKURO_PROBE_LOOKS").is_some();
    if probe.is_none() && !building && !app {
        apply_power(game.power(&settings));
    }

    // a probe's frames are to compare, unless it is timed as a player plays
    zakuro_core::services::fs::READS_IN_PLACE.store(probing && std::env::var_os("ZAKURO_PROBE_PACED").is_none(), std::sync::atomic::Ordering::Relaxed);
    let mut read_ahead = readahead::ReadAhead::start(&path, &data, advanced.read_ahead);
    // the buttons from a program around the frontend, an Android activity's
    // events, or else from evdev
    let pad = match input::shared() {
        Some(pad) => pad,
        None => {
            let pad = Arc::new(Mutex::new(Pad::default()));
            let pads = std::env::var_os("ZAKURO_INPUT").is_none() && probe.is_none() && !building;
            match input::gamepad().filter(|_| pads) {
                Some((device, name)) => input::read_pad(device, name, pad.clone()),
                None => log::warn!("no gamepad found among {}", input::devices()),
            }
            if pads {
                for (device, bottom) in input::touchscreens() {
                    input::read_touch(device, bottom, pad.clone());
                }
                input::read_motion(pad.clone());
            }
            pad
        }
    };
    let (sound, samples) = mpsc::channel();
    sound::play(samples);
    // cheats/<title id>.txt, as Citra and Azahar keep them
    let code = system.title.as_ref().map_or(0..0, |title| title.exheader.text.address..title.exheader.text.address + title.exheader.text.num_pages * 0x1000);
    let (mut cheats, switched) = cheats::Cheats::load(&folders, &data, title_id, code, &mut game.cheats);
    if switched {
        settings::save(&game_path, &game);
    }
    let mut rate = pacing::rate(game.frame_cap(&settings), settings.interpolation);
    let shipped = zakuro_core::found::shipped(&profile::titles_dir());
    if !shipped.is_empty() || cheats.list.iter().any(|cheat| zakuro_core::found::patch_of(cheat).is_some()) {
        if let Some(Ok(code)) = system.title.as_ref().map(|title| title.code()) {
            cheats.found(&shipped, &code, rate);
        }
    }
    cheats.live = system.code_changes();
    if !cheats.list.is_empty() {
        let on = cheats.list.iter().filter(|cheat| cheat.enabled).count();
        let code = (0..cheats.list.len()).filter(|&index| cheats.writes_code(index)).count();
        let built = (0..cheats.list.len()).filter(|&index| cheats.builds_code(index)).count();
        log::info!("{} cheats in {}, {on} on, {built} patching the game's code in its build, {code} writing into it with no effect", cheats.list.len(), cheats.file_name());
    }
    // the code mods and cheats put in the game's code, left out until it is
    // built again with them where its library is too old to load
    let built = std::env::var_os("ZAKURO_RECOMPILED").is_some_and(|library| PathBuf::from(library).is_file());
    let damaged = built && advanced.recompiled && !download_play && !no_rom && system.recompiled.is_none();
    let mut mods_note = if damaged { Some("Build damaged. Rebuild this game.") } else { pack_note };
    match cheats.code_mods(&folders, title_id) {
        Ok(mut now) => {
            let built = system.recompiled.as_ref().and_then(|library| library.code_mods()).map_or(0, |(stamp, _)| stamp);
            let code = !now.patches.is_empty() || !now.cheats.is_empty();
            if cheats.live && (code || built != 0) {
                (mods_note, cheats.live) = change_code(&mut system, &mut now, &cheats.code, true);
            } else if code {
                // the ones that don't fit the code, which its build left out
                if let Some(Ok(mut code)) = system.title.as_ref().map(|title| title.code()) {
                    mods_note = left_out(now.apply(&mut code, &cheats.code));
                }
            }
            if !cheats.live && system.recompiled.is_some() && now.stamp() != built {
                log::warn!("the code mods and code cheats on, {:016X}, aren't those the code was built with, {built:016X}: build the game again for them", now.stamp());
                mods_note = Some(MODS_NOTE);
            }
        }
        Err(error) => log::warn!("could not read the code mods, {error}"),
    }
    cheats::set(cheats);
    amiibo::load(&folders);

    let font = Font::load();
    if building {
        build_shaders(&mut system, &settings);
        settings::note_built(&data, &settings);
        settings::started_in(&config_dir);
        system.stop_gpu();
        std::process::exit(0);
    }
    #[cfg(target_os = "linux")]
    if app {
        let code = manage::run(&mut system, &font, settings, &settings_path, &pad, folders);
        system.stop_gpu();
        std::process::exit(code);
    }
    let mut menu = Menu::default();
    let mut joined: Option<zakuro_core::services::dlp::Session> = None;
    // a game not here, the host's copy asked for or coming
    let mut fetching: Option<(zakuro_core::services::dlp::Session, std::net::SocketAddr, std::sync::mpsc::Receiver<download_play::Fetched>)> = None;
    let mut fetch = menu::Fetch::None;
    let mut hosting = download_play::Host::default();
    let recompiled = PathBuf::from(std::env::var_os("ZAKURO_RECOMPILED").unwrap_or_default());
    let child_of = |id: u64| download_play::Child::of(&folders, &recompiled, id);
    if download_play {
        download_play::sweep(&folders, &recompiled);
        zakuro_core::services::dlp::search(&mut system);
        menu.download_play();
    }
    if no_rom {
        log::error!("no ROM at {path}");
        // from the Pocket Native folder on, as the player sees it
        menu.no_rom(std::path::Path::new(&path).strip_prefix(folders.root()).map_or(path.clone(), |rom| rom.display().to_string()));
    }
    let mut overlay: Option<Arc<Overlay>> = None;
    // the menu over a game that runs on under it
    let mut menu_shown: Option<Arc<Overlay>> = None;
    let mut controls = touch::Controls::load();
    let mut arranging: Option<layout::Editor> = None;
    // a filter that took the last start down stays off
    let hung = filters::load(&folders);
    if let Some(hung) = &hung {
        log::warn!("the filter {hung} ended the last start, it is off now");
        if settings.screens.filter == *hung {
            settings.screens.filter.clear();
            settings.keep_screens(&mut game);
        }
        if let Some(screens) = settings.default_screens.as_mut().filter(|screens| screens.filter == *hung) {
            screens.filter.clear();
        }
        settings::save(&settings_path, &settings);
        settings::save(&game_path, &game);
    }
    filters::apply(&settings.screens.filter);
    // whether the menu went up, and with which of the touch controls' overlays
    let (mut menu_drawn, mut menu_controls, mut wireless_checked) = (false, None, Instant::now());
    // the software keyboard a title or the menu has open, whether it went
    // up, and what for
    let (mut typing, mut typing_drawn, mut purpose): (Option<keyboard::Keyboard>, bool, Typing) = (None, false, Typing::Game);
    let (mut fps, mut last_fps, mut status, mut fps_since) = (0u32, 0u32, None, Instant::now());
    // since when shaders have been building, said on screen after a second
    let mut building_since: Option<Instant> = None;
    // what the screen says for a moment after a hotkey, and since when
    let mut invited: Option<(String, Instant)> = None;
    let mut note: Option<(&str, Instant)> = hung.map(|_| ("Filter off, the last start crashed", Instant::now() + Duration::from_secs(4)));
    // the shortcuts, and what they go by
    let mut hotkeys = input::Hotkeys::default();
    let mut combos = input::Combos::of(&settings, input::osh_pb());
    // whether the screen said how Vulkan started, when not as chosen
    let mut vulkan_said = false;
    let mut exit_code = 0;

    let mut frame = Duration::from_secs_f64(1.0 / 60.0);
    let mut next = Instant::now();
    let mut clock = zakuro_gpu::PanelClock::default();
    // ZAKURO_FPS_CAP=n shows the screens at most n times a second whatever
    // the menu says, counted in the title's 60 frames
    let fixed_cap: Option<f64> = std::env::var("ZAKURO_FPS_CAP").ok().and_then(|v| v.parse().ok()).filter(|&n: &f64| n > 0.0);
    // a picture drawn while the cap held the panel back goes up at its next
    // turn, even when that frame is skipped
    let (mut presented, mut waiting) = (0u64, false);
    let mut cursor = (160.0f32, 120.0f32);
    // when the stick or the d-pad last moved the cursor
    let mut cursor_moved: Option<Instant> = None;
    let mut held = HashSet::new();
    let fixed_skip: Option<u32> = std::env::var("ZAKURO_FRAMESKIP").ok().and_then(|value| value.parse().ok());
    let mut most_skipped = fixed_skip.unwrap_or(advanced.frame_skip);
    let mut shown_only = advanced.shown_only;
    let mut unlock = advanced.unlock_frame_rate;
    let mut dynamic = advanced.dynamic_resolution;
    // a probe timing as a player plays leaves out the unshown frames too
    let as_played = !probing || std::env::var_os("ZAKURO_PROBE_NO_WATCH").is_some();
    let mut skipped = 0;
    // frames drawn and skipped since the last look, their time and the part
    // of it waiting on the GPU, which is all a skip gives back: DKCR's video
    // drew one picture in four and gained nothing
    let waits = || zakuro_core::GPU_WAITED.load(std::sync::atomic::Ordering::Relaxed) + zakuro_core::PRESENT_WAITED.load(std::sync::atomic::Ordering::Relaxed);
    let (mut frame_times, mut waited_before, mut waited_at) = ([(0u32, 0u64, 0u64); 2], waits(), Instant::now());
    // the part of the last half second or so spent waiting on the GPU: a
    // title held up by its own code gains nothing from a skip and loses the
    // pictures, as Minecraft and Bravely's video did
    let mut gpu_share = 1.0;
    // interpolation waits for a second without skipping, it has no time then
    let mut last_skip = 0u64;
    // skips before counts_from (shader builds, a change just made) don't count
    let (mut smaller_at, mut bigger_at, mut smaller_for, mut counts_from) = (None::<u64>, 0u64, SMALLER_FRAMES, 300u64);
    let (mut sized, played, mut worked_before) = (pacing::Smaller::default(), Instant::now(), 0u64);
    zakuro_gpu::smaller(0);
    // fast forward, since when, and the sound kept of it; the frames run
    // in the second the fps counter counts, and how fast they went
    let mut fast: Option<(Instant, pacing::Skipping)> = None;
    let to_cap_on = std::env::var_os("ZAKURO_SPEED_TO_CAP");
    let vblanks_only = to_cap_on.as_ref().is_none_or(|on| on != "1");
    if let Some(on) = &to_cap_on {
        log::info!("switch: the game goes as fast as the frame cap with interpolation off ({})", on.to_string_lossy());
    }
    let (mut pinned, mut vblank_rate, mut to_cap_speed, mut console) = (None, 1.0, pacing::ToCap::default(), 0.0f64);
    let (mut ran, mut last_speed) = (0u32, 100u32);
    // the seconds a frame takes going as fast as it goes
    let mut fast_frame = 1.0 / 60.0;
    // sound mixes beside the title, as on the console's DSP
    if std::env::var_os("ZAKURO_SYNC_SOUND").is_none() {
        system.enable_async_sound();
    }
    let async_gpu = std::env::var_os("ZAKURO_SYNC_GPU").is_none();
    if async_gpu {
        system.enable_async_gpu();
        system.realtime_gpu = std::env::var_os("ZAKURO_GPU_REALTIME").is_some();
        if system.realtime_gpu {
            log::info!("switch: real-time GPU, ZAKURO_GPU_REALTIME");
        }
    } else {
        log::info!("switch: GPU thread off, ZAKURO_SYNC_GPU");
    }
    // a script of buttons by frame in place of the pad, for timing a run,
    // as boot takes it
    let script = std::env::var("ZAKURO_INPUT").map(|spec| parse_input_script(&spec)).unwrap_or_default();
    // ZAKURO_SHOT_AT=frame,frame saves both screens at those frames into the
    // temporary directory, as boot does, or a probe's directory in place of
    // its own eight
    // ZAKURO_HOST_PROFILE=from,frames samples where this process's threads
    // spend their time over those frames, into the temporary directory
    let host_profile = std::env::var("ZAKURO_HOST_PROFILE").ok().and_then(|spec| {
        let (from, frames) = spec.split_once(',')?;
        Some((from.parse::<u64>().ok()?, frames.parse::<u64>().ok()?))
    });
    let shots: HashSet<u64> = match (&probe, std::env::var("ZAKURO_SHOT_AT")) {
        (_, Ok(frames)) => frames.split(',').filter_map(|frame| frame.parse().ok()).collect(),
        (Some(probe), Err(_)) => probe.shot_frames(),
        (None, Err(_)) => HashSet::new(),
    };
    let mut stopped = None;
    let keys_script = std::env::var("ZAKURO_KEYS").map(|spec| input::parse_keys(&spec)).unwrap_or_default();
    let mut tick = 0u64;
    let mut frame_number = 0u64;
    let (mut counted_transfers, mut counted_top, mut counted_bottom, mut counted_shown) = (0u64, 0u64, 0u64, 0u64);
    let mut counted_faults = 0;
    // ZAKURO_STATE_SAVE_AT=frame and ZAKURO_STATE_LOAD_AT=frame save and
    // load the game's state as those frames begin
    let state_at = |name: &str| std::env::var(name).ok().and_then(|frame| frame.parse::<u64>().ok());
    let (save_at, load_at) = (state_at("ZAKURO_STATE_SAVE_AT"), state_at("ZAKURO_STATE_LOAD_AT"));
    // ZAKURO_SLOW_FRAMES=ms logs every frame that took longer to run
    let slow: Option<f64> = std::env::var("ZAKURO_SLOW_FRAMES").ok().and_then(|ms| ms.parse().ok());
    if prepare_shaders(&mut system, &font, &settings, &pad) && probe.is_none() {
        settings::note_built(&data, &settings);
    }
    zakuro_gpu::start_playing();
    let (mut counted, mut rendered, mut since) = (0u32, 0u32, Instant::now());
    // the longest of them, the stutter an average speed hides
    let mut longest = 0.0f64;
    let mut busy = busy::Busy::start();
    let mut logs = 0u32;
    // Vulkan marked as it started, the pictures up before the game's first
    let mut starting = settings::starting(&config_dir).then(zakuro_gpu::shown);
    let hint = if probe.is_none() { hint::Hint::new(frame) } else { None };
    // ZAKURO_PROBE_PACED keeps a probe to the panel's pace, for loads that take real time
    let paced = probe.is_none() || std::env::var_os("ZAKURO_PROBE_PACED").is_some();
    loop {
        let began = Instant::now();
        let saving = zakuro_core::services::host_archive::saving(&data);
        let (mut keys, mut axes, fingers, second_touch, pad_used, motion) = {
            let mut pad = pad.lock().unwrap();
            let keys: HashSet<u16> = pad.keys.union(&pad.pressed).copied().collect();
            let fingers: Vec<(i32, f32, f32)> = pad.fingers.iter().chain(&pad.lifted).copied().collect();
            pad.pressed.clear();
            pad.lifted.clear();
            (keys, pad.axes, fingers, pad.second_touch, pad.pad_used, pad.motion)
        };
        layout::PAD_USED.store(pad_used, std::sync::atomic::Ordering::Relaxed);
        if input::QUIT.load(std::sync::atomic::Ordering::Relaxed) {
            log::info!("asked to quit");
            break;
        }
        // away: nothing runs, the screens only go up now and then, which is
        // when the renderer lets go of a window that went
        if input::PAUSED.load(std::sync::atomic::Ordering::Relaxed) {
            system.present_panel(layout::shown(&settings), None, Vec::new(), settings.smooth, None, false);
            std::thread::sleep(frame);
            next = Instant::now();
            continue;
        }
        if let Some((_, scripted)) = keys_script.iter().rev().find(|(from, _)| *from <= tick) {
            keys = scripted.clone();
        }
        // the touch controls moved and sized with the game paused under them,
        // until Done or FN
        if controls.editing() {
            let fn_pressed = keys.contains(&FN) && !held.contains(&FN);
            if controls.edit(&font, zakuro_gpu::layout_size(), layout::shown(&settings), &fingers, fn_pressed) {
                next = Instant::now();
            } else {
                let edited = controls.edit_overlay(&font);
                system.present_panel(layout::shown(&settings), None, vec![edited], settings.smooth, None, false);
            }
            hotkeys.idle(&keys);
            held = keys;
            std::thread::sleep(frame);
            continue;
        }
        // Custom's screens placed, with the game paused in them
        if let Some(mut editor) = arranging.take() {
            tick += 1;
            input::stick_keys(&mut keys, &held, &axes, &settings);
            let size = zakuro_gpu::layout_size();
            let pressed = keys.difference(&held).copied().collect();
            if matches!(editor.step(&mut settings, size, &keys, &pressed, &fingers), layout::Editing::Done) {
                settings.keep_screens(&mut game);
                settings::save(&game_path, &game);
                next = Instant::now();
            } else {
                let shown = layout::shown(&settings);
                system.present_panel(shown, None, vec![editor.overlay(&font, &settings, size)], settings.smooth, None, false);
                arranging = Some(editor);
            }
            hotkeys.idle(&keys);
            held = keys;
            std::thread::sleep(frame);
            continue;
        }
        // the touch controls hold keys and the circle pad as the gamepad
        // would, and the fingers on none of them touch the screens
        let on_screen = (settings.touch_controls && !pad_used).then(|| controls.hold(&font, zakuro_gpu::layout_size(), layout::shown(&settings), &fingers));
        let screen_touch = match &on_screen {
            Some(held) => {
                keys.extend(&held.keys);
                if let Some((across, down)) = held.stick {
                    axes[0] = (across * input::STICK) as i32;
                    axes[1] = (down * input::STICK) as i32;
                }
                if let Some((across, down)) = held.c_stick {
                    axes[3] = (across * input::STICK) as i32;
                    axes[4] = (down * input::STICK) as i32;
                }
                held.free.first().copied()
            }
            None => fingers.first().map(|&(_, x, y)| (x, y)),
        };
        controls.solid(settings.touch_solid);
        let controls_overlay = on_screen.as_ref().map(|held| controls.overlay(&font, held));
        tick += 1;
        input::stick_keys(&mut keys, &held, &axes, &settings);
        let tilt = match on_screen.as_ref().and_then(|held| held.tilt) {
            Some((x, y)) => input::reverse_tilt((x, y), &settings),
            None => input::tilt(&keys, &axes, &settings),
        };
        // none while the menu waits for a key to bind
        let shortcuts = if menu.binding() {
            hotkeys.idle(&keys);
            Vec::new()
        } else {
            hotkeys.update(&keys, Instant::now(), &combos, &settings, &game.buttons, tilt != (0.0, 0.0))
        };
        // FN pressed and let go on its own opens and closes the menu, as its
        // shortcut does, L3 and R2 unless changed
        let tapped = shortcuts.contains(&Shortcut::Menu);

        zakuro_gpu::set_typing(typing.is_some());
        if let Some(open) = typing.as_mut() {
            let areas = layout::typing(&settings);
            let finger = on_keyboard(&settings, second_touch, &fingers);
            // the pad's and a finger's, then what a desktop's keyboard typed
            let outcome = match (open.input(&keys, finger), open.typed(zakuro_gpu::typed())) {
                (keyboard::Outcome::None | keyboard::Outcome::Redraw, typed @ (keyboard::Outcome::Answer(..) | keyboard::Outcome::Paste)) => typed,
                (keyboard::Outcome::None, typed) => typed,
                (pad, _) => pad,
            };
            match outcome {
                keyboard::Outcome::None => {}
                keyboard::Outcome::Redraw => typing_drawn = false,
                // an app's clipboard at once, a desktop window's with its next events
                keyboard::Outcome::Paste => match CLIPBOARD.get().map(|read| read()) {
                    Some(Some(text)) => {
                        open.insert(&text);
                        typing_drawn = false;
                    }
                    Some(None) => {}
                    None => zakuro_gpu::paste(),
                },
                keyboard::Outcome::Answer(text, button) => {
                    let answered = purpose;
                    if answered == Typing::Game {
                        log::info!("keyboard: answered with button {button}, {} characters", text.chars().count());
                        system.answer_keyboard(&text, button);
                    }
                    (typing, overlay, status, next, purpose, menu_drawn) = (None, None, None, Instant::now(), Typing::Game, false);
                    if answered != Typing::Game {
                        if let Some(asks) = answered.take(text, button, &mut settings, &mut menu, &profile) {
                            (typing, typing_drawn, purpose) = (Some(asks.keyboard(&settings, &keys, !fingers.is_empty())), false, asks);
                        }
                        system.config.user_name = settings.name.clone();
                        settings::save(&settings_path, &settings);
                    }
                }
            }
            held = keys.clone();
            if let Some(open) = &typing {
                if !typing_drawn {
                    let mut canvas = Canvas::new(&font, PANEL);
                    open.draw(&mut canvas);
                    let mut drawn = canvas.finish();
                    drawn.bottom = true;
                    overlay = Some(Arc::new(drawn));
                    system.present_panel(areas, None, overlays(&overlay, &controls_overlay), settings.smooth, None, false);
                    typing_drawn = true;
                } else if zakuro_gpu::clipboard() {
                    // a desktop window's events, the keys typed among them,
                    // come as it goes up
                    system.present_panel(areas, None, overlays(&overlay, &controls_overlay), settings.smooth, None, false);
                }
                std::thread::sleep(frame);
                continue;
            }
        }

        if menu.open || tapped {
            let action = if !menu.open {
                if download_play || no_rom {
                    menu.open = true;
                } else {
                    menu.show();
                    menu.set_slots(saved_slots(&data));
                }
                Action::Redraw
            } else if tapped && !download_play && !no_rom {
                menu.open = false;
                Action::Resume
            } else {
                menu.input(&keys, &mut settings, &mut game, &profile)
            };
            held = keys.clone();
            match action {
                Action::None => {}
                Action::Redraw => menu_drawn = false,
                Action::Invite(mac) => {
                    zakuro_core::services::uds::invite(&mut system, mac);
                    menu_drawn = false;
                }
                Action::Kick(mac) => {
                    zakuro_core::services::uds::kick(&mut system, mac);
                    menu_drawn = false;
                }
                Action::Join(host) => {
                    joined = zakuro_core::services::dlp::sessions(&system).into_iter().find(|session| session.host == host);
                    zakuro_core::services::dlp::join(&mut system, host);
                    menu_drawn = false;
                }
                Action::Download(host) => {
                    let session = zakuro_core::services::dlp::sessions(&system).into_iter().find(|session| session.host == host);
                    let address = zakuro_core::services::uds::found(&system).into_iter().find(|found| found.mac == host).map(|found| found.address);
                    if let (Some(session), Some(address)) = (session, address) {
                        let receiver = download_play::fetch(address, session.child, child_of(session.child), false);
                        (fetching, fetch) = (Some((session, address, receiver)), menu::Fetch::Asking);
                    } else {
                        menu.say("Can't reach the host");
                    }
                    menu_drawn = false;
                }
                Action::Accept => {
                    if let (Some((session, address, receiver)), menu::Fetch::Offer(size)) = (&mut fetching, fetch) {
                        (*receiver, fetch) = (download_play::fetch(*address, session.child, child_of(session.child), true), menu::Fetch::Getting(0, size));
                    }
                    menu_drawn = false;
                }
                Action::Leave => {
                    joined = None;
                    (fetching, fetch) = (None, menu::Fetch::None);
                    download_play::sweep(&folders, &recompiled);
                    zakuro_core::services::dlp::search(&mut system);
                    menu_drawn = false;
                }
                Action::Changed => {
                    filters::apply(&settings.screens.filter);
                    apply_options(&mut system, &game, &profile, &base_drops);
                    let advanced = Advanced::of(&game, &profile);
                    (most_skipped, shown_only, unlock) = (fixed_skip.unwrap_or(advanced.frame_skip), advanced.shown_only, advanced.unlock_frame_rate);
                    if std::mem::replace(&mut dynamic, advanced.dynamic_resolution) && !dynamic {
                        (sized, smaller_at) = (pacing::Smaller::default(), None);
                        zakuro_gpu::smaller(0);
                    }
                    if pacing::rate(game.frame_cap(&settings), settings.interpolation) != rate {
                        rate = pacing::rate(game.frame_cap(&settings), settings.interpolation);
                        if let Some(Ok(code)) = system.title.as_ref().map(|title| title.code()) {
                            cheats::lock().found(&shipped, &code, rate);
                        }
                    }
                    apply_power(game.power(&settings));
                    if let Some(coins) = settings.play_coins {
                        system.config.play_coins = coins;
                        zakuro_core::services::fs::set_play_coins(&data, coins);
                    }
                    combos = input::Combos::of(&settings, input::osh_pb());
                    amiibo::apply(&mut system);
                    menu_drawn = false;
                }
                Action::Resume => {
                    zakuro_core::services::uds::configure(&mut system, wireless(&mut settings, &settings_path, &title, title_id));
                    settings::save(&settings_path, &settings);
                    settings.keep_screens(&mut game);
                    settings::save(&game_path, &game);
                    (overlay, status, next) = (None, None, Instant::now());
                    hotkeys.closed();
                }
                Action::SaveState => {
                    match save_state(&mut system, &state_path(&data, menu.slot())) {
                        Ok(()) => {
                            menu.say("State saved");
                            menu.set_slots(saved_slots(&data));
                        }
                        Err(error) => menu.say(Box::leak(error.into_boxed_str())),
                    }
                    menu_drawn = false;
                }
                Action::LoadState => match load_state(&mut system, &state_path(&data, menu.slot())) {
                    Ok(()) => {
                        menu.open = false;
                        hotkeys.closed();
                        (overlay, status, next, note) = (None, None, Instant::now(), Some(("State loaded", Instant::now())));
                        (counted_transfers, counted_top, counted_bottom, counted_shown) = (system.transfers(), system.top_pictures(), system.bottom_pictures(), system.shown());
                    }
                    Err(error) => {
                        menu.say(Box::leak(error.into_boxed_str()));
                        menu_drawn = false;
                    }
                },
                Action::Reset => {
                    exit_code = RESET;
                    break;
                }
                Action::SaveReport => {
                    menu.say(match report::save(&folders, &id, &data) {
                        Ok(()) => "Saved report.txt",
                        Err(error) => {
                            log::warn!("could not save report.txt, {error}");
                            "Could not save the report"
                        }
                    });
                    menu_drawn = false;
                }
                Action::EditControls => {
                    settings::save(&settings_path, &settings);
                    (overlay, status) = (None, None);
                    controls.start_editing();
                    continue;
                }
                Action::EditLayout => {
                    settings::save(&settings_path, &settings);
                    (overlay, status) = (None, None);
                    arranging = Some(layout::Editor::new(&mut settings));
                    continue;
                }
                Action::Type(asks) => {
                    (typing, typing_drawn, purpose) = (Some(asks.keyboard(&settings, &keys, !fingers.is_empty())), false, asks);
                    continue;
                }
                Action::ImportMod | Action::DownloadPlay => {}
                Action::Quit => break,
            }
            // Download Play's session goes on under its page, and once the host
            // begins, the child it joined for starts
            if download_play {
                use zakuro_core::services::dlp::{self, Download};
                system.run_frame();
                let state = dlp::download(&system);
                if let (Download::Begun(info), Some(session)) = (state, &joined) {
                    let next = zakuro_core::folders::id(session.child);
                    let data = folders.saves(&next);
                    match std::fs::create_dir_all(&data).and_then(|()| std::fs::write(data.join("wireless-reboot"), info)).and_then(|()| std::fs::write(std::path::Path::new(&path).join("next"), next)) {
                        Ok(()) => {
                            log::info!("Download Play starts the child of {}", session.title);
                            exit_code = NEXT;
                            break;
                        }
                        Err(error) => log::warn!("Download Play can't start the child: {error}"),
                    }
                }
                if state == Download::Lost {
                    if let Some(session) = joined.take() {
                        download_play::forget(&child_of(session.child));
                    }
                    dlp::search(&mut system);
                }
                let mut came = false;
                for said in fetching.iter().flat_map(|(_, _, receiver)| receiver.try_iter()) {
                    match said {
                        download_play::Fetched::Size(size) => fetch = menu::Fetch::Offer(size),
                        download_play::Fetched::Progress(done, size) => fetch = menu::Fetch::Getting(done, size),
                        download_play::Fetched::Done => came = true,
                        download_play::Fetched::Failed(why) => {
                            menu.say(why);
                            fetch = menu::Fetch::None;
                        }
                    }
                }
                if came || fetch == menu::Fetch::None {
                    if let Some((session, _, _)) = fetching.take().filter(|_| came) {
                        dlp::join(&mut system, session.host);
                        joined = Some(session);
                    }
                    fetch = menu::Fetch::None;
                }
                let sessions = dlp::sessions(&system).into_iter().map(|session| {
                    let built = child_of(session.child).built();
                    (session, built)
                });
                let shown = joined.as_ref().or(fetching.as_ref().map(|(session, _, _)| session)).map_or("", |session| session.title.as_str());
                menu_drawn &= !menu::set_download(state, sessions.collect(), shown, fetch);
            }
            if menu.open && wireless_checked.elapsed() >= Duration::from_secs(1) {
                wireless_checked = Instant::now();
                zakuro_core::services::uds::listen(&mut system);
                menu_drawn &= !menu::set_wireless(zakuro_core::services::uds::activity(&system), zakuro_core::services::uds::found(&system), zakuro_core::services::uds::room(&system), zakuro_core::services::uds::room_status(&system), &settings);
            }
            // with others in its room the game goes on under the menu, as
            // they would lose it paused
            if menu.open && !download_play && !zakuro_core::services::uds::room(&system).is_empty() {
                if !menu_drawn || menu_shown.is_none() {
                    let mut canvas = Canvas::new(&font, PANEL);
                    menu::set_wireless(zakuro_core::services::uds::activity(&system), zakuro_core::services::uds::found(&system), zakuro_core::services::uds::room(&system), zakuro_core::services::uds::room_status(&system), &settings);
                    menu.draw(&mut canvas, &settings, &game, &profile, &title);
                    (menu_shown, menu_drawn) = (Some(Arc::new(canvas.finish())), true);
                }
            } else if menu.open {
                if menu_shown.take().is_some() {
                    menu_drawn = false;
                }
                let drawn_controls = controls_overlay.as_ref().map(|overlay| Arc::as_ptr(overlay) as usize);
                if !menu_drawn || drawn_controls != menu_controls {
                    if !menu_drawn {
                        let mut canvas = Canvas::new(&font, PANEL);
                        menu::set_wireless(zakuro_core::services::uds::activity(&system), zakuro_core::services::uds::found(&system), zakuro_core::services::uds::room(&system), zakuro_core::services::uds::room_status(&system), &settings);
                        menu.draw(&mut canvas, &settings, &game, &profile, &title);
                        overlay = Some(Arc::new(canvas.finish()));
                    }
                    system.present_panel(layout::shown(&settings), None, overlays(&overlay, &controls_overlay), settings.smooth, None, false);
                    (menu_drawn, menu_controls) = (true, drawn_controls);
                }
                std::thread::sleep(frame);
                continue;
            }
        }

        let shortcuts = if menu.open { Vec::new() } else { shortcuts };
        if shortcuts.contains(&Shortcut::Quit) {
            break;
        }
        for shortcut in shortcuts {
            match shortcut {
                Shortcut::Swap => settings.screens.swapped = !settings.screens.swapped,
                Shortcut::OneScreen => settings.screens.layout = if settings.screens.layout == Layout::TopOnly { Layout::BigTop } else { Layout::TopOnly },
                Shortcut::Layout => note = Some((menu::next_layout(&mut settings), Instant::now())),
                Shortcut::Dpad => {
                    let (dpad, said) = match settings.dpad {
                        Dpad::Dpad => (Dpad::CirclePad, "D-pad: circle pad"),
                        Dpad::CirclePad => (Dpad::Touch, "D-pad: touch cursor"),
                        Dpad::Touch => (Dpad::Dpad, "D-pad: d-pad"),
                    };
                    (settings.dpad, note) = (dpad, Some((said, Instant::now())));
                }
                // between the touch cursor and the C-stick
                Shortcut::RightStick => {
                    let (right_stick, said) = match settings.right_stick {
                        RightStick::CStick => (RightStick::Cursor, "Right stick: touch cursor"),
                        _ => (RightStick::CStick, "Right stick: C-stick"),
                    };
                    (settings.right_stick, note) = (right_stick, Some((said, Instant::now())));
                }
                Shortcut::Fps => settings.show_fps = !settings.show_fps,
                Shortcut::FastForward => {
                    fast = match fast {
                        Some(_) => None,
                        None => Some((Instant::now(), pacing::Skipping::default())),
                    };
                    let said = match (fast.is_some(), pacing::fast_speed(settings.fast_forward)) {
                        (false, _) => "Fast forward: off",
                        (true, None) => "Fast forward: unlimited",
                        (true, Some(speed)) if speed >= 4.0 => "Fast forward: 4x",
                        (true, Some(speed)) if speed >= 3.0 => "Fast forward: 3x",
                        (true, Some(_)) => "Fast forward: 2x",
                    };
                    (note, next) = (Some((said, Instant::now())), Instant::now());
                    if let Some(hint) = &hint {
                        hint.aim(match (fast.is_some(), pacing::fast_speed(settings.fast_forward)) {
                            (false, _) => frame,
                            (true, Some(speed)) => frame.div_f64(speed),
                            (true, None) => Duration::from_millis(1),
                        });
                    }
                }
                Shortcut::Menu | Shortcut::Quit => {}
            }
        }
        held = keys.clone();

        // fast forward makes the frames that much shorter, or none at all
        // a patch on that follows the cap: the game as many vblanks as it
        // shows pictures, its clock as it was
        let follows = cheats::lock().follows_rate();
        let wanted = (unlock || follows || to_cap_on.is_some()) && pacing::to_cap(game.frame_cap(&settings), settings.interpolation);
        if wanted && frame_number.is_multiple_of(60) {
            to_cap_speed.window(frame_number, system.top_pictures(), game.frame_cap(&settings));
        }
        let aim = if follows { game.frame_cap(&settings) as f64 / 60.0 } else { to_cap_speed.speed };
        let to_cap = Some(aim).filter(|&aim| wanted && aim > 1.0);
        if to_cap != pinned {
            if to_cap.is_some() != pinned.is_some() {
                fast = to_cap.map(|_| (Instant::now(), pacing::Skipping::default()));
            }
            pinned = to_cap;
            if vblanks_only {
                vblank_rate = to_cap.unwrap_or(1.0);
                system.set_vblanks(60.0 * vblank_rate);
            }
        }
        let speed = fast.as_ref().map(|_| to_cap.or(pacing::fast_speed(settings.fast_forward)));
        let pace = match speed {
            Some(Some(speed)) => frame.div_f64(speed),
            Some(None) => Duration::ZERO,
            None => frame,
        };
        let behind = match probe.as_mut() {
            Some(probe) => probe.behind(),
            None => speed != Some(None) && Instant::now() > next + pace / 2,
        };
        let waited = waits();
        let took = waited_at.elapsed().as_micros() as u64;
        gpu_share += (waited.saturating_sub(waited_before) as f64 / took.max(1) as f64 - gpu_share) / 30.0;
        let times = &mut frame_times[usize::from(skipped > 0)];
        *times = (times.0 + 1, times.1 + took, times.2 + waited.saturating_sub(waited_before));
        (waited_before, waited_at) = (waited, Instant::now());
        if frame_number.is_multiple_of(300) {
            let times = std::mem::take(&mut frame_times);
            if times[1].0 > 0 {
                let [drawn, left_out] = times.map(|(frames, micros, waited)| format!("{frames} at {:.1} ms, {:.0}% waiting on the GPU", micros as f64 / 1000.0 / frames.max(1) as f64, waited as f64 * 100.0 / micros.max(1) as f64));
                log::info!("frames drawn {drawn}; skipped {left_out}");
            }
        }
        let skip = behind && (probe.is_some() || !async_gpu || gpu_share >= 0.15) && skipped < most_skipped;
        skipped = if skip { skipped + 1 } else { 0 };
        if zakuro_gpu::compiling() > 0 || zakuro_gpu::preparing().1 > 0 {
            counts_from = counts_from.max(frame_number + 120);
        }
        if skip {
            // two skips in two seconds waiting on the GPU: a quarter step smaller,
            // for longer each time going back up brings it straight back
            if smaller_at.is_none() && zakuro_gpu::gpu_busy() == 0 && dynamic && probe.is_none() && frame_number >= counts_from && last_skip >= counts_from && frame_number < last_skip + 120 && gpu_share >= 0.2 {
                smaller_for = if frame_number < bigger_at + 600 { (smaller_for * 2).min(SMALLER_FRAMES * 8) } else { SMALLER_FRAMES };
                zakuro_gpu::smaller(1);
                (smaller_at, counts_from) = (Some(frame_number), frame_number + 180);
            }
            last_skip = frame_number;
        }
        if smaller_at.is_some_and(|at| frame_number >= at + smaller_for) {
            zakuro_gpu::smaller(0);
            (smaller_at, bigger_at, counts_from) = (None, frame_number, frame_number + 180);
        }
        let worked = zakuro_gpu::gpu_busy();
        if worked > 0 && dynamic && probe.is_none() && zakuro_gpu::quarters() > 0 {
            if frame_number < counts_from || fast.is_some() {
                sized.forget();
            } else {
                let steps = sized.steps;
                sized.realtime = system.realtime_gpu;
                sized.frame(played.elapsed().as_secs_f64(), behind, worked, gpu_share, zakuro_gpu::quarters());
                if sized.steps != steps {
                    zakuro_gpu::smaller(sized.steps);
                    counts_from = frame_number + 30;
                }
            }
        }
        // the pictures a second shown, and every how many frames one goes
        // up: going fast, as many as go by in a present's time
        let shown = fixed_cap.unwrap_or_else(|| pacing::shown(game.frame_cap(&settings), zakuro_gpu::refresh_rate()));
        // above 60 the frames between are filled in with interpolation off too,
        // unless the game itself goes faster
        let interpolating = (settings.interpolation || shown > 60.0) && frame_number > last_skip + 60 && fast.is_none();
        let every = match speed {
            None => pacing::every(shown),
            Some(speed) => pacing::fast_every(speed.map_or(1.0 / fast_frame, |speed| 60.0 * speed), shown),
        };
        // below 60 interpolation fills the frames between the cap's pictures,
        // the screens going up every frame
        let filling = interpolating && shown < 60.0;
        // an app's display asked to refresh as fast as interpolation fills in
        zakuro_gpu::ask_frame_rate(if shown > 60.0 { shown } else { 0.0 });
        // a frame the panel will not show, which a title making a picture
        // every frame need not draw
        let unshown = shown_only && as_played && frame_number + 1 < presented + every;
        if save_at == Some(frame_number) {
            if let Err(error) = save_state(&mut system, &state_path(&data, 0)) {
                log::warn!("state: {error}");
            }
        }
        if load_at == Some(frame_number) {
            match load_state(&mut system, &state_path(&data, 0)) {
                Ok(()) => {
                    next = Instant::now();
                    (counted_transfers, counted_top, counted_bottom, counted_shown) = (system.transfers(), system.top_pictures(), system.bottom_pictures(), system.shown());
                }
                Err(error) => log::warn!("state: {error}"),
            }
        }
        system.skip_frames(skip, unshown, most_skipped);
        system.frame_due = if fast.is_some() { None } else if paced { Some(next) } else { system.realtime_gpu.then(Instant::now) };
        // FN or L3 held keeps every key from the game, as do the keys of a
        // combo that went off until they are let go
        let game_keys = hotkeys.for_game(&keys);
        let ((buttons, circle_x, circle_y), (c_stick_x, c_stick_y)) = if hotkeys.holding() {
            Default::default()
        } else {
            (input::controls(&game_keys, &axes, &settings, &game.buttons), input::c_stick(&game_keys, &axes, &settings, &game.buttons))
        };
        let step = input::cursor_step(settings.touch_speed);
        let (across, down) = input::cursor_move(&keys, &axes, &settings);
        let was = cursor;
        cursor.0 = (cursor.0 + across * step).clamp(0.0, 319.0);
        cursor.1 = (cursor.1 + down * step).clamp(0.0, 239.0);
        if cursor != was {
            cursor_moved = Some(Instant::now());
        }
        let mut touching = input::touching(&game_keys, &settings, &game.buttons);
        // a finger on the bottom screen where it is shown touches there, and
        // moves the cursor along: on the panel, unless the bottom screen is on
        // a second window by itself, or there
        let bottom_alone = zakuro_gpu::second_window() && !settings.screens.swapped;
        if let Some((across, down)) = second_touch.filter(|_| bottom_alone) {
            cursor = ((across * 320.0).clamp(0.0, 319.0), (down * 240.0).clamp(0.0, 239.0));
            touching = true;
        }
        if let Some((x, y)) = screen_touch.filter(|_| !bottom_alone) {
            if let Some([left, top, width, height]) = layout::shown(&settings)[1] {
                let (across, down) = ((x - left as f32) / width as f32, (y - top as f32) / height as f32);
                if (0.0..1.0).contains(&across) && (0.0..1.0).contains(&down) {
                    cursor = (across * 320.0, down * 240.0);
                    touching = true;
                }
            }
        }
        let input = if menu.open {
            InputState::default()
        } else if probe.is_some() && script.is_empty() {
            InputState { buttons: probe::Probe::buttons(console as u64), ..Default::default() }
        } else if script.is_empty() {
            InputState { buttons, circle_x, circle_y, c_stick_x, c_stick_y, touch: touching.then_some((cursor.0 as u16, cursor.1 as u16)), tilt, motion: motion.filter(|_| tilt == (0.0, 0.0)), blow: !hotkeys.holding() && input::blowing(&game_keys, &settings, &game.buttons) }
        } else {
            scripted_input(&script, console as u64)
        };
        let pad = input.buttons.bits();
        console += 1.0 / vblank_rate;
        system.set_input(input);
        input::MOTION.store(system.services.hid.accelerometer_users + system.services.hid.gyroscope_users > 0, std::sync::atomic::Ordering::Relaxed);
        // a cheat that writes into the code switched in the menu
        let switched = cheats::lock().changed_code();
        if let Some(mut now) = switched {
            let code = cheats::lock().code.clone();
            let (note, done) = change_code(&mut system, &mut now, &code, false);
            mods_note = if done { note } else { Some(MODS_NOTE) };
        }
        cheats::run(&mut system.cheat_space(), pad);
        if let Some((from, frames)) = host_profile {
            if frame_number == from {
                profiler::start();
            } else if frame_number == from + frames {
                profiler::dump(&std::env::temp_dir().join("zakuro-host-profile.txt"));
            }
        }
        if let Some(probe) = probe.as_mut() {
            probe.ran(skip);
            if frame_number.is_multiple_of(10) {
                probe.watch(&mut system);
            }
            if looks {
                probe.look(&mut system);
            }
            if shots.contains(&frame_number) {
                probe.shoot(&mut system, frame_number);
            }
        } else if shots.contains(&frame_number) {
            for (screen, name) in [(zakuro_common::Screen::Top, "top"), (zakuro_common::Screen::Bottom, "bottom")] {
                let (pixels, width, height) = system.read_screen_scaled(screen);
                let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
                ppm.extend(pixels.as_chunks::<4>().0.iter().flat_map(|pixel| &pixel[..3]));
                let _ = std::fs::write(std::env::temp_dir().join(format!("zakuro-{name}-{frame_number}.ppm")), ppm);
            }
        }
        frame_number += 1;

        match system.run_frame() {
            FrameOutcome::Completed => {}
            outcome => {
                log::info!("the title stopped, {outcome:?}");
                stopped = Some(outcome);
                break;
            }
        }
        if let Some(request) = system.keyboard_request().filter(|_| typing.is_none()) {
            // a probe has nobody to type
            if probe.is_some() {
                let confirm = request.buttons.len().saturating_sub(1);
                system.answer_keyboard("Zakuro", confirm);
            } else {
                (typing, typing_drawn, purpose) = (Some(keyboard::Keyboard::new(request.clone(), &keys, !fingers.is_empty())), false, Typing::Game);
            }
        }
        let audio = system.take_audio();
        // going fast, runs of frames' sound go out and the frames between are
        // left out, the sound as long as the time that went
        let kept = pinned.is_some() && vblanks_only || fast.as_mut().is_none_or(|(since, skipping)| skipping.keep(since.elapsed().as_secs_f64()));
        if !audio.is_empty() && probe.is_none() && kept {
            let _ = sound.send(audio);
        }
        ran += 1;

        counted += 1;
        if counted == 300 {
            let speed = 300.0 / 60.0 / since.elapsed().as_secs_f64() * 100.0;
            let (transfers, top, bottom, shown) = (system.transfers(), system.top_pictures(), system.bottom_pictures(), system.shown());
            let (read_us, read_bytes) = zakuro_core::services::fs::rom_reads();
            let worked = zakuro_gpu::gpu_busy();
            let gpu = if worked > 0 { format!(", GPU at work {:.0}% at {}x", (worked - worked_before) as f64 / 1e4 / since.elapsed().as_secs_f64(), zakuro_gpu::quarters() as f64 / 4.0) } else { String::new() };
            worked_before = worked;
            log::info!(
                "speed {speed:.0}%, rendered {rendered} of 300 frames, {} transfers, {} top pictures, {} bottom, rom {}ms/{}KiB, {} shown, longest frame {longest:.0} ms, {}{gpu}",
                transfers - counted_transfers,
                top - counted_top,
                bottom - counted_bottom,
                read_us / 1000,
                read_bytes / 1024,
                shown - counted_shown,
                busy.report()
            );
            (counted_transfers, counted_top, counted_bottom, counted_shown) = (transfers, top, bottom, shown);
            // what reads there through the page tables and the game see from
            // then on can differ, as hung Dragon Quest VII
            let faults = zakuro_core::memory::fastmem::FAULTS.load(std::sync::atomic::Ordering::Relaxed);
            if faults != counted_faults {
                let faulted = &zakuro_core::memory::fastmem::FAULTED;
                let pages = &faulted[counted_faults.min(faulted.len())..faults.min(faulted.len())];
                let pages: Vec<String> = pages.iter().map(|page| format!("{:08X}", page.load(std::sync::atomic::Ordering::Relaxed))).collect();
                log::warn!("the game touched {faults} pages with nothing mapped so far, each given a blank page{}", if pages.is_empty() { String::new() } else { format!(": {}", pages.join(" ")) });
                counted_faults = faults;
            }
            (counted, rendered, since) = (0, 0, Instant::now());
            longest = 0.0;
            logs += 1;
            if logs.is_multiple_of(3) {
                read_ahead.save();
            }
        }
        if !skip {
            rendered += 1;
        }
        // the time the thread slept between presents, which is no work
        let mut slept = Duration::ZERO;
        let due = frame_number >= presented + every && (!skip || waiting);
        // a picture drawn before may come up in a skipped frame, the next one
        // drawn would take its place
        let skipped_one = skip && !due && frame_number >= presented + every && fast.is_none();
        if due || skipped_one || (filling && !skip) {
            if due {
                (presented, waiting) = (frame_number, false);
            }
            // above 60 a second the presents go up evenly through the
            // game's frames, sleeping between, one too late left out
            let per_frame = shown / 60.0;
            let presents = if interpolating && per_frame > 1.0 { pacing::presents(frame_number, per_frame) } else { vec![0.0] };
            for at in presents {
                if at > 0.0 && paced {
                    let (due, now) = (next + frame.mul_f64(at), Instant::now());
                    if due > now {
                        std::thread::sleep(due - now);
                        slept += due - now;
                    } else if now - due > frame.div_f64(per_frame) {
                        continue;
                    }
                }
                fps += u32::from(!skipped_one);
                let second = fps_since.elapsed() >= Duration::from_secs(1);
                if second {
                    last_speed = (ran as f64 * 100.0 / 60.0 / vblank_rate / fps_since.elapsed().as_secs_f64()).round() as u32;
                    (last_fps, fps, fps_since, ran) = (fps, 0, Instant::now(), 0);
                    let crashed = (settings::crashed() == settings::Crashed::LastTime && settings.renderer != Some(settings::Renderer::Vulkan)).then_some(settings::CRASHED_NOTE);
                    if zakuro_core::services::host_archive::storage_full() {
                        note = Some(("Storage full, game not saved", Instant::now() + Duration::from_secs(4)));
                    } else if let Some(said) = zakuro_gpu::vulkan_note().or(crashed).filter(|_| !vulkan_said) {
                        (note, vulkan_said) = (Some((said, Instant::now() + Duration::from_secs(4))), true);
                    } else if let Some(said) = mods_note.filter(|_| note.is_none_or(|(_, at)| at.elapsed() >= Duration::from_secs(2))) {
                        (note, mods_note) = (Some((said, Instant::now() + Duration::from_secs(4))), None);
                    }
                }
                if second {
                    hosting.update(&system, &folders);
                    for invite in zakuro_core::services::uds::invites(&mut system) {
                        let name = if invite.name.is_empty() { "A player" } else { &invite.name };
                        invited = Some((format!("{name} has invited you to play {}", invite.game), Instant::now() + Duration::from_secs(6)));
                    }
                }
                let said = invited.as_ref().filter(|(_, at)| at.elapsed() < Duration::from_secs(2)).map(|(said, _)| said.as_str());
                let said = said.or(note.filter(|(_, at)| at.elapsed() < Duration::from_secs(2)).map(|(said, _)| said));
                if second || said != status.as_ref().and_then(|status: &Status| status.note.as_deref()) || saving != status.as_ref().is_some_and(|status| status.saving) {
                    let building = zakuro_gpu::compiling();
                    building_since = if building > 0 { building_since.or(Some(Instant::now())) } else { None };
                    let building = building_since.filter(|since| since.elapsed() >= Duration::from_secs(1)).map(|_| (building, zakuro_gpu::compiling_stand_ins()));
                    // the speed beside the fps when it isn't the game's own
                    let speed = (fast.is_some() || !(97..=103).contains(&last_speed)).then_some(last_speed);
                    let now = Status::now(&settings, last_fps, speed, said, building, saving);
                    if now != status {
                        overlay = now.as_ref().map(|now| {
                            let mut canvas = Canvas::new(&font, PANEL);
                            now.draw(&mut canvas, PANEL);
                            Arc::new(canvas.finish())
                        });
                        status = now;
                    }
                }
                let areas = layout::shown(&settings);
                // on two screens a finger touches the bottom one, and the
                // cursor shows only for a moment after the stick moved it
                let two_screens = zakuro_gpu::stacked() || zakuro_gpu::second_window();
                let cursor_shown = match settings.cursor {
                    Cursor::Shown => true,
                    Cursor::Hidden => false,
                    Cursor::Auto => !two_screens || cursor_moved.is_some_and(|moved| moved.elapsed() < Duration::from_secs(2)),
                };
                let pointer = areas[1].filter(|_| cursor_shown).map(|[x, y, width, height]| (x + (cursor.0 * width as f32 / 320.0) as i32, y + (cursor.1 * height as f32 / 240.0) as i32));
                let timing = interpolating.then(|| zakuro_gpu::Timing { at: frame_number as f64 + at, step: if per_frame > 1.0 { 1.0 / per_frame } else if filling { 1.0 } else { every as f64 } });
                let shown_over = if menu.open && menu_shown.is_some() { &menu_shown } else { &overlay };
                system.present_panel(areas, pointer, overlays(shown_over, &controls_overlay), settings.smooth, timing, skipped_one);
                filters::lasted();
                if starting.is_some_and(|before| zakuro_gpu::shown() > before) {
                    settings::started_in(&config_dir);
                    starting = None;
                }
            }
        } else if !skip && !unshown {
            waiting = true;
        }

        let took = (began.elapsed() - slept).as_secs_f64() * 1000.0;
        longest = longest.max(took);
        if slow.is_some_and(|limit| took > limit) {
            log::info!("slow frame {}: {took:.0} ms{}", frame_number - 1, if skip { ", skipped" } else { "" });
        }
        if probe.as_ref().is_some_and(|probe| frame_number >= probe.frames) {
            break;
        }
        next += pace;
        if fast.is_some() {
            fast_frame += ((began.elapsed() - slept).as_secs_f64() - fast_frame) / 30.0;
        }
        if !paced {
            continue;
        }
        // a frame lasts as long as the panel's refresh, and the frames move
        // to when the panel is best handed its pictures
        if let Some((period, nudge)) = clock.next(!behind && fast.is_none()) {
            frame = period;
            let by = Duration::from_secs_f64(nudge.abs());
            next = if nudge < 0.0 { next - by } else { next + by };
        }
        let now = Instant::now();
        if let Some(hint) = &hint {
            hint.report(now - began - slept);
        }
        if next > now {
            std::thread::sleep(next - now);
        } else if now - next > pace * 4 {
            // a game this far behind stays four frames behind, so the next
            // frame still skips, rather than catching up after a long stall
            next = now - pace * 4;
        }
    }
    read_ahead.finish();
    // leaves the network and the room at once, rather than going quiet,
    // unless a Download Play child comes next and joins its host
    if exit_code != NEXT {
        zakuro_core::services::uds::configure(&mut system, None);
    }
    // a run that ends inside the profiled frames still stops the timer,
    // which left going holds up the exit, and writes what it sampled
    if profiler::running() {
        profiler::dump(&std::env::temp_dir().join("zakuro-host-profile.txt"));
    }
    if starting.is_some() {
        settings::started_in(&config_dir);
    }
    // a copy from a host goes once its child ends, as on a 3DS, the last
    // thing done: saving the settings would make its folder again
    let leave_copies = || {
        if download_play && exit_code != NEXT {
            download_play::sweep(&folders, &recompiled);
        } else if !download_play && !no_rom && exit_code != RESET {
            download_play::ended(&folders, title_id, &data, &recompiled);
        }
    };
    if let Some(probe) = probe {
        let code = probe.report(&mut system, &path, title_id, !profile.name.is_empty(), frame_number, stopped);
        system.stop_gpu();
        leave_copies();
        std::process::exit(if exit_code == NEXT { NEXT } else { code });
    }
    // what the game did with the play coins, for the next one
    if settings.play_coins.is_some() {
        settings.play_coins = zakuro_core::services::fs::play_coins(&data).or(settings.play_coins);
    }
    filters::ended();
    // five minutes with nothing in perspective is a 2D game, till it draws
    // so: some 3D games' intros run two
    game.flat = match zakuro_gpu::drew_in_perspective() {
        true => None,
        false if frame_number >= 18000 => Some(true),
        false => game.flat,
    };
    settings::save(&settings_path, &settings);
    settings.keep_screens(&mut game);
    settings::save(&game_path, &game);
    system.save_hints();
    system.stop_gpu();
    zakuro_core::services::host_archive::settle(&data);
    leave_copies();
    if let Some(before) = BEFORE_EXIT.get() {
        before(exit_code);
        // android's window threads still run: exit's destructors would free
        // their locks under them
        unsafe { libc::_exit(exit_code) };
    }
    std::process::exit(exit_code);
}

/// the overlays drawn over the screens, then the touch controls. waits for the
/// shaders the start builds, showing how far along they are. B, Start or a tap
/// skips the rest, false then.
fn prepare_shaders(system: &mut System, font: &Font, settings: &Settings, pad: &Mutex<Pad>) -> bool {
    let (total, _) = zakuro_gpu::preparing();
    if total == 0 {
        return true;
    }
    let started = Instant::now();
    // how far along it was a few seconds in, for the time left to go by
    let mut from: Option<(Duration, usize)> = None;
    // a press from before the screen came up is no skip
    let (mut held, mut touched) = {
        let mut pad = pad.lock().unwrap();
        pad.pressed.clear();
        (pad.keys.clone(), !pad.fingers.is_empty())
    };
    while let (total, left @ 1..) = zakuro_gpu::preparing() {
        let (keys, touching) = {
            let mut pad = pad.lock().unwrap();
            let keys: HashSet<u16> = pad.keys.union(&pad.pressed).copied().collect();
            let touching = !pad.fingers.is_empty() || !pad.lifted.is_empty();
            pad.pressed.clear();
            pad.lifted.clear();
            (keys, touching)
        };
        let pressed = [B, START].into_iter().find(|key| keys.contains(key) && !held.contains(key));
        let tapped = touching && !touched;
        (held, touched) = (keys, touching);
        if pressed.is_some() || tapped {
            zakuro_gpu::skip_preparing();
            let by = pressed.map_or("a tap".to_owned(), |key| format!("key {key}"));
            log::info!("shaders skipped with {left} of {total} left, after {:.1} s, by {by}", started.elapsed().as_secs_f64());
            return false;
        }
        // the screens go up all along, the kit's list handed out as they do
        let elapsed = started.elapsed();
        let done = total - left;
        if from.is_none() && elapsed >= Duration::from_secs(3) {
            from = Some((elapsed, done));
        }
        let screen = (elapsed >= Duration::from_millis(250)).then(|| {
            let remaining = from.filter(|&(_, then)| done > then).map(|(at, then)| (elapsed - at).mul_f64(left as f64 / (done - then) as f64));
            let mut canvas = Canvas::new(font, PANEL);
            menu::preparing(&mut canvas, PANEL, done, total, remaining);
            Arc::new(canvas.finish())
        });
        system.present_panel(layout::shown(settings), None, overlays(&screen, &None), settings.smooth, None, false);
        std::thread::sleep(Duration::from_millis(20));
    }
    log::info!("prepared {} shaders in {:.1} s", zakuro_gpu::preparing().0, started.elapsed().as_secs_f64());
    true
}

/// PowerVR's driver compiles shaders again in the background, a core at 100%
/// for minutes: on a TrimUI Brick New Super Mario Bros. 2 ran out of memory
/// while it did, and building its shaders took far longer. The driver reads its
/// settings from the folder it runs in, as it is loaded. One there is left alone.
#[cfg(target_os = "linux")]
fn powervr_settings(dir: &std::path::Path) {
    use std::io::Write;
    match std::fs::File::options().write(true).create_new(true).open(dir.join("powervr.ini")) {
        Ok(mut file) => {
            if let Err(error) = file.write_all(b"[default]\nShaderRecompileEnable=0\n") {
                log::warn!("powervr.ini could not be written, {error}");
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => log::warn!("powervr.ini could not be written, {error}"),
    }
}

/// the first argument for a start that only builds a game's shaders.
pub const SHADERS: &str = "--shaders";

/// builds the shaders a start would, how far along they are a line each time.
fn build_shaders(system: &mut System, settings: &Settings) {
    let started = Instant::now();
    let mut said = None;
    loop {
        let (total, left) = zakuro_gpu::preparing();
        if said != Some((total, left)) {
            println!("shaders {} of {total}", total - left);
            said = Some((total, left));
        }
        // what goes up nowhere hands out the kit's list, and notes it built
        // with a few more once the last one is in
        for _ in 0..if left == 0 { 8 } else { 1 } {
            system.present_panel(layout::shown(settings), None, Vec::new(), settings.smooth, None, false);
            std::thread::sleep(Duration::from_millis(5));
        }
        if left == 0 {
            break;
        }
    }
    log::info!("built {} shaders in {:.1} s", zakuro_gpu::preparing().0, started.elapsed().as_secs_f64());
}

/// a save state slot's file beside the game's saves, slots from 0.
fn state_path(data: &std::path::Path, slot: usize) -> std::path::PathBuf {
    data.join(format!("state-{}.bin", slot + 1))
}

/// when each save state slot was saved.
fn saved_slots(data: &std::path::Path) -> [Option<std::time::SystemTime>; menu::STATE_SLOTS] {
    std::array::from_fn(|slot| std::fs::metadata(state_path(data, slot)).and_then(|meta| meta.modified()).ok())
}

/// saves the game's state to path, the old one kept until the new one is
/// written whole.
fn save_state(system: &mut System, path: &std::path::Path) -> Result<(), String> {
    use std::io::Write;
    let began = Instant::now();
    let state = system.save_state()?;
    let made = began.elapsed();
    let written = path.with_extension("bin.new");
    let wrote = std::fs::File::create(&written).and_then(|mut file| file.write_all(&state).and_then(|()| file.sync_all())).and_then(|()| std::fs::rename(&written, path));
    if let Err(error) = wrote {
        log::warn!("state: {} could not be written, {error}", path.display());
        let _ = std::fs::remove_file(&written);
        return Err("The state could not be written".into());
    }
    log::info!("state: saved at frame {}, {} KiB, made in {} ms, {} ms in all", system.frames, state.len() / 1024, made.as_millis(), began.elapsed().as_millis());
    Ok(())
}

/// loads the state saved to path.
fn load_state(system: &mut System, path: &std::path::Path) -> Result<(), String> {
    let began = Instant::now();
    let state = std::fs::read(path).map_err(|_| "No saved state".to_owned())?;
    let read = began.elapsed();
    system.load_state(&state)?;
    log::info!("state: loaded frame {}, {} KiB, read in {} ms, {} ms in all", system.frames, state.len() / 1024, read.as_millis(), began.elapsed().as_millis());
    Ok(())
}

fn overlays(overlay: &Option<Arc<Overlay>>, controls: &Option<Arc<Overlay>>) -> Vec<Arc<Overlay>> {
    overlay.iter().chain(controls).cloned().collect()
}

/// what a program around the frontend does with the exit code as a game
/// ends, before the process does: an Android activity finishes with it.
pub static BEFORE_EXIT: std::sync::OnceLock<fn(i32)> = std::sync::OnceLock::new();

/// Mesa's other shader compiler for AMD, ten times quicker than LLVM. only from
/// Mesa 25 on, before it left some chips without OpenGL
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn quicker_amd_shaders() {
    // SAFETY: the library OpenGL loads anyway, kept for that
    let Ok(mesa) = (unsafe { libloading::Library::new("libEGL_mesa.so.0") }) else { return };
    std::mem::forget(mesa);
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let version = maps.split("/libgallium-").nth(1).and_then(|name| name.split('.').next()?.parse::<u32>().ok());
    if version >= Some(25) && std::env::var_os("AMD_DEBUG").is_none() {
        std::env::set_var("AMD_DEBUG", "useaco");
    }
}

/// loads the OpenGL ES driver in a folder, which is then the one there when
/// it is asked for by name.
fn carried_gl(dir: &std::path::Path, config_dir: &std::path::Path) {
    if !settings::carried_gl_starts(config_dir) {
        log::warn!("the OpenGL ES driver in {} brought no picture up before, the device's draws", dir.display());
        return;
    }
    // each needs the ones before it
    let mut names = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|file| file.file_name().into_string().ok());
    let Some(gallium) = names.find(|name| name.starts_with("libgallium-")) else { return };
    for name in [&gallium, "libgbm.so.1", "libEGL.so.1", "libGLESv2.so.2"] {
        // SAFETY: as the device's own, kept for as long as the game runs
        match unsafe { libloading::Library::new(dir.join(name)) } {
            Ok(library) => std::mem::forget(library),
            Err(error) => return log::warn!("the device's OpenGL ES draws, {error}"),
        }
    }
    std::env::set_var("GBM_BACKENDS_PATH", dir.join("gbm"));
    log::info!("OpenGL ES draws with {gallium} from {}", dir.display());
    let config_dir = config_dir.to_owned();
    std::thread::spawn(move || {
        while zakuro_gpu::shown() == 0 {
            std::thread::sleep(Duration::from_millis(100));
        }
        settings::carried_gl_works(&config_dir);
    });
}

/// the folder of the Vulkan driver the next game may draw with, as the
/// settings and switches have it, the defaults those where Turnip may draw
/// before GL names the GPU, none for the system's or OpenGL ES; and the
/// drivers folder.
pub fn vulkan_driver(turnip: bool) -> (Option<PathBuf>, PathBuf) {
    let defaults = settings::Defaults::with_vulkan(turnip.then_some(settings::BUILT_IN), settings::crashed() != settings::Crashed::No);
    (settings::load::<Settings>(&settings::config_dir().join("settings.toml")).vulkan(defaults).flatten(), settings::drivers_dir())
}

/// the clipboard's text, from a program around the frontend that has one,
/// an Android activity.
pub static CLIPBOARD: std::sync::OnceLock<fn() -> Option<String>> = std::sync::OnceLock::new();

/// the system's file picker for a Vulkan driver, from a program around the
/// frontend that has one, an Android activity, false where it could not ask;
/// how it went comes back through driver_picked.
pub static PICK_DRIVER: std::sync::OnceLock<fn() -> bool> = std::sync::OnceLock::new();

/// local wireless going on or off, for a program around the frontend that
/// must let broadcasts in for it, an Android activity.
pub static WIRELESS: std::sync::OnceLock<fn(bool)> = std::sync::OnceLock::new();
pub use menu::{driver_picked, Picked};

/// a finger in the keyboard's pixels, over the bottom screen.
fn on_keyboard(settings: &Settings, second_touch: Option<(f32, f32)>, fingers: &[(i32, f32, f32)]) -> Option<(f32, f32)> {
    match (second_touch, layout::typing(settings)[1]) {
        (Some((across, down)), _) if zakuro_gpu::second_window() && !settings.screens.swapped => Some((across * 640.0, down * 480.0)),
        (_, Some(area)) => {
            let (left, top, scale) = zakuro_gpu::fitted(area);
            fingers.first().map(|&(_, x, y)| ((x - left) / scale, (y - top) / scale))
        }
        _ => None,
    }
}

/// what the software keyboard is up for: a title, the owner's name, a
/// player's or a room's address, cheat codes, and a name for codes typed alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Typing {
    Game,
    Name,
    Player,
    RoomAddress,
    RoomPassword,
    Cheats,
    CheatName,
}

impl Typing {
    fn keyboard(self, settings: &Settings, keys: &HashSet<u16>, touching: bool) -> keyboard::Keyboard {
        use zakuro_core::services::keyboard::{Request, Valid};
        let (hint, text, max_length) = match self {
            Typing::Cheats => return cheats_keyboard(cheats::lock().draft(), keys, touching),
            Typing::CheatName => return cheat_name_keyboard(keys, touching),
            Typing::Player => ("Player address", "", 64),
            Typing::RoomAddress => ("Room address", settings.room_address.as_str(), 64),
            Typing::RoomPassword => ("Room password", settings.room_password.as_str(), 64),
            Typing::Name | Typing::Game => ("Your name", settings.name.as_str(), 10),
        };
        let valid = if self == Typing::RoomPassword { Valid::Anything } else { Valid::NotEmptyNotBlank };
        let request = Request { hint: hint.into(), text: text.into(), max_length, buttons: vec!["Cancel".into(), "OK".into()], valid, ..Default::default() };
        keyboard::Keyboard::new(request, keys, touching)
    }

    /// what was typed put where it goes, and what is asked next: adding
    /// cheats takes the codes, a name for ones typed alone, then the menu's
    /// page of what goes in.
    fn take(self, text: String, button: usize, settings: &mut Settings, menu: &mut Menu, profile: &profile::Profile) -> Option<Typing> {
        match (self, button) {
            (Typing::Name, 1) => settings.name = text,
            (Typing::Player, 1) => {
                let address = text.trim().to_owned();
                if !settings.wireless_peers.contains(&address) {
                    settings.wireless_peers.push(address);
                }
            }
            (Typing::RoomAddress, 1) => settings.room_address = text.trim().to_owned(),
            (Typing::RoomPassword, 1) => settings.room_password = text,
            (Typing::Cheats, 1) => {
                if cheats::lock().type_in(text) {
                    return Some(Typing::CheatName);
                }
                menu.adding(profile, settings);
            }
            (Typing::Cheats, _) => cheats::lock().adding = None,
            (Typing::CheatName, 1) => {
                cheats::lock().name(&text);
                menu.adding(profile, settings);
            }
            (Typing::CheatName, _) => return Some(Typing::Cheats),
            _ => {}
        }
        None
    }
}

/// the mods and cheats left out of the game's code, in the log, and what
/// the screen says of them.
fn left_out(lines: Vec<String>) -> Option<&'static str> {
    for line in &lines {
        log::warn!("{line}. The game runs without it; if that's wrong, report it with this line.");
    }
    (!lines.is_empty()).then_some(LEFT_OUT_NOTE)
}

/// the translator a program around the frontend carries: a ROM, its library,
/// how many threads, and whether the guest's addresses are the host's too.
pub static TRANSLATE: std::sync::OnceLock<fn(&std::path::Path, &std::path::Path, usize, bool) -> Result<(), String>> = std::sync::OnceLock::new();

/// what translates the game beside it, for a library in pieces.
fn translator(folders: &Folders, rom: &std::path::Path) -> Option<zakuro_core::Translate> {
    let tool = folders.engine().join(zakuro_core::folders::TOOLS).join("3dsrecomp");
    let library = PathBuf::from(std::env::var_os("ZAKURO_RECOMPILED")?);
    let carried = TRANSLATE.get();
    if carried.is_none() && !tool.is_file() || !rom.is_file() || library.is_file() && !zakuro_core::pieces::is(&library) {
        return None;
    }
    std::env::set_var("ZAKURO_TAKE_UP", "1");
    let rom = rom.to_owned();
    Some(zakuro_core::Translate(Arc::new(move |library, jobs, low| {
        if let Some(translate) = carried {
            return translate(&rom, library, jobs, low);
        }
        let mut command = std::process::Command::new(&tool);
        command.arg("bare").arg(&rom).arg(library).env("RECOMP_JOBS", jobs.to_string()).env("RECOMP_FAR", if low { "0" } else { "1" });
        match command.stdout(std::process::Stdio::null()).status() {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(status.to_string()),
            Err(error) => Err(format!("{}, {error}", tool.display())),
        }
    })))
}

/// puts the code mods and cheats in now into the game's code: what the
/// screen says then, and whether it could.
fn change_code(system: &mut System, now: &mut zakuro_core::mods::CodeMods, text: &std::ops::Range<u32>, starting: bool) -> (Option<&'static str>, bool) {
    let mut lines = Vec::new();
    match system.change_code(starting, |code| lines = now.apply(code, text)) {
        Ok(out) => (left_out(lines).or((starting && out > 0 && !now.patches.is_empty()).then_some(SLOW_MODS_NOTE)), true),
        Err(error) => {
            log::warn!("could not change the game's code, {error}");
            (left_out(lines), false)
        }
    }
}

/// the keyboard for cheat codes or a cheat file's text, from what was typed
/// before.
fn cheats_keyboard(text: String, keys: &HashSet<u16>, touching: bool) -> keyboard::Keyboard {
    let request = zakuro_core::services::keyboard::Request {
        hint: "Cheat codes".into(),
        text,
        max_length: 1 << 16,
        buttons: vec!["Cancel".into(), "OK".into()],
        valid: zakuro_core::services::keyboard::Valid::NotEmptyNotBlank,
        ..Default::default()
    };
    keyboard::Keyboard::lines(request, keys, touching, CLIPBOARD.get().is_some() || zakuro_gpu::clipboard())
}

/// the keyboard for a name for codes typed alone, Cheat N left empty, one a
/// cheat has already turned down.
fn cheat_name_keyboard(keys: &HashSet<u16>, touching: bool) -> keyboard::Keyboard {
    let cheats = cheats::lock();
    let request = zakuro_core::services::keyboard::Request {
        hint: format!("Cheat name (blank: {})", cheats.free_name()),
        max_length: 80,
        buttons: vec!["Back".into(), "OK".into()],
        ..Default::default()
    };
    keyboard::Keyboard::new(request, keys, touching).taking_none_of(cheats.names())
}

#[cfg(all(test, target_os = "linux"))]
mod powervr_tests {
    #[test]
    fn powervr_settings_are_written_once() {
        let dir = std::env::temp_dir().join(format!("pn-powervr-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("powervr.ini");
        super::powervr_settings(&dir);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "[default]\nShaderRecompileEnable=0\n");
        std::fs::write(&file, "mine").unwrap();
        super::powervr_settings(&dir);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
