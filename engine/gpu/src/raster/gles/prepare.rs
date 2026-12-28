//! the programs a start prepares before the game runs: those the game
//! built on earlier runs, the kit's vertex list and its precache list, this
//! last one handed out a little each frame for the start's screen.

use super::*;

/// the precache list a start hands out: the vertex list's shaders by
/// file:entry, as read, translated and as stages, the lines left, and where
/// to note it built.
pub(super) struct Precache {
    dir: std::path::PathBuf,
    listed: HashMap<String, Vec<String>>,
    /// the programs the list has with on/off uniforms, by file:entry and
    /// output map.
    folded: std::collections::HashSet<String>,
    units: HashMap<String, Option<ShaderUnit>>,
    stages: HashMap<String, Option<u64>>,
    lines: std::collections::VecDeque<String>,
    stamp: Option<std::path::PathBuf>,
    count: usize,
    started: std::time::Instant,
}

impl Precache {
    /// the list's lines, the vertex list's shaders by file:entry and the
    /// programs the list has with on/off uniforms.
    fn new(dir: std::path::PathBuf, text: &str, vertices: &str, stamp: Option<std::path::PathBuf>) -> Precache {
        let listed: HashMap<String, Vec<String>> = vertices
            .lines()
            .skip(1)
            .filter_map(|line| {
                let fields: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
                Some((format!("{}:{}", fields.first()?, fields.get(1)?), fields))
            })
            .collect();
        let mut lines: std::collections::VecDeque<String> = text.lines().skip(1).map(str::to_owned).collect();
        // with split shaders the vertex stages first, so that a draw waits for
        // no more than its own fragment stage
        if separable() {
            let mut seen = std::collections::HashSet::new();
            let mut stages: Vec<&str> = text.lines().skip(1).filter_map(|line| line.split_whitespace().next()).filter(|&at| at != "0" && seen.insert(at)).collect();
            let named: std::collections::HashSet<String> = stages.iter().map(|at| at.split(':').take(2).collect::<Vec<_>>().join(":")).collect();
            let mut unnamed: Vec<&str> = listed.keys().filter(|at| !named.contains(*at)).map(String::as_str).collect();
            unnamed.sort_unstable();
            stages.extend(unnamed);
            let halves: Vec<String> = stages.into_iter().map(|at| format!("={at}")).collect();
            halves.into_iter().rev().for_each(|line| lines.push_front(line));
        }
        let folded = lines.iter().filter_map(|line| switched(line.split_whitespace().next()?)).filter(|(_, switches)| switches.is_some()).map(|(program, _)| program.to_owned()).collect();
        Precache { dir, listed, folded, units: HashMap::new(), stages: HashMap::new(), lines, stamp, count: 0, started: std::time::Instant::now() }
    }
}

/// a vertex program as the manifest and precache list name it, and the
/// on/off uniforms it was built with, last, none for one built whole.
fn switched(field: &str) -> Option<(&str, Option<u16>)> {
    match field.rsplit_once(":s") {
        Some((field, switches)) => Some((field, Some(u16::from_str_radix(switches, 16).ok()?))),
        None => Some((field, None)),
    }
}

/// a setup as the manifest keeps it, flags and the registers its program
/// comes from: the program's fragment constants, whether it writes depth
/// and its lighting's shape, None for lighting that is off.
fn setup<'a>(mut fields: impl Iterator<Item = &'a str>) -> Option<([u32; FRAGMENT_CONSTANTS], bool, Vec<u32>)> {
    let flags = u32::from_str_radix(fields.next()?, 16).ok()?;
    let mut r = [0u32; 0x300];
    let mut saved_l26: Option<u32> = None;
    let mut saved_allin: Option<[u32; 5]> = None;
    for (register, value) in fields.filter_map(|field| field.split_once('=')) {
        if register == "l26" {
            saved_l26 = u32::from_str_radix(value, 16).ok();
        } else if register == "allin" {
            let mut words = value.split(':').map(|p| u32::from_str_radix(p, 16).ok());
            let tail = [words.next()??, words.next()??, words.next()??, words.next()??, words.next()??];
            if words.next().is_some() {
                return None;
            }
            saved_allin = Some(tail);
        } else if let (Ok(register @ 0..0x300), Ok(value)) = (usize::from_str_radix(register, 16), u32::from_str_radix(value, 16)) {
            r[register] = value;
        }
    }
    let mut packed = Vec::new();
    if flags & 1 << 17 != 0 {
        crate::lighting::Lighting::read(&r)?.pack(&mut packed);
    }
    let (writes_depth, sources) = (flags & 1 << 16 != 0, std::array::from_fn(|unit| flags & 1 << (8 + unit) != 0));
    // one with an alpha apart noted where the GPU sampled ETC1A4 itself, no
    // draw's where it doesn't
    let apart = if crate::raster::SAMPLES_ETC1A4.load(std::sync::atomic::Ordering::Relaxed) { flags >> 4 & 7 } else { 0 };
    let (mut constants, mut lighting) = fragment_constants(&r, flags & 7, apart, sources, flags >> 12 & 3, writes_depth, (flags & 1 << 17 != 0).then_some(&packed[..]));
    if let Some(tail) = saved_allin {
        if !lighting.is_empty() {
            lighting.extend_from_slice(&tail);
        }
    }
    if constants[26] != 0 && !lighting.is_empty() {
        if let Some(l26) = saved_l26 {
            constants[26] = l26;
        } else {
            let sec_mask = super::sources::combiner_secondary_mask(&constants) & 7;
            let mut bits = 6 | 8;
            if (sec_mask & 2) == 0 {
                bits |= 16;
            }
            if (sec_mask & 1) != 0 {
                bits |= 32;
            }
            constants[26] |= bits;
        }
    }
    Some((constants, writes_depth, lighting))
}

