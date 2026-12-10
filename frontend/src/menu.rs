//! the menu a tap of FN opens: the game pauses under it, the d-pad moves and
//! changes, A picks, B or FN goes back to the game.

use std::collections::HashSet;

use crate::font::{rgba, Canvas};
use crate::input::{A, B, DOWN, LEFT, MAPPED, RIGHT, UP};
use crate::profile::Profile;
use crate::settings::{Advanced, Aspect, Buttons, Cursor, Dpad, GameSettings, Key, Layout, Power, RightStick, Rotation, Settings, Speed, Stick, Stretch};

const PANEL: [u8; 3] = [13, 20, 32];
const EDGE: [u8; 3] = [40, 110, 210];
const HEADER: [u8; 3] = [18, 40, 76];
const HIGHLIGHT: [u8; 3] = [24, 64, 124];
const TEXT: [u8; 3] = [230, 238, 248];
const DIM: [u8; 3] = [130, 152, 182];
const ACCENT: [u8; 3] = [90, 170, 255];
const WARNING: [u8; 3] = [255, 196, 90];
/// the face sizes in the font, the list's and the small one.
const BIG: usize = 0;
const SMALL: usize = 1;
const ROW: f32 = 19.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Layout,
    Aspect,
    Resolution,
    Smooth,
    Stretch,
    Interpolate,
    ShowFps,
    ShowClock,
    ShowBuilding,
    ShowSaving,
    Rotation,
    FrameCap,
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
    EditControls,
    Resume,
    Reset,
    Quit,
    Toggle(usize),
    FrameSkip,
    Language,
    Region,
    Name,
    PlayCoins,
    Restart,
    Compatible,
    Defaults,
    Back,
    /// a page this one opens.
    Open(Page),
    /// a 3DS button on the button mapping page, and clearing them.
    Map(usize),
    Unmap,
    /// a cheat on the cheats page, the import, and where the files go while
    /// there are none.
    Cheat(usize),
    Import,
    NoCheats,
}

const ON_OFF: [&str; 2] = ["Off", "On"];

/// the advanced settings that turn on and off, see settings::Advanced: the
/// name, the setting, what off and on show as, and the help under the list.
#[allow(clippy::type_complexity)]
const TOGGLES: [(&str, fn(&mut Advanced) -> &mut bool, [&str; 2], &str); 36] = [
    ("Bottom screen skipping", |a| &mut a.skip_bottom, ON_OFF, "Draws this game's bottom screen less often while it stands still. Try Off if it flickers, lags or goes black."),
    ("Speed hacks", |a| &mut a.fast, ON_OFF, "Turns the ten speed hacks below on or off together. Off is the first thing to try when a game looks wrong."),
    ("Quick surface checks", |a| &mut a.quick_checks, ON_OFF, "Checks pictures against memory at a few spots only. Try Off if old pictures or garbage stay after a scene change."),
    ("Half-precision color", |a| &mut a.half_precision, ON_OFF, "Faster color math on the GPU. Try Off for banding, wrong colors or speckles."),
    ("Fast vertex math", |a| &mut a.plain_math, ON_OFF, "Faster shape math. Try Off if shapes are missing, stretch into spikes or turn black."),
    ("Depth tiles on the GPU", |a| &mut a.tile_copies, ON_OFF, "Moves depth between buffers on the GPU. Try Off if shadows, fog or outlines go wrong."),
    ("Clears on the GPU", |a| &mut a.gpu_clears, ON_OFF, "Clears whole buffers on the GPU alone. Try Off for leftover pictures or black screens."),
    ("Vertex arrays on the GPU", |a| &mut a.gpu_arrays, ON_OFF, "Keeps shapes in GPU memory. Try Off if shapes flicker or break apart."),
    ("Trust cached meshes", |a| &mut a.trust_meshes, ON_OFF, "Reuses shapes for a few pictures without reading them again. Try Off if things flicker, lag or menus glitch."),
    ("Trust cached textures", |a| &mut a.trust_textures, ON_OFF, "Reuses textures for a few pictures without reading them again. Try Off if a texture is late to change."),
    ("Small texture cache", |a| &mut a.small_cache, ON_OFF, "Keeps a quarter of the textures, to save memory. Try Off if busy scenes stutter."),
    ("Hide scenery out of view", |a| &mut a.cull, ON_OFF, "Skips big shapes that were not on screen a moment ago. Try Off if things pop in or flicker at the edges."),
    ("Renderer", |a| &mut a.gpu_drawing, ["Software", "GPU"], "Software is far too slow to play, for telling apart whether a glitch is the GPU's."),
    ("Vertex shading", |a| &mut a.gpu_vertices, ["CPU", "GPU"], "Where shapes are shaded. Try CPU if shapes are wrong, it is slower."),
    ("Display transfers", |a| &mut a.gpu_transfers, ["CPU", "GPU"], "How pictures reach the screens. Try CPU for garbage, wrong colors or the wrong picture on a screen."),
    ("Drawn texture copies", |a| &mut a.gpu_texture_copies, ["Memory", "GPU"], "Pictures a game draws and reuses as textures. Try Memory if it crashes or freezes, or for wrong reflections."),
    ("Drawn textures in place", |a| &mut a.in_place, ON_OFF, "Reads those pictures without copying them. Try Off for upside-down or shifted effects."),
    ("Textures past a drawing", |a| &mut a.past_drawing, ON_OFF, "Fills a texture bigger than its picture with the picture's edge. Try Off for streaks or missing glow."),
    ("Compressed textures", |a| &mut a.etc1, ON_OFF, "Leaves compressed textures to the GPU. Try Off for blocky or wrongly colored textures."),
    ("Generic shaders", |a| &mut a.generic_shaders, ON_OFF, "One program for every draw rather than one each. Slower to draw, but nothing new to build. Try On for hitches."),
    ("Generic lighting", |a| &mut a.generic_lighting, ON_OFF, "The same for lit draws only, very slow on the R36S. Try On only for hitches when lights change."),
    ("Vertex ranges", |a| &mut a.draw_ranges, ON_OFF, "Reads only the vertices a draw uses. Try Off if shapes are missing or broken."),
    ("GPU thread", |a| &mut a.gpu_thread, ON_OFF, "Draws on a core of its own. Try Off for crashes or glitches that come and go, it is slower."),
    ("Real-time GPU", |a| &mut a.realtime_gpu, ON_OFF, "Time goes on while the GPU draws, as on the console. Try On if the game runs too fast or its timing is off."),
    ("CPU", |a| &mut a.recompiled, ["Interpreter", "Recompiled"], "The interpreter is far too slow to play, for telling apart a crash of the recompiled code."),
    ("Exact event timing", |a| &mut a.exact_events, ON_OFF, "Runs the game's code up to each event's exact time. Try On for freezes or sound that stutters, it is a little slower."),
    ("Shader prewarm", |a| &mut a.prewarm, ON_OFF, "Builds the shaders this game used before while it starts. Try Off if it will not start."),
    ("ROM read-ahead", |a| &mut a.read_ahead, ON_OFF, "Reads the parts of the game it loaded last time ahead. Try Off if loading stalls."),
    ("Shader compiling", |a| &mut a.background_shaders, ["When needed", "Background"], "Background builds new shaders with no pause, a stand-in drawn meanwhile. Try When needed for brief glitches."),
    ("Skip the right eye", |a| &mut a.skip_right_eye, ON_OFF, "Leaves out this game's right eye picture, which 2D never shows. Try Off if the top screen flickers or is wrong."),
    ("Draw only shown frames", |a| &mut a.shown_only, ON_OFF, "Leaves out the frames this game's frame cap never shows, easing the GPU. Try Off if it stutters."),
    ("Compressed alpha textures", |a| &mut a.etc1a4, ON_OFF, "Keeps see-through compressed textures compressed too. Try Off if a game runs slower than on 0.4.0."),
    ("New 3DS mode", |a| &mut a.new3ds, ON_OFF, "Runs a game that has a New 3DS mode in it, with its extra memory and effects. Slower on most handhelds."),
    ("While shaders build", |a| &mut a.stand_ins, ["Leave out", "Stand-in"], "Stand-in draws new things plainly at once while their shaders build, no pop-in. Leave out keeps frames faster."),
    ("New 3DS third core", |a| &mut a.third_core, ON_OFF, "A New 3DS game's third core on a core of its own. Helps with 6 or more cores, a bit slower on 4: try both."),
    ("3DS second core", |a| &mut a.second_core, ON_OFF, "A game's second core on a core of its own. About even for most games in tests, a few may gain: try it on a slow one."),
];

