//! the menu a tap of FN opens: the game pauses under it, the d-pad moves and
//! changes, A picks, B or FN goes back to the game.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::font::{rgba, Canvas};
use crate::input::{self, Shortcut, A, B, DOWN, FN, LEFT, MAPPED, RIGHT, UP, X};
use crate::profile::{Profile, Under};
use crate::Typing;
use zakuro_core::services::dlp::{Download, Session};
use zakuro_core::wireless::{mac_string, parse_mac, Found, Mac};
use crate::settings::{defaults, Advanced, Aspect, Buttons, Corner, Crashed, Cursor, Dpad, GameSettings, Invert, Key, Layout, Power, Renderer, RightStick, RoomMode, Rotation, Settings, Speed, Stick, Stretch, TextSize, Widescreen, CRASHED_NOTE};

pub const PANEL: [u8; 3] = [13, 20, 32];
pub const EDGE: [u8; 3] = [40, 110, 210];
pub const HEADER: [u8; 3] = [18, 40, 76];
pub const HIGHLIGHT: [u8; 3] = [24, 64, 124];
pub const TEXT: [u8; 3] = [230, 238, 248];
pub const DIM: [u8; 3] = [130, 152, 182];
pub const ACCENT: [u8; 3] = [90, 170, 255];
pub const WARNING: [u8; 3] = [255, 196, 90];
/// the face sizes in the font, the list's and the small one.
pub const BIG: usize = 0;
pub const SMALL: usize = 1;
/// a row's height in the menu over a game, and a line's in the help.
fn row_height(canvas: &Canvas) -> f32 {
    if canvas.large() { 25.0 } else { 19.0 }
}
pub fn line_height(canvas: &Canvas) -> f32 {
    if canvas.large() { 19.0 } else { 16.0 }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Layout,
    Aspect,
    Widescreen,
    Resolution,
    Smooth,
    /// a filter built in by its place, one of the player's own or a folder of
    /// them, the folder above, and where they go while there are none.
    BuiltIn(usize),
    Filter(usize),
    AboveFilters,
    NoFilters,
    OwnScreens,
    SetDefault,
    SmallCorner,
    SmallSize,
    SmallSolid,
    Stretch,
    Interpolate,
    TextSize,
    ShowFps,
    ShowClock,
    ShowBuilding,
    ShowSaving,
    Wireless,
    /// what local wireless is doing, its port, a player's address and
    /// adding one, and this device's address.
    WirelessStatus,
    Port,
    Peer(usize),
    AddPeer,
    /// a player nearby, one kept but not nearby, one blocked.
    Found(usize),
    NoPlayers,
    Favorite(usize),
    Blocked(usize),
    /// the player picked, then what to do with them.
    Player,
    Invite,
    Favorited,
    Kick,
    Block,
    Session(usize),
    NoSessions,
    /// the ROM that isn't there
    NoRom,
    Joining,
    Leave,
    Accept,
    Identity,
    /// an Azahar room: joined, opened here or none, its address, its
    /// password and how it stands.
    Room,
    RoomAddress,
    RoomPassword,
    RoomStatus,
    Rotation,
    FrameCap,
    FastForward,
    Power,
    Option(usize),
    TouchSpeed,
    Cursor,
    Buttons,
    LeftStick,
    Dpad,
    RightStick,
    ReverseTiltX,
    ReverseTiltY,
    TouchControls,
    TouchSolid,
    EditControls,
    EditLayout,
    SaveReport,
    Resume,
    StateSlot,
    SaveState,
    LoadState,
    Reset,
    Quit,
    Toggle(usize),
    FrameSkip,
    Language,
    Region,
    Name,
    PlayCoins,
    /// the amiibo on the reader.
    Amiibo,
    Renderer,
    GpuDriver,
    GlDriver,
    ImportDriver,
    Restart,
    Compatible,
    Defaults,
    /// the display's settings, or a game's own, as they come.
    Usual,
    Back,
    /// a page this one opens.
    Open(Page),
    /// a mod in the game's mods folder, on or off.
    Mod(usize),
    /// where mods go, while there are none.
    NoMods,
    /// a mod's folder put in, and the app's way into Download Play.
    ImportMod,
    DownloadPlay,
    /// a 3DS input on the buttons page, and clearing them, of this game or
    /// of every game.
    Map(usize),
    Unmap,
    Layer,
    /// a shortcut, and clearing them.
    Shortcut(usize),
    Unbind,
    /// the left stick's or the right one's.
    Invert(usize),
    DeadZone(usize),
    /// a cheat on the cheats page, the import, and where the files go while
    /// there are none.
    Cheat(usize),
    Import,
    NoCheats,
    /// typing cheats in, and on the page of what goes in: a cheat, a line
    /// that isn't a code, adding them and back to the text.
    Add,
    Adding(usize),
    NotCode(usize),
    Save,
    Edit,
}

const ON_OFF: [&str; 2] = ["Off", "On"];

/// the advanced settings that turn on and off, see settings::Advanced: the
/// name, the setting, what off and on show as, and the help under the list.
#[allow(clippy::type_complexity)]
const TOGGLES: [(&str, fn(&mut Advanced) -> &mut bool, [&str; 2], &str); 40] = [
    ("Skip bottom screen", |a| &mut a.skip_bottom, ON_OFF, "Redraws the bottom screen less often when it's still. Turn off if it flickers or goes black."),
    ("Speed hacks", |a| &mut a.fast, ON_OFF, "Turns all speed hacks below on or off. Turn off first if a game looks wrong."),
    ("Quick surface checks", |a| &mut a.quick_checks, ON_OFF, "Checks fewer spots for changed images. Turn off if old images or garbage linger."),
    ("Half-precision color", |a| &mut a.half_precision, ON_OFF, "Faster GPU color math. Turn off for banding or wrong colors."),
    ("Fast vertex math", |a| &mut a.plain_math, ON_OFF, "Faster vertex math. Turn off for missing or spiky models."),
    ("Depth tiles on the GPU", |a| &mut a.tile_copies, ON_OFF, "Copies depth on the GPU. Turn off if shadows, fog or outlines break."),
    ("Clears on the GPU", |a| &mut a.gpu_clears, ON_OFF, "Clears buffers on the GPU. Turn off for leftover images or black screens."),
    ("Vertex arrays on the GPU", |a| &mut a.gpu_arrays, ON_OFF, "Keeps vertices in GPU memory. Turn off if models flicker or break."),
    ("Trust cached meshes", |a| &mut a.trust_meshes, ON_OFF, "Reuses meshes for a few frames. Turn off if things flicker or menus glitch."),
    ("Trust cached textures", |a| &mut a.trust_textures, ON_OFF, "Reuses textures for a few frames. Turn off if textures update late."),
    ("Small texture cache", |a| &mut a.small_cache, ON_OFF, "Smaller texture cache, saves memory. Turn off if busy scenes stutter."),
    ("Hide scenery out of view", |a| &mut a.cull, ON_OFF, "Skips objects that were off screen. Turn off for pop-in at the edges."),
    ("Renderer", |a| &mut a.gpu_drawing, ["Software", "GPU"], "Software is for debugging only, far too slow to play."),
    ("Vertex shading", |a| &mut a.gpu_vertices, ["CPU", "GPU"], "Where vertices are processed. CPU is slower but can fix broken models."),
    ("Display transfers", |a| &mut a.gpu_transfers, ["CPU", "GPU"], "Where display copies run. Try CPU for garbage or wrong colors."),
    ("Drawn texture copies", |a| &mut a.gpu_texture_copies, ["Memory", "GPU"], "Where render-to-texture copies go. Try Memory for crashes or wrong reflections."),
    ("Drawn textures in place", |a| &mut a.in_place, ON_OFF, "Reads render targets without copying. Turn off for flipped or shifted effects."),
    ("Texture edge fill", |a| &mut a.past_drawing, ON_OFF, "Pads oversized textures with edge pixels. Turn off for streaks or missing glow."),
    ("Compressed textures", |a| &mut a.etc1, ON_OFF, "Decodes compressed textures on the GPU. Turn off for blocky or miscolored textures."),
    ("Generic shaders", |a| &mut a.generic_shaders, ON_OFF, "One shader for every draw. No shader stutter, but slower."),
    ("Generic lighting", |a| &mut a.generic_lighting, ON_OFF, "The same for lit draws only. Very slow on the R36S."),
    ("Vertex ranges", |a| &mut a.draw_ranges, ON_OFF, "Reads only the vertices each draw uses. Turn off for missing models."),
    ("GPU thread", |a| &mut a.gpu_thread, ON_OFF, "Renders on its own core. Turn off for random crashes or glitches."),
    ("Real-time GPU", |a| &mut a.realtime_gpu, ON_OFF, "Game time passes while the GPU draws, like real hardware. Turn on if timing is off."),
    ("CPU", |a| &mut a.recompiled, ["Interpreter", "Recompiled"], "The interpreter is for debugging only, far too slow to play."),
    ("Exact event timing", |a| &mut a.exact_events, ON_OFF, "Exact timing for game events. Turn on for freezes or crackling sound."),
    ("Shader prewarm", |a| &mut a.prewarm, ON_OFF, "Builds known shaders at startup. Turn off if the game won't start."),
    ("ROM read-ahead", |a| &mut a.read_ahead, ON_OFF, "Preloads data the game used last time. Turn off if loading stalls."),
    ("Shader compiling", |a| &mut a.background_shaders, ["When needed", "Background"], "Background builds shaders without pausing. When needed avoids brief glitches."),
    ("Skip right eye", |a| &mut a.skip_right_eye, ON_OFF, "Skips the unused 3D right-eye image. Turn off if the top screen flickers."),
    ("Skip hidden frames", |a| &mut a.shown_only, ON_OFF, "Skips frames the frame cap hides. Turn off if it stutters."),
    ("Compressed alpha textures", |a| &mut a.etc1a4, ON_OFF, "Keeps transparent compressed textures compressed. Turn off if a game got slower."),
    ("New 3DS mode", |a| &mut a.new3ds, ON_OFF, "Runs New 3DS enhanced games in New 3DS mode. Slower on most handhelds."),
    ("While shaders build", |a| &mut a.stand_ins, ["Leave out", "Stand-in"], "Stand-in draws a plain version until the shader is ready. Leave out is faster."),
    ("New 3DS third core", |a| &mut a.third_core, ON_OFF, "Runs the New 3DS third core on its own thread. Helps on 6+ cores."),
    ("3DS second core", |a| &mut a.second_core, ON_OFF, "Runs the 3DS second core on its own thread. Worth trying on slow games."),
    ("Unlock frame rate", |a| &mut a.unlock_frame_rate, ON_OFF, "Lets the game draw up to the frame cap. Games that count frames run faster."),
    ("Cap AA upscaling", |a| &mut a.aa_cap, ON_OFF, "Faster at 2x and up in games with built-in anti-aliasing. Edges look a bit rougher."),
    ("Dynamic resolution", |a| &mut a.dynamic_resolution, ON_OFF, "Lowers the resolution while the GPU can't keep up."),
    ("Shared shaders", |a| &mut a.shared_shaders, ON_OFF, "Reuses shader parts on Mali GPUs, for less stutter. Turn off if graphics look wrong."),
];

/// the paused page, the pages it opens and the pages those open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Main,
    Settings,
    Device,
    Controls,
    Multiplayer,
    Game,
    Advanced,
    Hacks,
    Graphics,
    Cpu,
    Loading,
    System,
    Buttons,
    Sticks,
    Shortcuts,
    Cheats,
    Adding,
    Mods,
    Filters,
    Player,
    DownloadPlay,
    NoRom,
    /// a game's own settings, in the app.
    OneGame,
}

impl Page {
    /// shown with no game under it, the only page there is.
    fn alone(self) -> bool {
        matches!(self, Page::DownloadPlay | Page::NoRom)
    }

    /// the page B goes back to.
    fn parent(self) -> Page {
        match self {
            Page::Hacks | Page::Graphics | Page::Cpu | Page::Loading | Page::System => Page::Advanced,
            Page::Buttons | Page::Sticks | Page::Shortcuts => Page::Controls,
            Page::Cheats | Page::Mods => Page::Game,
            Page::Adding => Page::Cheats,
            Page::Filters => Page::Settings,
            Page::Player => Page::Multiplayer,
            Page::DownloadPlay | Page::NoRom => self,
            _ => Page::Main,
        }
    }

    /// the heading, and what the top line says it is for.
    fn heading(self) -> (&'static str, &'static str) {
        match self {
            Page::Main => ("Pocket Native", "Paused"),
            Page::Settings => ("Settings", "Paused"),
            Page::Device => ("Device", "Paused"),
            Page::Controls => ("Controls", "Paused"),
            Page::Multiplayer => ("Multiplayer", "All games"),
            Page::Game => ("This game", "Paused"),
            Page::Advanced => ("Advanced", "This game"),
            Page::Hacks => ("Speed hacks", "This game"),
            Page::Graphics => ("Graphics", "This game"),
            Page::Cpu => ("CPU", "This game"),
            Page::Loading => ("Loading", "This game"),
            Page::System => ("System", "This game"),
            Page::Buttons => ("Buttons", "This game"),
            Page::Sticks => ("Sticks", "All games"),
            Page::Shortcuts => ("Shortcuts", "All games"),
            Page::Cheats => ("Cheats", "This game"),
            Page::Adding => ("Add cheats", "This game"),
            Page::Mods => ("Mods", "This game"),
            Page::Filters => ("Filter", "Settings"),
            Page::Player => ("Player", "Multiplayer"),
            Page::DownloadPlay => ("Download Play", ""),
            Page::NoRom => ("ROM not found", ""),
            Page::OneGame => ("Settings", ""),
        }
    }

    /// the heading in the app, whose pages hold a little else.
    pub fn title(self, under: Under) -> &'static str {
        match self {
            Page::Settings if under == Under::AllGames => "Display",
            Page::Device if under == Under::AllGames => "Graphics",
            Page::Buttons => "Button mapping",
            _ => self.heading().0,
        }
    }
}

impl Field {
    /// picked with A rather than changed with left and right.
    fn action(self) -> bool {
        matches!(self, Field::Resume | Field::SaveState | Field::LoadState | Field::Reset | Field::Quit | Field::Restart | Field::SaveReport | Field::Compatible | Field::Defaults | Field::Usual | Field::ImportMod | Field::DownloadPlay | Field::Back | Field::EditControls | Field::EditLayout | Field::BuiltIn(_) | Field::Filter(_) | Field::AboveFilters | Field::NoFilters | Field::SetDefault | Field::Name | Field::Open(_) | Field::Unmap | Field::Import | Field::NoCheats | Field::Shortcut(_) | Field::Unbind | Field::Add | Field::Adding(_) | Field::NotCode(_) | Field::Save | Field::Edit | Field::ImportDriver | Field::WirelessStatus | Field::Peer(_) | Field::AddPeer | Field::Identity | Field::Found(_) | Field::NoPlayers | Field::Favorite(_) | Field::Blocked(_) | Field::Player | Field::Invite | Field::Favorited | Field::Kick | Field::Block | Field::Session(_) | Field::NoSessions | Field::NoRom | Field::Joining | Field::Leave | Field::RoomAddress | Field::RoomPassword | Field::RoomStatus)
    }
}

pub enum Action {
    None,
    Redraw,
    /// a setting changed, which the game takes up at once.
    Changed,
    Resume,
    /// the game's state to save in its slot, or to load from it.
    SaveState,
    LoadState,
    Reset,
    Quit,
    /// what a bug report needs, in one file.
    SaveReport,
    /// the touch controls to move and size.
    EditControls,
    EditLayout,
    /// a name, an address, a password or cheats to type.
    Type(Typing),
    /// a mod's folder to pick, Download Play to start.
    ImportMod,
    DownloadPlay,
    /// a player asked to play this game, or sent out of its network.
    Invite(Mac),
    /// a Download Play session to join, by its host.
    Join(Mac),
    /// one whose game isn't here: the host's copy asked for.
    Download(Mac),
    /// the host's copy taken.
    Accept,
    Leave,
    Kick(Mac),
}

/// the layouts the menu goes through, with the screens swapped or not.
const LAYOUTS: [(Layout, bool, &str); 12] = [
    (Layout::BigTop, false, "Big top"),
    (Layout::BigTop, true, "Swapped"),
    (Layout::TopOnly, false, "Top only"),
    (Layout::TopOnly, true, "Bottom only"),
    (Layout::SideBySide, false, "Side by side"),
    (Layout::BigBeside, false, "Big top, small beside"),
    (Layout::Original, false, "Original size"),
    (Layout::Overlay, false, "Overlay"),
    (Layout::Overlay, true, "Overlay, swapped"),
    (Layout::Hybrid, false, "Hybrid"),
    (Layout::Hybrid, true, "Hybrid, swapped"),
    (Layout::Custom, false, "Custom (experimental)"),
];
const RESOLUTIONS: [f32; 12] = [0.5, 0.75, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
/// the languages and regions in cfg's order.
const LANGUAGES: [&str; 12] = ["Japanese", "English", "French", "German", "Italian", "Spanish", "Chinese (simplified)", "Korean", "Dutch", "Portuguese", "Russian", "Chinese (traditional)"];
const REGIONS: [&str; 7] = ["Japan", "USA", "Europe", "Australia", "China", "Korea", "Taiwan"];

#[derive(Default)]
pub struct Menu {
    pub open: bool,
    page: Page,
    /// the page B leaves the menu from.
    root: Page,
    cursor: usize,
    /// Reset or Quit waiting for A again.
    confirm: Option<usize>,
    last: HashSet<u16>,
    held: u32,
    /// the buttons page on every game's mapping rather than this game's.
    all_games: bool,
    /// a row waiting for the key or combo to bind.
    binding: Option<Binding>,
    /// what the help line says in place of the help, until the next key.
    said: Option<&'static str>,
    /// the save state slot picked, from 0, and when each was saved.
    slot: usize,
    slots: [Option<std::time::SystemTime>; STATE_SLOTS],
}

pub const STATE_SLOTS: usize = 3;

/// a row of the buttons or shortcuts page waiting for a key, or a combo.
struct Binding {
    field: Field,
    /// since when nothing was held, which gives up after a while.
    since: Instant,
    /// the keys held in the order pressed, and the most held together.
    held: Vec<u16>,
    most: Vec<u16>,
    /// the seconds left as last drawn.
    shown: u64,
}

/// how long a row waits for a key to bind with nothing held.
const WAIT: Duration = Duration::from_secs(5);
/// what the help line says while it waits.
const BIND_KEY: &str = "Press a button or move a stick. B to cancel.";
const BIND_COMBO: &str = "Hold the combo, then release. B to cancel.";
const CODE_HELP: &str = if cfg!(target_os = "android") { "Patches game code. Rebuild the game to apply." } else { "Patches game code. Rebuild on the PC to apply." };

const LIVE_CODE_HELP: &str = "Applies when the game restarts. Runs faster after a rebuild.";

const RESTART: &str = "Requires restart";

/// whether a field does anything on this handheld, as touch controls, a second
/// display or a driver to pick.
fn useful(field: Field, settings: &Settings) -> bool {
    match field {
        Field::TouchControls | Field::EditControls => crate::input::shared().is_some(),
        Field::TouchSolid => crate::input::shared().is_some() && settings.touch_controls,
        // the app copies its logs out itself
        Field::SaveReport => !cfg!(target_os = "android"),
        Field::Stretch => zakuro_gpu::second_window() || zakuro_gpu::stacked(),
        Field::SmallCorner | Field::SmallSize | Field::SmallSolid => settings.screens.layout == Layout::Overlay,
        Field::EditLayout => settings.screens.layout == Layout::Custom,
        Field::Rotation => crate::input::shared().is_none(),
        Field::Power => std::env::var_os("POCKET_NATIVE_POWER").is_some(),
        Field::GpuDriver => takes_vulkan(settings) && settings.renderer(defaults()) == Renderer::Vulkan && drivers().len() > 1 && (!cfg!(target_os = "android") || zakuro_gpu::adreno()),
        Field::GlDriver => settings.renderer(defaults()) == Renderer::Gles && crate::settings::carried_gl().is_some(),
        Field::ImportDriver => adds_drivers(cfg!(target_os = "android"), zakuro_gpu::adreno(), settings),
        Field::Identity => settings.wireless_mac.is_some(),
        _ => true,
    }
}

/// whether the renderer can be changed: the build has Vulkan and it starts, or
/// is chosen. the row shows either way.
fn takes_vulkan(settings: &Settings) -> bool {
    zakuro_gpu::vulkan_usable() || (zakuro_gpu::VULKAN_BUILT && settings.renderer(defaults()) == Renderer::Vulkan)
}

/// where a driver can be added: in the Android app on an Adreno, with
/// Vulkan to draw with, whether or not one was added yet.
fn adds_drivers(android: bool, adreno: bool, settings: &Settings) -> bool {
    android && adreno && takes_vulkan(settings)
}

/// the Vulkan drivers to pick from, read again once one is added.
static DRIVERS: Mutex<Option<Arc<Vec<(String, String)>>>> = Mutex::new(None);

fn drivers() -> Arc<Vec<(String, String)>> {
    let mut drivers = DRIVERS.lock().unwrap_or_else(PoisonError::into_inner);
    drivers.get_or_insert_with(|| Arc::new(crate::settings::drivers(&crate::settings::drivers_dir(), cfg!(target_os = "android")))).clone()
}

/// a driver from the system's file picker, as far as it got: picked, being
/// put in, then what came of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Picked {
    #[default]
    Nothing,
    Picking,
    Installing,
    Installed(String),
    NotDriver,
    Failed,
}

