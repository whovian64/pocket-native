use super::*;
use crate::raster::vulkan::{self, Baked, Buffer, Device, Image, Layout};
use ash::vk;
use std::collections::VecDeque;
use std::num::NonZeroU32;

const COMPARE_OPS: [vk::CompareOp; 8] = [
    vk::CompareOp::NEVER,
    vk::CompareOp::ALWAYS,
    vk::CompareOp::EQUAL,
    vk::CompareOp::NOT_EQUAL,
    vk::CompareOp::LESS,
    vk::CompareOp::LESS_OR_EQUAL,
    vk::CompareOp::GREATER,
    vk::CompareOp::GREATER_OR_EQUAL,
];

const VK_STENCIL_OPS: [vk::StencilOp; 8] = [
    vk::StencilOp::KEEP,
    vk::StencilOp::ZERO,
    vk::StencilOp::REPLACE,
    vk::StencilOp::INCREMENT_AND_CLAMP,
    vk::StencilOp::DECREMENT_AND_CLAMP,
    vk::StencilOp::INVERT,
    vk::StencilOp::INCREMENT_AND_WRAP,
    vk::StencilOp::DECREMENT_AND_WRAP,
];

const TRIANGLES: [u8; 16] = [0xFF; 16];

/// draws recorded before the next pass starts in a new submit: Mario Kart 7
/// draws some 160 a frame in two or three passes
const SUBMIT_DRAWS: u32 = 256;
/// the most draws held back for the open pass to end.
const HELD_MOST: usize = 64;

fn vk_error(what: &'static str) -> impl Fn(vk::Result) -> String {
    move |error| format!("could not {what}, {error}")
}

struct Slab<T> {
    items: Vec<Option<T>>,
    free: Vec<usize>,
}

impl<T> Default for Slab<T> {
    fn default() -> Self {
        Slab { items: Vec::new(), free: Vec::new() }
    }
}

impl<T> Slab<T> {
    fn insert(&mut self, item: T) -> NonZeroU32 {
        let index = match self.free.pop() {
            Some(index) => {
                self.items[index] = Some(item);
                index
            }
            None => {
                self.items.push(Some(item));
                self.items.len() - 1
            }
        };
        NonZeroU32::new(index as u32 + 1).unwrap()
    }

    fn reserve(&mut self) -> NonZeroU32 {
        let index = self.free.pop().unwrap_or_else(|| {
            self.items.push(None);
            self.items.len() - 1
        });
        NonZeroU32::new(index as u32 + 1).unwrap()
    }

    fn fill(&mut self, id: NonZeroU32, item: T) -> Option<T> {
        self.items.get_mut(id.get() as usize - 1)?.replace(item)
    }

    fn get(&self, id: NonZeroU32) -> Option<&T> {
        self.items.get(id.get() as usize - 1)?.as_ref()
    }

    fn get_mut(&mut self, id: NonZeroU32) -> Option<&mut T> {
        self.items.get_mut(id.get() as usize - 1)?.as_mut()
    }

    fn remove(&mut self, id: NonZeroU32) -> Option<T> {
        let item = self.items.get_mut(id.get() as usize - 1)?.take();
        if item.is_some() {
            self.free.push(id.get() as usize - 1);
        }
        item
    }

    fn drain(&mut self) -> impl Iterator<Item = T> + '_ {
        self.free.clear();
        self.items.drain(..).flatten()
    }
}

struct Target {
    color: Option<NonZeroU32>,
    depth: Option<NonZeroU32>,
    pass: vk::RenderPass,
    framebuffer: vk::Framebuffer,
    extent: (u32, u32),
}

struct Program {
    vertex: vk::ShaderModule,
    fragment: vk::ShaderModule,
    stages: [u64; 2],
    inputs: usize,
    pipelines: rustc_hash::FxHashMap<(Baked, vk::RenderPass, [u8; 16]), vk::Pipeline>,
    /// a hash of its line in the manifest, for the pipelines it makes to be kept
    name: Option<u64>,
}

enum Doomed {
    Buffer(Buffer),
    Image(Image),
    Framebuffer(vk::Framebuffer),
    Pipeline(vk::Pipeline),
    Module(vk::ShaderModule),
    Sampler(vk::Sampler),
    Semaphore(vk::Semaphore),
}

impl Doomed {
    fn destroy(self, device: &Device) {
        unsafe {
            match self {
                Doomed::Buffer(buffer) => device.destroy_buffer(&buffer),
                Doomed::Image(image) => device.destroy_image(image),
                Doomed::Framebuffer(framebuffer) => device.device.destroy_framebuffer(framebuffer, None),
                Doomed::Pipeline(pipeline) => device.destroy_pipeline(pipeline),
                Doomed::Module(module) => device.device.destroy_shader_module(module, None),
                Doomed::Sampler(sampler) => device.device.destroy_sampler(sampler, None),
                Doomed::Semaphore(semaphore) => device.device.destroy_semaphore(semaphore, None),
            }
        }
    }
}

/// how long the GPU was at work, by the submissions' sync files.
struct Clock {
    semaphore: vk::Semaphore,
    free: u64,
}

impl Clock {
    fn now() -> u64 {
        let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: written to alone
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
        now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64
    }

    fn done(&mut self, (from, file): (u64, std::os::fd::OwnedFd)) {
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct Fence {
            names: [u8; 64],
            status: i32,
            flags: u32,
            at: u64,
        }
        #[repr(C)]
        struct File {
            name: [u8; 32],
            status: i32,
            flags: u32,
            count: u32,
            pad: u32,
            fences: u64,
        }
        let mut fences = [Fence { names: [0; 64], status: 0, flags: 0, at: 0 }; 8];
        let mut info = File { name: [0; 32], status: 0, flags: 0, count: fences.len() as u32, pad: 0, fences: fences.as_mut_ptr() as u64 };
        // SAFETY: SYNC_IOC_FILE_INFO, which fills in as many fences as fit
        if unsafe { libc::ioctl(std::os::fd::AsRawFd::as_raw_fd(&file), 0xC038_3E04u32 as _, &mut info) } != 0 {
            return;
        }
        let at = fences.iter().take(info.count as usize).map(|fence| fence.at).max().unwrap_or(0);
        if at > from {
            crate::GPU_BUSY.fetch_add(at.saturating_sub(from.max(self.free)) / 1000, std::sync::atomic::Ordering::Relaxed);
            self.free = self.free.max(at);
        }
    }
}

struct Recorder {
    pool: vk::CommandPool,
    clock: Option<Clock>,
    /// when each submission the clock times went out, and its sync file
    timed: VecDeque<(u64, (u64, std::os::fd::OwnedFd))>,
    command: vk::CommandBuffer,
    serial: u64,
    done: u64,
    flying: VecDeque<(u64, vk::Fence, vk::CommandBuffer)>,
    spare: Vec<vk::CommandBuffer>,
    doomed: VecDeque<(u64, Doomed)>,
    pass: Option<NonZeroU32>,
    pass_area: vk::Rect2D,
    pass_depth_ro: bool,
    pass_promoted: Option<(NonZeroU32, NonZeroU32)>,
    pass_used_depth: bool,
    pipeline: vk::Pipeline,
    cache: Cache,
    /// draws and dispatches recorded since the last submit
    recorded: u32,
    /// the pixels stand-ins filled since the last submit.
    stand_in: u32,
}

const VK_SLAB_BYTES: usize = 2 << 20;
const VK_RESIDENT_ARRAYS: usize = 64;

struct VkResidentSlab {
    buffer: Buffer,
    filled: usize,
}

/// vertex and index arrays that don't change, kept in slabs rather than copied
/// for each draw.
struct VkResident {
    buffers: rustc_hash::FxHashMap<(usize, usize), (vk::Buffer, usize, Arc<[u8]>, u64)>,
    slabs: Vec<VkResidentSlab>,
    bytes: usize,
    draws: u64,
    budget: usize,
}

impl VkResident {
    fn new() -> Self {
        Self {
            buffers: Default::default(),
            slabs: Vec::new(),
            bytes: 0,
            draws: 0,
            budget: if programs::low_ram() { 32 << 20 } else { 64 << 20 },
        }
    }

    fn get_or_upload(&mut self, device: &Device, recorder: &mut Recorder, array: &Arc<[u8]>) -> Result<(vk::Buffer, usize), String> {
        let key = (Arc::as_ptr(array) as *const u8 as usize, array.len());
        let draws = self.draws;
        if let Some((buffer, at, _, used)) = self.buffers.get_mut(&key) {
            *used = draws;
            return Ok((*buffer, *at));
        }
        let len = array.len();
        if len == 0 {
            return Err("empty resident array".to_owned());
        }
        const ALIGN: usize = 64;
        if let Some(slab) = self.slabs.last_mut() {
            let at = slab.filled.next_multiple_of(ALIGN);
            if at + len <= slab.buffer.size as usize {
                unsafe { std::ptr::copy_nonoverlapping(array.as_ptr(), slab.buffer.mapped.add(at), len) };
                slab.filled = at + len;
                let handle = slab.buffer.buffer;
                self.buffers.insert(key, (handle, at, array.clone(), draws));
                return Ok((handle, at));
            }
        }
        let size = len.max(VK_SLAB_BYTES).next_multiple_of(4096);
        let mut newest = rustc_hash::FxHashMap::<vk::Buffer, u64>::default();
        if self.bytes + size > self.budget || self.slabs.len() >= VK_RESIDENT_ARRAYS {
            for &(buffer, _, _, used) in self.buffers.values() {
                let entry = newest.entry(buffer).or_default();
                *entry = (*entry).max(used);
            }
        }
        while self.bytes + size > self.budget || self.slabs.len() >= VK_RESIDENT_ARRAYS {
            let used = |slab: &VkResidentSlab| newest.get(&slab.buffer.buffer).copied().unwrap_or(0);
            let Some(oldest) = (0..self.slabs.len()).filter(|&i| used(&self.slabs[i]) != draws).min_by_key(|&i| used(&self.slabs[i])) else { break };
            let evicted = self.slabs.remove(oldest);
            let handle = evicted.buffer.buffer;
            self.buffers.retain(|_, (taken, ..)| *taken != handle);
            self.bytes -= evicted.buffer.size as usize;
            for binding in &mut recorder.cache.vertices {
                if binding.is_some_and(|(buf, ..)| buf == handle) {
                    *binding = None;
                }
            }
            if recorder.cache.index.is_some_and(|(buf, _)| buf == handle) {
                recorder.cache.index = None;
            }
            recorder.doomed.push_back((recorder.serial, Doomed::Buffer(evicted.buffer)));
        }
        let usage = vk::BufferUsageFlags::VERTEX_BUFFER | vk::BufferUsageFlags::INDEX_BUFFER;
        let buffer = device.buffer(size as u64, usage)?;
        unsafe { std::ptr::copy_nonoverlapping(array.as_ptr(), buffer.mapped, len) };
        let handle = buffer.buffer;
        self.slabs.push(VkResidentSlab { buffer, filled: len });
        self.buffers.insert(key, (handle, 0, array.clone(), draws));
        self.bytes += size;
        Ok((handle, 0))
    }

    fn purge(&mut self, recorder: &mut Recorder) {
        self.buffers.clear();
        self.bytes = 0;
        for slab in self.slabs.drain(..) {
            let handle = slab.buffer.buffer;
            for slot in &mut recorder.cache.vertices {
                if slot.is_some_and(|(buf, ..)| buf == handle) {
                    *slot = None;
                }
            }
            if recorder.cache.index.is_some_and(|(buf, _)| buf == handle) {
                recorder.cache.index = None;
            }
            recorder.doomed.push_back((recorder.serial, Doomed::Buffer(slab.buffer)));
        }
    }

    fn destroy(&mut self, device: &Device) {
        self.buffers.clear();
        self.bytes = 0;
        for slab in self.slabs.drain(..) {
            device.destroy_buffer(&slab.buffer);
        }
    }
}

#[derive(Default)]
struct Cache {
    viewport: Option<[u32; 6]>,
    scissor: Option<[i32; 4]>,
    constant: Option<[u32; 4]>,
    depth: Option<(bool, i32, bool)>,
    stencil: Option<(u32, u32, bool)>,
    stencil_off: bool,
    cull: Option<u32>,
    images: [Option<(vk::ImageView, vk::Sampler)>; 7],
    shadow: Option<vk::ImageView>,
    buffers: [Option<(vk::Buffer, u64, u64)>; 3],
    vertices: [Option<(vk::Buffer, u64, u64)>; 16],
    index: Option<(vk::Buffer, bool)>,
    /// the vertex program's and the draw's constants pushed last, by hash
    pushed: [Option<u64>; 2],
}

impl Recorder {
    fn new(device: &Device) -> Result<Recorder, String> {
        let info = vk::CommandPoolCreateInfo::default().queue_family_index(device.family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        let pool = unsafe { device.device.create_command_pool(&info, None) }.map_err(vk_error("create a command pool"))?;
        let clock = if device.caps.sync_files { device.sync_semaphore().ok().map(|semaphore| Clock { semaphore, free: 0 }) } else { None };
        let mut recorder = Recorder { pool, clock, timed: VecDeque::new(), command: vk::CommandBuffer::null(), serial: 1, done: 0, flying: VecDeque::new(), spare: Vec::new(), doomed: VecDeque::new(), pass: None, pass_area: vk::Rect2D::default(), pass_depth_ro: false, pass_promoted: None, pass_used_depth: false, pipeline: vk::Pipeline::null(), cache: Cache::default(), recorded: 0, stand_in: 0 };
        recorder.begin(device)?;
        Ok(recorder)
    }

    fn begin(&mut self, device: &Device) -> Result<(), String> {
        let command = match self.spare.pop() {
            Some(command) => command,
            None => {
                let info = vk::CommandBufferAllocateInfo::default().command_pool(self.pool).level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1);
                unsafe { device.device.allocate_command_buffers(&info) }.map_err(vk_error("allocate a command buffer"))?[0]
            }
        };
        let info = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        unsafe { device.device.begin_command_buffer(command, &info) }.map_err(vk_error("begin a command buffer"))?;
        self.command = command;
        self.pipeline = vk::Pipeline::null();
        self.cache = Cache::default();
        Ok(())
    }

    fn end_pass(&mut self, device: &Device) -> Option<(NonZeroU32, NonZeroU32)> {
        if self.pass.take().is_some() {
            self.pass_depth_ro = false;
            let wasted = self.pass_promoted.take().filter(|_| !self.pass_used_depth);
            self.pass_used_depth = false;
            unsafe { device.device.cmd_end_render_pass(self.command) };
            wasted
        } else {
            self.pass_promoted = None;
            self.pass_used_depth = false;
            None
        }
    }

    fn submit(&mut self, device: &Device) -> Result<(), String> {
        self.submit_with(device, None, None)
    }

    /// the commands so far, after GL signals `wait` where there is one, and
    /// signalling `signal` for GL when done.
    fn submit_with(&mut self, device: &Device, wait: Option<vk::Semaphore>, signal: Option<vk::Semaphore>) -> Result<(), String> {
        self.end_pass(device);
        unsafe {
            device.device.end_command_buffer(self.command).map_err(vk_error("end a command buffer"))?;
            let fence = device.device.create_fence(&vk::FenceCreateInfo::default(), None).map_err(vk_error("create a fence"))?;
            let signals: Vec<_> = signal.into_iter().chain(self.clock.as_ref().map(|clock| clock.semaphore)).collect();
            let (commands, waits, stages, now) = ([self.command], wait.as_slice(), [vk::PipelineStageFlags::TRANSFER], Clock::now());
            let submit = [vk::SubmitInfo::default().command_buffers(&commands).wait_semaphores(waits).wait_dst_stage_mask(&stages[..waits.len()]).signal_semaphores(&signals)];
            if let Err(error) = device.device.queue_submit(device.queue, &submit, fence) {
                device.device.destroy_fence(fence, None);
                return Err(vk_error("submit commands")(error));
            }
            self.flying.push_back((self.serial, fence, self.command));
            if let Some(clock) = &self.clock {
                match device.sync_file(clock.semaphore) {
                    // SAFETY: exported just now, no one else's
                    Ok(file) if file >= 0 => self.timed.push_back((self.serial, (now, std::os::fd::FromRawFd::from_raw_fd(file)))),
                    Ok(_) => {}
                    Err(error) => {
                        log::warn!("the GPU's work goes untimed, {error}");
                        let semaphore = clock.semaphore;
                        self.doomed.push_back((self.serial, Doomed::Semaphore(semaphore)));
                        self.clock = None;
                    }
                }
            }
        }
        self.serial += 1;
        (self.recorded, self.stand_in) = (0, 0);
        self.retire(device, 0)?;
        self.begin(device)
    }

    fn retire(&mut self, device: &Device, until: u64) -> Result<(), String> {
        while let Some(&(serial, fence, command)) = self.flying.front() {
            unsafe {
                if !device.device.get_fence_status(fence).unwrap_or(false) {
                    if serial > until {
                        break;
                    }
                    device.finish(fence).map_err(vk_error("wait for the GPU"))?;
                }
                device.device.destroy_fence(fence, None);
                device.device.reset_command_buffer(command, vk::CommandBufferResetFlags::empty()).map_err(vk_error("reset a command buffer"))?;
            }
            self.spare.push(command);
            self.done = serial;
            self.flying.pop_front();
            if let (Some(clock), Some((_, timed))) = (&mut self.clock, self.timed.pop_front_if(|(at, _)| *at <= serial)) {
                clock.done(timed);
            }
        }
        while self.doomed.front().is_some_and(|&(serial, _)| serial <= self.done) {
            if let Some((_, doomed)) = self.doomed.pop_front() {
                doomed.destroy(device);
            }
        }
        Ok(())
    }

    fn wait(&mut self, device: &Device, serial: u64) -> Result<(), String> {
        if serial >= self.serial {
            self.submit(device)?;
        }
        self.retire(device, serial)
    }
}

struct VkRing {
    buffer: Buffer,
    usage: vk::BufferUsageFlags,
    offset: usize,
    align: usize,
    laps: u64,
    serials: [u64; 4],
}

impl VkRing {
    /// whether what went in at `at` on lap `laps` can be used again: only in
    /// the quarter being filled. further back it held its quarter, and the ring
    /// grew without end
    fn holds(&self, laps: u64, at: usize) -> bool {
        let quarter = self.buffer.size as usize / 4;
        laps == self.laps && at / quarter == self.offset.saturating_sub(1) / quarter
    }

    fn new(device: &Device, size: usize, usage: vk::BufferUsageFlags, align: usize) -> Result<VkRing, String> {
        Ok(VkRing { buffer: device.buffer(size as u64, usage)?, usage, offset: 0, align, laps: 0, serials: [0; 4] })
    }

    fn push(&mut self, device: &Device, recorder: &mut Recorder, bytes: &[u8], align: usize) -> Result<usize, String> {
        let size = self.buffer.size as usize;
        let quarter = size / 4;
        let align = align.max(self.align);
        if bytes.is_empty() {
            return Err(format!("{} bytes for a ring of {size}", bytes.len()));
        }
        // more than a quarter: a ring that holds it, the old one kept for
        // the commands that read it
        if bytes.len() + align > quarter {
            let bigger = device.buffer(((bytes.len() + align) * 4).next_power_of_two() as u64, self.usage)?;
            recorder.doomed.push_back((recorder.serial, Doomed::Buffer(std::mem::replace(&mut self.buffer, bigger))));
            (self.offset, self.laps, self.serials) = (0, self.laps + 1, [0; 4]);
            return self.push(device, recorder, bytes, align);
        }
        let mut at = self.offset.next_multiple_of(align);
        if at / quarter != (at + bytes.len() - 1) / quarter {
            at = ((at / quarter + 1) * quarter).next_multiple_of(align);
        }
        if at + bytes.len() > size {
            at = 0;
            self.laps += 1;
        }
        let (open, next) = (self.offset.saturating_sub(1) / quarter, at / quarter);
        if next != open {
            self.serials[open] = recorder.serial;
            if self.serials[next] >= recorder.serial {
                let bigger = device.buffer(size as u64 * 2, self.usage)?;
                recorder.doomed.push_back((recorder.serial, Doomed::Buffer(std::mem::replace(&mut self.buffer, bigger))));
                (self.offset, self.laps, self.serials) = (0, self.laps + 1, [0; 4]);
                return self.push(device, recorder, bytes, align);
            }
            recorder.wait(device, self.serials[next])?;
        }
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.buffer.mapped.add(at), bytes.len()) };
        self.offset = at + bytes.len();
        Ok(at)
    }
}

pub(super) struct VkExec {
    pub(super) device: std::sync::Arc<Device>,
    layout: Layout,
    recorder: Recorder,
    images: Slab<Image>,
    targets: Slab<Target>,
    samplers: Slab<vk::Sampler>,
    programs: Slab<Program>,
    /// a stage's module and the programs using it, by its source
    modules: HashMap<u64, (vk::ShaderModule, u32)>,
    passes: HashMap<(Option<vk::Format>, Option<vk::Format>), vk::RenderPass>,
    /// the same passes starting with the colour or depth cleared
    resident: VkResident,
    /// render passes by their base, the load op of color and depth (0 load, 1
    /// clear, 2 don't care) and whether depth is only read.
    clearing: HashMap<(vk::RenderPass, [u8; 2], bool), vk::RenderPass>,
    /// Most recent depth texture paired with a given color texture.
    partner_depth: HashMap<NonZeroU32, NonZeroU32>,
    /// Color textures whose last non-clearing pass ran without depth.
    prev_color_only: HashMap<NonZeroU32, bool>,
    /// (color, depth) pairs proven to alternate color-only -> color+depth; promote directly.
    promote_depth: std::collections::HashSet<(NonZeroU32, NonZeroU32)>,
    promote_balance: HashMap<(NonZeroU32, NonZeroU32), i16>,
    no_tight_area: std::collections::HashSet<(Option<NonZeroU32>, Option<NonZeroU32>)>,
    no_depth_ro: std::collections::HashSet<(Option<NonZeroU32>, Option<NonZeroU32>)>,

    /// draws into other targets than the open pass's, waiting for it to end,
    /// with the textures they draw into and those they sample by target
    held: Vec<DrawJob>,
    held_targets: Vec<(NonZeroU32, NonZeroU32)>,
    held_sources: Vec<(NonZeroU32, NonZeroU32)>,
    /// the pipelines kept for the next start, this run's and earlier ones',
    /// and the file they go in
    kept: rustc_hash::FxHashSet<u64>,
    kept_at: Option<std::path::PathBuf>,
    vertices: VkRing,
    uniforms: VkRing,
    shading: VkRing,
    inputs: VkRing,
    indices: VkRing,
    tables: VkRing,
    tables_at: usize,
    last_uniforms: Option<(u64, u64, usize)>,
    last_shading: Option<(u64, u64, usize)>,
    table_sets: rustc_hash::FxHashMap<u64, (u64, usize)>,
    clears: Vec<(NonZeroU32, Kind, Vec<u8>)>,
    current: [[f32; 4]; 16],
    current_at: [Option<(u64, usize)>; 16],
    nearest: vk::Sampler,
    readback: Option<Buffer>,
    /// buffers of screens read back, for the next
    spare: Vec<Buffer>,
    staging: VkRing,
    computes: Slab<Compute>,
    compute_layout: Option<Layout>,
    /// what copies are drawn with: the vertex shader, and a pass that does
    /// not load what the target held where they go
    /// Opaque shadows: hardware TBDR D32_SFLOAT shadow depth buffer and resolve pipelines
    shadow_d32_buf: Option<ShadowD32Buf>,
    shadow_d32_active: Option<ShadowD32Active>,
    shadow_d32_paint_clear: Option<Paint>,
    shadow_d32_paint_merge: Option<Paint>,
    painter: Option<(vk::ShaderModule, vk::RenderPass)>,
    /// display transfers' shaders by scale, flip and formats
    transfers: HashMap<[i32; 5], glow::Program>,
    /// float depth packed into bytes on the GPU, and where, by size
    depth_reader: Option<(glow::Program, HashMap<(u32, u32), glow::Texture>)>,
    /// the top and bottom screens' images GL shows, and the semaphores
    /// saying a copy is in and GL is done with it
    shared: [Option<(Image, vk::Semaphore, vk::Semaphore)>; 2],
    /// on Android, the hardware buffers the shared images are in
    #[cfg(target_os = "android")]
    buffers: [Option<vulkan::HardwareBuffer>; 2],
    /// formats and whether the device blits them
    blits: Vec<(vk::Format, bool)>,
    /// SCALE_COLOR_COMPUTE_SOURCE and SCALE_DEPTH_COMPUTE_SOURCE, and the
    /// buffer they write for a copy into an image that can't be blitted into
    scalers: Option<[glow::Program; 2]>,
    scratch: Option<Buffer>,
}

/// what GL needs to take in a screen's shared image: its memory's size and
/// file descriptor, its size in pixels, the semaphores' descriptors.
pub(super) struct Exported {
    pub(super) memory: (u64, i32),
    pub(super) extent: (u32, u32),
    pub(super) ready: i32,
    pub(super) done: i32,
}

struct Compute {
    module: vk::ShaderModule,
    pipeline: vk::Pipeline,
    /// each push constant's name, offset and ints
    constants: Vec<(String, usize, usize)>,
    /// the same drawn
    paint: Option<Paint>,
}

