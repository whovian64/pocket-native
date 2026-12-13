//! filters over the screens, a chain of passes as RetroArch runs them: each
//! reads the ones before and draws the next picture, the last over the
//! screen's area. Every picture in between has its top row first.

use super::*;
use crate::preset::{Format, Preset, Scale, Wrap};
use std::collections::VecDeque;

/// a picture a pass can read.
#[derive(Debug, Clone, Copy, PartialEq)]
enum From {
    /// the screen that many pictures ago.
    Screen(usize),
    Pass(usize),
    /// a pass's the picture before.
    Feedback(usize),
    Lookup(usize),
}

/// what a uniform is given.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Given {
    Picture(From),
    Size(From),
    OutputSize,
    ViewportSize,
    Matrix,
    Frame,
    Forward,
    Value(f32),
}

struct Built {
    program: glow::Program,
    /// the corners for whichever names a file has for them and the places
    /// in the picture, the same, and the attributes left, colors, all white.
    array: glow::VertexArray,
    white: Vec<u32>,
    uniforms: Vec<(glow::UniformLocation, u32, Given)>,
}

pub(super) struct Filter {
    preset: Arc<Preset>,
    built: Vec<Built>,
    lookups: Vec<(glow::Texture, [i32; 2])>,
    buffer: glow::Buffer,
    /// how many pictures back any pass reads the screen, whether one reads
    /// a pass's last, and whether one reads the screen's pixels by number.
    back: usize,
    feeds_back: bool,
    by_pixel: bool,
    /// the driver can have a texture black outside it.
    borders: bool,
}

#[derive(Clone, Copy)]
struct Target {
    texture: glow::Texture,
    framebuffer: glow::Framebuffer,
    size: [i32; 2],
    format: Format,
    mipmap: bool,
}

/// the pictures a filter keeps: each screen upright, the newest first, and
/// the passes' of each place a screen is drawn in, with the ones before.
#[derive(Default)]
pub(super) struct Pictures {
    screens: [VecDeque<Target>; 2],
    passes: [[Vec<Option<Target>>; 2]; 4],
    frames: u32,
    /// PRESENT_SOURCE with the top row first.
    turned: Option<glow::Program>,
}

unsafe fn target(gl: &glow::Context, size: [i32; 2], format: Format, mipmap: bool) -> Result<Target, String> {
    let texture = gl.create_texture()?;
    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
    let internal = match format {
        Format::Plain => glow::RGBA8,
        Format::Float => glow::RGBA16F,
        Format::Srgb => glow::SRGB8_ALPHA8,
    };
    let levels = if mipmap { 32 - (size[0].max(size[1]) as u32).leading_zeros() as i32 } else { 1 };
    gl.tex_storage_2d(glow::TEXTURE_2D, levels, internal, size[0], size[1]);
    let framebuffer = gl.create_framebuffer()?;
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
    gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
    if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
        free(gl, Target { texture, framebuffer, size, format, mipmap });
        return Err(format!("a {format:?} picture can't be drawn into here"));
    }
    gl.clear_color(0.0, 0.0, 0.0, 1.0);
    gl.clear(glow::COLOR_BUFFER_BIT);
    Ok(Target { texture, framebuffer, size, format, mipmap })
}

unsafe fn free(gl: &glow::Context, target: Target) {
    gl.delete_texture(target.texture);
    gl.delete_framebuffer(target.framebuffer);
}