/// the paused page, the pages it opens and the pages those open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Page {
    #[default]
    Main,
    Settings,
    Device,
    Controls,
    Game,
    Advanced,
    Hacks,
    Graphics,
    Cpu,
    Loading,
    System,
    Buttons,
    Cheats,
}

impl Page {
    /// the page B goes back to.
    fn parent(self) -> Page {
        match self {
            Page::Hacks | Page::Graphics | Page::Cpu | Page::Loading | Page::System => Page::Advanced,
            Page::Buttons => Page::Controls,
            Page::Cheats => Page::Game,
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
            Page::Game => ("This game", "Paused"),
            Page::Advanced => ("Advanced", "This game"),
            Page::Hacks => ("Speed hacks", "This game"),
            Page::Graphics => ("Graphics", "This game"),
            Page::Cpu => ("CPU", "This game"),
            Page::Loading => ("Loading", "This game"),
            Page::System => ("System", "This game"),
            Page::Buttons => ("Buttons", "This game"),
            Page::Cheats => ("Cheats", "This game"),
        }
    }
}

impl Field {
    /// picked with A rather than changed with left and right.
    fn action(self) -> bool {
        matches!(self, Field::Resume | Field::Reset | Field::Quit | Field::Restart | Field::Compatible | Field::Defaults | Field::Back | Field::EditControls | Field::Name | Field::Open(_) | Field::Unmap | Field::Import | Field::NoCheats)
    }
}

pub enum Action {
    None,
    Redraw,
    /// a setting changed, which the game takes up at once.
    Changed,
    Resume,
    Reset,
    Quit,
    /// the touch controls to move and size.
    EditControls,
    /// the owner's name to type.
    EditName,
}

/// the layouts the menu goes through, with the screens swapped or not.
const LAYOUTS: [(Layout, bool, &str); 7] = [
    (Layout::BigTop, false, "Big top"),
    (Layout::BigTop, true, "Swapped"),
    (Layout::TopOnly, false, "Top only"),
    (Layout::TopOnly, true, "Bottom only"),
    (Layout::SideBySide, false, "Side by side"),
    (Layout::BigBeside, false, "Big top, small beside"),
    (Layout::Original, false, "Original size"),
];
const CAPS: [u32; 3] = [20, 30, 60];
const RESOLUTIONS: [f32; 10] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
/// the languages and regions in cfg's order.
const LANGUAGES: [&str; 12] = ["Japanese", "English", "French", "German", "Italian", "Spanish", "Chinese (simplified)", "Korean", "Dutch", "Portuguese", "Russian", "Chinese (traditional)"];
const REGIONS: [&str; 7] = ["Japan", "USA", "Europe", "Australia", "China", "Korea", "Taiwan"];

#[derive(Default)]
pub struct Menu {
    pub open: bool,
    page: Page,
    cursor: usize,
    /// Reset or Quit waiting for A again.
    confirm: Option<usize>,
    last: HashSet<u16>,
    held: u32,
}

/// whether a field does anything on this handheld: touch controls where a
/// program around the frontend gives touches, an Android app's; filling the
/// displays with a screen on each; turning a panel the frontend drives
/// itself, which an Android window does on its own; and power where the
/// launcher gives a program for it.
fn useful(field: Field) -> bool {
    match field {
        Field::TouchControls | Field::EditControls => crate::input::shared().is_some(),
        Field::Stretch => zakuro_gpu::second_window() || zakuro_gpu::stacked(),
        Field::Rotation => crate::input::shared().is_none(),
        Field::Power => std::env::var_os("POCKET_NATIVE_POWER").is_some(),
        _ => true,
    }
}