static PAINTS_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) fn paints_enabled() -> bool {
    PAINTS_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

struct ShadowD32Buf {
    extent: (u32, u32),
    d32_backing: NonZeroU32,
    copy_backing: Option<NonZeroU32>,
    pass_load: vk::RenderPass,
    pass_clear: vk::RenderPass,
    fb: vk::Framebuffer,
}

struct ShadowD32Active {
    target: NonZeroU32,
    extent: (u32, u32),
    clear_px: Option<[u8; 4]>,
}

const SHADOW_D32_RESOLVE_CLEAR_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
layout(location = 0) out vec4 painted;
layout(binding = 2) uniform highp texture2D d32_tex;
layout(binding = 4) uniform sampler nearest;
uniform int kept_init;
uniform int light_init;
void main() {
    float df = texelFetch(sampler2D(d32_tex, nearest), ivec2(gl_FragCoord.xy), 0).r;
    uint d = uint(df * 16777215.0);
    uint out_d = min(d, uint(kept_init));
    painted = vec4(
        float((out_d >> 16u) & 255u) / 255.0,
        float((out_d >> 8u) & 255u) / 255.0,
        float(out_d & 255u) / 255.0,
        float(uint(light_init) & 255u) / 255.0
    );
}
"#;

const SHADOW_D32_RESOLVE_MERGE_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
layout(location = 0) out vec4 painted;
layout(binding = 2) uniform highp texture2D d32_tex;
layout(binding = 3) uniform highp texture2D prev_tex;
layout(binding = 4) uniform sampler nearest;
void main() {
    ivec2 pos = ivec2(gl_FragCoord.xy);
    float df = texelFetch(sampler2D(d32_tex, nearest), pos, 0).r;
    vec4 prev = texelFetch(sampler2D(prev_tex, nearest), pos, 0);
    uint d = uint(df * 16777215.0);
    uvec3 pb = uvec3(prev.rgb * 255.0 + 0.5);
    uint kept_init = (pb.r << 16u) | (pb.g << 8u) | pb.b;
    if (d < kept_init) {
        painted = vec4(
            float((d >> 16u) & 255u) / 255.0,
            float((d >> 8u) & 255u) / 255.0,
            float(d & 255u) / 255.0,
            prev.a
        );
    } else {
        painted = prev;
    }
}
"#;

struct Paint {
    fragment: vk::ShaderModule,
    pipeline: vk::Pipeline,
    constants: Vec<(String, usize, usize)>,
}

const PAINT_VERTEX_SOURCE: &str = "#version 450
void main() {
    gl_Position = vec4(gl_VertexIndex == 1 ? 3.0 : -1.0, gl_VertexIndex == 2 ? 3.0 : -1.0, 0.0, 1.0);
}
";

/// COPY_COLOR_SOURCE as a compute shader, for a drawn texture's copy.
pub(super) const COPY_COMPUTE_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
precision highp image2D;
layout(local_size_x = 8, local_size_y = 8) in;
layout(binding = 0, rgba8) uniform readonly image2D source;
layout(binding = 1, rgba8) uniform writeonly image2D target;
uniform ivec2 size;
uniform int base;
uniform int opaque;
uniform ivec2 levels_rg;
uniform ivec2 levels_ba;
void main() {
    ivec2 at = ivec2(gl_GlobalInvocationID.xy);
    if (at.x >= size.x || at.y >= size.y) {
        return;
    }
    vec4 levels = vec4(ivec4(levels_rg, levels_ba));
    vec4 texel = imageLoad(source, ivec2(at.x, clamp(base - at.y, 0, imageSize(source).y - 1)));
    texel = floor(round(texel * 255.0) * (levels + 1.0) / 256.0) / levels;
    imageStore(target, at, opaque != 0 ? vec4(texel.rgb, 1.0) : texel);
}
"#;

/// COPY_DEPTH_SOURCE and COPY_STENCIL_SOURCE as one compute shader.
pub(super) const COPY_DEPTH_COMPUTE_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
layout(local_size_x = 8, local_size_y = 8) in;
layout(binding = 1, rgba8) uniform writeonly image2D target;
layout(binding = 2) uniform highp texture2D depth;
layout(binding = 3) uniform highp utexture2D stencil;
layout(binding = 4) uniform sampler nearest;
uniform ivec2 size;
uniform int base;
uniform int with_stencil;
void main() {
    ivec2 at = ivec2(gl_GlobalInvocationID.xy);
    if (at.x >= size.x || at.y >= size.y) {
        return;
    }
    ivec2 from = ivec2(at.x, base - at.y);
    uint value = uint(round(texelFetch(sampler2D(depth, nearest), from, 0).r * 16777215.0));
    vec3 bytes = vec3(float(value >> 16), float((value >> 8) & 255u), float(value & 255u)) / 255.0;
    float s = float(texelFetch(usampler2D(stencil, nearest), from, 0).r) / 255.0;
    imageStore(target, at, with_stencil != 0 ? vec4(s, bytes) : vec4(bytes, 1.0));
}
"#;

/// a rectangle of a colour image scaled, the nearest texel, into words as a
/// copy into an image takes them.
pub(super) const SCALE_COLOR_COMPUTE_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
layout(local_size_x = 64) in;
layout(binding = 2) uniform highp texture2D color;
layout(binding = 4) uniform sampler nearest;
layout(std430, set = 0, binding = 5) buffer Scaled {
    uint words[];
};
uniform ivec4 source;
uniform ivec2 size;
uniform int across;
void main() {
    int i = int(gl_GlobalInvocationID.y) * across + int(gl_GlobalInvocationID.x);
    if (i >= size.x * size.y) {
        return;
    }
    ivec2 at = ivec2(i % size.x, i / size.x);
    words[i] = packUnorm4x8(texelFetch(sampler2D(color, nearest), source.xy + (at * 2 + 1) * source.zw / (size * 2), 0));
}
"#;

/// SCALE_COLOR_COMPUTE_SOURCE for depth: the depths, then the stencil a
/// byte a texel, four texels a go.
pub(super) const SCALE_DEPTH_COMPUTE_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
layout(local_size_x = 64) in;
layout(binding = 2) uniform highp texture2D depth;
layout(binding = 3) uniform highp utexture2D stencil;
layout(binding = 4) uniform sampler nearest;
layout(std430, set = 0, binding = 5) buffer Scaled {
    uint words[];
};
uniform ivec4 source;
uniform ivec2 size;
uniform int across;
uniform int float_depth;
void main() {
    int first = (int(gl_GlobalInvocationID.y) * across + int(gl_GlobalInvocationID.x)) * 4;
    int count = size.x * size.y;
    if (first >= count) {
        return;
    }
    uint stencils = 0u;
    for (int k = 0; k < 4; k++) {
        int i = first + k;
        if (i >= count) {
            break;
        }
        ivec2 at = ivec2(i % size.x, i / size.x);
        ivec2 from = source.xy + (at * 2 + 1) * source.zw / (size * 2);
        float d = texelFetch(sampler2D(depth, nearest), from, 0).r;
        words[i] = float_depth != 0 ? floatBitsToUint(d) : uint(round(clamp(d, 0.0, 1.0) * 16777215.0));
        stencils |= (texelFetch(usampler2D(stencil, nearest), from, 0).r & 255u) << uint(8 * k);
    }
    words[count + first / 4] = stencils;
}
"#;

pub(super) const READ_DEPTH_COMPUTE_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
layout(local_size_x = 8, local_size_y = 8) in;
layout(binding = 1, rgba8) uniform writeonly image2D target;
layout(binding = 2) uniform highp texture2D depth;
layout(binding = 3) uniform highp utexture2D stencil;
layout(binding = 4) uniform sampler nearest;
uniform ivec2 size;
void main() {
    ivec2 at = ivec2(gl_GlobalInvocationID.xy);
    if (at.x >= size.x || at.y >= size.y) {
        return;
    }
    float x = clamp(texelFetch(sampler2D(depth, nearest), at, 0).r, 0.0, 1.0) * 16777215.0;
    uint value = uint(x);
    value += x - float(value) >= 0.5 ? 1u : 0u;
    float s = float(texelFetch(usampler2D(stencil, nearest), at, 0).r);
    imageStore(target, at, vec4(float(value & 255u), float((value >> 8) & 255u), float(value >> 16), s) / 255.0);
}
"#;

/// a GL compute shader as Vulkan's: its loose int and ivec2 uniforms push constants.
fn vulkan_compute(gl: &str) -> (String, Vec<(String, usize, usize)>) {
    let (mut out, mut block, mut constants, mut offset) = (String::new(), String::new(), Vec::new(), 0);
    for line in vulkan_glsl(gl).lines() {
        if let Some((ty, name)) = line.strip_prefix("uniform ").and_then(|rest| rest.strip_suffix(';')?.split_once(' ')).filter(|(ty, _)| matches!(*ty, "int" | "ivec2" | "ivec4")) {
            let ints = match ty {
                "int" => 1,
                "ivec2" => 2,
                _ => 4,
            };
            offset = (offset as usize).next_multiple_of(ints * 4);
            constants.push((name.to_owned(), offset, ints));
            offset += ints * 4;
            block += &format!("    {ty} {name};\n");
            continue;
        }
        out += &line.replace("layout(binding = ", "layout(set = 0, binding = ");
        out.push('\n');
    }
    let at = out.find("layout(local_size").or_else(|| out.find("layout(location = 0) out")).and_then(|at| Some(at + out[at..].find('\n')? + 1)).unwrap_or(0);
    if !block.is_empty() {
        out.insert_str(at, &format!("layout(push_constant) uniform Push {{\n{block}}};\n"));
    }
    (out, constants)
}

/// a compute shader that writes each pixel of its target once as a fragment
/// shader, none where it writes anything else.
fn painted(gl: &str) -> Option<String> {
    // a call's start, its arguments' and its end past the bracket
    let call = |text: &str, name: &str| {
        let start = text.find(name)?;
        let (mut depth, mut at, mut commas) = (1, start + name.len(), Vec::new());
        while depth > 0 {
            match text.as_bytes().get(at)? {
                b'(' => depth += 1,
                b')' => depth -= 1,
                b',' if depth == 1 => commas.push(at),
                _ => {}
            }
            at += 1;
        }
        Some((start, commas, at))
    };
    let target = "layout(binding = 1, rgba8) uniform writeonly image2D target;\n";
    let group = "layout(local_size_x = 8, local_size_y = 8) in;";
    if !gl.contains(target) || !gl.contains(group) || gl.contains(" buffer ") || gl.matches("imageStore(target, ").count() != 1 {
        return None;
    }
    let mut out = gl
        .replace(target, "")
        .replace(group, "layout(location = 0) out vec4 painted;\nuniform int paint_first;")
        .replace("layout(binding = 0, rgba8) uniform readonly image2D source;", "layout(binding = 2) uniform highp texture2D source;\nlayout(binding = 4) uniform sampler nearest;")
        .replace("imageSize(source)", "textureSize(sampler2D(source, nearest), 0)");
    let (start, commas, end) = call(&out, "imageStore(")?;
    let (place, value) = (out[commas[0]..*commas.get(1)?].to_owned(), out[commas[1] + 1..end - 1].to_owned());
    out.replace_range(start..end, &format!("painted ={value}"));
    // the target's rows upside down, its first at the bottom
    let left = if place.contains("target_column") { " - target_column" } else { "" };
    let at = if place.contains(" - ") { format!("ivec2(int(gl_FragCoord.x){left}, paint_first - int(gl_FragCoord.y))") } else { "ivec2(gl_FragCoord.xy)".to_owned() };
    out = out.replace("ivec2(gl_GlobalInvocationID.xy)", &at);
    while let Some((start, commas, end)) = call(&out, "imageLoad(") {
        let place = out[commas[0] + 1..end - 1].to_owned();
        out.replace_range(start..end, &format!("texelFetch(sampler2D(source, nearest),{place}, 0)"));
    }
    Some(out)
}

/// a compute shader's push constants, its ints by name.
fn push_constants(constants: &[(String, usize, usize)], values: &[(&str, &[i32])]) -> Result<Vec<u8>, String> {
    let mut words = [0i32; 32];
    for &(name, value) in values {
        // a transfer's filled in are gone from its constants
        let Some((_, offset, ints)) = constants.iter().find(|(known, ..)| known == name) else { continue };
        let ints = value.len().min(*ints);
        words[offset / 4..offset / 4 + ints].copy_from_slice(&value[..ints]);
    }
    Ok(words.iter().flat_map(|word| word.to_le_bytes()).collect())
}

fn attribute_format(key: u8) -> vk::Format {
    use vk::Format as F;
    let count = (key & 0xF).clamp(1, 4) as usize - 1;
    let scaled = vulkan::SCALED.load(std::sync::atomic::Ordering::Relaxed);
    match key >> 4 {
        kind @ 0..=2 if scaled => vulkan::SCALED_FORMATS[kind as usize][count],
        // threes as fours, a format every driver has: the shader leaves the fourth out
        0 | 1 => [F::R8_UNORM, F::R8G8_UNORM, F::R8G8B8A8_UNORM, F::R8G8B8A8_UNORM][count],
        2 => [F::R16_UNORM, F::R16G16_UNORM, F::R16G16B16A16_UNORM, F::R16G16B16A16_UNORM][count],
        _ => [F::R32_SFLOAT, F::R32G32_SFLOAT, F::R32G32B32_SFLOAT, F::R32G32B32A32_SFLOAT][count],
    }
}

fn clear_value(kind: Kind, pixel: &[u8]) -> (vk::ImageAspectFlags, vk::ClearValue) {
    match kind {
        Kind::Color(format) => {
            let rgba = format.decode(pixel).map(|c| c as f32 / 255.0);
            (vk::ImageAspectFlags::COLOR, vk::ClearValue { color: vk::ClearColorValue { float32: rgba } })
        }
        Kind::Depth(sample) => {
            let (depth, stencil) = match sample {
                2 => (((u16::from_le_bytes([pixel[0], pixel[1]]) as u64 * 0xFF_FFFF + 0x7FFF) / 0xFFFF) as u32, 0),
                3 => (u32::from_le_bytes([pixel[0], pixel[1], pixel[2], 0]), 0),
                _ => (u32::from_le_bytes([pixel[0], pixel[1], pixel[2], 0]), pixel[3] as u32),
            };
            let value = vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue { depth: depth as f32 / 16_777_215.0, stencil } };
            (vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL, value)
        }
    }
}

fn gl_format(device: &Device, internal: u32) -> Result<vk::Format, String> {
    Ok(match internal {
        glow::RGBA8 => vk::Format::R8G8B8A8_UNORM,
        glow::DEPTH24_STENCIL8 => device.depth_format(),
        glow::RGB565 => vk::Format::R5G6B5_UNORM_PACK16,
        glow::RGB5_A1 => vk::Format::R5G5B5A1_UNORM_PACK16,
        glow::RGBA4 => vk::Format::R4G4B4A4_UNORM_PACK16,
        glow::R8 => vk::Format::R8_UNORM,
        glow::RG8 => vk::Format::R8G8_UNORM,
        glow::COMPRESSED_RGB8_ETC2 => vk::Format::ETC2_R8G8B8_UNORM_BLOCK,
        _ => return Err(format!("no Vulkan format for GL's {internal:#x}")),
    })
}

/// GL's swizzle as a view's, red and blue swapped for a format stored the other way round.
fn gl_swizzle(swizzle: Option<[u32; 4]>, swapped: bool) -> vk::ComponentMapping {
    let one = |source| match source {
        glow::RED if swapped => vk::ComponentSwizzle::B,
        glow::BLUE if swapped => vk::ComponentSwizzle::R,
        glow::RED => vk::ComponentSwizzle::R,
        glow::GREEN => vk::ComponentSwizzle::G,
        glow::BLUE => vk::ComponentSwizzle::B,
        glow::ALPHA => vk::ComponentSwizzle::A,
        glow::ZERO => vk::ComponentSwizzle::ZERO,
        _ => vk::ComponentSwizzle::ONE,
    };
    match swizzle {
        None if !swapped => vk::ComponentMapping::default(),
        _ => {
            let [r, g, b, a] = swizzle.unwrap_or([glow::RED, glow::GREEN, glow::BLUE, glow::ALPHA]);
            vk::ComponentMapping { r: one(r), g: one(g), b: one(b), a: one(a) }
        }
    }
}

pub(super) static VULKAN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    static VK: std::cell::RefCell<Option<VkExec>> = const { std::cell::RefCell::new(None) };
}

/// whether the draws go through Vulkan, fixed at start.
pub(super) fn vulkan() -> bool {
    VULKAN.load(std::sync::atomic::Ordering::Relaxed)
}

/// the executor, on the GL thread, which runs every GPU op.
/// what the translation to SPIR-V is made of: saved modules from another go
const TRANSLATOR: u64 = {
    const fn mix(mut hash: u64, bytes: &[u8]) -> u64 {
        let mut at = 0;
        while at < bytes.len() {
            hash = (hash ^ bytes[at] as u64).wrapping_mul(0x0100_0000_01b3);
            at += 1;
        }
        hash
    }
    mix(mix(mix(0xcbf2_9ce4_8422_2325, concat!("packed ", env!("CARGO_PKG_VERSION")).as_bytes()), include_bytes!("sources.rs")), include_bytes!("../vulkan.rs"))
};

/// the saved modules' folder, those of other translations let go of once
pub(super) fn spirv_dir() -> Option<&'static std::path::Path> {
    static DIR: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let parent = programs::cache_dir()?.join("spirv");
        let name = format!("{:016x}", TRANSLATOR ^ vulkan::PUSHES.load(std::sync::atomic::Ordering::Relaxed) as u64 ^ (vulkan::GL_DEPTH.load(std::sync::atomic::Ordering::Relaxed) as u64) << 1 ^ (vulkan::SCALED.load(std::sync::atomic::Ordering::Relaxed) as u64) << 2);
        for entry in std::fs::read_dir(&parent).into_iter().flatten().flatten() {
            let old = entry.file_name();
            if old.len() == 16 && old != name.as_str() && old.to_str().is_some_and(|old| old.bytes().all(|b| b.is_ascii_hexdigit())) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
        let dir = parent.join(name);
        std::fs::create_dir_all(&dir).ok()?;
        Some(dir)
    })
    .as_deref()
}

/// the driver's name, hashed.
static DRIVER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// where it's noted that the driver has built a program's shaders, for a list
/// that changed not to have it build them all again.
pub(super) fn warmed_path(fingerprint: u64) -> Option<std::path::PathBuf> {
    Some(spirv_dir()?.join(format!("{:016x}.warm", fingerprint ^ DRIVER.load(std::sync::atomic::Ordering::Relaxed))))
}

fn saved_spirv(path: &std::path::Path) -> Option<Vec<u32>> {
    Some(packed::read(path)?.chunks_exact(4).map(|word| u32::from_le_bytes([word[0], word[1], word[2], word[3]])).collect())
}

/// a stage's SPIR-V, saved by its key for the next time
fn spirv(key: u64, stage: naga::ShaderStage, source: &str) -> Result<Vec<u32>, String> {
    kept_spirv(key, || vulkan::spirv(stage, &vulkan_glsl(source)))
}

/// the same for the renderer's own copies and fills, written for Vulkan
fn helper_spirv(stage: naga::ShaderStage, source: &str) -> Result<Vec<u32>, String> {
    kept_spirv(source_hash(&["helper", source]), || vulkan::spirv(stage, source))
}

fn kept_spirv(key: u64, make: impl FnOnce() -> Result<Vec<u32>, String>) -> Result<Vec<u32>, String> {
    let path = spirv_dir().map(|dir| dir.join(format!("{key:016x}.spv")));
    if let Some(words) = path.as_deref().and_then(saved_spirv) {
        return Ok(words);
    }
    let words = make()?;
    if let Some(path) = &path {
        packed::write(path, &words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<u8>>());
    }
    Ok(words)
}

/// a program's stages, vertex then fragment, with their keys
fn stages<'a>(vertex: &'a str, fragment: &'a str) -> [(u64, naga::ShaderStage, &'a str); 2] {
    [(source_hash(&["vertex", vertex]), naga::ShaderStage::Vertex, vertex), (source_hash(&["fragment", fragment]), naga::ShaderStage::Fragment, fragment)]
}

/// how many vertex inputs a program's source takes
fn inputs_of(vertex: &str) -> usize {
    vertex.lines().filter_map(|line| line.strip_prefix("layout(location = ")?.split_once(") in ")).filter_map(|(location, _)| location.parse::<usize>().ok()).max().map_or(0, |last| last + 1).min(16)
}

/// what the compiler threads build programs with: the driver compiles with
/// the pipeline, a draw's own comes quick once another had its shaders
pub(super) struct Maker {
    device: std::sync::Arc<Device>,
    layout: Layout,
    pass: vk::RenderPass,
    /// the last ones made: Mesa shares a living pipeline's shaders, and
    /// writes them to its disk cache later than a draw may ask for them
    made: std::sync::Mutex<std::collections::VecDeque<vk::Pipeline>>,
}

impl Maker {
    /// a program's SPIR-V saved and, where the game is about to draw with it,
    /// a pipeline of it made, which leaves its shaders compiled
    pub(super) fn make(&self, vertex: &str, fragment: &str, drawn: bool) -> Result<(), String> {
        let device = &self.device.device;
        let mut modules = Vec::with_capacity(2);
        let mut made = Ok(());
        for (key, stage, source) in stages(vertex, fragment) {
            match spirv(key, stage, source).and_then(|words| self.device.module(&words)) {
                Ok(module) => modules.push(module),
                Err(error) => made = made.and(Err(error)),
            }
        }
        if let (&[vertex_module, fragment_module], true) = (modules.as_slice(), drawn) {
            let (bindings, attributes) = shaded_input(&ANY_INPUT[..inputs_of(vertex)]);
            let baked = Baked { blend: None, color_mask: 0xF, depth_only: false };
            made = self.device.pipeline(self.device.cache, &self.layout, self.pass, vertex_module, fragment_module, baked, (&bindings, &attributes, ANY_INPUT)).map(|pipeline| {
                let mut kept = self.made.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                kept.push_back(pipeline);
                if kept.len() > 64 {
                    kept.pop_front().into_iter().for_each(|oldest| self.device.destroy_pipeline(oldest));
                }
            });
        }
        modules.into_iter().for_each(|module| unsafe { device.destroy_shader_module(module, None) });
        made
    }
}

impl Drop for Maker {
    fn drop(&mut self) {
        unsafe {
            let made = self.made.get_mut().unwrap_or_else(|poisoned| poisoned.into_inner());
            made.drain(..).for_each(|pipeline| self.device.destroy_pipeline(pipeline));
            self.device.device.destroy_render_pass(self.pass, None);
            self.device.device.destroy_pipeline_layout(self.layout.pipeline, None);
            self.device.device.destroy_descriptor_set_layout(self.layout.set, None);
        }
    }
}

fn keep_pipeline(path: &std::path::Path, line: &str) {
    let written = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
        use std::io::Write;
        let new = !path.exists();
        std::fs::OpenOptions::new().create(true).append(true).open(path).and_then(|mut file| {
            if new {
                writeln!(file, "{PIPELINES_HEADER}")?;
            }
            writeln!(file, "{line}")
        })
    });
    if let Err(error) = written {
        log::warn!("could not keep a pipeline in {}, {error}", path.display());
    }
}

/// the threads that make pipelines before the game, all of four cores, two
/// of more left over
pub(super) fn warmers() -> usize {
    std::thread::available_parallelism().map_or(1, |cores| cores.get().saturating_sub(2).clamp(cores.get().min(4), 6))
}

/// everything but draws, after the draws held back.
pub(super) fn vk<R>(f: impl FnOnce(&mut VkExec) -> R) -> R {
    VK.with(|vk| {
        let mut vk = vk.borrow_mut();
        let vk = vk.as_mut().expect("the Vulkan executor, on the GL thread");
        if let Err(error) = vk.release().and_then(|_| vk.flush_shadow_d32()) {
            log::error!("Vulkan could not draw what it held back, {error}");
        }
        f(vk)
    })
}

/// a screen on its way back from the GPU, or into a display buffer.
pub(super) struct Read {
    staging: Option<Buffer>,
    extent: (u32, u32),
    serial: u64,
}

/// whether the GPU is past a read, the draws held back staying so.
pub(super) fn read_done(read: &Read) -> bool {
    VK.with(|vk| {
        let mut vk = vk.borrow_mut();
        let vk = vk.as_mut().expect("the Vulkan executor, on the GL thread");
        if vk.recorder.done < read.serial {
            if let Err(error) = vk.recorder.retire(&vk.device, 0) {
                log::error!("Vulkan could not look at the GPU's work, {error}");
                return true;
            }
        }
        vk.recorder.done >= read.serial
    })
}

/// a finished read's pixels, seen where the GPU left them.
pub(super) fn read_back<R>(read: Read, seen: impl FnOnce(&[u8], (u32, u32)) -> R) -> R {
    let size = (read.extent.0 * read.extent.1 * 4) as usize;
    let staging = read.staging.expect("a screen read back");
    VK.with(|vk| vk.borrow().as_ref().expect("the Vulkan executor, on the GL thread").device.seen(&staging));
    // SAFETY: the buffer is mapped, made for this size and the GPU past it
    let result = seen(unsafe { std::slice::from_raw_parts(staging.mapped, size) }, read.extent);
    VK.with(|vk| {
        let mut vk = vk.borrow_mut();
        let vk = vk.as_mut().expect("the Vulkan executor, on the GL thread");
        // three pictures' two screens, past that they are another size's
        if vk.spare.len() >= 6 {
            vk.device.destroy_buffer(&vk.spare.remove(0));
        }
        vk.spare.push(staging);
    });
    result
}

pub(super) fn draw(job: DrawJob) -> Result<(), String> {
    VK.with(|vk| vk.borrow_mut().as_mut().expect("the Vulkan executor, on the GL thread").draw(job))
}

