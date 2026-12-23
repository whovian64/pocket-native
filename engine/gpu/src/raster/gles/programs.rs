//! building GL programs: the cache on disk and the manifest of what a
//! game used, the compiler threads and their queue, separable stages, and
//! noting a shader the driver's compiler crashed on.

use super::*;

pub(super) const MANIFEST_HEADER: &str = "zakuro-gles 5";

/// the vertex programs' words, kept by fingerprint, so a run translates
/// them again with its own translator.
pub(super) fn vertex_path(manifest: &std::path::Path, fingerprint: u64) -> std::path::PathBuf {
    let mut dir = manifest.as_os_str().to_owned();
    dir.push(".vertex");
    std::path::PathBuf::from(dir).join(format!("{fingerprint:016x}.pica"))
}

pub(super) fn manifest_path() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("ZAKURO_SHADER_MANIFEST").filter(|value| !value.is_empty()) {
        return Some(path.into());
    }
    Some(cache_dir()?.join("gles").join("programs.txt"))
}

/// the pipelines a run made through Vulkan, kept beside the manifest for
/// the next start to make before the game draws
pub(super) const PIPELINES_HEADER: &str = "zakuro-vk-pipelines 1";

pub(super) fn pipelines_path() -> Option<std::path::PathBuf> {
    manifest_path().map(|path| path.with_file_name("pipelines.txt"))
}

pub(super) fn cache_dir() -> Option<std::path::PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(std::path::PathBuf::from);
    let dir = var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|home| home.join(".cache")))?;
    Some(dir.join("zakuro"))
}

/// where a program is saved, by the hashes of its two texts.
pub(super) fn program_cache_path(renderer: &str, texts: [u64; 2]) -> Option<std::path::PathBuf> {
    Some(cache_dir()?.join("gles").join(format!("{:016x}.bin", hash_of(&[source_hash(&[renderer]), texts[0], texts[1]]))))
}

/// a program as the driver saved it
fn saved_program(path: &std::path::Path) -> Option<Vec<u8>> {
    packed::read(path).filter(|bytes| bytes.len() > 4)
}

/// keeps the saved programs to 512 MB, and to half the room there is
/// besides them, the ones used longest ago going first. a new version's
/// shaders leave the old ones' behind, and a handheld's cache is on the
/// storage its system is on.
pub(super) fn trim_cache() {
    #[cfg(feature = "vulkan")]
    let spirv = super::vk::spirv_dir().filter(|_| super::vulkan()).map(std::path::Path::to_path_buf);
    #[cfg(not(feature = "vulkan"))]
    let spirv = None;
    let Some(dir) = spirv.or_else(|| Some(cache_dir()?.join("gles"))) else { return };
    let room = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()).map_or(u64::MAX, |path| {
        // SAFETY: a path with its end and a place for the answer
        unsafe {
            let mut about: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(path.as_ptr(), &mut about) == 0 { about.f_bavail as u64 * about.f_frsize as u64 } else { u64::MAX }
        }
    });
    packed::gather(&dir, std::time::Duration::from_millis(50));
    packed::trim(&dir, |total| (512 << 20).min(total.saturating_add(room) / 2));
}

/// what a draw gives back while the program it needs is still compiling, the
/// vertices then shaded on the CPU.
pub(crate) const COMPILING: &str = "its program is compiling";

/// programs the compiler thread has yet to build, not those it loads as the
/// driver saved them, which the start doesn't wait for.
pub(super) static BUILDING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// how many programs are still being built, for the screen to say so.
pub fn waited_draws() -> [usize; 2] {
    WAITED.each_ref().map(|count| count.load(std::sync::atomic::Ordering::Relaxed))
}

/// draws made while their own programs built: left out, and shaded on the
/// CPU for the generic stand-in.
pub(crate) static WAITED: [std::sync::atomic::AtomicUsize; 2] = [const { std::sync::atomic::AtomicUsize::new(0) }; 2];

pub fn compiling() -> usize {
    BUILDING.load(std::sync::atomic::Ordering::Relaxed)
}

/// the programs the start handed out: the game's list, the vertex list's
/// and the stand-ins.
pub(super) static PREPARING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// the precache list's lines not handed out yet: the screens going up hand
/// them out a few at a time, for the start to show how far along it is.
pub(super) static PRECACHE_LEFT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// the pipelines an earlier run kept that the start has still to make.
pub(super) static PIPELINES_LEFT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// the programs the start has to build and how many of them are still to
/// come, for the frontend to show before the game starts.
pub fn preparing() -> (usize, usize) {
    let total = PREPARING.load(std::sync::atomic::Ordering::Relaxed);
    let left = BUILDING.load(std::sync::atomic::Ordering::Relaxed) + PRECACHE_LEFT.load(std::sync::atomic::Ordering::Relaxed) + PIPELINES_LEFT.load(std::sync::atomic::Ordering::Relaxed);
    (total, left.min(total))
}