/// a page's sections, titled, with every field it has on any handheld.
fn every(page: Page, profile: &Profile) -> Vec<(&'static str, Vec<Field>)> {
    let toggles = |range: std::ops::RangeInclusive<usize>| range.map(Field::Toggle).collect();
    let back = ("", vec![Field::Back]);
    let restart = "Requires restart";
    match page {
        Page::Main => vec![
            ("", vec![Field::Resume, Field::Open(Page::Settings), Field::Open(Page::Device), Field::Open(Page::Controls), Field::Open(Page::Game), Field::Open(Page::Advanced)]),
            ("", vec![Field::Reset, Field::Quit]),
        ],
        Page::Settings => vec![
            ("Screens", vec![Field::Layout, Field::Aspect, Field::Resolution, Field::Smooth, Field::Stretch, Field::Interpolate, Field::Rotation]),
            ("Show", vec![Field::ShowFps, Field::ShowClock, Field::ShowBuilding, Field::ShowSaving]),
            ("Speed", vec![Field::FrameCap, Field::Power, Field::Toggle(0), Field::Toggle(29), Field::Toggle(30), Field::FrameSkip]),
            back,
        ],
        Page::Device => vec![("Touch", vec![Field::TouchControls, Field::EditControls, Field::TouchSpeed, Field::Cursor]), ("Console", vec![Field::PlayCoins]), back],
        Page::Controls => vec![
            ("Buttons", vec![Field::Open(Page::Buttons), Field::Buttons]),
            ("Sticks and d-pad", vec![Field::LeftStick, Field::Dpad, Field::RightStick]),
            ("Tilt", vec![Field::ReverseTiltX, Field::ReverseTiltY]),
            back,
        ],
        Page::Game => vec![("Options", (0..profile.options.len()).map(Field::Option).collect()), ("", vec![Field::Open(Page::Cheats), Field::Back])],
        Page::Advanced => vec![
            ("", [Page::Hacks, Page::Graphics, Page::Cpu, Page::Loading, Page::System].map(Field::Open).to_vec()),
            ("", vec![Field::Restart, Field::Compatible, Field::Defaults, Field::Back]),
        ],
        Page::Hacks => vec![(restart, toggles(1..=11)), back],
        Page::Graphics => vec![(restart, [toggles(12..=18), vec![Field::Toggle(31)], toggles(19..=22), vec![Field::Toggle(28), Field::Toggle(33)]].concat()), back],
        Page::Cpu => vec![(restart, [toggles(23..=24), toggles(34..=35)].concat()), back],
        Page::Loading => vec![(restart, toggles(25..=27)), back],
        Page::System => vec![(restart, vec![Field::Language, Field::Region, Field::Name, Field::Toggle(32)]), back],
        Page::Buttons => vec![("The handheld's button for each 3DS one", (0..MAPPED.len()).map(Field::Map).collect()), ("", vec![Field::Unmap, Field::Back])],
        Page::Cheats => match crate::cheats::lock().list.len() {
            0 => vec![("No cheats yet", vec![Field::NoCheats]), ("", vec![Field::Import, Field::Back])],
            count => vec![("From the game's cheat file", (0..count).map(Field::Cheat).collect()), ("", vec![Field::Import, Field::Back])],
        },
    }
}

/// the same with the fields that do something on this handheld.
fn sections(page: Page, profile: &Profile) -> Vec<(&'static str, Vec<Field>)> {
    every(page, profile).into_iter().map(|(section, fields)| (section, fields.into_iter().filter(|&field| useful(field)).collect())).collect()
}

fn fields(page: Page, profile: &Profile) -> Vec<Field> {
    sections(page, profile).into_iter().flat_map(|(_, fields)| fields).collect()
}

fn step<T: Copy + PartialEq>(values: &[T], current: T, by: isize) -> T {
    let at = values.iter().position(|&value| value == current).unwrap_or(0) as isize;
    values[(at + by).rem_euclid(values.len() as isize) as usize]
}

fn label(field: Field, settings: &Settings, game: &GameSettings, profile: &Profile) -> (String, String) {
    let (name, value) = match field {
        Field::Layout => {
            let named = LAYOUTS.iter().find(|(layout, swapped, _)| (*layout, *swapped) == (settings.layout, settings.swapped));
            let value = match named {
                Some((.., name)) => name.to_string(),
                None => format!("{}, swapped", LAYOUTS.iter().find(|(layout, ..)| *layout == settings.layout).map_or("", |(.., name)| name)),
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
        Field::Interpolate => ("Frame interpolation", if settings.interpolate_to == 0 { "Off".into() } else { format!("Up to {} fps", settings.interpolate_to) }),
        Field::ShowFps => ("Show fps", if settings.show_fps { "On" } else { "Off" }.into()),
        Field::ShowClock => ("Clock and battery", if settings.show_clock { "On" } else { "Off" }.into()),
        Field::ShowBuilding => ("Shader popup", if settings.show_building { "On" } else { "Off" }.into()),
        Field::ShowSaving => ("Saving popup", if settings.show_saving { "On" } else { "Off" }.into()),
        Field::Rotation => {
            let rotation = match settings.rotation {
                Rotation::Auto => "Auto",
                Rotation::Clockwise => "Clockwise",
                Rotation::CounterClockwise => "Counter clockwise",
                Rotation::UpsideDown => "Upside down",
                Rotation::Off => "Off",
            };
            ("Rotation", rotation.into())
        }
        Field::FrameCap => ("Frame cap", format!("{} fps", game.frame_cap(settings))),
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
        Field::RightStick => ("Right stick", if settings.right_stick == RightStick::CStick { "C-stick" } else { "Touch cursor" }.into()),
        Field::ReverseTiltX => ("Reverse tilt X", if settings.reverse_tilt_x { "On" } else { "Off" }.into()),
        Field::ReverseTiltY => ("Reverse tilt Y", if settings.reverse_tilt_y { "On" } else { "Off" }.into()),
        Field::TouchControls => ("Touch controls", if settings.touch_controls { "On" } else { "Off" }.into()),
        Field::EditControls => ("Edit touch controls", "→".into()),
        Field::Resume => ("Resume", String::new()),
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
        Field::Restart => ("Restart game", String::new()),
        Field::Compatible => ("Most compatible", String::new()),
        Field::Defaults => ("Reset to defaults", String::new()),
        Field::Back => ("Back", String::new()),
        Field::Open(page) => {
            let name = match page {
                Page::Advanced => "Advanced settings",
                Page::Buttons => "Button mapping",
                page => page.heading().0,
            };
            let value = match page {
                Page::Buttons if !game.buttons.is_empty() => "Changed →".into(),
                Page::Cheats => match crate::cheats::lock().list.iter().filter(|cheat| cheat.enabled).count() {
                    0 => "→".into(),
                    on => format!("{on} on →"),
                },
                _ => "→".into(),
            };
            (name, value)
        }
        Field::Map(index) => {
            let name = MAPPED[index].0;
            return (format!("3DS {name}"), game.buttons.get(name).map_or("Default".into(), |&key| key_name(key).into()));
        }
        Field::Unmap => ("Every button as it was", String::new()),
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
                Some(crate::cheats::Imported::Nothing) => format!("No {}", cheats.file_name()),
                Some(crate::cheats::Imported::Added(0)) => "Nothing new".into(),
                Some(crate::cheats::Imported::Added(added)) => format!("{added} added"),
                Some(crate::cheats::Imported::Unsaved(_)) => "Could not save".into(),
            };
            ("Import cheats", value)
        }
        Field::NoCheats => ("Cheat files go in", crate::cheats::lock().folder()),
    };
    (name.to_owned(), value)
}