/// where the picker got to, and whether the menu has seen it since.
static PICKED: Mutex<(Picked, bool)> = Mutex::new((Picked::Nothing, true));

fn picked() -> std::sync::MutexGuard<'static, (Picked, bool)> {
    PICKED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// how the picker went, from the program around the frontend that shows
/// it, for the menu's next frame.
pub fn driver_picked(outcome: Picked) {
    *picked() = (outcome, false);
}

/// what the picker came to, once.
fn picked_news() -> Option<Picked> {
    let mut picked = picked();
    let seen = std::mem::replace(&mut picked.1, true);
    (!seen).then(|| picked.0.clone())
}

/// the picker over the game, unless a driver is still going in.
fn pick_driver() {
    if picked().0 == Picked::Installing {
        return;
    }
    *picked() = (Picked::Picking, true);
    if !crate::PICK_DRIVER.get().is_some_and(|pick| pick()) {
        *picked() = (Picked::Failed, true);
    }
}

/// a page's sections, titled, with every field it has on any handheld.
fn every(page: Page, profile: &Profile, settings: &Settings) -> Vec<(&'static str, Vec<Field>)> {
    let toggles = |range: std::ops::RangeInclusive<usize>| range.map(Field::Toggle).collect();
    let back = ("", vec![Field::Back]);
    let restart = RESTART;
    match page {
        Page::Main => vec![
            ("", vec![Field::Resume, Field::Open(Page::Settings), Field::Open(Page::Device), Field::Open(Page::Controls), Field::Open(Page::Multiplayer), Field::Open(Page::Game), Field::Open(Page::Advanced)]),
            ("", vec![Field::StateSlot, Field::SaveState, Field::LoadState]),
            ("", vec![Field::Reset, Field::Quit]),
        ],
        Page::OneGame => vec![
            ("Layout and filter", vec![Field::Layout, Field::SmallCorner, Field::SmallSize, Field::SmallSolid, Field::Open(Page::Filters), Field::OwnScreens]),
            ("Speed", vec![Field::FrameCap, Field::Toggle(36), Field::Toggle(38), Field::Power, Field::Toggle(0), Field::Toggle(29), Field::Toggle(30), Field::FrameSkip]),
            ("Options", (0..profile.options.len()).map(Field::Option).collect()),
            ("", vec![Field::Open(Page::Advanced), Field::Usual]),
        ],
        Page::Settings if profile.under == Under::AllGames => vec![
            ("Layout and filter", vec![Field::Layout, Field::SmallCorner, Field::SmallSize, Field::SmallSolid, Field::Open(Page::Filters)]),
            ("Screens", vec![Field::Aspect, Field::Widescreen, Field::Resolution, Field::Smooth, Field::Stretch, Field::Interpolate, Field::Rotation]),
            ("Overlay", vec![Field::TextSize, Field::ShowFps, Field::ShowClock, Field::ShowBuilding, Field::ShowSaving]),
            ("", vec![Field::Usual]),
        ],
        Page::Device if profile.under == Under::AllGames => vec![
            ("Drawing", vec![Field::Renderer, Field::GpuDriver, Field::GlDriver]),
            ("Speed", vec![Field::FrameCap, Field::Power, Field::FastForward]),
        ],
        Page::Multiplayer if profile.under == Under::AllGames => {
            let online = [Field::Room].into_iter().chain([Field::RoomAddress, Field::RoomPassword].into_iter().filter(|_| settings.room != RoomMode::Off));
            let peers = (0..settings.wireless_peers.len()).map(Field::Peer);
            let mut sections = vec![("", vec![Field::DownloadPlay, Field::Name]), ("Local", vec![Field::Wireless]), ("Online", online.collect())];
            if !settings.blocked.is_empty() {
                sections.push(("Blocked", (0..settings.blocked.len()).map(Field::Blocked).collect()));
            }
            sections.push(("Connection", [Field::Port].into_iter().chain(peers).chain([Field::AddPeer, Field::Identity]).collect()));
            sections
        }
        Page::Controls if profile.under == Under::AllGames => vec![
            ("", vec![Field::Open(Page::Buttons), Field::Open(Page::Sticks), Field::Open(Page::Shortcuts), Field::Buttons]),
            ("Touch cursor", vec![Field::TouchSpeed, Field::Cursor]),
            ("Tilt", vec![Field::ReverseTiltX, Field::ReverseTiltY]),
        ],
        Page::Settings => vec![
            ("Layout and filter", vec![Field::Layout, Field::SmallCorner, Field::SmallSize, Field::SmallSolid, Field::EditLayout, Field::Open(Page::Filters), Field::OwnScreens, Field::SetDefault]),
            ("Screens", vec![Field::Aspect, Field::Widescreen, Field::Resolution, Field::Smooth, Field::Stretch, Field::Interpolate, Field::Rotation]),
            ("Overlay", vec![Field::TextSize, Field::ShowFps, Field::ShowClock, Field::ShowBuilding, Field::ShowSaving]),
            ("Speed", vec![Field::FrameCap, Field::Toggle(36), Field::Toggle(38), Field::Power, Field::Toggle(0), Field::Toggle(29), Field::Toggle(30), Field::FrameSkip, Field::FastForward]),
            back,
        ],
        Page::Device => vec![
            ("Touch", vec![Field::TouchControls, Field::TouchSolid, Field::EditControls, Field::TouchSpeed, Field::Cursor]),
            ("Console", vec![Field::PlayCoins]),
            ("Graphics", vec![Field::Renderer, Field::GpuDriver, Field::GlDriver, Field::ImportDriver]),
            back,
        ],
        Page::Multiplayer => {
            let peers = (0..settings.wireless_peers.len()).map(Field::Peer);
            let mut sections = vec![("Local", vec![Field::Wireless, Field::WirelessStatus])];
            if settings.local_wireless {
                let nearby: Vec<Field> = (0..WIRELESS.lock().unwrap_or_else(PoisonError::into_inner).found.len()).map(Field::Found).collect();
                sections.push(("Nearby", if nearby.is_empty() { vec![Field::NoPlayers] } else { nearby }));
                let away: Vec<Field> = away(settings).into_iter().map(Field::Favorite).collect();
                if !away.is_empty() {
                    sections.push(("Favorites", away));
                }
            }
            if !settings.blocked.is_empty() {
                sections.push(("Blocked", (0..settings.blocked.len()).map(Field::Blocked).collect()));
            }
            let online = [
                Some(Field::Room),
                (settings.room != RoomMode::Off).then_some(Field::RoomAddress),
                (settings.room != RoomMode::Off).then_some(Field::RoomPassword),
                (settings.room != RoomMode::Off && settings.local_wireless).then_some(Field::RoomStatus),
            ];
            sections.push(("Online", online.into_iter().flatten().collect()));
            sections.push(("Connection", [Field::Port].into_iter().chain(peers).chain([Field::AddPeer, Field::Identity]).collect()));
            sections.push(back);
            sections
        }
        Page::Player => {
            let picked = chosen();
            let near = picked.as_ref().and_then(|(mac, _)| nearby(*mac)).is_some();
            let hosting = matches!(WIRELESS.lock().unwrap_or_else(PoisonError::into_inner).activity, zakuro_core::services::uds::Activity::Hosting(_));
            let in_room = picked.as_ref().is_some_and(|(mac, _)| WIRELESS.lock().unwrap_or_else(PoisonError::into_inner).room.contains(mac));
            let fields = [Some(Field::Player), near.then_some(Field::Invite), Some(Field::Favorited), (hosting && in_room).then_some(Field::Kick), Some(Field::Block)];
            vec![("", fields.into_iter().flatten().collect()), back]
        }
        Page::DownloadPlay => {
            let download = DOWNLOAD.lock().unwrap_or_else(PoisonError::into_inner);
            match download.state {
                Download::Searching | Download::Lost if download.fetch == Fetch::None => {
                    let sessions: Vec<Field> = (0..download.sessions.len()).map(Field::Session).collect();
                    vec![("Nearby", if sessions.is_empty() { vec![Field::NoSessions] } else { sessions }), ("", vec![Field::Quit])]
                }
                _ if matches!(download.fetch, Fetch::Offer(_)) => vec![("", vec![Field::Accept, Field::Leave]), ("", vec![Field::Quit])],
                _ => vec![("", vec![Field::Joining, Field::Leave]), ("", vec![Field::Quit])],
            }
        }
        Page::NoRom => vec![("", vec![Field::NoRom, Field::Quit])],
        Page::Controls => vec![
            ("", vec![Field::Open(Page::Buttons), Field::Open(Page::Sticks), Field::Open(Page::Shortcuts), Field::Buttons]),
            ("Tilt", vec![Field::ReverseTiltX, Field::ReverseTiltY]),
            back,
        ],
        Page::Game => vec![("Options", (0..profile.options.len()).map(Field::Option).collect()), ("", vec![Field::Amiibo, Field::Open(Page::Cheats), Field::Open(Page::Mods), Field::Back])],
        Page::Advanced => vec![
            ("", [Page::Hacks, Page::Graphics, Page::Cpu, Page::Loading, Page::System].map(Field::Open).to_vec()),
            ("", vec![Field::Restart, Field::Compatible, Field::Defaults, Field::SaveReport, Field::Back]),
        ],
        Page::Hacks => vec![(restart, toggles(1..=11)), back],
        Page::Graphics => vec![(restart, [toggles(12..=18), vec![Field::Toggle(31)], toggles(19..=22), vec![Field::Toggle(28), Field::Toggle(33), Field::Toggle(37), Field::Toggle(39)]].concat()), back],
        Page::Cpu => vec![(restart, [toggles(23..=24), toggles(34..=35)].concat()), back],
        Page::Loading => vec![(restart, toggles(25..=27)), back],
        Page::System => vec![(restart, vec![Field::Language, Field::Region, Field::Name, Field::Toggle(32)]), back],
        Page::Buttons => vec![
            ("", vec![Field::Layer]),
            ("Buttons", [0, 1, 2, 3, 4, 5, 8, 9, 6, 7].map(Field::Map).to_vec()),
            ("D-pad", (10..14).map(Field::Map).collect()),
            ("Circle pad", (14..18).map(Field::Map).collect()),
            ("C-stick (New 3DS)", (18..22).map(Field::Map).collect()),
            ("Touch screen", vec![Field::Map(22)]),
            ("Microphone", vec![Field::Map(23)]),
            ("", vec![Field::Unmap, Field::Back]),
        ],
        Page::Sticks => vec![
            ("Assignment", vec![Field::LeftStick, Field::RightStick, Field::Dpad]),
            ("Left stick", vec![Field::Invert(0), Field::DeadZone(0)]),
            ("Right stick", vec![Field::Invert(1), Field::DeadZone(1)]),
            back,
        ],
        Page::Shortcuts => vec![("", (0..Shortcut::ALL.len()).map(Field::Shortcut).collect()), ("", vec![Field::Unbind, Field::Back])],
        Page::Cheats => match crate::cheats::lock().list.len() {
            0 => vec![("No cheats yet", vec![Field::NoCheats]), ("", vec![Field::Import, Field::Add, Field::Back])],
            count => vec![("Cheats", (0..count).map(Field::Cheat).collect()), ("", vec![Field::Import, Field::Add, Field::Back])],
        },
        Page::Filters => {
            let shelf = crate::filters::lock();
            let built_in = ("", (0..crate::filters::built_in().count()).map(Field::BuiltIn).collect());
            let own = match shelf.above() {
                Some(_) => ("Your filters", std::iter::once(Field::AboveFilters).chain((0..shelf.rows.len()).map(Field::Filter)).collect()),
                None if shelf.rows.is_empty() => ("No filters of your own yet", vec![Field::NoFilters]),
                None => ("Your filters", (0..shelf.rows.len()).map(Field::Filter).collect()),
            };
            vec![built_in, own, ("", vec![Field::Back])]
        }
        Page::Mods => match crate::mods::lock().list.len() {
            0 => vec![("No mods yet", vec![Field::NoMods]), ("", vec![Field::ImportMod, Field::Back])],
            count => vec![("Mods", (0..count).map(Field::Mod).collect()), ("", vec![Field::ImportMod, Field::Back])],
        },
        Page::Adding => {
            let cheats = crate::cheats::lock();
            let (count, not_codes) = cheats.adding.as_ref().map_or((0, 0), |adding| (adding.list.len(), adding.not_codes.len()));
            let mut sections = vec![("Cheats", (0..count).map(Field::Adding).collect())];
            if not_codes > 0 {
                sections.push(("Invalid lines", (0..not_codes).map(Field::NotCode).collect()));
            }
            sections.push(("", vec![Field::Save, Field::Edit, Field::Back]));
            sections
        }
    }
}

/// the same with the fields that do something on this handheld, a section
/// left with none gone.
fn sections(page: Page, profile: &Profile, settings: &Settings) -> Vec<(&'static str, Vec<Field>)> {
    let app = profile.under != Under::Game;
    // with no game there is none to place screens in, to start again or to go back to
    let fits = |field: Field| match field {
        Field::Back | Field::EditLayout | Field::EditControls | Field::Restart => !app,
        Field::Layer => profile.under != Under::AllGames,
        Field::ImportMod => app,
        _ => true,
    };
    every(page, profile, settings)
        .into_iter()
        .filter_map(|(section, fields)| {
            let useful: Vec<Field> = fields.iter().copied().filter(|&field| useful(field, settings) && fits(field)).collect();
            let section = if app && section == RESTART { "" } else { section };
            (!useful.is_empty() || fields.is_empty() && !app).then_some((section, useful))
        })
        .collect()
}

fn fields(page: Page, profile: &Profile, settings: &Settings) -> Vec<Field> {
    sections(page, profile, settings).into_iter().flat_map(|(_, fields)| fields).collect()
}

fn step<T: Copy + PartialEq>(values: &[T], current: T, by: isize) -> T {
    let at = values.iter().position(|&value| value == current).unwrap_or(0) as isize;
    values[(at + by).rem_euclid(values.len() as isize) as usize]
}

