// RK3568 VOP2 hardware-scaled direct scanout for RG DS Plus.
// Only use idle overlays which pass an atomic scaling test on these CRTCs.
use super::*;
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::atomic::Ordering::Relaxed;

const DRM_FORMAT_XBGR8888: u32 = u32::from_le_bytes(*b"XB24");
const DRM_FORMAT_XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
const DRM_MODE_PAGE_FLIP_EVENT: u32 = 0x01;
const DRM_MODE_ATOMIC_TEST_ONLY: u32 = 0x0100;
const DRM_MODE_ATOMIC_NONBLOCK: u32 = 0x0200;

#[derive(Clone, Copy)]
struct PlaneProps {
    id: u32,
    fb_id: u32,
    crtc_id: u32,
    src_x: u32,
    src_y: u32,
    src_w: u32,
    src_h: u32,
    crtc_x: u32,
    crtc_y: u32,
    crtc_w: u32,
    crtc_h: u32,
}

pub(in super::super) struct Slot {
    drm: &'static libloading::Library,
    fd: i32,
    bgr: bool,
    top_fb: u32,
    bot_fb: u32,
    top_tex: glow::Texture,
    bot_tex: glow::Texture,
    top_ext: (u32, u32),
    bot_ext: (u32, u32),
}

// The pool, the GPU queue, and both CRTC fronts hold independent references.
// Only the display thread releases the last reference.
impl Drop for Slot {
    fn drop(&mut self) {
        let _: Result<(), String> = (|| unsafe {
            for fb in [self.top_fb, self.bot_fb] {
                call!(self.drm, "drmModeRmFB", fn(i32, u32) -> i32, self.fd, fb);
            }
            Ok(())
        })();
        vk::retire_scanout([self.top_tex, self.bot_tex]);
    }
}

#[derive(Default)]
pub(super) struct Pool {
    slots: Vec<Arc<Slot>>,
    // A failed second commit leaves the previous bottom buffer on screen.
    bottom: Option<Arc<Slot>>,
    overlays: Option<[PlaneProps; 2]>,
    top_primary: Option<(u32, u32)>, // (plane_id, fb_id_prop)
    black_fb: u32,
    bar_hash: Option<u64>,
    bar_bo: Option<*mut c_void>,
    retiring_bar_bo: Option<*mut c_void>,
    bgr_swizzle: bool,
    pub(super) overlay_active: bool,
    retry: retire::Retry,
}

fn release_retiring_bar(k: &mut Kms) {
    if let Some(bo) = k.scan.retiring_bar_bo.take() {
        let _: Result<(), String> = (|| unsafe {
            call!(k.gbm, "gbm_surface_release_buffer", fn(*mut c_void, *mut c_void) -> (), k.surface, bo);
            Ok(())
        })();
    }
}

fn overlay_fit_and_space(ov: &crate::Overlay, fit: Fit, layout: (i32, i32)) -> (Fit, (i32, i32)) {
    if ov.whole {
        (fit, layout)
    } else {
        let down = if stacked() || layout.1 > layout.0 { 0 } else { (layout.1 - 480) / 2 };
        (fit.inset((layout.0 - 640) / 2, down), (640, 480))
    }
}

fn is_letterbox_overlay(ov: &crate::Overlay, fit: Fit, layout: (i32, i32)) -> bool {
    if ov.bottom {
        return false;
    }
    let (ov_fit, _) = overlay_fit_and_space(ov, fit, layout);
    let in_top = |py: f32| (-1.0..=77.5).contains(&py);
    let in_bot = |py: f32| (690.5..=768.5).contains(&py);
    for mesh in &ov.meshes {
        if mesh.indices.len() % 3 != 0 {
            return false;
        }
        let clip_top = ov_fit.top + mesh.clip[1] as f32 * ov_fit.scale;
        let clip_bot = ov_fit.top + mesh.clip[3] as f32 * ov_fit.scale;
        if (in_top(clip_top) && in_top(clip_bot)) || (in_bot(clip_top) && in_bot(clip_bot)) {
            continue;
        }
        for tri in mesh.indices.chunks_exact(3) {
            let mut all_top = true;
            let mut all_bot = true;
            for &idx in tri {
                let Some(v) = mesh.vertices.get(idx as usize) else {
                    return false;
                };
                let py = ov_fit.top + v.position[1] * ov_fit.scale;
                all_top &= in_top(py);
                all_bot &= in_bot(py);
            }
            if !all_top && !all_bot {
                return false;
            }
        }
    }
    true
}