/// what the compiler threads give back for a start's program they let go.
pub(super) const SKIPPED: &str = "skipped at the start";
/// what they give back for a precache list's program, let go once saved.
pub(super) const SAVED: &str = "saved for later";
/// under Vulkan, its stages saved as SPIR-V for the GL thread to take up
pub(super) const TRANSLATED: &str = "translated";
/// one the driver turned down in an earlier start, which said why then.
pub(super) const REFUSED: &str = "the driver turned this program down before";
pub(super) static SKIP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// the game starts now: the start's programs not built yet are left to be
/// built as the game needs them.
pub fn skip_preparing() {
    SKIP.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// the game is starting, the cores are its own from here on.
static PLAYING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn start_playing() {
    PLAYING.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// the generic stand-ins of those, which a first run, or one after an
/// update, builds once for every game, the slowest programs there are.
pub(super) static BUILDING_STAND_INS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// how many of the generic stand-ins are still being built, and how many
/// there are, for the screen to say so: a long wait the first time is them.
pub fn compiling_stand_ins() -> (usize, usize) {
    (BUILDING_STAND_INS.load(std::sync::atomic::Ordering::Relaxed), STAND_IN_COUNT)
}

/// the stand-ins prepare_stand_ins makes: with and without depth written,
/// with and without the border, with and without lighting.
pub(super) const STAND_IN_COUNT: usize = 8;

/// held while the GL thread or the compiler thread compiles: Mali's driver
/// on the RX6H crashed in the compiler thread with both at it.
pub(super) static COMPILER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// the sources the driver compiles or links and the thread at it, for a
/// crash in its compiler to name them in the log and keep them out of the
/// next runs: Mali's r13p0 crashes on the same source every time.
pub(super) struct AtCompiler {
    pub(super) thread: std::sync::atomic::AtomicI64,
    pub(super) fingerprint: std::sync::atomic::AtomicU64,
    pub(super) sources: [(std::sync::atomic::AtomicPtr<u8>, std::sync::atomic::AtomicUsize); 2],
}

pub(super) static AT_COMPILER: AtCompiler = AtCompiler {
    thread: std::sync::atomic::AtomicI64::new(0),
    fingerprint: std::sync::atomic::AtomicU64::new(0),
    sources: [
        (std::sync::atomic::AtomicPtr::new(std::ptr::null_mut()), std::sync::atomic::AtomicUsize::new(0)),
        (std::sync::atomic::AtomicPtr::new(std::ptr::null_mut()), std::sync::atomic::AtomicUsize::new(0)),
    ],
};

/// where the fingerprints of what the compiler crashed on go, for the crash
/// handler to open.
pub(super) static CRASHED_PATH: std::sync::OnceLock<std::ffi::CString> = std::sync::OnceLock::new();

pub(super) fn crashed_path() -> Option<std::path::PathBuf> {
    manifest_path().map(|path| path.with_file_name("shaders-crashed.txt"))
}

/// the fingerprints a driver crashed on in an earlier run.
pub(super) fn crashed() -> rustc_hash::FxHashSet<u64> {
    let Some(path) = crashed_path() else { return Default::default() };
    if let Ok(path) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) {
        let _ = CRASHED_PATH.set(path);
    }
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    text.lines().filter_map(|line| u64::from_str_radix(line.trim(), 16).ok()).collect()
}

/// marks what the driver is about to compile, nothing once it is done.
pub(super) fn at_compiler(sources: [&str; 2]) {
    use std::sync::atomic::Ordering::Relaxed;
    let present: Vec<&str> = sources.into_iter().filter(|source| !source.is_empty()).collect();
    AT_COMPILER.fingerprint.store(source_hash(&present), Relaxed);
    for ((pointer, len), source) in AT_COMPILER.sources.iter().zip(sources) {
        pointer.store(source.as_ptr().cast_mut(), Relaxed);
        len.store(source.len(), Relaxed);
    }
    // SAFETY: gettid has no arguments and cannot fail
    let thread = if present.is_empty() { 0 } else { unsafe { libc::syscall(libc::SYS_gettid) } };
    AT_COMPILER.thread.store(thread, Relaxed);
}

/// clears at_compiler's mark once a build is over, however it ends: the
/// driver may do the work when asked how it went or at first use, not only
/// in the compile and link calls.
pub(super) struct Watched;

impl Drop for Watched {
    fn drop(&mut self) {
        at_compiler(["", ""]);
    }
}

/// the program the GL thread draws with, by its sources' fingerprint, and
/// that thread: PowerVR's compiler finishes a program at its draws.
static DRAWING: (std::sync::atomic::AtomicU64, std::sync::atomic::AtomicI64) = (std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicI64::new(0));

/// clears drawing's mark however a draw's submit ends.
pub(super) struct Drawing;

impl Drop for Drawing {
    fn drop(&mut self) {
        drawing(0);
    }
}

/// marks the program a draw uses, 0 once it's sent.
pub(super) fn drawing(fingerprint: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    thread_local! {
        // SAFETY: gettid has no arguments and cannot fail
        static THREAD: i64 = unsafe { libc::syscall(libc::SYS_gettid) };
    }
    if fingerprint != 0 {
        DRAWING.1.store(THREAD.with(|thread| *thread), Relaxed);
    }
    DRAWING.0.store(fingerprint, Relaxed);
}

/// from a fatal signal's handler: when the crashing thread was in the
/// driver's compiler, writes what it compiled into the log and its
/// fingerprint into the list the next runs leave out. a draw counts when
/// the crash is in a library of the driver's compiler.
///
/// # Safety
///
/// on the crashing thread in its signal handler, log a file to write to, pc
/// where it crashed; nothing here allocates
pub unsafe fn note_compiler_crash(log: libc::c_int, pc: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let write = |file: libc::c_int, bytes: &[u8]| {
        libc::write(file, bytes.as_ptr().cast(), bytes.len());
    };
    let thread = libc::syscall(libc::SYS_gettid);
    let fingerprint = if AT_COMPILER.thread.load(Relaxed) == thread {
        write(log, b"the driver's compiler crashed on this, the next runs draw what needs it in software:\n");
        for (pointer, len) in &AT_COMPILER.sources {
            let pointer = pointer.load(Relaxed);
            if !pointer.is_null() {
                write(log, std::slice::from_raw_parts(pointer, len.load(Relaxed)));
                write(log, b"\n");
            }
        }
        AT_COMPILER.fingerprint.load(Relaxed)
    } else if DRAWING.0.load(Relaxed) != 0 && DRAWING.1.load(Relaxed) == thread && in_compiler(pc) {
        write(log, b"the driver's compiler crashed at a draw, the next runs draw what needs its program in software\n");
        DRAWING.0.load(Relaxed)
    } else {
        return;
    };
    let Some(path) = CRASHED_PATH.get() else { return };
    let file = libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND, 0o644);
    if file >= 0 {
        let mut line = [b'\n'; 17];
        for (i, digit) in line[..16].iter_mut().enumerate() {
            *digit = b"0123456789abcdef"[(fingerprint >> (60 - i * 4)) as usize & 15];
        }
        write(file, &line);
        libc::close(file);
    }
}

/// whether pc is in a driver's shader compiler library: PowerVR's libusc,
/// its glslcompiler, Adreno's llvm-glnext.
unsafe fn in_compiler(pc: u64) -> bool {
    let mut found: libc::Dl_info = std::mem::zeroed();
    if libc::dladdr(pc as *const libc::c_void, &mut found) == 0 || found.dli_fname.is_null() {
        return false;
    }
    let name = std::ffi::CStr::from_ptr(found.dli_fname).to_bytes();
    let name = name.rsplit(|&byte| byte == b'/').next().unwrap_or(name);
    [&b"libusc"[..], b"glslcompiler", b"llvm-glnext"].iter().any(|part| name.windows(part.len()).any(|window| window == *part))
}

/// the GPU and its driver as GL names them, set when drawing starts.
pub(super) static RENDERER: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// how many threads compile programs, ZAKURO_COMPILERS, 1 to 4: more build
/// a first run's programs sooner on a driver that takes them at once, which
/// not all do. One with the older Malis on Linux, the RX6H's having crashed
/// with two, and on four cores; more with more cores, and at least three on
/// Android, where the RG DS's Mali-G52 built its stand-ins in 15 s rather
/// than 36 with them. One on Adreno, whose driver turned down one link in
/// three with no reason and then aborted in a compiler thread with three
/// (#108).
pub(super) fn compilers() -> usize {
    static COUNT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *COUNT.get_or_init(|| {
        let renderer = RENDERER.get().map_or("", String::as_str);
        let bifrost = ["Mali-G31", "Mali-G51", "Mali-G52", "Mali-G57", "Mali-G71", "Mali-G72", "Mali-G76"].iter().any(|mali| renderer.contains(mali));
        // a thread for every two cores past the two the game and drawing keep
        // busy
        let spare = std::thread::available_parallelism().map_or(1, |cores| cores.get()).saturating_sub(2) / 2;
        let default = match () {
            _ if renderer.contains("Adreno") => 1,
            _ if cfg!(target_os = "android") => spare.clamp(3, 4),
            _ if bifrost => 1,
            _ => spare.clamp(1, 4),
        };
        let count = std::env::var("ZAKURO_COMPILERS").ok().and_then(|value| value.parse().ok()).unwrap_or(default).clamp(1, 4);
        if count > 1 {
            log::info!("{count} threads compiling programs, at once (ZAKURO_COMPILERS)");
        }
        count
    })
}

