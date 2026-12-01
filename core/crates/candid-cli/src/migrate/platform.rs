//! Host-specific operations for the portable backup and migration format.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

pub(super) fn default_support() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute())
                    .map(|profile| profile.join("AppData").join("Local"))
            });
        local.map(|path| path.join("Candid"))
    }
    #[cfg(not(windows))]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        Some(home.join("Library/Application Support/Candid"))
    }
}

pub(super) const PREFERENCES_DOMAIN: &str = "io.github.candid-oss.candid";
pub(super) const HAS_APP_PREFERENCES: bool = cfg!(target_os = "macos");

pub(super) fn preferences_exist() -> bool {
    defaults("read", None)
}

pub(super) fn export_preferences(path: &Path) -> bool {
    defaults("export", Some(path))
}

pub(super) fn import_preferences(path: &Path) -> bool {
    defaults("import", Some(path))
}

fn defaults(action: &str, path: Option<&Path>) -> bool {
    #[cfg(target_os = "macos")]
    {
        let mut command = std::process::Command::new("/usr/bin/defaults");
        command.args([action, PREFERENCES_DOMAIN]);
        if let Some(path) = path {
            command.arg(path);
        }
        command
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (action, path);
        false
    }
}

/// Unix flushes the full tree before publication. Windows syncs each completed output file.
pub(super) fn flush_written_file(file: &File) -> io::Result<()> {
    #[cfg(windows)]
    return file.sync_all();
    #[cfg(not(windows))]
    {
        let _ = file;
        Ok(())
    }
}

pub(super) fn flush_snapshot(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    return fs::OpenOptions::new().write(true).open(path)?.sync_all();
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(())
    }
}

pub(super) fn flush_tree() {
    #[cfg(unix)]
    // SAFETY: sync(2) has no arguments or preconditions.
    unsafe {
        libc::sync();
    }
}

pub(super) fn link_directory(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    return std::os::windows::fs::symlink_dir(target, link);
}

pub(super) fn remove_directory_link(link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return fs::remove_file(link);
    #[cfg(windows)]
    return fs::remove_dir(link);
}
