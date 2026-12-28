//! what the menu sets: the screens, performance and controls for every game,
//! in the configuration directory, and each game's own options, in its data
//! directory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zakuro_core::services::cfg::{LANGUAGE_ENGLISH, REGION_USA};

#[path = "../../recompiler/src/phone.rs"]
#[allow(dead_code)]
mod phone;

/// a device with power to spare, a PC's processor or an A78's or newer
/// with 6.5 GB or more: fewer speed hacks and twice the resolution by
/// default. ZAKURO_STRONG=0 or 1 says instead.
pub fn strong() -> bool {
    static STRONG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *STRONG.get_or_init(|| match std::env::var("ZAKURO_STRONG").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => {
            let read = |path| std::fs::read_to_string(path).unwrap_or_default();
            let (cpuinfo, meminfo) = (read("/proc/cpuinfo"), read("/proc/meminfo"));
            let kib = meminfo.lines().find_map(|line| line.strip_prefix("MemTotal:")?.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0);
            let strong = if cpuinfo.contains("vendor_id") { kib >= 6_815_744 } else { phone::judge(&cpuinfo, &meminfo).tier == phone::Tier::Fine };
            log::info!("{} device, its defaults", if strong { "a strong" } else { "a small" });
            strong
        }
    })
}

/// whether every core is an A35 or A53, too slow for 60 pictures a second.
fn small_cores(cpuinfo: &str) -> bool {
    let mut parts = cpuinfo.lines().filter_map(|line| line.strip_prefix("CPU part")?.split_once("0x")).map(|(_, part)| part.trim()).peekable();
    parts.peek().is_some() && parts.all(|part| matches!(part, "d03" | "d04"))
}

fn default_cap() -> u32 {
    static CAP: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| if !strong() && small_cores(&std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default()) { 30 } else { 60 })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Layout {
    BigTop,
    TopOnly,
    SideBySide,
    Original,
    BigBeside,
    /// the small screen over a corner of the big one.
    Overlay,
    /// the big screen with both small beside it.
    Hybrid,
    /// as the player placed them.
    Custom,
}

/// the corner of the big screen the small one is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Corner {
    TopRight,
    TopLeft,
    #[default]
    BottomRight,
    BottomLeft,
}

impl Corner {
    pub const ALL: [Corner; 4] = [Corner::TopRight, Corner::TopLeft, Corner::BottomRight, Corner::BottomLeft];
}

/// where the player put a screen, four numbers in the file: its middle in parts of the display, its
/// size in parts of the biggest that fits, and how solid it is in percent,
/// 0 for not shown.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f32; 4]", into = "[f32; 4]")]
pub struct Spot {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub solid: u32,
}

impl From<[f32; 4]> for Spot {
    fn from([x, y, size, solid]: [f32; 4]) -> Spot {
        Spot { x, y, size, solid: solid as u32 }
    }
}

impl From<Spot> for [f32; 4] {
    fn from(spot: Spot) -> [f32; 4] {
        [spot.x, spot.y, spot.size, spot.solid as f32]
    }
}

/// the screens stretched over the display they are on rather than kept in
/// shape, with a screen on each display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Stretch {
    #[default]
    Off,
    Top,
    Bottom,
    Both,
}

impl Stretch {
    pub const ALL: [Stretch; 4] = [Stretch::Off, Stretch::Top, Stretch::Bottom, Stretch::Both];

    /// whether the top screen, or else the bottom one, is stretched.
    pub fn stretches(self, top: bool) -> bool {
        matches!((self, top), (Stretch::Both, _) | (Stretch::Top, true) | (Stretch::Bottom, false))
    }
}

/// the screens' shape: the top one's as on the console, scaled by whole
/// pixels, made narrower or wider, both stretched over the room they have, or
/// the top one cut to its 4:3 middle, its sides left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Aspect {
    #[default]
    Original,
    Integer,
    FourThree,
    SixteenTen,
    SixteenNine,
    Stretch,
    Crop,
}

/// widescreen on, off, or on where the display is wider than 5:3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Widescreen {
    #[default]
    Auto,
    On,
    Off,
}

impl Aspect {
    pub const ALL: [Aspect; 7] = [Aspect::Original, Aspect::Integer, Aspect::FourThree, Aspect::SixteenTen, Aspect::SixteenNine, Aspect::Stretch, Aspect::Crop];

    /// the top screen's width over its height.
    pub fn ratio(self) -> f32 {
        match self {
            Aspect::FourThree | Aspect::Crop => 4.0 / 3.0,
            Aspect::SixteenTen => 16.0 / 10.0,
            Aspect::SixteenNine => 16.0 / 9.0,
            Aspect::Original | Aspect::Integer | Aspect::Stretch => 5.0 / 3.0,
        }
    }

    /// how much of the top screen's width is left out each side: a tenth of
    /// its 400 pixels, for the 320 in the middle, cropped.
    pub fn crop(self) -> f32 {
        if self == Aspect::Crop { 0.1 } else { 0.0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Power {
    Saver,
    Balanced,
    Performance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Speed {
    Slow,
    Normal,
    Fast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Buttons {
    Nintendo,
    Xbox,
}

/// what a stick moves: the circle pad, the d-pad, the touch cursor, the
/// C-stick, or nothing but what its pushes are bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stick {
    CirclePad,
    Dpad,
    Touch,
    CStick,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Dpad {
    Dpad,
    CirclePad,
    Touch,
}

/// the right stick as the touch cursor, or as the New 3DS's C-stick with L2
/// and R2 as ZL and ZR, or the circle pad or the d-pad, or nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RightStick {
    Cursor,
    CStick,
    CirclePad,
    Dpad,
    Off,
}

/// a stick's axes the other way: across, up and down, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Invert {
    #[default]
    Off,
    X,
    Y,
    Both,
}

/// whether the touch cursor is drawn over the bottom screen: always, never,
/// or on a handheld with two screens, whose bottom one takes a finger, only
/// for a moment after the stick or the d-pad moved it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Cursor {
    #[default]
    Auto,
    Shown,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rotation {
    Auto,
    Clockwise,
    CounterClockwise,
    UpsideDown,
    Off,
}

/// an Azahar room local play goes through: none, one joined, or one this
/// device opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoomMode {
    #[default]
    Off,
    Join,
    Host,
}

/// what draws the games, from the next start: OpenGL ES, or Vulkan where
/// the build has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Renderer {
    #[default]
    Gles,
    Vulkan,
}

/// the layout and the filter, which a game has its own of or goes by the
/// default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Screens {
    pub layout: Layout,
    /// the bottom screen in the top one's place.
    pub swapped: bool,
    /// the filter over the screens, its path in the filters folder or the
    /// name of one built in, empty for none.
    pub filter: String,
    /// Overlay's small screen: its corner, its height and how solid it is,
    /// in percent of the big one's.
    pub small_corner: Corner,
    pub small_size: u32,
    pub small_solid: u32,
    /// Custom's two screens on a display on its side and upright.
    pub custom_sideways: Option<[Spot; 2]>,
    pub custom_upright: Option<[Spot; 2]>,
}

impl Default for Screens {
    fn default() -> Self {
        Screens { layout: Layout::BigTop, swapped: false, filter: String::new(), small_corner: Corner::default(), small_size: 35, small_solid: 75, custom_sideways: None, custom_upright: None }
    }
}