/// how many threads compile before the game starts, when it needs no core
/// itself: every core on Panfrost, whose compiler works in this process and
/// for any number of threads, short of memory aside.
fn compilers_before_play() -> usize {
    static COUNT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *COUNT.get_or_init(|| {
        let panfrost = RENDERER.get().is_some_and(|renderer| renderer.contains("Panfrost")) && !low_ram() && std::env::var_os("ZAKURO_COMPILERS").is_none();
        let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get().min(4));
        if panfrost { cores.max(compilers()) } else { compilers() }
    })
}

/// COMPILER_LOCK, held while compiling, unless several compiler threads
/// are asked for, which only works where the driver lets them all at it.
pub(super) fn compiler_lock() -> Option<std::sync::MutexGuard<'static, ()>> {
    (compilers_before_play() == 1).then(|| COMPILER_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
}

pub(super) fn link(gl: &glow::Context, vertex: &str, fragment: &str) -> Result<glow::Program, String> {
    let _compiling = compiler_lock();
    let _watched = Watched;
    at_compiler([vertex, fragment]);
    // SAFETY: on the GL thread, the shaders are deleted once linked
    unsafe {
        let program = gl.create_program()?;
        let mut shaders = Vec::new();
        for (stage, source) in [(glow::VERTEX_SHADER, vertex), (glow::FRAGMENT_SHADER, fragment)] {
            let shader = gl.create_shader(stage)?;
            gl.shader_source(shader, source);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                let error = format!("could not compile a shader, {}", gl.get_shader_info_log(shader));
                shaders.into_iter().chain([shader]).for_each(|shader| gl.delete_shader(shader));
                gl.delete_program(program);
                return Err(error);
            }
            gl.attach_shader(program, shader);
            shaders.push(shader);
        }
        gl.link_program(program);
        for shader in shaders {
            gl.detach_shader(program, shader);
            gl.delete_shader(shader);
        }
        if !gl.get_program_link_status(program) {
            let error = format!("could not link a program, {}", gl.get_program_info_log(program));
            gl.delete_program(program);
            return Err(error);
        }
        Ok(program)
    }
}

/// the program pipeline calls separable programs need, which glow does not
/// wrap, as the loader found them, in this order.
/// The last three only check a pipeline, in the tests.
pub(super) const PIPELINE_NAMES: [&str; 8] = ["glProgramParameteri", "glGenProgramPipelines", "glDeleteProgramPipelines", "glUseProgramStages", "glBindProgramPipeline", "glValidateProgramPipeline", "glGetProgramPipelineiv", "glGetProgramPipelineInfoLog"];
pub(super) static PIPELINE_FNS: [std::sync::atomic::AtomicUsize; 8] = [const { std::sync::atomic::AtomicUsize::new(0) }; 8];
pub(super) const PIPELINE_NEEDED: usize = 5;

pub(super) fn pipeline_fn(index: usize) -> usize {
    PIPELINE_FNS[index].load(std::sync::atomic::Ordering::Relaxed)
}

/// ZAKURO_SEPARABLE_SHADERS: each program's two stages built as programs of
/// their own and put together at draw time in a program pipeline, as
/// Azahar's OpenGL renderer does on desktops, rather than linked together
/// for every pairing: a vertex stage is linked once whatever fragment
/// stages it meets, which on Mali took 300 ms to 1.8 s a pairing, nine in
/// ten of players' programs having a vertex stage built before. On Mali,
/// ZAKURO_SEPARABLE_SHADERS=1 or 0 to choose.
pub(super) fn separable() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let asked = !super::vulkan()
            && match std::env::var("ZAKURO_SEPARABLE_SHADERS").as_deref() {
                Ok(value) => value != "0",
                Err(_) => RENDERER.get().is_some_and(|renderer| renderer.contains("Mali")),
            };
        let loaded = (0..PIPELINE_NEEDED).all(|index| pipeline_fn(index) != 0);
        if asked && !loaded {
            log::warn!("the driver has no program pipelines, shader stages stay linked together");
        }
        if asked && loaded {
            log::info!("shader stages built apart and put together when drawn (ZAKURO_SEPARABLE_SHADERS)");
        }
        asked && loaded
    })
}

pub(super) const PROGRAM_SEPARABLE: u32 = 0x8258;
pub(super) const VERTEX_SHADER_BIT: u32 = 0x1;
pub(super) const FRAGMENT_SHADER_BIT: u32 = 0x2;

pub(super) type StagePrograms = rustc_hash::FxHashMap<(usize, u32, u64), glow::Program>;
pub(super) type Separate = rustc_hash::FxHashMap<(usize, glow::Program), (glow::Program, glow::Program)>;

/// the stage programs built, by the contexts sharing them, stage and
/// source, shared by every thread that builds programs.
pub(super) static STAGE_PROGRAMS: std::sync::Mutex<Option<StagePrograms>> = std::sync::Mutex::new(None);

/// the stand-in program a separable program goes by, everywhere a linked
/// one does, and the stage programs it stands for, by the contexts sharing
/// them too: two renderers' programs can have the same name.
pub(super) static SEPARATE: std::sync::Mutex<Option<Separate>> = std::sync::Mutex::new(None);

/// the renderer's name, which the program cache's file names start from.
pub(super) static RENDERER_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

thread_local! {
    /// the contexts this thread's shares objects with, the EGL they came
    /// from, which stage programs are kept by.
    pub(super) static SHARE_GROUP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// the GL thread's pipelines, which unlike programs are its context's
    /// own, by the stand-in they are for.
    pub(super) static PIPELINES: std::cell::RefCell<rustc_hash::FxHashMap<glow::Program, u32>> = std::cell::RefCell::new(Default::default());
}

type StageKey = (usize, u32, u64);

/// the stages a thread is building now, for another that needs one of them
/// to wait for it rather than build it as well.
static STAGES_AT_WORK: (std::sync::Mutex<Vec<StageKey>>, std::sync::Condvar) = (std::sync::Mutex::new(Vec::new()), std::sync::Condvar::new());

struct AtWork(StageKey);