pub(in super::super) fn valid_screen_dims(screen: [i32; 4]) -> bool {
    let [w, h, z, o] = screen;
    if w <= 0 || h <= 0 || o < 0 {
        return false;
    }
    let y_end = z as i64 - o as i64;
    let y_start = y_end - w as i64;
    y_start >= 0
}

pub(in super::super) fn valid_screen_in_extent(screen: [i32; 4], tex: (u32, u32)) -> bool {
    if !valid_screen_dims(screen) {
        return false;
    }
    let [_, h, z, o] = screen;
    let y_end = z as i64 - o as i64;
    (h as i64) <= tex.0 as i64 && y_end <= tex.1 as i64
}

fn overlay_hash(ov: &crate::Overlay) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    };
    mix(&(ov.meshes.len() as u64).to_le_bytes());
    for mesh in &ov.meshes {
        mix(&mesh.texture.to_le_bytes());
        for c in mesh.clip {
            mix(&c.to_le_bytes());
        }
        mix(&(mesh.vertices.len() as u64).to_le_bytes());
        let vbytes = unsafe {
            std::slice::from_raw_parts(
                mesh.vertices.as_ptr().cast::<u8>(),
                std::mem::size_of_val(mesh.vertices.as_slice()),
            )
        };
        mix(vbytes);
        let ibytes = unsafe {
            std::slice::from_raw_parts(
                mesh.indices.as_ptr().cast::<u8>(),
                std::mem::size_of_val(mesh.indices.as_slice()),
            )
        };
        mix(ibytes);
    }
    h
}

unsafe fn lock_bar_fb(k: &Kms) -> Result<(*mut c_void, u32), String> {
    let bo = call!(k.gbm, "gbm_surface_lock_front_buffer", fn(*mut c_void) -> *mut c_void, k.surface);
    if bo.is_null() {
        return Err("no front buffer for VOP2 status bar".into());
    }
    let mut fb = call!(k.gbm, "gbm_bo_get_user_data", fn(*mut c_void) -> *mut c_void, bo).addr() as u32;
    if fb == 0 {
        extern "C" fn gone(_bo: *mut c_void, _data: *mut c_void) {}
        let handle = call!(k.gbm, "gbm_bo_get_handle", fn(*mut c_void) -> u64, bo) as u32;
        let stride = call!(k.gbm, "gbm_bo_get_stride", fn(*mut c_void) -> u32, bo);
        let (width, height) = k.size();
        let added = call!(
            k.drm,
            "drmModeAddFB",
            fn(i32, u32, u32, u8, u8, u32, u32, *mut u32) -> i32,
            k.fd,
            width as u32,
            height as u32,
            24,
            32,
            stride,
            handle,
            &mut fb
        );
        if added != 0 {
            call!(k.gbm, "gbm_surface_release_buffer", fn(*mut c_void, *mut c_void) -> (), k.surface, bo);
            return Err("could not make VOP2 status bar framebuffer".into());
        }
        call!(
            k.gbm,
            "gbm_bo_set_user_data",
            fn(*mut c_void, *mut c_void, extern "C" fn(*mut c_void, *mut c_void)) -> (),
            bo,
            std::ptr::without_provenance_mut(fb as usize),
            gone
        );
    }
    Ok((bo, fb))
}