fn change(field: Field, by: isize, settings: &mut Settings, game: &mut GameSettings, profile: &Profile) {
    match field {
        Field::Layout => {
            let at = LAYOUTS.iter().position(|(layout, swapped, _)| (*layout, *swapped) == (settings.layout, settings.swapped));
            let at = at.or_else(|| LAYOUTS.iter().position(|(layout, ..)| *layout == settings.layout)).unwrap_or(0) as isize;
            let (layout, swapped, _) = LAYOUTS[(at + by).rem_euclid(LAYOUTS.len() as isize) as usize];
            (settings.layout, settings.swapped) = (layout, swapped);
        }
        Field::Aspect => settings.aspect = step(&Aspect::ALL, settings.aspect, by),
        // one saved between them, as 1.5, steps to the whole one that way
        Field::Resolution if settings.resolution.fract() != 0.0 => settings.resolution = if by > 0 { settings.resolution.ceil() } else { settings.resolution.floor() },
        Field::Resolution => settings.resolution = step(&RESOLUTIONS, settings.resolution, by),
        Field::Smooth => settings.smooth = !settings.smooth,
        Field::Stretch => {
            let at = Stretch::ALL.iter().position(|&stretch| stretch == settings.stretched).unwrap_or(0) as isize;
            settings.stretched = Stretch::ALL[(at + by).rem_euclid(Stretch::ALL.len() as isize) as usize];
        }
        Field::Interpolate => settings.interpolate_to = step(&[0, 30, 60], settings.interpolate_to, by),
        Field::ShowFps => settings.show_fps = !settings.show_fps,
        Field::ShowClock => settings.show_clock = !settings.show_clock,
        Field::ShowBuilding => settings.show_building = !settings.show_building,
        Field::ShowSaving => settings.show_saving = !settings.show_saving,
        Field::Rotation => settings.rotation = step(&[Rotation::Auto, Rotation::Clockwise, Rotation::CounterClockwise, Rotation::UpsideDown, Rotation::Off], settings.rotation, by),
        Field::FrameCap => game.frame_cap = Some(step(&CAPS, game.frame_cap(settings), by)),
        Field::Power => game.power = Some(step(&[Power::Saver, Power::Balanced, Power::Performance], game.power(settings), by)),
        Field::Option(index) => {
            let option = &profile.options[index];
            let on = game.options.get(&option.name).copied().unwrap_or(option.default);
            game.options.insert(option.name.clone(), !on);
        }
        Field::TouchSpeed => settings.touch_speed = step(&[Speed::Slow, Speed::Normal, Speed::Fast], settings.touch_speed, by),
        Field::Cursor => settings.cursor = step(&[Cursor::Auto, Cursor::Shown, Cursor::Hidden], settings.cursor, by),
        Field::Buttons => settings.buttons = step(&[Buttons::Nintendo, Buttons::Xbox], settings.buttons, by),
        Field::LeftStick => settings.left_stick = step(&[Stick::CirclePad, Stick::Dpad, Stick::Touch], settings.left_stick, by),
        Field::Dpad => settings.dpad = step(&[Dpad::Dpad, Dpad::CirclePad, Dpad::Touch], settings.dpad, by),
        Field::RightStick => settings.right_stick = step(&[RightStick::Cursor, RightStick::CStick], settings.right_stick, by),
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
        Field::Compatible => game.advanced = Some(Advanced::compatible(Advanced::of(game, profile))),
        Field::Defaults => game.advanced = None,
        Field::Map(index) => {
            let name = MAPPED[index].0;
            let choices = [None, Some(Key::A), Some(Key::B), Some(Key::X), Some(Key::Y), Some(Key::L), Some(Key::R), Some(Key::Select), Some(Key::Start), Some(Key::Off)];
            match step(&choices, game.buttons.get(name).copied(), by) {
                Some(key) => game.buttons.insert(name.to_owned(), key),
                None => game.buttons.remove(name),
            };
        }
        Field::Unmap => game.buttons.clear(),
        Field::Cheat(index) => crate::cheats::lock().switch(index),
        Field::Import => {
            crate::cheats::lock().import();
        }
        Field::NoCheats => {}
        Field::Resume | Field::Reset | Field::Quit | Field::Restart | Field::Back | Field::EditControls | Field::Name | Field::Open(_) => {}
    }
}

