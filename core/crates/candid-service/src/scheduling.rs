//! Classify queued work for the host scheduler and keep the job ledger on a per-thread CPU clock.
//! Interactive request threads retain their existing priority.

#[cfg(target_os = "macos")]
#[path = "scheduling/macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "scheduling/windows.rs"]
mod platform;

#[cfg(any(target_os = "macos", windows))]
pub(crate) use platform::background;

#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) fn background() {}

/// CPU time this thread has used, in milliseconds (the ledger of background jobs, power v1 §3.6).
#[cfg(unix)]
pub(crate) fn thread_cpu_ms() -> i64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime writes into the timespec we own.
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) } != 0 { return 0; }
    t.tv_sec as i64 * 1000 + t.tv_nsec as i64 / 1_000_000
}

#[cfg(windows)]
pub(crate) use platform::thread_cpu_ms;

/// One-off bulk work the user is waiting for (the library conversion): may use the performance cores, unlike
/// `background`, which macOS keeps on the efficiency cores and throttles.
#[cfg(target_os = "macos")]
pub(crate) use platform::utility;

#[cfg(not(target_os = "macos"))]
pub(crate) fn utility() {}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn background_qos_applies_only_to_the_worker_thread() {
        unsafe extern "C" { fn qos_class_self() -> u32; }
        let caller = unsafe { qos_class_self() };
        let worker = std::thread::spawn(|| {
            super::background();
            unsafe { qos_class_self() }
        }).join().unwrap();
        assert_eq!(worker, 0x09);
        assert_eq!(unsafe { qos_class_self() }, caller);
    }
}