impl AtWork {
    fn on(key: StageKey) -> AtWork {
        let mut building = STAGES_AT_WORK.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        while building.contains(&key) {
            building = STAGES_AT_WORK.1.wait(building).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        building.push(key);
        AtWork(key)
    }
}

impl Drop for AtWork {
    fn drop(&mut self) {
        STAGES_AT_WORK.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).retain(|key| *key != self.0);
        STAGES_AT_WORK.1.notify_all();
    }
}

/// where a stage the driver built is saved.
fn stage_path(stage: u32, text: u64) -> Option<std::path::PathBuf> {
    program_cache_path(RENDERER_NAME.get()?, [source_hash(&[if stage == glow::VERTEX_SHADER { "separable vertex" } else { "separable fragment" }]), text])
}

/// where a program's two stages are saved, each by itself.
pub(super) fn stage_paths(halves: [u64; 2]) -> Vec<std::path::PathBuf> {
    [glow::VERTEX_SHADER, glow::FRAGMENT_SHADER].into_iter().zip(halves).filter_map(|(stage, text)| stage_path(stage, text)).collect()
}

/// whether both of a program's stages are saved, to load rather than build.
pub(super) fn stages_saved(vertex: &str, fragment: &str) -> bool {
    let paths = stage_paths(halves(vertex, fragment).0);
    !paths.is_empty() && paths.iter().all(|path| packed::holds(path))
}

/// a stage of a separable program, built or loaded once and kept.
pub(super) fn stage_program(gl: &glow::Context, stage: u32, source: &str) -> Result<glow::Program, String> {
    let key = (SHARE_GROUP.get(), stage, source_hash(&[source]));
    let _at_work = AtWork::on(key);
    if let Some(&found) = STAGE_PROGRAMS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get_or_insert_with(Default::default).get(&key) {
        return Ok(found);
    }
    let _compiling = compiler_lock();
    let _watched = Watched;
    let started = std::time::Instant::now();
    let cached = stage_path(stage, key.2);
    let refused = cached.as_ref().map(|path| path.with_extension("refused"));
    if refused.as_deref().and_then(packed::read).is_some() {
        return Err(REFUSED.to_owned());
    }
    // SAFETY: the context is current on this thread, the pipeline calls
    // were loaded from it and take the program's name
    let program = unsafe {
        let program = gl.create_program()?;
        let parameter: extern "system" fn(u32, u32, i32) = std::mem::transmute(pipeline_fn(0));
        parameter(program.0.get(), PROGRAM_SEPARABLE, 1);
        let loaded = cached.as_deref().and_then(saved_program).is_some_and(|bytes| {
            let format = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            gl.program_binary(program, &glow::ProgramBinary { buffer: bytes[4..].to_vec(), format });
            gl.get_program_link_status(program)
        });
        if !loaded {
            let shader = gl.create_shader(stage)?;
            gl.shader_source(shader, source);
            at_compiler([source, ""]);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                let error = format!("could not compile a shader, {}", gl.get_shader_info_log(shader));
                gl.delete_shader(shader);
                gl.delete_program(program);
                refuse(refused.as_deref(), &error);
                return Err(error);
            }
            gl.attach_shader(program, shader);
            gl.program_binary_retrievable_hint(program, true);
            at_compiler([source, ""]);
            gl.link_program(program);
            gl.detach_shader(program, shader);
            // linked this once, no use to another program
            gl.delete_shader(shader);
            if !gl.get_program_link_status(program) {
                let error = format!("could not link a shader stage, {}", gl.get_program_info_log(program));
                gl.delete_program(program);
                refuse(refused.as_deref(), &error);
                return Err(error);
            }
            if let (Some(path), Some(binary)) = (cached.as_deref(), gl.get_program_binary(program)) {
                let mut bytes = binary.format.to_le_bytes().to_vec();
                bytes.extend_from_slice(&binary.buffer);
                packed::write(path, &bytes);
            }
        }
        if stage == glow::FRAGMENT_SHADER {
            for unit in 0..3 {
                if let Some(location) = gl.get_uniform_location(program, &format!("texture{unit}")) {
                    gl.program_uniform_1_i32(program, Some(&location), unit);
                }
            }
        }
        let took = started.elapsed();
        if !loaded && took >= std::time::Duration::from_millis(100) {
            log::info!("a slow {} stage: {:.0} ms, {} lines", if stage == glow::VERTEX_SHADER { "vertex" } else { "fragment" }, took.as_secs_f64() * 1000.0, source.lines().count());
        }
        // whole before another context's thread can find it
        gl.finish();
        program
    };
    STAGE_PROGRAMS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get_or_insert_with(Default::default).insert(key, program);
    Ok(program)
}

/// a vertex stage as it's built to meet a fragment stage: a separable
/// program's stages meet as they are declared, which OpenGL ES has match in
/// precision too: fast mode takes colors and the quaternion in at half, so
/// the vertex stage hands them on at half, which loses nothing the fragment
/// stage kept. Left at full, the pipeline does not validate and Mali leaves
/// out every draw
fn meeting<'a>(vertex: &'a str, fragment: &str) -> std::borrow::Cow<'a, str> {
    // among its first lines, or nowhere in tens of kilobytes
    if fragment.lines().take(8).any(|line| line == "precision mediump float;") {
        // each declared once, near the start of a long text
        vertex.replacen("out vec4 out_color;", "out mediump vec4 out_color;", 1).replacen("out vec4 out_quaternion;", "out mediump vec4 out_quaternion;", 1).into()
    } else {
        vertex.into()
    }
}

/// a program's stages by their fingerprints, and its texts by theirs, which
/// the vertex stage's differs from where it has to meet the fragment stage.
pub(super) fn halves(vertex: &str, fragment: &str) -> ([u64; 2], [u64; 2]) {
    let texts = [source_hash(&[vertex]), source_hash(&[fragment])];
    let met = match meeting(vertex, fragment) {
        std::borrow::Cow::Borrowed(_) => texts[0],
        std::borrow::Cow::Owned(met) => source_hash(&[&met]),
    };
    ([met, texts[1]], texts)
}

/// a program of two stages that are both built, which takes the driver
/// nothing: a name of its own that stands for them, none if one is missing.
pub(super) fn put_together(group: usize, halves: [u64; 2]) -> Option<glow::Program> {
    // well above the names a driver gives its own
    static NAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1 << 30);
    let kept = STAGE_PROGRAMS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let stage = |stage, fingerprint| kept.as_ref()?.get(&(group, stage, fingerprint)).copied();
    let stages = (stage(glow::VERTEX_SHADER, halves[0])?, stage(glow::FRAGMENT_SHADER, halves[1])?);
    let name = glow::NativeProgram(std::num::NonZeroU32::new(NAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed))?);
    SEPARATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get_or_insert_with(Default::default).insert((group, name), stages);
    Some(name)
}