// SAFETY: DRM calls run on the display thread with the open Kms fd.
unsafe fn alloc_dumb_fb(k: &Kms, width: u32, height: u32, fourcc: u32, export_vk: bool) -> Result<(u32, Option<glow::Texture>), String> {
    #[repr(C)]
    #[derive(Default)]
    struct Create {
        height: u32,
        width: u32,
        bits: u32,
        flags: u32,
        handle: u32,
        pitch: u32,
        size: u64,
    }
    #[repr(C)]
    struct Prime {
        handle: u32,
        flags: u32,
        fd: i32,
    }
    let mut c = Create { width, height, bits: 32, ..Default::default() };
    if libc::ioctl(k.fd, 0xC020_64B2u32 as _, &mut c) != 0 {
        return Err(format!("dumb alloc {width}x{height} failed"));
    }
    let mut fb = 0u32;
    let res = (|| {
        let handles = [c.handle, 0, 0, 0];
        let pitches = [c.pitch, 0, 0, 0];
        let offsets = [0u32; 4];
        if call!(
            k.drm,
            "drmModeAddFB2",
            fn(i32, u32, u32, u32, *const u32, *const u32, *const u32, *mut u32, u32) -> i32,
            k.fd,
            c.width,
            c.height,
            fourcc,
            handles.as_ptr(),
            pitches.as_ptr(),
            offsets.as_ptr(),
            &mut fb,
            0
        ) != 0
        {
            return Err(format!("drmModeAddFB2 {width}x{height} fourcc={fourcc:#x} failed"));
        }
        let tex = if export_vk {
            let mut p = Prime {
                handle: c.handle,
                flags: (libc::O_CLOEXEC | libc::O_RDWR) as u32,
                fd: -1,
            };
            if libc::ioctl(k.fd, 0xC00C_642Du32 as _, &mut p) != 0 || p.fd < 0 {
                return Err("scanout prime export failed".into());
            }
            let file = OwnedFd::from_raw_fd(p.fd);
            Some(vk(|v| v.plane((c.width, c.height), file, c.pitch))?)
        } else {
            None
        };
        Ok((fb, tex))
    })();
    libc::ioctl(k.fd, 0xC004_64B4u32 as _, &mut c.handle);
    if res.is_err() && fb != 0 {
        call!(k.drm, "drmModeRmFB", fn(i32, u32) -> i32, k.fd, fb);
    }
    res
}

unsafe fn allocate_slot(k: &Kms, top_ext: (u32, u32), bot_ext: (u32, u32), fourcc: u32) -> Result<Slot, String> {
    let (top_fb, top_tex) = alloc_dumb_fb(k, top_ext.0, top_ext.1, fourcc, true)?;
    let (bot_fb, bot_tex) = match alloc_dumb_fb(k, bot_ext.0, bot_ext.1, fourcc, true) {
        Ok(ok) => ok,
        Err(e) => {
            vk::retire_scanout([top_tex.expect("exported")]);
            call!(k.drm, "drmModeRmFB", fn(i32, u32) -> i32, k.fd, top_fb);
            return Err(e);
        }
    };
    Ok(Slot {
        drm: k.drm,
        fd: k.fd,
        bgr: fourcc == DRM_FORMAT_XRGB8888,
        top_fb,
        bot_fb,
        top_tex: top_tex.expect("exported"),
        bot_tex: bot_tex.expect("exported"),
        top_ext,
        bot_ext,
    })
}

unsafe fn query_plane_props(k: &Kms, id: u32) -> Result<(PlaneProps, u32, u64), String> {
    let obj = call!(
        k.drm,
        "drmModeObjectGetProperties",
        fn(i32, u32, u32) -> *mut DrmModeObjectProperties,
        k.fd,
        id,
        0xeeee_eeee
    );
    if obj.is_null() {
        return Err(format!("missing plane {id}"));
    }
    let mut p = PlaneProps {
        id,
        fb_id: 0,
        crtc_id: 0,
        src_x: 0,
        src_y: 0,
        src_w: 0,
        src_h: 0,
        crtc_x: 0,
        crtc_y: 0,
        crtc_w: 0,
        crtc_h: 0,
    };
    let mut cur_crtc = 0u32;
    let mut ptype = u64::MAX;
    for i in 0..(*obj).count_props as usize {
        let prop = call!(
            k.drm,
            "drmModeGetProperty",
            fn(i32, u32) -> *mut DrmModeProperty,
            k.fd,
            *(*obj).props.add(i)
        );
        if prop.is_null() {
            continue;
        }
        let val = *(*obj).prop_values.add(i);
        let pid = (*prop).prop_id;
        let name = &(*prop).name;
        if name.starts_with(b"FB_ID\0") { p.fb_id = pid; }
        else if name.starts_with(b"CRTC_ID\0") { p.crtc_id = pid; cur_crtc = val as u32; }
        else if name.starts_with(b"SRC_X\0") { p.src_x = pid; }
        else if name.starts_with(b"SRC_Y\0") { p.src_y = pid; }
        else if name.starts_with(b"SRC_W\0") { p.src_w = pid; }
        else if name.starts_with(b"SRC_H\0") { p.src_h = pid; }
        else if name.starts_with(b"CRTC_X\0") { p.crtc_x = pid; }
        else if name.starts_with(b"CRTC_Y\0") { p.crtc_y = pid; }
        else if name.starts_with(b"CRTC_W\0") { p.crtc_w = pid; }
        else if name.starts_with(b"CRTC_H\0") { p.crtc_h = pid; }
        else if name.starts_with(b"type\0") { ptype = val; }
        call!(k.drm, "drmModeFreeProperty", fn(*mut DrmModeProperty) -> (), prop);
    }
    call!(k.drm, "drmModeFreeObjectProperties", fn(*mut DrmModeObjectProperties) -> (), obj);
    Ok((p, cur_crtc, ptype))
}