pub(super) fn start() -> Result<(), String> {
    let exec = VkExec::new()?;
    log::info!("drawing through Vulkan on {}, depth {}", exec.device.name, if exec.device.caps.d24s8 { "d24s8" } else { "d32s8" });
    super::SHADOW_WRITES.store(exec.device.caps.fragment_stores, std::sync::atomic::Ordering::Relaxed);
    VK.with(|vk| *vk.borrow_mut() = Some(exec));
    VULKAN.store(true, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// a vertex layout to make a pipeline with before any draw's is known, four
/// floats a slot
const ANY_INPUT: [u8; 16] = [0x34; 16];

fn shaded_input(key: &[u8]) -> (Vec<vk::VertexInputBindingDescription>, Vec<vk::VertexInputAttributeDescription>) {
    let bindings = (0..key.len() as u32).map(|slot| vk::VertexInputBindingDescription::default().binding(slot).stride(0).input_rate(vk::VertexInputRate::VERTEX)).collect();
    let attributes = key.iter().enumerate().map(|(slot, &format)| vk::VertexInputAttributeDescription::default().location(slot as u32).binding(slot as u32).format(attribute_format(format)).offset(0)).collect();
    (bindings, attributes)
}

impl VkExec {
    pub(super) fn new() -> Result<VkExec, String> {
        let device = std::sync::Arc::new(Device::new()?);
        let limits = unsafe { device.instance.get_physical_device_properties(device.physical) }.limits;
        let uniform_align = limits.min_uniform_buffer_offset_alignment.max(16) as usize;
        let storage_align = limits.min_storage_buffer_offset_alignment.max(16) as usize;
        let layout = device.raster_layout()?;
        let mut recorder = Recorder::new(&device)?;
        let vertex_usage = vk::BufferUsageFlags::VERTEX_BUFFER;
        let vertices = VkRing::new(&device, 8 << 20, vertex_usage, 16)?;
        let uniforms = VkRing::new(&device, 2 << 20, vk::BufferUsageFlags::UNIFORM_BUFFER, uniform_align)?;
        let shading = VkRing::new(&device, 2 << 20, vk::BufferUsageFlags::UNIFORM_BUFFER, uniform_align)?;
        let inputs = VkRing::new(&device, 8 << 20, vertex_usage, 16)?;
        let indices = VkRing::new(&device, 2 << 20, vk::BufferUsageFlags::INDEX_BUFFER, 4)?;
        let mut tables = VkRing::new(&device, 8 << 20, vk::BufferUsageFlags::STORAGE_BUFFER, storage_align)?;
        let staging = VkRing::new(&device, 8 << 20, vk::BufferUsageFlags::TRANSFER_SRC, 4)?;
        let tables_at = tables.push(&device, &mut recorder, &vec![0; TABLES_SIZE], storage_align)?;
        let info = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::NEAREST)
            .min_filter(vk::Filter::NEAREST)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE);
        let nearest = unsafe { device.device.create_sampler(&info, None) }.map_err(vk_error("create a sampler"))?;
        PAINTS_ENABLED.store(device.paints, std::sync::atomic::Ordering::Relaxed);
        log::info!("drawing with Vulkan on {}, {} {:?}", device.name, device.driver, device.caps);
        Ok(VkExec {
            device,
            layout,
            recorder,
            images: Slab::default(),
            targets: Slab::default(),
            samplers: Slab::default(),
            programs: Slab::default(),
            modules: HashMap::new(),
            passes: HashMap::new(),
            clearing: HashMap::new(),
            partner_depth: HashMap::new(),
            prev_color_only: HashMap::new(),
            promote_depth: std::collections::HashSet::new(),
            promote_balance: HashMap::new(),
            no_tight_area: std::collections::HashSet::new(),
            no_depth_ro: std::collections::HashSet::new(),
            resident: VkResident::new(),
            held: Vec::new(),
            held_targets: Vec::new(),
            held_sources: Vec::new(),
            kept: Default::default(),
            kept_at: pipelines_path(),
            vertices,
            uniforms,
            shading,
            inputs,
            indices,
            tables,
            tables_at,
            last_uniforms: None,
            last_shading: None,
            table_sets: Default::default(),
            clears: Vec::new(),
            current: [[0.0, 0.0, 0.0, 1.0]; 16],
            current_at: [None; 16],
            nearest,
            readback: None,
            spare: Vec::new(),
            staging,
            computes: Slab::default(),
            compute_layout: None,
            painter: None,
            shadow_d32_buf: None,
            shadow_d32_active: None,
            shadow_d32_paint_clear: None,
            shadow_d32_paint_merge: None,
            transfers: HashMap::new(),
            depth_reader: None,
            shared: [None, None],
            #[cfg(target_os = "android")]
            buffers: [None, None],
            blits: Vec::new(),
            scalers: None,
            scratch: None,
        })
    }

    /// the longest side the device takes for an image, a framebuffer and
    /// the viewport.
    pub(super) fn largest(&self) -> u32 {
        self.device.largest
    }

    /// whether the GPU samples ETC1, a part of ETC2, itself.
    pub(super) fn samples_etc1(&self) -> bool {
        self.device.caps.etc2 && self.device.supports(vk::Format::ETC2_R8G8B8_UNORM_BLOCK, vk::FormatFeatureFlags::SAMPLED_IMAGE | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR | vk::FormatFeatureFlags::TRANSFER_DST)
    }

    pub(super) fn budget_mib(&self) -> Option<u64> {
        self.device.budget_mib()
    }

    pub(super) fn texture(&mut self, format: vk::Format, extent: (u32, u32)) -> Result<glow::Texture, String> {
        let id = self.reserve_texture();
        self.make_image(id, format, extent, 1, false, vk::ComponentMapping::default(), true)?;
        Ok(id)
    }

    pub(super) fn reserve_texture(&mut self) -> glow::Texture {
        glow::NativeTexture(self.images.reserve())
    }

    pub(super) fn reserve_framebuffer(&mut self) -> glow::Framebuffer {
        glow::NativeFramebuffer(self.targets.reserve())
    }

    pub(super) fn reserve_sampler(&mut self) -> glow::Sampler {
        glow::NativeSampler(self.samplers.reserve())
    }

    #[allow(clippy::too_many_arguments)]
    fn make_image(&mut self, id: glow::Texture, format: vk::Format, extent: (u32, u32), levels: u32, cube: bool, components: vk::ComponentMapping, attachment: bool) -> Result<(), String> {
        let depth = matches!(format, vk::Format::D24_UNORM_S8_UINT | vk::Format::D32_SFLOAT_S8_UINT);
        let usage = vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST
            | match (attachment, depth) {
                (false, _) => vk::ImageUsageFlags::empty(),
                (true, true) => vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
                // without STORAGE the driver may compress it (AFBC, UBWC), for
                // those that paint copies with fragment shaders, as PanVK.
                (true, false) if format == vk::Format::R8G8B8A8_UNORM && !self.device.paints => vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::STORAGE,
                (true, false) => vk::ImageUsageFlags::COLOR_ATTACHMENT,
            };
        let mut image = match self.device.image_with(format, extent, usage, levels, cube, components, false) {
            // short of memory: again once the GPU let go of what it finished with
            Err(_) if vulkan::SHORT.load(std::sync::atomic::Ordering::Relaxed) => {
                self.finish()?;
                let image = self.device.image_with(format, extent, usage, levels, cube, components, false)?;
                vulkan::SHORT.store(false, std::sync::atomic::Ordering::Relaxed);
                image
            }
            made => made?,
        };
        self.recorder.end_pass(&self.device);
        self.device.transition(self.recorder.command, &mut image, vk::ImageLayout::GENERAL);
        if let Some(old) = self.images.fill(id.0, image) {
            self.recorder.doomed.push_back((self.recorder.serial, Doomed::Image(old)));
        }
        Ok(())
    }

    /// gives a colour image made without STORAGE the use, once a compute copy
    /// needs it.
    fn ensure_storage(&mut self, texture: NonZeroU32) -> Result<(), String> {
        self.flush_clears(|pending| pending == texture);
        let old = self.images.get(texture).ok_or("no such image for storage")?;
        if old.has_storage {
            return Ok(());
        }
        let usage = vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST
            | vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::STORAGE;
        let mut image = self.device.image_with(old.format, old.extent, usage, old.levels, old.layers == 6, vk::ComponentMapping::default(), old.atomic != vk::ImageView::null())?;
        self.recorder.end_pass(&self.device);
        let command = self.recorder.command;
        self.device.transition(command, &mut image, vk::ImageLayout::GENERAL);
        let regions: Vec<_> = (0..old.levels)
            .map(|level| {
                let layers = vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).mip_level(level).layer_count(old.layers);
                let extent = vk::Extent3D { width: (old.extent.0 >> level).max(1), height: (old.extent.1 >> level).max(1), depth: 1 };
                vk::ImageCopy::default().src_subresource(layers).dst_subresource(layers).extent(extent)
            })
            .collect();
        self.device.barrier(command);
        unsafe { self.device.device.cmd_copy_image(command, old.image, vk::ImageLayout::GENERAL, image.image, vk::ImageLayout::GENERAL, &regions) };
        self.device.copied(command);
        let mut framebuffers = Vec::new();
        for (at, target) in self.targets.items.iter().enumerate().filter_map(|(at, target)| Some((at, target.as_ref()?))).filter(|(_, target)| target.color == Some(texture)) {
            let mut views = vec![image.view];
            views.extend(target.depth.and_then(|depth| self.images.get(depth)).map(|depth| depth.view));
            match self.device.framebuffer(target.pass, &views, target.extent) {
                Ok(framebuffer) => framebuffers.push((at, framebuffer)),
                Err(error) => {
                    let serial = self.recorder.serial;
                    self.recorder.doomed.extend(framebuffers.into_iter().map(|(_, framebuffer)| (serial, Doomed::Framebuffer(framebuffer))));
                    self.recorder.doomed.push_back((serial, Doomed::Image(image)));
                    return Err(error);
                }
            }
        }
        for (at, framebuffer) in framebuffers {
            if let Some(target) = self.targets.items[at].as_mut() {
                let old = std::mem::replace(&mut target.framebuffer, framebuffer);
                self.recorder.doomed.push_back((self.recorder.serial, Doomed::Framebuffer(old)));
            }
        }
        if let Some(old) = self.images.fill(texture, image) {
            self.recorder.doomed.push_back((self.recorder.serial, Doomed::Image(old)));
        }
        Ok(())
    }

    /// a colour texture drawn as a shadow map is remade mutable the first
    /// time, for its r32ui view, and its framebuffers with it
    fn atomic(&mut self, texture: NonZeroU32) -> Result<(), String> {
        self.flush_clears(|pending| pending == texture);
        let old = self.images.get(texture).ok_or("no such shadow texture")?;
        if old.atomic != vk::ImageView::null() {
            return Ok(());
        }
        let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::STORAGE;
        let mut image = self.device.image_with(old.format, old.extent, usage, old.levels, false, vk::ComponentMapping::default(), true)?;
        self.recorder.end_pass(&self.device);
        let command = self.recorder.command;
        self.device.transition(command, &mut image, vk::ImageLayout::GENERAL);
        let regions: Vec<_> = (0..old.levels)
            .map(|level| {
                let layers = vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).mip_level(level).layer_count(1);
                let extent = vk::Extent3D { width: (old.extent.0 >> level).max(1), height: (old.extent.1 >> level).max(1), depth: 1 };
                vk::ImageCopy::default().src_subresource(layers).dst_subresource(layers).extent(extent)
            })
            .collect();
        self.device.barrier(command);
        unsafe { self.device.device.cmd_copy_image(command, old.image, vk::ImageLayout::GENERAL, image.image, vk::ImageLayout::GENERAL, &regions) };
        self.device.copied(command);
        // its framebuffers made before the swap, so a failure leaves none on the old image
        let mut framebuffers = Vec::new();
        for (at, target) in self.targets.items.iter().enumerate().filter_map(|(at, target)| Some((at, target.as_ref()?))).filter(|(_, target)| target.color == Some(texture)) {
            let mut views = vec![image.view];
            views.extend(target.depth.and_then(|depth| self.images.get(depth)).map(|depth| depth.view));
            match self.device.framebuffer(target.pass, &views, target.extent) {
                Ok(framebuffer) => framebuffers.push((at, framebuffer)),
                Err(error) => {
                    let serial = self.recorder.serial;
                    self.recorder.doomed.extend(framebuffers.into_iter().map(|(_, framebuffer)| (serial, Doomed::Framebuffer(framebuffer))));
                    self.recorder.doomed.push_back((serial, Doomed::Image(image)));
                    return Err(error);
                }
            }
        }
        for (at, framebuffer) in framebuffers {
            if let Some(target) = self.targets.items[at].as_mut() {
                let old = std::mem::replace(&mut target.framebuffer, framebuffer);
                self.recorder.doomed.push_back((self.recorder.serial, Doomed::Framebuffer(old)));
            }
        }
        if let Some(old) = self.images.fill(texture, image) {
            self.recorder.doomed.push_back((self.recorder.serial, Doomed::Image(old)));
        }
        Ok(())
    }

    /// a texture as GL's tex_storage_2d makes one: internal format, levels,
    /// a cube's six faces, GL's swizzle.
    pub(super) fn storage(&mut self, id: glow::Texture, internal: u32, extent: (u32, u32), levels: u32, cube: bool, swizzle: Option<[u32; 4]>) -> Result<(), String> {
        let format = gl_format(&self.device, internal)?;
        let wanted = vk::FormatFeatureFlags::SAMPLED_IMAGE | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR | vk::FormatFeatureFlags::TRANSFER_DST;
        let twin = match format {
            vk::Format::R4G4B4A4_UNORM_PACK16 => vk::Format::B4G4R4A4_UNORM_PACK16,
            vk::Format::R5G5B5A1_UNORM_PACK16 => vk::Format::B5G5R5A1_UNORM_PACK16,
            vk::Format::R5G6B5_UNORM_PACK16 => vk::Format::B5G6R5_UNORM_PACK16,
            _ => format,
        };
        let swapped = twin != format && !self.device.supports(format, wanted) && self.device.supports(twin, wanted);
        let attachment = matches!(internal, glow::RGBA8 | glow::DEPTH24_STENCIL8) && !cube;
        self.make_image(id, if swapped { twin } else { format }, extent, levels, cube, gl_swizzle(swizzle, swapped), attachment)
    }

    fn copy_in(&mut self, texture: glow::Texture, bytes: &[u8], regions: &mut [vk::BufferImageCopy]) -> Result<(), String> {
        self.flush_shadow_d32()?;
        let image = self.images.get(texture.0).ok_or("no such texture")?.image;
        self.flush_clears(|pending| pending == texture.0);
        self.recorder.end_pass(&self.device);
        // to 8, a compressed block's size
        let (buffer, at) = match self.staging.push(&self.device, &mut self.recorder, bytes, 8) {
            Ok(at) => (self.staging.buffer.buffer, at as u64),
            Err(_) => {
                let staging = self.device.buffer(bytes.len().next_multiple_of(4) as u64, vk::BufferUsageFlags::TRANSFER_SRC)?;
                unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), staging.mapped, bytes.len()) };
                let buffer = staging.buffer;
                self.recorder.doomed.push_back((self.recorder.serial, Doomed::Buffer(staging)));
                (buffer, 0)
            }
        };
        for region in regions.iter_mut() {
            region.buffer_offset += at;
        }
        let command = self.recorder.command;
        self.device.barrier(command);
        unsafe { self.device.device.cmd_copy_buffer_to_image(command, buffer, image, vk::ImageLayout::GENERAL, regions) };
        self.device.copied(command);
        Ok(())
    }

    /// rows into a level and face of a colour texture, as GL's tex_sub_image_2d.
    pub(super) fn upload_to(&mut self, texture: glow::Texture, level: u32, layer: u32, (x, y, width, height): (u32, u32, u32, u32), bytes: &[u8]) -> Result<(), String> {
        let subresource = vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).mip_level(level).base_array_layer(layer).layer_count(1);
        let region = vk::BufferImageCopy::default().image_subresource(subresource).image_offset(vk::Offset3D { x: x as i32, y: y as i32, z: 0 }).image_extent(vk::Extent3D { width, height, depth: 1 });
        self.copy_in(texture, bytes, &mut [region])
    }

    /// each (level, layer, width, height, offset) of bytes into the texture.
    pub(super) fn upload_levels(&mut self, texture: glow::Texture, bytes: &[u8], parts: &[(u32, u32, u32, u32, usize)]) -> Result<(), String> {
        let mut regions: Vec<_> = parts
            .iter()
            .map(|&(level, layer, width, height, offset)| {
                let subresource = vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).mip_level(level).base_array_layer(layer).layer_count(1);
                vk::BufferImageCopy::default().buffer_offset(offset as u64).image_subresource(subresource).image_extent(vk::Extent3D { width, height, depth: 1 })
            })
            .collect();
        self.copy_in(texture, bytes, &mut regions)
    }

    pub(super) fn upload(&mut self, texture: glow::Texture, rows: &[u8]) -> Result<(), String> {
        let (width, height) = self.images.get(texture.0).ok_or("no such texture")?.extent;
        self.upload_to(texture, 0, 0, (0, 0, width, height), rows)
    }

    /// rows of a depth texture, as GL's DEPTH_STENCIL / UNSIGNED_INT_24_8
    /// words, depth << 8 | stencil.
    pub(super) fn upload_depth(&mut self, texture: glow::Texture, top: u32, (width, count): (u32, u32), words: &[u8]) -> Result<(), String> {
        let float = self.images.get(texture.0).ok_or("no such texture")?.format == vk::Format::D32_SFLOAT_S8_UINT;
        let texels = (width * count) as usize;
        let mut bytes = vec![0u8; texels * 4 + texels.next_multiple_of(4)];
        for (p, word) in words.chunks_exact(4).take(texels).enumerate() {
            let word = u32::from_ne_bytes([word[0], word[1], word[2], word[3]]);
            let depth = if float { ((word >> 8) as f32 / 16_777_215.0).to_bits() } else { word >> 8 };
            bytes[p * 4..p * 4 + 4].copy_from_slice(&depth.to_le_bytes());
            bytes[texels * 4 + p] = word as u8;
        }
        let region = |aspect, offset| {
            let subresource = vk::ImageSubresourceLayers::default().aspect_mask(aspect).layer_count(1);
            vk::BufferImageCopy::default().buffer_offset(offset).image_subresource(subresource).image_offset(vk::Offset3D { x: 0, y: top as i32, z: 0 }).image_extent(vk::Extent3D { width, height: count, depth: 1 })
        };
        self.copy_in(texture, &bytes, &mut [region(vk::ImageAspectFlags::DEPTH, 0), region(vk::ImageAspectFlags::STENCIL, texels as u64 * 4)])
    }

    pub(super) fn target(&mut self, color: glow::Texture, depth: Option<glow::Texture>) -> Result<glow::Framebuffer, String> {
        let id = self.reserve_framebuffer();
        self.make_target(id, Some(color), depth, None)?;
        Ok(id)
    }

    fn ensure_shadow_d32_buf(&mut self, extent: (u32, u32)) -> Result<(), String> {
        if self.shadow_d32_buf.as_ref().is_some_and(|b| b.extent == extent) {
            return Ok(());
        }
        if let Some(old) = self.shadow_d32_buf.take() {
            self.recorder.doomed.push_back((self.recorder.serial, Doomed::Framebuffer(old.fb)));
            self.delete_texture(glow::NativeTexture(old.d32_backing));
            if let Some(cb) = old.copy_backing {
                self.delete_texture(glow::NativeTexture(cb));
            }
        }
        let usage = vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT | vk::ImageUsageFlags::SAMPLED;
        let mut d32_img = self.device.image_with(
            vk::Format::D32_SFLOAT,
            extent,
            usage,
            1,
            false,
            vk::ComponentMapping::default(),
            false,
        )?;
        self.device.transition(self.recorder.command, &mut d32_img, vk::ImageLayout::GENERAL);
        let d32_view = d32_img.view;
        let d32_backing = self.images.insert(d32_img);
        let pass_load = self.pass(None, Some(vk::Format::D32_SFLOAT))?;
        let pass_clear = match self.clearing.get(&(pass_load, [0, 1], false)) {
            Some(&p) => p,
            None => {
                let made = self.device.pass_with_ops(
                    None,
                    Some(vk::Format::D32_SFLOAT),
                    [vk::AttachmentLoadOp::LOAD, vk::AttachmentLoadOp::CLEAR],
                    [vk::AttachmentStoreOp::STORE; 2],
                )?;
                self.clearing.insert((pass_load, [0, 1], false), made);
                made
            }
        };
        let fb = self.device.framebuffer(pass_load, &[d32_view], extent)?;
        self.shadow_d32_buf = Some(ShadowD32Buf {
            extent,
            d32_backing,
            copy_backing: None,
            pass_load,
            pass_clear,
            fb,
        });
        Ok(())
    }

    fn flush_shadow_d32(&mut self) -> Result<(), String> {
        let Some(active) = self.shadow_d32_active.take() else {
            return Ok(());
        };
        self.recorder.end_pass(&self.device);
        let tgt_b = active.target;
        if self.compute_layout.is_none() {
            self.compute_layout = Some(self.device.compute_layout()?);
        }
        if active.clear_px.is_some() {
            if self.shadow_d32_paint_clear.is_none() {
                self.shadow_d32_paint_clear = Some(self.paint(SHADOW_D32_RESOLVE_CLEAR_SOURCE)?);
            }
        } else if self.shadow_d32_paint_merge.is_none() {
            self.shadow_d32_paint_merge = Some(self.paint(SHADOW_D32_RESOLVE_MERGE_SOURCE)?);
        }
        let (_, pass_dc) = self.painter.ok_or("no shadow_d32 resolve pass")?;
        let layout = self.compute_layout.as_ref().ok_or("no compute layout")?.pipeline;
        let push = self.device.push.as_ref().ok_or("no push descriptors")?;
        let d32_backing = self.shadow_d32_buf.as_ref().ok_or("no shadow_d32 buffer")?.d32_backing;

        // If merging with existing shadow contents, snapshot target -> copy_backing first.
        let copy_sampled = if active.clear_px.is_none() {
            let need_copy = self.shadow_d32_buf.as_ref().is_some_and(|b| b.copy_backing.is_none());
            if need_copy {
                let mut copy_img = self.device.image_with(
                    vk::Format::R8G8B8A8_UNORM,
                    active.extent,
                    vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
                    1,
                    false,
                    vk::ComponentMapping::default(),
                    false,
                )?;
                self.device.transition(self.recorder.command, &mut copy_img, vk::ImageLayout::GENERAL);
                let cb = self.images.insert(copy_img);
                if let Some(buf) = self.shadow_d32_buf.as_mut() {
                    buf.copy_backing = Some(cb);
                }
            }
            let cb = self.shadow_d32_buf.as_ref().and_then(|b| b.copy_backing).ok_or("no shadow_d32 copy backing")?;
            let src_img = self.images.get(tgt_b).ok_or("no target backing")?.image;
            let (dst_img, sampled) = {
                let img = self.images.get(cb).ok_or("no copy backing")?;
                (img.image, img.sampled)
            };
            let layers = vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1);
            let region = vk::ImageCopy::default()
                .src_subresource(layers)
                .dst_subresource(layers)
                .extent(vk::Extent3D { width: active.extent.0, height: active.extent.1, depth: 1 });
            let command = self.recorder.command;
            self.device.barrier(command);
            unsafe {
                self.device.device.cmd_copy_image(command, src_img, vk::ImageLayout::GENERAL, dst_img, vk::ImageLayout::GENERAL, &[region]);
            }
            self.device.copied(command);
            Some(sampled)
        } else {
            None
        };

        let tgt_fb = {
            let target_img = self.images.get_mut(tgt_b).ok_or("no target backing")?;
            if target_img.framebuffer == vk::Framebuffer::null() {
                target_img.framebuffer = self.device.framebuffer(pass_dc, &[target_img.view], target_img.extent)?;
            }
            target_img.framebuffer
        };
        let d32_sampled = self.images.get(d32_backing).ok_or("no d32 backing")?.sampled;
        let extent = active.extent;
        let area = vk::Rect2D {
            offset: vk::Offset2D { x: 0, y: 0 },
            extent: vk::Extent2D { width: extent.0, height: extent.1 },
        };
        let info_d32 = [vk::DescriptorImageInfo::default().image_view(d32_sampled).image_layout(vk::ImageLayout::GENERAL)];
        let info_prev = [vk::DescriptorImageInfo::default().image_view(copy_sampled.unwrap_or(d32_sampled)).image_layout(vk::ImageLayout::GENERAL)];
        let info_smp = [vk::DescriptorImageInfo::default().sampler(self.nearest)];
        let (pipeline, bytes, writes_arr, write_n) = if let Some([r, g, b, a]) = active.clear_px {
            let paint = self.shadow_d32_paint_clear.as_ref().ok_or("no clear resolve paint")?;
            let kept_init = ((r as i32) << 16) | ((g as i32) << 8) | (b as i32);
            let light_init = a as i32;
            let bytes = push_constants(&paint.constants, &[("kept_init", &[kept_init]), ("light_init", &[light_init])])?;
            let w = [
                vk::WriteDescriptorSet::default().dst_binding(2).descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&info_d32),
                vk::WriteDescriptorSet::default().dst_binding(4).descriptor_type(vk::DescriptorType::SAMPLER).image_info(&info_smp),
                vk::WriteDescriptorSet::default(),
            ];
            (paint.pipeline, bytes, w, 2usize)
        } else {
            let paint = self.shadow_d32_paint_merge.as_ref().ok_or("no merge resolve paint")?;
            let w = [
                vk::WriteDescriptorSet::default().dst_binding(2).descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&info_d32),
                vk::WriteDescriptorSet::default().dst_binding(3).descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&info_prev),
                vk::WriteDescriptorSet::default().dst_binding(4).descriptor_type(vk::DescriptorType::SAMPLER).image_info(&info_smp),
            ];
            (paint.pipeline, Vec::new(), w, 3usize)
        };
        let begin = vk::RenderPassBeginInfo::default().render_pass(pass_dc).framebuffer(tgt_fb).render_area(area);
        let command = self.recorder.command;
        unsafe {
            let d = &self.device.device;
            self.device.barrier(command);
            d.cmd_begin_render_pass(command, &begin, vk::SubpassContents::INLINE);
            d.cmd_bind_pipeline(command, vk::PipelineBindPoint::GRAPHICS, pipeline);
            d.cmd_set_viewport(command, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: extent.0 as f32, height: extent.1 as f32, min_depth: 0.0, max_depth: 1.0 }]);
            d.cmd_set_scissor(command, 0, &[area]);
            push.cmd_push_descriptor_set(command, vk::PipelineBindPoint::GRAPHICS, layout, 0, &writes_arr[..write_n]);
            if !bytes.is_empty() {
                d.cmd_push_constants(command, layout, vulkan::COPIES, 0, &bytes);
            }
            d.cmd_draw(command, 3, 1, 0, 0);
            d.cmd_end_render_pass(command);
            self.device.barrier(command);
        }
        (self.recorder.pipeline, self.recorder.cache) = (vk::Pipeline::null(), Cache::default());
        self.recorder.recorded += 1;
        Ok(())
    }

    fn pass(&mut self, color: Option<vk::Format>, depth: Option<vk::Format>) -> Result<vk::RenderPass, String> {
        if let Some(&pass) = self.passes.get(&(color, depth)) {
            return Ok(pass);
        }
        let pass = self.device.pass(color, depth)?;
        self.passes.insert((color, depth), pass);
        Ok(pass)
    }

    /// a target with nothing attached takes its size from `bare`, for a
    /// shadow map drawn as an image
    pub(super) fn make_target(&mut self, id: glow::Framebuffer, color: Option<glow::Texture>, depth: Option<glow::Texture>, bare: Option<(u32, u32)>) -> Result<(), String> {
        let mut views = Vec::new();
        let mut formats = [None, None];
        let mut extent = None;
        for (n, texture) in [color, depth].into_iter().enumerate() {
            if let Some(texture) = texture {
                let image = self.images.get(texture.0).ok_or("no such texture to draw to")?;
                views.push(image.view);
                formats[n] = Some(image.format);
                extent = Some(extent.unwrap_or(image.extent));
            }
        }
        let extent = extent.or(bare).ok_or("a framebuffer with nothing to draw to")?;
        let pass = self.pass(formats[0], formats[1])?;
        let framebuffer = self.device.framebuffer(pass, &views, extent)?;
        if let Some(old) = self.targets.fill(id.0, Target { color: color.map(|color| color.0), depth: depth.map(|depth| depth.0), pass, framebuffer, extent }) {
            self.recorder.doomed.push_back((self.recorder.serial, Doomed::Framebuffer(old.framebuffer)));
        }
        Ok(())
    }

    pub(super) fn sampler(&mut self, linear: bool, repeat: bool) -> Result<glow::Sampler, String> {
        let id = self.reserve_sampler();
        let filter = if linear { glow::LINEAR } else { glow::NEAREST };
        let wrap = if repeat { glow::REPEAT } else { glow::CLAMP_TO_EDGE };
        self.make_sampler(id, filter, filter, (0.0, 0.0), (wrap, wrap))?;
        Ok(id)
    }

    /// a sampler as GL's sampler parameters have it.
    pub(super) fn make_sampler(&mut self, id: glow::Sampler, minify: u32, magnify: u32, (min_lod, max_lod): (f32, f32), (wrap_s, wrap_t): (u32, u32)) -> Result<(), String> {
        let filter = |linear| if linear { vk::Filter::LINEAR } else { vk::Filter::NEAREST };
        let (min, mip) = match minify {
            glow::NEAREST => (vk::Filter::NEAREST, None),
            glow::LINEAR => (vk::Filter::LINEAR, None),
            glow::NEAREST_MIPMAP_NEAREST => (vk::Filter::NEAREST, Some(vk::SamplerMipmapMode::NEAREST)),
            glow::LINEAR_MIPMAP_NEAREST => (vk::Filter::LINEAR, Some(vk::SamplerMipmapMode::NEAREST)),
            glow::NEAREST_MIPMAP_LINEAR => (vk::Filter::NEAREST, Some(vk::SamplerMipmapMode::LINEAR)),
            _ => (vk::Filter::LINEAR, Some(vk::SamplerMipmapMode::LINEAR)),
        };
        let mode = |wrap| match wrap {
            glow::REPEAT => vk::SamplerAddressMode::REPEAT,
            glow::MIRRORED_REPEAT => vk::SamplerAddressMode::MIRRORED_REPEAT,
            _ => vk::SamplerAddressMode::CLAMP_TO_EDGE,
        };
        // GL's lod is held at 0 without mipmaps, so it always magnifies
        let (min_lod, max_lod) = if mip.is_some() { (min_lod, max_lod) } else { (0.0, 0.0) };
        let info = vk::SamplerCreateInfo::default()
            .mag_filter(filter(magnify == glow::LINEAR))
            .min_filter(min)
            .mipmap_mode(mip.unwrap_or(vk::SamplerMipmapMode::NEAREST))
            .min_lod(min_lod)
            .max_lod(max_lod)
            .address_mode_u(mode(wrap_s))
            .address_mode_v(mode(wrap_t))
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE);
        let sampler = unsafe { self.device.device.create_sampler(&info, None) }.map_err(vk_error("create a sampler"))?;
        if let Some(old) = self.samplers.fill(id.0, sampler) {
            self.recorder.doomed.push_back((self.recorder.serial, Doomed::Sampler(old)));
        }
        Ok(())
    }

    /// pending clears applied now, outside a render pass, for those textures only.
    fn flush_clears(&mut self, only: impl Fn(NonZeroU32) -> bool) {
        if !self.clears.iter().any(|(texture, ..)| only(*texture)) {
            return;
        }
        self.recorder.end_pass(&self.device);
        let command = self.recorder.command;
        self.device.barrier(command);
        let mut i = 0;
        while i < self.clears.len() {
            if !only(self.clears[i].0) {
                i += 1;
                continue;
            }
            let (texture, kind, pixel) = self.clears.swap_remove(i);
            let Some(image) = self.images.get(texture) else { continue };
            let (aspect, value) = clear_value(kind, &pixel);
            let range = vk::ImageSubresourceRange::default().aspect_mask(aspect).level_count(1).layer_count(1);
            unsafe {
                match kind {
                    Kind::Color(_) => self.device.device.cmd_clear_color_image(command, image.image, vk::ImageLayout::GENERAL, &value.color, &[range]),
                    Kind::Depth(_) => self.device.device.cmd_clear_depth_stencil_image(command, image.image, vk::ImageLayout::GENERAL, &value.depth_stencil, &[range]),
                }
            }
        }
        self.device.copied(command);
    }

    /// GL's flush_clears: all pending, or those of one texture.
    pub(super) fn apply_clears(&mut self, only: Option<glow::Texture>) {
        self.flush_clears(|texture| only.is_none_or(|only| only.0 == texture));
    }

    pub(super) fn compute(&mut self, source: &str) -> Result<glow::Program, String> {
        self.compute_with_fragment(source, painted(source))
    }

    fn compute_with_fragment(&mut self, source: &str, fragment: Option<String>) -> Result<glow::Program, String> {
        if self.compute_layout.is_none() {
            self.compute_layout = Some(self.device.compute_layout()?);
        }
        let (glsl, constants) = vulkan_compute(source);
        let module = self.device.module(&helper_spirv(naga::ShaderStage::Compute, &glsl)?)?;
        let pipeline = match self.device.compute_pipeline(self.compute_layout.as_ref().expect("made above"), module) {
            Ok(pipeline) => pipeline,
            Err(error) => {
                unsafe { self.device.device.destroy_shader_module(module, None) };
                return Err(error);
            }
        };
        let paint = match fragment.filter(|_| self.device.paints) {
            Some(fragment) => match self.paint(&fragment) {
                Ok(paint) => Some(paint),
                Err(error) => {
                    log::warn!("Vulkan copies by compute shader, {error}");
                    None
                }
            },
            None => None,
        };
        Ok(glow::NativeProgram(self.computes.insert(Compute { module, pipeline, constants, paint })))
    }

    fn paint(&mut self, source: &str) -> Result<Paint, String> {
        let (vertex, pass) = match self.painter {
            Some(painter) => painter,
            None => {
                let vertex = self.device.module(&helper_spirv(naga::ShaderStage::Vertex, PAINT_VERTEX_SOURCE)?)?;
                let painter = (vertex, self.device.pass_loading(Some(vk::Format::R8G8B8A8_UNORM), None, [vk::AttachmentLoadOp::DONT_CARE; 2])?);
                self.painter = Some(painter);
                painter
            }
        };
        let (glsl, constants) = vulkan_compute(source);
        let fragment = self.device.module(&helper_spirv(naga::ShaderStage::Fragment, &glsl)?)?;
        let layout = self.compute_layout.as_ref().ok_or("no compute layout")?;
        Ok(Paint { fragment, pipeline: self.device.paint_pipeline(layout, pass, vertex, fragment)?, constants })
    }

    /// the display transfer shader with what does not change within one
    /// filled in: working out formats and scales pixel by pixel took Mali
    /// four times as long as the copy.
    fn made_for(&mut self, area: [i32; 4], program: glow::Program, values: &[(&str, &[i32])]) -> Result<glow::Program, String> {
        let value = |name: &str| values.iter().find(|(known, _)| *known == name).map(|(_, value)| *value);
        if value("input_format").is_some() {
            return self.transfer(area, values);
        }
        if value("levels_rg") != Some(&[255, 255]) || value("levels_ba") != Some(&[255, 255]) {
            return Ok(program);
        }
        let [x, y, w, h] = area;
        let opaque = value("opaque").and_then(|v| v.first().copied()).unwrap_or(0);
        if self.device.paints && x == 0 && y == 0 && value("size") == Some(&[w, h][..]) {
            let key = [0, 0, if opaque != 0 { -2 } else { -3 }, 0, 0];
            if let Some(&program) = self.transfers.get(&key) {
                return Ok(program);
            }
            let quantized = "    texel = floor(round(texel * 255.0) * (levels + 1.0) / 256.0) / levels;\n";
            let source = COPY_COMPUTE_SOURCE.replace(quantized, "").replace("    vec4 levels = vec4(ivec4(levels_rg, levels_ba));\n", "");
            let out_expr = if opaque != 0 { "vec4(texel.rgb, 1.0)" } else { "texel" };
            let fragment = format!(r#"#version 310 es
precision highp float;
precision highp int;
layout(location = 0) out vec4 painted;
uniform int base;
layout(binding = 2) uniform highp texture2D source;
layout(binding = 4) uniform sampler nearest;
void main() {{
    ivec2 at = ivec2(gl_FragCoord.xy);
    int max_y = textureSize(sampler2D(source, nearest), 0).y - 1;
    vec4 texel = texelFetch(sampler2D(source, nearest), ivec2(at.x, clamp(base - at.y, 0, max_y)), 0);
    painted = {out_expr};
}}
"#);
            let program = self.compute_with_fragment(&source, Some(fragment))?;
            self.transfers.insert(key, program);
            return Ok(program);
        }
        if let Some(&program) = self.transfers.get(&[0; 5]) {
            return Ok(program);
        }
        let quantized = "    texel = floor(round(texel * 255.0) * (levels + 1.0) / 256.0) / levels;\n";
        let program = self.compute(&COPY_COMPUTE_SOURCE.replace(quantized, "").replace("    vec4 levels = vec4(ivec4(levels_rg, levels_ba));\n", ""))?;
        self.transfers.insert([0; 5], program);
        Ok(program)
    }

    fn transfer(&mut self, area: [i32; 4], values: &[(&str, &[i32])]) -> Result<glow::Program, String> {
        let value = |name: &str| values.iter().find(|(known, _)| *known == name).map_or(&[0, 0][..], |(_, value)| value);
        let (scale, [flip, input, output]) = (value("scale"), ["flip", "input_format", "output_format"].map(|name| value(name)[0]));
        let [x, y, w, h] = area;
        // a whole transfer at one to one whose two flips cancel, from RGBA8 or
        // RGB8 into any of the five formats.
        let src_row = value("source_row")[0];
        let src_col = value("source_column")[0];
        let tgt_row = value("target_row")[0];
        let in_h = value("input_height")[0];
        let out_h = value("output_height")[0];
        let src_h = value("source_height")[0];
        let aligned = (x & 15) == 0 && (y & 15) == 0
            && ((w & 15) == 0 || x == 0)
            && ((h & 15) == 0 || y + h == out_h);
        let direct = self.device.paints && aligned && x == 0
            && scale == [1, 1] && matches!(input, 0 | 1) && (0..=4).contains(&output)
            && matches!(flip, 0 | 1) && value("size") == [w, h]
            && src_row >= 0 && src_col >= 0 && tgt_row >= 0
            && in_h > 0 && out_h >= y + h && src_row + in_h <= src_h
            && tgt_row + h <= out_h;
        let key = [if direct { -1 } else { scale[0] }, scale[1], flip, input, output];
        if let Some(&program) = self.transfers.get(&key) {
            return Ok(program);
        }
        let flat = scale == [1, 1] && input <= 1 && output <= 1;
        let mut source = if flat { super::sources::FLAT_TRANSFER_SOURCE } else { super::sources::TRANSFER_SOURCE }.replace("uniform ivec2 scale;", &format!("const ivec2 scale = ivec2({}, {});", scale[0], scale[1]));
        for (name, value) in [("flip", flip), ("input_format", input), ("output_format", output)] {
            source = source.replace(&format!("uniform int {name};"), &format!("const int {name} = {value};"));
        }
        let program = if direct {
            let mut fragment = String::from(r#"#version 310 es
precision highp float;
precision highp int;
layout(location = 0) out vec4 painted;
uniform int input_height;
uniform int output_height;
uniform int source_height;
uniform int source_row;
uniform int source_column;
uniform int target_row;
layout(binding = 2) uniform highp texture2D source;
layout(binding = 4) uniform sampler nearest;
void main() {
    ivec2 pos = ivec2(gl_FragCoord.xy);
    int at_y = output_height - 1 - target_row - pos.y;
    pos.x += source_column;
"#);
            if flip != 0 {
                fragment.push_str("    pos.y = source_height - 1 - (source_row + input_height - 1 - at_y);\n");
            } else {
                fragment.push_str("    pos.y = source_height - 1 - (source_row + at_y);\n");
            }
            fragment.push_str("    vec4 t = texelFetch(sampler2D(source, nearest), pos, 0);\n");
            match output {
                0 if input == 1 => fragment.push_str("    painted = vec4(t.rgb, 1.0);\n"),
                0 => fragment.push_str("    painted = t;\n"),
                1 => fragment.push_str("    painted = vec4(t.rgb, 1.0);\n"),
                2 => fragment.push_str(
                    "    uvec3 c = uvec3(round(t.rgb * 255.0));\n                     uvec3 q = uvec3(c.r >> 3u, c.g >> 2u, c.b >> 3u);\n                     uvec3 e = uvec3((q.r << 3u) | (q.r >> 2u), (q.g << 2u) | (q.g >> 4u), (q.b << 3u) | (q.b >> 2u));\n                     painted = vec4(vec3(e) / 255.0, 1.0);\n"
                ),
                3 if input == 1 => fragment.push_str(
                    "    uvec3 c = uvec3(round(t.rgb * 255.0));\n                     uvec3 q = c >> 3u;\n                     uvec3 e = (q << 3u) | (q >> 2u);\n                     painted = vec4(vec3(e) / 255.0, 1.0);\n"
                ),
                3 => fragment.push_str(
                    "    uvec4 c = uvec4(round(t * 255.0));\n                     uvec3 q = c.rgb >> 3u;\n                     uvec3 e = (q << 3u) | (q >> 2u);\n                     painted = vec4(vec3(e) / 255.0, c.a >= 128u ? 1.0 : 0.0);\n"
                ),
                _ if input == 1 => fragment.push_str(
                    "    uvec3 c = uvec3(round(t.rgb * 255.0));\n                     painted = vec4(vec3((c >> 4u) * 17u) / 255.0, 1.0);\n"
                ),
                _ => fragment.push_str(
                    "    uvec4 c = uvec4(round(t * 255.0));\n                     painted = vec4((c >> 4u) * 17u) / 255.0;\n"
                ),
            }
            fragment.push_str("}\n");
            let program = self.compute_with_fragment(&source, Some(fragment))?;
            if self.computes.get(program.0).unwrap().paint.is_none() {
                let fallback = self.transfer([-1, 0, w, h], values)?;
                self.transfers.insert(key, fallback);
                return Ok(fallback);
            }
            program
        } else {
            self.compute(&source)?
        };
        self.transfers.insert(key, program);
        Ok(program)
    }

    /// a compute shader run over groups, reading images[0] and writing area,
    /// x, y, width and height, of images[1].
    pub(super) fn dispatch(&mut self, program: glow::Program, images: [glow::Texture; 2], values: &[(&str, &[i32])], groups: (u32, u32), area: [i32; 4]) -> Result<(), String> {
        self.flush_shadow_d32()?;
        self.recorder.recorded += 1;
        for texture in images {
            self.flush_clears(|pending| pending == texture.0);
        }
        self.recorder.end_pass(&self.device);
        let program = self.made_for(area, program, values)?;
        if self.computes.get(program.0).ok_or("no such compute shader")?.paint.is_some() {
            let compute = self.computes.get(program.0).unwrap();
            let layout = self.compute_layout.as_ref().ok_or("no compute layout")?;
            if let (Some(paint), Some((_, pass))) = (&compute.paint, self.painter) {
                return Self::draw_copy(&self.device, &mut self.recorder, &mut self.images, (paint, pass, layout.pipeline, self.nearest), images, values, area);
            }
        }
        if self.images.get(images[0].0).is_some_and(|img| img.sampled == img.view && !img.has_storage) {
            self.ensure_storage(images[0].0)?;
        }
        if self.images.get(images[1].0).is_some_and(|img| !img.has_storage) {
            self.ensure_storage(images[1].0)?;
        }
        let compute = self.computes.get(program.0).ok_or("no such compute shader")?;
        let layout = self.compute_layout.as_ref().ok_or("no compute layout")?;
        let push = self.device.push.as_ref().ok_or("no push descriptors")?;
        let bytes = push_constants(&compute.constants, values)?;
        let [Some(source), Some(target)] = images.map(|texture| self.images.get(texture.0)) else { return Err("no such image".to_owned()) };
        let command = self.recorder.command;
        let info = |view| [vk::DescriptorImageInfo::default().image_view(view).image_layout(vk::ImageLayout::GENERAL)];
        let infos = [info(source.view), info(target.view), info(source.sampled), info(source.stencil), [vk::DescriptorImageInfo::default().sampler(self.nearest)]];
        let types = [vk::DescriptorType::STORAGE_IMAGE, vk::DescriptorType::STORAGE_IMAGE, vk::DescriptorType::SAMPLED_IMAGE, vk::DescriptorType::SAMPLED_IMAGE, vk::DescriptorType::SAMPLER];
        // a depth image is read through a sampler, depth and stencil apart
        let used: &[usize] = if source.sampled != source.view { &[1, 2, 3, 4] } else { &[0, 1] };
        let writes: Vec<_> = used.iter().map(|&binding| vk::WriteDescriptorSet::default().dst_binding(binding as u32).descriptor_type(types[binding]).image_info(&infos[binding])).collect();
        unsafe {
            self.device.barrier(command);
            self.device.device.cmd_bind_pipeline(command, vk::PipelineBindPoint::COMPUTE, compute.pipeline);
            push.cmd_push_descriptor_set(command, vk::PipelineBindPoint::COMPUTE, layout.pipeline, 0, &writes);
            self.device.device.cmd_push_constants(command, layout.pipeline, vulkan::COPIES, 0, &bytes);
            self.device.device.cmd_dispatch(command, groups.0, groups.1, 1);
            self.recorder.cache.pushed = [None; 2];
            self.device.copied(command);
        }
        Ok(())
    }

    /// dispatch's copy drawn.
    fn draw_copy(device: &Device, recorder: &mut Recorder, all: &mut Slab<Image>, (paint, pass, layout, nearest): (&Paint, vk::RenderPass, vk::PipelineLayout, vk::Sampler), images: [glow::Texture; 2], values: &[(&str, &[i32])], [x, y, width, height]: [i32; 4]) -> Result<(), String> {
        let push = device.push.as_ref().ok_or("no push descriptors")?;
        let mut bytes = push_constants(&paint.constants, values)?;
        if let Some((_, offset, _)) = paint.constants.iter().find(|(name, ..)| name == "paint_first") {
            bytes[*offset..offset + 4].copy_from_slice(&(y + height - 1).to_le_bytes());
        }
        let target = all.get_mut(images[1].0).ok_or("no such image")?;
        if target.framebuffer == vk::Framebuffer::null() {
            target.framebuffer = device.framebuffer(pass, &[target.view], target.extent)?;
        }
        let (framebuffer, extent) = (target.framebuffer, target.extent);
        let source = all.get(images[0].0).ok_or("no such image")?;
        let area = vk::Rect2D { offset: vk::Offset2D { x, y }, extent: vk::Extent2D { width: width as u32, height: height as u32 } };
        let info = |view| [vk::DescriptorImageInfo::default().image_view(view).image_layout(vk::ImageLayout::GENERAL)];
        let infos = [info(source.sampled), info(source.stencil), [vk::DescriptorImageInfo::default().sampler(nearest)]];
        let types = [vk::DescriptorType::SAMPLED_IMAGE, vk::DescriptorType::SAMPLED_IMAGE, vk::DescriptorType::SAMPLER];
        let used: &[usize] = if source.sampled != source.view { &[0, 1, 2] } else { &[0, 2] };
        let writes: Vec<_> = used.iter().map(|&n| vk::WriteDescriptorSet::default().dst_binding(n as u32 + 2).descriptor_type(types[n]).image_info(&infos[n])).collect();
        let begin = vk::RenderPassBeginInfo::default().render_pass(pass).framebuffer(framebuffer).render_area(area);
        let command = recorder.command;
        unsafe {
            let d = &device.device;
            d.cmd_begin_render_pass(command, &begin, vk::SubpassContents::INLINE);
            d.cmd_bind_pipeline(command, vk::PipelineBindPoint::GRAPHICS, paint.pipeline);
            d.cmd_set_viewport(command, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: extent.0 as f32, height: extent.1 as f32, min_depth: 0.0, max_depth: 1.0 }]);
            d.cmd_set_scissor(command, 0, &[area]);
            push.cmd_push_descriptor_set(command, vk::PipelineBindPoint::GRAPHICS, layout, 0, &writes);
            d.cmd_push_constants(command, layout, vulkan::COPIES, 0, &bytes);
            d.cmd_draw(command, 3, 1, 0, 0);
            d.cmd_end_render_pass(command);
        }
        (recorder.pipeline, recorder.cache) = (vk::Pipeline::null(), Cache::default());
        Ok(())
    }

    /// rectangles of an image scaled into another of its format, the nearest
    /// texel, each from x0, y0, x1, y1 into x0, y0, x1, y1 as GL's blits:
    /// blitted when scaled up a whole number of times, else through a compute
    /// shader, as drivers round differently.
    pub(super) fn blit(&mut self, source: glow::Texture, target: glow::Texture, rects: &[[i32; 8]]) -> Result<(), String> {
        self.flush_clears(|pending| pending == source.0 || pending == target.0);
        self.recorder.end_pass(&self.device);
        let format = self.images.get(source.0).ok_or("no such texture")?.format;
        let blits = match self.blits.iter().find(|(known, _)| *known == format) {
            Some(&(_, blits)) => blits,
            None => {
                let blits = self.device.supports(format, vk::FormatFeatureFlags::BLIT_SRC | vk::FormatFeatureFlags::BLIT_DST);
                self.blits.push((format, blits));
                blits
            }
        };
        let whole = |[x0, y0, x1, y1, to_x0, to_y0, to_x1, to_y1]: [i32; 8]| {
            let whole = |from: i32, to: i32| from > 0 && to >= from && to % from == 0;
            blits && whole(x1 - x0, to_x1 - to_x0) && whole(y1 - y0, to_y1 - to_y0)
        };
        let (rects, others): (Vec<[i32; 8]>, Vec<[i32; 8]>) = rects.iter().partition(|&&rect| whole(rect));
        others.iter().try_for_each(|&rect| self.scale_through_buffer(source, target, rect))?;
        if rects.is_empty() {
            return Ok(());
        }
        let [Some(from), Some(to)] = [source, target].map(|texture| self.images.get(texture.0)) else { return Err("no such texture".to_owned()) };
        let layers = vk::ImageSubresourceLayers::default().aspect_mask(vulkan::aspect(format)).layer_count(1);
        let regions: Vec<_> = rects
            .iter()
            .map(|&[x0, y0, x1, y1, to_x0, to_y0, to_x1, to_y1]| {
                let corners = |x0, y0, x1, y1| [vk::Offset3D { x: x0, y: y0, z: 0 }, vk::Offset3D { x: x1, y: y1, z: 1 }];
                vk::ImageBlit::default().src_subresource(layers).src_offsets(corners(x0, y0, x1, y1)).dst_subresource(layers).dst_offsets(corners(to_x0, to_y0, to_x1, to_y1))
            })
            .collect();
        let command = self.recorder.command;
        unsafe {
            self.device.barrier(command);
            self.device.device.cmd_blit_image(command, from.image, vk::ImageLayout::GENERAL, to.image, vk::ImageLayout::GENERAL, &regions, vk::Filter::NEAREST);
            self.device.copied(command);
        }
        Ok(())
    }

    /// a rectangle the right way round scaled into the scratch buffer as
    /// the target's copy takes it, and copied in.
    fn scale_through_buffer(&mut self, source: glow::Texture, target: glow::Texture, [x0, y0, x1, y1, to_x0, to_y0, to_x1, to_y1]: [i32; 8]) -> Result<(), String> {
        let format = self.images.get(source.0).ok_or("no such texture")?.format;
        let depth = vulkan::aspect(format).contains(vk::ImageAspectFlags::DEPTH);
        let scalers = match self.scalers {
            Some(scalers) => scalers,
            None => {
                let scalers = [self.compute(SCALE_COLOR_COMPUTE_SOURCE)?, self.compute(SCALE_DEPTH_COMPUTE_SOURCE)?];
                self.scalers = Some(scalers);
                scalers
            }
        };
        let (width, height) = ((to_x1 - to_x0).max(0) as u32, (to_y1 - to_y0).max(0) as u32);
        let texels = width as u64 * height as u64;
        if texels == 0 {
            return Ok(());
        }
        let size = texels * 4 + if depth { texels.div_ceil(4) * 4 } else { 0 };
        if self.scratch.as_ref().is_none_or(|scratch| scratch.size < size) {
            let bigger = self.device.buffer(size.next_power_of_two(), vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_SRC)?;
            if let Some(old) = self.scratch.replace(bigger) {
                self.recorder.doomed.push_back((self.recorder.serial, Doomed::Buffer(old)));
            }
        }
        let groups = texels.div_ceil(if depth { 4 } else { 1 }).div_ceil(64) as u32;
        let (across, down) = (groups.min(1024), groups.div_ceil(1024));
        let compute = self.computes.get(scalers[depth as usize].0).ok_or("no such compute shader")?;
        let layout = self.compute_layout.as_ref().ok_or("no compute layout")?;
        let push = self.device.push.as_ref().ok_or("no push descriptors")?;
        let floats = (format == vk::Format::D32_SFLOAT_S8_UINT) as i32;
        let values: [(&str, &[i32]); 4] = [("source", &[x0, y0, x1 - x0, y1 - y0]), ("size", &[width as i32, height as i32]), ("across", &[across as i32 * 64]), ("float_depth", &[floats])];
        let bytes = push_constants(&compute.constants, &values[..3 + depth as usize])?;
        let [Some(from), Some(to)] = [source, target].map(|texture| self.images.get(texture.0)) else { return Err("no such texture".to_owned()) };
        let scratch = self.scratch.as_ref().expect("made above").buffer;
        let image = |view| [vk::DescriptorImageInfo::default().image_view(view).image_layout(vk::ImageLayout::GENERAL)];
        let (sampled, stencil, nearest) = (image(from.sampled), image(from.stencil), [vk::DescriptorImageInfo::default().sampler(self.nearest)]);
        let buffer = [vk::DescriptorBufferInfo::default().buffer(scratch).range(size)];
        let mut writes = vec![
            vk::WriteDescriptorSet::default().dst_binding(2).descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&sampled),
            vk::WriteDescriptorSet::default().dst_binding(4).descriptor_type(vk::DescriptorType::SAMPLER).image_info(&nearest),
            vk::WriteDescriptorSet::default().dst_binding(5).descriptor_type(vk::DescriptorType::STORAGE_BUFFER).buffer_info(&buffer),
        ];
        if depth {
            writes.push(vk::WriteDescriptorSet::default().dst_binding(3).descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&stencil));
        }
        let region = |aspect, offset| {
            vk::BufferImageCopy::default()
                .buffer_offset(offset)
                .image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(aspect).layer_count(1))
                .image_offset(vk::Offset3D { x: to_x0, y: to_y0, z: 0 })
                .image_extent(vk::Extent3D { width, height, depth: 1 })
        };
        let regions = match depth {
            true => vec![region(vk::ImageAspectFlags::DEPTH, 0), region(vk::ImageAspectFlags::STENCIL, texels * 4)],
            false => vec![region(vk::ImageAspectFlags::COLOR, 0)],
        };
        let command = self.recorder.command;
        unsafe {
            self.device.barrier(command);
            self.device.device.cmd_bind_pipeline(command, vk::PipelineBindPoint::COMPUTE, compute.pipeline);
            push.cmd_push_descriptor_set(command, vk::PipelineBindPoint::COMPUTE, layout.pipeline, 0, &writes);
            self.device.device.cmd_push_constants(command, layout.pipeline, vulkan::COPIES, 0, &bytes);
            self.device.device.cmd_dispatch(command, across, down, 1);
            self.recorder.cache.pushed = [None; 2];
            self.device.barrier(command);
            self.device.device.cmd_copy_buffer_to_image(command, scratch, to.image, vk::ImageLayout::GENERAL, &regions);
            self.device.copied(command);
        }
        Ok(())
    }

    /// rectangles of an image copied into another of its format, each from x, y, to x, y, width, height.
    pub(super) fn copy_rects(&mut self, source: glow::Texture, target: glow::Texture, rects: &[[i32; 6]]) -> Result<(), String> {
        self.flush_shadow_d32()?;
        self.flush_clears(|pending| pending == source.0 || pending == target.0);
        self.recorder.end_pass(&self.device);
        let [Some(from), Some(to)] = [source, target].map(|texture| self.images.get(texture.0)) else { return Err("no such texture".to_owned()) };
        let layers = vk::ImageSubresourceLayers::default().aspect_mask(vulkan::aspect(from.format)).layer_count(1);
        let regions: Vec<_> = rects
            .iter()
            .map(|&[x, y, to_x, to_y, width, height]| {
                vk::ImageCopy::default()
                    .src_subresource(layers)
                    .src_offset(vk::Offset3D { x, y, z: 0 })
                    .dst_subresource(layers)
                    .dst_offset(vk::Offset3D { x: to_x, y: to_y, z: 0 })
                    .extent(vk::Extent3D { width: width as u32, height: height as u32, depth: 1 })
            })
            .collect();
        let command = self.recorder.command;
        unsafe {
            self.device.barrier(command);
            self.device.device.cmd_copy_image(command, from.image, vk::ImageLayout::GENERAL, to.image, vk::ImageLayout::GENERAL, &regions);
            self.device.copied(command);
        }
        Ok(())
    }

    /// rectangles of a colour image copied upside down into another, each
    /// from x, y, to x, y, width, height.
    pub(super) fn flip_rects(&mut self, source: glow::Texture, target: glow::Texture, rects: &[[i32; 6]]) -> Result<(), String> {
        self.flush_clears(|pending| pending == source.0 || pending == target.0);
        self.recorder.end_pass(&self.device);
        let [Some(from), Some(to)] = [source, target].map(|texture| self.images.get(texture.0)) else { return Err("no such texture".to_owned()) };
        let layers = vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1);
        let corners = |x0, y0, x1, y1| [vk::Offset3D { x: x0, y: y0, z: 0 }, vk::Offset3D { x: x1, y: y1, z: 1 }];
        let regions: Vec<_> = rects
            .iter()
            .map(|&[x, y, to_x, to_y, width, height]| {
                vk::ImageBlit::default()
                    .src_subresource(layers)
                    .src_offsets(corners(x, y + height, x + width, y))
                    .dst_subresource(layers)
                    .dst_offsets(corners(to_x, to_y, to_x + width, to_y + height))
            })
            .collect();
        let command = self.recorder.command;
        unsafe {
            self.device.barrier(command);
            self.device.device.cmd_blit_image(command, from.image, vk::ImageLayout::GENERAL, to.image, vk::ImageLayout::GENERAL, &regions, vk::Filter::NEAREST);
            self.device.copied(command);
        }
        Ok(())
    }

    fn ban_promotion(&mut self, pair: (NonZeroU32, NonZeroU32)) {
        let bal = self.promote_balance.entry(pair).or_insert(0);
        *bal = (*bal - 6).max(-24);
        if *bal < 2 {
            self.promote_depth.remove(&pair);
        }
    }

    fn reward_promotion_fields(
        balance: &mut HashMap<(NonZeroU32, NonZeroU32), i16>,
        promote_depth: &mut std::collections::HashSet<(NonZeroU32, NonZeroU32)>,
        pair: (NonZeroU32, NonZeroU32),
    ) {
        let bal = balance.entry(pair).or_insert(0);
        *bal = (*bal + 1).min(16);
        if *bal >= 2 {
            promote_depth.insert(pair);
        }
    }

    pub(super) fn purge_resident(&mut self) {
        self.resident.purge(&mut self.recorder);
        self.partner_depth.clear();
        self.prev_color_only.clear();
        self.promote_depth.clear();
        self.promote_balance.clear();
        self.no_tight_area.clear();
        self.no_depth_ro.clear();
    }

    pub(super) fn delete_texture(&mut self, texture: glow::Texture) {
        self.partner_depth.remove(&texture.0);
        self.partner_depth.retain(|_, d| *d != texture.0);
        self.prev_color_only.remove(&texture.0);
        self.promote_depth.retain(|&(c, d)| c != texture.0 && d != texture.0);
        self.promote_balance.retain(|&(c, d), _| c != texture.0 && d != texture.0);
        self.no_tight_area.retain(|&(c, d)| c != Some(texture.0) && d != Some(texture.0));
        self.no_depth_ro.retain(|&(c, d)| c != Some(texture.0) && d != Some(texture.0));
        self.clears.retain(|(pending, ..)| *pending != texture.0);
        if let Some(image) = self.images.remove(texture.0) {
            self.recorder.doomed.push_back((self.recorder.serial, Doomed::Image(image)));
        }
    }

    pub(super) fn delete_framebuffer(&mut self, framebuffer: glow::Framebuffer) {
        if self.recorder.pass == Some(framebuffer.0) {
            self.recorder.end_pass(&self.device);
        }
        if let Some(target) = self.targets.remove(framebuffer.0) {
            self.recorder.doomed.push_back((self.recorder.serial, Doomed::Framebuffer(target.framebuffer)));
        }
    }

    pub(super) fn delete_program(&mut self, program: glow::Program) {
        if let Some(program) = self.programs.remove(program.0) {
            let serial = self.recorder.serial;
            for (_, pipeline) in program.pipelines {
                self.recorder.doomed.push_back((serial, Doomed::Pipeline(pipeline)));
            }
            for stage in program.stages {
                self.let_go(stage);
            }
        }
    }

    pub(super) fn program(&mut self, vertex: &str, fragment: &str) -> Result<glow::Program, String> {
        let inputs = inputs_of(vertex);
        let [first, second] = stages(vertex, fragment);
        let vertex = self.module(first)?;
        let fragment = self.module(second).inspect_err(|_| self.let_go(first.0))?;
        let stages = [first.0, second.0];
        Ok(glow::NativeProgram(self.programs.insert(Program { vertex, fragment, stages, inputs, pipelines: Default::default(), name: None })))
    }

    /// a stage's module, shared by the programs with its source
    fn module(&mut self, (key, stage, source): (u64, naga::ShaderStage, &str)) -> Result<vk::ShaderModule, String> {
        if let Some((module, users)) = self.modules.get_mut(&key) {
            *users += 1;
            return Ok(*module);
        }
        let words = spirv(key, stage, source)?;
        let module = self.device.module(&words)?;
        self.modules.insert(key, (module, 1));
        Ok(module)
    }

    fn let_go(&mut self, key: u64) {
        let Some((module, users)) = self.modules.get_mut(&key) else { return };
        *users -= 1;
        if *users == 0 {
            let module = *module;
            self.modules.remove(&key);
            self.recorder.doomed.push_back((self.recorder.serial, Doomed::Module(module)));
        }
    }

    pub(super) fn clear(&mut self, texture: glow::Texture, kind: Kind, pixel: &[u8]) {
        self.clears.retain(|(old, ..)| *old != texture.0);
        self.clears.push((texture.0, kind, pixel.to_vec()));
    }

    /// what was recorded sent to the GPU, nothing waiting on it.
    pub(super) fn send(&mut self) -> Result<(), String> {
        self.flush_shadow_d32()?;
        if self.recorder.recorded == 0 {
            return Ok(());
        }
        self.recorder.submit(&self.device)
    }

    pub(super) fn finish(&mut self) -> Result<(), String> {
        self.flush_shadow_d32()?;
        let serial = self.recorder.serial;
        self.recorder.wait(&self.device, serial)
    }

    /// a screen's read back recorded, nothing waiting on it.
    pub(super) fn read_later(&mut self, texture: glow::Texture) -> Result<Read, String> {
        self.flush_clears(|pending| pending == texture.0);
        self.recorder.end_pass(&self.device);
        let image = self.images.get_mut(texture.0).ok_or("no such texture")?;
        let extent = image.extent;
        let size = (extent.0 * extent.1 * 4) as u64;
        let staging = match self.spare.iter().position(|spare| spare.size == size) {
            Some(at) => self.spare.swap_remove(at),
            None => self.device.readback(size)?,
        };
        self.device.record_read(self.recorder.command, image, &[(vk::ImageAspectFlags::COLOR, 4)], &staging);
        self.recorder.recorded += 1;
        Ok(Read { staging: Some(staging), extent, serial: self.recorder.serial })
    }

    /// an image in a display buffer GL has too.
    #[cfg(not(target_os = "android"))]
    pub(super) fn plane(&mut self, extent: (u32, u32), file: std::os::fd::OwnedFd, pitch: u32) -> Result<glow::Texture, String> {
        let image = self.device.plane_image(extent, file, pitch)?;
        Ok(glow::NativeTexture(self.images.insert(image)))
    }

    pub(super) fn can_plane(&self) -> bool {
        self.device.caps.planes
    }

    /// a screen drawn into a display buffer's image of its size, what that
    /// held before let go of.
    pub(super) fn draw_plane(&mut self, texture: glow::Texture, plane: glow::Texture) -> Result<Read, String> {
        self.flush_clears(|pending| pending == texture.0);
        self.recorder.end_pass(&self.device);
        let command = self.recorder.command;
        for (texture, layout) in [(texture, None), (plane, Some(vk::ImageLayout::UNDEFINED))] {
            let image = self.images.get_mut(texture.0).ok_or("no such texture")?;
            image.layout = layout.unwrap_or(image.layout);
            self.device.transition(command, image, vk::ImageLayout::GENERAL);
        }
        let [Some(from), Some(to)] = [texture, plane].map(|texture| self.images.get(texture.0)) else { return Err("no such texture".to_owned()) };
        let layers = vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1);
        let corners = [vk::Offset3D::default(), vk::Offset3D { x: to.extent.0 as i32, y: to.extent.1 as i32, z: 1 }];
        let region = vk::ImageBlit::default().src_subresource(layers).src_offsets(corners).dst_subresource(layers).dst_offsets(corners);
        unsafe {
            self.device.barrier(command);
            self.device.device.cmd_blit_image(command, from.image, vk::ImageLayout::GENERAL, to.image, vk::ImageLayout::GENERAL, &[region], vk::Filter::NEAREST);
            self.device.barrier(command);
        }
        let extent = to.extent;
        (self.recorder.pipeline, self.recorder.cache) = (vk::Pipeline::null(), Cache::default());
        self.recorder.recorded += 1;
        Ok(Read { staging: None, extent, serial: self.recorder.serial })
    }

    fn read_aspects(&mut self, texture: glow::Texture, aspects: &[(vk::ImageAspectFlags, u32)]) -> Result<Vec<Vec<u8>>, String> {
        let extent = self.images.get(texture.0).ok_or("no such texture")?.extent;
        self.read_aspects_rect(texture, (0, 0, extent.0, extent.1), aspects)
    }

    fn read_aspects_rect(&mut self, texture: glow::Texture, rect: (u32, u32, u32, u32), aspects: &[(vk::ImageAspectFlags, u32)]) -> Result<Vec<Vec<u8>>, String> {
        self.flush_clears(|pending| pending == texture.0);
        self.recorder.end_pass(&self.device);
        let image = self.images.get_mut(texture.0).ok_or("no such texture")?;
        let (x, y, width, height) = rect;
        if width == 0 || height == 0 || x.checked_add(width).is_none_or(|end| end > image.extent.0)
            || y.checked_add(height).is_none_or(|end| end > image.extent.1) {
            return Err("read rectangle outside the image".into());
        }
        let total: u64 = aspects.iter().map(|&(_, bytes_per_pixel)| (width * height * bytes_per_pixel).next_multiple_of(4) as u64).sum();
        if self.readback.as_ref().is_none_or(|staging| staging.size < total) {
            let staging = self.device.readback(total.next_power_of_two())?;
            if let Some(old) = self.readback.replace(staging) {
                self.recorder.doomed.push_back((self.recorder.serial, Doomed::Buffer(old)));
            }
        }
        let staging = self.readback.as_ref().expect("made above");
        let sizes = self.device.record_read_rect(self.recorder.command, image, rect, aspects, staging);
        self.finish()?;
        Ok(self.device.unpack(self.readback.as_ref().expect("made above"), (width, height), aspects, &sizes))
    }

    pub(super) fn read(&mut self, texture: glow::Texture, bytes_per_pixel: u32) -> Result<Vec<u8>, String> {
        self.flush_shadow_d32()?;
        Ok(self.read_aspects(texture, &[(vk::ImageAspectFlags::COLOR, bytes_per_pixel)])?.remove(0))
    }

    pub(super) fn read_rect(&mut self, texture: glow::Texture, rect: (u32, u32, u32, u32), bytes_per_pixel: u32) -> Result<Vec<u8>, String> {
        Ok(self.read_aspects_rect(texture, rect, &[(vk::ImageAspectFlags::COLOR, bytes_per_pixel)])?.remove(0))
    }

    /// a colour texture's pixels and size.
    pub(super) fn extent(&self, texture: glow::Texture) -> Result<(u32, u32), String> {
        Ok(self.images.get(texture.0).ok_or("no such texture")?.extent)
    }

    pub(super) fn can_share(&self) -> Option<([u8; 16], [u8; 16])> {
        self.device.caps.share.then_some(self.device.uuids)
    }

    /// a new image for the slot's screen to share with GL, once GL let go of
    /// the old one.
    pub(super) fn share_image(&mut self, slot: usize, extent: (u32, u32)) -> Result<Exported, String> {
        self.unshare(slot)?;
        let (image, size, memory) = self.device.shared_image(extent)?;
        let semaphores = self.device.shared_semaphore().and_then(|ready| {
            self.device.shared_semaphore().map(|done| (ready, done)).inspect_err(|_| {
                // SAFETY: made above, its descriptor ours and GL never saw it
                unsafe {
                    self.device.device.destroy_semaphore(ready.0, None);
                    libc::close(ready.1);
                }
            })
        });
        let ((ready, ready_fd), (done, done_fd)) = match semaphores {
            Ok(made) => made,
            Err(error) => {
                // SAFETY: the descriptor is ours and GL never saw it
                unsafe { libc::close(memory) };
                self.device.destroy_image(image);
                return Err(error);
            }
        };
        self.shared[slot] = Some((image, ready, done));
        Ok(Exported { memory: (size, memory), extent, ready: ready_fd, done: done_fd })
    }

    /// the slot's shared image let go of, once GL has.
    pub(super) fn unshare(&mut self, slot: usize) -> Result<(), String> {
        if let Some((image, ready, done)) = self.shared[slot].take() {
            self.finish()?;
            // SAFETY: the GPU finished with them above, GL before asking
            unsafe {
                self.device.device.destroy_semaphore(ready, None);
                self.device.device.destroy_semaphore(done, None);
            }
            self.device.destroy_image(image);
        }
        #[cfg(target_os = "android")]
        {
            self.buffers[slot] = None;
        }
        Ok(())
    }

    /// the screen copied into the slot's shared image and on to GL, after GL
    /// is done with the last copy when it said so.
    pub(super) fn share(&mut self, texture: glow::Texture, slot: usize, gl_done: bool) -> Result<(), String> {
        let (ready, done) = self.copy_shared(texture, slot, false)?;
        self.recorder.submit_with(&self.device, gl_done.then_some(done), Some(ready))
    }

    /// the copy into the slot's shared image recorded, the image handed to
    /// another driver's queue after where `foreign`; its semaphores.
    fn copy_shared(&mut self, texture: glow::Texture, slot: usize, foreign: bool) -> Result<(vk::Semaphore, vk::Semaphore), String> {
        self.flush_clears(|pending| pending == texture.0);
        self.recorder.end_pass(&self.device);
        let (Some(source), Some((target, ready, done))) = (self.images.get_mut(texture.0), self.shared[slot].as_mut()) else { return Err("no such texture".to_owned()) };
        let command = self.recorder.command;
        self.device.transition(command, source, vk::ImageLayout::GENERAL);
        if foreign {
            // what GL left in it is drawn over
            target.layout = vk::ImageLayout::UNDEFINED;
        }
        self.device.transition(command, target, vk::ImageLayout::GENERAL);
        let layers = vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1);
        let (width, height) = (source.extent.0.min(target.extent.0), source.extent.1.min(target.extent.1));
        let region = vk::ImageCopy::default().src_subresource(layers).dst_subresource(layers).extent(vk::Extent3D { width, height, depth: 1 });
        unsafe {
            self.device.barrier(command);
            self.device.device.cmd_copy_image(command, source.image, vk::ImageLayout::GENERAL, target.image, vk::ImageLayout::GENERAL, &[region]);
            self.device.barrier(command);
        }
        #[cfg(target_os = "android")]
        if foreign {
            let range = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1);
            let release = vk::ImageMemoryBarrier::default()
                .old_layout(vk::ImageLayout::GENERAL)
                .new_layout(vk::ImageLayout::GENERAL)
                .src_queue_family_index(self.device.family)
                .dst_queue_family_index(self.device.foreign)
                .image(target.image)
                .subresource_range(range)
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE);
            unsafe { self.device.device.cmd_pipeline_barrier(command, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::BOTTOM_OF_PIPE, vk::DependencyFlags::empty(), &[], &[], &[release]) };
        }
        Ok((*ready, *done))
    }

    pub(super) fn can_share_buffers(&self) -> bool {
        self.device.caps.buffers
    }

    /// a new hardware buffer for the slot's screen to share with GL, once GL
    /// let go of the old one.
    #[cfg(target_os = "android")]
    pub(super) fn share_buffer(&mut self, slot: usize, extent: (u32, u32)) -> Result<*mut vk::AHardwareBuffer, String> {
        self.unshare(slot)?;
        let (image, buffer) = self.device.buffer_image(extent)?;
        let semaphores = self.device.sync_semaphore().and_then(|ready| {
            self.device.sync_semaphore().map(|done| (ready, done)).inspect_err(|_| {
                // SAFETY: made above, unused
                unsafe { self.device.device.destroy_semaphore(ready, None) };
            })
        });
        let (ready, done) = match semaphores {
            Ok(made) => made,
            Err(error) => {
                self.device.destroy_image(image);
                return Err(error);
            }
        };
        let pointer = buffer.0;
        self.shared[slot] = Some((image, ready, done));
        self.buffers[slot] = Some(buffer);
        Ok(pointer)
    }

    /// the screen copied into the slot's hardware buffer, after GL's sync
    /// file for its last use of it where there is one; the copy's sync file
    /// for GL to wait for, -1 for one already done.
    #[cfg(target_os = "android")]
    pub(super) fn share_through_buffer(&mut self, texture: glow::Texture, slot: usize, gl_done: Option<i32>) -> Result<i32, String> {
        let (ready, done) = match self.copy_shared(texture, slot, true) {
            Ok(semaphores) => semaphores,
            Err(error) => {
                if let Some(fd) = gl_done.filter(|&fd| fd >= 0) {
                    // SAFETY: GL's, given to Vulkan, which never took it
                    unsafe { libc::close(fd) };
                }
                return Err(error);
            }
        };
        if let Some(fd) = gl_done {
            if let Err(error) = self.device.wait_for_sync_file(done, fd) {
                if fd >= 0 {
                    // SAFETY: as above, a failed import leaves it ours
                    unsafe { libc::close(fd) };
                }
                return Err(error);
            }
        }
        self.recorder.submit_with(&self.device, gl_done.map(|_| done), Some(ready))?;
        self.device.sync_file(ready)
    }

    pub(super) fn picture(&mut self, texture: glow::Texture) -> Result<(Vec<u8>, (u32, u32)), String> {
        let extent = self.images.get(texture.0).ok_or("no such texture")?.extent;
        Ok((self.read(texture, 4)?, extent))
    }

    /// a depth texture as GL's read_depth gives it: d24 | stencil << 24, little-endian words.
    pub(super) fn read_depth(&mut self, texture: glow::Texture) -> Result<Vec<u8>, String> {
        let extent = self.images.get(texture.0).ok_or("no such texture")?.extent;
        self.read_depth_rect(texture, (0, 0, extent.0, extent.1))
    }

    /// a rectangle of a depth texture packed as d24 | stencil << 24, little-endian words.
    pub(super) fn read_depth_rect(&mut self, texture: glow::Texture, rect: (u32, u32, u32, u32)) -> Result<Vec<u8>, String> {
        let image = self.images.get(texture.0).ok_or("no such texture")?;
        let (float, extent) = (image.format == vk::Format::D32_SFLOAT_S8_UINT, image.extent);
        // floats rounded to 24 bits a pixel at a time are slow on the CPU
        if float {
            let (program, packed) = match &mut self.depth_reader {
                Some((program, packed)) => (*program, packed.get(&extent).copied()),
                None => {
                    let program = self.compute(READ_DEPTH_COMPUTE_SOURCE)?;
                    self.depth_reader = Some((program, HashMap::new()));
                    (program, None)
                }
            };
            let packed = match packed {
                Some(packed) => packed,
                None => {
                    let packed = self.texture(vk::Format::R8G8B8A8_UNORM, extent)?;
                    self.depth_reader.as_mut().map(|(_, all)| all.insert(extent, packed));
                    packed
                }
            };
            self.dispatch(program, [texture, packed], &[("size", &[extent.0 as i32, extent.1 as i32])], (extent.0.div_ceil(8), extent.1.div_ceil(8)), [0, 0, extent.0 as i32, extent.1 as i32])?;
            return self.read_rect(packed, rect, 4);
        }
        let parts = self.read_aspects_rect(texture, rect, &[(vk::ImageAspectFlags::DEPTH, 4), (vk::ImageAspectFlags::STENCIL, 1)])?;
        let mut out = vec![0u8; parts[0].len()];
        for (p, (word, stencil)) in parts[0].chunks_exact(4).zip(&parts[1]).enumerate() {
            let word = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
            let depth = word & 0xFF_FFFF;
            out[p * 4..p * 4 + 4].copy_from_slice(&(depth | (*stencil as u32) << 24).to_le_bytes());
        }
        Ok(out)
    }

    fn pipeline(&mut self, program: NonZeroU32, baked: Baked, pass: vk::RenderPass, key: [u8; 16]) -> Result<vk::Pipeline, String> {
        let baked = Baked { blend: pipeline_blend(baked.blend), ..baked };
        let program = self.programs.get_mut(program).ok_or("no such program")?;
        if let Some(&pipeline) = program.pipelines.get(&(baked, pass, key)) {
            return Ok(pipeline);
        }
        let (bindings, attributes) = if key == TRIANGLES { vulkan::triangles_input() } else { shaded_input(&key[..program.inputs]) };
        let pipeline = self.device.pipeline(self.device.cache, &self.layout, pass, program.vertex, program.fragment, baked, (&bindings, &attributes, key))?;
        program.pipelines.insert((baked, pass, key), pipeline);
        if let (Some(name), Some(&(color, depth))) = (&program.name, self.passes.iter().find(|(_, &made)| made == pass).map(|(formats, _)| formats)) {
            let format = |format: Option<vk::Format>| format.map_or("-".to_owned(), |format| format.as_raw().to_string());
            let blend = baked.blend.map_or("-".to_owned(), |blend| format!("{blend:x}"));
            let key: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
            let line = format!("{blend} {:x} {} {} {} {key}\t{name:016x}", baked.color_mask, baked.depth_only as u8, format(color), format(depth));
            if let Some(path) = self.kept_at.as_deref().filter(|_| self.kept.insert(packed::fnv_bytes(line.as_bytes()))) {
                keep_pipeline(path, &line);
            }
        }
        Ok(pipeline)
    }

    /// a draw, held back while a pass into another target is open that it has
    /// nothing to do with, as games draw both eyes in turns. anything that
    /// depends on the order has those held drawn first.
    fn draw(&mut self, job: DrawJob) -> Result<(), String> {
        if self.shadow_d32_active.is_some() {
            return self.submit(job);
        }
        let target = job.framebuffer.0;
        let attachments = |exec: &VkExec, target| exec.targets.get(target).map_or([None; 2], |target| [target.color, target.depth]);
        let mine = attachments(self, target);
        let mut sampled = [None; 7];
        for (slot, (texture, _)) in sampled.iter_mut().zip(job.bound.iter().copied().chain(job.cube.map(|(texture, sampler)| (texture, Some(sampler))))) {
            *slot = Some(texture.0);
        }
        let samples = |texture: NonZeroU32| sampled.contains(&Some(texture));
        let apart = job.shadow.is_none() && !mine.into_iter().flatten().any(samples);
        let free = apart
            && !self.held_targets.iter().any(|&(of, texture)| samples(texture) || of != target && mine.contains(&Some(texture)))
            && !self.held_sources.iter().any(|&(of, texture)| of != target && mine.contains(&Some(texture)));
        if !free {
            self.release()?;
            return self.submit(job);
        }
        let Some(open) = self.recorder.pass.filter(|&open| open != target) else {
            return self.submit(job);
        };
        let theirs = attachments(self, open);
        if theirs.into_iter().flatten().any(|texture| samples(texture) || mine.contains(&Some(texture))) || self.held.len() >= HELD_MOST {
            self.release()?;
            return self.submit(job);
        }
        for texture in mine.into_iter().flatten() {
            if !self.held_targets.contains(&(target, texture)) {
                self.held_targets.push((target, texture));
            }
        }
        for texture in sampled.into_iter().flatten() {
            if !self.held_sources.contains(&(target, texture)) {
                self.held_sources.push((target, texture));
            }
        }
        self.held.push(job);
        Ok(())
    }

    /// the draws held back, one target's after another's.
    fn release(&mut self) -> Result<(), String> {
        if self.held.is_empty() {
            return Ok(());
        }
        self.held_targets.clear();
        self.held_sources.clear();
        let mut held = std::mem::take(&mut self.held);
        let mut order: Vec<NonZeroU32> = Vec::new();
        for job in &held {
            if !order.contains(&job.framebuffer.0) {
                order.push(job.framebuffer.0);
            }
        }
        held.sort_by_key(|job| order.iter().position(|&target| target == job.framebuffer.0));
        let mut done = Ok(());
        for job in held.drain(..) {
            let drawn = self.submit(job);
            done = done.and(drawn);
        }
        self.held = held;
        done
    }

    /// names a program by its line in the manifest, for the pipelines it
    /// makes to be kept for the next start
    pub(super) fn name_program(&mut self, program: glow::Program, name: u64) {
        if let Some(program) = self.programs.get_mut(program.0) {
            program.name = Some(name);
        }
    }

    /// the pipelines an earlier run kept, not to be kept again
    pub(super) fn kept_before<'a>(&mut self, lines: impl Iterator<Item = &'a str>) {
        self.kept.extend(lines.map(|line| packed::fnv_bytes(line.as_bytes())));
    }

    /// what shaders prepared here are good for: this driver, and what
    /// translates them
    pub(super) fn shaders_for(&self) -> String {
        let driver = format!("{} {} {TRANSLATOR:x}", self.device.name, self.device.driver);
        DRIVER.store(fnv(&[&driver]), std::sync::atomic::Ordering::Relaxed);
        driver
    }

    /// the compiler threads' side of this device
    pub(super) fn maker(&self) -> Result<Maker, String> {
        let pass = self.device.pass(Some(vk::Format::R8G8B8A8_UNORM), Some(self.device.depth_format()))?;
        Ok(Maker { device: self.device.clone(), layout: self.device.raster_layout()?, pass, made: Default::default() })
    }

    /// pipelines made and let go of at once with their programs, on a few
    /// threads, for the driver to keep the programs' shaders: the game's own
    /// pipelines with them come quick. says how many were made.
    pub(super) fn warm(&mut self, programs: &[glow::Program]) -> Result<usize, String> {
        let pass = self.pass(Some(vk::Format::R8G8B8A8_UNORM), Some(self.device.depth_format()))?;
        let stages: Vec<_> = programs.iter().filter_map(|program| self.programs.get(program.0)).map(|program| (program.vertex, program.fragment, program.inputs)).collect();
        // a cache of their own, the shaders in the driver's memory gone with it
        let cache = unsafe { self.device.device.create_pipeline_cache(&vk::PipelineCacheCreateInfo::default(), None) }.map_err(|error| format!("could not make a pipeline cache, {error}"))?;
        let (device, layout) = (&self.device, &self.layout);
        let (next, made) = (std::sync::atomic::AtomicUsize::new(0), std::sync::atomic::AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for _ in 0..warmers().min(stages.len()) {
                scope.spawn(|| {
                    while let Some(&(vertex, fragment, inputs)) = stages.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        let (bindings, attributes) = shaded_input(&ANY_INPUT[..inputs]);
                        match device.pipeline(cache, layout, pass, vertex, fragment, Baked { blend: None, color_mask: 0xF, depth_only: false }, (&bindings, &attributes, ANY_INPUT)) {
                            Ok(pipeline) => {
                                device.destroy_pipeline(pipeline);
                                made.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            Err(error) => log::warn!("could not make a pipeline before the game, {error}"),
                        }
                    }
                });
            }
        });
        unsafe { self.device.device.destroy_pipeline_cache(cache, None) };
        programs.iter().for_each(|&program| self.delete_program(program));
        Ok(made.into_inner())
    }

    /// a pipeline an earlier run kept, made before the game draws
    pub(super) fn make_kept(&mut self, program: glow::Program, line: &str) -> Result<(), String> {
        let fields: Vec<&str> = line.split('\t').next().unwrap_or_default().split(' ').collect();
        let &[blend, mask, depth_only, color, depth, key] = fields.as_slice() else { return Err("a kept pipeline's line has the wrong fields".into()) };
        let number = |field: &str| u32::from_str_radix(field, 16).map_err(|_| "a kept pipeline's line has a bad number".to_owned());
        let format = |field: &str| if field == "-" { Ok(None) } else { field.parse().map(|raw| Some(vk::Format::from_raw(raw))).map_err(|_| "a kept pipeline's line has a bad format".to_owned()) };
        let blend = if blend == "-" { None } else { Some(number(blend)?) };
        let baked = Baked { blend, color_mask: number(mask)?, depth_only: depth_only == "1" };
        let mut bytes = [0u8; 16];
        if key.len() != 32 {
            return Err("a kept pipeline's line has a bad key".into());
        }
        for (n, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&key[n * 2..n * 2 + 2], 16).map_err(|_| "a kept pipeline's line has a bad key".to_owned())?;
        }
        let pass = self.pass(format(color)?, format(depth)?)?;
        self.pipeline(program.0, baked, pass, bytes).map(|_| ())
    }

    pub(super) fn submit(&mut self, job: DrawJob) -> Result<(), String> {
        let viewport = match &job.geometry {
            Submit::Triangles { viewport, .. } | Submit::Shaded { viewport, .. } => *viewport,
        };
        if viewport[2] <= 0 || viewport[3] <= 0 {
            return Ok(());
        }
        let shadow_d32_target = job.shadow.filter(|_| job.shadow_d32).map(|t| t.0);
        if self.shadow_d32_active.as_ref().is_some_and(|a| Some(a.target) != shadow_d32_target) {
            self.flush_shadow_d32()?;
        }
        if let Some(texture) = job.shadow.filter(|_| !job.shadow_d32) {
            self.atomic(texture.0)?;
        }
        let device = &self.device;
        if let Some((id, bytes)) = &job.tables {
            match self.table_sets.get(id).filter(|&&(laps, at)| self.tables.holds(laps, at)) {
                Some(&(_, at)) => self.tables_at = at,
                None => {
                    let at = self.tables.push(device, &mut self.recorder, bytes, 0)?;
                    if self.table_sets.len() > 1024 {
                        self.table_sets.clear();
                    }
                    self.table_sets.insert(*id, (self.tables.laps, at));
                    self.tables_at = at;
                }
            }
        }
        let draw_at = match self.last_uniforms.filter(|&(hash, laps, at)| hash == job.uniforms_hash && self.uniforms.holds(laps, at)) {
            Some((.., at)) => at,
            None if device.pushes => 0,
            None => {
                let at = self.uniforms.push(device, &mut self.recorder, word_bytes(&job.uniforms), 0)?;
                self.last_uniforms = Some((job.uniforms_hash, self.uniforms.laps, at));
                at
            }
        };
        let inputs = self.programs.get(job.program.0).ok_or("no such program")?.inputs;
        let inputs_buffer = self.inputs.buffer.buffer;
        self.resident.draws += 1;
        let mut buffers = [inputs_buffer; 16];
        let mut offsets = [0u64; 16];
        let mut strides = [0u64; 16];
        let mut key = [0x34u8; 16];
        let mut vertex_offset = 0usize;
        let (shading_at, indexed) = match &job.geometry {
            Submit::Triangles { vertices, .. } => {
                key = TRIANGLES;
                let stride = vulkan::VERTEX_STRIDE as usize;
                vertex_offset = self.vertices.push(device, &mut self.recorder, vertices, stride)? / stride;
                buffers[0] = self.vertices.buffer.buffer;
                strides[0] = stride as u64;
                (None, None)
            }
            Submit::Shaded { uniforms, uniforms_hash, attributes, indices, count, range, resident_indices, .. } => {
                let shading_at = match self.last_shading.filter(|&(hash, laps, at)| hash == *uniforms_hash && self.shading.holds(laps, at)) {
                    Some((.., at)) => at,
                    None if device.pushes => 0,
                    None => {
                        let at = self.shading.push(device, &mut self.recorder, word_bytes(uniforms), 0)?;
                        self.last_shading = Some((*uniforms_hash, self.shading.laps, at));
                        at
                    }
                };
                let mut constants: [Option<[f32; 4]>; 16] = [None; 16];
                let mut arrays: [Option<(usize, u32)>; 16] = [None; 16];
                let mut array = |slot: usize, at: usize, attribute: &Attribute, constants: &mut [Option<[f32; 4]>; 16]| match *attribute {
                    Attribute::Array { offset, ty, count, stride } if slot < 16 => {
                        arrays[slot] = Some((at + offset, stride));
                        key[slot] = ((ty & 3) << 4 | count.clamp(1, 4)) as u8;
                    }
                    Attribute::Constant(value) if slot < 16 => constants[slot] = Some(value),
                    _ => {}
                };
                match attributes {
                    Attributes::Fetched { bytes, slots } => {
                        let common = slots
                            .iter()
                            .try_fold(None, |common: Option<u32>, attribute| match *attribute {
                                Attribute::Array { stride, .. } if stride == 0 || common.is_some_and(|common| common != stride) => Err(()),
                                Attribute::Array { stride, .. } => Ok(Some(stride)),
                                Attribute::Constant(_) => Ok(common),
                            })
                            .ok()
                            .flatten()
                            .map(|stride| stride as usize);
                        let align = common.map_or(16, |stride| (1..=16).map(|k| stride * k).find(|align| align % 16 == 0).unwrap_or(stride * 16));
                        let at = self.inputs.push(device, &mut self.recorder, bytes, align)?;
                        let base = match common {
                            Some(stride) => {
                                vertex_offset = at / stride;
                                0
                            }
                            None => at,
                        };
                        slots.iter().enumerate().for_each(|(slot, attribute)| array(slot, base, attribute, &mut constants));
                    }
                    Attributes::Resident { arrays: resident, slots, streamed } => {
                        let cached = crate::fast_with(crate::speedup::MESHES);
                        let mut sources = Vec::with_capacity(resident.len());
                        for (index, bytes) in resident.iter().enumerate() {
                            let is_streamed = index < 32 && (*streamed & (1u32 << index)) != 0;
                            let source = if !is_streamed && (cached || bytes.len() > super::STREAMED_BYTES) {
                                match self.resident.get_or_upload(device, &mut self.recorder, bytes) {
                                    Ok(found) => found,
                                    Err(_) => (self.inputs.buffer.buffer, self.inputs.push(device, &mut self.recorder, bytes, 16)?),
                                }
                            } else {
                                (self.inputs.buffer.buffer, self.inputs.push(device, &mut self.recorder, bytes, 16)?)
                            };
                            sources.push(source);
                        }
                        slots.iter().enumerate().for_each(|(slot, (index, attribute))| {
                            let (buf, at) = sources[*index];
                            if slot < 16 && matches!(attribute, Attribute::Array { .. }) {
                                buffers[slot] = buf;
                            }
                            array(slot, at, attribute, &mut constants);
                        });
                    }
                    Attributes::Packed { bytes, stride } => {
                        let vertex_bytes = (*stride).max(1) * 16;
                        vertex_offset = self.inputs.push(device, &mut self.recorder, bytes, vertex_bytes)? / vertex_bytes;
                        for slot in 0..(*stride).min(16) {
                            array(slot, 0, &Attribute::Array { offset: slot * 16, ty: 3, count: 4, stride: vertex_bytes as u32 }, &mut constants);
                        }
                    }
                }
                for slot in 0..16 {
                    if let Some(value) = constants[slot] {
                        if value.map(f32::to_bits) != self.current[slot].map(f32::to_bits) {
                            self.current[slot] = value;
                            self.current_at[slot] = None;
                        }
                    }
                    if slot >= inputs {
                        key[slot] = 0;
                        continue;
                    }
                    match arrays[slot] {
                        Some((at, stride)) => (offsets[slot], strides[slot]) = (at as u64, stride as u64),
                        None => {
                            let at = match self.current_at[slot].filter(|&(laps, at)| self.inputs.holds(laps, at)) {
                                Some((_, at)) => at,
                                None => {
                                    let mut bytes = [0u8; 16];
                                    for (word, value) in bytes.chunks_exact_mut(4).zip(self.current[slot]) {
                                        word.copy_from_slice(&value.to_le_bytes());
                                    }
                                    let at = self.inputs.push(device, &mut self.recorder, &bytes, 16)?;
                                    self.current_at[slot] = Some((self.inputs.laps, at));
                                    at
                                }
                            };
                            offsets[slot] = at as u64;
                        }
                    }
                }
                let use_resident_idx = crate::fast_with(crate::speedup::MESHES) || resident_indices.as_ref().is_some_and(|b| b.len() > super::STREAMED_BYTES);
                let (index_buffer, index_at, wide) = match resident_indices {
                    Some(bytes) if use_resident_idx => {
                        let wide = bytes.len() != *count as usize * 2;
                        let (buffer, at) = match self.resident.get_or_upload(device, &mut self.recorder, bytes) {
                            Ok(found) => found,
                            Err(_) => {
                                let at = self.indices.push(device, &mut self.recorder, bytes, 4)?;
                                (self.indices.buffer.buffer, at)
                            }
                        };
                        (buffer, at, wide)
                    }
                    _ => {
                        let index_bytes: &[u8] = resident_indices.as_deref().unwrap_or(indices);
                        let wide = index_bytes.len() != *count as usize * 2;
                        let index_at = self.indices.push(device, &mut self.recorder, index_bytes, 4)?;
                        (self.indices.buffer.buffer, index_at, wide)
                    }
                };
                (Some(shading_at), Some((index_buffer, index_at, wide, *count as u32, *range)))
            }
        };
        // a ring grown partway has this draw's arrays in two buffers: again, all in the new one
        if self.inputs.buffer.buffer != inputs_buffer {
            return self.submit(job);
        }
        let pipeline = if let Some(sh_tex) = shadow_d32_target {
            let extent = self.images.get(sh_tex).ok_or("no such shadow texture")?.extent;
            let whole = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: extent.0, height: extent.1 } };
            if self.shadow_d32_active.is_none() {
                if let Some(wasted) = self.recorder.end_pass(&self.device) {
                    self.ban_promotion(wasted);
                }
                if self.recorder.recorded >= SUBMIT_DRAWS {
                    self.recorder.submit(&self.device)?;
                }
                let mut clear_px: Option<[u8; 4]> = None;
                if let Some(pos) = self.clears.iter().position(|(t, ..)| *t == sh_tex) {
                    let (_, kind, px) = self.clears.swap_remove(pos);
                    if let Kind::Color(fmt) = kind {
                        clear_px = Some(fmt.decode(&px));
                    } else {
                        self.clears.push((sh_tex, kind, px));
                        self.flush_clears(|t| t == sh_tex);
                    }
                }
                self.ensure_shadow_d32_buf(extent)?;
                let (pass_clear, fb) = {
                    let buf = self.shadow_d32_buf.as_ref().ok_or("no shadow_d32 buf")?;
                    (buf.pass_clear, buf.fb)
                };
                let clear_val = [vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue { depth: 1.0, stencil: 0 } }];
                let info = vk::RenderPassBeginInfo::default()
                    .render_pass(pass_clear)
                    .framebuffer(fb)
                    .render_area(whole)
                    .clear_values(&clear_val);
                self.device.barrier(self.recorder.command);
                unsafe { self.device.device.cmd_begin_render_pass(self.recorder.command, &info, vk::SubpassContents::INLINE) };
                self.recorder.pass = Some(NonZeroU32::MAX);
                self.recorder.pass_area = whole;
                self.recorder.pass_depth_ro = false;
                self.recorder.pass_promoted = None;
                self.recorder.pass_used_depth = false;
                self.shadow_d32_active = Some(ShadowD32Active { target: sh_tex, extent, clear_px });
            } else if self.recorder.pass.is_none() {
                // Ring wrap submitted the command buffer mid-pass; resume D32 with LOAD.
                let (pass_load, fb) = {
                    let buf = self.shadow_d32_buf.as_ref().ok_or("no shadow_d32 buf")?;
                    (buf.pass_load, buf.fb)
                };
                let info = vk::RenderPassBeginInfo::default()
                    .render_pass(pass_load)
                    .framebuffer(fb)
                    .render_area(whole);
                self.device.barrier(self.recorder.command);
                unsafe { self.device.device.cmd_begin_render_pass(self.recorder.command, &info, vk::SubpassContents::INLINE) };
                self.recorder.pass = Some(NonZeroU32::MAX);
                self.recorder.pass_area = whole;
                self.recorder.pass_depth_ro = false;
                self.recorder.pass_promoted = None;
                self.recorder.pass_used_depth = false;
            }
            let pass_load = self.shadow_d32_buf.as_ref().ok_or("no shadow_d32 buf")?.pass_load;
            let baked = Baked { blend: None, color_mask: 0, depth_only: true };
            let pipeline = self.pipeline(job.program.0, baked, pass_load, key)?;
            self.recorder.recorded += 1;

            pipeline
        } else {
            let mut target_id = job.framebuffer.0;
            let orig_target = self.targets.get(target_id).ok_or("no such framebuffer")?;
            let (orig_color, orig_depth, orig_extent) = (orig_target.color, orig_target.depth, orig_target.extent);
            let sampled = || job.bound.iter().map(|(texture, _)| texture.0).chain(job.cube.map(|(texture, _)| texture.0));
            let writes_ds = job.depth_mask || job.stencil.is_some_and(|(_, _, writable)| writable);
            let [sx, sy, sw, sh] = job.scissor;
            let (sx0, sy0) = (sx.clamp(0, orig_extent.0 as i32), sy.clamp(0, orig_extent.1 as i32));
            let job_sc = vk::Rect2D {
                offset: vk::Offset2D { x: sx0, y: sy0 },
                extent: vk::Extent2D {
                    width: (sw - (sx0 - sx)).max(0).min(orig_extent.0 as i32 - sx0) as u32,
                    height: (sh - (sy0 - sy)).max(0).min(orig_extent.1 as i32 - sy0) as u32,
                },
            };

            // a pass with depth stays open for a draw into the same colors that
            // leaves depth alone.
            let mut merged_into_open = false;
            if let Some(open_id) = self.recorder.pass {
                if open_id != target_id && orig_color.is_some() && job.shadow.is_none() && orig_depth.is_none() && job.depth.is_none() && !writes_ds && job.stencil.is_none() {
                    if let Some(open_t) = self.targets.get(open_id) {
                        if open_t.color == orig_color
                            && open_t.extent == orig_extent
                            && open_t.depth.is_some()
                            && !sampled().any(|t| Some(t) == open_t.color || Some(t) == open_t.depth)
                            && !self.clears.iter().any(|(t, ..)| Some(*t) == open_t.depth)
                        {
                            target_id = open_id;
                            merged_into_open = true;
                        }
                    }
                }
            }

            // colors drawn without depth and then with it, again and again: opened
            // with it from the start, to stay in one pass.
            let mut promoted_pair: Option<(NonZeroU32, NonZeroU32)> = None;
            if !merged_into_open && self.recorder.pass.is_none_or(|open| open != target_id)
                && !job.overwrite_scissor && job.shadow.is_none()
                && orig_depth.is_none() && job.depth.is_none() && !writes_ds && job.stencil.is_none()
            {
                if let Some(c) = orig_color {
                    if !self.clears.iter().any(|(t, ..)| *t == c) {
                        if let Some(&d) = self.partner_depth.get(&c) {
                            if self.promote_depth.contains(&(c, d))
                                && !sampled().any(|t| t == c || t == d)
                                && !self.clears.iter().any(|(t, ..)| *t == d)
                            {
                                let found = self.targets.items.iter().enumerate().find_map(|(idx, t)| {
                                    let t = t.as_ref()?;
                                    (t.color == Some(c) && t.depth == Some(d) && t.extent == orig_extent)
                                        .then(|| NonZeroU32::new(idx as u32 + 1).unwrap())
                                });
                                if let Some(partner_fb) = found {
                                    target_id = partner_fb;
                                    promoted_pair = Some((c, d));
                                }
                            }
                        }
                    }
                }
            }

            let target = self.targets.get(target_id).ok_or("no such framebuffer")?;
            let (pass, framebuffer, extent, color, depth) = (target.pass, target.framebuffer, target.extent, target.color, target.depth);
            let baked = Baked { blend: job.blend.map(|(config, _)| config), color_mask: job.color_mask, depth_only: color.is_none() };
            let pipeline = self.pipeline(job.program.0, baked, pass, key)?;
            let area_miss = self.recorder.pass == Some(target_id) && {
                let a = self.recorder.pass_area;
                job_sc.offset.x < a.offset.x
                    || job_sc.offset.y < a.offset.y
                    || job_sc.offset.x as u32 + job_sc.extent.width > a.offset.x as u32 + a.extent.width
                    || job_sc.offset.y as u32 + job_sc.extent.height > a.offset.y as u32 + a.extent.height
            };
            let depth_upgrade = self.recorder.pass == Some(target_id) && self.recorder.pass_depth_ro && writes_ds;
            let has_pending_clear = self.recorder.pass == Some(target_id)
                && self.clears.iter().any(|(t, ..)| Some(*t) == color || Some(*t) == depth);
            if area_miss && !job.overwrite_scissor {
                self.no_tight_area.insert((color, depth));
            }
            if depth_upgrade {
                self.no_depth_ro.insert((color, depth));
            }
            if self.recorder.pass.is_some_and(|open| open != target_id)
                || sampled().any(|texture| Some(texture) == color || Some(texture) == depth)
                || area_miss
                || depth_upgrade
                || has_pending_clear
            {
                if let Some(wasted) = self.recorder.end_pass(&self.device) {
                    self.ban_promotion(wasted);
                }
            }
            if self.clears.iter().any(|(texture, ..)| sampled().any(|bound| bound == *texture)) {
                self.flush_clears(|texture| sampled().any(|bound| bound == texture));
            }
            // a long run of draws goes to the GPU between passes, as GL's drivers
            // send theirs, to be drawn while the rest are recorded
            if self.recorder.pass.is_none() && self.recorder.recorded >= SUBMIT_DRAWS {
                self.recorder.submit(&self.device)?;
            }
            self.recorder.recorded += 1;
            let device = &self.device;
            let command = self.recorder.command;
            let whole = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: extent.0, height: extent.1 } };
            if self.recorder.pass.is_none() {
                // what is cleared first need not be loaded
                let mut values = [vk::ClearValue::default(); 2];
                let mut cleared = [false; 2];
                let clears = &mut self.clears;
                clears.retain(|(texture, kind, pixel)| {
                    let Some(n) = [color, depth].iter().position(|attachment| *attachment == Some(*texture)) else { return true };
                    (values[n], cleared[n]) = (clear_value(*kind, pixel).1, true);
                    false
                });
                if let Some(c) = color {
                    if let Some(d) = depth {
                        self.partner_depth.insert(c, d);
                        if cleared == [false, false] && self.prev_color_only.remove(&c) == Some(true) {
                            Self::reward_promotion_fields(&mut self.promote_balance, &mut self.promote_depth, (c, d));
                        } else if cleared[0] || cleared[1] {
                            self.prev_color_only.remove(&c);
                        }
                    } else if !merged_into_open {
                        if cleared[0] {
                            self.prev_color_only.remove(&c);
                        } else if self.partner_depth.contains_key(&c) {
                            self.prev_color_only.insert(c, true);
                        }
                    }
                }
                // only the tiles drawn to are loaded, for a screen inside a bigger
                // picture. not again where a draw went past them.
                let render_area = if cleared == [false, false] && !area_miss && job_sc.extent.width > 0 && job_sc.extent.height > 0 {
                    let ax0 = (job_sc.offset.x as u32) & !15;
                    let ay0 = (job_sc.offset.y as u32) & !15;
                    let ax1 = ((job_sc.offset.x as u32 + job_sc.extent.width + 15) & !15).min(extent.0);
                    let ay1 = ((job_sc.offset.y as u32 + job_sc.extent.height + 15) & !15).min(extent.1);
                    let tw = ax1.saturating_sub(ax0);
                    let th = ay1.saturating_sub(ay0);
                    let full_subscreen = tw == extent.0 && th >= extent.1 / 2 && th < extent.1
                        && !self.no_tight_area.contains(&(color, depth));
                    if full_subscreen || job.overwrite_scissor {
                        vk::Rect2D {
                            offset: vk::Offset2D { x: ax0 as i32, y: ay0 as i32 },
                            extent: vk::Extent2D { width: tw, height: th },
                        }
                    } else {
                        whole
                    }
                } else {
                    whole
                };
                let want_dc = color.is_some() && depth.is_none() && !cleared[0]
                    && job.overwrite_scissor
                    && render_area == job_sc
                    && render_area.extent.width > 0 && render_area.extent.height > 0;
                let load_key = [
                    if cleared[0] { 1u8 } else if want_dc { 2u8 } else { 0u8 },
                    if cleared[1] { 1u8 } else { 0u8 },
                ];
                let depth_ro = device.caps.store_op_none && depth.is_some() && !cleared[1] && !writes_ds && !self.no_depth_ro.contains(&(color, depth));
                let pass = match ((load_key, depth_ro), self.clearing.get(&(pass, load_key, depth_ro))) {
                    (([0, 0], false), _) => pass,
                    (_, Some(&pass)) => pass,
                    _ => {
                        let formats = self.passes.iter().find(|(_, known)| **known == pass).map(|(formats, _)| *formats).ok_or("a pass of no formats")?;
                        let loads = load_key.map(|k| match k {
                            1 => vk::AttachmentLoadOp::CLEAR,
                            2 => vk::AttachmentLoadOp::DONT_CARE,
                            _ => vk::AttachmentLoadOp::LOAD,
                        });
                        let stores = [
                            vk::AttachmentStoreOp::STORE,
                            if depth_ro { vk::AttachmentStoreOp::NONE } else { vk::AttachmentStoreOp::STORE },
                        ];
                        let made = device.pass_with_ops(formats.0, formats.1, loads, stores)?;
                        self.clearing.insert((pass, load_key, depth_ro), made);
                        made
                    }
                };
                let values = if color.is_none() { &values[1..] } else { &values[..] };
                let info = vk::RenderPassBeginInfo::default().render_pass(pass).framebuffer(framebuffer).render_area(render_area).clear_values(values);
                unsafe { device.device.cmd_begin_render_pass(command, &info, vk::SubpassContents::INLINE) };
                self.recorder.pass = Some(target_id);
                self.recorder.pass_area = render_area;
                self.recorder.pass_depth_ro = depth_ro;
                self.recorder.pass_promoted = promoted_pair;
                self.recorder.pass_used_depth = false;
            }
            if orig_depth.is_some() || job.depth.is_some() || writes_ds || job.stencil.is_some() {
                if !self.recorder.pass_used_depth {
                    if let Some(pair) = self.recorder.pass_promoted {
                        Self::reward_promotion_fields(&mut self.promote_balance, &mut self.promote_depth, pair);
                    }
                }
                self.recorder.pass_used_depth = true;
            }
            let mut i = 0;
            while i < self.clears.len() {
                let (texture, kind, pixel) = &self.clears[i];
                if Some(*texture) != color && Some(*texture) != depth {
                    i += 1;
                    continue;
                }
                let (aspect, value) = clear_value(*kind, pixel);
                let attachment = vk::ClearAttachment::default().aspect_mask(aspect).color_attachment(0).clear_value(value);
                let rect = vk::ClearRect { rect: whole, base_array_layer: 0, layer_count: 1 };
                unsafe { device.device.cmd_clear_attachments(command, &[attachment], &[rect]) };
                self.clears.swap_remove(i);
            }
            pipeline
        };
        let device = &self.device;
        let dynamic = device.dynamic.as_ref().ok_or("no extended dynamic state")?;
        let push = device.push.as_ref().ok_or("no push descriptors")?;
        let command = self.recorder.command;
        let cull = match &job.geometry {
            Submit::Shaded { cull, .. } => *cull,
            Submit::Triangles { .. } => 0,
        };
        let [x, y, width, height] = job.scissor;
        let (x0, y0) = (x.max(0), y.max(0));
        let scissor = vk::Rect2D { offset: vk::Offset2D { x: x0, y: y0 }, extent: vk::Extent2D { width: (width - (x0 - x)).max(0) as u32, height: (height - (y0 - y)).max(0) as u32 } };
        let constant = job.blend.map_or([0.0; 4], |(_, color)| color.to_le_bytes().map(|c| c as f32 / 255.0));
        let cache = &mut self.recorder.cache;
        let mut image_infos = [([vk::DescriptorImageInfo::default()], [vk::DescriptorImageInfo::default()]); 7];
        let mut changed = [false; 7];
        for (unit, (texture, sampler)) in job.bound.iter().map(|&(texture, sampler)| (texture, sampler)).chain(job.cube.map(|(texture, sampler)| (texture, Some(sampler)))).enumerate() {
            let view = self.images.get(texture.0).ok_or("no such bound texture")?.sampled;
            let sampler = sampler.and_then(|sampler| self.samplers.get(sampler.0).copied()).unwrap_or(self.nearest);
            if cache.images[unit] != Some((view, sampler)) {
                cache.images[unit] = Some((view, sampler));
                changed[unit] = true;
                image_infos[unit] = ([vk::DescriptorImageInfo::default().image_view(view).image_layout(vk::ImageLayout::GENERAL)], [vk::DescriptorImageInfo::default().sampler(sampler)]);
            }
        }
        let shadow_info = match job.shadow.filter(|_| !job.shadow_d32) {
            Some(texture) => {
                let view = self.images.get(texture.0).ok_or("no such shadow texture")?.atomic;
                (cache.shadow != Some(view)).then(|| {
                    cache.shadow = Some(view);
                    [vk::DescriptorImageInfo::default().image_view(view).image_layout(vk::ImageLayout::GENERAL)]
                })
            }
            None => None,
        };
        let shading_words = match &job.geometry {
            Submit::Shaded { uniforms, .. } => uniforms.len() as u64 * 4,
            Submit::Triangles { .. } => 0,
        };
        let buffer_infos = [
            (vulkan::DRAW, vk::DescriptorType::UNIFORM_BUFFER, self.uniforms.buffer.buffer, Some((draw_at as u64, job.uniforms.len() as u64 * 4))),
            (vulkan::TABLES, vk::DescriptorType::STORAGE_BUFFER, self.tables.buffer.buffer, Some((self.tables_at as u64, TABLES_SIZE as u64))),
            (vulkan::SHADING, vk::DescriptorType::UNIFORM_BUFFER, self.shading.buffer.buffer, shading_at.map(|at| (at as u64, shading_words))),
        ];
        let mut buffer_info = [[vk::DescriptorBufferInfo::default()]; 3];
        let mut buffer_changed = [false; 3];
        for (i, &(binding, _, buffer, range)) in buffer_infos.iter().enumerate() {
            if device.pushes && binding != vulkan::TABLES {
                continue;
            }
            if let Some((offset, size)) = range.filter(|&(offset, size)| cache.buffers[i] != Some((buffer, offset, size))) {
                cache.buffers[i] = Some((buffer, offset, size));
                buffer_changed[i] = true;
                buffer_info[i] = [vk::DescriptorBufferInfo::default().buffer(buffer).offset(offset).range(size)];
            }
        }
        let mut writes: [vk::WriteDescriptorSet; 18] = Default::default();
        let mut count = 0;
        for unit in (0..7).filter(|&unit| changed[unit]) {
            writes[count] = vk::WriteDescriptorSet::default().dst_binding(unit as u32).descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&image_infos[unit].0);
            writes[count + 1] = vk::WriteDescriptorSet::default().dst_binding(vulkan::SAMPLERS + unit as u32).descriptor_type(vk::DescriptorType::SAMPLER).image_info(&image_infos[unit].1);
            count += 2;
        }
        if let Some(info) = &shadow_info {
            writes[count] = vk::WriteDescriptorSet::default().dst_binding(vulkan::SHADOW).descriptor_type(vk::DescriptorType::STORAGE_IMAGE).image_info(info);
            count += 1;
        }
        for (i, &(binding, kind, ..)) in buffer_infos.iter().enumerate() {
            if buffer_changed[i] {
                writes[count] = vk::WriteDescriptorSet::default().dst_binding(binding).descriptor_type(kind).buffer_info(&buffer_info[i]);
                count += 1;
            }
        }
        let all = vk::StencilFaceFlags::FRONT_AND_BACK;
        unsafe {
            if self.recorder.pipeline != pipeline {
                device.device.cmd_bind_pipeline(command, vk::PipelineBindPoint::GRAPHICS, pipeline);
                self.recorder.pipeline = pipeline;
            }
            let viewport_key = [viewport[0] as u32, viewport[1] as u32, viewport[2] as u32, viewport[3] as u32, job.depth_range.0.to_bits(), job.depth_range.1.to_bits()];
            if cache.viewport != Some(viewport_key) {
                device.device.cmd_set_viewport(command, 0, &[vk::Viewport { x: viewport[0] as f32, y: viewport[1] as f32, width: viewport[2] as f32, height: viewport[3] as f32, min_depth: job.depth_range.0, max_depth: job.depth_range.1 }]);
                cache.viewport = Some(viewport_key);
            }
            if cache.scissor != Some(job.scissor) {
                device.device.cmd_set_scissor(command, 0, &[scissor]);
                cache.scissor = Some(job.scissor);
            }
            let constant_key = constant.map(f32::to_bits);
            if cache.constant != Some(constant_key) {
                device.device.cmd_set_blend_constants(command, &constant);
                cache.constant = Some(constant_key);
            }
            let depth_op = job.depth.and_then(|func| COMPARES.iter().position(|&f| f == func)).map_or(vk::CompareOp::ALWAYS, |i| COMPARE_OPS[i]);
            let depth_op = if job.shadow_d32 { vk::CompareOp::LESS } else { depth_op };
            let depth_key = (job.shadow_d32 || job.depth.is_some(), depth_op.as_raw(), job.shadow_d32 || job.depth_mask);
            if cache.depth != Some(depth_key) {
                dynamic.cmd_set_depth_test_enable(command, depth_key.0);
                dynamic.cmd_set_depth_compare_op(command, depth_op);
                dynamic.cmd_set_depth_write_enable(command, depth_key.2);
                cache.depth = Some(depth_key);
            }
            match job.stencil.filter(|_| !job.shadow_d32) {
                Some(stencil @ (test, op, writable)) if cache.stencil != Some(stencil) => {
                    dynamic.cmd_set_stencil_test_enable(command, true);
                    dynamic.cmd_set_stencil_op(command, all, VK_STENCIL_OPS[(op & 7) as usize], VK_STENCIL_OPS[((op >> 8) & 7) as usize], VK_STENCIL_OPS[((op >> 4) & 7) as usize], COMPARE_OPS[((test >> 4) & 7) as usize]);
                    device.device.cmd_set_stencil_reference(command, all, (test >> 16) & 0xFF);
                    device.device.cmd_set_stencil_compare_mask(command, all, (test >> 24) & 0xFF);
                    device.device.cmd_set_stencil_write_mask(command, all, if writable { (test >> 8) & 0xFF } else { 0 });
                    (cache.stencil, cache.stencil_off) = (Some(stencil), false);
                }
                None if !cache.stencil_off => {
                    dynamic.cmd_set_stencil_test_enable(command, false);
                    dynamic.cmd_set_stencil_op(command, all, vk::StencilOp::KEEP, vk::StencilOp::KEEP, vk::StencilOp::KEEP, vk::CompareOp::ALWAYS);
                    device.device.cmd_set_stencil_reference(command, all, 0);
                    device.device.cmd_set_stencil_compare_mask(command, all, 0);
                    device.device.cmd_set_stencil_write_mask(command, all, 0);
                    (cache.stencil, cache.stencil_off) = (None, true);
                }
                _ => {}
            }
            if cache.cull != Some(cull) {
                dynamic.cmd_set_cull_mode(command, match cull & 3 {
                    0 => vk::CullModeFlags::NONE,
                    1 => vk::CullModeFlags::FRONT,
                    _ => vk::CullModeFlags::BACK,
                });
                dynamic.cmd_set_front_face(command, if cull & 4 != 0 { vk::FrontFace::COUNTER_CLOCKWISE } else { vk::FrontFace::CLOCKWISE });
                cache.cull = Some(cull);
            }
            if device.pushes {
                if let Submit::Shaded { uniforms, uniforms_hash, .. } = &job.geometry {
                    if cache.pushed[0] != Some(*uniforms_hash) {
                        cache.pushed[0] = Some(*uniforms_hash);
                        device.device.cmd_push_constants(command, self.layout.pipeline, vk::ShaderStageFlags::VERTEX, 0, word_bytes(uniforms));
                    }
                }
                if cache.pushed[1] != Some(job.uniforms_hash) {
                    cache.pushed[1] = Some(job.uniforms_hash);
                    device.device.cmd_push_constants(command, self.layout.pipeline, vk::ShaderStageFlags::FRAGMENT, vulkan::DRAW_AT, word_bytes(&job.uniforms));
                }
            }
            if count > 0 {
                push.cmd_push_descriptor_set(command, vk::PipelineBindPoint::GRAPHICS, self.layout.pipeline, 0, &writes[..count]);
            }
            let slots = match indexed {
                None => 1,
                Some(_) => inputs,
            };
            let mut first = slots;
            for slot in 0..slots {
                let binding = Some((buffers[slot], offsets[slot], strides[slot]));
                if cache.vertices[slot] != binding {
                    cache.vertices[slot] = binding;
                    first = first.min(slot);
                }
            }
            if first < slots {
                dynamic.cmd_bind_vertex_buffers2(command, first as u32, &buffers[first..slots], &offsets[first..slots], None, Some(&strides[first..slots]));
            }
            match indexed {
                None => {
                    let count = match &job.geometry {
                        Submit::Triangles { count, .. } => *count as u32,
                        Submit::Shaded { .. } => 0,
                    };
                    device.device.cmd_draw(command, count, 1, vertex_offset as u32, 0);
                }
                Some((index_buffer, index_at, wide, count, range)) => {
                    if cache.index != Some((index_buffer, wide)) {
                        device.device.cmd_bind_index_buffer(command, index_buffer, 0, if wide { vk::IndexType::UINT32 } else { vk::IndexType::UINT16 });
                        cache.index = Some((index_buffer, wide));
                    }
                    if let Some(set) = device.index_range {
                        unsafe { set(command, range.0, range.1) };
                    }
                    device.device.cmd_draw_indexed(command, count, 1, (index_at / if wide { 4 } else { 2 }) as u32, vertex_offset as i32, 0);
                }
            }
        }
        if job.shadow.is_some() && !job.shadow_d32 {
            self.recorder.end_pass(&self.device);
        }
        self.recorder.stand_in += job.stand_in;
        if self.recorder.stand_in > super::STAND_IN_PIXELS {
            self.recorder.submit(&self.device)?;
        }
        SHARED.give(job.uniforms);
        match job.geometry {
            Submit::Triangles { vertices, .. } => BYTES.give(vertices),
            Submit::Shaded { uniforms, attributes, indices, .. } => {
                SHARED.give(uniforms);
                match attributes {
                    Attributes::Fetched { bytes, .. } | Attributes::Packed { bytes, .. } => BYTES.give(bytes),
                    Attributes::Resident { arrays, slots, .. } => {
                        ARRAYS.give(arrays);
                        SLOTS.give(slots);
                    }
                }
                BYTES.give(indices);
            }
        }
        Ok(())
    }
}