/// drops a name put_together gave out that nothing drew with, its stages
/// another's too.
pub(super) fn forget(group: usize, program: glow::Program) {
    SEPARATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_mut().and_then(|separate| separate.remove(&(group, program)));
}

/// a separable program: its stages, built once each, behind a name that
/// goes by the program's everywhere else.
pub(super) fn build_separable(gl: &glow::Context, vertex: &str, fragment: &str) -> Result<glow::Program, String> {
    for _ in 0..3 {
        // the fragment stage first, mostly the shorter: the draw's vertex
        // program whole may go with it meanwhile
        stage_program(gl, glow::FRAGMENT_SHADER, fragment)?;
        stage_program(gl, glow::VERTEX_SHADER, &meeting(vertex, fragment))?;
        // a stage whose last program the GL thread let go of meanwhile went
        // with it, and is loaded again
        if let Some(program) = put_together(SHARE_GROUP.get(), halves(vertex, fragment).0) {
            return Ok(program);
        }
    }
    Err("a shader stage kept being let go while its program was put together".to_owned())
}

/// makes a program current to draw with: a linked one as it is, a separable
/// one's stages through the GL thread's pipeline for them, made the first
/// time.
pub(super) fn bind_program(gl: &glow::Context, program: glow::Program) {
    // SAFETY: on the GL thread, the program and stages were made in contexts
    // sharing its objects, the pipeline in its own
    unsafe {
        let pipeline = PIPELINES.with(|pipelines| {
            if !separable() {
                return None;
            }
            let mut pipelines = pipelines.borrow_mut();
            if let Some(&pipeline) = pipelines.get(&program) {
                return Some(pipeline);
            }
            let (vertex, fragment) = *SEPARATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_ref()?.get(&(SHARE_GROUP.get(), program))?;
            let generate: extern "system" fn(i32, *mut u32) = std::mem::transmute(pipeline_fn(1));
            let stages_of: extern "system" fn(u32, u32, u32) = std::mem::transmute(pipeline_fn(3));
            let mut pipeline = 0u32;
            generate(1, &mut pipeline);
            stages_of(pipeline, VERTEX_SHADER_BIT, vertex.0.get());
            stages_of(pipeline, FRAGMENT_SHADER_BIT, fragment.0.get());
            pipelines.insert(program, pipeline);
            Some(pipeline)
        });
        let Some(pipeline) = pipeline else {
            gl.use_program(Some(program));
            return;
        };
        let bind: extern "system" fn(u32) = std::mem::transmute(pipeline_fn(4));
        gl.use_program(None);
        bind(pipeline);
    }
}

/// deletes a program a draw used, a separable one's stand-in and pipeline,
/// and its stages once no other program has them: kept, they held the
/// driver's memory for good, as the linked programs let go of do not.
pub(super) fn delete_program(gl: &glow::Context, program: glow::Program) {
    #[cfg(feature = "vulkan")]
    if super::vulkan() {
        return super::vk(|vk| vk.delete_program(program));
    }
    let group = SHARE_GROUP.get();
    let mut gone = Vec::new();
    let separate = {
        // the stages first, then the programs, as build_separable takes them
        let mut stages = STAGE_PROGRAMS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut separate = SEPARATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let removed = separate.as_mut().and_then(|separate| separate.remove(&(group, program)));
        if let (Some((vertex, fragment)), Some(stages)) = (removed, stages.as_mut()) {
            for stage in [vertex, fragment] {
                let used = separate.as_ref().is_some_and(|separate| separate.iter().any(|(&(at, _), &(v, f))| at == group && (v == stage || f == stage)));
                let before = stages.len();
                stages.retain(|&(at, _, _), &mut kept| used || at != group || kept != stage);
                if stages.len() < before {
                    gone.push(stage);
                }
            }
        }
        removed.is_some()
    };
    // SAFETY: on the GL thread, after every draw that used it
    unsafe {
        if separate {
            if let Some(pipeline) = PIPELINES.with(|pipelines| pipelines.borrow_mut().remove(&program)) {
                let delete: extern "system" fn(i32, *const u32) = std::mem::transmute(pipeline_fn(2));
                delete(1, &pipeline);
            }
        } else {
            gl.delete_program(program);
        }
        for stage in gone {
            gl.delete_program(stage);
        }
    }
}

/// what building programs costs, in the log every 10 the driver compiled:
/// the wait for the compiler lock, compiling each stage and linking, and how
/// often a stage's source was one compiled before, which a cache of compiled
/// shaders would save. Tells where a faster compile has to come from.
pub(super) fn count_build(vertex: &str, fragment: &str, waited: std::time::Duration, stages: [std::time::Duration; 3]) {
    struct Counts {
        built: u32,
        waited: std::time::Duration,
        stages: [std::time::Duration; 3],
        slowest: std::time::Duration,
        seen: [rustc_hash::FxHashSet<u64>; 2],
        repeated: [u32; 2],
    }
    static COUNTS: std::sync::Mutex<Option<Counts>> = std::sync::Mutex::new(None);
    let mut counts = COUNTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let counts = counts.get_or_insert_with(|| Counts {
        built: 0,
        waited: std::time::Duration::ZERO,
        stages: [std::time::Duration::ZERO; 3],
        slowest: std::time::Duration::ZERO,
        seen: Default::default(),
        repeated: [0; 2],
    });
    counts.built += 1;
    counts.waited += waited;
    for (total, stage) in counts.stages.iter_mut().zip(stages) {
        *total += stage;
    }
    counts.slowest = counts.slowest.max(stages[1] + stages[2]);
    // a program the driver takes long over is what a player sees stall: the
    // first few each run say what it is made of
    static SLOW_LOGGED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if stages[1] + stages[2] >= std::time::Duration::from_millis(100) && SLOW_LOGGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 20 {
        let form = if crate::shader::glsl::loops(vertex) { "a dispatch loop" } else if vertex.contains("void run()") { "translated" } else { "the generic one" };
        log::info!(
            "a slow program: {:.0} ms compiling, {:.0} ms linking; its vertex shader {} lines, {form}, its fragment shader {} lines{}",
            stages[1].as_secs_f64() * 1000.0,
            stages[2].as_secs_f64() * 1000.0,
            vertex.lines().count(),
            fragment.lines().count(),
            if fragment.contains("const uint DYNAMIC = 1u;") { ", a generic stand-in" } else { "" }
        );
    }
    for (index, source) in [vertex, fragment].into_iter().enumerate() {
        if !counts.seen[index].insert(source_hash(&[source])) {
            counts.repeated[index] += 1;
        }
    }
    if counts.built.is_multiple_of(10) {
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0 / counts.built as f64;
        log::info!(
            "programs compiled: {}, on average {:.1} ms before compiling (the lock and looking for a saved copy), {:.1} ms until the vertex shader compiled, {:.1} ms until both had, {:.1} ms linking, slowest {:.0} ms; vertex shaders compiled before {} of {}, fragment shaders {}",
            counts.built,
            ms(counts.waited),
            ms(counts.stages[0]),
            ms(counts.stages[1]),
            ms(counts.stages[2]),
            counts.slowest.as_secs_f64() * 1000.0,
            counts.repeated[0],
            counts.built,
            counts.repeated[1]
        );
    }
}

