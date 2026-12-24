//! the pocket-native program, the frontend in src/lib.rs run with this
//! process's arguments.

fn main() {
    // an arena per thread kept 40 MB of freed memory in smash, but Vulkan's
    // threads need more than two. known from the last game
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: before any thread starts
    unsafe { libc::mallopt(libc::M_ARENA_MAX, if pocket_native::drew_vulkan() { 4 } else { 2 }) };
    pocket_native::run(std::env::args().skip(1).collect());
}
