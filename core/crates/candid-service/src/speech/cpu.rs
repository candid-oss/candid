//! CPU time of a speech server process, for the energy ledger (`jobs.cpu_ms`): the core reads it from the system
//! instead of trusting the server to report it.

/// User plus system CPU of `pid` so far, in milliseconds; 0 when it cannot be read.
#[cfg(target_os = "macos")]
#[allow(deprecated)]
pub fn process_cpu_ms(pid: u32) -> i64 {
    // SAFETY: proc_pidinfo writes at most `size` bytes into the struct we own; mach_timebase_info into ours.
    unsafe {
        let mut info: libc::proc_taskinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_taskinfo>() as i32;
        if libc::proc_pidinfo(pid as i32, libc::PROC_PIDTASKINFO, 0, &mut info as *mut _ as *mut libc::c_void, size) != size {
            return 0;
        }
        // On Apple silicon these are Mach absolute time units, not nanoseconds.
        let mut base = libc::mach_timebase_info { numer: 0, denom: 0 };
        let ok = libc::mach_timebase_info(&mut base) == 0 && base.denom != 0;
        let ticks = (info.pti_total_user + info.pti_total_system) as u128;
        let ns = if ok { ticks * base.numer as u128 / base.denom as u128 } else { ticks };
        (ns / 1_000_000) as i64
    }
}

#[cfg(target_os = "linux")]
pub fn process_cpu_ms(pid: u32) -> i64 {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { return 0 };
    // Fields after the command name, which may contain spaces: utime and stime are the 12th and 13th.
    let Some(rest) = stat.rsplit_once(')').map(|(_, r)| r) else { return 0 };
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let ticks: i64 = fields.get(11).and_then(|v| v.parse().ok()).unwrap_or(0) + fields.get(12).and_then(|v| v.parse().ok()).unwrap_or(0);
    // SAFETY: sysconf has no preconditions.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1);
    ticks * 1000 / hz
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn process_cpu_ms(_pid: u32) -> i64 { 0 }
