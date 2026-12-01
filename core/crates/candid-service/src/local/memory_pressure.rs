/// Returns memory freed by a mirroring pass or a verification to the system, so the idle helper does not keep the
/// first sync's peak (macOS keeps freed pages in the malloc zones otherwise).
pub fn release_memory() {
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: a null zone means all zones; goal 0 means as much as possible.
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    }
}