/// what the help under the list says about a field.
fn help(field: Field, profile: &Profile) -> &str {
    match field {
        Field::Layout => "Where the screens go. A tap of L2 swaps them, FN or L3 with R1 switch to one big screen.",
        Field::Aspect => "The screens' shape: as on the 3DS, by whole pixels, 4:3, 16:10, 16:9, stretched, or the top one's sides cropped.",
        Field::Resolution => "How sharp the 3D is drawn, times the 3DS's own. Higher takes more GPU. Restart the game for it.",
        Field::Smooth => "Smooths the picture as it is scaled up. Off is sharper, with uneven pixels.",
        Field::Stretch => "With a screen on each display, the screens stretched over theirs: no bars, but out of shape.",
        Field::Interpolate => "Fills in pictures halfway between a game's, up to 30 or 60 a second.",
        Field::ShowFps => "Displays fps and temps.",
        Field::ShowClock => "The battery and a 12-hour clock, in the bottom left corner.",
        Field::ShowBuilding => "The box in the top left corner while new shaders build. Off hides it, they still build.",
        Field::ShowSaving => "The word in the top right corner while the game saves, to leave the power on. Off hides it.",
        Field::Rotation => "Turns the picture for a screen that shows it the wrong way round. Takes effect when the game starts again.",
        Field::FrameCap => "The most pictures shown a second in this game. Lower lasts longer and runs cooler.",
        Field::Power => "How fast the CPU and GPU run in this game. Performance is fastest and warmest, Saver lasts longest.",
        Field::Option(index) => &profile.options[index].help,
        Field::TouchSpeed => "How fast the right stick moves the touch cursor. R2 or R3 touches.",
        Field::Cursor => "The cursor over the bottom screen. Auto hides it on two screens but while the stick moves it.",
        Field::Buttons => "Which face buttons are A and B: where Nintendo puts them, or where Xbox does.",
        Field::LeftStick => "The left stick as the circle pad, the d-pad, or the touch cursor, for handhelds with one stick.",
        Field::Dpad => "The d-pad as itself, the circle pad or the touch cursor. FN or L3 with Select switches it in game.",
        Field::RightStick => "The touch cursor, or the C-stick with L2 and R2 as ZL and ZR for New 3DS games. R3 switches it in game.",
        Field::ReverseTiltX => "Holding L2, the right stick tilts the console. On tilts it the other way left and right.",
        Field::ReverseTiltY => "Holding L2, the right stick tilts the console. On tilts it the other way up and down.",
        Field::TouchControls => "Buttons and a circle pad on the touch screen. They hide while a gamepad is used.",
        Field::EditControls => "Move and size the touch controls, for the way the screen is held now. Done or FN to finish.",
        Field::Resume => "Back to the game. B or FN does the same.",
        Field::Reset => "Starts the game again from the beginning.",
        Field::Quit => if cfg!(target_os = "android") { "Back to the game list." } else { "Back to EmulationStation." },
        Field::Toggle(index) => TOGGLES[index].3,
        Field::FrameSkip => "The most pictures left out in a row while this game is behind waiting on the GPU. Off is smoother and slower.",
        Field::Language => "The console language the game is told. Games without it pick one of their own.",
        Field::Region => "The console region the game is told. A game from another region may want its own.",
        Field::Name => "The console owner's name every game is told, and their Mii's. A save keeps the name it was made with.",
        Field::PlayCoins => "The 3DS's play coins, 0 to 300, shared by every game. A game may need a restart to see a change.",
        Field::Restart => "Starts the game again, for the settings that require a restart.",
        Field::Compatible => "Turns off every speed hack a game could trip over, then restart. If that helps, turn them back on one at a time.",
        Field::Defaults => "Back to what this game starts with, the skipping under Speed in Settings too. Frame cap and power stay.",
        Field::Back => "Back to the page before. B does the same.",
        Field::Open(page) => match page {
            Page::Main => "",
            Page::Settings => "The screens and what shows over them, and how fast this game runs.",
            Page::Device => "This handheld's own, for every game: the touch controls, the touch cursor and Play Coins.",
            Page::Controls => "The buttons, the sticks and d-pad, and tilting.",
            Page::Game => "This game's own options, and its cheats.",
            Page::Advanced => "This game's switches for speed and for games that do not run right.",
            Page::Hacks => "The speed hacks, together or one at a time. Off is the first thing to try when a game looks wrong.",
            Page::Graphics => "How the GPU draws and builds shaders, for pictures that look wrong and for hitches.",
            Page::Cpu => "How the game's code runs, on which cores, and the GPU's timing.",
            Page::Loading => "Exact event timing, and what is built and read ahead while the game starts.",
            Page::System => "The console language, region and owner's name the game is told, and New 3DS mode.",
            Page::Buttons => "Which of the handheld's buttons press the 3DS's, for this game.",
            Page::Cheats => "Cheat codes as Citra and Azahar keep them, on or off for this game, and importing more.",
        },
        Field::Map(_) => "The handheld button that presses this 3DS button in this game. Default follows the A/B layout.",
        Field::Unmap => "Every button back as the controls set them.",
        Field::Cheat(index) if crate::cheats::lock().writes_code(index) => "This one changes the game's own code, which runs recompiled here, so it does nothing. Citra still can.",
        Field::Cheat(_) => "On writes this cheat into the game's memory every frame. Some only work while a button is held.",
        Field::Import => "Adds the cheats from this file in the cheats folder beside games, as Citra keeps them. Ones here stay as they are.",
        Field::NoCheats => "Put Citra or Azahar cheat files, named by title id, in the cheats folder beside games, then Import cheats.",
    }
}

/// a handheld button as the mapping page names it.
fn key_name(key: Key) -> &'static str {
    match key {
        Key::A => "A",
        Key::B => "B",
        Key::X => "X",
        Key::Y => "Y",
        Key::L => "L",
        Key::R => "R",
        Key::Select => "Select",
        Key::Start => "Start",
        Key::Off => "Off",
    }
}

/// text cut short with "..." to be no wider than width.
fn shortened(canvas: &Canvas, face: usize, text: &str, width: f32) -> String {
    let mut text = text.to_owned();
    if canvas.measure(face, &text) <= width {
        return text;
    }
    while !text.is_empty() && canvas.measure(face, &format!("{}...", text.trim_end())) > width {
        text.pop();
    }
    format!("{}...", text.trim_end())
}