fn label(field: Field, settings: &Settings, game: &GameSettings, profile: &Profile) -> (String, String) {
    let (name, value) = match field {
        Field::Layout => {
            let named = LAYOUTS.iter().find(|(layout, swapped, _)| (*layout, *swapped) == (settings.screens.layout, settings.screens.swapped));
            let value = match named {
                Some((.., name)) => name.to_string(),
                None => format!("{}, swapped", LAYOUTS.iter().find(|(layout, ..)| *layout == settings.screens.layout).map_or("", |(.., name)| name)),
            };
            ("Layout", value)
        }
        Field::Aspect => (
            "Aspect ratio",
            match settings.aspect {
                Aspect::Original => "Original",
                Aspect::Integer => "Integer scale",
                Aspect::FourThree => "4:3",
                Aspect::SixteenTen => "16:10",
                Aspect::SixteenNine => "16:9",
                Aspect::Stretch => "Stretch",
                Aspect::Crop => "Crop",
            }
            .into(),
        ),
        Field::Resolution => ("Resolution", if settings.resolution == 1.0 { "Native".into() } else { format!("{}x", settings.resolution) }),
        Field::Smooth => ("Smooth scaling", if settings.smooth { "On" } else { "Off" }.into()),
        Field::Widescreen => ("Widescreen", format!("{:?}", settings.widescreen)),
        Field::Stretch => (
            "Fill the display",
            match settings.stretched {
                Stretch::Off => "Off",
                Stretch::Top => "Top screen",
                Stretch::Bottom => "Bottom screen",
                Stretch::Both => "Both",
            }
            .into(),
        ),
        Field::Interpolate => ("Frame interpolation", ON_OFF[settings.interpolation as usize].into()),
        Field::TextSize => ("Text size", format!("{:?}", settings.text_size)),
        Field::ShowFps => ("Show fps", if settings.show_fps { "On" } else { "Off" }.into()),
        Field::ShowClock => ("Clock and battery", if settings.show_clock { "On" } else { "Off" }.into()),
        Field::ShowBuilding => ("Shader popup", if settings.show_building { "On" } else { "Off" }.into()),
        Field::ShowSaving => ("Saving popup", if settings.show_saving { "On" } else { "Off" }.into()),
        Field::Rotation => {
            let rotation = match settings.rotation {
                Rotation::Auto => "Auto",
                Rotation::Clockwise => "Clockwise",
                Rotation::CounterClockwise => "Counter clockwise",
                Rotation::UpsideDown => "180",
                Rotation::Off => "Off",
            };
            ("Rotation", rotation.into())
        }
        Field::FrameCap => ("Frame cap", match frame_cap(game, settings) {
            crate::settings::UNLIMITED => "Unlimited".into(),
            cap => format!("{cap} fps"),
        }),
        Field::FastForward => ("Fast forward speed", match crate::pacing::fast_speed(settings.fast_forward) {
            Some(speed) => format!("{speed}x"),
            None => "Unlimited".into(),
        }),
        Field::Power => ("Power", format!("{:?}", game.power(settings))),
        Field::Option(index) => {
            let option = &profile.options[index];
            let on = game.options.get(&option.name).copied().unwrap_or(option.default);
            return (option.name.clone(), option.values[on as usize].clone());
        }
        Field::TouchSpeed => ("Touch cursor speed", format!("{:?}", settings.touch_speed)),
        Field::Cursor => ("Touch cursor", format!("{:?}", settings.cursor)),
        Field::Buttons => ("A/B layout", format!("{:?}", settings.buttons)),
        Field::LeftStick => (
            "Left stick",
            match settings.left_stick {
                Stick::CirclePad => "Circle pad",
                Stick::Dpad => "D-pad",
                Stick::Touch => "Touch cursor",
                Stick::CStick => "C-stick",
                Stick::Off => "Off",
            }
            .into(),
        ),
        Field::Dpad => {
            let dpad = match settings.dpad {
                Dpad::Dpad => "D-pad",
                Dpad::CirclePad => "Circle pad",
                Dpad::Touch => "Touch cursor",
            };
            ("D-pad", dpad.into())
        }
        Field::RightStick => (
            "Right stick",
            match settings.right_stick {
                RightStick::Cursor => "Touch cursor",
                RightStick::CStick => "C-stick",
                RightStick::CirclePad => "Circle pad",
                RightStick::Dpad => "D-pad",
                RightStick::Off => "Off",
            }
            .into(),
        ),
        Field::Invert(which) => (
            "Invert",
            match if which == 0 { settings.left_invert } else { settings.right_invert } {
                Invert::Off => "Off",
                Invert::X => "X axis",
                Invert::Y => "Y axis",
                Invert::Both => "Both",
            }
            .into(),
        ),
        Field::DeadZone(which) => ("Dead zone", format!("{}%", if which == 0 { settings.left_dead_zone } else { settings.right_dead_zone })),
        Field::ReverseTiltX => ("Reverse tilt X", if settings.reverse_tilt_x { "On" } else { "Off" }.into()),
        Field::ReverseTiltY => ("Reverse tilt Y", if settings.reverse_tilt_y { "On" } else { "Off" }.into()),
        Field::TouchControls => ("Touch controls", if settings.touch_controls { "On" } else { "Off" }.into()),
        Field::TouchSolid => ("Controls opacity", format!("{}%", settings.touch_solid)),
        Field::EditControls => ("Edit touch controls", "→".into()),
        Field::EditLayout => ("Edit layout", "→".into()),
        Field::BuiltIn(index) => {
            let name = crate::filters::built_in().nth(index).unwrap_or_default();
            return (crate::filters::title(name), if settings.screens.filter == name { "Selected" } else { "" }.into());
        }
        Field::Filter(index) => {
            let shelf = crate::filters::lock();
            let Some(row) = shelf.rows.get(index) else { return Default::default() };
            let value = match row {
                crate::filters::Row::Folder(_) => "→",
                crate::filters::Row::Filter(path) if zakuro_gpu::filter_failed(path) => "Not supported",
                crate::filters::Row::Filter(path) if settings.screens.filter == *path => "Selected",
                crate::filters::Row::Filter(_) => "",
            };
            return (row.name(), value.into());
        }
        Field::AboveFilters => ("Previous folder", String::new()),
        Field::NoFilters => ("How to add filters", String::new()),
        Field::OwnScreens => ("Save for this game", if game.screens.is_some() { "On" } else { "Off" }.into()),
        Field::SetDefault => ("Set as default", if settings.screens == settings.default_screens() { "Saved" } else { "" }.into()),
        Field::SmallCorner => (
            "Small screen position",
            match settings.screens.small_corner {
                Corner::TopRight => "Top right",
                Corner::TopLeft => "Top left",
                Corner::BottomRight => "Bottom right",
                Corner::BottomLeft => "Bottom left",
            }
            .into(),
        ),
        Field::SmallSize => ("Small screen size", format!("{}%", settings.screens.small_size)),
        Field::SmallSolid => ("Small screen opacity", format!("{}%", settings.screens.small_solid)),
        Field::Resume => ("Resume", String::new()),
        Field::StateSlot => ("State slot", String::new()),
        Field::SaveState => ("Save state", String::new()),
        Field::LoadState => ("Load state", String::new()),
        Field::Reset => ("Reset", String::new()),
        Field::Quit => ("Quit", String::new()),
        Field::Toggle(index) => {
            let (name, setting, values, _) = TOGGLES[index];
            let mut advanced = Advanced::of(game, profile);
            return (name.to_owned(), values[*setting(&mut advanced) as usize].to_owned());
        }
        Field::FrameSkip => {
            let skip = Advanced::of(game, profile).frame_skip;
            ("Frame skip", if skip == 0 { "Off".into() } else { format!("Up to {skip}") })
        }
        Field::Language => ("Language", LANGUAGES.get(game.language as usize).copied().unwrap_or("?").into()),
        Field::Region => ("Region", REGIONS.get(game.region as usize).copied().unwrap_or("?").into()),
        Field::Name => ("Your name", settings.name.clone()),
        Field::PlayCoins => ("Play Coins", play_coins(settings).to_string()),
        Field::Wireless => ("Local wireless", if settings.local_wireless { "On" } else { "Off" }.into()),
        Field::WirelessStatus => ("Status", wireless_status(settings)),
        Field::Port => ("Port", settings.wireless_port.to_string()),
        Field::Room => ("Room", ["Off", "Join", "Host"][settings.room as usize].into()),
        Field::RoomAddress if settings.room == RoomMode::Host => ("Address", zakuro_core::room::local_address().map_or("None".into(), |address| address.to_string())),
        Field::RoomAddress => ("Address", if settings.room_address.is_empty() { "None".into() } else { settings.room_address.clone() }),
        Field::RoomPassword => ("Password", if settings.room_password.is_empty() { "None" } else { "Set" }.into()),
        Field::RoomStatus => ("Status", WIRELESS.lock().unwrap_or_else(PoisonError::into_inner).online.clone().unwrap_or_else(|| "Off".into())),
        Field::Peer(index) => return (settings.wireless_peers.get(index).cloned().unwrap_or_default(), String::new()),
        Field::Found(index) => {
            let player = WIRELESS.lock().unwrap_or_else(PoisonError::into_inner).found.get(index).cloned();
            return player.map(|player| (shown_name(&player.name), player.game)).unwrap_or_default();
        }
        Field::NoPlayers => ("Nobody nearby", String::new()),
        Field::Favorite(index) => return (settings.favorites.get(index).map(|player| shown_name(&player.name)).unwrap_or_default(), "Not nearby".into()),
        Field::Blocked(index) => return (settings.blocked.get(index).map(|player| shown_name(&player.name)).unwrap_or_default(), String::new()),
        Field::Player => {
            let (mac, name) = chosen().unwrap_or_default();
            return (shown_name(&name), nearby(mac).map_or("Not nearby".into(), |player| player.game));
        }
        Field::Invite => ("Invite", String::new()),
        Field::Favorited => ("Favorite", if chosen().is_some_and(|(mac, _)| settings.favorites.iter().any(|player| player.id == mac_string(&mac))) { "Yes" } else { "No" }.into()),
        Field::Kick => ("Kick", String::new()),
        Field::Session(index) => {
            return match DOWNLOAD.lock().unwrap_or_else(PoisonError::into_inner).sessions.get(index) {
                Some((session, _)) => (session.title.clone(), session.player.clone()),
                None => Default::default(),
            };
        }
        Field::NoSessions => ("Nobody is hosting", String::new()),
        Field::NoRom => return (ROM.get().cloned().unwrap_or_default(), String::new()),
        Field::Joining => {
            let download = DOWNLOAD.lock().unwrap_or_else(PoisonError::into_inner);
            let state = match (download.fetch, download.state) {
                (Fetch::Asking, _) => "Asking the host".into(),
                (Fetch::Getting(done, size), _) => format!("Downloading {}%", done * 100 / size.max(1)),
                (_, Download::Joining) => "Joining".into(),
                (_, Download::Joined) => "Waiting for the host".into(),
                _ => "Starting".into(),
            };
            return (download.joined.clone(), state);
        }
        Field::Leave if DOWNLOAD.lock().unwrap_or_else(PoisonError::into_inner).fetch != Fetch::None => ("Cancel", String::new()),
        Field::Leave => ("Leave", String::new()),
        Field::Accept => {
            let download = DOWNLOAD.lock().unwrap_or_else(PoisonError::into_inner);
            let Fetch::Offer(size) = download.fetch else { return Default::default() };
            return (format!("Download {}", download.joined), format!("{} MB", size.div_ceil(1_000_000)));
        }
        Field::Block => ("Block", String::new()),
        Field::AddPeer => ("Add player", String::new()),
        Field::Identity => ("This device", settings.wireless_mac.as_deref().map_or("", |mac| mac.get(9..).unwrap_or(mac)).into()),
        Field::Amiibo => ("amiibo", crate::amiibo::label()),
        Field::Renderer => ("Graphics API", if settings.renderer(defaults()) == Renderer::Vulkan { "Vulkan" } else { "OpenGL ES" }.into()),
        Field::GlDriver => ("GPU driver", if settings.carried_gl { "Built in" } else { "System" }.into()),
        Field::GpuDriver => {
            let driver = settings.gpu_driver(defaults());
            ("GPU driver", drivers().iter().find(|(name, _)| name == driver).map_or_else(|| driver.to_owned(), |(_, label)| label.clone()))
        }
        Field::ImportDriver => {
            let value = match picked().0 {
                Picked::Nothing | Picked::Picking => "",
                Picked::Installing => "Installing",
                Picked::Installed(_) => "Installed",
                Picked::NotDriver => "Not a driver",
                Picked::Failed => "Failed",
            };
            ("Import driver", value.into())
        }
        Field::Restart => ("Restart game", String::new()),
        Field::SaveReport => ("Save report", String::new()),
        Field::Compatible => {
            let now = Advanced::of(game, profile);
            ("Most compatible", if now.clone().compatible() == now { "On".into() } else { String::new() })
        }
        Field::Defaults | Field::Usual => ("Reset to defaults", String::new()),
        Field::ImportMod => ("Import mod", "→".into()),
        Field::DownloadPlay => ("Download Play", "→".into()),
        Field::Back => ("Back", String::new()),
        Field::Open(page) => {
            let name = match page {
                Page::Advanced => "Advanced settings",
                page => page.heading().0,
            };
            let value = match page {
                Page::Buttons if !game.buttons.is_empty() || !settings.mapping.is_empty() => "Changed →".into(),
                Page::Shortcuts if !settings.shortcuts.is_empty() => "Changed →".into(),
                Page::Cheats => match crate::cheats::lock().list.iter().filter(|cheat| cheat.enabled).count() {
                    0 => "→".into(),
                    on => format!("{on} on →"),
                },
                Page::Filters => format!("{} →", crate::filters::title(&settings.screens.filter)),
                Page::Mods => match crate::mods::lock().on() {
                    0 => "→".into(),
                    on => format!("{on} on →"),
                },
                _ => "→".into(),
            };
            (name, value)
        }
        Field::Map(index) => return (MAPPED[index].1.to_owned(), mapped(index, settings, game, false).0),
        Field::Unmap => ("Reset to defaults", String::new()),
        Field::Layer => ("Apply to", "This game".into()),
        Field::Shortcut(index) => return (SHORTCUTS[index].0.to_owned(), shortcut(index, settings).0),
        Field::Unbind => ("Reset to defaults", String::new()),
        Field::Cheat(index) => {
            let cheats = crate::cheats::lock();
            let Some(cheat) = cheats.list.get(index) else { return Default::default() };
            let value = match (cheat.enabled, cheats.writes_code(index)) {
                (on, false) => ON_OFF[on as usize].to_owned(),
                (on, true) => format!("{}, no effect", ON_OFF[on as usize]),
            };
            return (cheat.name.clone(), value);
        }
        Field::Import => {
            let cheats = crate::cheats::lock();
            let value = match cheats.imported {
                None => cheats.file_name(),
                Some(crate::cheats::Imported::Nothing) => "Not found".into(),
                Some(crate::cheats::Imported::Added(0)) => "No new cheats".into(),
                Some(crate::cheats::Imported::Added(added)) => format!("{added} added"),
                Some(crate::cheats::Imported::Unsaved(_)) => "Save failed".into(),
            };
            ("Import cheats", value)
        }
        Field::NoCheats => ("Cheat folder", crate::cheats::lock().folder()),
        Field::Mod(index) => {
            let mods = crate::mods::lock();
            let Some(found) = mods.list.get(index) else { return Default::default() };
            return (found.name.clone(), ON_OFF[found.on as usize].to_owned());
        }
        Field::NoMods => ("Mod folder", crate::mods::lock().folder.clone()),
        Field::Add => {
            let value = match crate::cheats::lock().added {
                None => String::new(),
                Some(crate::cheats::Imported::Added(0) | crate::cheats::Imported::Nothing) => "No new cheats".into(),
                Some(crate::cheats::Imported::Added(added)) => format!("{added} added"),
                Some(crate::cheats::Imported::Unsaved(_)) => "Save failed".into(),
            };
            ("Add cheats", value)
        }
        Field::Adding(index) => {
            let cheats = crate::cheats::lock();
            let Some(cheat) = cheats.adding.as_ref().and_then(|adding| adding.list.get(index)) else { return Default::default() };
            let value = match (cheats.goes_in(index), cheat.codes.len()) {
                (false, _) => "Duplicate".into(),
                (true, 1) => "1 line".into(),
                (true, lines) => format!("{lines} lines"),
            };
            return (cheat.name.clone(), value);
        }
        Field::NotCode(index) => return (crate::cheats::lock().adding.as_ref().and_then(|adding| adding.not_codes.get(index).cloned()).unwrap_or_default(), String::new()),
        Field::Save => ("Add", crate::cheats::lock().summary()),
        Field::Edit => ("Edit", String::new()),
    };
    (name.to_owned(), value)
}

fn change(field: Field, by: isize, settings: &mut Settings, game: &mut GameSettings, profile: &Profile) {
    match field {
        Field::Layout => {
            let at = LAYOUTS.iter().position(|(layout, swapped, _)| (*layout, *swapped) == (settings.screens.layout, settings.screens.swapped));
            let at = at.or_else(|| LAYOUTS.iter().position(|(layout, ..)| *layout == settings.screens.layout)).unwrap_or(0) as isize;
            let (layout, swapped, _) = LAYOUTS[(at + by).rem_euclid(LAYOUTS.len() as isize) as usize];
            (settings.screens.layout, settings.screens.swapped) = (layout, swapped);
        }
        Field::Aspect => settings.aspect = step(&Aspect::ALL, settings.aspect, by),
        // one saved between them, as 1.5, steps to the whole one that way
        Field::Resolution if !RESOLUTIONS.contains(&settings.resolution) => settings.resolution = if by > 0 { settings.resolution.ceil() } else { settings.resolution.floor() },
        Field::Resolution => settings.resolution = step(&RESOLUTIONS, settings.resolution, by),
        Field::Smooth => settings.smooth = !settings.smooth,
        Field::Widescreen => settings.widescreen = step(&[Widescreen::Auto, Widescreen::On, Widescreen::Off], settings.widescreen, by),
        Field::BuiltIn(index) => settings.screens.filter = crate::filters::built_in().nth(index).unwrap_or_default().to_owned(),
        Field::Filter(index) => {
            let row = crate::filters::lock().rows.get(index).cloned();
            if let Some(crate::filters::Row::Filter(path)) = row {
                settings.screens.filter = path;
            }
        }
        // on keeps them for this game, off goes back to the default
        Field::OwnScreens if game.screens.is_some() => (game.screens, settings.screens) = (None, settings.default_screens()),
        Field::OwnScreens => game.screens = Some(settings.screens.clone()),
        Field::SetDefault => (game.screens, settings.default_screens) = (None, Some(settings.screens.clone())),
        Field::SmallCorner => settings.screens.small_corner = step(&Corner::ALL, settings.screens.small_corner, by),
        Field::SmallSize => settings.screens.small_size = step(&[20, 25, 30, 35, 40, 45, 50], settings.screens.small_size, by),
        Field::TouchSolid => settings.touch_solid = step(&[10, 20, 40, 60, 80, 100], settings.touch_solid, by),
        Field::SmallSolid => settings.screens.small_solid = step(&[25, 50, 75, 100], settings.screens.small_solid, by),
        Field::Stretch => {
            let at = Stretch::ALL.iter().position(|&stretch| stretch == settings.stretched).unwrap_or(0) as isize;
            settings.stretched = Stretch::ALL[(at + by).rem_euclid(Stretch::ALL.len() as isize) as usize];
        }
        Field::Interpolate => settings.interpolation = !settings.interpolation,
        Field::TextSize => settings.text_size = step(&[TextSize::Normal, TextSize::Large], settings.text_size, by),
        Field::ShowFps => settings.show_fps = !settings.show_fps,
        Field::ShowClock => settings.show_clock = !settings.show_clock,
        Field::ShowBuilding => settings.show_building = !settings.show_building,
        Field::ShowSaving => settings.show_saving = !settings.show_saving,
        Field::Wireless => {
            settings.local_wireless = !settings.local_wireless;
            if settings.wireless_mac.is_none() {
                change(Field::Identity, by, settings, game, profile);
            }
        }
        Field::Port => settings.wireless_port = (settings.wireless_port as isize + by).clamp(1024, 65528) as u16,
        Field::Room => {
            settings.room = step(&[RoomMode::Off, RoomMode::Join, RoomMode::Host], settings.room, by);
            if settings.room != RoomMode::Off && !settings.local_wireless {
                change(Field::Wireless, by, settings, game, profile);
            }
        }
        Field::Peer(index) if index < settings.wireless_peers.len() => _ = settings.wireless_peers.remove(index),
        Field::Favorited => {
            if let Some(picked) = chosen() {
                let kept = !settings.favorites.iter().any(|player| player.id == mac_string(&picked.0));
                keep(&mut settings.favorites, &picked, kept);
            }
        }
        Field::Block => {
            if let Some(picked) = chosen() {
                keep(&mut settings.favorites, &picked, false);
                keep(&mut settings.blocked, &picked, true);
            }
        }
        Field::Blocked(index) if index < settings.blocked.len() => _ = settings.blocked.remove(index),
        Field::Identity => settings.wireless_mac = Some(zakuro_core::wireless::mac_string(&zakuro_core::wireless::new_mac())),
        Field::Rotation => settings.rotation = step(&[Rotation::Auto, Rotation::Clockwise, Rotation::CounterClockwise, Rotation::UpsideDown, Rotation::Off], settings.rotation, by),
        Field::FrameCap => game.frame_cap = Some(step(&crate::pacing::caps(zakuro_gpu::refresh_rate()), frame_cap(game, settings), by)),
        Field::FastForward => settings.fast_forward = step(&crate::pacing::FAST_SPEEDS, settings.fast_forward, by),
        Field::Power => game.power = Some(step(&[Power::Saver, Power::Balanced, Power::Performance], game.power(settings), by)),
        Field::Option(index) => {
            let option = &profile.options[index];
            let on = game.options.get(&option.name).copied().unwrap_or(option.default);
            game.options.insert(option.name.clone(), !on);
        }
        Field::TouchSpeed => settings.touch_speed = step(&[Speed::Slow, Speed::Normal, Speed::Fast], settings.touch_speed, by),
        Field::Cursor => settings.cursor = step(&[Cursor::Auto, Cursor::Shown, Cursor::Hidden], settings.cursor, by),
        Field::Buttons => settings.buttons = step(&[Buttons::Nintendo, Buttons::Xbox], settings.buttons, by),
        Field::LeftStick => settings.left_stick = step(&[Stick::CirclePad, Stick::Dpad, Stick::Touch, Stick::CStick, Stick::Off], settings.left_stick, by),
        Field::Dpad => settings.dpad = step(&[Dpad::Dpad, Dpad::CirclePad, Dpad::Touch], settings.dpad, by),
        Field::RightStick => settings.right_stick = step(&[RightStick::Cursor, RightStick::CStick, RightStick::CirclePad, RightStick::Dpad, RightStick::Off], settings.right_stick, by),
        Field::Invert(which) => {
            let invert = if which == 0 { &mut settings.left_invert } else { &mut settings.right_invert };
            *invert = step(&[Invert::Off, Invert::X, Invert::Y, Invert::Both], *invert, by);
        }
        Field::DeadZone(which) => {
            let dead = if which == 0 { &mut settings.left_dead_zone } else { &mut settings.right_dead_zone };
            *dead = step(&DEAD_ZONES, *dead, by);
        }
        Field::ReverseTiltX => settings.reverse_tilt_x = !settings.reverse_tilt_x,
        Field::ReverseTiltY => settings.reverse_tilt_y = !settings.reverse_tilt_y,
        Field::TouchControls => settings.touch_controls = !settings.touch_controls,
        Field::Toggle(index) => {
            let mut advanced = Advanced::of(game, profile);
            let setting = (TOGGLES[index].1)(&mut advanced);
            *setting = !*setting;
            game.advanced = Some(advanced);
        }
        Field::FrameSkip => {
            let mut advanced = Advanced::of(game, profile);
            advanced.frame_skip = step(&[0, 1, 2, 3], advanced.frame_skip, by);
            game.advanced = Some(advanced);
        }
        Field::Language => game.language = (game.language as isize + by).rem_euclid(LANGUAGES.len() as isize) as u8,
        Field::Region => game.region = (game.region as isize + by).rem_euclid(REGIONS.len() as isize) as u8,
        Field::PlayCoins => {
            // tens, from 0 to 300
            let coins = play_coins(settings) as isize;
            let coins = if by > 0 { coins / 10 * 10 + 10 } else { (coins + 9) / 10 * 10 - 10 };
            settings.play_coins = Some(coins.clamp(0, 300) as u16);
        }
        Field::Amiibo => crate::amiibo::step(by),
        Field::Renderer if !takes_vulkan(settings) => {}
        Field::Renderer => settings.renderer = Some(step(&[Renderer::Gles, Renderer::Vulkan], settings.renderer(defaults()), by)),
        Field::GpuDriver => settings.gpu_driver = Some(step(&drivers().iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), settings.gpu_driver(defaults()), by).to_owned()),
        Field::GlDriver => settings.carried_gl = !settings.carried_gl,
        Field::Compatible => game.advanced = Some(Advanced::compatible(Advanced::of(game, profile))),
        Field::Defaults => game.advanced = None,
        Field::Usual if profile.under == Under::AllGames => {
            let usual = Settings::default();
            (settings.default_screens, settings.screens) = (None, usual.default_screens());
            (settings.aspect, settings.widescreen, settings.resolution, settings.smooth) = (usual.aspect, usual.widescreen, usual.resolution, usual.smooth);
            (settings.stretched, settings.interpolation, settings.rotation) = (usual.stretched, usual.interpolation, usual.rotation);
            settings.text_size = usual.text_size;
            (settings.show_fps, settings.show_clock, settings.show_building, settings.show_saving) = (usual.show_fps, usual.show_clock, usual.show_building, usual.show_saving);
        }
        Field::Usual => {
            let (buttons, cheats) = (std::mem::take(&mut game.buttons), std::mem::take(&mut game.cheats));
            *game = GameSettings { language: game.language, region: game.region, buttons, cheats, flat: game.flat, ..GameSettings::default() };
            settings.screens = settings.default_screens();
        }
        Field::Map(index) => map_step(&mut game.buttons, MAPPED[index].0, by),
        Field::Unmap => game.buttons.clear(),
        Field::Unbind => settings.shortcuts.clear(),
        Field::Cheat(index) => crate::cheats::lock().switch(index),
        Field::Mod(index) => crate::mods::lock().switch(index),
        Field::Import => {
            crate::cheats::lock().import();
        }
        Field::NoCheats | Field::NoMods | Field::Add | Field::Adding(_) | Field::NotCode(_) | Field::Save | Field::Edit | Field::ImportDriver | Field::WirelessStatus | Field::Peer(_) | Field::AddPeer | Field::RoomAddress | Field::RoomPassword | Field::RoomStatus => {}
        Field::Found(_) | Field::NoPlayers | Field::Favorite(_) | Field::Blocked(_) | Field::Player | Field::Invite | Field::Kick | Field::Session(_) | Field::NoSessions | Field::NoRom | Field::Joining | Field::Leave | Field::Accept => {}
        Field::ImportMod | Field::DownloadPlay => {}
        Field::Resume | Field::StateSlot | Field::SaveState | Field::LoadState | Field::Reset | Field::Quit | Field::Restart | Field::SaveReport | Field::Back | Field::EditControls | Field::EditLayout | Field::AboveFilters | Field::NoFilters | Field::Name | Field::Open(_) | Field::Layer | Field::Shortcut(_) => {}
    }
    settings.keep_screens(game);
}