/// a player kept in a list, by their device's address in local play.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Player {
    pub id: String,
    pub name: String,
    /// where they were last heard, for a favorite found again over a VPN.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// the screens as they are now, the game's own or the default.
    #[serde(skip)]
    pub screens: Screens,
    /// the ones of every game without its own.
    #[serde(rename = "screens")]
    pub default_screens: Option<Screens>,
    /// the layout used last, before there was a default.
    pub(crate) layout: Option<Layout>,
    pub(crate) swapped: Option<bool>,
    pub smooth: bool,
    /// with a screen on each display, which of them fill their displays
    /// rather than keep their shape with bars.
    pub stretched: Stretch,
    pub aspect: Aspect,
    /// the top screen's 3D drawn wider for a screen wider than 5:3, which
    /// is 16:9 where the aspect would keep the 3DS's.
    pub widescreen: Widescreen,
    /// how many times the console's resolution the GPU draws at, 0.5 to 10,
    /// from the next start.
    #[serde(deserialize_with = "resolution")]
    pub resolution: f32,
    /// the top screen's pictures filled in with ones between each two, up
    /// to the frame cap.
    pub interpolation: bool,
    /// the setting interpolation was before, the pictures a second it
    /// filled up to, 30 or 60, 0 for none: read once into interpolation and
    /// the frame cap.
    #[serde(skip_serializing)]
    pub interpolate_to: u32,
    pub show_fps: bool,
    /// the battery and the time under the screens.
    pub show_clock: bool,
    /// the box while new shaders build.
    pub show_building: bool,
    /// the word in the top right corner while the game saves.
    pub show_saving: bool,
    /// the picture turned onto a sideways panel, as ZAKURO_PANEL_ROTATE
    /// does, which Auto leaves to.
    pub rotation: Rotation,
    /// the frame cap and power a game starts from, before it has its own.
    /// the cap is in pictures a second, UNLIMITED for the display's rate.
    pub frame_cap: u32,
    pub power: Power,
    /// how many times as fast the game runs while fast forward is on,
    /// UNLIMITED for as fast as it goes.
    pub fast_forward: u32,
    pub touch_speed: Speed,
    pub cursor: Cursor,
    pub buttons: Buttons,
    pub left_stick: Stick,
    /// the d-pad as the circle pad or the touch cursor, for handhelds short
    /// of sticks.
    pub dpad: Dpad,
    /// the right stick as the touch cursor or the C-stick, R3 switching it.
    pub right_stick: RightStick,
    /// tilting with L2 and the right stick the other way, left and right
    /// or up and down.
    pub reverse_tilt_x: bool,
    pub reverse_tilt_y: bool,
    pub left_invert: Invert,
    pub right_invert: Invert,
    /// how far each stick goes before it counts, in percent of its travel.
    pub left_dead_zone: u32,
    pub right_dead_zone: u32,
    /// the buttons of every game, as a game's own are kept, which a game's
    /// own go over one by one.
    #[serde(deserialize_with = "known_keys")]
    pub mapping: BTreeMap<String, Key>,
    /// the shortcuts changed, each to its combos of the handheld's buttons,
    /// "FN+L1", held in that order; none for one turned off.
    pub shortcuts: BTreeMap<String, Vec<String>>,
    /// buttons and sticks drawn over the screens, for a touch screen with
    /// no gamepad.
    pub touch_controls: bool,
    /// how solid they are, in percent.
    pub touch_solid: u32,
    /// the owner's name games are told.
    pub name: String,
    /// local play with other devices on the network.
    pub local_wireless: bool,
    /// devices to play with that broadcasts don't reach, "192.168.1.20" or
    /// with a port.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub wireless_peers: Vec<String>,
    /// players kept, and players nothing is taken from or sent to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub favorites: Vec<Player>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocked: Vec<Player>,
    /// the first port local play listens on.
    pub wireless_port: u16,
    /// this device's address in local play, made the first time it's on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wireless_mac: Option<String>,
    /// an Azahar room in place of the LAN, its address, "host" or
    /// "host:port", and its password.
    pub room: RoomMode,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub room_address: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub room_password: String,
    /// the play coins every game is told once set, each game's own until
    /// then.
    pub play_coins: Option<u16>,
    /// what draws once chosen, Defaults' until then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renderer: Option<Renderer>,
    /// the driver Vulkan draws with once chosen: "system", or a folder in
    /// the drivers folder, as adrenotools packs them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_driver: Option<String>,
    /// OpenGL ES with the driver the engine carries, where it has one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub carried_gl: bool,
    /// where the app looks for games to add, none for the 3DS folder beside
    /// Pocket Native's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rom_folder: Option<PathBuf>,
    /// a game's shaders built as the app adds or updates it.
    pub precache: bool,
    /// a game's file left where it was once added.
    pub keep_rom: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            screens: Screens::default(),
            default_screens: None,
            layout: None,
            swapped: None,
            smooth: true,
            stretched: Stretch::Off,
            aspect: Aspect::Original,
            widescreen: Widescreen::Auto,
            resolution: if strong() { 2.0 } else { 1.0 },
            interpolation: false,
            interpolate_to: 0,
            show_fps: false,
            show_clock: true,
            show_building: true,
            show_saving: true,
            rotation: Rotation::Auto,
            frame_cap: default_cap(),
            power: Power::Performance,
            fast_forward: 2,
            touch_speed: Speed::Normal,
            cursor: Cursor::Auto,
            buttons: Buttons::Nintendo,
            left_stick: Stick::CirclePad,
            dpad: Dpad::Dpad,
            right_stick: RightStick::Cursor,
            reverse_tilt_x: false,
            reverse_tilt_y: false,
            left_invert: Invert::Off,
            right_invert: Invert::Off,
            left_dead_zone: 11,
            right_dead_zone: 11,
            mapping: BTreeMap::new(),
            shortcuts: BTreeMap::new(),
            touch_controls: cfg!(target_os = "android"),
            touch_solid: 20,
            name: "Player".into(),
            local_wireless: false,
            wireless_peers: Vec::new(),
            favorites: Vec::new(),
            blocked: Vec::new(),
            wireless_port: zakuro_core::wireless::DEFAULT_PORT,
            wireless_mac: None,
            room: RoomMode::Off,
            room_address: String::new(),
            room_password: String::new(),
            play_coins: None,
            renderer: None,
            gpu_driver: None,
            carried_gl: false,
            rom_folder: None,
            precache: true,
            keep_rom: true,
        }
    }
}

/// a frame cap or fast forward with no limit, kept as a number above any
/// display's rate, which a version from before shows every frame at.
pub const UNLIMITED: u32 = 1000;

impl Settings {
    /// the settings as this version keeps them: interpolation up to 30 or
    /// 60 fps is interpolation on with at least that cap.
    pub fn upgrade(&mut self) {
        if self.interpolate_to > 0 {
            (self.interpolation, self.frame_cap) = (true, self.frame_cap.max(self.interpolate_to));
            self.interpolate_to = 0;
        }
    }

    /// the default for every game without its own screens.
    pub fn default_screens(&self) -> Screens {
        self.default_screens.clone().unwrap_or_else(|| Screens { layout: self.layout.unwrap_or(Layout::BigTop), swapped: self.swapped.unwrap_or(false), ..Screens::default() })
    }

    /// the screens a game starts with, its own over the default. Before
    /// there was a default each game kept the layout it was left in, which
    /// stays its own where it isn't the one every game was in.
    pub fn show_screens_of(&mut self, game: &mut GameSettings) {
        if let (None, Some(layout)) = (&game.screens, game.layout) {
            let left = (layout, game.swapped.unwrap_or(false));
            if left != (self.layout.unwrap_or(Layout::BigTop), self.swapped.unwrap_or(false)) {
                game.screens = Some(Screens { layout: left.0, swapped: left.1, ..Screens::default() });
            }
        }
        (game.layout, game.swapped) = (None, None);
        self.screens = game.screens.clone().unwrap_or_else(|| self.default_screens());
    }

    /// the screens as they are now kept for the game once they aren't the
    /// default any more.
    pub fn keep_screens(&self, game: &mut GameSettings) {
        if game.screens.as_ref().map_or_else(|| self.screens != self.default_screens(), |own| *own != self.screens) {
            game.screens = Some(self.screens.clone());
        }
    }