/// text broken into lines no wider than width.
fn wrap(canvas: &Canvas, face: usize, text: &str, width: f32) -> Vec<String> {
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
    /// opens on the paused page, on Resume unless it was closed there.
    pub fn show(&mut self) {
        if self.page != Page::Main {
            self.cursor = 0;
        }
        (self.open, self.page, self.confirm) = (true, Page::Main, None);
    }

    /// back up a page, onto the entry that opened this one.
    fn back(&mut self, profile: &Profile) -> Action {
        let from = self.page;
        (self.page, self.confirm) = (from.parent(), None);
        self.cursor = fields(self.page, profile).iter().position(|&field| field == Field::Open(from)).unwrap_or(0);
        Action::Redraw
    }

    /// the keys held this frame, d-pad presses repeating while held.
    pub fn input(&mut self, keys: &HashSet<u16>, settings: &mut Settings, game: &mut GameSettings, profile: &Profile) -> Action {
        let direction = [UP, DOWN, LEFT, RIGHT].into_iter().find(|key| keys.contains(key));
        self.held = if direction.is_some_and(|key| self.last.contains(&key)) { self.held + 1 } else { 0 };
        let repeat = self.held == 0 || (self.held >= 18 && self.held.is_multiple_of(5));
        let pressed = |key: u16| keys.contains(&key) && !self.last.contains(&key);
        let (a, b) = (pressed(A), pressed(B));
        self.last = keys.clone();
        let fields = fields(self.page, profile);
        self.cursor = self.cursor.min(fields.len() - 1);
        let field = fields[self.cursor];
        match direction.filter(|_| repeat) {
            Some(UP) | Some(DOWN) => {
                let by = if direction == Some(UP) { fields.len() - 1 } else { 1 };
                (self.cursor, self.confirm) = ((self.cursor + by) % fields.len(), None);
                return Action::Redraw;
            }
            Some(key) if !field.action() => {
                change(field, if key == LEFT { -1 } else { 1 }, settings, game, profile);
                return Action::Changed;
            }
            _ => {}
        }
        if b {
            if self.confirm.take().is_some() {
                return Action::Redraw;
            }
            if self.page != Page::Main {
                return self.back(profile);
            }
            self.open = false;
            return Action::Resume;
        }
        if !a {
            return Action::None;
        }
        match field {
            Field::Resume => {
                self.open = false;
                Action::Resume
            }
            Field::Open(page) => {
                (self.page, self.cursor, self.confirm) = (page, 0, None);
                Action::Redraw
            }
            Field::Back => self.back(profile),
            Field::EditControls => {
                self.open = false;
                Action::EditControls
            }
            Field::Reset | Field::Quit | Field::Restart if self.confirm != Some(self.cursor) => {
                self.confirm = Some(self.cursor);
                Action::Redraw
            }
            Field::Reset | Field::Restart => Action::Reset,
            Field::Name => Action::EditName,
            Field::Quit => Action::Quit,
            // the cheats added go above, the cursor stays on the import
            Field::Import => {
                change(field, 1, settings, game, profile);
                self.cursor = crate::menu::fields(self.page, profile).iter().position(|&field| field == Field::Import).unwrap_or(0);
                Action::Changed
            }
            field => {
                change(field, 1, settings, game, profile);
                Action::Changed
            }
        }
    }

    pub fn draw(&self, canvas: &mut Canvas, settings: &Settings, game: &GameSettings, profile: &Profile, title: &str) {
        canvas.fill([0.0, 0.0, 640.0, 480.0], rgba([0, 0, 0], 150));
        let (x0, y0, x1, y1) = (120.0, 16.0, 520.0, 464.0);
        canvas.fill([x0, y0, x1, y1], rgba(PANEL, 255));
        canvas.fill([x0 + 2.0, y0 + 2.0, x1 - 2.0, y0 + 30.0], rgba(HEADER, 255));
        canvas.outline([x0, y0, x1, y1], 2.0, rgba(EDGE, 255));
        let (heading, state) = self.page.heading();
        canvas.text(BIG, heading, x0 + 14.0, y0 + 7.0, rgba(TEXT, 255), false);
        let mut left = x0 + 14.0 + canvas.measure(BIG, heading) + 16.0;
        if self.page == Page::Main {
            let version = concat!("v", env!("CARGO_PKG_VERSION"));
            canvas.text(SMALL, version, left - 8.0, y0 + 9.0, rgba(DIM, 255), false);
            left += canvas.measure(SMALL, version);
        }
        let state = format!(" · {state}");
        let title = shortened(canvas, SMALL, title, x1 - 14.0 - left - canvas.measure(SMALL, &state));
        canvas.text(SMALL, &format!("{title}{state}"), x1 - 14.0, y0 + 9.0, rgba(DIM, 255), true);

        // the headings and fields from the top of the list, scrolled to keep
        // the selected field in view
        let mut rows = Vec::new();
        let (mut y, mut index, mut selected) = (0.0, 0, 0.0);
        for (section, fields) in sections(self.page, profile) {
            y += 3.0;
            if !section.is_empty() {
                rows.push((y, None, section));
                y += ROW;
            }
            if fields.is_empty() {
                rows.push((y, None, "Nothing to set for this game"));
                y += ROW;
            }
            for field in fields {
                if index == self.cursor {
                    selected = y;
                }
                rows.push((y, Some((index, field)), ""));
                (y, index) = (y + ROW, index + 1);
            }
        }
        // two lines of help above the footer
        let help_top = y1 - 66.0;
        let (top, height) = (y0 + 41.0, help_top - 4.0 - (y0 + 41.0));
        let scroll = (selected + ROW - height).max(0.0);
        let more = match (scroll > 0.0, y - scroll > height) {
            (true, true) => "↑ ↓",
            (true, false) => "↑",
            (false, true) => "↓",
            (false, false) => "",
        };
        canvas.text(SMALL, more, (x0 + x1) / 2.0 + 6.0, y1 - 21.0, rgba(ACCENT, 255), false);
        for (y, field, text) in rows {
            let y = y - scroll;
            if y < 0.0 || y + ROW > height {
                continue;
            }
            let y = top + y;
            let Some((index, field)) = field else {
                let color = if text.starts_with("Nothing") { DIM } else { ACCENT };
                canvas.text(SMALL, text, x0 + if color == DIM { 22.0 } else { 14.0 }, y, rgba(color, 255), false);
                continue;
            };
            let selected = index == self.cursor;
            if selected {
                canvas.fill([x0 + 8.0, y - 2.0, x1 - 8.0, y + 17.0], rgba(HIGHLIGHT, 255));
            }
            let (name, value) = label(field, settings, game, profile);
            // a cheat's name, the file's, cut short to stay clear of its value
            let name = if matches!(field, Field::Cheat(_)) { shortened(canvas, BIG, &name, x1 - x0 - 52.0 - canvas.measure(BIG, &value)) } else { name };
            if self.confirm == Some(index) {
                let ask = match field {
                    Field::Quit => "Quit? Unsaved progress is lost",
                    Field::Restart => "Restart? Unsaved progress is lost",
                    _ => "Reset? Unsaved progress is lost",
                };
                canvas.text(BIG, ask, x0 + 22.0, y, rgba(WARNING, 255), false);
                canvas.text(SMALL, "A again", x1 - 18.0, y + 2.0, rgba(WARNING, 255), true);
            } else {
                canvas.text(BIG, &name, x0 + 22.0, y, rgba(TEXT, 255), false);
                let value = if selected && field == Field::Layout { format!("<  {value}  >") } else { value };
                canvas.text(BIG, &value, x1 - 18.0, y, rgba(if selected { TEXT } else { ACCENT }, 255), true);
            }
        }
        canvas.fill([x0 + 10.0, help_top, x1 - 10.0, help_top + 1.0], rgba([32, 48, 72], 255));
        if let Some(&field) = fields(self.page, profile).get(self.cursor) {
            let lines = wrap(canvas, SMALL, help(field, profile), x1 - x0 - 28.0);
            for (line, text) in lines.iter().take(2).enumerate() {
                canvas.text(SMALL, text, x0 + 14.0, help_top + 6.0 + line as f32 * 16.0, rgba(DIM, 255), false);
            }
        }
        canvas.fill([x0 + 10.0, y1 - 27.0, x1 - 10.0, y1 - 26.0], rgba([32, 48, 72], 255));
        canvas.text(SMALL, "A  select    B  back", x0 + 14.0, y1 - 21.0, rgba(DIM, 255), false);
        canvas.text(SMALL, "Left/right  change", x1 - 14.0, y1 - 21.0, rgba(DIM, 255), true);
    }
}