/// what the help under the list says about a field.
fn help(field: Field, profile: &Profile) -> &str {
    match field {
        Field::Layout => "How the screens are arranged.",
        Field::Aspect => "Screen shape: original, integer scale, 4:3, 16:10, 16:9, stretch or crop.",
        Field::Resolution => "Internal resolution. Higher is sharper but heavier. Needs a restart.",
        Field::Smooth => "Smooths the image when scaling. Off is sharper, pixels may be uneven.",
        Field::Widescreen => "More 3D at the sides, or above and below on 4:3, the HUD stretched. Auto: on for wide screens. From next start.",
        Field::Stretch => "On two displays, stretches each screen to fill its display.",
        Field::Interpolate => "Adds in-between frames. Under a cap of 60, fills up to 60.",
        Field::TextSize => "How large the text in the menus is.",
        Field::ShowFps => "Shows fps and temperatures.",
        Field::ShowClock => "Shows battery and time in the bottom left.",
        Field::ShowBuilding => "Shows a notice while shaders build.",
        Field::ShowSaving => "Shows a notice while the game saves, so you don't power off.",
        Field::Rotation => "Rotates the picture for sideways screens. Needs a restart.",
        Field::FrameCap if profile.under == Under::AllGames => "Max fps. Lower saves battery and runs cooler.",
        Field::FrameCap => "Max fps for this game. Lower saves battery and runs cooler.",
        Field::FastForward => "Game speed while fast forwarding.",
        Field::Power if profile.under == Under::AllGames => "CPU and GPU speed. Saver lasts longest, Performance is fastest.",
        Field::Power => "CPU and GPU speed for this game. Saver lasts longest, Performance is fastest.",
        Field::Option(index) => &profile.options[index].help,
        Field::TouchSpeed => "How fast the stick moves the touch cursor.",
        Field::Cursor => "Touch cursor visibility. Auto shows it only while it moves on two screens.",
        Field::Buttons => "Nintendo or Xbox face button layout.",
        Field::LeftStick => "What the left stick controls. Off leaves it to button bindings.",
        Field::Dpad => "What the d-pad controls. A shortcut switches it in game.",
        Field::RightStick => "What the right stick controls. A shortcut switches it in game.",
        Field::Invert(_) => "Inverts this stick's axes.",
        Field::DeadZone(_) => "Ignores small stick movement. Raise it if the stick drifts.",
        Field::ReverseTiltX => "Inverts left-right tilt (L2 + right stick, or the Tilt pad).",
        Field::ReverseTiltY => "Inverts up-down tilt (L2 + right stick, or the Tilt pad).",
        Field::TouchControls => "On-screen buttons. Hidden while a gamepad is in use.",
        Field::TouchSolid => "How solid the on-screen buttons look.",
        Field::EditLayout => "Move and resize both screens.",
        Field::BuiltIn(0) => "No filter.",
        Field::BuiltIn(1) => "The lines between a handheld screen's pixels.",
        Field::BuiltIn(_) => "The dark lines of an old TV.",
        Field::Filter(_) => "Some are slow on handhelds, watch the fps counter.",
        Field::AboveFilters => "Goes back one folder. B does the same.",
        Field::NoFilters if cfg!(target_os = "android") => "Import filters in the app: Settings > Display.",
        Field::NoFilters => "Put RetroArch's .glslp, .slangp, .glsl or .slang files in the filters folder, beside games.",
        Field::OwnScreens => "On keeps this game's own layout and filter. Off uses the default.",
        Field::SetDefault => "Uses this layout and filter in every game without its own.",
        Field::SmallCorner => "Where the small screen goes.",
        Field::SmallSize => "The small screen's size.",
        Field::SmallSolid => "Lower shows more of the game behind it.",
        Field::EditControls => "Add, remove, move and resize controls for this orientation.",
        Field::Resume => "Return to the game.",
        Field::StateSlot => "Experimental. The slot Save state and Load state use.",
        Field::SaveState => "Experimental. Saves the game exactly as it is now in the slot.",
        Field::LoadState => "Experimental. Goes back to the state in the slot. Unsaved progress is lost.",
        Field::Reset => "Restart the game from the beginning.",
        Field::Quit => if cfg!(target_os = "android") { "Return to the game list." } else { "Return to EmulationStation." },
        Field::Toggle(index) => TOGGLES[index].3,
        Field::FrameSkip => "Skips up to this many frames when the GPU falls behind. Off is smoother.",
        Field::Language => "System language reported to the game.",
        Field::Region => "System region reported to the game.",
        Field::Name => "Console and Mii name for all games. Existing saves keep theirs.",
        Field::PlayCoins => "Play Coins for all games, 0 to 300. Some games need a restart.",
        Field::Wireless => "Local play with devices on the same network.",
        Field::WirelessStatus => "What local wireless is doing now.",
        Field::Port => "Devices that play together use the same port.",
        Field::Room => "Play through an Azahar room, joined or hosted here.",
        Field::RoomAddress => "The room's address, like 192.168.1.20 or host:24872.",
        Field::RoomPassword => "The room's password, if it has one.",
        Field::RoomStatus => "What the room connection is doing now.",
        Field::Peer(_) => "A player broadcasts don't reach. A removes it.",
        Field::Found(_) => "Playing now. A to invite, favorite or block.",
        Field::NoPlayers => "Players with multiplayer on show up here.",
        Field::Favorite(_) => "A favorite who isn't nearby now.",
        Field::Blocked(_) => "Can't see or join your games. A unblocks.",
        Field::Player => "The game they're playing.",
        Field::Invite => "Asks them to play this game.",
        Field::Favorited => "Keeps them in Favorites.",
        Field::Kick => "Sends them out of your game.",
        Field::Session(_) => "Hosting Download Play. A to join.",
        Field::NoSessions => "Games hosting Download Play show up here.",
        Field::NoRom => "Put the game's ROM there and start it again.",
        Field::Joining => "The game starts when the host starts it.",
        Field::Leave => "Back to the list.",
        Field::Accept => "Deleted once you stop playing.",
        Field::Block => "They can't see or join your games.",
        Field::AddPeer => "An address broadcasts don't reach, like 192.168.1.20.",
        Field::Identity => "This device's address in local play. A makes a new one.",
        Field::Amiibo => "Puts an amiibo on the reader. Add .bin dumps to the amiibo folder.",
        Field::Renderer if !zakuro_gpu::vulkan_usable() => "Vulkan doesn't run on this device.",
        Field::Renderer => "Vulkan may be faster on some devices. Needs a restart.",
        Field::GpuDriver => "Vulkan driver to use. Needs a restart.",
        Field::GlDriver => "OpenGL ES driver to use. Needs a restart.",
        Field::ImportDriver => "Pick a driver .zip or .so file.",
        Field::Restart => "Restart the game to apply settings that need it.",
        Field::SaveReport => "Saves what a bug report needs to report.txt in the Pocket Native folder.",
        Field::Compatible => "Turns off all speed hacks, then restart. If it helps, turn them back on one by one.",
        Field::Defaults => "Resets this game's advanced settings and frame skipping. Frame cap and power stay.",
        Field::Back => "Previous page.",
        Field::Open(page) => match page {
            Page::Main => "",
            Page::Settings => "Display, overlay and speed.",
            Page::Device => "Touch controls, touch cursor, Play Coins and graphics.",
            Page::Controls => "Buttons, sticks, shortcuts and tilt.",
            Page::Multiplayer => "Local wireless and players.",
            Page::Game => "Game options, amiibo, cheats and mods.",
            Page::Advanced => "Per-game tweaks for speed and compatibility.",
            Page::Hacks => "Speed hacks. Turn them off first if a game looks wrong.",
            Page::Graphics => "GPU and shader options for glitches and stutter.",
            Page::Cpu => "CPU, cores and timing.",
            Page::Loading => "Timing and startup options.",
            Page::System => "Language, region, name and New 3DS mode.",
            Page::Buttons => "Remap 3DS buttons, for this game or all games.",
            Page::Sticks => "Stick assignment, invert and dead zone.",
            Page::Shortcuts => "Shortcuts for the menu, quitting, screens, sticks and fast forward.",
            Page::Cheats => "Turn cheats on or off, or import more.",
            Page::Adding | Page::Player | Page::DownloadPlay | Page::NoRom | Page::OneGame => "",
            Page::Mods => "Turn mods on or off.",
            Page::Filters => "A look for the screens, or one of your own.",
        },
        Field::Map(_) => "A to bind, X to clear. Dimmed means inherited.",
        Field::Unmap => "Restores the default bindings.",
        Field::Layer => "Edit bindings for this game only, or for all games.",
        Field::Shortcut(index) => SHORTCUTS[index].1,
        Field::Unbind => "Restores the default shortcuts.",
        Field::Cheat(index) if crate::cheats::lock().writes_code(index) => "Patches game code, which Pocket Native can't apply.",
        Field::Cheat(index) if crate::cheats::lock().builds_code(index) => CODE_HELP,
        Field::Cheat(_) => "Some cheats only work while a button is held.",
        Field::Import => "Adds new cheats from this file in the cheats folder.",
        Field::NoCheats => "Put Citra or Azahar cheat files here, named by title ID, then import.",
        Field::Mod(index) if crate::mods::lock().list.get(index).is_some_and(|found| found.code) => if crate::cheats::lock().live { LIVE_CODE_HELP } else { CODE_HELP },
        Field::Mod(_) => "Applies when the game restarts.",
        Field::Usual if profile.under == Under::AllGames => "Resets everything on this page.",
        Field::Usual => "Resets this game's settings. Button mapping and cheats stay.",
        Field::ImportMod => "Pick a mod's folder, with a romfs folder, code.ips or code.bps in it.",
        Field::DownloadPlay => "Plays a game someone nearby shares.",
        Field::NoMods => "Put each mod in its own folder here, with its romfs folder inside.",
        Field::Add => "Type or paste Gateway codes.",
        Field::Adding(index) if !crate::cheats::lock().goes_in(index) => "Name already used, skipped.",
        Field::Adding(_) => "New cheat, starts off.",
        Field::NotCode(_) => "Not a valid code, skipped.",
        Field::Save => "Add these cheats. They start off.",
        Field::Edit => "Back to the codes.",
    }
}

/// the dead zones a stick can have, in percent of its travel.
const DEAD_ZONES: [u32; 8] = [0, 5, 8, 11, 15, 20, 25, 30];

/// the shortcuts as the page names them, and their help.
const SHORTCUTS: [(&str, &str); 9] = [
    ("Open the menu", "Opens this menu. Tapping FN always works too."),
    ("Quit", "Quits at once. Unsaved progress is lost."),
    ("Swap screens", "Swaps the top and bottom screens. A single button works on a tap."),
    ("One big screen", "Toggles between both screens and one big screen."),
    ("Next layout", "Cycles through screen layouts."),
    ("D-pad mode", "Switches the d-pad between d-pad, circle pad and touch cursor."),
    ("Right stick mode", "Switches the right stick between touch cursor and C-stick."),
    ("Show fps", "Toggles the fps counter."),
    ("Fast forward", "Toggles fast forward."),
];

/// the key a mapping row shows, the key pressing it now, and whether it is
/// set in the mapping it edits rather than come from under it.
fn mapped(index: usize, settings: &Settings, game: &GameSettings, all_games: bool) -> (String, bool) {
    let name = MAPPED[index].0;
    let cursor = input::cursor_mode(settings);
    let (key, set) = if all_games {
        (input::bound(index, settings, &BTreeMap::new(), cursor), settings.mapping.contains_key(name))
    } else {
        (input::bound(index, settings, &game.buttons, cursor), game.buttons.contains_key(name))
    };
    (key.and_then(input::name).unwrap_or("Off").to_owned(), set)
}

/// the game's cap as one the menu has: one the display can't show is the
/// fastest it can.
fn frame_cap(game: &GameSettings, settings: &Settings) -> u32 {
    cap_among(game.frame_cap(settings), &crate::pacing::caps(zakuro_gpu::refresh_rate()))
}

fn cap_among(cap: u32, caps: &[u32]) -> u32 {
    if caps.contains(&cap) { cap } else { caps.iter().copied().filter(|&shown| shown <= cap).max().unwrap_or(cap) }
}

/// a shortcut's combos as its row shows them, and whether they were changed.
fn shortcut(index: usize, settings: &Settings) -> (String, bool) {
    let combos = input::combos(settings, Shortcut::ALL[index], input::osh_pb());
    let shown = if combos.is_empty() { "Off".into() } else { combos.iter().map(|combo| input::combo_name(combo)).collect::<Vec<_>>().join(", ") };
    (shown, settings.shortcuts.contains_key(Shortcut::ALL[index].name()))
}

/// a 3DS input's key stepped through the handheld's, from unset to off.
fn map_step(map: &mut BTreeMap<String, Key>, name: &str, by: isize) {
    let choices: Vec<Option<Key>> = std::iter::once(None).chain(input::keys().map(Some)).chain([Some(Key::Off)]).collect();
    match step(&choices, map.get(name).copied(), by) {
        Some(key) => map.insert(name.to_owned(), key),
        None => map.remove(name),
    };
}

/// a 3DS input's key turned off, or unset when it was off.
fn map_clear(map: &mut BTreeMap<String, Key>, name: &str) {
    if map.get(name) == Some(&Key::Off) {
        map.remove(name);
    } else {
        map.insert(name.to_owned(), Key::Off);
    }
}

/// the layout after the one shown, for its shortcut, and its name.
pub fn next_layout(settings: &mut Settings) -> &'static str {
    change(Field::Layout, 1, settings, &mut GameSettings::default(), &Profile::default());
    LAYOUTS.iter().find(|(layout, swapped, _)| (*layout, *swapped) == (settings.screens.layout, settings.screens.swapped)).map_or("", |(.., name)| name)
}

/// text cut short with "..." to be no wider than width.
pub fn shortened(canvas: &Canvas, face: usize, text: &str, width: f32) -> String {
    let mut text = text.to_owned();
    if canvas.measure(face, &text) <= width {
        return text;
    }
    while !text.is_empty() && canvas.measure(face, &format!("{}...", text.trim_end())) > width {
        text.pop();
    }
    format!("{}...", text.trim_end())
}

/// the same cut at its front, a folder's end being what tells it.
pub fn shortened_front(canvas: &Canvas, face: usize, text: &str, width: f32) -> String {
    let mut from = text.char_indices().map(|(at, _)| at).chain([text.len()]);
    let cut = from.find(|&at| canvas.measure(face, &text[at..]) + if at > 0 { canvas.measure(face, "...") } else { 0.0 } <= width).unwrap_or(text.len());
    format!("{}{}", if cut > 0 { "..." } else { "" }, &text[cut..])
}

/// text broken into lines no wider than width.
pub fn wrap(canvas: &Canvas, face: usize, text: &str, width: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if canvas.measure(face, &format!("{line} {word}")) <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines
}

/// what local wireless is doing and the devices it found, while the menu
/// is open.
static WIRELESS: Mutex<Wireless> = Mutex::new(Wireless { activity: zakuro_core::services::uds::Activity::Off, found: Vec::new(), room: Vec::new(), online: None });

#[derive(PartialEq)]
struct Wireless {
    activity: zakuro_core::services::uds::Activity,
    found: Vec<Found>,
    room: Vec<Mac>,
    online: Option<String>,
}

/// the players nearby, favorites first, and the consoles in this one's
/// network; true when it changed, for the menu to be drawn again.
pub fn set_wireless(activity: zakuro_core::services::uds::Activity, mut found: Vec<Found>, room: Vec<Mac>, online: Option<String>, settings: &Settings) -> bool {
    found.sort_by_key(|player| !settings.favorites.iter().any(|favorite| favorite.id == mac_string(&player.mac)));
    let now = Wireless { activity, found, room, online };
    let mut wireless = WIRELESS.lock().unwrap_or_else(PoisonError::into_inner);
    let changed = *wireless != now;
    *wireless = now;
    changed
}

/// the ROM a game was started with that isn't there.
static ROM: std::sync::OnceLock<String> = std::sync::OnceLock::new();

static DOWNLOAD: Mutex<DownloadPlay> = Mutex::new(DownloadPlay { state: Download::Searching, sessions: Vec::new(), joined: String::new(), fetch: Fetch::None });

#[derive(PartialEq)]
struct DownloadPlay {
    state: Download,
    /// the sessions found, each with whether its child is built here.
    sessions: Vec<(Session, bool)>,
    joined: String,
    fetch: Fetch,
}

/// the host's copy of a game not here: asked for, offered at its size,
/// coming.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fetch {
    None,
    Asking,
    Offer(u64),
    Getting(u64, u64),
}

/// where Download Play is and what it found; true when it changed, for the
/// menu to be drawn again.
pub fn set_download(state: Download, sessions: Vec<(Session, bool)>, joined: &str, fetch: Fetch) -> bool {
    let now = DownloadPlay { state, sessions, joined: joined.to_owned(), fetch };
    let mut download = DOWNLOAD.lock().unwrap_or_else(PoisonError::into_inner);
    let changed = *download != now;
    *download = now;
    changed
}

/// the player the player page is about, by address and name.
static PLAYER: Mutex<Option<(Mac, String)>> = Mutex::new(None);