/// stages compiled a shader each on this thread, by stage and source, to
/// link into the next program that has the same one: programs share their
/// vertex stages far more than not, and each was compiled anew. The objects
/// belong to the context, shared with the GL thread's.
pub(super) const KEPT_SHADERS: usize = 512;

/// Panfrost on a handheld of 1 GB: Mesa's compiler works in this process and
/// the memory it and its programs take stays taken, until the system has none
/// left. fewer of both are kept there. ZAKURO_LOW_RAM=1 or 0 to choose.
pub(super) fn low_ram() -> bool {
    static LOW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *LOW.get_or_init(|| match std::env::var("ZAKURO_LOW_RAM").as_deref() {
        Ok("0") => false,
        Ok(_) => true,
        Err(_) => RENDERER.get().is_some_and(|renderer| renderer.contains("Panfrost")) && super::memory_total_mib().is_some_and(|mib| mib < 2048),
    })
}

/// hands the memory the compiler freed back to the system, which glibc keeps
/// for later otherwise.
pub(super) fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    if low_ram() {
        // SAFETY: only lets go of free pages, from any thread
        unsafe { libc::malloc_trim(0) };
    }
}

thread_local! {
    pub(super) static SHADERS: std::cell::RefCell<rustc_hash::FxHashMap<(u32, u64), glow::Shader>> = std::cell::RefCell::new(Default::default());
}

pub(super) fn compiled_shader(stage: u32, source: &str) -> Option<glow::Shader> {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *OFF.get_or_init(|| crate::switch("ZAKURO_NO_SHADER_REUSE", "every program compiles both its stages")) {
        return None;
    }
    SHADERS.with(|shaders| shaders.borrow().get(&(stage, source_hash(&[source]))).copied())
}

/// keeps a stage that compiled for the next program with the same source,
/// or deletes it, when it failed or reuse is off. Past KEPT_SHADERS kept,
/// they all go and the count starts again.
pub(super) fn keep_shader(gl: &glow::Context, stage: u32, source: &str, shader: glow::Shader) {
    // SAFETY: the context is current on this thread, a shader only goes
    // once detached from the program just linked
    unsafe {
        if !gl.get_shader_compile_status(shader) || std::env::var_os("ZAKURO_NO_SHADER_REUSE").is_some() {
            gl.delete_shader(shader);
            return;
        }
        SHADERS.with(|shaders| {
            let mut shaders = shaders.borrow_mut();
            if shaders.len() >= if low_ram() { 32 } else { KEPT_SHADERS } {
                for (_, old) in shaders.drain() {
                    gl.delete_shader(old);
                }
            }
            if let Some(old) = shaders.insert((stage, source_hash(&[source])), shader) {
                gl.delete_shader(old);
            }
        });
    }
}

/// the stages a long list left this thread with, or all of them: Mesa has
/// about 1 MB for each, hundreds of them for the rest of the run
fn let_go_of_shaders(gl: &glow::Context, all: bool) {
    let kept = SHADERS.with(|shaders| shaders.borrow().len());
    if kept > 64 || all && kept > 0 {
        // SAFETY: the context is current on this thread, none of them is
        // attached to a program
        SHADERS.with(|shaders| shaders.borrow_mut().drain().for_each(|(_, shader)| unsafe { gl.delete_shader(shader) }));
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        // SAFETY: only lets go of free pages, from any thread
        unsafe {
            libc::malloc_trim(0);
        }
    }
}

pub(super) type ProgramKey = ([u32; FRAGMENT_CONSTANTS], bool, Vec<u32>, u64);