impl Drop for VkExec {
    fn drop(&mut self) {
        let device = &self.device;
        unsafe {
            let _ = device.device.device_wait_idle();
            let _ = self.recorder.retire(device, u64::MAX);
            for program in self.programs.drain() {
                for (_, pipeline) in program.pipelines {
                    device.destroy_pipeline(pipeline);
                }
            }
            for (_, (module, _)) in self.modules.drain() {
                device.device.destroy_shader_module(module, None);
            }
            for target in self.targets.drain() {
                device.device.destroy_framebuffer(target.framebuffer, None);
            }
            self.resident.destroy(&self.device);
            for (_, pass) in self.clearing.drain() {
                device.device.destroy_render_pass(pass, None);
            }
            for (_, pass) in self.passes.drain() {
                device.device.destroy_render_pass(pass, None);
            }
            for sampler in self.samplers.drain().chain([self.nearest]) {
                device.device.destroy_sampler(sampler, None);
            }
            for compute in self.computes.drain() {
                device.device.destroy_pipeline(compute.pipeline, None);
                device.device.destroy_shader_module(compute.module, None);
                if let Some(paint) = compute.paint {
                    device.device.destroy_pipeline(paint.pipeline, None);
                    device.device.destroy_shader_module(paint.fragment, None);
                }
            }
            if let Some(buf) = self.shadow_d32_buf.take() {
                device.device.destroy_framebuffer(buf.fb, None);
            }
            for paint in [self.shadow_d32_paint_clear.take(), self.shadow_d32_paint_merge.take()].into_iter().flatten() {
                device.device.destroy_pipeline(paint.pipeline, None);
                device.device.destroy_shader_module(paint.fragment, None);
            }
            if let Some((vertex, pass)) = self.painter.take() {
                device.device.destroy_shader_module(vertex, None);
                device.device.destroy_render_pass(pass, None);
            }
            if let Some(layout) = self.compute_layout.take() {
                device.device.destroy_pipeline_layout(layout.pipeline, None);
                device.device.destroy_descriptor_set_layout(layout.set, None);
            }
            if let Some(clock) = self.recorder.clock.take() {
                device.device.destroy_semaphore(clock.semaphore, None);
            }
            device.device.destroy_command_pool(self.recorder.pool, None);
            device.device.destroy_pipeline_layout(self.layout.pipeline, None);
            device.device.destroy_descriptor_set_layout(self.layout.set, None);
        }
        for (image, ready, done) in self.shared.iter_mut().filter_map(Option::take) {
            // SAFETY: the device is idle above
            unsafe {
                self.device.device.destroy_semaphore(ready, None);
                self.device.device.destroy_semaphore(done, None);
            }
            self.device.destroy_image(image);
        }
        let images: Vec<Image> = self.images.drain().collect();
        for image in images {
            self.device.destroy_image(image);
        }
        for buffer in [&self.vertices, &self.uniforms, &self.shading, &self.inputs, &self.indices, &self.tables, &self.staging].map(|ring| &ring.buffer).into_iter().chain(&self.readback).chain(&self.spare).chain(&self.scratch) {
            self.device.destroy_buffer(buffer);
        }
    }
}