/// the screen a start shows while it builds the shaders the game's list
/// and the kit's precache list hold, how many of how many and about how
/// long is left, before the game itself.
pub fn preparing(canvas: &mut Canvas, (width, height): (u32, u32), done: usize, total: usize, remaining: Option<std::time::Duration>) {
    let (width, height) = (width as f32, height as f32);
    let centred = |canvas: &mut Canvas, size: usize, text: &str, y: f32, color: [u8; 3]| canvas.text(size, text, (width - canvas.measure(size, text)) / 2.0, y, rgba(color, 255), false);
    let [logo_width, logo_height] = Canvas::logo_size();
    canvas.logo(((width - logo_width) / 2.0).round(), height / 2.0 - 52.0 - logo_height, rgba(TEXT, 255));
    centred(canvas, BIG, "Preparing shaders", height / 2.0 - 40.0, TEXT);
    let (left, right, top) = (width * 0.2, width * 0.8, height / 2.0);
    canvas.fill([left, top, right, top + 10.0], rgba([32, 48, 72], 255));
    canvas.fill([left, top, left + (right - left) * done as f32 / total.max(1) as f32, top + 10.0], rgba(TEXT, 255));
    let count = match remaining.map(|time| time.as_secs()) {
        Some(seconds @ 60..) => format!("{done} of {total}, about {} min left", seconds.div_ceil(60)),
        Some(seconds) => format!("{done} of {total}, about {} s left", seconds.max(1)),
        None => format!("{done} of {total}"),
    };
    centred(canvas, SMALL, &count, top + 22.0, DIM);
    centred(canvas, SMALL, "Only on a first start, or when the game used new ones last time", top + 44.0, DIM);
    centred(canvas, SMALL, "Press B to skip the rest, which build as you play", top + 80.0, TEXT);
}

/// what the bottom corners show while the game runs: the frame rate and the
/// temperature at the right, the battery and the time at the left.
#[derive(PartialEq)]
pub struct Status {
    fps: Option<String>,
    battery: Option<i64>,
    clock: Option<String>,
    /// what a hotkey just did, at the top.
    pub note: Option<&'static str>,
    /// how many shaders are still building, at the top left, and how many
    /// of the generic stand-ins of how many, a first run's long build.
    building: Option<(usize, (usize, usize))>,
    /// the game writing its saves, at the top right, for the power to stay
    /// on until they reached the card.
    pub saving: bool,
}

impl Status {
    /// none when the settings show nothing.
    pub fn now(settings: &Settings, fps: u32, note: Option<&'static str>, building: Option<(usize, (usize, usize))>, saving: bool) -> Option<Status> {
        let read = |path: &str| std::fs::read_to_string(path).ok().and_then(|text| text.trim().parse::<i64>().ok());
        let status = Status {
            fps: settings.show_fps.then(|| match read("/sys/class/thermal/thermal_zone0/temp") {
                Some(milli) => format!("{fps} fps · {}°C", milli / 1000),
                None => format!("{fps} fps"),
            }),
            battery: settings.show_clock.then(battery).flatten(),
            clock: settings.show_clock.then(clock),
            note,
            building: building.filter(|_| settings.show_building),
            saving: saving && settings.show_saving,
        };
        (status.fps.is_some() || status.clock.is_some() || note.is_some() || status.building.is_some() || status.saving).then_some(status)
    }