/// how the texture bound is read.
unsafe fn read_as(gl: &glow::Context, linear: bool, wrap: Wrap, mipmap: bool, borders: bool) {
    let (near, far) = match (linear, mipmap) {
        (true, true) => (glow::LINEAR_MIPMAP_LINEAR, glow::LINEAR),
        (true, false) => (glow::LINEAR, glow::LINEAR),
        (false, true) => (glow::NEAREST_MIPMAP_NEAREST, glow::NEAREST),
        (false, false) => (glow::NEAREST, glow::NEAREST),
    };
    let wrap = match wrap {
        Wrap::Border if borders => glow::CLAMP_TO_BORDER,
        Wrap::Border | Wrap::Edge => glow::CLAMP_TO_EDGE,
        Wrap::Repeat => glow::REPEAT,
        Wrap::Mirror => glow::MIRRORED_REPEAT,
    };
    for (name, value) in [(glow::TEXTURE_MIN_FILTER, near), (glow::TEXTURE_MAG_FILTER, far), (glow::TEXTURE_WRAP_S, wrap), (glow::TEXTURE_WRAP_T, wrap)] {
        gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
    }
}

/// a name with the number in or after it taken out, 0 without one.
fn numbered(name: &str) -> (String, usize) {
    let digits: String = name.chars().filter(char::is_ascii_digit).collect();
    (name.chars().filter(|c| !c.is_ascii_digit()).collect(), digits.parse().unwrap_or(0))
}

/// what a pass's uniform of a name is given, none for one nobody sets.
fn given(preset: &Preset, pass: usize, name: &str) -> Option<Given> {
    let source = if pass == 0 { From::Screen(0) } else { From::Pass(pass - 1) };
    // a pass by its number, the screen for the one before the first
    let pass_at = |index: Option<usize>| index.filter(|&index| index < preset.passes.len()).map(From::Pass);
    let aliased = |alias: &str| preset.passes.iter().position(|pass| !alias.is_empty() && pass.alias == alias);
    let lookup = |name: &str| preset.lookups.iter().position(|lookup| lookup.name == name).map(From::Lookup);
    match name {
        "MVPMatrix" | "MVP" => return Some(Given::Matrix),
        "FrameCount" => return Some(Given::Frame),
        "FrameDirection" | "CurrentSubFrame" | "TotalSubFrames" => return Some(Given::Forward),
        "OutputSize" => return Some(Given::OutputSize),
        "FinalViewportSize" => return Some(Given::ViewportSize),
        _ => {}
    }
    if let Some(from) = lookup(name) {
        return Some(Given::Picture(from));
    }
    let known = if preset.slang {
        let picture = |name: &str| {
            let (base, number) = numbered(name);
            match base.as_str() {
                "Source" => Some(source),
                "Original" => Some(From::Screen(0)),
                "OriginalHistory" => Some(From::Screen(number)),
                "PassOutput" => pass_at(Some(number)),
                "PassFeedback" if number < preset.passes.len() => Some(From::Feedback(number)),
                _ => aliased(name).map(From::Pass).or_else(|| aliased(name.strip_suffix("Feedback")?).map(From::Feedback)),
            }
        };
        // OriginalHistorySize1 as well as a lookup's or an alias's NameSize
        let (base, number) = numbered(name);
        let sized = match base.as_str() {
            "OriginalHistorySize" => Some(From::Screen(number)),
            "PassOutputSize" => pass_at(Some(number)),
            "PassFeedbackSize" if number < preset.passes.len() => Some(From::Feedback(number)),
            _ => name.strip_suffix("Size").and_then(|name| picture(name).or(lookup(name))),
        };
        picture(name).map(Given::Picture).or(sized.map(Given::Size))
    } else {
        let picture = |name: &str| {
            let (base, number) = numbered(name);
            match base.as_str() {
                "" => Some(source),
                "Orig" => Some(From::Screen(0)),
                "Prev" => Some(From::Screen(number + 1)),
                "Feedback" => Some(From::Feedback(preset.feedback)),
                "Pass" => pass_at(number.checked_sub(1)),
                "PassPrev" if number == pass + 1 => Some(From::Screen(0)),
                "PassPrev" => pass_at(pass.checked_sub(number)),
                _ => aliased(name).map(From::Pass),
            }
        };
        ["TextureSize", "InputSize", "texture_size", "video_size"]
            .iter()
            .find_map(|end| picture(name.strip_suffix(end)?).map(Given::Size))
            .or_else(|| ["Texture", "texture"].iter().find_map(|end| picture(name.strip_suffix(end)?).map(Given::Picture)))
    };
    known.or_else(|| preset.values.get(name).map(|&value| Given::Value(value)))
}