/// ADD with ONE and ZERO is a plain copy, drawn with the unblended pipeline.
fn pipeline_blend(blend: Option<u32>) -> Option<u32> {
    blend.filter(|&config| (config & 0xFFFF_0707) != 0x0101_0000)
}

#[cfg(test)]
mod tests {
    use super::tests_support::{fragments, small_draw};
    use super::*;

    #[test]
    fn depth_strip_matches_full_scale_including_stencil() {
        let mut exec = match VkExec::new() {
            Ok(exec) => exec,
            Err(error) => return eprintln!("no Vulkan here, skipped: {error}"),
        };
        for q in [7, 8] {
            let format = exec.device.depth_format();
            let n = q * 8;
            let source = exec.texture(format, (n, n)).unwrap();
            let full = exec.texture(format, (32, 32)).unwrap();
            let strip = exec.texture(format, (32, 32)).unwrap();
            let words: Vec<u8> = (0..n*n).flat_map(|i| i.wrapping_mul(0x1030709).to_ne_bytes()).collect();
            exec.upload_depth(source, 0, (n, n), &words).unwrap();
            let n = n as i32;
            exec.blit(source, full, &[[0, 0, n, n, 0, 0, 32, 32]]).unwrap();
            let reference = exec.read_depth(full).unwrap();
            for y in [0, 8, 24] {
                exec.blit(source, strip, &[[0, y*n/32, n, (y+8)*n/32, 0, y, 32, y+8]]).unwrap();
                let actual = exec.read_depth_rect(strip, (8, y as u32, 16, 8)).unwrap();
                for row in 0..8 {
                    let pos = ((y as usize + row) * 32 + 8) * 4;
                    assert_eq!(&actual[row*64..row*64+64], &reference[pos..pos+64]);
                }
            }
            assert!(exec.read_depth_rect(strip, (31, 0, 2, 8)).is_err());
        }
    }