    /// the renderer chosen, else the device's.
    pub fn renderer(&self, defaults: Defaults) -> Renderer {
        self.renderer.unwrap_or(defaults.renderer)
    }

    /// the driver chosen, else the device's, PanVK only where it's that.
    pub fn gpu_driver(&self, defaults: Defaults) -> &str {
        self.gpu_driver.as_deref().filter(|&driver| driver != PANVK || defaults.driver == PANVK).unwrap_or(defaults.driver)
    }

    /// what a game draws with: none for OpenGL ES, else Vulkan with a
    /// driver's folder, none for the system's. ZAKURO_VULKAN and
    /// ZAKURO_VULKAN_DRIVER, a folder or a name in the drivers folder, set by
    /// hand over the settings.
    pub fn vulkan(&self, defaults: Defaults) -> Option<Option<PathBuf>> {
        let vulkan = std::env::var_os("ZAKURO_VULKAN").is_some() || self.renderer(defaults) == Renderer::Vulkan;
        let driver = std::env::var("ZAKURO_VULKAN_DRIVER").unwrap_or_else(|_| self.gpu_driver(defaults).to_owned());
        vulkan.then(|| match driver.as_str() {
            "" | "system" => None,
            folder if folder.contains(['/', '\\']) => Some(folder.into()),
            name => Some(driver_folder(name)),
        })
    }
}

/// what draws where nothing was chosen: Vulkan with the built-in Turnip on an
/// Adreno in the Android app, unless Vulkan crashed there before; else
/// OpenGL ES.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Defaults {
    pub renderer: Renderer,
    pub driver: &'static str,
}

impl Default for Defaults {
    fn default() -> Self {
        Defaults { renderer: Renderer::Gles, driver: "system" }
    }
}

impl Defaults {
    /// on a device with the GPU GL names.
    pub fn of(android: bool, gpu: &str, crashed: bool) -> Defaults {
        Defaults::on(android, gpu, crashed, || carried_dir().is_some_and(|dir| dir.join(PANVK).join("meta.json").is_file()))
    }

    /// of, with whether the engine carries PanVK.
    fn on(android: bool, gpu: &str, crashed: bool, carried: impl Fn() -> bool) -> Defaults {
        if android {
            return Defaults::with_vulkan(turnip_draws_on(gpu).then_some(BUILT_IN), crashed);
        }
        // on a Mali the carried PanVK, for Vulkan turned on by hand
        let driver = if gpu.contains("Mali") && carried() { PANVK } else { "system" };
        Defaults { renderer: Renderer::Gles, driver }
    }

    /// Vulkan with the driver that draws better there, or none.
    pub fn with_vulkan(driver: Option<&'static str>, crashed: bool) -> Defaults {
        match driver {
            Some(driver) => Defaults { renderer: if crashed { Renderer::Gles } else { Renderer::Vulkan }, driver },
            None => Defaults::default(),
        }
    }
}

static DEFAULTS: std::sync::OnceLock<Defaults> = std::sync::OnceLock::new();

/// this device's, once GL named the GPU, OpenGL ES's until then.
pub fn defaults() -> Defaults {
    DEFAULTS.get().copied().unwrap_or_default()
}

static GPU: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// GL's name for the GPU.
pub fn gpu() -> &'static str {
    GPU.get().map_or("", String::as_str)
}

pub fn set_gpu(name: &str) {
    let _ = GPU.set(name.to_owned());
}

/// what shaders built now are for: another version, GPU or driver builds
/// its own.
pub fn built_for(settings: &Settings) -> String {
    format!("{VERSION} {} {} {:?}", gpu(), if settings.carried_gl { "carried" } else { "system" }, settings.vulkan(defaults()))
}

/// the device's, from the GPU GL names.
pub fn set_defaults(defaults: Defaults) {
    let _ = DEFAULTS.set(defaults);
}

/// whether GL's name for the GPU is an Adreno of a generation Turnip
/// draws on, the 6xx, 7xx and 8xx in Mesa's freedreno_devices.py, as
/// Drivers.java judges it too.
pub fn turnip_draws_on(gpu: &str) -> bool {
    let Some(at) = gpu.find("Adreno") else { return false };
    let rest = gpu[at + "Adreno".len()..].trim_start();
    let rest = rest.strip_prefix("(TM)").unwrap_or(rest).trim_start();
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    digits == 3 && matches!(rest.as_bytes()[0], b'6'..=b'8')
}

/// the PanVK Linux engines carry in engine/drivers.
pub const PANVK: &str = "panvk";

/// how Vulkan started by default went before: not crashed, crashed the
/// last time, or crashed some time before that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Crashed {
    No,
    LastTime,
    Before,
}

/// what the player is told once, the start after the crash.
pub const CRASHED_NOTE: &str = "Vulkan crashed last time, using OpenGL ES";

/// what a crash with Vulkan by default left in the folder: vulkan.starting,
/// written as it starts and gone once a picture is up, still there; kept as
/// vulkan.crashed for every start after.
pub fn crashed_in(dir: &Path) -> Crashed {
    let crashed = dir.join("vulkan.crashed");
    if std::fs::rename(dir.join("vulkan.starting"), &crashed).is_ok() {
        Crashed::LastTime
    } else if crashed.exists() {
        Crashed::Before
    } else {
        Crashed::No
    }
}

/// vulkan.starting, as Vulkan starts, on the disk before it does: one that
/// freezes the device ends with the power cut.
pub fn starting_in(dir: &Path) {
    if let Err(error) = std::fs::create_dir_all(dir).and_then(|()| std::fs::File::create(dir.join("vulkan.starting"))?.sync_all()) {
        log::warn!("could not mark Vulkan starting, {error}");
    }
}

/// whether vulkan.starting is there, Vulkan started this time.
pub fn starting(dir: &Path) -> bool {
    dir.join("vulkan.starting").exists()
}

/// vulkan.starting gone, a picture up or the game ended.
pub fn started_in(dir: &Path) {
    let _ = std::fs::remove_file(dir.join("vulkan.starting"));
}

/// vulkan.drew kept while games draw with Vulkan, for the next start.
pub fn drew_in(dir: &Path, vulkan: bool) {
    let mark = dir.join("vulkan.drew");
    if vulkan && !mark.exists() {
        let _ = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(mark, b""));
    } else if !vulkan {
        let _ = std::fs::remove_file(mark);
    }
}

/// whether the last game drew with Vulkan.
pub fn drew_vulkan() -> bool {
    config_dir().join("vulkan.drew").exists()
}

/// crashed_in for the configuration directory, looked at once.
pub fn crashed() -> Crashed {
    static CRASHED: std::sync::OnceLock<Crashed> = std::sync::OnceLock::new();
    *CRASHED.get_or_init(|| crashed_in(&config_dir()))
}

/// a game's options by name, on or off, and its advanced settings when the
/// player changed them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameSettings {
    /// the console's language and region the game is told, as cfg numbers
    /// them.
    pub language: u8,
    pub region: u8,
    pub options: BTreeMap<String, bool>,
    pub advanced: Option<Advanced>,
    /// the game's own layout and filter, over the default.
    pub screens: Option<Screens>,
    /// the layout it was left in, before there was a default.
    pub(crate) layout: Option<Layout>,
    pub(crate) swapped: Option<bool>,
    /// the game's own frame cap and power.
    pub frame_cap: Option<u32>,
    pub power: Option<Power>,
    /// the game's own buttons: a 3DS button, by name, to the handheld's that
    /// presses it, the others as every game has them.
    #[serde(deserialize_with = "known_keys")]
    pub buttons: BTreeMap<String, Key>,
    /// the cheats the menu switched, by name, before their file kept it,
    /// which goes there when the game starts.
    pub cheats: BTreeMap<String, bool>,
    /// nothing drawn in perspective the last time it ran a while, a 2D
    /// game, which widescreen's Auto keeps at 5:3.
    pub(crate) flat: Option<bool>,
}