impl Gles {
    pub(super) fn preload(&mut self) {
        let Some(path) = manifest_path() else { return };
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        if text.lines().next() != Some(MANIFEST_HEADER) {
            log::info!("{} is from another version, starting it over", path.display());
            let _ = std::fs::remove_file(&path);
            let _ = pipelines_path().map(std::fs::remove_file);
            let _ = vertex_path(&path, 0).parent().map(std::fs::remove_dir_all);
            return;
        }
        let started = std::time::Instant::now();
        self.preloading = true;
        // the compiler threads take the list, the GL thread left free for
        // the frontend to show them building, which it waits on before the
        // game starts
        let queue = self.compiler.is_some();
        let (mut translating, mut programs) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
        let mut units: HashMap<u64, Option<ShaderUnit>> = HashMap::new();
        let mut count = 0;
        // a program built again after it was let go was written in again by
        // earlier versions: the list is kept with each program once
        let (mut kept, mut repeated, mut capped) = (vec![MANIFEST_HEADER], 0, false);
        // the pipelines an earlier run made through Vulkan, by their program's line
        let pipelines = if vulkan() { pipelines_path().and_then(|path| std::fs::read_to_string(path).ok()).filter(|text| text.lines().next() == Some(PIPELINES_HEADER)) } else { None };
        let mut by_line: HashMap<u64, Vec<&str>> = HashMap::new();
        for pipeline in pipelines.iter().flat_map(|text| text.lines().skip(1)) {
            if let Some(name) = pipeline.split_once('\t').and_then(|(_, name)| u64::from_str_radix(name, 16).ok()) {
                by_line.entry(name).or_default().push(pipeline);
            }
        }
        let mut waiting = Vec::new();
        for line in text.lines().skip(1) {
            // past the driver's cap the rest build as they're drawn, or on a
            // Panfrost short of memory now, saved and let go of
            let prepared = self.programs.len() + self.compiler.as_ref().map_or(0, |compiler| compiler.pending.len());
            if !capped && self.program_cap != 0 && prepared >= self.program_cap * 4 / 5 {
                capped = true;
                self.precaching = queue && programs::low_ram();
                log::info!("{prepared} programs prepared, the most this driver keeps, the rest {}", if self.precaching { "only saved" } else { "build as they're drawn" });
            }
            kept.push(line);
            let mut fields = line.split_whitespace();
            let vertex = match fields.next() {
                Some("0") => 0,
                Some(field) => {
                    let Some((field, switches)) = switched(field) else { continue };
                    let Ok(parts) = field.split(':').map(|part| u64::from_str_radix(part, 16)).collect::<Result<Vec<u64>, _>>() else { continue };
                    let Some((&[fingerprint, entry], rest)) = parts.split_first_chunk::<2>() else { continue };
                    // the key of the binary the title uploaded may follow, for the kit
                    let Some(semantics) = rest.get(..SEMANTICS).filter(|_| rest.len() <= SEMANTICS + 1) else { continue };
                    let Ok(semantics) = <[u32; SEMANTICS]>::try_from(semantics.iter().map(|&value| value as u32).collect::<Vec<u32>>()) else { continue };
                    let unit = units.entry(fingerprint).or_insert_with(|| {
                        let bytes = std::fs::read(vertex_path(&path, fingerprint)).ok().filter(|bytes| bytes.len() == (PROGRAM_SIZE + DESCRIPTOR_SIZE) * 4)?;
                        let mut unit = ShaderUnit::new();
                        for (word, chunk) in unit.program.iter_mut().chain(unit.descriptors.iter_mut()).zip(bytes.as_chunks::<4>().0) {
                            *word = u32::from_le_bytes(*chunk);
                        }
                        unit.prepare();
                        Some(unit)
                    });
                    let Some(unit) = unit else { continue };
                    unit.entry_point = entry as u32;
                    let began = std::time::Instant::now();
                    let stage = self.listed_vertex_stage(unit, semantics, switches);
                    translating += began.elapsed();
                    let Ok(hash) = stage else { continue };
                    hash
                }
                None => continue,
            };
            let Some((mut constants, writes_depth, mut lighting)) = setup(fields) else { continue };
            if !self.noted.insert((constants, writes_depth, lighting.clone(), vertex)) {
                kept.pop();
                repeated += 1;
                continue;
            }
            if capped && !self.precaching {
                continue;
            }
            // generic, the draws take the generic program with their vertex
            // program, not the one their setup would have
            if self.generic {
                constants = generic_constants(&constants);
                lighting.clear();
            }
            let began = std::time::Instant::now();
            match self.program(&constants, writes_depth, &lighting, vertex, !queue, None) {
                Ok(_) => count += 1,
                Err(error) => log::warn!("could not prepare a shader from {}, {error}", path.display()),
            }
            programs += began.elapsed();
            if vulkan() {
                let (key, name) = ((constants, writes_depth, lighting, vertex), fnv(&[line]));
                // one only ever drawn with through OpenGL has none yet
                match by_line.remove(&name) {
                    Some(made) => waiting.extend(made.into_iter().map(|pipeline| (key.clone(), Some(pipeline.to_owned())))),
                    None => waiting.push((key.clone(), None)),
                }
                self.lines.insert(key, name);
            }
        }
        #[cfg(feature = "vulkan")]
        if let Some(text) = &pipelines {
            self.worker.run_keeping(|| vk(|vk| vk.kept_before(text.lines().skip(1))));
        }
        #[cfg(feature = "vulkan")]
        if !waiting.is_empty() {
            PIPELINES_LEFT.store(waiting.len(), std::sync::atomic::Ordering::Relaxed);
            self.kept_pipelines = Some((waiting, 0, std::time::Instant::now()));
        }
        (self.preloading, self.precaching) = (false, false);
        if repeated > 0 {
            let fresh = path.with_extension("txt.new");
            let written = std::fs::write(&fresh, kept.iter().map(|line| format!("{line}\n")).collect::<String>()).and_then(|()| std::fs::rename(&fresh, &path));
            match written {
                Ok(()) => log::info!("{repeated} shaders listed twice in {} left out", path.display()),
                Err(error) => log::warn!("could not leave out the {repeated} shaders listed twice in {}, {error}", path.display()),
            }
        }
        log::info!(
            "{count} shaders from {} to prepare, handed out in {:.1} s: {:.1} s translating vertex programs, {:.1} s handing out programs",
            path.display(),
            started.elapsed().as_secs_f64(),
            translating.as_secs_f64(),
            programs.as_secs_f64(),
        );
    }