// drmModePlaneRes. The atomic tests below check the actual CRTC routes,
// framebuffer format and scaling limits instead of relying on plane numbers.
#[repr(C)]
struct PlaneRes {
    count: u32,
    ids: *const u32,
}

unsafe fn discover(k: &Kms, slot: &Slot, bottom: u32, black: u32) -> Result<([PlaneProps; 2], (u32, u32)), String> {
    let res = call!(k.drm, "drmModeGetPlaneResources", fn(i32) -> *mut PlaneRes, k.fd);
    if res.is_null() {
        return Err("no DRM planes".into());
    }
    let mut primary = None;
    let mut overlays = Vec::new();
    for i in 0..(*res).count as usize {
        let id = *(*res).ids.add(i);
        match query_plane_props(k, id) {
            Ok((p, crtc, 1)) if crtc == k.crtc && p.fb_id != 0 => primary = Some((id, p.fb_id)),
            Ok((p, 0, 0)) if p.fb_id != 0 && p.src_w != 0 => overlays.push(p),
            _ => {}
        }
    }
    call!(k.drm, "drmModeFreePlaneResources", fn(*mut PlaneRes) -> (), res);
    let (id, prop) = primary.ok_or("no active top primary")?;
    let mut busy = false;
    for &top in &overlays {
        let rc = commit_panel(k, top, k.crtc, slot.top_fb, slot.top_ext, [0, 77, 1024, 614],
            Some((id, prop, black)), DRM_MODE_ATOMIC_TEST_ONLY, 0)?;
        busy |= rc == -libc::EBUSY;
        if rc != 0 {
            continue;
        }
        for &bot in &overlays {
            if bot.id == top.id {
                continue;
            }
            let rc = commit_panel(k, bot, bottom, slot.bot_fb, slot.bot_ext, [0, 0, 1024, 768],
                None, DRM_MODE_ATOMIC_TEST_ONLY, 0)?;
            if rc == 0 {
                return Ok(([top, bot], (id, prop)));
            }
            busy |= rc == -libc::EBUSY;
        }
    }
    Err(if busy { "busy" } else { "no compatible scaling overlays" }.into())
}

unsafe fn add_overlay_props(
    k: &Kms,
    req: *mut c_void,
    p: PlaneProps,
    crtc: u32,
    fb: u32,
    src: (u32, u32),
    dst: [i32; 4],
) -> Result<(), String> {
    let pairs: [(u32, u64); 10] = [
        (p.fb_id, fb as u64),
        (p.crtc_id, crtc as u64),
        (p.src_x, 0),
        (p.src_y, 0),
        (p.src_w, (src.0 as u64) << 16),
        (p.src_h, (src.1 as u64) << 16),
        (p.crtc_x, dst[0] as u64),
        (p.crtc_y, dst[1] as u64),
        (p.crtc_w, dst[2] as u64),
        (p.crtc_h, dst[3] as u64),
    ];
    for (prop, val) in pairs {
        if call!(
            k.drm,
            "drmModeAtomicAddProperty",
            fn(*mut c_void, u32, u32, u64) -> i32,
            req,
            p.id,
            prop,
            val
        ) < 0
        {
            return Err("drmModeAtomicAddProperty overlay failed".into());
        }
    }
    Ok(())
}