/// a handheld button in a game's mapping, or a stick pushed one way, or
/// none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Key {
    A,
    B,
    X,
    Y,
    L,
    R,
    Select,
    Start,
    Off,
    L2,
    R2,
    L3,
    R3,
    Up,
    Down,
    Left,
    Right,
    LeftStickUp,
    LeftStickDown,
    LeftStickLeft,
    LeftStickRight,
    RightStickUp,
    RightStickDown,
    RightStickLeft,
    RightStickRight,
}

/// a mapping with the keys this version knows, one from a later version's
/// left out rather than the whole file.
fn known_keys<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<BTreeMap<String, Key>, D::Error> {
    use serde::de::IntoDeserializer;
    let names = BTreeMap::<String, String>::deserialize(deserializer)?;
    Ok(names.into_iter().filter_map(|(button, key)| Some((button, Key::deserialize(key.as_str().into_deserializer()).map_err(|_: serde::de::value::Error| ()).ok()?))).collect())
}

impl Default for GameSettings {
    fn default() -> Self {
        GameSettings { language: LANGUAGE_ENGLISH, region: REGION_USA, options: BTreeMap::new(), advanced: None, screens: None, layout: None, swapped: None, frame_cap: None, power: None, buttons: BTreeMap::new(), cheats: BTreeMap::new(), flat: None }
    }
}

impl GameSettings {
    /// the game's frame cap and power, else the ones it starts from.
    pub fn frame_cap(&self, settings: &Settings) -> u32 {
        self.frame_cap.unwrap_or(settings.frame_cap)
    }

    pub fn power(&self, settings: &Settings) -> Power {
        self.power.unwrap_or(settings.power)
    }
}

/// the engine's speed hacks, each of which a game may not get along with. all
/// but skip_bottom, skip_right_eye, frame_skip and shown_only take effect
/// when the game starts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Advanced {
    /// the bottom screen drawn less often while it changes little.
    pub skip_bottom: bool,
    /// the right eye's picture left out, the 3D effect being off.
    pub skip_right_eye: bool,
    /// most pictures skipped in a row to keep up.
    pub frame_skip: u32,
    /// the frames the frame cap leaves unshown not drawn, in a game that
    /// makes a picture every frame.
    pub shown_only: bool,
    /// the speed hacks, which the ones after it need.
    pub fast: bool,
    pub quick_checks: bool,
    pub half_precision: bool,
    pub plain_math: bool,
    pub tile_copies: bool,
    pub gpu_clears: bool,
    pub gpu_arrays: bool,
    pub trust_meshes: bool,
    pub trust_textures: bool,
    pub small_cache: bool,
    /// heavy meshes left out while they are out of view.
    pub cull: bool,
    pub gpu_drawing: bool,
    /// vertices shaded on the GPU through translated programs, rather than
    /// on the CPU.
    pub gpu_vertices: bool,
    /// display transfers done on the GPU, rather than on the CPU.
    pub gpu_transfers: bool,
    /// textures the game drew copied on the GPU, rather than read back from
    /// memory.
    pub gpu_texture_copies: bool,
    /// a drawn texture that is a whole surface sampled where it is.
    pub in_place: bool,
    /// a texture running past the drawing under it taken from the drawing,
    /// its last row repeated, rather than from memory.
    pub past_drawing: bool,
    /// ETC1 textures kept compressed for the GPU.
    pub etc1: bool,
    /// ETC1A4 kept so too, its alpha a texture apart.
    pub etc1a4: bool,
    pub generic_shaders: bool,
    pub generic_lighting: bool,
    /// indexed draws given the range of vertices they use.
    pub draw_ranges: bool,
    pub gpu_thread: bool,
    /// time going on while the GPU thread works.
    pub realtime_gpu: bool,
    pub recompiled: bool,
    /// the interpreter stepping up to an event a recompiled block would run
    /// past.
    pub exact_events: bool,
    /// the shaders the game used before compiled when it starts.
    pub prewarm: bool,
    /// the ROM blocks earlier runs read read ahead of the game.
    pub read_ahead: bool,
    /// new shaders compiled on a thread of their own, draws going on with
    /// stand-ins meanwhile.
    pub background_shaders: bool,
    /// a draw into a picture a screen shows drawn with the generic stand-in
    /// while its own program builds, rather than left out: no pop-in, the
    /// frame slower for it, which a faster GPU than the R36S's can take.
    pub stand_ins: bool,
    /// each shader's two halves built once and paired when drawn, where the
    /// driver gains from it: Mali's. off on Android, a phone slowed down with
    /// it (#42).
    pub shared_shaders: bool,
    /// the same on any driver, an experiment.
    pub separable_shaders: bool,
    /// a game with a New 3DS mode run as on a New 3DS.
    pub new3ds: bool,
    /// a New 3DS game's third core on a thread of its own, beside the
    /// first's: an experiment.
    pub third_core: bool,
    /// the console's second core so too, slower for most games: what runs
    /// there is mostly what the first waits for.
    pub second_core: bool,
    /// the vblanks coming as fast as the frame cap shows the game's pictures.
    pub unlock_frame_rate: bool,
    /// a game's own anti-aliasing not scaled up again past the resolution.
    pub aa_cap: bool,
    /// drawn smaller than the resolution while the GPU can't keep up.
    pub dynamic_resolution: bool,
}

impl Default for Advanced {
    fn default() -> Self {
        // a strong device's the more exact way, which cost Kid Icarus 40% of
        // its speed in a PC probe
        let small = !strong();
        Advanced {
            skip_bottom: small,
            skip_right_eye: true,
            frame_skip: 3,
            shown_only: true,
            fast: true,
            quick_checks: small,
            half_precision: small,
            plain_math: small,
            tile_copies: true,
            gpu_clears: true,
            gpu_arrays: true,
            trust_meshes: small,
            trust_textures: small,
            small_cache: small,
            cull: true,
            gpu_drawing: true,
            gpu_vertices: true,
            gpu_transfers: true,
            gpu_texture_copies: true,
            in_place: true,
            past_drawing: true,
            etc1: true,
            etc1a4: true,
            generic_shaders: false,
            generic_lighting: false,
            draw_ranges: true,
            gpu_thread: true,
            realtime_gpu: false,
            recompiled: true,
            exact_events: false,
            prewarm: true,
            read_ahead: true,
            background_shaders: true,
            stand_ins: !small,
            shared_shaders: cfg!(not(target_os = "android")),
            separable_shaders: false,
            new3ds: false,
            third_core: false,
            second_core: false,
            unlock_frame_rate: false,
            aa_cap: false,
            dynamic_resolution: true,
        }
    }
}

impl Advanced {
    /// what a game runs with: the player's settings, else its profile's, else
    /// the defaults.
    pub fn of(game: &GameSettings, profile: &crate::profile::Profile) -> Advanced {
        game.advanced.clone().or_else(|| profile.advanced.clone()).unwrap_or_default()
    }

    /// these with every speed hack a game could trip over off, and those that
    /// would make it too slow to play kept: the first thing to try when a
    /// game does not run right.
    pub fn compatible(self) -> Advanced {
        Advanced {
            skip_bottom: false,
            skip_right_eye: false,
            shown_only: false,
            fast: false,
            gpu_texture_copies: false,
            in_place: false,
            past_drawing: false,
            draw_ranges: false,
            exact_events: true,
            background_shaders: false,
            separable_shaders: false,
            third_core: false,
            second_core: false,
            ..self
        }
    }