/// compiles and links a program, or loads it from the program binary cache
/// when it was made before, its samplers on the texture units.
/// microseconds spent in build_program, for prewarm's breakdown.
pub(super) static BUILD_MICROS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(super) fn build_program(gl: &glow::Context, vertex: &str, fragment: &str, cached: Option<&std::path::Path>) -> Result<glow::Program, String> {
    let started = std::time::Instant::now();
    struct Timed(std::time::Instant);
    impl Drop for Timed {
        fn drop(&mut self) {
            BUILD_MICROS.fetch_add(self.0.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let _timed = Timed(started);
    if separable() {
        return build_separable(gl, vertex, fragment);
    }
    // one the driver turned down before isn't built again, the driver's own
    // version in the saved copy's name
    let refused = cached.map(|path| path.with_extension("refused"));
    if refused.as_deref().and_then(packed::read).is_some_and(|why| !unexplained(&String::from_utf8_lossy(&why))) {
        return Err(REFUSED.to_owned());
    }
    let _compiling = compiler_lock();
    let _watched = Watched;
    // SAFETY: the context is current on this thread, the shaders are deleted
    // once linked into the program
    unsafe {
        let program = gl.create_program()?;
        let loaded = cached.and_then(saved_program).is_some_and(|bytes| {
            let format = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            gl.program_binary(program, &glow::ProgramBinary { buffer: bytes[4..].to_vec(), format });
            gl.get_program_link_status(program)
        });
        let waited = started.elapsed();
        if !loaded {
            let mut stages = [std::time::Duration::ZERO; 3];
            let sources = [(glow::VERTEX_SHADER, vertex), (glow::FRAGMENT_SHADER, fragment)];
            // both stages handed to the driver before waiting on either,
            // so that one compiling in parallel works on them together, and
            // a stage compiled before taken as it is
            let began = std::time::Instant::now();
            let mut shaders = Vec::with_capacity(2);
            for (stage, source) in sources {
                shaders.push(match compiled_shader(stage, source) {
                    Some(shader) => (shader, true),
                    None => {
                        let shader = gl.create_shader(stage)?;
                        gl.shader_source(shader, source);
                        at_compiler([source, ""]);
                        gl.compile_shader(shader);
                        (shader, false)
                    }
                });
            }
            for (index, &(shader, kept)) in shaders.iter().enumerate() {
                at_compiler([sources[index].1, ""]);
                if !kept && !gl.get_shader_compile_status(shader) {
                    let error = format!("could not compile a shader, {}", gl.get_shader_info_log(shader));
                    for &(shader, kept) in &shaders {
                        if !kept {
                            gl.delete_shader(shader);
                        }
                    }
                    gl.delete_program(program);
                    refuse(refused.as_deref(), &error);
                    return Err(error);
                }
                stages[index] = began.elapsed();
            }
            for &(shader, _) in &shaders {
                gl.attach_shader(program, shader);
            }
            gl.program_binary_retrievable_hint(program, true);
            at_compiler([vertex, fragment]);
            let began = std::time::Instant::now();
            gl.link_program(program);
            for (&(shader, kept), (stage, source)) in shaders.iter().zip(sources) {
                gl.detach_shader(program, shader);
                if !kept {
                    keep_shader(gl, stage, source, shader);
                }
            }
            let linked = gl.get_program_link_status(program);
            stages[2] = began.elapsed();
            count_build(vertex, fragment, waited, stages);
            if !linked {
                let error = format!("could not link a program, {}", gl.get_program_info_log(program));
                gl.delete_program(program);
                // no reason given, as Adreno 735's driver does in bursts
                // (#108): once more from a new program and both stages
                // compiled again, the kept ones let go
                if unexplained(&error) && (cached.is_some() || shaders.iter().any(|&(_, kept)| kept)) {
                    SHADERS.with(|kept| {
                        for (stage, source) in sources {
                            if let Some(shader) = kept.borrow_mut().remove(&(stage, source_hash(&[source]))) {
                                gl.delete_shader(shader);
                            }
                        }
                    });
                    drop(_compiling);
                    let again = build_program(gl, vertex, fragment, None);
                    log::warn!("a program the driver turned down with no reason, from fresh stages: {}, on {}", if again.is_ok() { "linked" } else { "turned down again" }, std::thread::current().name().unwrap_or("?"));
                    // twice is the program, not a burst: Dream Team's last
                    // half on Adreno 735 every start, until the driver
                    // aborted. Mali r13p0 says nothing when short of memory
                    if again.is_err() && !RENDERER.get().is_some_and(|renderer| renderer.contains("Mali")) {
                        refuse(refused.as_deref(), "could not link a program, turned down twice with no reason");
                        if crate::raster::first_time("turned down twice") {
                            log::warn!("the first program turned down twice:\n{vertex}\n{fragment}");
                        }
                    }
                    return again;
                }
                refuse(refused.as_deref(), &error);
                return Err(error);
            }
            if let (Some(path), Some(binary)) = (cached, gl.get_program_binary(program)) {
                let mut bytes = binary.format.to_le_bytes().to_vec();
                bytes.extend_from_slice(&binary.buffer);
                packed::write(path, &bytes);
            }
        }
        gl.use_program(Some(program));
        for unit in 0..3 {
            if let Some(location) = gl.get_uniform_location(program, &format!("texture{unit}")) {
                gl.uniform_1_i32(Some(&location), unit);
            }
        }
        log::debug!("program {} in {:.1} ms", if loaded { "loaded" } else { "compiled" }, started.elapsed().as_secs_f64() * 1000.0);
        Ok(program)
    }
}

/// remembers a program the driver turned down, so that the next starts
/// don't build it again, unless it was short of memory, which may pass, or
/// gave no reason, as Mali r13p0 does when short of memory.
fn refuse(path: Option<&std::path::Path>, error: &str) {
    if let Some(path) = path.filter(|_| !error.to_lowercase().contains("memory") && !unexplained(error)) {
        packed::write(path, error.as_bytes());
    }
}

fn unexplained(error: &str) -> bool {
    error.split_once(", ").is_some_and(|(_, why)| why.trim().is_empty())
}

/// a program for the compiler thread to make.
pub(super) struct Compile {
    pub(super) key: ProgramKey,
    pub(super) vertex: String,
    pub(super) fragment: String,
    pub(super) cached: Option<std::path::PathBuf>,
    /// one the start prepares, which a skip lets go unless it loads.
    pub(super) preload: bool,
    /// one from the precache list, wanted for its saved copy alone.
    pub(super) saved: bool,
    /// one the driver saved before, loaded rather than built.
    pub(super) load: bool,
}

/// where a job goes among the others: those a draw needs, then the start's
/// to build, then the start's to load, which go on behind the game.
fn rank(job: &Compile) -> u8 {
    u8::from(job.preload) + u8::from(job.preload && job.load)
}

/// the programs waiting for a compiler thread: those a draw needs now first,
/// the generic stand-ins after them, which the driver takes seconds over
/// each and which draws only use while their own programs build, unless
/// ZAKURO_STAND_INS has draws use them, when they come first. By rank
/// otherwise, in arrival order within one.
pub(super) struct Queue {
    pub(super) jobs: std::sync::Mutex<(std::collections::VecDeque<Compile>, std::collections::VecDeque<Compile>, bool)>,
    pub(super) ready: std::sync::Condvar,
}

impl Queue {
    pub(super) fn new() -> Queue {
        Queue { jobs: std::sync::Mutex::new((Default::default(), Default::default(), false)), ready: std::sync::Condvar::new() }
    }

    pub(super) fn send(&self, job: Compile) -> Result<(), ()> {
        let mut jobs = self.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if jobs.2 {
            return Err(());
        }
        if job.key.0[29] != 0 {
            BUILDING_STAND_INS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        // a stand-in's constants say it is the dynamic program. Draws drawn
        // with stand-ins while their programs build need them first
        if job.key.0[29] != 0 && job.key.3 != 0 && separable() {
            // the generic fragment stage with a draw's own vertex stage: once
            // that is built the draw shows, its own fragment stage after it
            jobs.0.push_front(job);
        } else if job.key.0[29] != 0 && !crate::raster::stand_ins() && !separable() {
            jobs.1.push_back(job);
        } else {
            let at = jobs.0.iter().position(|queued| rank(queued) > rank(&job)).unwrap_or(jobs.0.len());
            jobs.0.insert(at, job);
        }
        self.ready.notify_one();
        Ok(())
    }

    /// a job a draw needs now taken next.
    pub(super) fn bump(&self, key: &ProgramKey) {
        let mut guard = self.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let jobs = &mut *guard;
        let found = jobs.0.iter().position(|job| job.key == *key).and_then(|at| jobs.0.remove(at)).or_else(|| jobs.1.iter().position(|job| job.key == *key).and_then(|at| jobs.1.remove(at)));
        if let Some(mut job) = found {
            // a draw's now, kept through a skip
            job.preload = false;
            jobs.0.push_front(job);
        }
    }

    /// the next job, waiting for one, or none once closed. idle is called
    /// after a second without one.
    pub(super) fn take(&self, idle: impl Fn()) -> Option<Compile> {
        let mut jobs = self.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut told = false;
        loop {
            if let Some(job) = jobs.0.pop_front().or_else(|| jobs.1.pop_front()) {
                return Some(job);
            }
            if jobs.2 {
                return None;
            }
            if told {
                jobs = self.ready.wait(jobs).unwrap_or_else(|poisoned| poisoned.into_inner());
                continue;
            }
            let waited;
            (jobs, waited) = self.ready.wait_timeout(jobs, std::time::Duration::from_secs(1)).unwrap_or_else(|poisoned| poisoned.into_inner());
            if waited.timed_out() && jobs.0.is_empty() && jobs.1.is_empty() && !jobs.2 {
                told = true;
                drop(jobs);
                idle();
                jobs = self.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }
    }

    pub(super) fn close(&self) {
        self.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).2 = true;
        self.ready.notify_all();
    }
}

/// the compiler threads' queue, closed when the compiler goes, which ends
/// them.
pub(super) struct Jobs(std::sync::Arc<Queue>);

impl Jobs {
    pub(super) fn send(&self, job: Compile) -> Result<(), ()> {
        self.0.send(job)
    }

    pub(super) fn bump(&self, key: &ProgramKey) {
        self.0.bump(key);
    }
}

impl Drop for Jobs {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// a thread compiling new programs in a context that shares the GL thread's
/// objects, so that a draw goes on with a stand-in rather than wait for the
/// driver's compiler.
pub(super) struct Compiler {
    pub(super) jobs: Jobs,
    pub(super) thread: thread::JoinHandle<()>,
    pub(super) done: std::sync::mpsc::Receiver<(ProgramKey, Result<glow::Program, String>)>,
    pub(super) pending: rustc_hash::FxHashSet<ProgramKey>,
    /// those of them a draw moved to the front.
    pub(super) bumped: rustc_hash::FxHashSet<ProgramKey>,
    pub(super) failed: rustc_hash::FxHashMap<ProgramKey, String>,
}

impl Compiler {
    pub(super) fn start(egl: &'static Egl) -> Option<Compiler> {
        if crate::switch("ZAKURO_SYNC_SHADERS", "shaders compiled when a draw needs them") {
            return None;
        }
        let received = std::sync::Arc::new(Queue::new());
        let jobs = Jobs(received.clone());
        let (finished, done) = std::sync::mpsc::channel();
        let (ready, started) = std::sync::mpsc::channel();
        let mut threads = Vec::new();
        for index in 0..compilers_before_play() {
            let (received, finished, ready) = (received.clone(), finished.clone(), ready.clone());
            let spawned = thread::Builder::new()
                .name(if index == 0 { "gles-compiler".into() } else { format!("gles-compiler{index}") })
                .spawn(move || {
                    let Some(gl) = egl.shared_context() else {
                        let _ = ready.send(false);
                        return;
                    };
                    SHARE_GROUP.set(egl as *const Egl as usize);
                    // SAFETY: lowers the priority of this thread alone, which is
                    // what Linux takes 0 for, the game's threads going first
                    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 10) };
                    // a driver that can compile in threads of its own may use as
                    // many as it likes for this context's programs, short of
                    // memory one
                    if gl.supported_extensions().contains("GL_KHR_parallel_shader_compile") {
                        // SAFETY: the context is current, the extension names it
                        unsafe { gl.max_shader_compiler_threads(if low_ram() { 1 } else { u32::MAX }) };
                        log::info!("the driver compiles this thread's shaders in threads of its own");
                    }
                    let _ = ready.send(true);
                    // one job at a time off the shared queue, the lock let go
                    // before the build. each thread has stages of its own to
                    // let go of, a whole list built before the game all
                    while let Some(job) = received.take(|| let_go_of_shaders(&gl, !PLAYING.load(std::sync::atomic::Ordering::Relaxed))) {
                        // a skip leaves the start's builds, its loads go on
                        let result = if job.saved && job.load {
                            Err(SAVED.to_owned())
                        } else if job.preload && !job.load && SKIP.load(std::sync::atomic::Ordering::Relaxed) {
                            Err(SKIPPED.to_owned())
                        } else {
                            let result = build_program(&gl, &job.vertex, &job.fragment, job.cached.as_deref());
                            // SAFETY: the context is current on this thread
                            unsafe { gl.finish() };
                            match result {
                                // a list of thousands kept on the GPU fills a small one's driver
                                Ok(program) if job.saved && if separable() { stages_saved(&job.vertex, &job.fragment) } else { job.cached.as_deref().is_some_and(packed::holds) } => {
                                    delete_program(&gl, program);
                                    Err(SAVED.to_owned())
                                }
                                result => result,
                            }
                        };
                        if !job.load {
                            trim_heap();
                            BUILDING.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        if job.key.0[29] != 0 {
                            BUILDING_STAND_INS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        if finished.send((job.key, result)).is_err() || index >= compilers() && PLAYING.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }
                    }
                    let_go_of_shaders(&gl, true);
                });
            if let Ok(spawned) = spawned {
                threads.push(spawned);
            }
        }
        drop(ready);
        // every thread that started says whether it has a context, the first
        // that has one is enough to go on
        let mut any = false;
        for _ in 0..threads.len() {
            any |= started.recv().unwrap_or(false);
        }
        let thread = (!threads.is_empty()).then(|| threads.remove(0))?;
        any.then(|| Compiler { jobs, thread, done, pending: Default::default(), bumped: Default::default(), failed: Default::default() })
    }

    /// under Vulkan: threads that translate programs to SPIR-V, which the GL
    /// thread then only makes modules of
    #[cfg(feature = "vulkan")]
    pub(super) fn translator(maker: super::vk::Maker) -> Option<Compiler> {
        if crate::switch("ZAKURO_SYNC_SHADERS", "shaders compiled when a draw needs them") {
            return None;
        }
        let received = std::sync::Arc::new(Queue::new());
        let jobs = Jobs(received.clone());
        let (finished, done) = std::sync::mpsc::channel();
        let mut threads = Vec::new();
        let maker = std::sync::Arc::new(maker);
        // a core each until the game needs them
        let kept = compilers();
        let before_play = std::thread::available_parallelism().map_or(1, |cores| cores.get().min(6)).max(kept);
        for index in 0..before_play {
            let (received, finished, maker) = (received.clone(), finished.clone(), maker.clone());
            let spawned = thread::Builder::new().name(format!("vk-compiler{index}")).spawn(move || {
                // SAFETY: lowers the priority of this thread alone
                unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 10) };
                while let Some(job) = received.take(|| ()) {
                    let result = if job.preload && SKIP.load(std::sync::atomic::Ordering::Relaxed) {
                        Err(SKIPPED.to_owned())
                    } else {
                        maker.make(&job.vertex, &job.fragment, !job.preload || job.key.0[29] != 0).and_then(|()| Err(TRANSLATED.to_owned()))
                    };
                    if BUILDING.fetch_sub(1, std::sync::atomic::Ordering::Relaxed) == 1 {
                        trim_heap();
                    }
                    if job.key.0[29] != 0 {
                        BUILDING_STAND_INS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    if finished.send((job.key, result)).is_err() || index >= kept && PLAYING.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                }
            });
            threads.extend(spawned.ok());
        }
        let thread = (!threads.is_empty()).then(|| threads.remove(0))?;
        Some(Compiler { jobs, thread, done, pending: Default::default(), bumped: Default::default(), failed: Default::default() })
    }
}