impl Filter {
    pub(super) unsafe fn new(gl: &glow::Context, preset: Arc<Preset>) -> Result<Filter, String> {
        let mut filter = Filter { built: Vec::new(), lookups: Vec::new(), buffer: gl.create_buffer()?, back: 0, feeds_back: false, by_pixel: false, borders: gl.version().major > 3 || gl.version().minor >= 2 || gl.supported_extensions().contains("GL_EXT_texture_border_clamp"), preset };
        if let Err(error) = filter.build(gl) {
            filter.free(gl);
            return Err(error);
        }
        Ok(filter)
    }

    unsafe fn build(&mut self, gl: &glow::Context) -> Result<(), String> {
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.buffer));
        let corners: Vec<u8> = [[0.0f32, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]].as_flattened().iter().flat_map(|value| value.to_ne_bytes()).collect();
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &corners, glow::STATIC_DRAW);
        let preset = self.preset.clone();
        for (index, pass) in preset.passes.iter().enumerate() {
            // the first way's error says more than the last's
            let mut error = None;
            let program = pass.stages.iter().find_map(|[vertex, fragment]| link(gl, vertex, fragment).map_err(|said| error.get_or_insert(said).len()).ok());
            let program = program.ok_or_else(|| format!("pass {index}: {}", error.unwrap_or_default()))?;
            let array = gl.create_vertex_array()?;
            self.built.push(Built { program, array, white: Vec::new(), uniforms: Vec::new() });
            let Built { white, uniforms, .. } = self.built.last_mut().expect("it was just put there");
            gl.bind_vertex_array(Some(array));
            for attribute in (0..gl.get_active_attributes(program)).filter_map(|index| gl.get_active_attribute(program, index)) {
                let Some(at) = gl.get_attrib_location(program, &attribute.name) else { continue };
                if attribute.name.ends_with("Coord") || attribute.name == "Position" {
                    gl.enable_vertex_attrib_array(at);
                    gl.vertex_attrib_pointer_f32(at, 2, glow::FLOAT, false, 8, 0);
                } else {
                    white.push(at);
                }
            }
            for uniform in (0..gl.get_active_uniforms(program)).filter_map(|uniform| gl.get_active_uniform(program, uniform)) {
                let Some(place) = gl.get_uniform_location(program, &uniform.name) else { continue };
                let name = uniform.name.rsplit('.').next().unwrap_or_default().trim_end_matches("[0]");
                let Some(given) = given(&preset, index, name) else {
                    log::debug!("pass {index} of the filter has a {name} nobody sets");
                    continue;
                };
                match given {
                    Given::Picture(From::Screen(back)) => self.back = self.back.max(back),
                    Given::Picture(From::Feedback(_)) => self.feeds_back = true,
                    _ => {}
                }
                uniforms.push((place, uniform.utype, given));
            }
            self.by_pixel |= ["texelFetch", "textureSize"].iter().any(|word| pass.stages[0][1].contains(word));
        }
        gl.bind_buffer(glow::ARRAY_BUFFER, None);
        for lookup in &preset.lookups {
            let picture = crate::pack::read_png(&lookup.path, false, 4096).map_err(|error| format!("{}: {error}", lookup.path.display()))?;
            let texture = gl.create_texture()?;
            let size = [picture.width as i32, picture.height as i32];
            self.lookups.push((texture, size));
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            let levels = if lookup.mipmap { picture.levels.len() as i32 } else { 1 };
            gl.tex_storage_2d(glow::TEXTURE_2D, levels, glow::RGBA8, size[0], size[1]);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, size[0], size[1], glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&picture.texels[..(size[0] * size[1] * 4) as usize])));
            if lookup.mipmap {
                gl.generate_mipmap(glow::TEXTURE_2D);
            }
            read_as(gl, lookup.linear, lookup.wrap, lookup.mipmap, self.borders);
        }
        Ok(())
    }

    /// a screen of size over an area of the panel, in clip where it has one.
    /// slot tells the places the screens are drawn in apart.
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn draw(&self, gl: &glow::Context, pictures: &mut Pictures, slot: usize, size: [i32; 2], area: [i32; 4], clip: Option<[i32; 4]>, solid: f32, smooth: bool, panel: Option<glow::Framebuffer>) -> Result<(), String> {
        let top = slot.is_multiple_of(2);
        let screens = &pictures.screens[!top as usize];
        let frames = pictures.frames;
        let [now, before] = &mut pictures.passes[slot];
        if self.feeds_back {
            std::mem::swap(now, before);
        }
        let count = self.built.len();
        for targets in [&mut *now, &mut *before] {
            if targets.len() != count {
                targets.drain(..).flatten().for_each(|target| free(gl, target));
                targets.resize(count, None);
            }
        }
        // each pass's size, the last one's the area's
        let mut sizes = Vec::with_capacity(count);
        for pass in &self.preset.passes {
            let from = sizes.last().copied().unwrap_or(size);
            sizes.push(match pass.scale {
                None => [area[2], area[3]],
                Some(scale) => std::array::from_fn(|side| {
                    let (kind, by) = scale[side];
                    let of = match kind {
                        Scale::Source => from[side] as f32,
                        Scale::Viewport => area[2 + side] as f32,
                        Scale::Absolute => 1.0,
                    };
                    ((of * by).round() as i32).clamp(1, 4096)
                }),
            });
        }
        for (index, (pass, built)) in self.preset.passes.iter().zip(&self.built).enumerate() {
            let last = index + 1 == count;
            if last {
                gl.bind_framebuffer(glow::FRAMEBUFFER, panel);
                gl.viewport(area[0], area[1], area[2], area[3]);
                if let Some([x, y, width, height]) = clip {
                    gl.enable(glow::SCISSOR_TEST);
                    gl.scissor(x, y, width, height);
                }
                display::see_through(gl, solid);
            } else {
                let mipmap = self.preset.passes[index + 1].mipmap;
                for targets in [&mut *now, &mut *before].into_iter().take(1 + self.feeds_back as usize) {
                    if targets[index].is_none_or(|made| (made.size, made.format, made.mipmap) != (sizes[index], pass.format, mipmap)) {
                        targets[index].take().into_iter().for_each(|old| free(gl, old));
                        targets[index] = Some(target(gl, sizes[index], pass.format, mipmap)?);
                    }
                }
                gl.bind_framebuffer(glow::FRAMEBUFFER, now[index].map(|target| target.framebuffer));
                gl.viewport(0, 0, sizes[index][0], sizes[index][1]);
            }
            gl.use_program(Some(built.program));
            gl.bind_vertex_array(Some(built.array));
            built.white.iter().for_each(|&at| gl.vertex_attrib_4_f32(at, 1.0, 1.0, 1.0, 1.0));
            let sized = |from: From| match from {
                From::Screen(_) => size,
                From::Pass(pass) | From::Feedback(pass) => sizes[pass],
                From::Lookup(lookup) => self.lookups[lookup].1,
            };
            let mut unit = 0;
            for (place, kind, given) in &built.uniforms {
                let place = Some(place);
                match *given {
                    Given::Picture(from) => {
                        let found = match from {
                            From::Screen(back) => screens.get(back).or(screens.back()).map(|target| target.texture),
                            From::Pass(pass) => now[pass].map(|target| target.texture),
                            From::Feedback(pass) => before[pass].map(|target| target.texture),
                            From::Lookup(lookup) => Some(self.lookups[lookup].0),
                        };
                        gl.active_texture(glow::TEXTURE0 + unit);
                        gl.bind_sampler(unit, None);
                        gl.bind_texture(glow::TEXTURE_2D, found);
                        // as the pass that reads the picture next says, which
                        // the others go by too
                        let reader = match from {
                            From::Screen(_) => Some(0),
                            From::Pass(pass) | From::Feedback(pass) => Some((pass + 1).min(count - 1)),
                            From::Lookup(_) => None,
                        };
                        if let Some(reader) = reader.map(|reader| &self.preset.passes[reader]) {
                            read_as(gl, reader.linear.unwrap_or(smooth), reader.wrap, reader.mipmap, self.borders);
                        }
                        gl.uniform_1_i32(place, unit as i32);
                        unit += 1;
                    }
                    Given::Size(from) => set_size(gl, place, *kind, sized(from)),
                    Given::OutputSize => set_size(gl, place, *kind, sizes[index]),
                    Given::ViewportSize => set_size(gl, place, *kind, [area[2], area[3]]),
                    // the corners out of 0 to 1, the panel's bottom row first
                    Given::Matrix => {
                        let down = if last { -2.0 } else { 2.0 };
                        gl.uniform_matrix_4_f32_slice(place, false, &[2.0, 0.0, 0.0, 0.0, 0.0, down, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, -down / 2.0, 0.0, 1.0]);
                    }
                    Given::Frame => set_number(gl, place, *kind, if pass.frames > 0 { frames % pass.frames } else { frames } as f32),
                    Given::Forward => set_number(gl, place, *kind, 1.0),
                    Given::Value(value) => set_number(gl, place, *kind, value),
                }
            }
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            if !last && self.preset.passes[index + 1].mipmap {
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, now[index].map(|target| target.texture));
                gl.generate_mipmap(glow::TEXTURE_2D);
            }
        }
        gl.active_texture(glow::TEXTURE0);
        gl.disable(glow::SCISSOR_TEST);
        gl.disable(glow::BLEND);
        Ok(())
    }

    pub(super) unsafe fn free(&self, gl: &glow::Context) {
        for built in &self.built {
            gl.delete_program(built.program);
            gl.delete_vertex_array(built.array);
        }
        self.lookups.iter().for_each(|&(texture, _)| gl.delete_texture(texture));
        gl.delete_buffer(self.buffer);
    }
}