    #[test]
    fn source_replace_shares_the_unblended_pipeline() {
        assert_eq!(pipeline_blend(Some(0x0101_0000)), None);
        for bit in [0, 1, 2, 8, 9, 10, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31] {
            let other = Some(0x0101_0000 ^ (1 << bit));
            assert_eq!(pipeline_blend(other), other);
        }
    }

    #[test]
    fn afbc_drops_storage_and_lazy_upgrades_cleanly() {
        let Ok(mut vk) = VkExec::new() else { return };
        if !vk.device.paints { return; }
        let tex = vk.texture(vk::Format::R8G8B8A8_UNORM, (32, 32)).unwrap();
        assert!(!vk.images.get(tex.0).unwrap().has_storage, "RGBA8 attachment must omit STORAGE when paints=true");
        vk.clear(tex, Kind::Color(crate::format::ColorFormat::Rgba8), &[255, 30, 20, 10]);
        vk.ensure_storage(tex.0).unwrap();
        assert!(vk.images.get(tex.0).unwrap().has_storage, "ensure_storage must upgrade image");
        let (got, _) = vk.picture(tex).unwrap();
        assert_eq!(&got[..4], &[10, 20, 30, 255], "ensure_storage must preserve contents");
    }

    #[test]
    fn direct_transfer_matches_general_all_formats_and_flips() {
        let Ok(mut vk) = VkExec::new() else { return };
        if !vk.device.paints { return; }
        let (w, h) = (32u32, 24u32);
        let src = vk.texture(vk::Format::R8G8B8A8_UNORM, (w, h)).unwrap();
        let dst_dir = vk.texture(vk::Format::R8G8B8A8_UNORM, (w, h)).unwrap();
        let dst_ref = vk.texture(vk::Format::R8G8B8A8_UNORM, (w, h)).unwrap();
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                pixels[i] = ((x * 7 + y * 13) & 0xFF) as u8;
                pixels[i + 1] = ((x * 11 + y * 5 + 37) & 0xFF) as u8;
                pixels[i + 2] = ((x * 3 + y * 19 + 91) & 0xFF) as u8;
                pixels[i + 3] = ((x * 17 + y * 23) & 0xFF) as u8;
            }
        }
        vk.upload(src, &pixels).unwrap();
        let dummy = vk.compute(super::sources::TRANSFER_SOURCE).unwrap();
        for input in [0i32, 1] {
            for output in 0i32..=4 {
                for flip in [0i32, 1] {
                    let vals: &[(&str, &[i32])] = &[
                        ("size", &[w as i32, h as i32]),
                        ("scale", &[1, 1]),
                        ("flip", &[flip]),
                        ("input_format", &[input]),
                        ("output_format", &[output]),
                        ("input_height", &[h as i32]),
                        ("source_height", &[h as i32]),
                        ("output_height", &[h as i32]),
                        ("source_row", &[0]),
                        ("source_column", &[0]),
                        ("target_row", &[0]),
                    ];
                    vk.dispatch(dummy, [src, dst_dir], vals, (w.div_ceil(8), h.div_ceil(8)), [0, 0, w as i32, h as i32]).unwrap();
                    let ref_prog = vk.transfer([-1, 0, w as i32, h as i32], vals).unwrap();
                    let compute = vk.computes.get(ref_prog.0).unwrap();
                    let layout = vk.compute_layout.as_ref().unwrap();
                    let (paint, (_, pass)) = (compute.paint.as_ref().unwrap(), vk.painter.unwrap());
                    VkExec::draw_copy(&vk.device, &mut vk.recorder, &mut vk.images, (paint, pass, layout.pipeline, vk.nearest), [src, dst_ref], vals, [0, 0, w as i32, h as i32]).unwrap();
                    let (got, _) = vk.picture(dst_dir).unwrap();
                    let (want, _) = vk.picture(dst_ref).unwrap();
                    assert_eq!(got, want, "direct_fragment mismatch for input={input} output={output} flip={flip}");
                }
            }
        }
    }

    #[test]
    fn vk_resident_caches_and_evicts_slabs() {
        let Ok(mut vk) = VkExec::new() else { return };
        let a: Arc<[u8]> = Arc::from(vec![0x5Au8; 1024]);
        let b: Arc<[u8]> = Arc::from(vec![0xA5u8; 2048]);
        vk.resident.draws = 1;
        let (buf1, at1) = vk.resident.get_or_upload(&vk.device, &mut vk.recorder, &a).unwrap();
        let (buf2, at2) = vk.resident.get_or_upload(&vk.device, &mut vk.recorder, &b).unwrap();
        assert_eq!(buf1, buf2, "small arrays pack into the same 2 MiB slab");
        assert_eq!((at1, at2), (0, 1024));
        vk.resident.draws = 2;
        let (buf1_hit, at1_hit) = vk.resident.get_or_upload(&vk.device, &mut vk.recorder, &a).unwrap();
        assert_eq!((buf1_hit, at1_hit), (buf1, at1));
        assert_eq!(vk.resident.slabs.len(), 1);
    }

    #[test]
    fn aa_cap_transfer_480x800_to_480x800_exact() {
        let mut exec = match VkExec::new() {
            Ok(exec) => exec,
            Err(error) => return eprintln!("no Vulkan here, skipped: {error}"),
        };
        let src = exec.texture(vk::Format::R8G8B8A8_UNORM, (480, 800)).unwrap();
        let dst = exec.texture(vk::Format::R8G8B8A8_UNORM, (480, 800)).unwrap();
        let bytes: Vec<u8> = (0..480 * 800 * 4u32).map(|i| (i.wrapping_mul(7919) ^ (i >> 7)) as u8).collect();
        exec.upload(src, &bytes).unwrap();
        exec.upload(dst, &vec![0; 480 * 800 * 4]).unwrap();
        let prog = exec.compute(super::sources::TRANSFER_SOURCE).unwrap();
        let values: [(&str, &[i32]); 11] = [
            ("scale", &[1, 1]),
            ("size", &[480, 800]),
            ("input_height", &[800]),
            ("output_height", &[800]),
            ("flip", &[0]),
            ("input_format", &[0]),
            ("output_format", &[0]),
            ("source_row", &[0]),
            ("source_column", &[0]),
            ("target_row", &[0]),
            ("source_height", &[800]),
        ];
        exec.dispatch(prog, [src, dst], &values, (60, 100), [0, 0, 480, 800]).unwrap();
        let got = exec.read(dst, 4).unwrap();
        assert_eq!(got, bytes);
    }

    const SIZE: i32 = 64;

    #[derive(Clone, Copy)]
    struct Handles {
        framebuffer: glow::Framebuffer,
        modulate: glow::Program,
        textured: glow::Program,
        color: glow::Texture,
        depth: glow::Texture,
        blank: glow::Texture,
        checker: glow::Texture,
        sampler: glow::Sampler,
        vertex_array: glow::VertexArray,
        shaded_array: glow::VertexArray,
    }

    fn vertex(x: f32, y: f32, w: f32, z: f32, color: [f32; 4], uv: [f32; 2]) -> [f32; 24] {
        let mut v = [0f32; 24];
        v[..4].copy_from_slice(&[x * w, y * w, 0.0, w]);
        v[4..8].copy_from_slice(&color);
        v[8..10].copy_from_slice(&uv);
        v[12..16].copy_from_slice(&[0.0, 0.0, z, 0.0]);
        v
    }

    fn bytes(vertices: &[[f32; 24]]) -> Vec<u8> {
        vertices.iter().flatten().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn uniforms() -> Arc<[u32]> {
        let mut words = vec![0u32; UNIFORM_WORDS];
        let colors = UNIFORM_WORDS - FOG_WORDS - COLOR_WORDS;
        for (i, c) in [0.75f32, 0.5, 1.0, 0.8].into_iter().enumerate() {
            words[colors + i] = c.to_bits();
        }
        words.into()
    }

    fn slots() -> Vec<Attribute> {
        (0..6).map(|slot| Attribute::Array { offset: slot * 16, ty: 3, count: 4, stride: VERTEX_SIZE as u32 }).collect()
    }

    fn jobs(h: Handles) -> Vec<DrawJob> {
        let uniforms = uniforms();
        let hash = words_hash(&uniforms);
        let job = |program, geometry, blend, depth, depth_mask, stencil, scissor, color_mask, unit0| DrawJob {
            occlusion: None,
            framebuffer: h.framebuffer,
            program,
            fingerprint: 0,
            depth_range: (0.0, 1.0),
            scissor,
            color_mask,
            blend,
            depth,
            depth_mask,
            stencil,
            bound: [unit0, (h.blank, None), (h.blank, None), (h.blank, None), (h.blank, None), (h.blank, None)],
            cube: None,
            uniforms: uniforms.clone(),
            uniforms_hash: hash,
            vertex_array: h.vertex_array,
            shaded_array: h.shaded_array,
            geometry,
            targets: [Some(h.color), Some(h.depth)],
            sources: [None; 3],
            tables: None,
            shadow: None,
            shadow_d32: false,
            overwrite_scissor: false,
            stand_in: 0,
        };
        let full = [0, 0, SIZE, SIZE];
        let none = (h.blank, None);
        let shaded = |attributes, indices: &[u16], cull| Submit::Shaded {
            viewport: full,
            cull,
            uniforms: Arc::from([0u32; 4]),
            uniforms_hash: words_hash(&[0; 4]),
            attributes,
            count: indices.len() as i32,
            indices: indices.iter().flat_map(|i| i.to_le_bytes()).collect(),
            range: (0, *indices.iter().max().unwrap() as u32),
            resident_indices: None,
        };
        let a = bytes(&[vertex(-0.9, -0.9, 1.0, 0.5, [1.0, 0.0, 0.0, 1.0], [0.0; 2]), vertex(0.9, -0.7, 2.0, 0.5, [0.0, 1.0, 0.0, 0.5], [0.0; 2]), vertex(-0.2, 0.9, 0.5, 0.5, [0.0, 0.0, 1.0, 1.0], [0.0; 2])]);
        let b = bytes(&[vertex(-0.5, -0.95, 1.0, 0.2, [1.0, 1.0, 0.0, 0.6], [0.0; 2]), vertex(0.95, 0.3, 1.0, 0.8, [0.0, 1.0, 1.0, 0.3], [0.0; 2]), vertex(-0.95, 0.6, 1.0, 0.4, [1.0, 0.0, 1.0, 0.9], [0.0; 2])]);
        let quad = bytes(&[vertex(-0.8, -0.8, 1.0, 0.1, [0.9, 0.1, 0.1, 1.0], [0.0; 2]), vertex(0.8, -0.8, 1.0, 0.1, [0.1, 0.9, 0.1, 1.0], [0.0; 2]), vertex(0.8, 0.8, 1.0, 0.1, [0.1, 0.1, 0.9, 1.0], [0.0; 2]), vertex(-0.8, 0.8, 1.0, 0.1, [0.9, 0.9, 0.9, 1.0], [0.0; 2])]);
        let mut constant_slots = slots();
        constant_slots[1] = Attribute::Constant([0.2, 0.9, 0.4, 1.0]);
        let textured = bytes(&[vertex(-1.0, -1.0, 1.0, 0.0, [1.0; 4], [0.0, 0.0]), vertex(0.0, -1.0, 1.0, 0.0, [1.0; 4], [1.5, 0.0]), vertex(-1.0, 0.0, 1.0, 0.0, [1.0; 4], [0.0, 1.5])]);
        let packed = bytes(&[vertex(0.1, 0.1, 1.0, 0.3, [0.5, 0.5, 1.0, 1.0], [0.0; 2]), vertex(0.1, 0.9, 1.0, 0.3, [1.0, 0.5, 0.5, 1.0], [0.0; 2]), vertex(0.9, 0.1, 1.0, 0.3, [0.5, 1.0, 0.5, 1.0], [0.0; 2])]);
        let stencil_write = (1 << 4 | 0xFF << 8 | 0x5A << 16 | 0xFF << 24, 2 << 8, true);
        let stencil_equal = (2 << 4 | 0x5A << 16 | 0xFF << 24, 0, false);
        vec![
            job(h.modulate, Submit::Triangles { viewport: full, vertices: a, count: 3 }, None, Some(glow::LESS), true, None, full, 0xF, none),
            job(h.modulate, Submit::Triangles { viewport: full, vertices: b, count: 3 }, Some((0x7676_0000, 0x8040_2010)), Some(glow::LESS), false, Some(stencil_write), full, 0xF, none),
            job(h.modulate, shaded(Attributes::Fetched { bytes: quad.clone(), slots: slots() }, &[0, 1, 2, 0, 3, 2], 2), None, None, false, Some(stencil_equal), [8, 8, 40, 40], 0x7, none),
            job(h.modulate, shaded(Attributes::Fetched { bytes: quad, slots: constant_slots }, &[0, 1, 2], 0), Some((0x1111_0002, 0)), None, false, None, [-4, 30, 50, 60], 0xF, none),
            job(h.textured, Submit::Triangles { viewport: full, vertices: textured, count: 3 }, None, None, false, None, full, 0xF, (h.checker, Some(h.sampler))),
            job(h.modulate, shaded(Attributes::Packed { bytes: packed, stride: 6 }, &[0, 1, 2], 1 | 4), None, Some(glow::GEQUAL), true, None, full, 0xF, none),
        ]
    }

    fn checker() -> Vec<u8> {
        (0..64).flat_map(|i| if (i % 8 + i / 8) % 2 == 0 { [250, 40, 30, 255] } else { [20, 60, 240, 128] }).collect()
    }

    #[test]
    fn scaled_blits_take_the_nearest_texel() {
        let mut exec = match VkExec::new() {
            Ok(exec) => exec,
            Err(error) => return eprintln!("no Vulkan here, skipped: {error}"),
        };
        let colors: Vec<[u8; 4]> = (0..48u8).map(|i| [i, i.wrapping_mul(5), 255 - i, 255]).collect();
        let (depths, stencils): (Vec<u32>, Vec<u32>) = (0..48u32).map(|i| (i * 0x2_0401, i * 3 + 1)).unzip();
        let words: Vec<u8> = depths.iter().zip(&stencils).flat_map(|(depth, stencil)| (depth << 8 | stencil).to_ne_bytes()).collect();
        let read = |exec: &mut VkExec, texture, depth| if depth { exec.read_depth(texture).unwrap() } else { exec.read(texture, 4).unwrap() };
        let texel = |i: usize, depth| if depth { (depths[i] | stencils[i] << 24).to_le_bytes() } else { colors[i] };
        for (format, depth) in [(vk::Format::R8G8B8A8_UNORM, false), (exec.device.depth_format(), true)] {
            let [small, big, back, odd] = [(8, 6), (24, 18), (8, 6), (3, 2)].map(|extent| exec.texture(format, extent).unwrap());
            match depth {
                true => exec.upload_depth(small, 0, (8, 6), &words).unwrap(),
                false => exec.upload(small, colors.as_flattened()).unwrap(),
            }
            exec.blit(small, big, &[[0, 0, 8, 6, 0, 0, 24, 18]]).unwrap();
            exec.blit(big, back, &[[0, 0, 24, 18, 0, 0, 8, 6]]).unwrap();
            exec.blit(small, odd, &[[0, 0, 8, 6, 0, 0, 3, 2]]).unwrap();
            let up: Vec<u8> = (0..18 * 24).flat_map(|i| texel(i / 24 / 3 * 8 + i % 24 / 3, depth)).collect();
            assert_eq!(read(&mut exec, big, depth), up, "{depth}");
            let same: Vec<u8> = (0..48).flat_map(|i| texel(i, depth)).collect();
            assert_eq!(read(&mut exec, back, depth), same, "{depth}");
            let nearest: Vec<u8> = [9, 12, 14, 33, 36, 38].into_iter().flat_map(|i| texel(i, depth)).collect();
            assert_eq!(read(&mut exec, odd, depth), nearest, "{depth}");
        }
    }

    #[test]
    fn kept_pipelines_are_the_ones_draws_take() {
        let start = |kept_at: &std::path::Path| {
            let mut exec = VkExec::new().inspect_err(|error| eprintln!("no Vulkan here, skipped: {error}")).ok()?;
            exec.kept_at = Some(kept_at.to_owned());
            let color = exec.texture(vk::Format::R8G8B8A8_UNORM, (256, 256)).unwrap();
            let depth = exec.texture(exec.device.depth_format(), (256, 256)).unwrap();
            let blank = exec.texture(vk::Format::R8G8B8A8_UNORM, (1, 1)).unwrap();
            let framebuffer = exec.target(color, Some(depth)).unwrap();
            let program = exec.program(VERTEX_SOURCE, &fragments().0).unwrap();
            exec.name_program(program, 0xa);
            Some((exec, framebuffer, blank, program))
        };
        let unused = glow::NativeVertexArray(NonZeroU32::new(1).unwrap());
        let draw = |exec: &mut VkExec, framebuffer, blank, program| {
            for i in 0..4 {
                exec.submit(small_draw(framebuffer, program, blank, (unused, unused), i)).unwrap();
            }
            exec.finish().unwrap();
        };
        let path = std::env::temp_dir().join(format!("pn-kept-pipelines-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let Some((mut exec, framebuffer, blank, program)) = start(&path) else { return };
        draw(&mut exec, framebuffer, blank, program);
        drop(exec);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().next(), Some(PIPELINES_HEADER));
        let lines: Vec<&str> = text.lines().skip(1).collect();
        assert_eq!(lines.len(), 2, "one blended, one not:\n{text}");
        assert!(lines.iter().all(|line| line.ends_with("\t000000000000000a")), "{text}");
        // the next start makes them before the draws, which make none and keep none again
        let (mut exec, framebuffer, blank, program) = start(&path).unwrap();
        exec.kept_before(lines.iter().copied());
        for line in &lines {
            exec.make_kept(program, line).unwrap();
        }
        let made = |exec: &VkExec| exec.programs.get(program.0).unwrap().pipelines.len();
        assert_eq!(made(&exec), 2);
        draw(&mut exec, framebuffer, blank, program);
        assert_eq!(made(&exec), 2);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert!(exec.make_kept(program, "nonsense").is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn shadow_d32_matches_cas_bit_for_bit() {
        compare_shadow(false);
    }

    #[test]
    fn shadow_d32_resolves_before_identity_transfer() {
        compare_shadow(true);
    }

    fn compare_shadow(transfer: bool) {
        let capabilities = match VkExec::new() {
            Ok(exec) => exec,
            Err(_) => return,
        };
        if !capabilities.device.paints || !capabilities.device.caps.fragment_stores {
            return;
        }
        drop(capabilities);

        let (w, h) = (32u32, 32u32);
        let unused = glow::NativeVertexArray(NonZeroU32::new(1).unwrap());

        // Constant TEV stage 0 -> constant color (0, light, 0, 255)
        let make_constants = |shadow_d32: bool, writes_depth: bool, depth_mode: u32| {
            let mut c = [0u32; FRAGMENT_CONSTANTS];
            c[0] = 0x000E_000E; // stage 0: constant color & alpha
            c[1..6].fill(0x000F_000F); // stages 1..5: passthrough previous
            c[12] = 0x0000_0000; // replace
            c[27] = super::SHADOW_WRITE | if shadow_d32 { sources::SHADOW_D32_MARKER } else { 0 };
            c[28] = if writes_depth { depth_mode } else { 0 };
            c
        };

        let make_uniforms = |light_g: u8, depth_scale: f32, depth_offset: f32, shadow_bias: f32, shadow_att: f32| -> Arc<[u32]> {
            let mut u = vec![0u32; UNIFORM_WORDS];
            // flags is at word offset 12*4 + 4 + 3*4 = 64 -> flags.z = u[66], flags.w = u[67]
            u[66] = depth_scale.to_bits();
            u[67] = depth_offset.to_bits();
            // colors[0] (stage 0 constant color) is at UNIFORM_WORDS - OPT_LIGHT_WORDS - FOG_WORDS - COLOR_WORDS
            // Instead of hardcoding offset, compute exact offset from Draw UBO layout:
            // tev[12]=48, misc=4, units[3]=12, flags=4, light_config=4, light_flags=4, lookups[7]=28,
            // global_ambient=4, lights[8]*36=288, proctex[2]=8 => colors[0] starts at word 404!
            let colors_base = 48 + 4 + 12 + 4 + 4 + 4 + 28 + 4 + 8 * 36 + 8;
            u[colors_base + 1] = (light_g as f32 / 255.0).to_bits();
            u[colors_base + 3] = 1.0f32.to_bits();
            // colors[7]=28, reference=4 => fog starts at colors_base + 32
            let fog_base = colors_base + 32;
            u[fog_base + 2] = shadow_bias.to_bits();
            u[fog_base + 3] = shadow_att.to_bits();
            u.into()
        };

        let quad_tri = |x0: f32, x1: f32, y0: f32, y1: f32, z: f32, w_val: f32| -> Vec<u8> {
            let make = |x: f32, y: f32| {
                let mut v = [0f32; 24];
                v[..4].copy_from_slice(&[x * w_val, y * w_val, 0.0, w_val]);
                v[4..8].copy_from_slice(&[1.0, 0.0, 0.0, 1.0]);
                v[12..16].copy_from_slice(&[0.0, 0.0, z, 0.0]);
                v
            };
            let verts = [make(x0, y0), make(x1, y0), make(x1, y1), make(x0, y0), make(x1, y1), make(x0, y1)];
            verts.iter().flatten().flat_map(|v| v.to_le_bytes()).collect()
        };

        // Case 1: Clear path, Triangles, !w_buffer (writes_depth = false), partial scissor, non-0xFF clear
        for (writes_depth, depth_mode, w_vals) in [
            (false, 0u32, [1.0f32, 1.0, 1.0]),
            (true, 1u32, [1.0f32, 1.5, 2.25]),
        ] {
            let run = |use_d32: bool| -> Vec<u8> {
                let mut e = VkExec::new().unwrap();
                let sh = e.texture(vk::Format::R8G8B8A8_UNORM, (w, h)).unwrap();
                let b = e.texture(vk::Format::R8G8B8A8_UNORM, (1, 1)).unwrap();
                e.upload(b, &[255, 255, 255, 255]).unwrap();
                let fb = e.reserve_framebuffer();
                e.make_target(fb, None, None, Some((w, h))).unwrap();
                let c = make_constants(use_d32, writes_depth, depth_mode);
                let frag = sources::fragment_source(&c, writes_depth, &[]);
                let prog = e.program(sources::VERTEX_SOURCE, &frag).unwrap();
                let uniforms = make_uniforms(0, 1.0, 1.0, 1.0, 0.0);
                let uhash = words_hash(&uniforms);
                // PICA RGBA8 byte order: [A, B, G, R] -> R=0xC0, G=0x12, B=0x34, A=0x7F
                e.clear(sh, Kind::Color(ColorFormat::Rgba8), &[0x7F, 0x34, 0x12, 0xC0]);

                let copy = transfer.then(|| (e.texture(vk::Format::R8G8B8A8_UNORM, (w, h)).unwrap(),
                    e.compute(sources::TRANSFER_SOURCE).unwrap()));
                let draws = [
                    (quad_tri(-1.0, 0.5, -1.0, 1.0, 0.85, w_vals[0]), [0, 0, w as i32, h as i32]),
                    (quad_tri(-0.5, 1.0, -0.8, 0.8, 0.42, w_vals[1]), [4, 4, (w - 8) as i32, (h - 8) as i32]),
                    (quad_tri(-0.2, 0.4, -0.4, 0.6, 0.19, w_vals[2]), [0, 0, w as i32, h as i32]),
                    (quad_tri(-0.2, 0.4, -0.4, 0.6, 0.19, w_vals[2]), [0, 0, w as i32, h as i32]), // exact tie
                ];
                for (verts, sc) in draws {
                    e.draw(DrawJob {
                        occlusion: None, framebuffer: fb, program: prog, fingerprint: 0,
                        depth_range: (0.0, 1.0), scissor: sc, color_mask: 0xF, blend: None,
                        depth: None, depth_mask: false, stencil: None, bound: [(b, None); 6], cube: None,
                        uniforms: uniforms.clone(), uniforms_hash: uhash,
                        vertex_array: unused, shaded_array: unused,
                        geometry: Submit::Triangles { viewport: [0, 0, w as i32, h as i32], vertices: verts, count: 6 },
                        targets: [None, None], sources: [None; 3], tables: None, shadow: Some(sh),
                        overwrite_scissor: false, stand_in: 0, shadow_d32: use_d32,
                    }).unwrap();
                }
                if let Some((dst, prog)) = copy {
                    e.release().unwrap();
                    assert_eq!(e.shadow_d32_active.is_some(), use_d32);
                    let values: [(&str, &[i32]); 12] = [
                        ("target_column", &[0]), ("size", &[32, 32]), ("scale", &[1, 1]),
                        ("input_height", &[32]), ("output_height", &[32]), ("source_height", &[32]),
                        ("flip", &[0]), ("input_format", &[0]), ("output_format", &[0]),
                        ("source_row", &[0]), ("source_column", &[0]), ("target_row", &[0]),
                    ];
                    e.dispatch(prog, [sh, dst], &values, (4, 4), [0, 0, 32, 32]).unwrap();
                    assert!(e.shadow_d32_active.is_none());
                    return e.read(dst, 4).unwrap();
                }
                e.read(sh, 4).unwrap()
            };
            let cas = run(false);
            let d32 = run(true);
            assert!(cas.chunks_exact(4).any(|p| p != [0xC0, 0x12, 0x34, 0x7F]), "test drew nothing");
            assert!(cas.chunks_exact(4).any(|p| p == [0xC0, 0x12, 0x34, 0x7F]), "test had no untouched px");
            assert_eq!(d32, cas, "shadow_d32 mismatch (writes_depth={writes_depth}, depth_mode={depth_mode})");
        }

        // Case 2: Shaded w_buffer (DEPTH_MODE = 3, exact LM2 pass_49 formula!)
        // + Merge path: opaque -> dimmed (CAS) -> opaque (shadow_d32_paint_merge)
        let shaded_vs = r#"#version 310 es
precision highp float;
layout(location = 0) in vec4 in_0;
void main() {
    gl_Position = in_0;
}
"#;
        let run_lm2_and_merge = |use_d32: bool| -> Vec<u8> {
            let mut e = VkExec::new().unwrap();
            let sh = e.texture(vk::Format::R8G8B8A8_UNORM, (w, h)).unwrap();
            let b = e.texture(vk::Format::R8G8B8A8_UNORM, (1, 1)).unwrap();
            e.upload(b, &[255, 255, 255, 255]).unwrap();
            let fb = e.reserve_framebuffer();
                e.make_target(fb, None, None, Some((w, h))).unwrap();

            let c_opq = make_constants(use_d32, true, 3);
            let prog_opq = e.program(shaded_vs, &sources::fragment_source(&c_opq, true, &[])).unwrap();
            let c_dim = make_constants(false, true, 3);
            let prog_dim = e.program(shaded_vs, &sources::fragment_source(&c_dim, true, &[])).unwrap();

            let u_opq = make_uniforms(0, 1.0, 1.0, 1.0, 0.5);
            let u_dim = make_uniforms(128, 1.0, 1.0, 1.0, 0.5);
            let shading: Arc<[u32]> = vec![0u32; 4].into();
            let sh_hash = words_hash(&shading);

            e.clear(sh, Kind::Color(ColorFormat::Rgba8), &[0xFF, 0xFF, 0xFF, 0xFF]);

            let make_shaded = |prog: glow::Program, u: &Arc<[u32]>, x0: f32, x1: f32, z_clip: f32, w_val: f32, d32_flag: bool| {
                // Note: vulkan_glsl leaves `gl_Position = in_0` untouched, so NDC z = z_clip / w_val in [0, 1].
                let pts = [
                    [x0 * w_val, -w_val, z_clip, w_val],
                    [x1 * w_val, -w_val, z_clip, w_val],
                    [x1 * w_val,  w_val, z_clip, w_val],
                    [x0 * w_val,  w_val, z_clip, w_val],
                ];
                let bytes: Vec<u8> = pts.iter().flatten().flat_map(|f| f.to_le_bytes()).collect();
                let indices: Vec<u8> = [0u16, 1, 2, 0, 2, 3].iter().flat_map(|i| i.to_le_bytes()).collect();
                DrawJob {
                    occlusion: None, framebuffer: fb, program: prog, fingerprint: 0,
                    depth_range: (0.0, 1.0), scissor: [0, 0, w as i32, h as i32], color_mask: 0xF, blend: None,
                    depth: None, depth_mask: false, stencil: None, bound: [(b, None); 6], cube: None,
                    uniforms: u.clone(), uniforms_hash: words_hash(u),
                    vertex_array: unused, shaded_array: unused,
                    geometry: Submit::Shaded {
                        viewport: [0, 0, w as i32, h as i32], cull: 0,
                        uniforms_hash: sh_hash, uniforms: shading.clone(),
                        attributes: Attributes::Fetched {
                            bytes,
                            slots: vec![Attribute::Array { offset: 0, ty: 3, count: 4, stride: 16 }],
                        },
                        indices, count: 6, range: (0, 3), resident_indices: None,
                    },
                    targets: [None, None], sources: [None; 3], tables: None, shadow: Some(sh),
                    overwrite_scissor: false, stand_in: 0, shadow_d32: d32_flag,
                }
            };

            // Note: gl_FragCoord.w = 1/w_val, so depth = (-z_ndc * 1.0 + 1.0) * w_val.
            // 1. Opaque draw at depth (-0.4 + 1.0) * 1.0 = 0.60 (uses clear-resolve path)
            e.draw(make_shaded(prog_opq, &u_opq, -1.0, 0.8, 0.4, 1.0, use_d32)).unwrap();
            // 2. Dimmed CAS draw in front at depth (-0.5 + 1.0) * 0.8 = 0.40 < 0.60 (flushes D32, dims A, keeps kept=0.60!)
            e.draw(make_shaded(prog_dim, &u_dim, -0.6, 0.6, 0.40, 0.8, false)).unwrap();
            // 3. Opaque draw after CAS at depth (-0.3 + 1.0) * 0.7 = 0.49 < 0.60 (uses merge-resolve path, updates kept=0.49 while preserving dimmed A!)
            e.draw(make_shaded(prog_opq, &u_opq, -0.3, 1.0, 0.21, 0.7, use_d32)).unwrap();

            e.read(sh, 4).unwrap()
        };
        let cas = run_lm2_and_merge(false);
        let d32 = run_lm2_and_merge(true);
        assert!(cas.chunks_exact(4).any(|p| p[3] < 0xFF), "dimmed CAS draw did not dim alpha");
        assert!(cas.chunks_exact(4).any(|p| p[0] < 0x80 && p[3] < 0xFF), "merge draw did not update depth while preserving dimmed alpha");
        assert_eq!(d32, cas, "shadow_d32 LM2 w_buffer + merge path mismatch");
    }

    #[test]
    fn draws_replayed_through_vulkan_match_gles() {
        let mut exec = match VkExec::new() {
            Ok(exec) => exec,
            Err(error) => return eprintln!("no Vulkan here, skipped: {error}"),
        };
        let (modulate, textured) = fragments();
        let clear_color = Kind::Color(ColorFormat::Rgba8);
        let clear_depth = Kind::Depth(4);
        let (color_pixel, depth_pixel) = ([0x10u8, 0x20, 0x30, 0x40], [0xFFu8, 0xFF, 0xFF, 0x00]);
        let vk_handles = {
            let color = exec.texture(vk::Format::R8G8B8A8_UNORM, (SIZE as u32, SIZE as u32)).unwrap();
            let depth_format = exec.device.depth_format();
            let depth = exec.texture(depth_format, (SIZE as u32, SIZE as u32)).unwrap();
            let blank = exec.texture(vk::Format::R8G8B8A8_UNORM, (1, 1)).unwrap();
            exec.upload(blank, &[0, 0, 0, 255]).unwrap();
            let checker_texture = exec.texture(vk::Format::R8G8B8A8_UNORM, (8, 8)).unwrap();
            exec.upload(checker_texture, &checker()).unwrap();
            let unused = glow::NativeVertexArray(NonZeroU32::new(1).unwrap());
            Handles {
                framebuffer: exec.target(color, Some(depth)).unwrap(),
                modulate: exec.program(VERTEX_SOURCE, &modulate).unwrap(),
                textured: exec.program(VERTEX_SOURCE, &textured).unwrap(),
                color,
                depth,
                blank,
                checker: checker_texture,
                sampler: exec.sampler(false, true).unwrap(),
                vertex_array: unused,
                shaded_array: unused,
            }
        };
        exec.clear(vk_handles.color, clear_color, &color_pixel);
        exec.clear(vk_handles.depth, clear_depth, &depth_pixel);
        for job in jobs(vk_handles) {
            exec.submit(job).unwrap();
        }
        let drawn_vk = exec.read(vk_handles.color, 4).unwrap();
        let gles = Gles::new().map_err(|error| eprintln!("no OpenGL ES here, Vulkan alone: {error}")).ok();
        let gl_name = gles.as_ref().map_or("nothing".to_owned(), |gles| gles.name.clone());
        let drawn_gl = gles.as_ref().map(|gles| {
            let (vertex_array, shaded_array, blank) = (gles.vertex_array, gles.shaded_array, gles.blank);
            let (modulate, textured) = (modulate.clone(), textured.clone());
            gles.worker.run(move || {
                let gl = GL_CONTEXT.with(|gl| gl.get()).expect("the GL thread's context");
                unsafe {
                    let texture = |format, width, height| {
                        let texture = gl.create_texture().unwrap();
                        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                        gl.tex_storage_2d(glow::TEXTURE_2D, 1, format, width, height);
                        texture
                    };
                    let color = texture(glow::RGBA8, SIZE, SIZE);
                    let depth = texture(glow::DEPTH24_STENCIL8, SIZE, SIZE);
                    let checker_texture = texture(glow::RGBA8, 8, 8);
                    gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 8, 8, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&checker())));
                    let sampler = gl.create_sampler().unwrap();
                    gl.sampler_parameter_i32(sampler, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
                    gl.sampler_parameter_i32(sampler, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
                    gl.sampler_parameter_i32(sampler, glow::TEXTURE_WRAP_S, glow::REPEAT as i32);
                    gl.sampler_parameter_i32(sampler, glow::TEXTURE_WRAP_T, glow::REPEAT as i32);
                    let framebuffer = gl.create_framebuffer().unwrap();
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                    gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(color), 0);
                    gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::DEPTH_STENCIL_ATTACHMENT, glow::TEXTURE_2D, Some(depth), 0);
                    assert_eq!(gl.check_framebuffer_status(glow::FRAMEBUFFER), glow::FRAMEBUFFER_COMPLETE);
                    disturb();
                    let handles = Handles {
                        framebuffer,
                        modulate: link(gl, VERTEX_SOURCE, &modulate).unwrap(),
                        textured: link(gl, VERTEX_SOURCE, &textured).unwrap(),
                        color,
                        depth,
                        blank,
                        checker: checker_texture,
                        sampler,
                        vertex_array,
                        shaded_array,
                    };
                    local(|local| {
                        local.clears.push(Clear { texture: color, framebuffer, kind: clear_color, pixel: color_pixel.to_vec() });
                        local.clears.push(Clear { texture: depth, framebuffer, kind: clear_depth, pixel: depth_pixel.to_vec() });
                    });
                    for job in jobs(handles) {
                        job.submit(GlRef(gl)).unwrap();
                    }
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
                    gl.read_pixels(0, 0, SIZE, SIZE, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixels)));
                    disturb();
                    pixels
                }
            })
        });
        let drawn_gl = drawn_gl.unwrap_or_else(|| drawn_vk.clone());
        let differ: Vec<usize> = (0..drawn_gl.len() / 4).filter(|&p| drawn_gl[p * 4..p * 4 + 4] != drawn_vk[p * 4..p * 4 + 4]).collect();
        let worst = (0..drawn_gl.len()).map(|i| drawn_gl[i].abs_diff(drawn_vk[i])).max().unwrap_or(0);
        let distinct: std::collections::HashSet<&[u8]> = drawn_vk.chunks(4).collect();
        eprintln!(
            "vulkan {} vs {gl_name}: {} colours, {} px differ, worst by {worst}, first {:?}",
            exec.device.name,
            distinct.len(),
            differ.len(),
            differ.iter().take(6).map(|&p| (p % SIZE as usize, p / SIZE as usize, &drawn_gl[p * 4..p * 4 + 4], &drawn_vk[p * 4..p * 4 + 4])).collect::<Vec<_>>()
        );
        assert!(distinct.len() > 50, "{} colours drawn", distinct.len());
        assert!(worst <= 1 && differ.len() < 64, "{} px differ, worst by {worst}", differ.len());
    }
}

