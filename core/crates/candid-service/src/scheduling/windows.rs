use std::ffi::c_void;

const THREAD_MODE_BACKGROUND_BEGIN: i32 = 0x0001_0000;

#[repr(C)]
#[derive(Default)]
struct FileTime {
    low: u32,
    high: u32,
}

impl FileTime {
    fn ticks(&self) -> u64 {
        (u64::from(self.high) << 32) | u64::from(self.low)
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThread() -> *mut c_void;
    fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32;
    fn GetThreadTimes(
        thread: *mut c_void,
        creation: *mut FileTime,
        exit: *mut FileTime,
        kernel: *mut FileTime,
        user: *mut FileTime,
    ) -> i32;
}

pub(crate) fn background() {
    // SAFETY: the pseudo-handle identifies the calling thread and does not need to be closed.
    if unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) } == 0 {
        eprintln!("background scheduling unavailable: {}", std::io::Error::last_os_error());
    }
}

pub(crate) fn thread_cpu_ms() -> i64 {
    let [mut creation, mut exit, mut kernel, mut user] = std::array::from_fn(|_| FileTime::default());
    // SAFETY: each out pointer refers to a separate initialized FILETIME for this call.
    if unsafe { GetThreadTimes(GetCurrentThread(), &mut creation, &mut exit, &mut kernel, &mut user) } == 0 {
        return 0;
    }
    (kernel.ticks().saturating_add(user.ticks()) / 10_000) as i64
}