    pub fn draw(&self, canvas: &mut Canvas, (width, height): (u32, u32)) {
        let (width, height) = (width as f32, height as f32);
        let (top, bottom) = (height - 32.0, height - 8.0);
        let backing = rgba([0, 0, 0], 160);
        if let Some(note) = self.note {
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

/// the battery's percentage, from whichever power supply is the battery:
/// battery on the R36S, named another way on others, Knulli's among them.
fn battery() -> Option<i64> {
    static CAPACITY: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    let capacity = CAPACITY.get_or_init(|| {
        let supplies = std::fs::read_dir("/sys/class/power_supply").ok()?;
        let battery = supplies.flatten().map(|supply| supply.path()).find(|supply| std::fs::read_to_string(supply.join("type")).is_ok_and(|kind| kind.trim() == "Battery"))?;
        Some(battery.join("capacity"))
    });
    std::fs::read_to_string(capacity.as_ref()?).ok()?.trim().parse().ok()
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
mod tests {
    use super::*;
    use crate::font::Font;

    const PAGES: [Page; 13] = [Page::Main, Page::Settings, Page::Device, Page::Controls, Page::Game, Page::Advanced, Page::Hacks, Page::Graphics, Page::Cpu, Page::Loading, Page::System, Page::Buttons, Page::Cheats];

    /// every field each page can have, on any handheld.
    fn everywhere(profile: &Profile) -> Vec<Field> {
        PAGES.into_iter().flat_map(|page| every(page, profile).into_iter().flat_map(|(_, fields)| fields)).collect()
    }

    /// a button pressed and let go.
    fn press(menu: &mut Menu, key: u16, settings: &mut Settings, game: &mut GameSettings, profile: &Profile) -> Action {
        let action = menu.input(&HashSet::from([key]), settings, game, profile);
        menu.input(&HashSet::new(), settings, game, profile);
        action
    }

    fn select(menu: &mut Menu, field: Field, profile: &Profile) {
        menu.cursor = fields(menu.page, profile).iter().position(|&at| at == field).unwrap();
    }

    /// every field's help fits the two lines under the list.
    #[test]
    fn the_help_fits_its_two_lines() {
        let font = Font::load();
        let canvas = Canvas::new(&font, (640, 480));
        let profile = Profile::default();
        let long: Vec<String> = everywhere(&profile)
            .into_iter()
            .filter_map(|field| {
                let lines = wrap(&canvas, SMALL, help(field, &profile), 400.0 - 28.0);
                (lines.is_empty() || lines.len() > 2).then(|| format!("{field:?}: {lines:?}"))
            })
            .collect();
        assert!(long.is_empty(), "{long:#?}");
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
            Field::Layout, Field::Aspect, Field::Resolution, Field::Smooth, Field::Stretch, Field::Interpolate, Field::ShowFps, Field::ShowClock, Field::ShowBuilding, Field::ShowSaving, Field::Rotation,
            Field::FrameCap, Field::Power, Field::FrameSkip, Field::TouchSpeed, Field::Cursor, Field::Buttons, Field::LeftStick, Field::Dpad, Field::RightStick, Field::ReverseTiltX, Field::ReverseTiltY,
            Field::TouchControls, Field::EditControls, Field::Language, Field::Region, Field::Name, Field::PlayCoins, Field::Resume, Field::Reset, Field::Quit, Field::Restart, Field::Compatible, Field::Defaults, Field::Unmap,
        ];
        for setting in settings {
            assert_eq!(fields.iter().filter(|&&field| field == setting).count(), 1, "{setting:?}");
        }
    }

    /// every page but the paused one opens from its parent, from one entry,
    /// and back from it lands on that entry.
    #[test]
    fn every_page_opens_from_its_parent_and_goes_back() {
        let profile = Profile::default();
        for page in PAGES.into_iter().skip(1) {
            let opened = every(page.parent(), &profile).into_iter().flat_map(|(_, fields)| fields).filter(|&field| field == Field::Open(page)).count();
            assert_eq!(opened, 1, "{page:?}");
            if page.parent() != Page::Main {
                assert_eq!(page.parent().parent(), Page::Main, "{page:?}");
            }
            let mut menu = Menu { page, cursor: 3, ..Menu::default() };
            menu.back(&profile);
            assert_eq!((menu.page, fields(menu.page, &profile)[menu.cursor]), (page.parent(), Field::Open(page)));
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
        assert_eq!((menu.page, fields(menu.page, &profile)[menu.cursor]), (Page::Controls, Field::Open(Page::Buttons)));
        press(&mut menu, B, &mut settings, &mut game, &profile);
        assert_eq!((menu.page, fields(menu.page, &profile)[menu.cursor]), (Page::Main, Field::Open(Page::Controls)));
        select(&mut menu, Field::Open(Page::Advanced), &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        select(&mut menu, Field::Open(Page::Graphics), &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        select(&mut menu, Field::Back, &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert_eq!((menu.page, fields(menu.page, &profile)[menu.cursor]), (Page::Advanced, Field::Open(Page::Graphics)));
        menu.open = false;
        menu.show();
        assert_eq!((menu.page, menu.cursor), (Page::Main, 0));
        assert!(matches!(press(&mut menu, B, &mut settings, &mut game, &profile), Action::Resume) && !menu.open);
    }

    /// every row under Speed is this game's, frame cap and power starting
    /// from the ones every game starts from, beside the screens' for every
    /// game.
    #[test]
    fn the_settings_page_keeps_this_games_own() {
        let (mut settings, mut game, profile) = (Settings { frame_cap: 20, power: Power::Saver, ..Settings::default() }, GameSettings::default(), Profile::default());
        let speed = every(Page::Settings, &profile).into_iter().find(|(section, _)| *section == "Speed").unwrap().1;
        assert_eq!(speed, [Field::FrameCap, Field::Power, Field::Toggle(0), Field::Toggle(29), Field::Toggle(30), Field::FrameSkip]);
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
        menu.back(&profile);
        assert_eq!((menu.page, fields(menu.page, &profile)[menu.cursor]), (Page::Controls, Field::Open(Page::Buttons)));
    }

    /// the page says where cheat files go while there are none, an import
    /// adds them above it and keeps the cursor on it, a cheat switches, one
    /// writing into the game's code says it does nothing, the help fits,
    /// and back lands on the row that opened the page.
    #[test]
    fn the_cheats_page_imports_switches_them_and_goes_back() {
        let root = std::env::temp_dir().join(format!("pn-menu-cheats-{}", std::process::id()));
        let data = root.join("pocket-native").join("games").join("0004000000055D00").join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(root.join("pocket-native").join("cheats")).unwrap();
        std::fs::write(root.join("pocket-native").join("cheats").join("0004000000055D00.txt"), "[Max money]\n*citra_enabled\n08123456 0098967F\n[Code patch]\n00101000 E3A00001\n").unwrap();
        let (cheats, _) = crate::cheats::Cheats::load(&data, 0x0004_0000_0005_5D00, 0x0010_0000..0x0020_0000, &mut Default::default());
        crate::cheats::set(cheats);
        let (mut settings, mut game, profile) = (Settings::default(), GameSettings::default(), Profile::default());
        let mut menu = Menu { page: Page::Cheats, ..Menu::default() };
        assert_eq!(fields(Page::Cheats, &profile), [Field::NoCheats, Field::Import, Field::Back]);
        assert_eq!(label(Field::NoCheats, &settings, &game, &profile).1, "pocket-native/cheats");
        assert_eq!(label(Field::Import, &settings, &game, &profile).1, "0004000000055D00.txt");
        select(&mut menu, Field::Import, &profile);
        press(&mut menu, A, &mut settings, &mut game, &profile);
        assert_eq!(fields(Page::Cheats, &profile)[menu.cursor], Field::Import);
        assert_eq!(label(Field::Import, &settings, &game, &profile).1, "2 added");
        select(&mut menu, Field::Cheat(0), &profile);
        press(&mut menu, RIGHT, &mut settings, &mut game, &profile);
        let labels = [Field::Cheat(0), Field::Cheat(1)].map(|field| label(field, &settings, &game, &profile));
        assert_eq!(labels, [("Max money".to_owned(), "Off".to_owned()), ("Code patch".to_owned(), "Off, no effect".to_owned())]);
        assert_eq!(label(Field::Open(Page::Cheats), &settings, &game, &profile).1, "→");
        let font = Font::load();
        let canvas = Canvas::new(&font, (640, 480));
        for field in [Field::Open(Page::Cheats), Field::Cheat(0), Field::Cheat(1), Field::Import, Field::NoCheats] {
            assert!(wrap(&canvas, SMALL, help(field, &profile), 400.0 - 28.0).len() <= 2, "{field:?}");
        }
        menu.back(&profile);
        assert_eq!((menu.page, fields(menu.page, &profile)[menu.cursor]), (Page::Game, Field::Open(Page::Cheats)));
        std::fs::remove_dir_all(root).unwrap();
    }
}
