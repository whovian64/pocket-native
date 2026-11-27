//! Android's performance hints: how long the game thread worked each frame,
//! told to the system against a frame's time, so it sets the CPU's clocks to
//! meet it rather than guess. Android 13 on, looked up as it runs.

use std::ffi::c_void;
use std::time::Duration;

pub struct Hint {
    session: *mut c_void,
    report: unsafe extern "C" fn(*mut c_void, i64) -> i32,
}

impl Hint {
    /// a session for this thread, frame long a frame's work at most, none
    /// where the system has none to give.
    pub fn new(frame: Duration) -> Option<Hint> {
        if !cfg!(target_os = "android") {
            return None;
        }
        // SAFETY: the system's own library and functions, by their documented
        // signatures, each checked for before it is called
        unsafe {
            let library = libc::dlopen(c"libandroid.so".as_ptr(), libc::RTLD_NOW);
            if library.is_null() {
                return None;
            }
            let find = |name: &std::ffi::CStr| libc::dlsym(library, name.as_ptr());
            let (manager, create, report) =
                (find(c"APerformanceHint_getManager"), find(c"APerformanceHint_createSession"), find(c"APerformanceHint_reportActualWorkDuration"));
            if manager.is_null() || create.is_null() || report.is_null() {
                return None;
            }
            let manager = std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> *mut c_void>(manager)();
            let create = std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *const i32, usize, i64) -> *mut c_void>(create);
            if manager.is_null() {
                return None;
            }
            let thread = libc::gettid();
            let session = create(manager, &thread, 1, frame.as_nanos() as i64);
            if session.is_null() {
                return None;
            }
            log::info!("performance hints: the game thread's work told to the system each frame, against {:.1} ms", frame.as_secs_f64() * 1000.0);
            Some(Hint { session, report: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, i64) -> i32>(report) })
        }
    }

    pub fn report(&self, work: Duration) {
        // SAFETY: the session made in new, for the thread reporting
        unsafe { (self.report)(self.session, work.as_nanos().max(1) as i64) };
    }
}