    /// the switches the engine reads from the environment when it starts.
    pub fn export(&self) {
        let off: Vec<&str> = [
            ("spots", self.quick_checks),
            ("half", self.half_precision),
            ("plain-math", self.plain_math),
            ("tiles", self.tile_copies),
            ("clears", self.gpu_clears),
            ("arrays", self.gpu_arrays),
            ("meshes", self.trust_meshes),
            ("textures", self.trust_textures),
            ("small-cache", self.small_cache),
        ]
        .into_iter()
        .filter(|(_, on)| !on)
        .map(|(name, _)| name)
        .collect();
        std::env::set_var("ZAKURO_FAST_OFF", off.join(","));
        for (variable, on) in [
            ("ZAKURO_FAST", self.fast),
            ("ZAKURO_NO_CULL", !self.cull),
            ("ZAKURO_CPU_SHADERS", !self.gpu_vertices),
            ("ZAKURO_CPU_TRANSFERS", !self.gpu_transfers),
            ("ZAKURO_NO_GPU_TEXTURES", !self.gpu_texture_copies),
            ("ZAKURO_NO_IN_PLACE", !self.in_place),
            ("ZAKURO_NO_PAST_DRAWING", !self.past_drawing),
            ("ZAKURO_NO_ETC1", !self.etc1),
            ("ZAKURO_NO_ETC1A4", !self.etc1a4),
            ("ZAKURO_GENERIC_SHADERS", self.generic_shaders),
            ("ZAKURO_GENERIC_LIGHTING", self.generic_lighting),
            ("ZAKURO_NO_RANGE", !self.draw_ranges),
            ("ZAKURO_SYNC_GPU", !self.gpu_thread),
            ("ZAKURO_GPU_REALTIME", self.realtime_gpu),
            ("ZAKURO_EXACT_EVENTS", self.exact_events),
            ("ZAKURO_SYNC_SHADERS", !self.background_shaders),
            ("ZAKURO_STAND_INS", self.stand_ins),
            ("ZAKURO_SEPARABLE_SHADERS", self.separable_shaders),
            ("ZAKURO_THIRD_CORE", self.third_core),
            ("ZAKURO_SECOND_CORE", self.second_core),
            ("ZAKURO_AA_CAP", self.aa_cap),
        ] {
            if on {
                std::env::set_var(variable, "1");
            } else {
                std::env::remove_var(variable);
            }
        }
        if !self.shared_shaders && !self.separable_shaders {
            if Advanced::default().shared_shaders {
                log::info!("switch: shared shaders off");
            }
            std::env::set_var("ZAKURO_SEPARABLE_SHADERS", "0");
        }
        if !self.prewarm {
            log::info!("switch: shader prewarm off");
            std::env::remove_var("ZAKURO_SHADER_MANIFEST");
        }
    }
}

/// POCKET_NATIVE_CONFIG, or pocket-native in the XDG configuration directory.
pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("POCKET_NATIVE_CONFIG") {
        return dir.into();
    }
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".config")));
    base.unwrap_or_else(|| ".".into()).join("pocket-native")
}

/// a resolution from the file, kept to the menu's half to 10 times.
fn resolution<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<f32, D::Error> {
    Ok(f32::deserialize(deserializer)?.max(0.5).min(10.0))
}

/// POCKET_NATIVE_DRIVERS, or drivers in the configuration directory: the
/// Vulkan drivers, a folder each.
pub fn drivers_dir() -> PathBuf {
    std::env::var_os("POCKET_NATIVE_DRIVERS").map_or_else(|| config_dir().join("drivers"), PathBuf::from)
}

/// the Turnip the Android app carries, its folder once unpacked and its
/// version, as Drivers.java has them.
pub const BUILT_IN: &str = "turnip";
pub const TURNIP: &str = "26.3.2";

/// the Vulkan drivers to pick from, by folder name and as shown, as
/// Drivers.java lists them: the system's, the Turnip the app carries, then
/// the folders in the drivers folder with a meta.json.
pub fn drivers(dir: &Path, built_in: bool) -> Vec<(String, String)> {
    let listed = |dir: &Path| {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| driver_name(name) && !(built_in && name == BUILT_IN) && dir.join(name).join("meta.json").is_file())
            .collect();
        names.sort();
        names
    };
    // PanVK has nothing to draw with on another GPU than a Mali
    let carried = carried_dir().filter(|_| defaults().driver == PANVK);
    let carried_names = carried.as_deref().map(listed).unwrap_or_default();
    let mut drivers = vec![("system".to_owned(), "System".to_owned())];
    if built_in {
        drivers.push((BUILT_IN.to_owned(), format!("Turnip {TURNIP} (built in)")));
    }
    if let Some(carried) = &carried {
        drivers.extend(carried_names.iter().filter(|name| !dir.join(name).join("meta.json").is_file()).map(|name| (name.clone(), driver_label(&carried.join(name), name, "built in"))));
    }
    drivers.extend(listed(dir).into_iter().map(|name| (name.clone(), driver_label(&dir.join(&name), &name, "added"))));
    drivers
}

/// the drivers the engine carries in its own folder, on Linux.
pub fn carried_dir() -> Option<PathBuf> {
    if cfg!(target_os = "android") {
        return None;
    }
    std::env::var_os("POCKET_NATIVE_CARRIED_DRIVERS").map(PathBuf::from).or_else(|| std::env::current_exe().ok()?.parent().map(|dir| dir.join("drivers")))
}

/// the OpenGL ES driver the engine carries, where it can draw: straight to
/// the panel of a Bifrost Mali on the kernel's own driver.
pub fn carried_gl() -> Option<&'static Path> {
    static FOUND: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOUND.get_or_init(find_carried_gl).as_deref()
}

fn find_carried_gl() -> Option<PathBuf> {
    std::env::var_os("ZAKURO_KMS")?;
    let bifrost = |device: PathBuf| {
        std::fs::read_link(device.join("driver")).is_ok_and(|driver| driver.ends_with("panfrost"))
            && std::fs::read_to_string(device.join("of_node/compatible")).is_ok_and(|names| names.contains("arm,mali-bifrost"))
    };
    let dir = carried_dir()?.join("panfrost");
    (dir.join("libEGL.so.1").is_file() && std::fs::read_dir("/sys/class/drm").ok()?.flatten().any(|node| bifrost(node.path().join("device")))).then_some(dir)
}

/// whether the carried OpenGL ES may start: how it went is kept in "panfrost"
/// in the folder, and one no picture came up with stays off until the next
/// version.
pub fn carried_gl_starts(dir: &Path) -> bool {
    let mark = dir.join("panfrost");
    let last = std::fs::read_to_string(&mark).unwrap_or_default();
    let now = match last.strip_prefix(VERSION).map(str::trim) {
        Some("works") => return true,
        Some("failed") => return false,
        Some("starting") => "failed",
        _ => "starting",
    };
    let kept = std::fs::create_dir_all(dir).and_then(|()| {
        use std::io::Write;
        let mut file = std::fs::File::create(&mark)?;
        write!(file, "{VERSION} {now}")?;
        file.sync_all()
    });
    kept.is_ok() && now == "starting"
}

/// a picture is up with the carried OpenGL ES.
pub fn carried_gl_works(dir: &Path) {
    let _ = std::fs::write(dir.join("panfrost"), format!("{VERSION} works"));
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// a driver's folder by name: one added, else one the engine carries.
fn driver_folder(name: &str) -> PathBuf {
    let added = drivers_dir().join(name);
    match carried_dir().map(|dir| dir.join(name)) {
        Some(carried) if !added.join("meta.json").is_file() && carried.join("meta.json").is_file() => carried,
        _ => added,
    }
}

/// what a driver's folder may be called.
fn driver_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().enumerate().all(|(at, byte)| byte.is_ascii_alphanumeric() || byte == b'_' || (at > 0 && matches!(byte, b'.' | b'-')))
}