fn chosen() -> Option<(Mac, String)> {
    PLAYER.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

fn nearby(mac: Mac) -> Option<Found> {
    WIRELESS.lock().unwrap_or_else(PoisonError::into_inner).found.iter().find(|player| player.mac == mac).cloned()
}

fn shown_name(name: &str) -> String {
    if name.is_empty() { "Player".into() } else { name.into() }
}

/// the favorites not nearby, by their place in the list.
fn away(settings: &Settings) -> Vec<usize> {
    let wireless = WIRELESS.lock().unwrap_or_else(PoisonError::into_inner);
    (0..settings.favorites.len()).filter(|&index| !wireless.found.iter().any(|player| mac_string(&player.mac) == settings.favorites[index].id)).collect()
}

/// the picked player kept in, or taken out of, a list.
fn keep(list: &mut Vec<crate::settings::Player>, (mac, name): &(Mac, String), kept: bool) {
    let id = mac_string(mac);
    list.retain(|player| player.id != id);
    if kept {
        let address = nearby(*mac).map(|player| player.address.to_string()).unwrap_or_default();
        list.push(crate::settings::Player { id, name: name.clone(), address });
    }
}

fn wireless_status(settings: &Settings) -> String {
    use zakuro_core::services::uds::Activity;
    let players = |count: u8| if count == 1 { "1 player".to_owned() } else { format!("{count} players") };
    match WIRELESS.lock().unwrap_or_else(PoisonError::into_inner).activity {
        _ if !settings.local_wireless => "Off".into(),
        Activity::Off | Activity::Idle => "Idle".into(),
        Activity::Searching => "Searching".into(),
        Activity::Hosting(count) => format!("Hosting ({})", players(count)),
        Activity::Connected(count) => format!("Connected ({})", players(count)),
    }
}

/// the play coins the game had when it started, shown until the menu sets
/// them for every game.
static PLAY_COINS: std::sync::OnceLock<Option<u16>> = std::sync::OnceLock::new();

pub fn set_play_coins(coins: Option<u16>) {
    let _ = PLAY_COINS.set(coins);
}

fn play_coins(settings: &Settings) -> u16 {
    settings.play_coins.or(PLAY_COINS.get().copied().flatten()).unwrap_or(zakuro_core::services::fs::FIRST_PLAY_COINS)
}

impl Menu {
    /// a line said under the menu, as one of its own.
    pub fn say(&mut self, said: &'static str) {
        self.said = Some(said);
    }

    /// Download Play's own page, the app's only one.
    pub fn download_play(&mut self) {
        (self.open, self.page, self.cursor, self.confirm, self.said) = (true, Page::DownloadPlay, 0, None, None);
    }

    /// in place of a game whose ROM isn't there.
    pub fn no_rom(&mut self, rom: String) {
        let _ = ROM.set(rom);
        (self.open, self.page, self.cursor, self.confirm, self.said) = (true, Page::NoRom, 0, None, None);
    }

    /// opens on the paused page, on Resume unless it was closed there.
    pub fn show(&mut self) {
        if self.page != Page::Main {
            self.cursor = 0;
        }
        (self.open, self.page, self.confirm, self.binding, self.said) = (true, Page::Main, None, None, None);
    }

    /// opens on a page of the app's, the keys held those it was picked with.
    pub fn show_page(&mut self, page: Page, under: Under, held: &HashSet<u16>) {
        *self = Menu { open: true, page, root: page, all_games: under == Under::AllGames, last: held.clone(), ..Menu::default() };
    }

    /// the save state slot picked, from 0.
    pub fn slot(&self) -> usize {
        self.slot
    }

    /// when each save state slot was saved.
    pub fn set_slots(&mut self, slots: [Option<std::time::SystemTime>; STATE_SLOTS]) {
        self.slots = slots;
    }

    /// whether a row waits for a key to bind, which the shortcuts leave be.
    pub fn binding(&self) -> bool {
        self.open && self.binding.is_some()
    }

    /// back up a page, onto the entry that opened this one.
    fn back(&mut self, profile: &Profile, settings: &Settings) -> Action {
        let from = self.page;
        let to = if self.root == Page::OneGame && matches!(from, Page::Filters | Page::Advanced) { self.root } else { from.parent() };
        (self.page, self.confirm) = (to, None);
        self.cursor = fields(self.page, profile, settings).iter().position(|&field| field == Field::Open(from) || (from, field) == (Page::Adding, Field::Add)).unwrap_or(0);
        Action::Redraw
    }

    /// out of a folder of filters, onto it.
    fn above(&mut self, profile: &Profile, settings: &Settings) -> Action {
        let mut shelf = crate::filters::lock();
        let from = shelf.at().to_owned();
        if let Some(above) = shelf.above() {
            shelf.open(above);
        }
        let row = shelf.rows.iter().position(|row| *row == crate::filters::Row::Folder(from.clone()));
        drop(shelf);
        self.cursor = fields(self.page, profile, settings).iter().position(|&field| row.map(Field::Filter) == Some(field)).unwrap_or(0);
        Action::Redraw
    }

    /// the page of the cheats typed in, on Add.
    pub fn adding(&mut self, profile: &Profile, settings: &Settings) {
        (self.page, self.confirm) = (Page::Adding, None);
        self.cursor = fields(self.page, profile, settings).iter().position(|&field| field == Field::Save).unwrap_or(0);
    }

    /// the keys held this frame, d-pad presses repeating while held.
    pub fn input(&mut self, keys: &HashSet<u16>, settings: &mut Settings, game: &mut GameSettings, profile: &Profile) -> Action {
        // a driver the picker put in, chosen
        match picked_news() {
            Some(Picked::Installed(name)) => {
                *DRIVERS.lock().unwrap_or_else(PoisonError::into_inner) = None;
                settings.gpu_driver = Some(name);
                return Action::Changed;
            }
            Some(_) => return Action::Redraw,
            None => {}
        }
        if self.binding.is_some() {
            return self.bind(keys, settings, game, Instant::now());
        }
        let direction = [UP, DOWN, LEFT, RIGHT].into_iter().find(|key| keys.contains(key));
        self.held = if direction.is_some_and(|key| self.last.contains(&key)) { self.held + 1 } else { 0 };
        let repeat = self.held == 0 || (self.held >= 18 && self.held.is_multiple_of(5));
        let pressed = |key: u16| keys.contains(&key) && !self.last.contains(&key);
        let (a, b, x) = (pressed(A), pressed(B), pressed(X));
        let said = if keys.iter().any(|key| !self.last.contains(key)) { self.said.take() } else { None };
        self.last = keys.clone();
        let fields = fields(self.page, profile, settings);
        self.cursor = self.cursor.min(fields.len() - 1);
        let field = fields[self.cursor];
        match direction.filter(|_| repeat) {
            Some(UP) | Some(DOWN) => {
                let by = if direction == Some(UP) { fields.len() - 1 } else { 1 };
                (self.cursor, self.confirm) = ((self.cursor + by) % fields.len(), None);
                return Action::Redraw;
            }
            Some(key) if !field.action() => {
                self.change(field, if key == LEFT { -1 } else { 1 }, settings, game, profile);
                return Action::Changed;
            }
            _ => {}
        }
        if x {
            match field {
                Field::Map(index) => map_clear(if self.all_games { &mut settings.mapping } else { &mut game.buttons }, MAPPED[index].0),
                Field::Shortcut(index) => input::clear_shortcut(settings, Shortcut::ALL[index]),
                _ => return if said.is_some() { Action::Redraw } else { Action::None },
            }
            return Action::Changed;
        }
        if b {
            if self.confirm.take().is_some() {
                return Action::Redraw;
            }
            if self.page == Page::Filters && crate::filters::lock().above().is_some() {
                return self.above(profile, settings);
            }
            if self.page != self.root {
                return self.back(profile, settings);
            }
            self.open = false;
            return Action::Resume;
        }
        if !a {
            return if said.is_some() { Action::Redraw } else { Action::None };
        }
        match field {
            Field::Resume => {
                self.open = false;
                Action::Resume
            }
            Field::Open(page) => {
                if page == Page::Filters {
                    crate::filters::lock().open(String::new());
                }
                (self.page, self.cursor, self.confirm) = (page, 0, None);
                Action::Redraw
            }
            Field::AboveFilters => self.above(profile, settings),
            Field::Filter(index) if matches!(crate::filters::lock().rows.get(index), Some(crate::filters::Row::Folder(_))) => {
                let mut shelf = crate::filters::lock();
                if let Some(crate::filters::Row::Folder(path)) = shelf.rows.get(index).cloned() {
                    shelf.open(path);
                }
                drop(shelf);
                self.cursor = crate::filters::built_in().count();
                Action::Redraw
            }
            Field::Back => self.back(profile, settings),
            Field::EditControls => {
                self.open = false;
                Action::EditControls
            }
            Field::EditLayout => {
                self.open = false;
                Action::EditLayout
            }
            Field::Reset | Field::Quit | Field::Restart | Field::Peer(_) | Field::Identity | Field::Usual if self.confirm != Some(self.cursor) && !self.page.alone() => {
                self.confirm = Some(self.cursor);
                Action::Redraw
            }
            Field::Reset | Field::Restart => Action::Reset,
            Field::SaveReport => Action::SaveReport,
            Field::ImportMod => Action::ImportMod,
            Field::DownloadPlay => Action::DownloadPlay,
            Field::SaveState => Action::SaveState,
            Field::LoadState => Action::LoadState,
            Field::Name => Action::Type(Typing::Name),
            Field::AddPeer => Action::Type(Typing::Player),
            Field::RoomAddress if settings.room == RoomMode::Join => Action::Type(Typing::RoomAddress),
            Field::RoomPassword => Action::Type(Typing::RoomPassword),
            Field::Found(index) | Field::Favorite(index) => {
                let player = match field {
                    Field::Found(_) => WIRELESS.lock().unwrap_or_else(PoisonError::into_inner).found.get(index).map(|player| (player.mac, player.name.clone())),
                    _ => settings.favorites.get(index).and_then(|player| Some((parse_mac(&player.id)?, player.name.clone()))),
                };
                *PLAYER.lock().unwrap_or_else(PoisonError::into_inner) = player;
                (self.page, self.cursor, self.confirm) = (Page::Player, 0, None);
                Action::Redraw
            }
            Field::Invite => match chosen() {
                Some((mac, _)) => {
                    self.said = Some("Invite sent");
                    Action::Invite(mac)
                }
                None => Action::None,
            },
            Field::Kick => match chosen() {
                Some((mac, _)) => {
                    self.back(profile, settings);
                    Action::Kick(mac)
                }
                None => Action::None,
            },
            Field::Favorited => {
                self.change(field, 1, settings, game, profile);
                Action::Changed
            }
            Field::Block | Field::Blocked(_) if self.confirm != Some(self.cursor) => {
                self.confirm = Some(self.cursor);
                Action::Redraw
            }
            Field::Block => {
                self.change(field, 1, settings, game, profile);
                self.back(profile, settings);
                Action::Changed
            }
            Field::Blocked(_) => {
                self.confirm = None;
                self.change(field, 1, settings, game, profile);
                self.cursor = self.cursor.min(crate::menu::fields(self.page, profile, settings).len().saturating_sub(1));
                Action::Changed
            }
            Field::Peer(_) | Field::Identity | Field::Usual => {
                self.confirm = None;
                self.change(field, 1, settings, game, profile);
                Action::Changed
            }
            Field::Quit => Action::Quit,
            Field::Session(index) => match DOWNLOAD.lock().unwrap_or_else(PoisonError::into_inner).sessions.get(index) {
                Some((session, true)) => Action::Join(session.host),
                Some((session, false)) => Action::Download(session.host),
                None => Action::None,
            },
            Field::Leave => Action::Leave,
            Field::Accept => Action::Accept,
            // the cheats added go above, the cursor stays on the import
            Field::Import => {
                change(field, 1, settings, game, profile);
                self.cursor = crate::menu::fields(self.page, profile, settings).iter().position(|&field| field == Field::Import).unwrap_or(0);
                Action::Changed
            }
            Field::Map(_) | Field::Shortcut(_) => {
                self.binding = Some(Binding { field, since: Instant::now(), held: Vec::new(), most: Vec::new(), shown: WAIT.as_secs() });
                Action::Redraw
            }
            Field::Add | Field::Edit => Action::Type(Typing::Cheats),
            Field::ImportDriver => {
                pick_driver();
                Action::Redraw
            }
            // onto the first added, to turn it on
            Field::Save => {
                let first = crate::cheats::lock().add();
                self.page = Page::Cheats;
                self.cursor = crate::menu::fields(self.page, profile, settings).iter().position(|&field| first.map_or(field == Field::Add, |first| field == Field::Cheat(first))).unwrap_or(0);
                Action::Redraw
            }
            field => {
                self.change(field, 1, settings, game, profile);
                Action::Changed
            }
        }
    }

    /// a field changed, the buttons page's on the mapping it edits.
    fn change(&mut self, field: Field, by: isize, settings: &mut Settings, game: &mut GameSettings, profile: &Profile) {
        match field {
            Field::Layer => self.all_games = !self.all_games,
            Field::StateSlot => self.slot = (self.slot as isize + by).rem_euclid(STATE_SLOTS as isize) as usize,
            Field::Map(index) if self.all_games => map_step(&mut settings.mapping, MAPPED[index].0, by),
            Field::Unmap if self.all_games => settings.mapping.clear(),
            field => change(field, by, settings, game, profile),
        }
        settings.keep_screens(game);
        // no game's own but what every game starts from
        if profile.under == Under::AllGames {
            settings.frame_cap = game.frame_cap.take().unwrap_or(settings.frame_cap);
            settings.power = game.power.take().unwrap_or(settings.power);
            if game.screens.take().is_some() {
                settings.default_screens = Some(settings.screens.clone());
            }
        }
    }

    /// the keys held while a row waits for its key: the first pressed binds
    /// a 3DS input, the most held together until all are let go a shortcut.
    /// B or FN alone cancels, and so does nothing held for five seconds.
    fn bind(&mut self, keys: &HashSet<u16>, settings: &mut Settings, game: &mut GameSettings, now: Instant) -> Action {
        let mut pressed: Vec<u16> = keys.iter().copied().filter(|&key| !self.last.contains(&key) && input::name(key).is_some()).collect();
        pressed.sort_unstable();
        self.last = keys.clone();
        let Some(binding) = self.binding.as_mut() else { return Action::None };
        match binding.field {
            Field::Map(index) => {
                if pressed.contains(&B) || pressed.contains(&FN) {
                    self.binding = None;
                    return Action::Redraw;
                }
                if let Some(key) = pressed.iter().find_map(|&code| input::key_of(code)) {
                    let map = if self.all_games { &mut settings.mapping } else { &mut game.buttons };
                    map.insert(MAPPED[index].0.to_owned(), key);
                    self.binding = None;
                    return Action::Changed;
                }
            }
            Field::Shortcut(index) => {
                binding.held.retain(|key| keys.contains(key));
                binding.held.extend(pressed.iter().filter(|key| input::name(**key).is_some()));
                if binding.held.len() > binding.most.len() {
                    binding.most = binding.held.clone();
                }
                if !binding.held.is_empty() {
                    binding.since = now;
                    if !pressed.is_empty() {
                        return Action::Redraw;
                    }
                } else if !binding.most.is_empty() {
                    let combo = std::mem::take(&mut binding.most);
                    self.binding = None;
                    if combo == [B] || combo == [FN] {
                        return Action::Redraw;
                    }
                    return match input::set_shortcut(settings, Shortcut::ALL[index], &combo, input::osh_pb()) {
                        Ok(()) => Action::Changed,
                        Err(said) => {
                            self.said = Some(said);
                            Action::Redraw
                        }
                    };
                }
            }
            _ => {}
        }
        let waited = now.saturating_duration_since(binding.since);
        if waited >= WAIT {
            self.binding = None;
            return Action::Redraw;
        }
        let left = (WAIT - waited).as_secs_f32().ceil() as u64;
        if left != binding.shown {
            binding.shown = left;
            return Action::Redraw;
        }
        Action::None
    }

    /// a field's name and value as its row shows them, and whether the value
    /// is dim: a mapping's or a shortcut's that was not set here.
    fn row(&self, field: Field, settings: &Settings, game: &GameSettings, profile: &Profile) -> (String, String, bool) {
        match field {
            Field::Map(index) => {
                let (key, set) = mapped(index, settings, game, self.all_games);
                (MAPPED[index].1.to_owned(), key, !set)
            }
            Field::Shortcut(index) => {
                let (combos, set) = shortcut(index, settings);
                (SHORTCUTS[index].0.to_owned(), combos, !set)
            }
            Field::Layer => ("Apply to".into(), if self.all_games { "All games" } else { "This game" }.into(), false),
            Field::StateSlot => {
                let saved = self.slots[self.slot].map_or_else(|| "Empty".to_owned(), saved_at);
                ("State slot".into(), format!("{} \u{b7} {saved}", self.slot + 1), false)
            }
            Field::Unmap if self.all_games => ("Reset to defaults".into(), String::new(), false),
            field => {
                let (name, value) = label(field, settings, game, profile);
                (name, value, false)
            }
        }
    }

    /// what the help line says of a row whose key is something more too, a
    /// shortcut's, or a shortcut's key that is a 3DS button's.
    fn note(&self, field: Field, settings: &Settings, game: &GameSettings) -> Option<String> {
        let cursor = input::cursor_mode(settings);
        let mapping = if self.all_games { &BTreeMap::new() } else { &game.buttons };
        match field {
            Field::Map(index) => {
                let key = input::bound(index, settings, mapping, cursor)?;
                let index = Shortcut::ALL.iter().position(|&shortcut| input::combos(settings, shortcut, input::osh_pb()).iter().any(|combo| combo[..combo.len() - 1].contains(&key) || combo == &[key]))?;
                Some(format!("{} is also used by {} in Shortcuts.", input::name(key)?, SHORTCUTS[index].0))
            }
            Field::Renderer if settings.renderer != Some(Renderer::Vulkan) && crate::settings::crashed() == Crashed::LastTime => Some(format!("{CRASHED_NOTE}.")),
            Field::Shortcut(index) if Shortcut::ALL[index] != Shortcut::Menu => {
                let combos = input::combos(settings, Shortcut::ALL[index], input::osh_pb());
                let key = combos.iter().find_map(|combo| match combo.as_slice() {
                    &[key] => (0..MAPPED.len()).find(|&mapped| input::bound(mapped, settings, &game.buttons, cursor) == Some(key)).map(|mapped| (key, mapped)),
                    _ => None,
                });
                let (key, mapped) = key?;
                Some(format!("{} is mapped to {} here. Use it in a combo.", input::name(key)?, MAPPED[mapped].1))
            }
            _ => None,
        }
    }

    pub fn draw(&self, canvas: &mut Canvas, settings: &Settings, game: &GameSettings, profile: &Profile, title: &str) {
        if profile.under != Under::Game {
            return self.draw_page(canvas, settings, game, profile, title);
        }
        canvas.fill([0.0, 0.0, 640.0, 480.0], rgba([0, 0, 0], 150));
        let (x0, y0, x1, y1) = if canvas.large() { (40.0, 6.0, 600.0, 474.0) } else { (120.0, 16.0, 520.0, 464.0) };
        canvas.fill([x0, y0, x1, y1], rgba(PANEL, 255));
        canvas.fill([x0 + 2.0, y0 + 2.0, x1 - 2.0, y0 + 30.0], rgba(HEADER, 255));
        canvas.outline([x0, y0, x1, y1], 2.0, rgba(EDGE, 255));
        let (heading, state) = self.page.heading();
        let state = if self.page == Page::Buttons && self.all_games { "All games" } else { state };
        canvas.text(BIG, heading, x0 + 14.0, y0 + 7.0, rgba(TEXT, 255), false);
        let mut left = x0 + 14.0 + canvas.measure(BIG, heading) + 16.0;
        if self.page == Page::Main || self.page.alone() {
            let version = concat!("v", env!("CARGO_PKG_VERSION"));
            canvas.text(SMALL, version, left - 8.0, y0 + 9.0, rgba(DIM, 255), false);
            left += canvas.measure(SMALL, version);
        }
        let state = format!(" · {state}");
        let title = shortened(canvas, SMALL, title, x1 - 14.0 - left - canvas.measure(SMALL, &state));
        if !self.page.alone() {
            canvas.text(SMALL, &format!("{title}{state}"), x1 - 14.0, y0 + 9.0, rgba(DIM, 255), true);
        }

        // two lines of help above the footer
        let help_top = y1 - 34.0 - 2.0 * line_height(canvas);
        let row = row_height(canvas);
        self.draw_rows(canvas, [x0, y0 + 41.0, x1, help_top - 4.0], [y1 - 21.0, row, row], settings, game, profile);
        canvas.fill([x0 + 10.0, help_top, x1 - 10.0, help_top + 1.0], rgba([32, 48, 72], 255));
        self.draw_help(canvas, [x0 + 14.0, help_top + 6.0, x1 - 14.0], settings, game, profile);
        canvas.fill([x0 + 10.0, y1 - 27.0, x1 - 10.0, y1 - 26.0], rgba([32, 48, 72], 255));
        let (keys, change) = match self.page {
            Page::Buttons => ("A  bind    X  clear    B  back", "Left/right  change"),
            Page::Shortcuts => ("A  bind    X  clear    B  back", ""),
            _ => ("A  select    B  back", "Left/right  change"),
        };
        canvas.text(SMALL, keys, x0 + 14.0, y1 - 21.0, rgba(DIM, 255), false);
        canvas.text(SMALL, change, x1 - 14.0, y1 - 21.0, rgba(DIM, 255), true);
    }

    /// a page of the app's, over all of the screen.
    fn draw_page(&self, canvas: &mut Canvas, settings: &Settings, game: &GameSettings, profile: &Profile, title: &str) {
        let (width, height) = (640.0, 480.0);
        canvas.fill([0.0, 0.0, width, height], rgba(PANEL, 255));
        let left = header(canvas, self.page.title(profile.under));
        let whose = match self.page {
            Page::Buttons if self.all_games => "All games",
            _ if profile.under == Under::AllGames => "All games",
            _ => title,
        };
        canvas.text(SMALL, &shortened(canvas, SMALL, whose, width - 20.0 - left), width - 20.0, 14.0, rgba(DIM, 255), true);
        self.draw_rows(canvas, [0.0, 50.0, width, 404.0], [454.0, TALL, 26.0], settings, game, profile);
        canvas.fill([0.0, 408.0, width, 409.0], rgba([32, 48, 72], 255));
        self.draw_help(canvas, [20.0, 415.0, width - 20.0], settings, game, profile);
        let keys = match self.page {
            Page::Buttons => "A Bind   X Clear   Left/Right Change   B Back",
            Page::Shortcuts => "A Bind   X Clear   B Back",
            _ => "A Select   Left/Right Change   B Back",
        };
        canvas.text(SMALL, keys, width - 20.0, 454.0, rgba(DIM, 255), true);
    }

    /// the page's headings and fields in the area given, how far down the arrows
    /// for more are and how tall a field's row and a heading's.
    fn draw_rows(&self, canvas: &mut Canvas, [x0, top, x1, bottom]: [f32; 4], [more_at, tall, head]: [f32; 3], settings: &Settings, game: &GameSettings, profile: &Profile) {
        // the text in its row, and the lit part of it
        let (inset, lit) = if tall >= TALL { (7.0, [0.0, tall - 2.0]) } else { ((tall - 19.0) / 2.0, if canvas.large() { [0.0, tall] } else { [2.0, 2.0 + tall] }) };
        // from the top of the list, scrolled to keep the selected field in view
        let mut rows = Vec::new();
        let (mut y, mut index, mut selected) = (0.0, 0, 0.0);
        for (section, fields) in sections(self.page, profile, settings) {
            y += 3.0;
            if !section.is_empty() {
                rows.push((y, None, section));
                y += head;
            }
            if fields.is_empty() {
                rows.push((y, None, "No options for this game"));
                y += head;
            }
            for field in fields {
                if index == self.cursor {
                    selected = y;
                }
                rows.push((y, Some((index, field)), ""));
                (y, index) = (y + tall, index + 1);
            }
        }
        let height = bottom - top;
        let scroll = (selected + tall - height).max(0.0);
        let more = match (scroll > 0.0, y - scroll > height) {
            (true, true) => "↑ ↓",
            (true, false) => "↑",
            (false, true) => "↓",
            (false, false) => "",
        };
        canvas.text(SMALL, more, if tall >= TALL { x0 + 20.0 } else { (x0 + x1) / 2.0 + 6.0 }, more_at, rgba(ACCENT, 255), false);
        for (y, field, text) in rows {
            let y = y - scroll;
            if y < 0.0 || y + if field.is_some() { tall } else { head } > height {
                continue;
            }
            let y = top + y + if field.is_some() { inset } else { 0.0 };
            let Some((index, field)) = field else {
                let color = if text.starts_with("Nothing") { DIM } else { ACCENT };
                canvas.text(SMALL, text, x0 + if color == DIM { 22.0 } else { 14.0 }, y, rgba(color, 255), false);
                continue;
            };
            let selected = index == self.cursor;
            if selected {
                canvas.fill([x0 + 8.0, y - inset + lit[0], x1 - 8.0, y - inset + lit[1]], rgba(HIGHLIGHT, 255));
            }
            let (name, value, dim) = self.row(field, settings, game, profile);
            // a cheat's name, the file's, cut short to stay clear of its value
            let name = if matches!(field, Field::Cheat(_) | Field::Mod(_) | Field::Filter(_) | Field::Adding(_) | Field::NotCode(_)) { shortened(canvas, BIG, &name, x1 - x0 - 52.0 - canvas.measure(BIG, &value)) } else { name };
            let value = if field == Field::Save { shortened(canvas, BIG, &value, x1 - x0 - 52.0 - canvas.measure(BIG, &name)) } else { value };
            if self.confirm == Some(index) {
                let ask = match field {
                    Field::Quit => "Quit? Unsaved progress is lost",
                    Field::Restart => "Restart? Unsaved progress is lost",
                    Field::Peer(_) => "Remove this player?",
                    Field::Block => "Block this player?",
                    Field::Blocked(_) => "Unblock this player?",
                    Field::Identity => "Make a new address?",
                    Field::Usual => "Reset these settings?",
                    _ => "Reset? Unsaved progress is lost",
                };
                canvas.text(BIG, ask, x0 + 22.0, y, rgba(WARNING, 255), false);
                canvas.text(SMALL, "A again", x1 - 18.0, y + 2.0, rgba(WARNING, 255), true);
            } else if let Some(binding) = self.binding.as_ref().filter(|_| selected) {
                let ask = match binding.field {
                    Field::Shortcut(_) if !binding.most.is_empty() => format!("{}...", input::combo_name(&binding.most)),
                    Field::Shortcut(_) => "Hold the combo, then release".into(),
                    _ => format!("Press a button for {name}"),
                };
                canvas.text(BIG, &ask, x0 + 22.0, y, rgba(WARNING, 255), false);
                let wait = if binding.held.is_empty() { format!("{} s", binding.shown) } else { "Release".into() };
                canvas.text(SMALL, &wait, x1 - 18.0, y + 2.0, rgba(WARNING, 255), true);
            } else {
                canvas.text(BIG, &name, x0 + 22.0, y, rgba(TEXT, 255), false);
                let value = if selected && field == Field::Layout { format!("<  {value}  >") } else { value };
                let color = match (selected, dim) {
                    (true, _) => TEXT,
                    (false, true) => DIM,
                    _ if tall >= TALL => TEXT,
                    (false, false) => ACCENT,
                };
                // a player's connection, three bars at the right
                let right = match field {
                    Field::Found(index) => {
                        let bars = WIRELESS.lock().unwrap_or_else(PoisonError::into_inner).found.get(index).map_or(0, |player| player.bars);
                        for bar in 0..3u8 {
                            let (left, tall) = (x1 - 34.0 + f32::from(bar) * 6.0, 6.0 + f32::from(bar) * 4.0);
                            canvas.fill([left, y + 17.0 - tall, left + 4.0, y + 17.0], rgba(if bar < bars { color } else { DIM }, 255));
                        }
                        x1 - 42.0
                    }
                    _ => x1 - 18.0,
                };
                let value = shortened(canvas, BIG, &value, right - (x0 + 22.0) - canvas.measure(BIG, &name) - 16.0);
                canvas.text(BIG, &value, right, y, rgba(color, 255), true);
            }
        }
    }

    /// two lines on the field on.
    fn draw_help(&self, canvas: &mut Canvas, [left, top, right]: [f32; 3], settings: &Settings, game: &GameSettings, profile: &Profile) {
        if let Some(&field) = fields(self.page, profile, settings).get(self.cursor) {
            let (text, color) = match (&self.binding, self.said) {
                (Some(Binding { field: Field::Shortcut(_), .. }), _) => (BIND_COMBO.into(), WARNING),
                (Some(_), _) => (BIND_KEY.into(), WARNING),
                (None, Some(said)) => (said.to_owned(), WARNING),
                (None, None) => match self.note(field, settings, game) {
                    Some(note) => (note, WARNING),
                    None => (help(field, profile).to_owned(), DIM),
                },
            };
            let lines = wrap(canvas, SMALL, &text, right - left);
            for (line, text) in lines.iter().take(2).enumerate() {
                canvas.text(SMALL, text, left, top + line as f32 * line_height(canvas), rgba(color, 255), false);
            }
        }
    }
}

/// a row in the app.
pub const TALL: f32 = 36.0;

/// the app's top line: the logo, then what the page is. where the line goes on.
pub fn header(canvas: &mut Canvas, title: &str) -> f32 {
    canvas.fill([0.0, 0.0, 640.0, 44.0], rgba(HEADER, 255));
    canvas.color_logo(14.0, 5.0, 34.0);
    canvas.text(BIG, title, 62.0, 10.0, rgba(TEXT, 255), false);
    62.0 + canvas.measure(BIG, title) + 24.0
}

/// the screen a start shows while it builds the shaders the game's list
/// and the kit's precache list hold, how many of how many and about how
/// long is left, before the game itself.
pub fn preparing(canvas: &mut Canvas, size: (u32, u32), done: usize, total: usize, remaining: Option<std::time::Duration>) {
    let lines = [&counted(done, total, remaining), "Only on first launch, or when the game needs new ones", "Press B to skip, the rest build while you play"];
    progress(canvas, size, "Preparing shaders", done as f32 / total.max(1) as f32, lines);
}

/// how many of how many, and the time left once known.
pub fn counted(done: usize, total: usize, remaining: Option<std::time::Duration>) -> String {
    match remaining {
        Some(time) => format!("{done} of {total}, {}", time_left(time)),
        None => format!("{done} of {total}"),
    }
}

pub fn time_left(time: std::time::Duration) -> String {
    match time.as_secs() {
        seconds @ 60.. => format!("about {} min left", seconds.div_ceil(60)),
        seconds => format!("about {} s left", seconds.max(1)),
    }
}

/// a screen with a bar as far as part of 1, and lines under it, the last a
/// button's.
pub fn progress(canvas: &mut Canvas, (width, height): (u32, u32), title: &str, part: f32, lines: [&str; 3]) {
    let [logo_width, logo_height] = Canvas::logo_size();
    canvas.logo(((width as f32 - logo_width) / 2.0).round(), height as f32 / 2.0 - 52.0 - logo_height, rgba(TEXT, 255));
    bar(canvas, (width, height), title, part, lines);
}

pub fn bar(canvas: &mut Canvas, (width, height): (u32, u32), title: &str, part: f32, lines: [&str; 3]) {
    let (width, height) = (width as f32, height as f32);
    let centred = |canvas: &mut Canvas, size: usize, text: &str, y: f32, color: [u8; 3]| canvas.text(size, text, (width - canvas.measure(size, text)) / 2.0, y, rgba(color, 255), false);
    centred(canvas, BIG, title, height / 2.0 - 40.0, TEXT);
    let (left, right, top) = (width * 0.2, width * 0.8, height / 2.0);
    canvas.fill([left, top, right, top + 10.0], rgba([32, 48, 72], 255));
    canvas.fill([left, top, left + (right - left) * part, top + 10.0], rgba(TEXT, 255));
    for (line, (down, color)) in lines.into_iter().zip([(22.0, DIM), (44.0, DIM), (80.0, TEXT)]) {
        centred(canvas, SMALL, line, top + down, color);
    }
}

/// what the bottom corners show while the game runs: the frame rate and the
/// temperature at the right, the battery and the time at the left.
#[derive(PartialEq)]
pub struct Status {
    fps: Option<String>,
    battery: Option<i64>,
    clock: Option<String>,
    /// what a hotkey just did, at the top.
    pub note: Option<String>,
    /// how many shaders are still building, at the top left, and how many
    /// of the generic stand-ins of how many, a first run's long build.
    building: Option<(usize, (usize, usize))>,
    /// the game writing its saves, at the top right, for the power to stay
    /// on until they reached the card.
    pub saving: bool,
}

impl Status {
    /// none when the settings show nothing.
    /// the speed, in percent, beside the fps when given.
    pub fn now(settings: &Settings, fps: u32, speed: Option<u32>, note: Option<&str>, building: Option<(usize, (usize, usize))>, saving: bool) -> Option<Status> {
        let read = |path: &str| std::fs::read_to_string(path).ok().and_then(|text| text.trim().parse::<i64>().ok());
        let status = Status {
            fps: settings.show_fps.then(|| {
                let mut line = format!("{fps} fps");
                if let Some(speed) = speed {
                    line += &format!(" · {speed}%");
                }
                if let Some(milli) = read("/sys/class/thermal/thermal_zone0/temp") {
                    line += &format!(" · {}°C", milli / 1000);
                }
                line
            }),
            battery: settings.show_clock.then(battery).flatten(),
            clock: settings.show_clock.then(clock),
            note: note.map(str::to_owned),
            building: building.filter(|_| settings.show_building),
            saving: saving && settings.show_saving,
        };
        (status.fps.is_some() || status.clock.is_some() || note.is_some() || status.building.is_some() || status.saving).then_some(status)
    }

    pub fn draw(&self, canvas: &mut Canvas, (width, height): (u32, u32)) {
        let (width, height) = (width as f32, height as f32);
        let (top, bottom) = (height - 32.0, height - 8.0);
        let backing = rgba([0, 0, 0], 160);
        if let Some(note) = &self.note {
            let half = canvas.measure(BIG, note) / 2.0 + 6.0;
            canvas.fill([width / 2.0 - half, 8.0, width / 2.0 + half, 32.0], backing);
            canvas.text(BIG, note, width / 2.0 - half + 6.0, 11.0, rgba(TEXT, 255), false);
        }
        if let Some((building, (stand_ins, of))) = self.building {
            // the generic shaders a first run, or the first after an update,
            // builds for every game, which take longest: said apart
            let line = if stand_ins > 0 {
                format!("First-run graphics {}/{of}, shaders ({building})", of.saturating_sub(stand_ins))
            } else {
                format!("Building shaders ({building})")
            };
            canvas.fill([8.0, 8.0, 20.0 + canvas.measure(BIG, &line), 32.0], backing);
            canvas.text(BIG, &line, 14.0, 11.0, rgba(TEXT, 255), false);
        }
        if self.saving {
            canvas.fill([width - 20.0 - canvas.measure(BIG, "Saving"), 8.0, width - 8.0, 32.0], backing);
            canvas.text(BIG, "Saving", width - 14.0, 11.0, rgba(TEXT, 255), true);
        }
        if let Some(line) = &self.fps {
            canvas.fill([width - 20.0 - canvas.measure(BIG, line), top, width - 8.0, bottom], backing);
            canvas.text(BIG, line, width - 14.0, top + 3.0, rgba(TEXT, 255), true);
        }
        let Some(clock) = &self.clock else { return };
        let mut x = 14.0;
        let mut drawn = Vec::new();
        if let Some(battery) = self.battery {
            let color = rgba(if battery <= 15 { WARNING } else { TEXT }, 255);
            let y = top + 7.0;
            drawn.push(([x, y, x + 22.0, y + 11.0], 1.5, color));
            drawn.push(([x + 22.0, y + 3.5, x + 24.0, y + 7.5], 0.0, color));
            drawn.push(([x + 3.0, y + 3.0, x + 3.0 + 16.0 * battery.clamp(0, 100) as f32 / 100.0, y + 8.0], 0.0, color));
            x += 30.0;
        }
        let text = match self.battery {
            Some(battery) => format!("{battery}%   {clock}"),
            None => clock.clone(),
        };
        canvas.fill([8.0, top, x + canvas.measure(BIG, &text) + 6.0, bottom], backing);
        for (area, outline, color) in drawn {
            if outline > 0.0 { canvas.outline(area, outline, color) } else { canvas.fill(area, color) }
        }
        canvas.text(BIG, &text, x, top + 3.0, rgba(TEXT, 255), false);
    }
}

/// a file of whichever power supply is the battery: battery on the R36S,
/// named another way on others, Knulli's among them.
fn of_battery(file: &str) -> Option<String> {
    static BATTERY: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    let battery = BATTERY.get_or_init(|| {
        let supplies = std::fs::read_dir("/sys/class/power_supply").ok()?;
        supplies.flatten().map(|supply| supply.path()).find(|supply| std::fs::read_to_string(supply.join("type")).is_ok_and(|kind| kind.trim() == "Battery"))
    });
    Some(std::fs::read_to_string(battery.as_ref()?.join(file)).ok()?.trim().to_owned())
}

/// the battery's percentage.
fn battery() -> Option<i64> {
    of_battery("capacity")?.parse().ok()
}

/// the battery's percentage while nothing charges it.
pub fn draining() -> Option<i64> {
    battery().filter(|_| of_battery("status").is_some_and(|status| status == "Discharging"))
}

/// a save state's time, as "Dec 16 11:52 AM".
fn saved_at(time: std::time::SystemTime) -> String {
    let at = time.duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs()) as libc::time_t;
    // SAFETY: localtime_r fills a tm of this function's
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&at, &mut tm);
        tm
    };
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{} {} {}:{:02} {}", MONTHS[tm.tm_mon.clamp(0, 11) as usize], tm.tm_mday, (tm.tm_hour + 11) % 12 + 1, tm.tm_min, if tm.tm_hour < 12 { "AM" } else { "PM" })
}