#[cfg(test)]
mod bench {
    use super::tests_support::*;
    use super::*;

    #[test]
    #[ignore]
    fn per_draw_cost_against_gles() {
        let draws = 3000;
        let mut exec = match VkExec::new() {
            Ok(exec) => exec,
            Err(error) => return eprintln!("no Vulkan here, skipped: {error}"),
        };
        let (modulate, textured) = fragments();
        let size = 256u32;
        let color = exec.texture(vk::Format::R8G8B8A8_UNORM, (size, size)).unwrap();
        let depth = exec.texture(exec.device.depth_format(), (size, size)).unwrap();
        let blank = exec.texture(vk::Format::R8G8B8A8_UNORM, (1, 1)).unwrap();
        let framebuffer = exec.target(color, Some(depth)).unwrap();
        let programs = [exec.program(VERTEX_SOURCE, &modulate).unwrap(), exec.program(VERTEX_SOURCE, &textured).unwrap()];
        let make = |framebuffer, programs: [glow::Program; 2], blank, arrays: (glow::VertexArray, glow::VertexArray), i: usize| small_draw(framebuffer, programs[i / 4 % 2], blank, arrays, i);
        let unused = glow::NativeVertexArray(NonZeroU32::new(1).unwrap());
        for i in 0..draws * 3 {
            exec.submit(make(framebuffer, programs, blank, (unused, unused), i % draws)).unwrap();
        }
        exec.finish().unwrap();
        let jobs: Vec<DrawJob> = (0..draws).map(|i| make(framebuffer, programs, blank, (unused, unused), i)).collect();
        let start = std::time::Instant::now();
        for job in jobs {
            exec.submit(job).unwrap();
        }
        let recorded = start.elapsed();
        exec.finish().unwrap();
        let vk_total = start.elapsed();
        let gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => return eprintln!("vulkan {}: {:.2} us a draw recording, {:.2} with the GPU; no OpenGL ES: {error}", exec.device.name, recorded.as_secs_f64() * 1e6 / draws as f64, vk_total.as_secs_f64() * 1e6 / draws as f64),
        };
        let (vertex_array, shaded_array, gl_blank) = (gles.vertex_array, gles.shaded_array, gles.blank);
        let (gl_recorded, gl_total) = gles.worker.run(move || {
            let gl = GL_CONTEXT.with(|gl| gl.get()).expect("the GL thread's context");
            unsafe {
                let color = gl.create_texture().unwrap();
                gl.bind_texture(glow::TEXTURE_2D, Some(color));
                gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, size as i32, size as i32);
                let depth = gl.create_texture().unwrap();
                gl.bind_texture(glow::TEXTURE_2D, Some(depth));
                gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::DEPTH24_STENCIL8, size as i32, size as i32);
                let framebuffer = gl.create_framebuffer().unwrap();
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(color), 0);
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::DEPTH_STENCIL_ATTACHMENT, glow::TEXTURE_2D, Some(depth), 0);
                disturb();
                let programs = [link(gl, VERTEX_SOURCE, &modulate).unwrap(), link(gl, VERTEX_SOURCE, &textured).unwrap()];
                for i in 0..draws {
                    make(framebuffer, programs, gl_blank, (vertex_array, shaded_array), i).submit(GlRef(gl)).unwrap();
                }
                gl.finish();
                let jobs: Vec<DrawJob> = (0..draws).map(|i| make(framebuffer, programs, gl_blank, (vertex_array, shaded_array), i)).collect();
                let start = std::time::Instant::now();
                for job in jobs {
                    job.submit(GlRef(gl)).unwrap();
                }
                let recorded = start.elapsed();
                gl.finish();
                (recorded, start.elapsed())
            }
        });
        let us = |d: std::time::Duration| d.as_secs_f64() * 1e6 / draws as f64;
        eprintln!("per draw, {draws} shaded draws: vulkan {} {:.2} us recording ({:.2} with the GPU), gles {} {:.2} us ({:.2} with the GPU)", exec.device.name, us(recorded), us(vk_total), gles.name, us(gl_recorded), us(gl_total));
    }
}