/// a driver's name and version from its meta.json, else its folder's name,
/// marked as added or built in.
fn driver_label(folder: &Path, name: &str, marked: &str) -> String {
    let meta = std::fs::read(folder.join("meta.json")).ok().filter(|bytes| bytes.len() <= 1 << 16).and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    let label = match meta.filter(serde_json::Value::is_object) {
        Some(meta) => format!("{} {}", meta["name"].as_str().unwrap_or(name), meta["driverVersion"].as_str().unwrap_or("")),
        None => name.to_owned(),
    };
    let label: String = label.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    format!("{} ({marked})", label.trim().chars().take(60).collect::<String>())
}

pub fn load<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).unwrap_or_else(|error| {
            log::warn!("{} is not readable, {error}, using the defaults", path.display());
            T::default()
        }),
        Err(_) => T::default(),
    }
}

/// the settings files as a game going to the background left them. The app
/// may write to them while it's there: once it's back, or ends, what it wrote
/// counts, where the game's own copy would have gone over it.
pub struct Away {
    settings: Option<String>,
    game: Option<String>,
}

impl Away {
    pub fn new(settings_path: &Path, game_path: &Path) -> Away {
        let text = |path| std::fs::read_to_string(path).ok();
        Away { settings: text(settings_path), game: text(game_path) }
    }

    /// what changed meanwhile taken in, whether anything did. Of the game's
    /// own only what the app sets for every game at once.
    pub fn back(self, settings_path: &Path, game_path: &Path, settings: &mut Settings, game: &mut GameSettings) -> bool {
        let now = Away::new(settings_path, game_path);
        let mut changed = false;
        if let Some(fresh) = now.game.filter(|text| self.game.as_ref() != Some(text)).and_then(|text| toml::from_str::<GameSettings>(&text).ok()) {
            (game.screens, game.layout, game.swapped, game.frame_cap) = (fresh.screens, fresh.layout, fresh.swapped, fresh.frame_cap);
            changed = true;
        }
        if let Some(fresh) = now.settings.filter(|text| self.settings.as_ref() != Some(text)).and_then(|text| toml::from_str::<Settings>(&text).ok()) {
            *settings = Settings { screens: settings.screens.clone(), ..fresh };
            changed = true;
        }
        if changed {
            settings.show_screens_of(game);
        }
        changed
    }
}

/// whether a game's settings name its language and its region, which the
/// Android app's, holding only what was changed there, may not.
pub fn told(path: &Path) -> (bool, bool) {
    let file: toml::Table = std::fs::read_to_string(path).ok().and_then(|text| toml::from_str(&text).ok()).unwrap_or_default();
    (file.contains_key("language"), file.contains_key("region"))
}

/// the player's own, no log's business.
const PERSONAL: [&str; 9] = ["rom_folder", "name", "wireless_peers", "favorites", "blocked", "wireless_mac", "room_address", "room_password", "default_screens"];

/// what is set another way than usual, for the log.
pub fn unusual<T: Serialize>(now: &T, usual: &T) -> Vec<String> {
    let table = |value: &T| toml::Table::try_from(value).unwrap_or_default();
    let usual = table(usual);
    let changed = table(now).into_iter().filter(|(key, value)| usual.get(key) != Some(value) && !PERSONAL.contains(&key.as_str()));
    changed.map(|(key, value)| format!("{key} = {value}")).collect()
}

/// a line for the log with every setting that isn't as it comes: a report
/// that comes down to one is told by it.
pub fn changed(settings: &Settings, game: &GameSettings, profile: &crate::profile::Profile) -> String {
    let screens = unusual(&settings.screens, &Screens::default());
    let plain = Settings { screens: Screens::default(), ..settings.clone() };
    let (now, usual) = (Advanced::of(game, profile), Advanced::of(&GameSettings::default(), profile));
    let advanced = if now == usual.clone().compatible() { vec!["Most compatible".to_owned()] } else { unusual(&now, &usual) };
    let all = [unusual(&plain, &Settings::default()), screens, advanced].concat();
    if all.is_empty() { "no settings changed".to_owned() } else { format!("settings changed: {}", all.join(", ")) }
}

pub fn save<T: Serialize>(path: &Path, value: &T) {
    let written = toml::to_string(value)
        .map_err(|error| error.to_string())
        .and_then(|text| path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| write_safely(path, text.as_bytes())).map_err(|error| error.to_string()));
    if let Err(error) = written {
        log::warn!("could not save {}, {error}", path.display());
    }
}

const BUILT: &str = "shaders-built.txt";

/// the game's shaders are all built, as a start or the app left them.
pub fn note_built(data: &Path, settings: &Settings) {
    let now = built_for(settings);
    if std::fs::read_to_string(data.join(BUILT)).is_ok_and(|before| before == now) {
        return;
    }
    if let Err(error) = write_safely(&data.join(BUILT), now.as_bytes()) {
        log::warn!("could not note the shaders built, {error}");
    }
}

/// whether they are, for what draws now.
pub fn shaders_built(data: &Path, now: &str) -> bool {
    std::fs::read_to_string(data.join(BUILT)).is_ok_and(|built| built == now)
}