    /// generic, the vertex shaders the kit found in the game's files, each
    /// with every generic program, the list ZAKURO_VERTEX_LIST names
    /// (3dsrecomp shaders writes it), so that nothing is built in game.
    pub(super) fn preload_vertex_list(&mut self) {
        let Some(list) = std::env::var_os("ZAKURO_VERTEX_LIST").map(std::path::PathBuf::from).filter(|_| self.generic) else { return };
        let Ok(text) = std::fs::read_to_string(&list) else { return };
        if text.lines().next() != Some("pocket-native vertex 1") {
            return;
        }
        let started = std::time::Instant::now();
        let dir = list.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
        let queue = self.compiler.is_some();
        let mut units: HashMap<String, Option<ShaderUnit>> = HashMap::new();
        let (mut shaders, mut count) = (0, 0);
        self.preloading = true;
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let Some((vertex, lit)) = self.listed_vertex(&dir, &mut units, &fields, None, false) else { continue };
            shaders += 1;
            for writes_depth in [false, true] {
                for unbordered in [0, 0x400] {
                    for lighting in if lit { &[0, 1][..] } else { &[0][..] } {
                        let lighting = *lighting;
                        let mut constants = [0u32; FRAGMENT_CONSTANTS];
                        constants[25] = unbordered;
                        constants[26] = lighting;
                        constants[28] = if writes_depth { WRITES_DEPTH } else { 0 };
                        if self.program(&generic_constants(&constants), writes_depth, &[], vertex, !queue, None).is_ok() {
                            count += 1;
                        }
                    }
                }
            }
        }
        self.preloading = false;
        log::info!("{count} generic programs for {shaders} vertex shaders from {} to prepare, handed out in {:.1} s", list.display(), started.elapsed().as_secs_f64());
    }

    /// the shaders the kit worked out from the game's files: each line one of
    /// the vertex list's shaders, file:entry, and a setup as the manifest keeps
    /// them.
    pub(super) fn preload_precache(&mut self) {
        let prewarm = std::env::var_os("ZAKURO_SHADER_MANIFEST").is_some();
        let Some(list) = std::env::var_os("ZAKURO_VERTEX_LIST").map(std::path::PathBuf::from).filter(|_| prewarm && !self.generic) else { return };
        let dir = list.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
        let Ok(vertices) = std::fs::read_to_string(&list) else { return };
        // a game built without the list still has its vertex programs, and
        // the engine's lists. an empty one is a kit told to list nothing
        let listed = std::fs::read_to_string(dir.join("precache.txt")).ok();
        let own = listed.as_ref().is_none_or(|text| text.lines().nth(1).is_some()).then(lists::own);
        let text = listed.unwrap_or_else(|| "pocket-native precache 1\n".to_owned());
        if text.lines().next() != Some("pocket-native precache 1") || vertices.lines().next() != Some("pocket-native vertex 1") {
            return;
        }
        // built at an earlier start and still saved. only by this version, with
        // these settings and, through Vulkan, this driver
        #[cfg(feature = "vulkan")]
        let driver = if vulkan() { self.worker.run_keeping(|| vk(|vk| vk.shaders_for())) } else { String::new() };
        #[cfg(not(feature = "vulkan"))]
        let driver = "";
        let [half, plain] = [crate::speedup::HALF, crate::speedup::PLAIN_MATH].map(crate::fast_with);
        let stamp = program_cache_path(&format!("{} {} {half} {plain} {} {driver}", self.name, env!("CARGO_PKG_VERSION"), separable()), [source_hash(&["precache"]), source_hash(&[&text, own.as_deref().unwrap_or_default()])]).map(|path| path.with_extension("precached"));
        // beside what it says is saved
        #[cfg(feature = "vulkan")]
        let stamp = if vulkan() { stamp.and_then(|path| Some(vk::spirv_dir()?.join(path.file_name()?))) } else { stamp };
        let built = stamp.as_deref().is_some_and(packed::still_holds);
        // what the engine's lists know since the game was recompiled
        let text = match own {
            Some(own) if !(built && switches_kept()) => {
                let started = std::time::Instant::now();
                let newest = lists::newest(&text, &own, &dir);
                log::info!("{} lines of the precache list, {} with the engine's own lists, in {:.0} ms", text.lines().count(), newest.lines().count(), started.elapsed().as_secs_f64() * 1e3);
                newest
            }
            _ => text,
        };
        if text.lines().nth(1).is_none() && !separable() {
            return;
        }
        let mut precache = Precache::new(dir, &text, &vertices, stamp);
        if built {
            log::info!("the precache list was built at an earlier start, its shaders load as the game needs them");
            // the programs it has whole known, or its draws would build
            // theirs for the on/off uniforms they have, past the saved ones
            if !switches_kept() {
                let started = std::time::Instant::now();
                let whole: std::collections::BTreeSet<String> = precache.lines.iter().filter_map(|line| line.split_whitespace().next()).filter(|&at| at != "0" && !at.starts_with('=') && switched(at).is_some_and(|(_, switches)| switches.is_none())).map(str::to_owned).collect();
                let known = whole.iter().filter(|at| self.precache_stage(&mut precache, at, false).is_some()).count();
                log::info!("{known} vertex programs it has whole read in {:.0} ms", started.elapsed().as_secs_f64() * 1e3);
            }
            if !separable() {
                return;
            }
            // but for the vertex stages
            precache.lines.retain(|line| line.starts_with('='));
        }
        PRECACHE_LEFT.store(precache.lines.len(), std::sync::atomic::Ordering::Relaxed);
        self.precache = Some(precache);
    }

    /// makes the pipelines an earlier run kept for a while, each once its
    /// program is translated, so the game's first draws with them don't
    /// wait on the driver. a skip, or the game drawing, leaves the rest for
    /// its draws.
    #[cfg(feature = "vulkan")]
    pub(super) fn make_kept_pipelines(&mut self, budget: std::time::Duration) {
        let Some((mut waiting, mut made, started)) = self.kept_pipelines.take() else { return };
        if SKIP.load(std::sync::atomic::Ordering::Relaxed) || self.pictures > 0 {
            log::info!("{made} pipelines made before the game, {} left for its draws", waiting.len());
            // the precache list's shaders the driver didn't get, the next start's
            if waiting.iter().any(|(_, pipeline)| pipeline.is_none()) {
                self.precache_stamp = None;
            }
            PIPELINES_LEFT.store(0, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        let began = std::time::Instant::now();
        self.take_compiled(false);
        self.preloading = true;
        let warm = |this: &mut Self, warming: &mut Vec<(ProgramKey, glow::Program)>| {
            let warming = std::mem::take(warming);
            if warming.is_empty() {
                return 0;
            }
            let programs: Vec<glow::Program> = warming.iter().map(|&(_, program)| program).collect();
            let made = this.worker.run_keeping(|| vk(|vk| vk.warm(&programs))).unwrap_or_else(|error| {
                log::warn!("could not make pipelines before the game, {error}");
                0
            });
            // gone till the game draws with one, built then from its saved SPIR-V
            for (key, program) in warming {
                this.programs.remove(&key);
                this.program_used.remove(&program);
                let fingerprint = this.fingerprints.1.remove(&program);
                if let Some(path) = fingerprint.filter(|_| made == programs.len()).and_then(vk::warmed_path) {
                    packed::write(&path, b"1");
                }
                this.spirv_ready.insert(key);
            }
            this.fragment = None;
            this.stamped = None;
            made
        };
        let mut warming = Vec::new();
        let mut at = 0;
        while at < waiting.len() && began.elapsed() < budget {
            if self.compiler.as_ref().is_some_and(|compiler| compiler.pending.contains(&waiting[at].0)) {
                at += 1;
                continue;
            }
            let (key, pipeline) = waiting.swap_remove(at);
            let program = match self.program(&key.0, key.1, &key.2, key.3, true, None) {
                Ok(Some(program)) => program,
                _ => continue,
            };
            let Some(pipeline) = pipeline else {
                warming.push((key, program));
                if warming.len() >= 2 * vk::warmers() {
                    made += warm(self, &mut warming);
                }
                continue;
            };
            match self.worker.run_keeping(|| vk(|vk| vk.make_kept(program, &pipeline))) {
                Ok(()) => made += 1,
                Err(error) => log::warn!("could not make a pipeline before the game, {error}"),
            }
        }
        made += warm(self, &mut warming);
        self.preloading = false;
        PIPELINES_LEFT.store(waiting.len(), std::sync::atomic::Ordering::Relaxed);
        if waiting.is_empty() {
            log::info!("{made} pipelines made before the game in {:.1} s", started.elapsed().as_secs_f64());
            // the compile threads' memory, freed, back to the system
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            // SAFETY: only lets go of free pages, from any thread
            unsafe {
                libc::malloc_trim(0);
            }
            return;
        }
        self.kept_pipelines = Some((waiting, made, started));
    }

    /// hands out the precache list's lines for a while, each one of the
    /// vertex list's shaders, file:entry, and a setup as the manifest keeps
    /// them. what it missed, or a skip left, is built as the game needs it.
    pub(super) fn precache_some(&mut self, budget: std::time::Duration) {
        let Some(mut precache) = self.precache.take() else { return };
        if SKIP.load(std::sync::atomic::Ordering::Relaxed) {
            log::info!("precaching skipped with {} of the list's shaders not handed out", precache.lines.len());
            PRECACHE_LEFT.store(0, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        let began = std::time::Instant::now();
        let queue = self.compiler.is_some();
        (self.preloading, self.precaching) = (true, true);
        while began.elapsed() < budget {
            let Some(line) = precache.lines.pop_front() else { break };
            PRECACHE_LEFT.store(precache.lines.len(), std::sync::atomic::Ordering::Relaxed);
            if let Some(at) = line.strip_prefix('=') {
                self.prepare_vertex(&mut precache, at, queue);
                continue;
            }
            let mut fields = line.split_whitespace();
            let Some(at) = fields.next() else { continue };
            let stage = match precache.stages.get(at) {
                _ if at == "0" => Some(0),
                Some(&stage) => stage,
                None => {
                    let stage = self.precache_stage(&mut precache, at, false);
                    precache.stages.insert(at.to_owned(), stage);
                    stage
                }
            };
            let rest = fields.clone().collect::<Vec<_>>().join(" ");
            // a line that builds nothing new comes off what the start shows
            let fewer = || _ = PREPARING.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
            let (Some(vertex), Some((constants, writes_depth, lighting))) = (stage, setup(fields)) else {
                fewer();
                continue;
            };
            // the manifest's own, or an earlier line's
            let key = (constants, writes_depth, lighting, vertex);
            if self.programs.contains_key(&key) || self.precached.contains_key(&key) || self.compiler.as_ref().is_some_and(|compiler| compiler.pending.contains(&key)) {
                fewer();
                continue;
            }
            match self.program(&key.0, key.1, &key.2, key.3, !queue, None) {
                Ok(_) => {
                    precache.count += 1;
                    // through Vulkan the driver builds its shaders with a pipeline
                    #[cfg(feature = "vulkan")]
                    if vulkan() {
                        PREPARING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        PIPELINES_LEFT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        self.kept_pipelines.get_or_insert_with(|| (Vec::new(), 0, std::time::Instant::now())).0.push((key.clone(), None));
                    }
                    self.precached.insert(key, rest);
                }
                // the driver built it for a list before this one
                Err(error) if error == SAVED => {
                    precache.count += 1;
                    fewer();
                    self.precached.insert(key, rest);
                }
                Err(error) => log::warn!("could not prepare a shader from {}, {error}", precache.dir.join("precache.txt").display()),
            }
        }
        (self.preloading, self.precaching) = (false, false);
        if !precache.lines.is_empty() {
            self.precache = Some(precache);
            return;
        }
        log::info!("{} precached shaders from {} handed out in {:.1} s", precache.count, precache.dir.join("precache.txt").display(), precache.started.elapsed().as_secs_f64());
        if queue {
            self.precache_stamp = precache.stamp;
        } else if let Some(path) = precache.stamp {
            let _ = packed::note_held(&path, &std::mem::take(&mut self.precache_saved));
        }
    }

    /// with split shaders, a listed vertex program's stage with the generic
    /// fragment stage, and the program whole, for a draw to show whatever is
    /// new about it.
    fn prepare_vertex(&mut self, precache: &mut Precache, at: &str, queue: bool) {
        let own = switched(at).is_some_and(|(_, switches)| switches.is_some()).then(|| self.precache_stage(precache, at, false)).flatten();
        let whole = switched(at).and_then(|(at, _)| self.precache_stage(precache, at, true));
        // a handheld short of memory has them saved, not kept
        let precaching = std::mem::replace(&mut self.precaching, programs::low_ram());
        for vertex in [own, whole.filter(|_| whole != own)].into_iter().flatten() {
            if let Err(error) = self.program(&generic_constants(&[0; FRAGMENT_CONSTANTS]), false, &[], vertex, !queue, None) {
                log::warn!("could not prepare a vertex shader from {}, {error}", precache.dir.join("vertex.txt").display());
            }
        }
        self.precaching = precaching;
    }

    /// a precache line's vertex program, built with the on/off uniforms the
    /// line has, else whole, or whole beside those.
    fn precache_stage(&mut self, precache: &mut Precache, at: &str, beside: bool) -> Option<u64> {
        let (at, switches) = switched(at)?;
        // built whole, every draw of it would be too: a whole line of one the
        // list has with them, a model's or an older list's, is left out
        if switches.is_none() && !beside && !switches_kept() && precache.folded.contains(at) {
            return None;
        }
        // a program the kit read from the game's words, with the output map
        // the run that found it saw
        let parts: Vec<&str> = at.split(':').collect();
        let stage = if let [file, entry, semantics @ ..] = &parts[..] {
            let semantics: Option<Vec<u32>> = semantics.iter().map(|value| u32::from_str_radix(value, 16).ok()).collect();
            match (u32::from_str_radix(entry, 16), semantics.and_then(|semantics| <[u32; SEMANTICS]>::try_from(semantics).ok())) {
                (Ok(entry), Some(semantics)) => Self::listed_unit(&precache.dir, &mut precache.units, file).and_then(|unit| {
                    unit.entry_point = entry;
                    if beside { self.whole_stage(unit, semantics) } else { self.listed_vertex_stage(unit, semantics, switches).ok() }
                }),
                _ => None,
            }
        } else {
            None
        };
        stage.or_else(|| {
            let found = precache.listed.get(at).map(|fields| fields.iter().map(String::as_str).collect::<Vec<&str>>());
            found.and_then(|fields| self.listed_vertex(&precache.dir, &mut precache.units, &fields, switches, beside)).map(|(vertex, _)| vertex)
        })
    }

    /// a program of the kit's vertex list by its file, read once.
    fn listed_unit<'a>(dir: &std::path::Path, units: &'a mut HashMap<String, Option<ShaderUnit>>, file: &str) -> Option<&'a mut ShaderUnit> {
        units
            .entry(file.to_owned())
            .or_insert_with(|| {
                let bytes = std::fs::read(dir.join(format!("{file}.pica"))).ok().filter(|bytes| bytes.len() == (PROGRAM_SIZE + DESCRIPTOR_SIZE) * 4)?;
                let mut unit = ShaderUnit::new();
                for (word, chunk) in unit.program.iter_mut().chain(unit.descriptors.iter_mut()).zip(bytes.as_chunks::<4>().0) {
                    *word = u32::from_le_bytes(*chunk);
                }
                unit.prepare();
                Some(unit)
            })
            .as_mut()
    }

    /// a shader of the kit's vertex list, its file, entry, output mask, total
    /// and map, and whether it hands out the surface's orientation, which lit
    /// draws need.
    fn listed_vertex(&mut self, dir: &std::path::Path, units: &mut HashMap<String, Option<ShaderUnit>>, fields: &[&str], switches: Option<u16>, beside: bool) -> Option<(u64, bool)> {
        let [file, entry, mask, total, map @ ..] = fields else { return None };
        let hex = |field: &str| u32::from_str_radix(field, 16).ok();
        let (Some(entry), Some(mask), Ok(total)) = (hex(entry), hex(mask), total.parse::<u32>()) else { return None };
        if map.len() != 7 {
            return None;
        }
        let unit = Self::listed_unit(dir, units, file)?;
        unit.entry_point = entry;
        let mut registers = [0u32; 0x300];
        registers[crate::registers::REG_SHADER_OUTPUT_TOTAL] = total;
        registers[crate::registers::REG_VS_OUTPUT_MASK] = mask;
        for (register, word) in map.iter().enumerate() {
            registers[crate::registers::REG_SHADER_OUTPUT_MAP + register] = hex(word).unwrap_or(0x1F1F_1F1F);
        }
        let semantics = crate::raster::output_semantics(&registers);
        let vertex = if beside { self.whole_stage(unit, semantics)? } else { self.listed_vertex_stage(unit, semantics, switches).ok()? };
        let lit = map.iter().filter_map(|word| hex(word)).any(|word| word.to_le_bytes().iter().any(|&semantic| (4..=7).contains(&(semantic & 0x1F))));
        Some((vertex, lit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_preserves_lighting_and_reconstructs_legacy_keys() {
        let (legacy, _, shape) = setup("20000 8f=1".split_whitespace()).unwrap();
        let (saved, _, key) = setup("20000 8f=1 l26=4f allin=1:2:3:4:ab".split_whitespace()).unwrap();
        assert_eq!(saved[26], 0x4f);
        assert_eq!(legacy[26] & 15, 15);
        assert_eq!(&key[..shape.len()], &shape);
        assert_eq!(&key[shape.len()..], &[1, 2, 3, 4, 0xab]);
        assert!(setup("20000 8f=1 allin=1:2:x:3:4:5".split_whitespace()).is_none());
    }

    #[test]
    fn a_vertex_program_s_switches_come_last() {
        assert_eq!(switched("3:1c:s5"), Some(("3:1c", Some(5))));
        assert_eq!(switched("3:1c:0:1:s1f"), Some(("3:1c:0:1", Some(0x1F))));
        assert_eq!(switched("3:1c"), Some(("3:1c", None)));
        assert_eq!(switched("3:1c:sz"), None);
    }

    /// what the precache builds the draws take: a program the list has with
    /// sets of on/off uniforms is built with those, its whole lines left
    /// out, and drawn with them and its own, eight in all, then whole; one
    /// it has only whole is built and drawn whole.
    #[test]
    fn the_precache_builds_the_vertex_programs_draws_take() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        let dir = std::env::temp_dir().join(format!("pn-precache-switches-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // four ifs on switches 0-3, each moving another input to o0, 1 from
        // inputs of its own, and a word past the end that tells the three
        // files apart
        let units: Vec<ShaderUnit> = (0..3)
            .map(|n| {
                let mut unit = ShaderUnit::new();
                for k in 0..4u32 {
                    let at = 3 * k as usize;
                    unit.program[at] = 0x27 << 26 | k << 22 | (at as u32 + 2) << 10 | 1;
                    unit.program[at + 1] = 0x13 << 26 | k << 12;
                    unit.program[at + 2] = 0x13 << 26 | (k + 4 + 4 * (n == 1) as u32) << 12;
                }
                unit.program[12] = 0x22 << 26;
                unit.program[13 + n] = 0x21 << 26;
                unit.descriptors[0] = 0xF | 0x1B << 5;
                let bytes: Vec<u8> = unit.program.iter().chain(unit.descriptors.iter()).flat_map(|word| word.to_le_bytes()).collect();
                std::fs::write(dir.join(format!("{n}.pica")), bytes).unwrap();
                unit.prepare();
                unit
            })
            .collect();
        let map = ["3020100"].into_iter().chain(["1f1f1f1f"; 6]).collect::<Vec<_>>().join(" ");
        let vertices = (0..3).map(|n| format!("{n} 0 1 1 {map}\n")).collect::<String>();
        let mut registers = [0u32; 0x300];
        registers[crate::registers::REG_SHADER_OUTPUT_TOTAL] = 1;
        registers[crate::registers::REG_VS_OUTPUT_MASK] = 1;
        registers[crate::registers::REG_SHADER_OUTPUT_MAP] = 0x0302_0100;
        for register in 1..7 {
            registers[crate::registers::REG_SHADER_OUTPUT_MAP + register] = 0x1F1F_1F1F;
        }
        let semantics = crate::raster::output_semantics(&registers);
        // 0 with two sets and whole, 1 whole only, 2 with eight sets and whole
        let mut text = "pocket-native precache 1\n0:0 0\n0:0:s1 0\n0:0:s2 0\n1:0 0\n2:0 0\n".to_owned();
        text.extend((0..8).map(|set| format!("2:0:s{set:x} 0\n")));
        gles.precache = Some(Precache::new(dir.clone(), &text, &format!("pocket-native vertex 1\n{vertices}"), None));
        gles.precache_some(std::time::Duration::from_secs(600));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(gles.precache.is_none());
        let program = |n: usize| (units[n].fingerprint(), 0, semantics);
        assert!(!gles.translated.contains_key(&(program(0), None)));
        assert!(gles.translated.contains_key(&(program(1), None)));
        assert!(!gles.translated.contains_key(&(program(2), None)));
        let listed = [1, 2].map(|set| gles.translated[&(program(0), Some(set))].expect("translated"));
        let drawn = |gles: &mut Gles, n: usize, bools: u16| {
            let mut unit = units[n].clone();
            unit.bool_uniforms = bools;
            gles.drawn_vertex_stage(&unit, semantics).expect("translated")
        };
        assert_eq!([1, 2].map(|bools| drawn(&mut gles, 0, bools)), listed);
        // six sets more, then whole
        let folded: std::collections::HashSet<u64> = (0..8).map(|bools| drawn(&mut gles, 0, bools)).collect();
        assert_eq!(folded.len(), 8);
        let whole = gles.vertex_stage(&units[0], semantics, None).expect("translated");
        assert!((8..16).all(|bools| drawn(&mut gles, 0, bools) == whole));
        let whole = gles.translated[&(program(1), None)].expect("translated");
        assert!((0..4).all(|bools| drawn(&mut gles, 1, bools) == whole));
        // 1 with more the title left past its end, its whole one all the same
        let more = |at: usize, bools: u16| {
            let mut unit = ShaderUnit::new();
            unit.program = units[1].program.clone();
            unit.descriptors = units[1].descriptors.clone();
            unit.program[at] = 0x21 << 26;
            unit.bool_uniforms = bools;
            unit.prepare();
            unit
        };
        assert_ne!(more(20, 0).fingerprint(), units[1].fingerprint());
        assert!((0..4).all(|bools| gles.drawn_vertex_stage(&more(20, bools), semantics) == Ok(whole)));
        // and once every shader of the list is drawn with
        gles.precached.clear();
        assert_eq!(gles.drawn_vertex_stage(&more(21, 1), semantics), Ok(whole));
        gles.generic = true;
        assert_eq!(gles.drawn_vertex_stage(&more(22, 1), semantics), Ok(whole));
        gles.generic = false;
        assert_eq!(drawn(&mut gles, 2, 3), gles.translated[&(program(2), Some(3))].expect("translated"));
        let whole = gles.vertex_stage(&units[2], semantics, None).expect("translated");
        assert!((8..12).all(|bools| drawn(&mut gles, 2, bools) == whole));
        // never seen whole, a variant
        let whole = gles.translated[&(program(1), None)];
        gles.translated.clear();
        assert_ne!(gles.drawn_vertex_stage(&more(23, 1), semantics).ok(), whole);
    }
}