fn clock() -> String {
    // SAFETY: time and localtime_r fill a tm of this function's
    let tm = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        tm
    };
    format!("{}:{:02} {}", (tm.tm_hour + 11) % 12 + 1, tm.tm_min, if tm.tm_hour < 12 { "AM" } else { "PM" })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::font::Font;

    const PAGES: [Page; 19] = [Page::Main, Page::Settings, Page::Device, Page::Controls, Page::Multiplayer, Page::Game, Page::Advanced, Page::Hacks, Page::Graphics, Page::Cpu, Page::Loading, Page::System, Page::Buttons, Page::Sticks, Page::Shortcuts, Page::Cheats, Page::Adding, Page::Mods, Page::Filters];

    /// the tests that set the game's cheats, one at a time.
    pub static CHEATS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// the tests that set the drivers listed or the picker's, or read its
    /// news through the menu's input, one at a time.
    static PICKER: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn most_compatible_says_when_it_is_on() {
        let (settings, profile) = (Settings::default(), Profile::default());
        let value = |game: &GameSettings| label(Field::Compatible, &settings, game, &profile).1;
        let mut game = GameSettings::default();
        assert_eq!(value(&game), "");
        game.advanced = Some(Advanced::default().compatible());
        assert_eq!(value(&game), "On");
        // saved by 0.7.1, which had no shared shaders
        let saved: String = toml::to_string(&game).unwrap().lines().filter(|line| !line.starts_with("shared_shaders")).map(|line| format!("{line}\n")).collect();
        let old: GameSettings = toml::from_str(&saved).unwrap();
        assert_eq!(old.advanced.as_ref().unwrap().shared_shaders, Advanced::default().shared_shaders);
        assert_eq!(value(&old), "On");
        game.advanced.as_mut().unwrap().fast = true;
        assert_eq!(value(&game), "");
    }

    /// every field each page can have, on any handheld.
    fn everywhere(profile: &Profile) -> Vec<Field> {
        PAGES.into_iter().chain([Page::OneGame].into_iter().filter(|_| profile.under != Under::Game)).flat_map(|page| every(page, profile, &Settings::default()).into_iter().flat_map(|(_, fields)| fields)).collect()
    }

    /// the app's pages have no row for a game that runs, change what every
    /// game starts from and nothing else, and B leaves from the one opened.
    #[test]
    fn the_apps_pages_are_of_every_game() {
        let _one = CHEATS.lock().unwrap_or_else(PoisonError::into_inner);
        let profile = Profile { under: Under::AllGames, ..Profile::default() };
        let (mut left, mut seen) = (vec![Page::Settings, Page::Device, Page::Controls, Page::Multiplayer], Vec::new());
        while let Some(page) = left.pop() {
            seen.push(page);
            for field in fields(page, &profile, &Settings::default()) {
                assert!(!matches!(field, Field::Back | Field::Restart | Field::EditLayout | Field::EditControls | Field::Layer | Field::Resume | Field::Quit | Field::SaveState), "{page:?} {field:?}");
                if let Field::Open(to) = field {
                    left.push(to);
                    continue;
                }
                let (mut settings, mut game) = (Settings::default(), GameSettings::default());
                let mut menu = Menu::default();
                menu.show_page(page, Under::AllGames, &HashSet::new());
                menu.change(field, 1, &mut settings, &mut game, &profile);
                assert_eq!(game, GameSettings::default(), "{page:?} {field:?}");
                if !field.action() {
                    assert_ne!(settings, Settings::default(), "{page:?} {field:?} does nothing");
                }
            }
        }
        assert_eq!(seen.len(), 8, "{seen:?}");

        let (mut settings, mut game, profile) = (Settings::default(), GameSettings::default(), Profile { under: Under::OneGame, ..Profile::default() });
        let mut menu = Menu::default();
        menu.show_page(Page::OneGame, Under::OneGame, &HashSet::new());
        for page in [Page::Filters, Page::Advanced] {
            menu.cursor = fields(Page::OneGame, &profile, &settings).iter().position(|&field| field == Field::Open(page)).unwrap();
            press(&mut menu, A, &mut settings, &mut game, &profile);
            assert_eq!(menu.page, page);
            press(&mut menu, B, &mut settings, &mut game, &profile);
            assert_eq!((menu.page, fields(menu.page, &profile, &settings)[menu.cursor]), (Page::OneGame, Field::Open(page)));
        }
        // reset asks first and leaves the buttons
        change(Field::FrameCap, 1, &mut settings, &mut game, &profile);
        change(Field::Map(0), 1, &mut settings, &mut game, &profile);
        menu.cursor = fields(Page::OneGame, &profile, &settings).iter().position(|&field| field == Field::Usual).unwrap();
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert!(game.frame_cap.is_some());
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert!(game.frame_cap.is_none() && game.buttons.len() == 1);
        press(&mut menu, B, &mut settings, &mut game, &profile);
        assert!(!menu.open);
    }

    /// a button pressed and let go.
    fn press(menu: &mut Menu, key: u16, settings: &mut Settings, game: &mut GameSettings, profile: &Profile) -> Action {
        let _one = PICKER.lock().unwrap_or_else(PoisonError::into_inner);
        let action = menu.input(&HashSet::from([key]), settings, game, profile);
        menu.input(&HashSet::new(), settings, game, profile);
        action
    }

    fn select(menu: &mut Menu, field: Field, profile: &Profile) {
        menu.cursor = fields(menu.page, profile, &Settings::default()).iter().position(|&at| at == field).unwrap();
    }

    /// every field's help fits the two lines under the list.
    #[test]
    fn the_help_fits_its_two_lines() {
        let font = Font::load();
        // the menu over a game is wider with large text
        for (size, under, wide) in [(TextSize::Normal, 400.0 - 28.0), (TextSize::Large, 560.0 - 28.0)].into_iter().flat_map(|(size, game)| [(size, Under::Game, game), (size, Under::AllGames, 600.0), (size, Under::OneGame, 600.0)]) {
            let canvas = Canvas::new(&font, (640, 480)).sized(size);
            let profile = Profile { under, ..Profile::default() };
            let long: Vec<String> = everywhere(&profile)
                .into_iter()
                .filter_map(|field| {
                    let lines = wrap(&canvas, SMALL, help(field, &profile), wide);
                    (lines.is_empty() || lines.len() > 2).then(|| format!("{field:?}: {lines:?}"))
                })
                .collect();
            assert!(long.is_empty(), "{size:?} {under:?} {long:#?}");
        }
    }

    /// large text is larger, in the menu it was set in, and stays set.
    #[test]
    fn the_text_size_is_a_setting() {
        let (mut settings, mut game, profile) = (Settings { text_size: TextSize::Normal, ..Settings::default() }, GameSettings::default(), Profile::default());
        let font = Font::load();
        let wide = |settings: &Settings| Canvas::new(&font, (640, 480)).sized(settings.text_size).measure(BIG, "Resolution");
        let normal = wide(&settings);
        change(Field::TextSize, 1, &mut settings, &mut game, &profile);
        assert_eq!(settings.text_size, TextSize::Large);
        assert!(wide(&settings) > normal * 1.15);
        let kept: Settings = toml::from_str(&toml::to_string(&settings).unwrap()).unwrap();
        assert_eq!(kept.text_size, TextSize::Large);
        change(Field::TextSize, 1, &mut settings, &mut game, &profile);
        assert_eq!((settings.text_size, wide(&settings)), (TextSize::Normal, normal));
    }

    /// every toggle is on a page, once: one added to TOGGLES needs a place
    /// in a section.
    #[test]
    fn every_toggle_has_its_place() {
        let fields = everywhere(&Profile::default());
        for index in 0..TOGGLES.len() {
            let count = fields.iter().filter(|&&field| field == Field::Toggle(index)).count();
            assert_eq!(count, 1, "{} is in the menu {count} times", TOGGLES[index].0);
        }
    }

    /// and so is every other setting and action.
    #[test]
    fn every_setting_has_its_place() {
        let fields = everywhere(&Profile::default());
        let settings = [
            Field::Layout, Field::Aspect, Field::Widescreen, Field::Resolution, Field::Smooth, Field::OwnScreens, Field::SetDefault, Field::SmallCorner, Field::SmallSize, Field::SmallSolid, Field::EditLayout, Field::Stretch, Field::Interpolate, Field::TextSize, Field::ShowFps, Field::ShowClock, Field::ShowBuilding, Field::ShowSaving, Field::Rotation,
            Field::FrameCap, Field::FastForward, Field::Power, Field::FrameSkip, Field::TouchSpeed, Field::Cursor, Field::Buttons, Field::LeftStick, Field::Dpad, Field::RightStick, Field::ReverseTiltX, Field::ReverseTiltY,
            Field::TouchControls, Field::TouchSolid, Field::EditControls, Field::SaveReport, Field::Language, Field::Region, Field::Name, Field::PlayCoins, Field::Wireless, Field::WirelessStatus, Field::Port, Field::AddPeer, Field::Identity, Field::Room, Field::Amiibo, Field::Renderer, Field::GpuDriver, Field::GlDriver, Field::ImportDriver, Field::Resume, Field::StateSlot, Field::SaveState, Field::LoadState, Field::Reset, Field::Quit, Field::Restart, Field::Compatible, Field::Defaults, Field::Unmap,
        ];
        for setting in settings {
            assert_eq!(fields.iter().filter(|&&field| field == setting).count(), 1, "{setting:?}");
        }
    }

    /// local wireless switched on gets this device an address, a player's
    /// address goes with A pressed twice, and the port stays in range.
    #[test]
    fn players_and_the_address_on_the_multiplayer_page() {
        let (mut settings, mut game, profile) = (Settings::default(), GameSettings::default(), Profile::default());
        settings.wireless_peers = vec!["192.168.1.20".into(), "192.168.1.21".into()];
        let mut menu = Menu { page: Page::Multiplayer, ..Menu::default() };
        assert!(!fields(menu.page, &profile, &settings).contains(&Field::Identity));
        select(&mut menu, Field::Wireless, &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert!(settings.local_wireless && settings.wireless_mac.as_deref().and_then(zakuro_core::wireless::parse_mac).is_some());
        menu.cursor = fields(menu.page, &profile, &settings).iter().position(|&field| field == Field::Peer(0)).unwrap();
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert_eq!(settings.wireless_peers.len(), 2);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert_eq!(settings.wireless_peers, ["192.168.1.21"]);
        assert_eq!(fields(menu.page, &profile, &settings)[menu.cursor], Field::Peer(0));
        settings.wireless_port = 65528;
        change(Field::Port, 1, &mut settings, &mut game, &profile);
        assert_eq!(settings.wireless_port, 65528);
    }

    /// a player nearby picked: an invite goes to them, a favorite is kept
    /// with where they are, a block, A twice, takes them out of the
    /// favorites, and an unblock, A twice, lets them back.
    #[test]
    fn a_player_nearby_invited_kept_and_blocked() {
        let (mut settings, mut game, profile) = (Settings { local_wireless: true, ..Settings::default() }, GameSettings::default(), Profile::default());
        let guest = Found { mac: [0x40, 0xF4, 0x07, 1, 2, 3], name: "Guest".into(), game: "Mario Kart 7".into(), address: "100.64.0.5:24880".parse().unwrap(), bars: 2 };
        set_wireless(zakuro_core::services::uds::Activity::Idle, vec![guest.clone()], Vec::new(), None, &settings);
        let at = |menu: &mut Menu, field: Field, settings: &Settings| menu.cursor = fields(menu.page, &profile, settings).iter().position(|&at| at == field).unwrap();
        let mut menu = Menu { page: Page::Multiplayer, ..Menu::default() };
        at(&mut menu, Field::Found(0), &settings);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert_eq!(menu.page, Page::Player);
        assert_eq!(label(Field::Player, &settings, &game, &profile), ("Guest".into(), "Mario Kart 7".into()));
        assert!(!fields(menu.page, &profile, &settings).contains(&Field::Kick));
        at(&mut menu, Field::Invite, &settings);
        assert!(matches!(press(&mut menu, A, &mut settings, &mut game, &profile), Action::Invite(mac) if mac == guest.mac));
        at(&mut menu, Field::Favorited, &settings);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        let kept = crate::settings::Player { id: mac_string(&guest.mac), name: "Guest".into(), address: "100.64.0.5:24880".into() };
        assert_eq!(settings.favorites, [kept.clone()]);
        at(&mut menu, Field::Block, &settings);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert!(settings.blocked.is_empty());
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert_eq!((settings.blocked.len(), settings.favorites.len(), menu.page), (1, 0, Page::Multiplayer));
        at(&mut menu, Field::Blocked(0), &settings);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert!(settings.blocked.is_empty());
        set_wireless(zakuro_core::services::uds::Activity::Off, Vec::new(), Vec::new(), None, &settings);
    }

    /// a game whose ROM is gone names it, there is nothing to resume, and Quit
    /// quits at once.
    #[test]
    fn a_missing_rom_is_named_with_only_quit_to_pick() {
        let (mut settings, mut game, profile) = (Settings::default(), GameSettings::default(), Profile::default());
        let mut menu = Menu::default();
        menu.no_rom("roms/0004000000030800.3ds".into());
        assert_eq!(fields(menu.page, &profile, &settings), [Field::NoRom, Field::Quit]);
        assert_eq!(label(Field::NoRom, &settings, &game, &profile).0, "roms/0004000000030800.3ds");
        press(&mut menu, B, &mut settings, &mut game, &profile);
        assert!(menu.open && menu.page == Page::NoRom);
        menu.cursor = 1;
        assert!(matches!(press(&mut menu, A, &mut settings, &mut game, &profile), Action::Quit));
    }

    /// Download Play's page: a session whose game is built joined, one not
    /// built asks the host for its copy, offered at its size, and Leave once
    /// joined.
    #[test]
    fn download_play_joins_a_built_game_and_leaves() {
        let (mut settings, mut game, profile) = (Settings::default(), GameSettings::default(), Profile::default());
        let host = [0x40, 0xF4, 0x07, 1, 2, 3];
        let session = |child| Session { host, child, title: "MARIO KART 7".into(), player: "Stephen".into() };
        set_download(Download::Searching, vec![(session(0x0004_0001_0003_0800), true), (session(0x0004_0001_0003_0900), false)], "", Fetch::None);
        let mut menu = Menu::default();
        menu.download_play();
        assert_eq!(menu.page, Page::DownloadPlay);
        menu.cursor = 1;
        assert!(matches!(press(&mut menu, A, &mut settings, &mut game, &profile), Action::Download(mac) if mac == host));
        set_download(Download::Searching, Vec::new(), "MARIO KART 7", Fetch::Offer(116_400_000));
        assert_eq!(fields(menu.page, &profile, &settings)[..2], [Field::Accept, Field::Leave]);
        assert_eq!(label(Field::Accept, &settings, &game, &profile), ("Download MARIO KART 7".into(), "117 MB".into()));
        assert_eq!(label(Field::Leave, &settings, &game, &profile).0, "Cancel");
        menu.cursor = 0;
        assert!(matches!(press(&mut menu, A, &mut settings, &mut game, &profile), Action::Accept));
        set_download(Download::Searching, Vec::new(), "MARIO KART 7", Fetch::Getting(58_200_000, 116_400_000));
        assert_eq!(label(Field::Joining, &settings, &game, &profile).1, "Downloading 50%");
        set_download(Download::Searching, vec![(session(0x0004_0001_0003_0800), true)], "", Fetch::None);
        menu.cursor = 0;
        assert!(matches!(press(&mut menu, A, &mut settings, &mut game, &profile), Action::Join(mac) if mac == host));
        set_download(Download::Joined, Vec::new(), "MARIO KART 7", Fetch::None);
        assert_eq!(fields(menu.page, &profile, &settings)[..2], [Field::Joining, Field::Leave]);
        assert_eq!(label(Field::Joining, &settings, &game, &profile), ("MARIO KART 7".into(), "Waiting for the host".into()));
        menu.cursor = 1;
        assert!(matches!(press(&mut menu, A, &mut settings, &mut game, &profile), Action::Leave));
        set_download(Download::Searching, Vec::new(), "", Fetch::None);
    }

    /// a layout or filter picked is the game's own, a new default leaves
    /// another game's own alone, and off goes back to the default.
    #[test]
    fn a_games_screens_stay_over_a_new_default() {
        let (profile, mut settings) = (Profile::default(), Settings::default());
        let (mut one, mut two) = (GameSettings::default(), GameSettings::default());
        settings.show_screens_of(&mut one);
        assert_eq!(label(Field::OwnScreens, &settings, &one, &profile).1, "Off");
        change(Field::BuiltIn(1), 1, &mut settings, &mut one, &profile);
        assert_eq!((label(Field::OwnScreens, &settings, &one, &profile).1, label(Field::Open(Page::Filters), &settings, &one, &profile).1), ("On".into(), "LCD grid →".into()));
        settings.show_screens_of(&mut two);
        assert!(settings.screens.filter.is_empty());
        change(Field::BuiltIn(2), 1, &mut settings, &mut two, &profile);
        change(Field::SetDefault, 1, &mut settings, &mut two, &profile);
        assert!(two.screens.is_none() && settings.default_screens().filter == "Scanlines");
        settings.show_screens_of(&mut one);
        assert_eq!(settings.screens.filter, "LCD grid");
        change(Field::OwnScreens, 1, &mut settings, &mut one, &profile);
        assert!(one.screens.is_none() && settings.screens.filter == "Scanlines");
    }

    /// every page but the paused one opens from its parent, from one entry,
    /// and back from it lands on that entry. the cheats typed in come up
    /// from the keyboard.
    #[test]
    fn every_page_opens_from_its_parent_and_goes_back() {
        let (settings, profile) = (Settings::default(), Profile::default());
        for page in PAGES.into_iter().skip(1).filter(|&page| page != Page::Adding) {
            let opened = every(page.parent(), &profile, &settings).into_iter().flat_map(|(_, fields)| fields).filter(|&field| field == Field::Open(page)).count();
            assert_eq!(opened, 1, "{page:?}");
            if page.parent() != Page::Main {
                assert_eq!(page.parent().parent(), Page::Main, "{page:?}");
            }
            let mut menu = Menu { page, cursor: 3, ..Menu::default() };
            menu.back(&profile, &settings);
            assert_eq!((menu.page, fields(menu.page, &profile, &settings)[menu.cursor]), (page.parent(), Field::Open(page)));
        }
    }

    /// B, or Back, goes up a page at a time, and B on the paused page
    /// resumes. the menu opens again on the paused page.
    #[test]
    fn b_goes_back_a_page_at_a_time() {
        let (mut settings, mut game, profile) = (Settings::default(), GameSettings::default(), Profile::default());
        let mut menu = Menu::default();
        menu.show();
        select(&mut menu, Field::Open(Page::Controls), &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert_eq!((menu.page, menu.cursor), (Page::Controls, 0));
        select(&mut menu, Field::Open(Page::Buttons), &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert_eq!(menu.page, Page::Buttons);
        press(&mut menu, B, &mut settings, &mut game, &profile);
        assert_eq!((menu.page, fields(menu.page, &profile, &settings)[menu.cursor]), (Page::Controls, Field::Open(Page::Buttons)));
        press(&mut menu, B, &mut settings, &mut game, &profile);
        assert_eq!((menu.page, fields(menu.page, &profile, &settings)[menu.cursor]), (Page::Main, Field::Open(Page::Controls)));
        select(&mut menu, Field::Open(Page::Advanced), &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        select(&mut menu, Field::Open(Page::Graphics), &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        select(&mut menu, Field::Back, &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert_eq!((menu.page, fields(menu.page, &profile, &settings)[menu.cursor]), (Page::Advanced, Field::Open(Page::Graphics)));
        menu.open = false;
        menu.show();
        assert_eq!((menu.page, menu.cursor), (Page::Main, 0));
        assert!(matches!(press(&mut menu, B, &mut settings, &mut game, &profile), Action::Resume) && !menu.open);
    }

    /// every row under Speed but fast forward's is this game's, frame cap
    /// and power starting from the ones every game starts from, beside the
    /// screens' for every game.
    #[test]
    fn the_settings_page_keeps_this_games_own() {
        let (mut settings, mut game, profile) = (Settings { frame_cap: 20, power: Power::Saver, ..Settings::default() }, GameSettings::default(), Profile::default());
        let speed = every(Page::Settings, &profile, &Settings::default()).into_iter().find(|(section, _)| *section == "Speed").unwrap().1;
        assert_eq!(speed, [Field::FrameCap, Field::Toggle(36), Field::Toggle(38), Field::Power, Field::Toggle(0), Field::Toggle(29), Field::Toggle(30), Field::FrameSkip, Field::FastForward]);
        assert_eq!(label(Field::FrameCap, &settings, &game, &profile).1, "20 fps");
        let before = settings.clone();
        let skip = Advanced::of(&game, &profile).skip_right_eye;
        for field in [Field::FrameCap, Field::Power, Field::Toggle(29)] {
            change(field, 1, &mut settings, &mut game, &profile);
        }
        assert_eq!((game.frame_cap, game.power), (Some(30), Some(Power::Balanced)));
        assert_eq!(game.advanced.as_ref().map(|advanced| advanced.skip_right_eye), Some(!skip));
        assert_eq!(settings, before);
        change(Field::Layout, 1, &mut settings, &mut game, &profile);
        assert_ne!(settings, before);
    }

    /// the caps step through the ones the display can show, one it can't
    /// showing as the fastest it can, and old ones step on from where they
    /// were.
    #[test]
    fn caps_step_through_what_the_display_shows() {
        use crate::settings::UNLIMITED;
        let walk = |caps: &[u32], from: u32| (0..caps.len()).scan(from, |cap, _| Some(std::mem::replace(cap, step(caps, cap_among(*cap, caps), 1)))).collect::<Vec<_>>();
        let (sixty, one_twenty) = (crate::pacing::caps(Some(60.0)), crate::pacing::caps(Some(120.0)));
        assert_eq!(walk(&sixty, 20), [20, 30, 60]);
        assert_eq!(walk(&one_twenty, 60), [60, 90, 120, UNLIMITED, 20, 30]);
        assert_eq!([90, 120, UNLIMITED].map(|cap| cap_among(cap, &sixty)), [60, 60, 60]);
        assert_eq!(step(&sixty, cap_among(UNLIMITED, &sixty), 1), 20);
        assert_eq!(step(&one_twenty, cap_among(30, &one_twenty), -1), 20);
        let (mut settings, mut game, profile) = (Settings { interpolation: false, ..Settings::default() }, GameSettings { frame_cap: Some(UNLIMITED), ..GameSettings::default() }, Profile::default());
        assert!(["Unlimited", "60 fps"].contains(&label(Field::FrameCap, &settings, &game, &profile).1.as_str()));
        game.frame_cap = Some(90);
        assert!(["90 fps", "60 fps"].contains(&label(Field::FrameCap, &settings, &game, &profile).1.as_str()));
        assert_eq!(label(Field::Interpolate, &settings, &game, &profile), ("Frame interpolation".into(), "Off".into()));
        change(Field::Interpolate, 1, &mut settings, &mut game, &profile);
        assert_eq!(label(Field::Interpolate, &settings, &game, &profile).1, "On");
    }

    /// fast forward's speed is every game's, from 2x to unlimited.
    #[test]
    fn fast_forward_speed_steps_for_every_game() {
        let (mut settings, mut game, profile) = (Settings::default(), GameSettings::default(), Profile::default());
        let mut seen = Vec::new();
        for _ in 0..5 {
            seen.push(label(Field::FastForward, &settings, &game, &profile).1);
            change(Field::FastForward, 1, &mut settings, &mut game, &profile);
        }
        assert_eq!(seen, ["2x", "3x", "4x", "Unlimited", "2x"]);
        settings.fast_forward = 2;
        change(Field::FastForward, -1, &mut settings, &mut game, &profile);
        assert_eq!(label(Field::FastForward, &settings, &game, &profile).1, "Unlimited");
        assert_eq!(game, GameSettings::default());
    }

    /// play coins go by tens from what the game had, between 0 and 300,
    /// for every game.
    #[test]
    fn play_coins_go_by_tens() {
        let (mut settings, mut game, profile) = (Settings::default(), GameSettings::default(), Profile::default());
        for (from, by, to) in [(None, 1, 50), (Some(42), -1, 40), (Some(295), 1, 300), (Some(300), 1, 300), (Some(5), -1, 0), (Some(0), -1, 0)] {
            settings.play_coins = from;
            change(Field::PlayCoins, by, &mut settings, &mut game, &profile);
            assert_eq!(settings.play_coins, Some(to), "{from:?} {by}");
        }
        assert_eq!(game, GameSettings::default());
    }

    #[test]
    fn a_long_name_is_cut_short_to_fit() {
        let font = Font::load();
        let canvas = Canvas::new(&font, (640, 480));
        let name = "Mario & Luigi: Bowser's Inside Story + Bowser Jr.'s Journey";
        let short = shortened(&canvas, SMALL, name, 200.0);
        assert!(short.ends_with("...") && canvas.measure(SMALL, &short) <= 200.0, "{short}");
        assert_eq!(shortened(&canvas, SMALL, "Pokémon Omega Ruby", 200.0), "Pokémon Omega Ruby");
    }

    /// and so does the help of every profile's options.
    #[test]
    fn the_profiles_help_fits_too() {
        let font = Font::load();
        let canvas = Canvas::new(&font, (640, 480));
        let titles = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../titles");
        for entry in std::fs::read_dir(titles).unwrap() {
            let path = entry.unwrap().path().join("profile.toml");
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let profile: Profile = toml::from_str(&text).unwrap();
            for option in &profile.options {
                let lines = wrap(&canvas, SMALL, &option.help, 400.0 - 28.0);
                assert!(lines.len() <= 2, "{}: {lines:?}", path.display());
            }
        }
    }

    /// the renderer row shows everywhere and changes where the build has
    /// Vulkan, the driver row shows only once Vulkan is chosen.
    #[test]
    fn the_graphics_rows_need_vulkan() {
        let profile = Profile::default();
        let (gles, vulkan) = (Settings::default(), Settings { renderer: Some(Renderer::Vulkan), ..Settings::default() });
        assert_eq!((takes_vulkan(&gles), takes_vulkan(&vulkan)), (zakuro_gpu::VULKAN_BUILT, zakuro_gpu::VULKAN_BUILT));
        assert!(!useful(Field::GpuDriver, &gles));
        let graphics = sections(Page::Device, &profile, &gles).into_iter().find(|(section, _)| *section == "Graphics").map(|(_, fields)| fields);
        assert_eq!(graphics, Some(vec![Field::Renderer]));
        if !zakuro_gpu::VULKAN_BUILT {
            assert!(!useful(Field::GpuDriver, &vulkan));
        }
    }

    /// the renderer and the driver step through theirs for every game, a
    /// driver gone since showing its folder's name.
    #[test]
    fn the_renderer_and_driver_cycle() {
        let _one = PICKER.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut settings, mut game, profile) = (Settings::default(), GameSettings::default(), Profile::default());
        assert_eq!((settings.renderer, label(Field::Renderer, &settings, &game, &profile).1.as_str()), (None, "OpenGL ES"));
        let mut renderers = Vec::new();
        for by in [1, 1, -1] {
            change(Field::Renderer, by, &mut settings, &mut game, &profile);
            renderers.push(label(Field::Renderer, &settings, &game, &profile).1);
        }
        assert_eq!(renderers, ["Vulkan", "OpenGL ES", "Vulkan"]);
        assert_eq!(settings.renderer, Some(Renderer::Vulkan));
        let dir = std::env::temp_dir().join(format!("pn-menu-drivers-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("mesa-25")).unwrap();
        std::fs::write(dir.join("mesa-25").join("meta.json"), r#"{"name": "Mesa Turnip", "driverVersion": "25.1.0", "libraryName": "libvulkan_freedreno.so"}"#).unwrap();
        *DRIVERS.lock().unwrap() = Some(Arc::new(crate::settings::drivers(&dir, true)));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(useful(Field::GpuDriver, &settings), zakuro_gpu::VULKAN_BUILT);
        let mut picked = Vec::new();
        for by in [1, 1, 1, -1] {
            change(Field::GpuDriver, by, &mut settings, &mut game, &profile);
            picked.push((settings.gpu_driver.clone().unwrap_or_default(), label(Field::GpuDriver, &settings, &game, &profile).1));
        }
        let names = picked.iter().map(|(name, label)| (name.as_str(), label.as_str())).collect::<Vec<_>>();
        assert_eq!(names, [("turnip", "Turnip 26.3.2 (built in)"), ("mesa-25", "Mesa Turnip 25.1.0 (added)"), ("system", "System"), ("mesa-25", "Mesa Turnip 25.1.0 (added)")]);
        settings.gpu_driver = Some("gone".into());
        assert_eq!(label(Field::GpuDriver, &settings, &game, &profile).1, "gone");
        change(Field::GpuDriver, 1, &mut settings, &mut game, &profile);
        assert_eq!(settings.gpu_driver.as_deref(), Some("turnip"));
        assert_eq!(game, GameSettings::default());
    }

    /// Import driver shows in the Android app on an Adreno where Vulkan can
    /// draw, with OpenGL ES chosen too and no driver added yet, and not on a
    /// PC or a Linux handheld.
    #[test]
    fn import_driver_shows_in_the_app_on_an_adreno() {
        let profile = Profile::default();
        let (gles, vulkan) = (Settings::default(), Settings { renderer: Some(Renderer::Vulkan), ..Settings::default() });
        for settings in [&gles, &vulkan] {
            let shown = [(true, true), (true, false), (false, true), (false, false)].map(|(android, adreno)| adds_drivers(android, adreno, settings));
            assert_eq!(shown, [zakuro_gpu::VULKAN_BUILT, false, false, false]);
            assert!(!useful(Field::ImportDriver, settings));
            assert!(!fields(Page::Device, &profile, settings).contains(&Field::ImportDriver));
        }
        let graphics = every(Page::Device, &profile, &Settings::default()).into_iter().find(|(section, _)| *section == "Graphics").map(|(_, fields)| fields);
        assert_eq!(graphics, Some(vec![Field::Renderer, Field::GpuDriver, Field::GlDriver, Field::ImportDriver]));
    }

    /// Import driver asks for the picker, and not again while a driver goes
    /// in; one put in is chosen and the list read again; the row says how it
    /// went, Failed with no picker to ask.
    #[test]
    fn an_imported_driver_is_chosen_and_the_row_says_how_it_went() {
        let _one = PICKER.lock().unwrap_or_else(PoisonError::into_inner);
        static ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let (mut settings, mut game, profile) = (Settings { renderer: Some(Renderer::Vulkan), ..Settings::default() }, GameSettings::default(), Profile::default());
        let mut menu = Menu { open: true, page: Page::Device, ..Menu::default() };
        let mut frame = |settings: &mut Settings| menu.input(&HashSet::new(), settings, &mut game, &profile);
        let row = |settings: &Settings| label(Field::ImportDriver, settings, &GameSettings::default(), &Profile::default()).1;
        assert_eq!(label(Field::ImportDriver, &settings, &GameSettings::default(), &profile), ("Import driver".into(), String::new()));
        pick_driver();
        assert_eq!(row(&settings), "Failed");
        crate::PICK_DRIVER.set(|| ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 2).unwrap();
        pick_driver();
        assert_eq!((row(&settings), ASKED.load(std::sync::atomic::Ordering::Relaxed)), (String::new(), 1));
        assert!(matches!(frame(&mut settings), Action::None));
        driver_picked(Picked::Installing);
        assert!(matches!(frame(&mut settings), Action::Redraw));
        assert!(matches!(frame(&mut settings), Action::None));
        assert_eq!(row(&settings), "Installing");
        pick_driver();
        assert_eq!(ASKED.load(std::sync::atomic::Ordering::Relaxed), 1);
        let listed = drivers();
        driver_picked(Picked::Installed("mesa-25".into()));
        assert!(matches!(frame(&mut settings), Action::Changed));
        assert_eq!((settings.gpu_driver.as_deref(), row(&settings).as_str()), (Some("mesa-25"), "Installed"));
        assert!(DRIVERS.lock().unwrap().as_ref().is_none_or(|now| !Arc::ptr_eq(now, &listed)));
        let dir = std::env::temp_dir().join(format!("pn-menu-imported-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("mesa-25")).unwrap();
        std::fs::write(dir.join("mesa-25").join("meta.json"), r#"{"name": "Mesa Turnip", "driverVersion": "25.1.0", "libraryName": "libvulkan_freedreno.so"}"#).unwrap();
        *DRIVERS.lock().unwrap() = Some(Arc::new(crate::settings::drivers(&dir, true)));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(label(Field::GpuDriver, &settings, &GameSettings::default(), &profile).1, "Mesa Turnip 25.1.0 (added)");
        for (outcome, said) in [(Picked::NotDriver, "Not a driver"), (Picked::Failed, "Failed"), (Picked::Nothing, "")] {
            driver_picked(outcome);
            assert!(matches!(frame(&mut settings), Action::Redraw));
            assert_eq!(row(&settings), said);
        }
        pick_driver();
        assert_eq!((row(&settings), ASKED.load(std::sync::atomic::Ordering::Relaxed)), (String::new(), 2));
        pick_driver();
        assert_eq!(row(&settings), "Failed");
        assert_eq!(settings.gpu_driver.as_deref(), Some("mesa-25"));
    }

    /// a 3DS button steps through the handheld's, back to default, and back
    /// on the page lands on the row that opened it.
    #[test]
    fn the_button_page_maps_and_goes_back() {
        let (mut settings, mut game, profile) = (Settings::default(), GameSettings::default(), Profile::default());
        change(Field::Map(0), 1, &mut settings, &mut game, &profile);
        assert_eq!(game.buttons.get("A"), Some(&Key::A));
        change(Field::Map(0), -1, &mut settings, &mut game, &profile);
        change(Field::Map(0), -1, &mut settings, &mut game, &profile);
        assert_eq!(game.buttons.get("A"), Some(&Key::Off));
        change(Field::Unmap, 1, &mut settings, &mut game, &profile);
        assert!(game.buttons.is_empty());
        let mut menu = Menu { page: Page::Buttons, ..Menu::default() };
        menu.back(&profile, &settings);
        assert_eq!((menu.page, fields(menu.page, &profile, &settings)[menu.cursor]), (Page::Controls, Field::Open(Page::Buttons)));
    }

    /// the cheats page: an import adds files above the help and keeps the
    /// cursor, a cheat switches, one writing into the game's code says a build
    /// puts it there, and back lands on the row that opened it.
    #[test]
    fn the_cheats_page_imports_switches_them_and_goes_back() {
        let _one = CHEATS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let root = zakuro_core::folders::Folders::new(std::env::temp_dir().join(format!("pn-menu-cheats-{}", std::process::id())).join("Pocket Native"));
        let data = root.saves("0004000000055D00");
        std::fs::create_dir_all(&data).unwrap();
        let (cheats, _) = crate::cheats::Cheats::load(&root, &data, 0x0004_0000_0005_5D00, 0x0010_0000..0x0020_0000, &mut Default::default());
        crate::cheats::set(cheats);
        std::fs::create_dir_all(root.cheats_folder()).unwrap();
        std::fs::write(root.cheats("0004000000055D00"), "[Max money]\n*citra_enabled\n08123456 0098967F\n[Code patch]\n00101000 E3A00001\n[Code jump]\nDD000000 00000002\n00101000 E3A00001\nD0000000 00000000\n").unwrap();
        let (mut settings, mut game, profile) = (Settings::default(), GameSettings::default(), Profile::default());
        let mut menu = Menu { page: Page::Cheats, ..Menu::default() };
        assert_eq!(fields(Page::Cheats, &profile, &settings), [Field::NoCheats, Field::Import, Field::Add, Field::Back]);
        assert_eq!(label(Field::NoCheats, &settings, &game, &profile).1, "Pocket Native/cheats");
        assert_eq!(label(Field::Import, &settings, &game, &profile).1, "0004000000055D00.txt");
        select(&mut menu, Field::Import, &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert_eq!(fields(Page::Cheats, &profile, &settings)[menu.cursor], Field::Import);
        assert_eq!(label(Field::Import, &settings, &game, &profile).1, "3 added");
        select(&mut menu, Field::Cheat(0), &profile);
        press(&mut menu, RIGHT, &mut settings, &mut game, &profile);
        let labels = [Field::Cheat(0), Field::Cheat(1), Field::Cheat(2)].map(|field| label(field, &settings, &game, &profile));
        assert_eq!(labels, [("Max money", "Off"), ("Code patch", "Off"), ("Code jump", "Off, no effect")].map(|(name, value)| (name.to_owned(), value.to_owned())));
        assert_eq!(help(Field::Cheat(1), &profile), CODE_HELP);
        assert_eq!(help(Field::Cheat(2), &profile), "Patches game code, which Pocket Native can't apply.");
        assert_eq!(label(Field::Open(Page::Cheats), &settings, &game, &profile).1, "→");
        let font = Font::load();
        let canvas = Canvas::new(&font, (640, 480));
        for field in [Field::Open(Page::Cheats), Field::Cheat(0), Field::Cheat(1), Field::Cheat(2), Field::Import, Field::NoCheats] {
            assert!(wrap(&canvas, SMALL, help(field, &profile), 400.0 - 28.0).len() <= 2, "{field:?}");
        }
        menu.back(&profile, &settings);
        assert_eq!((menu.page, fields(menu.page, &profile, &settings)[menu.cursor]), (Page::Game, Field::Open(Page::Cheats)));
        std::fs::remove_dir_all(root.root().parent().unwrap()).unwrap();
    }

    /// a row of the buttons page binds the next key pressed, or stick
    /// pushed, on this game's mapping or every game's; B, FN or waiting
    /// cancels, X clears it and clears it again back to unset.
    #[test]
    fn a_button_binds_by_pressing_it() {
        let (mut settings, mut game, profile) = (Settings::default(), GameSettings::default(), Profile::default());
        let mut menu = Menu { open: true, page: Page::Buttons, ..Menu::default() };
        select(&mut menu, Field::Map(8), &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert!(menu.binding());
        assert!(matches!(press(&mut menu, input::R3, &mut settings, &mut game, &profile), Action::Changed));
        assert_eq!((game.buttons.get("ZL"), menu.binding()), (Some(&Key::R3), false));
        press(&mut menu, A, &mut settings, &mut game, &profile);
        press(&mut menu, input::LEFT_STICK[1], &mut settings, &mut game, &profile);
        assert_eq!(game.buttons.get("ZL"), Some(&Key::LeftStickDown));
        for cancel in [B, FN] {
            press(&mut menu, A, &mut settings, &mut game, &profile);
            press(&mut menu, cancel, &mut settings, &mut game, &profile);
            assert_eq!((game.buttons.get("ZL"), menu.binding()), (Some(&Key::LeftStickDown), false));
        }
        press(&mut menu, A, &mut settings, &mut game, &profile);
        menu.bind(&HashSet::new(), &mut settings, &mut game, Instant::now() + WAIT);
        assert!(!menu.binding());
        press(&mut menu, X, &mut settings, &mut game, &profile);
        assert_eq!(game.buttons.get("ZL"), Some(&Key::Off));
        assert_eq!(menu.row(Field::Map(8), &settings, &game, &profile), ("3DS ZL".into(), "Off".into(), false));
        press(&mut menu, X, &mut settings, &mut game, &profile);
        assert_eq!(game.buttons.get("ZL"), None);
        // every game's, which this game's goes over
        select(&mut menu, Field::Layer, &profile);
        press(&mut menu, RIGHT, &mut settings, &mut game, &profile);
        select(&mut menu, Field::Map(0), &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        press(&mut menu, input::Y, &mut settings, &mut game, &profile);
        assert_eq!((settings.mapping.get("A"), game.buttons.get("A")), (Some(&Key::Y), None));
        assert_eq!(menu.row(Field::Map(0), &settings, &game, &profile).1, "Y");
        game.buttons.insert("A".into(), Key::L2);
        assert_eq!(menu.row(Field::Map(0), &settings, &game, &profile).1, "Y");
        menu.all_games = false;
        assert_eq!(menu.row(Field::Map(0), &settings, &game, &profile), ("3DS A".into(), "L2".into(), false));
        assert_eq!(menu.row(Field::Map(1), &settings, &game, &profile), ("3DS B".into(), "B".into(), true));
    }

    /// a shortcut binds the most keys held together once they are let go;
    /// B alone cancels, and the menu's combos stay its own.
    #[test]
    fn a_shortcut_binds_by_holding_it() {
        let (mut settings, mut game, profile) = (Settings::default(), GameSettings::default(), Profile::default());
        let mut menu = Menu { open: true, page: Page::Shortcuts, ..Menu::default() };
        select(&mut menu, Field::Shortcut(2), &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        let mut hold = |keys: &[u16], menu: &mut Menu| {
            let _one = PICKER.lock().unwrap_or_else(PoisonError::into_inner);
            menu.input(&keys.iter().copied().collect(), &mut settings, &mut game, &profile)
        };
        hold(&[input::SELECT], &mut menu);
        hold(&[input::SELECT, input::R1], &mut menu);
        hold(&[input::R1], &mut menu);
        assert!(menu.binding());
        assert!(matches!(hold(&[], &mut menu), Action::Changed));
        assert!(!menu.binding());
        assert_eq!(settings.shortcuts.get("Swap"), Some(&vec!["Select+R1".to_owned()]));
        press(&mut menu, A, &mut settings, &mut game, &profile);
        press(&mut menu, B, &mut settings, &mut game, &profile);
        assert_eq!((settings.shortcuts.get("Swap").map(Vec::len), menu.binding()), (Some(1), false));
        press(&mut menu, A, &mut settings, &mut game, &profile);
        for keys in [&[input::L3][..], &[input::L3, input::R2], &[]] {
            let _one = PICKER.lock().unwrap_or_else(PoisonError::into_inner);
            menu.input(&keys.iter().copied().collect(), &mut settings, &mut game, &profile);
        }
        assert_eq!(settings.shortcuts.get("Swap"), Some(&vec!["Select+R1".to_owned()]));
        assert!(menu.said.is_some());
        press(&mut menu, X, &mut settings, &mut game, &profile);
        assert_eq!(menu.row(Field::Shortcut(2), &settings, &game, &profile), ("Swap screens".into(), "Off".into(), false));
        press(&mut menu, X, &mut settings, &mut game, &profile);
        assert_eq!(menu.row(Field::Shortcut(2), &settings, &game, &profile), ("Swap screens".into(), "FN+L1, L3+L1, L2".into(), true));
        select(&mut menu, Field::Shortcut(0), &profile);
        press(&mut menu, X, &mut settings, &mut game, &profile);
        assert_eq!(menu.row(Field::Shortcut(0), &settings, &game, &profile).1, "FN, L3+R2");
    }

    /// what the help line says while a row waits, and of a key that is two
    /// things, fits its two lines, with the longest names.
    #[test]
    fn the_binding_words_fit_their_two_lines() {
        let font = Font::load();
        let canvas = Canvas::new(&font, (640, 480));
        let (mut settings, game) = (Settings { right_stick: RightStick::CStick, ..Settings::default() }, GameSettings { buttons: [("Touch".to_owned(), Key::RightStickRight)].into(), ..GameSettings::default() });
        settings.shortcuts.insert("RightStick".into(), vec!["RightStickRight".into()]);
        let menu = Menu::default();
        let said = input::set_shortcut(&mut settings.clone(), Shortcut::Quit, &[input::L3, input::R2], false).unwrap_err();
        let notes = [menu.note(Field::Map(8), &settings, &game), menu.note(Field::Shortcut(6), &settings, &game)];
        assert!(notes.iter().all(Option::is_some), "{notes:?}");
        for text in [BIND_KEY, BIND_COMBO, said].into_iter().chain(notes.iter().flatten().map(String::as_str)) {
            assert!(wrap(&canvas, SMALL, text, 400.0 - 28.0).len() <= 2, "{text}");
        }
    }

    /// Add cheats opens the keyboard; the page after lists what goes in,
    /// duplicates and invalid lines, with the summary on Add; Edit goes back
    /// to the keyboard and B onto Add cheats; Add puts them in off, the
    /// cursor on the first.
    #[test]
    fn add_cheats_shows_what_goes_in_then_adds_them_off() {
        let _one = CHEATS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let root = std::env::temp_dir().join(format!("pn-menu-add-{}", std::process::id()));
        let folder = zakuro_core::folders::Folders::new(&root);
        std::fs::create_dir_all(folder.saves("0004000000055D00")).unwrap();
        std::fs::create_dir_all(folder.cheats_folder()).unwrap();
        std::fs::write(folder.cheats("0004000000055D00"), "[Max money]\n*citra_enabled\n08123456 0098967F\n").unwrap();
        let (cheats, _) = crate::cheats::Cheats::load(&folder, &folder.saves("0004000000055D00"), 0x0004_0000_0005_5D00, 0x0010_0000..0x0020_0000, &mut Default::default());
        crate::cheats::set(cheats);
        let (mut settings, mut game, profile) = (Settings::default(), GameSettings::default(), Profile::default());
        let mut menu = Menu { page: Page::Cheats, ..Menu::default() };
        assert_eq!(fields(Page::Cheats, &profile, &settings), [Field::Cheat(0), Field::Import, Field::Add, Field::Back]);
        select(&mut menu, Field::Add, &profile);
        assert!(matches!(press(&mut menu, A, &mut settings, &mut game, &profile), Action::Type(Typing::Cheats)));
        assert!(!crate::cheats::lock().type_in("[Max money]\n00000000 00000001\n[Moon jump]\n*citra_enabled\ndd000000 00000002\n10001000 0000ffff\nnot a code\n".into()));
        menu.adding(&profile, &settings);
        assert_eq!(fields(Page::Adding, &profile, &settings), [Field::Adding(0), Field::Adding(1), Field::NotCode(0), Field::Save, Field::Edit, Field::Back]);
        assert_eq!(fields(Page::Adding, &profile, &settings)[menu.cursor], Field::Save);
        let labels = [Field::Adding(0), Field::Adding(1), Field::NotCode(0), Field::Save].map(|field| label(field, &settings, &game, &profile));
        let said = [("Max money", "Duplicate"), ("Moon jump", "2 lines"), ("not a code", ""), ("Add", "1 cheat, 2 lines")];
        assert_eq!(labels, said.map(|(name, value)| (name.to_owned(), value.to_owned())));
        let font = Font::load();
        let mut canvas = Canvas::new(&font, (640, 480));
        for field in [Field::Add, Field::Adding(0), Field::Adding(1), Field::NotCode(0), Field::Save, Field::Edit] {
            assert!(wrap(&canvas, SMALL, help(field, &profile), 400.0 - 28.0).len() <= 2, "{field:?}");
        }
        menu.draw(&mut canvas, &settings, &game, &profile, "Game");
        select(&mut menu, Field::Edit, &profile);
        assert!(matches!(press(&mut menu, A, &mut settings, &mut game, &profile), Action::Type(Typing::Cheats)));
        press(&mut menu, B, &mut settings, &mut game, &profile);
        assert_eq!((menu.page, fields(menu.page, &profile, &settings)[menu.cursor]), (Page::Cheats, Field::Add));
        menu.adding(&profile, &settings);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert_eq!((menu.page, fields(menu.page, &profile, &settings)[menu.cursor]), (Page::Cheats, Field::Cheat(1)));
        let labels = [Field::Cheat(0), Field::Cheat(1), Field::Add].map(|field| label(field, &settings, &game, &profile));
        assert_eq!(labels, [("Max money", "On"), ("Moon jump", "Off"), ("Add cheats", "1 added")].map(|(name, value)| (name.to_owned(), value.to_owned())));
        assert_eq!(std::fs::read_to_string(folder.cheats("0004000000055D00")).unwrap(), "[Max money]\n*citra_enabled\n08123456 0098967F\n\n[Moon jump]\nDD000000 00000002\n10001000 0000FFFF\n\n");
        std::fs::remove_dir_all(root).unwrap();
    }
}