/// writes a file whole or not at all: the new one goes to the card beside
/// the old, which it then replaces, so power going mid-write leaves the old.
pub fn write_safely(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let temporary = path.with_extension("new");
    let mut file = std::fs::File::create(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// the layouts kept before there was a default: a game left in another
    /// than the last one used has it as its own, and both files read back.
    #[test]
    fn small_cores_start_at_30() {
        let cpus = |parts: &[&str]| parts.iter().map(|part| format!("processor\t: 0\nCPU implementer\t: 0x41\nCPU part\t: 0x{part}\n\n")).collect::<String>();
        assert!(small_cores(&cpus(&["d04"; 4])));
        assert!(small_cores(&cpus(&["d03"; 4])));
        assert!(!small_cores(&cpus(&["d05"; 4])));
        assert!(!small_cores(&cpus(&["d03", "d03", "d09"])));
        assert!(!small_cores("vendor_id\t: AuthenticAMD\n"));
    }

    #[test]
    fn a_file_from_the_app_may_not_name_the_region() {
        let path = std::env::temp_dir().join(format!("pocket-native-told-{}.toml", std::process::id()));
        assert_eq!(told(&path), (false, false));
        std::fs::write(&path, "language = 5\n[advanced]\nnew3ds = false\n").unwrap();
        assert_eq!(told(&path), (true, false));
        save(&path, &GameSettings::default());
        assert_eq!(told(&path), (true, true));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn layouts_from_before_a_default_stay() {
        let mut settings: Settings = toml::from_str("layout = \"SideBySide\"\nswapped = true\n").unwrap();
        let mut same: GameSettings = toml::from_str("layout = \"SideBySide\"\nswapped = true\n").unwrap();
        let mut other: GameSettings = toml::from_str("layout = \"TopOnly\"\nswapped = false\n").unwrap();
        settings.show_screens_of(&mut same);
        assert!(same.screens.is_none() && settings.screens.layout == Layout::SideBySide && settings.screens.swapped);
        settings.show_screens_of(&mut other);
        assert!(other.screens.is_some() && settings.screens.layout == Layout::TopOnly && !settings.screens.swapped);
        settings.screens.custom_upright = Some([Spot { x: 0.5, y: 0.25, size: 1.0, solid: 100 }; 2]);
        settings.keep_screens(&mut other);
        settings.default_screens = Some(Screens { filter: "crt/a \"b\".slangp".into(), ..Screens::default() });
        let again: Settings = toml::from_str(&toml::to_string(&settings).unwrap()).unwrap();
        assert_eq!(again.default_screens(), settings.default_screens());
        let again: GameSettings = toml::from_str(&toml::to_string(&other).unwrap()).unwrap();
        assert_eq!(again, other);
    }

    /// the drivers as Drivers.java lists them: the system's, the built-in
    /// Turnip once, then folders with a meta.json by name, named by it or,
    /// when it does not read, by the folder.
    #[test]
    fn a_carried_opengl_that_brought_no_picture_up_stays_off_until_the_next_version() {
        let dir = std::env::temp_dir().join(format!("pn-carried-gl-{}", std::process::id()));
        // the first start works, and so do those after it
        assert!(carried_gl_starts(&dir));
        carried_gl_works(&dir);
        assert!(carried_gl_starts(&dir) && carried_gl_starts(&dir));
        // a version later the first one shows nothing
        std::fs::write(dir.join("panfrost"), "0.0.1 works").unwrap();
        assert!(carried_gl_starts(&dir));
        assert!(!carried_gl_starts(&dir) && !carried_gl_starts(&dir));
        std::fs::write(dir.join("panfrost"), "0.0.1 failed").unwrap();
        assert!(carried_gl_starts(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn drivers_are_listed_as_the_app_lists_them() {
        let dir = std::env::temp_dir().join(format!("pn-drivers-{}", std::process::id()));
        let meta = |folder: &str, text: &str| {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            std::fs::write(dir.join(folder).join("meta.json"), text).unwrap();
        };
        meta("turnip", r#"{"name": "Turnip (Pocket Native)", "driverVersion": "26.3.2"}"#);
        meta("mesa-25", r#"{"name": "Mesa\nTurnip", "driverVersion": "25.1.0", "libraryName": "libvulkan_freedreno.so"}"#);
        meta("broken", "{ not json");
        meta("no-version", r#"{"libraryName": "vulkan.adreno.so"}"#);
        meta(".incoming", r#"{"name": "half"}"#);
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        let listed = |built_in| drivers(&dir, built_in).into_iter().map(|(name, label)| format!("{name}: {label}")).collect::<Vec<_>>();
        assert_eq!(listed(true), ["system: System", "turnip: Turnip 26.3.2 (built in)", "broken: broken (added)", "mesa-25: Mesa Turnip 25.1.0 (added)", "no-version: no-version (added)"]);
        assert_eq!(listed(false)[4], "turnip: Turnip (Pocket Native) 26.3.2 (added)");
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(listed(false), ["system: System"]);
    }

    /// the built-in Turnip as Drivers.java has it, which build.sh packs.
    #[test]
    fn the_built_in_turnip_is_the_apps() {
        let java = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../android/app/java/io/github/pocketnative/Drivers.java")).unwrap();
        assert!(java.contains(&format!("String BUILT_IN = \"{BUILT_IN}\";")) && java.contains(&format!("String TURNIP = \"{TURNIP}\";")));
    }

    /// the renderer and driver go into settings.toml and back, as the
    /// launcher writes them, and stay out of it until chosen, as 0.6.6 left
    /// them.
    #[test]
    fn the_renderer_and_driver_are_saved() {
        let path = std::env::temp_dir().join(format!("pn-settings-{}.toml", std::process::id()));
        let settings = Settings { renderer: Some(Renderer::Vulkan), gpu_driver: Some("mesa-25".into()), ..Settings::default() };
        save(&path, &settings);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("renderer = \"vulkan\"") && text.contains("gpu_driver = \"mesa-25\""), "{text}");
        assert_eq!(load::<Settings>(&path), settings);
        save(&path, &Settings::default());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("renderer") && !text.contains("gpu_driver"), "{text}");
        assert_eq!(load::<Settings>(&path), Settings::default());
        std::fs::remove_file(&path).unwrap();
        let launcher: Settings = toml::from_str("renderer = \"gles\"\ngpu_driver = \"turnip\"\n").unwrap();
        assert_eq!((launcher.renderer, launcher.gpu_driver.as_deref()), (Some(Renderer::Gles), Some("turnip")));
        let old: Settings = toml::from_str("frame_cap = 30\nname = \"Red\"\n").unwrap();
        assert_eq!((old.renderer, old.gpu_driver), (None, None));
    }

    /// Vulkan with the built-in Turnip by default in the Android app on an
    /// Adreno 6xx to 8xx, OpenGL ES on any other GPU, older or unknown
    /// Adrenos, off Android, and after Vulkan crashed there by default.
    #[test]
    fn the_defaults_go_by_platform_and_gpu() {
        let (vulkan, gles, crashed) = (Defaults { renderer: Renderer::Vulkan, driver: BUILT_IN }, Defaults::default(), Defaults { renderer: Renderer::Gles, driver: BUILT_IN });
        for (gpu, android) in [
            ("Adreno (TM) 830 (OpenGL ES 3.2 V@0800.37)", vulkan),
            ("Adreno (TM) 740", vulkan),
            ("Adreno (TM) 642L", vulkan),
            ("Adreno (TM) 610", vulkan),
            ("Adreno (TM) 702", vulkan),
            ("Adreno (TM) 540", gles),
            ("Adreno (TM) 418", gles),
            ("Adreno (TM) 950", gles),
            ("Adreno (TM) 8300", gles),
            ("Adreno X1-85", gles),
            ("Adreno (TM) (OpenGL ES 3.2 V@0615.0)", gles),
            ("Mali-G715-Immortalis MC11 (OpenGL ES 3.2 v1.r48p0)", gles),
            ("Mali-G52 r1 (Panfrost)", gles),
            ("PowerVR B-Series BXM-8-256", gles),
            ("AMD Radeon RX 9070 XT (radeonsi, gfx1201, LLVM 20.1.2, DRM 3.64, 7.0.0-28-generic)", gles),
            ("", gles),
        ] {
            assert_eq!(Defaults::of(true, gpu, false), android, "{gpu}");
            assert_eq!(Defaults::of(false, gpu, false), gles, "{gpu}");
            assert_eq!(Defaults::of(true, gpu, true), if android == vulkan { crashed } else { gles }, "{gpu}");
        }
        assert_eq!(Defaults::with_vulkan(Some(BUILT_IN), false), vulkan);
        assert_eq!(Defaults::with_vulkan(Some(PANVK), true), Defaults { renderer: Renderer::Gles, driver: PANVK });
        // with the engine carrying PanVK
        let panvk = Defaults { renderer: Renderer::Gles, driver: PANVK };
        assert_eq!(Defaults::on(false, "Mali-G52 r1 (Panfrost)", false, || true), panvk);
        assert_eq!(Defaults::on(false, "Mali-G31", false, || true), panvk);
        assert_eq!(Defaults::on(false, "AMD Radeon RX 9070 XT", false, || true), gles);
        assert_eq!(Defaults::on(true, "Mali-G52", false, || true), gles);
    }

    /// the renderer and driver as chosen, explicit ones from before kept,
    /// else the device's; what starts by default and with which driver.
    #[test]
    fn chosen_values_go_over_the_defaults() {
        let adreno = Defaults::of(true, "Adreno (TM) 830", false);
        let crashed = Defaults::of(true, "Adreno (TM) 830", true);
        let turnip = Some(Some(drivers_dir().join(BUILT_IN)));
        let unchosen = Settings::default();
        assert_eq!((unchosen.renderer(adreno), unchosen.gpu_driver(adreno)), (Renderer::Vulkan, BUILT_IN));
        assert_eq!((unchosen.vulkan(adreno), unchosen.vulkan(crashed), unchosen.vulkan(Defaults::default())), (turnip.clone(), None, None));
        let saved: Settings = toml::from_str("renderer = \"gles\"\ngpu_driver = \"system\"\n").unwrap();
        assert_eq!((saved.renderer(adreno), saved.gpu_driver(adreno), saved.vulkan(adreno)), (Renderer::Gles, "system", None));
        let vulkan: Settings = toml::from_str("renderer = \"vulkan\"\n").unwrap();
        assert_eq!((vulkan.vulkan(adreno), vulkan.vulkan(crashed), vulkan.vulkan(Defaults::default())), (turnip.clone(), turnip, Some(None)));
        let system: Settings = toml::from_str("renderer = \"vulkan\"\ngpu_driver = \"system\"\n").unwrap();
        assert_eq!(system.vulkan(adreno), Some(None));
        let added = Settings { gpu_driver: Some("mesa-25".into()), ..Settings::default() };
        assert_eq!((added.vulkan(adreno), added.vulkan(Defaults::default())), (Some(Some(drivers_dir().join("mesa-25"))), None));
        let panvk = Settings { gpu_driver: Some(PANVK.into()), ..Settings::default() };
        assert_eq!((panvk.gpu_driver(Defaults::default()), panvk.gpu_driver(Defaults::with_vulkan(Some(PANVK), false))), ("system", PANVK));
    }

    /// vulkan.starting left by a crash before a picture went up is OpenGL ES
    /// by default from then on, said the start after only; one cleared by a
    /// picture is nothing.
    #[test]
    fn a_crash_with_vulkan_by_default_is_kept() {
        let dir = std::env::temp_dir().join(format!("pn-crashed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(crashed_in(&dir), Crashed::No);
        starting_in(&dir);
        started_in(&dir);
        assert_eq!(crashed_in(&dir), Crashed::No);
        starting_in(&dir);
        // the process ends here, a picture never up
        assert_eq!(crashed_in(&dir), Crashed::LastTime);
        assert_eq!(Defaults::of(true, "Adreno (TM) 830", crashed_in(&dir) != Crashed::No).renderer, Renderer::Gles);
        for _ in 0..2 {
            assert_eq!(crashed_in(&dir), Crashed::Before);
        }
        let chosen = Settings { renderer: Some(Renderer::Vulkan), ..Settings::default() };
        assert!(chosen.vulkan(Defaults::of(true, "Adreno (TM) 830", true)).is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// a mapping and controls saved before still load as they were, a key
    /// from a later version left out rather than the whole file.
    #[test]
    fn mappings_saved_before_still_load() {
        let game: GameSettings = toml::from_str("language = 1\n[buttons]\nA = \"Y\"\nStart = \"Off\"\nL = \"R\"\nZL = \"Z9\"\n").unwrap();
        assert_eq!(game.buttons, BTreeMap::from([("A".to_owned(), Key::Y), ("Start".to_owned(), Key::Off), ("L".to_owned(), Key::R)]));
        assert_eq!(game.language, 1);
        let settings: Settings = toml::from_str("left_stick = \"Touch\"\nright_stick = \"CStick\"\ndpad = \"CirclePad\"\nbuttons = \"Xbox\"\n").unwrap();
        assert_eq!((settings.left_stick, settings.right_stick, settings.dpad, settings.buttons), (Stick::Touch, RightStick::CStick, Dpad::CirclePad, Buttons::Xbox));
        assert!(settings.mapping.is_empty() && settings.shortcuts.is_empty() && settings.left_dead_zone == 11);
        let mut saved = Settings::default();
        saved.mapping.insert("ZR".into(), Key::RightStickUp);
        saved.shortcuts.insert("Swap".into(), vec!["Select+R1".into()]);
        assert_eq!(toml::from_str::<Settings>(&toml::to_string(&saved).unwrap()).unwrap(), saved);
    }

    /// interpolation up to 30 or 60 fps from before is interpolation on,
    /// with the cap raised to it, and the caps from before stay.
    #[test]
    fn interpolation_and_caps_saved_before_still_load() {
        for (saved, interpolation, cap) in [
            ("interpolate_to = 60\nframe_cap = 30\n", true, 60),
            ("interpolate_to = 30\nframe_cap = 20\n", true, 30),
            ("interpolate_to = 30\nframe_cap = 60\n", true, 60),
            ("interpolate_to = 0\nframe_cap = 20\n", false, 20),
            ("frame_cap = 60\n", false, 60),
        ] {
            let mut settings: Settings = toml::from_str(saved).unwrap();
            settings.upgrade();
            assert_eq!((settings.interpolation, settings.frame_cap, settings.interpolate_to), (interpolation, cap, 0), "{saved}");
            // kept as this version keeps it, which loads the same again
            let text = toml::to_string(&settings).unwrap();
            assert!(!text.contains("interpolate_to"));
            assert_eq!(toml::from_str::<Settings>(&text).unwrap(), settings);
        }
        let game: GameSettings = toml::from_str("frame_cap = 20\n").unwrap();
        assert_eq!(game.frame_cap(&Settings::default()), 20);
        assert_eq!(Settings::default().fast_forward, 2);
    }

    /// the log tells what is changed, and never who plays or with whom.
    #[test]
    fn the_log_tells_what_is_changed_but_not_who_plays() {
        let profile = crate::profile::Profile::default();
        let (mut settings, mut game) = (Settings::default(), GameSettings::default());
        assert_eq!(changed(&settings, &game, &profile), "no settings changed");
        settings.name = "Secret".into();
        settings.wireless_peers = vec!["192.168.1.20".into()];
        settings.wireless_mac = Some("40:F4:07:12:34:56".into());
        settings.room_address = "secret.example".into();
        settings.room_password = "secret".into();
        settings.favorites = vec![Player { id: "40:F4:07:12:34:56".into(), name: "Secret".into(), ..Default::default() }];
        settings.blocked = settings.favorites.clone();
        assert_eq!(changed(&settings, &game, &profile), "no settings changed");
        settings.interpolation = true;
        settings.screens.small_size = 40;
        game.advanced = Some(Advanced { cull: !Advanced::default().cull, ..Advanced::default() });
        assert_eq!(changed(&settings, &game, &profile), format!("settings changed: interpolation = true, small_size = 40, cull = {}", !Advanced::default().cull));
        game.advanced = Some(Advanced::default().compatible());
        assert!(changed(&settings, &game, &profile).ends_with("small_size = 40, Most compatible"));
    }

    /// a layout the app sets while a game is in the background is the game's
    /// once it's back, but not over one of its own, until that goes.
    #[test]
    fn away() {
        let dir = std::env::temp_dir().join(format!("pocket-native-away-{}", std::process::id()));
        let (all, own) = (dir.join("settings.toml"), dir.join("game.toml"));
        let (mut settings, mut game) = (Settings::default(), GameSettings::default());
        save(&all, &settings);
        save(&own, &game);
        assert!(!Away::new(&all, &own).back(&all, &own, &mut settings, &mut game));
        let left = Away::new(&all, &own);
        std::fs::write(&all, "frame_cap = 20\n[screens]\nlayout = \"Hybrid\"\nswapped = true\n").unwrap();
        assert!(left.back(&all, &own, &mut settings, &mut game));
        assert_eq!((settings.screens.layout, settings.screens.swapped, settings.frame_cap), (Layout::Hybrid, true, 20));
        settings.keep_screens(&mut game);
        assert!(game.screens.is_none());
        // the game's own, and the app's again once the app takes that away
        settings.screens.layout = Layout::TopOnly;
        settings.keep_screens(&mut game);
        save(&all, &settings);
        save(&own, &game);
        let left = Away::new(&all, &own);
        std::fs::write(&all, "[screens]\nlayout = \"SideBySide\"\n").unwrap();
        assert!(left.back(&all, &own, &mut settings, &mut game));
        assert_eq!(settings.screens.layout, Layout::TopOnly);
        let left = Away::new(&all, &own);
        save(&own, &GameSettings::default());
        assert!(left.back(&all, &own, &mut settings, &mut game));
        assert_eq!(settings.screens.layout, Layout::SideBySide);
        // one half written leaves things as they are
        let left = Away::new(&all, &own);
        std::fs::write(&all, "[screens\n").unwrap();
        assert!(!left.back(&all, &own, &mut settings, &mut game));
        std::fs::remove_file(&all).and(std::fs::remove_file(&own)).and(std::fs::remove_dir(&dir)).unwrap();
    }
}
