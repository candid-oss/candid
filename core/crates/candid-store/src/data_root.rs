//! Shared filesystem rules for opening a timeline and for offline CLI migration.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum RootLockError {
    Open(io::Error),
    Acquire(io::Error),
    Busy,
}

/// Holds the data root's writer lock. Keep the lock file itself, so existing holders and new
/// contenders always open the same file.
#[derive(Debug)]
pub struct RootLock(File);

impl RootLock {
    /// Acquire the lock, waiting up to `wait` for another writer to leave. A zero wait still attempts it once.
    pub fn acquire(root: &Path, wait: Duration) -> std::result::Result<Self, RootLockError> {
        let file = private_file_options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(".lock"))
            .map_err(RootLockError::Open)?;
        let start = Instant::now();
        loop {
            match platform::try_lock(&file) {
                Ok(true) => return Ok(Self(file)),
                Ok(false) => {
                    let remaining = wait.saturating_sub(start.elapsed());
                    if remaining.is_zero() {
                        return Err(RootLockError::Busy);
                    }
                    std::thread::sleep(remaining.min(Duration::from_millis(200)));
                }
                Err(error) => return Err(RootLockError::Acquire(error)),
            }
        }
    }
}

impl Drop for RootLock {
    fn drop(&mut self) {
        platform::unlock(&self.0);
    }
}

/// Normalize a path lexically without following symbolic links or losing a drive or share prefix.
pub fn standardize(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    });
    let mut result = PathBuf::new();
    for component in absolute.components() {
        if matches!(component, Component::ParentDir) {
            result.pop();
        } else {
            result.push(component.as_os_str());
        }
    }
    result
}

/// Use owner-only POSIX permissions. Windows files inherit their data directory's ACL.
pub fn private_file_options() -> OpenOptions {
    let options = OpenOptions::new();
    #[cfg(unix)]
    let options = {
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = options;
        options.mode(0o600);
        options
    };
    options
}

/// Restrict an existing POSIX file or directory. Windows permissions are inherited from its parent.
pub fn restrict_permissions(path: &Path, directory: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if directory { 0o700 } else { 0o600 };
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = (path, directory);
}

#[cfg(unix)]
mod platform {
    use super::{io, File};
    use std::os::fd::AsRawFd;

    pub(super) fn try_lock(file: &File) -> io::Result<bool> {
        loop {
            // SAFETY: The descriptor belongs to the borrowed file and stays open throughout the call.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(true);
            }
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::Interrupted => continue,
                io::ErrorKind::WouldBlock => return Ok(false),
                _ => return Err(error),
            }
        }
    }

    pub(super) fn unlock(file: &File) {
        // SAFETY: The descriptor belongs to the borrowed file. Closing it also releases the lock.
        let _ = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standardize_keeps_the_root_while_folding_dot_components() {
        #[cfg(unix)]
        let paths = [("/../candid/tmp/../timeline", "/candid/timeline")];
        #[cfg(windows)]
        let paths = [
            (r"C:\candid\tmp\..\timeline", r"C:\candid\timeline"),
            (
                r"\\server\share\candid\tmp\..\timeline",
                r"\\server\share\candid\timeline",
            ),
        ];
        for (input, expected) in paths {
            assert_eq!(standardize(Path::new(input)), Path::new(expected));
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::{io, File};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, UnlockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    pub(super) fn try_lock(file: &File) -> io::Result<bool> {
        let mut offset = OVERLAPPED::default();
        // SAFETY: The file handle is synchronous and not inherited; the zeroed OVERLAPPED describes
        // a range starting at byte zero. The nonblocking call does not retain the pointer.
        let locked = unsafe {
            LockFileEx(
                file.as_raw_handle(),
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                u32::MAX,
                u32::MAX,
                &mut offset,
            )
        };
        if locked != 0 {
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
            Ok(false)
        } else {
            Err(error)
        }
    }

    pub(super) fn unlock(file: &File) {
        let mut offset = OVERLAPPED::default();
        // SAFETY: The range and live handle match the lock this object acquired.
        let _ = unsafe { UnlockFileEx(file.as_raw_handle(), 0, u32::MAX, u32::MAX, &mut offset) };
    }
}