unsafe fn commit_panel(
    k: &Kms,
    overlay: PlaneProps,
    crtc: u32,
    fb: u32,
    src: (u32, u32),
    dst: [i32; 4],
    primary_black: Option<(u32, u32, u32)>,
    flags: u32,
    tag: usize,
) -> Result<i32, String> {
    let req = call!(k.drm, "drmModeAtomicAlloc", fn() -> *mut c_void,);
    if req.is_null() {
        return Err("drmModeAtomicAlloc failed".into());
    }
    let res = (|| {
        if let Some((pid, fb_prop, black_fb)) = primary_black {
            if call!(
                k.drm,
                "drmModeAtomicAddProperty",
                fn(*mut c_void, u32, u32, u64) -> i32,
                req,
                pid,
                fb_prop,
                black_fb as u64
            ) < 0
            {
                return Err("atomic primary black FB_ID failed".into());
            }
        }
        add_overlay_props(k, req, overlay, crtc, fb, src, dst)?;
        let commit = |flags| -> Result<i32, String> {
            let rc = call!(k.drm, "drmModeAtomicCommit", fn(i32, *mut c_void, u32, *mut c_void) -> i32,
                k.fd, req, flags, std::ptr::without_provenance_mut(tag));
            Ok(if rc == -1 { -std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO) } else { rc })
        };
        let mut rc = commit(flags)?;
        if rc == -libc::EBUSY && flags & DRM_MODE_ATOMIC_NONBLOCK != 0 {
            // Retry this very framebuffer, allowing KMS to wait for the previous flip.
            rc = commit(flags & !DRM_MODE_ATOMIC_NONBLOCK)?;
        }
        Ok(rc)
    })();
    call!(k.drm, "drmModeAtomicFree", fn(*mut c_void) -> (), req);
    res
}

/// Disable Esmart0/1 overlays synchronously so GLES primary planes are visible cleanly.
pub(super) fn deactivate(k: &mut Kms) -> Result<(), String> {
    if !k.scan.overlay_active {
        return Ok(());
    }
    let overlays = k.scan.overlays.ok_or("missing active overlays")?;
    unsafe {
        let req = call!(k.drm, "drmModeAtomicAlloc", fn() -> *mut c_void,);
        if req.is_null() {
            return Err("atomic allocation failed".into());
        }
        let result = (|| {
            for p in overlays {
                for prop in [p.fb_id, p.crtc_id] {
                    if call!(k.drm, "drmModeAtomicAddProperty", fn(*mut c_void, u32, u32, u64) -> i32, req, p.id, prop, 0) < 0 {
                        return Err("could not unset overlay".to_owned());
                    }
                }
            }
            if call!(k.drm, "drmModeAtomicCommit", fn(i32, *mut c_void, u32, *mut c_void) -> i32, k.fd, req, 0, std::ptr::null_mut()) != 0 {
                return Err("could not disable overlays".to_owned());
            }
            Ok(())
        })();
        call!(k.drm, "drmModeAtomicFree", fn(*mut c_void) -> (), req);
        result?;
    }
    k.scan.overlay_active = false;
    k.scan.bottom = None;
    release_retiring_bar(k);
    k.scan.bar_hash = None;
    if let Some(bo) = k.scan.bar_bo.take() {
        k.shown = Some(Front::Gbm(bo));
    }
    Ok(())
}

fn failed(k: &mut Kms, error: &str) {
    let delay = k.scan.retry.fail(std::time::Instant::now());
    log::warn!("VOP2 retry in {delay}ms: {error}");
}