/// a size as its uniform takes it, with one over each after in a vec4.
unsafe fn set_size(gl: &glow::Context, place: Option<&glow::UniformLocation>, kind: u32, [w, h]: [i32; 2]) {
    let (w, h) = (w as f32, h as f32);
    match kind {
        glow::FLOAT_VEC4 => gl.uniform_4_f32(place, w, h, 1.0 / w, 1.0 / h),
        glow::FLOAT_VEC3 => gl.uniform_3_f32(place, w, h, 1.0 / w),
        glow::FLOAT_VEC2 => gl.uniform_2_f32(place, w, h),
        _ => {}
    }
}

unsafe fn set_number(gl: &glow::Context, place: Option<&glow::UniformLocation>, kind: u32, value: f32) {
    match kind {
        glow::FLOAT => gl.uniform_1_f32(place, value),
        glow::INT | glow::BOOL => gl.uniform_1_i32(place, value as i32),
        glow::UNSIGNED_INT => gl.uniform_1_u32(place, value as u32),
        _ => {}
    }
}

impl Panel {
    /// the filter asked for, built when it changed, whether there is one.
    pub(super) unsafe fn prepare_filter(&mut self, gl: &glow::Context, wanted: Option<(String, Arc<Preset>)>) -> bool {
        if self.filter.as_ref().map(|(name, _)| name) != wanted.as_ref().map(|(name, _)| name) {
            if let Some((_, Some(old))) = self.filter.take() {
                old.free(gl);
            }
            let Pictures { screens, passes, frames, turned } = std::mem::take(&mut self.pictures);
            (self.pictures.frames, self.pictures.turned) = (frames, turned);
            screens.into_iter().flatten().chain(passes.into_iter().flatten().flatten().flatten()).for_each(|target| free(gl, target));
            self.filter = wanted.map(|(name, preset)| {
                let built = Filter::new(gl, preset);
                display::set_filter_failed(&name, built.as_ref().err().map(String::as_str));
                (name, built.ok())
            });
        }
        self.pictures.frames = self.pictures.frames.wrapping_add(1);
        matches!(self.filter, Some((_, Some(_))))
    }