#[cfg(test)]
mod tests_support {
    use super::*;

    pub(super) fn fragments() -> (String, String) {
        let mut modulate = [0u32; FRAGMENT_CONSTANTS];
        modulate[0] = 0x00E0_00E0;
        modulate[1..6].fill(0x000F_000F);
        modulate[12] = 0x0001_0001;
        let mut textured = modulate;
        textured[0] = 0x0003_0003;
        textured[25] = 1;
        (sources::fragment_source(&modulate, false, &[]), sources::fragment_source(&textured, false, &[]))
    }

    pub(super) fn small_draw(framebuffer: glow::Framebuffer, program: glow::Program, blank: glow::Texture, (vertex_array, shaded_array): (glow::VertexArray, glow::VertexArray), i: usize) -> DrawJob {
        let mut words = vec![0u32; UNIFORM_WORDS];
        words[UNIFORM_WORDS - FOG_WORDS - COLOR_WORDS] = (i as f32 / 3000.0).to_bits();
        let uniforms: Arc<[u32]> = words.into();
        let shading: Arc<[u32]> = Arc::from([i as u32; 4]);
        let x = (i % 16) as f32 / 8.0 - 1.0;
        let y = (i / 16 % 16) as f32 / 8.0 - 1.0;
        let vertex = |dx: f32, dy: f32| {
            let mut v = [0f32; 24];
            v[..4].copy_from_slice(&[x + dx, y + dy, 0.0, 1.0]);
            v[4..8].copy_from_slice(&[1.0, 0.5, 0.25, 1.0]);
            v[14] = 0.5;
            v
        };
        let mut vertices = Vec::with_capacity(96 * 32);
        for t in 0..32 {
            let o = t as f32 / 256.0;
            for (dx, dy) in [(o, 0.0), (0.1 + o, 0.0), (o, 0.1)] {
                vertices.extend(vertex(dx, dy).iter().flat_map(|v| v.to_le_bytes()));
            }
        }
        let indices: Vec<u8> = (0..96u16).flat_map(|i| i.to_le_bytes()).collect();
        DrawJob {
            occlusion: None,
            framebuffer,
            program,
            fingerprint: 0,
            depth_range: (0.0, 1.0),
            scissor: [0, 0, 256, 256],
            color_mask: 0xF,
            blend: (i % 3 == 0).then_some((0x7676_0000, 0)),
            depth: Some(glow::LEQUAL),
            depth_mask: true,
            stencil: None,
            bound: [(blank, None); 6],
            cube: None,
            uniforms_hash: words_hash(&uniforms),
            uniforms,
            vertex_array,
            shaded_array,
            geometry: Submit::Shaded {
                viewport: [0, 0, 256, 256],
                cull: 0,
                uniforms_hash: words_hash(&shading),
                uniforms: shading,
                attributes: Attributes::Fetched { bytes: vertices, slots: (0..6).map(|slot| Attribute::Array { offset: slot * 16, ty: 3, count: 4, stride: VERTEX_SIZE as u32 }).collect() },
                indices,
                count: 96,
                range: (0, 95),
                resident_indices: None,
            },
            targets: [None, None],
            sources: [None; 3],
            tables: None,
            shadow: None,
            shadow_d32: false,
            overwrite_scissor: false,
            stand_in: 0,
        }
    }
}