fn acquire(k: &mut Kms, top_ext: (u32, u32), bot_ext: (u32, u32)) -> Result<Option<(Arc<Slot>, bool)>, String> {
    if !k.scan.retry.ready(std::time::Instant::now()) {
        return Ok(None);
    }
    if !k.set {
        return Ok(None);
    }
    // Sizes can alternate while old slots are queued or still scanning out.
    // Keep those alive until both flips retire, never blank the planes here.
    let compatible = |s: &Slot| s.top_ext == top_ext && s.bot_ext == bot_ext;
    for attempt in 0..2 {
        k.scan.slots.retain(|s| compatible(s) || Arc::strong_count(s) > 1);
        if let Some(slot) = k.scan.slots.iter().find(|s| compatible(s) && Arc::strong_count(s) == 1) {
            return Ok(Some((slot.clone(), slot.bgr)));
        }
        if k.scan.slots.len() < 3 {
            break;
        }
        if attempt == 1 {
            return Ok(None);
        }
        k.settle()?;
    }
    let avail = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|m| {
            m.lines().find_map(|l| {
                l.strip_prefix("MemAvailable:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
        })
        .unwrap_or(0);
    if avail < 196 * 1024 {
        return Ok(None);
    }
    unsafe {
        if k.scan.overlays.is_none() {
            k.settle()?;
            if k.second.is_none() {
                return Ok(None);
            }
            if call!(k.drm, "drmSetClientCap", fn(i32, u64, u64) -> i32, k.fd, 2, 1) != 0 {
                return Err("UNIVERSAL_PLANES unavailable".into());
            }
            if call!(k.drm, "drmSetClientCap", fn(i32, u64, u64) -> i32, k.fd, 3, 1) != 0 {
                return Err("ATOMIC KMS unavailable".into());
            }
            if k.scan.black_fb == 0 {
                k.scan.black_fb = alloc_dumb_fb(k, 1024, 768, DRM_FORMAT_XRGB8888, false)?.0;
            }
        }
        let fourcc = if k.scan.bgr_swizzle { DRM_FORMAT_XRGB8888 } else { DRM_FORMAT_XBGR8888 };
        let slot = match allocate_slot(k, top_ext, bot_ext, fourcc) {
            Ok(s) => Arc::new(s),
            Err(_) if !k.scan.bgr_swizzle && k.scan.slots.is_empty() => {
                k.scan.bgr_swizzle = true;
                Arc::new(allocate_slot(k, top_ext, bot_ext, DRM_FORMAT_XRGB8888)?)
            }
            Err(e) => return Err(e),
        };
        if k.scan.overlays.is_none() {
            let bottom = k.second.ok_or("no bottom CRTC")?.0;
            let (overlays, primary) = match discover(k, &slot, bottom, k.scan.black_fb) {
                Err(e) if e == "busy" => return Ok(None),
                other => other?,
            };
            k.scan.overlays = Some(overlays);
            k.scan.top_primary = Some(primary);
        }
        k.scan.slots.push(slot.clone());
        Ok(Some((slot, k.scan.bgr_swizzle)))
    }
}

pub(in super::super) fn prepare(parts: &[Part]) -> Option<(Arc<Slot>, vk::Read, Option<Arc<crate::Overlay>>)> {
    if !(parts.len() == 2 || parts.len() == 3)
        || *LOOK.lock().unwrap() != Look::default()
        || TOP_CROP.load(Relaxed) != 0
        || FILTER.lock().unwrap().is_some()
    {
        return None;
    }
    let (w, h) = layout_size();
    let layout = (w as i32, h as i32);
    let fit = Fit::new(layout, (1024, 1536));
    #[derive(Clone, Copy)]
    struct ScreenPrep {
        texture: glow::Texture,
        src: [i32; 4],
        dst: (u32, u32),
    }
    let mut screens: [Option<ScreenPrep>; 2] = [None, None];
    let mut overlay: Option<Arc<crate::Overlay>> = None;
    for part in parts {
        match part {
            Part::Surface {
                texture,
                screen,
                area,
                smooth: true,
                full: _,
                top,
                picture: None,
                mid: None,
            } => {
                let n = !*top as usize;
                let panel_lim = [(1024i32, 614i32), (1024, 768)][n];
                if fit.area(*area) != [[0, 77, 1024, 614], [0, 768, 1024, 768]][n]
                    || !valid_screen_dims(*screen)
                    || screen[0] > panel_lim.0 * 2
                    || screen[1] > panel_lim.1 * 2
                {
                    return None;
                }
                let extent = vk(|v| v.extent(*texture)).ok()?;
                if !valid_screen_in_extent(*screen, extent) {
                    return None;
                }
                let dst = ((screen[0] as u32).min(panel_lim.0 as u32), (screen[1] as u32).min(panel_lim.1 as u32));
                screens[n] = Some(ScreenPrep { texture: *texture, src: *screen, dst });
            }
            Part::Overlay(ov) if overlay.is_none() && is_letterbox_overlay(ov, fit, layout) => {
                overlay = Some(ov.clone());
            }
            _ => {
                return None;
            }
        }
    }
    let [Some(top), Some(bot)] = screens else {
        return None;
    };
    PANEL.with_borrow_mut(|panel| {
        let panel = panel.as_mut()?;
        if panel_shape(&panel.output) != ((1024, 1536), None) {
            return None;
        }
        let Output::Kms(k) = &mut panel.output else {
            return None;
        };
        let result = acquire(k, top.dst, bot.dst).and_then(|opt| {
            let Some((slot, bgr)) = opt else { return Ok(None) };
            for tex in [top.texture, bot.texture] {
                flush_clears(Some(tex));
            }
            vk(|v| v.scanout_vop2([top.texture, bot.texture], [slot.top_tex, slot.bot_tex], [slot.top_ext, slot.bot_ext], [top.src, bot.src], bgr))
                .map(|read| read.map(|r| (slot, r, overlay)))
        });
        match result {
            Ok(r) => r,
            Err(e) => {
                failed(k, &e);
                None
            }
        }
    })
}

pub(in super::super) fn flip(gl: GlRef, slot: Arc<Slot>, overlay: Option<Arc<crate::Overlay>>, frames: u32) -> Result<(), String> {
    PANEL.with_borrow_mut(|panel| {
        let panel = panel.as_mut().ok_or("no panel")?;
        let (paced, need_bar_draw, bar_hash) = {
            let tex_dirty = overlay.as_deref().is_some_and(|ov| {
                ov.textures.iter().any(|t| {
                    t.offset.is_some()
                        || !matches!(panel.overlay_textures.get(&t.id), Some(&(_, size)) if size == t.size)
                })
            });
            let Output::Kms(k) = &mut panel.output else {
                return Err("no KMS".into());
            };
            let paced = match k.pace(frames) {
                Ok(paced) => paced,
                Err(e) => {
                    failed(k, &e);
                    return Err(e);
                }
            };
            release_retiring_bar(k);
            match overlay.as_deref() {
                Some(ov) => {
                    let h = overlay_hash(ov);
                    let dirty = !k.scan.overlay_active
                        || k.scan.bar_hash != Some(h)
                        || tex_dirty
                        || !ov.free.is_empty();
                    (paced, dirty, Some(h))
                }
                None => (paced, false, None),
            }
        };
        if need_bar_draw {
            if let Some(ov) = overlay.as_deref() {
                let layout = layout_size();
                let layout = (layout.0 as i32, layout.1 as i32);
                let fit = Fit::new(layout, (1024, 1536));
                let (ov_fit, ov_space) = overlay_fit_and_space(ov, fit, layout);
                disturb();
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                    gl.viewport(0, 0, 1024, 1536);
                    gl.disable(glow::SCISSOR_TEST);
                    gl.disable(glow::BLEND);
                    gl.disable(glow::DEPTH_TEST);
                    gl.disable(glow::STENCIL_TEST);
                    gl.disable(glow::CULL_FACE);
                    gl.color_mask(true, true, true, true);
                    gl.clear_color(0.0, 0.0, 0.0, 1.0);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                    draw_overlay(&gl, panel, ov, 1536, ov_fit, ov_space)?;
                    if panel.egl.egl.SwapBuffers(panel.egl.display, panel.egl.surface()) == 0 {
                        return Err("could not swap VOP2 status bar buffer".into());
                    }
                }
            }
        }
        let Output::Kms(k) = &mut panel.output else {
            return Err("no KMS".into());
        };
        let overlays = k.scan.overlays.ok_or("no VOP2 overlays")?;
        let bottom = k.second.ok_or("no bottom CRTC")?.0;
        let bar = if need_bar_draw { Some(unsafe { lock_bar_fb(k)? }) } else { None };
        let update = need_bar_draw || (overlay.is_none() && (!k.scan.overlay_active || k.scan.bar_bo.is_some()));
        let primary_update = k.scan.top_primary.filter(|_| update)
            .map(|(id, prop)| (id, prop, bar.map_or(k.scan.black_fb, |(_, fb)| fb)));
        FLIPS_SEEN.store(0, Relaxed);
        let flags = DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_ATOMIC_NONBLOCK;
        // Independent per-CRTC non-blocking atomic commits (avoids dual-DSI lockstep 4-refresh tail)
        let rc_top = unsafe { commit_panel(k, overlays[0], k.crtc, slot.top_fb, slot.top_ext, [0, 77, 1024, 614], primary_update, flags, 1) };
        if !matches!(rc_top, Ok(0)) {
            if let Some((bo, _)) = bar {
                k.scan.retiring_bar_bo = Some(bo);
                release_retiring_bar(k);
            }
            failed(k, &format!("top commit {rc_top:?}"));
            return Err(format!("VOP2 top commit failed: {rc_top:?}"));
        }
        if update {
            k.scan.retiring_bar_bo = k.scan.bar_bo.take();
            k.scan.bar_bo = bar.map(|(bo, _)| bo);
            k.scan.bar_hash = bar_hash;
        }
        k.scan.overlay_active = true;
        k.asked = if paced { 0 } else { monotonic_micros() };
        k.pending = Some(Front::Direct { _slot: slot.clone() });
        let rc_bot = unsafe { commit_panel(k, overlays[1], bottom, slot.bot_fb, slot.bot_ext, [0, 0, 1024, 768], None, flags, 2) };
        if !matches!(rc_bot, Ok(0)) {
            FLIPS_SEEN.fetch_or(2, Relaxed);
            failed(k, &format!("bot commit {rc_bot:?}"));
            // Keep bottom pinned through the top event and GLES takeover.
            return Err(format!("VOP2 bottom commit failed: {rc_bot:?}"));
        }
        k.scan.bottom = Some(slot);
        k.scan.retry.success();
        Ok(())
    })
}

// After a late KMS failure the original game textures may already have
// changed. Present the completed, upright DMA-BUFs through GLES instead.
pub(in super::super) fn fallback(gl: GlRef, slot: &Slot, mut parts: Vec<Part>, frames: u32) -> Result<(), String> {
    for part in &mut parts {
        if let Part::Surface { top, area, smooth, .. } = *part {
            let (texture, (width, height)) = if top { (slot.top_tex, slot.top_ext) } else { (slot.bot_tex, slot.bot_ext) };
            let mut pixels = vk(|v| v.read(texture, 4))?;
            if slot.bgr {
                for px in pixels.chunks_exact_mut(4) {
                    px.swap(0, 2);
                }
            }
            *part = Part::Pixels { index: !top as usize, pixels, width, height, area, smooth };
        }
    }
    show(gl, parts, frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vop2_valid_screen_dims_and_extent() {
        let tex = (512, 832);
        for o in [0, 1, 16, 32] {
            let screen = [800, 480, 832, o];
            assert!(valid_screen_dims(screen), "o={o}");
            assert!(valid_screen_in_extent(screen, tex), "o={o}");
        }
        assert!(valid_screen_in_extent([640, 480, 640, 0], (512, 640)));
        assert!(valid_screen_in_extent([1200, 720, 1248, 48], (768, 1248)));
        assert!(!valid_screen_dims([800, 480, 832, -1]));
        assert!(!valid_screen_dims([800, 480, 800, 1]));
        assert!(!valid_screen_dims([800, 480, 832, 33]));
        assert!(!valid_screen_dims([0, 480, 832, 0]));
        assert!(!valid_screen_dims([800, 0, 832, 0]));
        assert!(!valid_screen_in_extent([800, 480, 900, 0], tex));
        assert!(!valid_screen_in_extent([800, 513, 832, 0], tex));
        assert!(!valid_screen_in_extent([800, 480, 832, 0], (479, 832)));
        assert!(!valid_screen_in_extent([800, 480, 832, 0], (512, 831)));
    }

    #[test]
    fn vop2_letterbox_rejects_straddling_triangle() {
        let layout = (1024, 1536);
        let fit = Fit::new(layout, layout);
        let v = |y: f32| crate::OverlayVertex { position: [10.0, y], uv: [0.0, 0.0], color: [255; 4] };
        let ok_top = crate::Overlay {
            whole: true,
            meshes: vec![crate::OverlayMesh {
                texture: 1,
                clip: [0, 0, 1024, 1536],
                vertices: vec![v(0.0), v(40.0), v(70.0)],
                indices: vec![0, 1, 2],
            }],
            ..Default::default()
        };
        assert!(is_letterbox_overlay(&ok_top, fit, layout));
        let straddle = crate::Overlay {
            whole: true,
            meshes: vec![crate::OverlayMesh {
                texture: 1,
                clip: [0, 0, 1024, 1536],
                vertices: vec![v(10.0), v(700.0), v(760.0)],
                indices: vec![0, 1, 2],
            }],
            ..Default::default()
        };
        assert!(!is_letterbox_overlay(&straddle, fit, layout));
        let clipped_top = crate::Overlay {
            whole: true,
            meshes: vec![crate::OverlayMesh {
                texture: 1,
                clip: [0, 0, 1024, 70],
                vertices: vec![v(10.0), v(700.0), v(760.0)],
                indices: vec![0, 1, 2],
            }],
            ..Default::default()
        };
        assert!(is_letterbox_overlay(&clipped_top, fit, layout));
    }
}