    /// where a screen's picture goes for the filter to read, in place of the
    /// oldest it keeps, and the size it goes there in.
    pub(super) unsafe fn screen_for_filter(&mut self, gl: &glow::Context, top: bool, drawn: [i32; 2]) -> Result<(glow::Framebuffer, [i32; 2]), String> {
        let Some((_, Some(filter))) = &self.filter else { return Err("no filter".into()) };
        // as many pixels as drawn, unless the filter counts them
        let size = if filter.by_pixel { screen_size(top) } else { drawn };
        let mipmap = filter.preset.passes[0].mipmap;
        let screens = &mut self.pictures.screens[!top as usize];
        let oldest = if screens.len() > filter.back { screens.pop_back() } else { None };
        let newest = match oldest {
            Some(old) if old.size == size => old,
            old => {
                old.into_iter().for_each(|old| free(gl, old));
                target(gl, size, Format::Plain, mipmap)?
            }
        };
        screens.push_front(newest);
        Ok((newest.framebuffer, size))
    }
}

impl Panel {
    /// the filter over the areas the screen given to it last is shown in.
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn filter_over(&mut self, gl: &glow::Context, top: bool, areas: [Option<[i32; 4]>; 2], height: i32, solid: f32, smooth: bool, framebuffer: Option<glow::Framebuffer>) -> Result<(), String> {
        let Some((_, Some(filter))) = &self.filter else { return Ok(()) };
        for (place, area) in areas.into_iter().enumerate().filter_map(|(place, area)| Some((place, area?))) {
            let (area, clip) = display::cropped(area, top, height);
            let area = [area[0], height - area[1] - area[3], area[2], area[3]];
            filter.draw(gl, &mut self.pictures, place * 2 + !top as usize, screen_size(top), area, clip, solid, smooth, framebuffer)?;
        }
        Ok(())
    }
}

impl Pictures {
    /// the program that draws a screen upright with its top row first.
    pub(super) unsafe fn turned(&mut self, gl: &glow::Context) -> Result<glow::Program, String> {
        if self.turned.is_none() {
            let source = PRESENT_SOURCE.replace("float(area.y + area.w) - gl_FragCoord.y", "gl_FragCoord.y - float(area.y)");
            self.turned = Some(link(gl, PACK_VERTEX_SOURCE, &source)?);
        }
        Ok(self.turned.expect("it was just made"))
    }
}

/// a screen's size on the console.
pub(super) fn screen_size(top: bool) -> [i32; 2] {
    if top { [400, 240] } else { [320, 240] }
}

#[cfg(test)]
mod tests {
    use super::super::Gles;
    use super::*;

    const VIEW: [i32; 2] = [800, 480];

    /// a screen of 4x2 blocks, every color its own.
    fn card() -> Vec<u8> {
        (0..240).flat_map(|y| (0..400).flat_map(move |x| [(x / 100 * 60 + 40) as u8, (y / 120 * 150 + 50) as u8, 90, 255])).collect()
    }

    /// what a filter makes of the card after some frames, top row first.
    pub(super) unsafe fn filtered(gl: &glow::Context, preset: Preset, frames: usize) -> Result<Vec<u8>, String> {
        while gl.get_error() != glow::NO_ERROR {}
        let filter = Filter::new(gl, Arc::new(preset))?;
        let mut pictures = Pictures::default();
        let view = target(gl, VIEW, Format::Plain, false)?;
        let mut pixels = vec![0u8; (VIEW[0] * VIEW[1] * 4) as usize];
        let mut drawn = Ok(());
        for _ in 0..frames {
            let screen = target(gl, [400, 240], Format::Plain, filter.preset.passes[0].mipmap)?;
            gl.bind_texture(glow::TEXTURE_2D, Some(screen.texture));
            gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 400, 240, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&card())));
            pictures.screens[0].push_front(screen);
            if pictures.screens[0].len() > filter.back + 1 {
                pictures.screens[0].pop_back().into_iter().for_each(|old| free(gl, old));
            }
            pictures.frames += 1;
            drawn = drawn.and(filter.draw(gl, &mut pictures, 0, [400, 240], [0, 0, VIEW[0], VIEW[1]], None, 1.0, true, Some(view.framebuffer)));
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(view.framebuffer));
        gl.read_pixels(0, 0, VIEW[0], VIEW[1], glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixels)));
        let error = gl.get_error();
        filter.free(gl);
        pictures.screens.into_iter().flatten().chain(pictures.passes.into_iter().flatten().flatten().flatten()).chain([view]).for_each(|target| free(gl, target));
        drawn?;
        if error != glow::NO_ERROR {
            return Err(format!("GL error {error:#x}"));
        }
        Ok(pixels.chunks(VIEW[0] as usize * 4).rev().flatten().copied().collect())
    }

    #[test]
    fn passes_keep_the_picture_the_right_way_up() {
        let Ok(gles) = Gles::new() else { return };
        let gl = gles.gl;
        let dir = std::env::temp_dir().join(format!("pn-filter-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stage = "layout(push_constant) uniform Push { vec4 SourceSize; vec4 OutputSize; float GAIN; } params;\nlayout(std140, set = 0, binding = 0) uniform UBO { mat4 MVP; } global;\n#pragma parameter GAIN \"Gain\" 1.0 0.0 2.0 0.1\n#pragma stage vertex\nlayout(location = 0) in vec4 Position;\nlayout(location = 1) in vec2 TexCoord;\nlayout(location = 0) out vec2 at;\nvoid main() { gl_Position = global.MVP * Position; at = TexCoord; }\n#pragma stage fragment\nlayout(location = 0) in vec2 at;\nlayout(location = 0) out vec4 color;\nlayout(set = 0, binding = 2) uniform sampler2D Source;\n";
        std::fs::write(dir.join("a.slang"), format!("#version 450\n{stage}void main() {{ color = vec4(texture(Source, at).rgb * params.GAIN, 1.0); }}\n")).unwrap();
        std::fs::write(dir.join("b.slang"), format!("#version 450\n{stage}layout(set = 0, binding = 3) uniform sampler2D Original;\nlayout(set = 0, binding = 4) uniform sampler2D FIRST;\nlayout(set = 0, binding = 5) uniform sampler2D FIRSTFeedback;\nvoid main() {{ color = at.x < 0.25 ? texture(Source, at) : at.x < 0.5 ? texture(Original, at) : at.x < 0.75 ? texture(FIRST, at) * 2.0 : texture(FIRSTFeedback, at); }}\n")).unwrap();
        std::fs::write(dir.join("two.slangp"), "shaders = 2\nshader0 = a.slang\nalias0 = FIRST\nscale0 = 2.0\nshader1 = b.slang\nGAIN = 0.5\n").unwrap();
        let preset = Preset::load(&dir.join("two.slangp")).unwrap();
        let pixels = gles.worker.run(move || unsafe { filtered(&gl, preset, 2) }).unwrap();
        let at = |x: usize, y: usize| pixels[(y * VIEW[0] as usize + x) * 4..][..3].iter().map(|&value| value as i32).collect::<Vec<_>>();
        let close = |got: Vec<i32>, want: [i32; 3]| assert!(got.iter().zip(want).all(|(got, want)| (got - want).abs() <= 2), "{got:?} for {want:?}");
        for (row, green) in [(100, 50), (380, 200)] {
            close(at(100, row), [20, green / 2, 45]);
            close(at(300, row), [100, green, 90]);
            close(at(500, row), [160, green, 90]);
            close(at(700, row), [110, green / 2, 45]);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
