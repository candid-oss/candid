//! Host audio conversions used by the recording workflows. Source paths are always read-only.
use std::path::{Path, PathBuf};

pub(super) struct AudioCopy {
    output: PathBuf,
}

impl AudioCopy {
    pub(super) fn path(&self) -> &Path {
        &self.output
    }
}

impl Drop for AudioCopy {
    fn drop(&mut self) {
        if let Some(directory) = self.output.parent() {
            let _ = std::fs::remove_dir_all(directory);
        }
    }
}

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub(super) use macos::{compact_aac, decode_mono_pcm};

#[cfg(not(target_os = "macos"))]
pub(super) fn decode_mono_pcm(_: &Path) -> Result<AudioCopy, String> {
    Err("audio_conversion_unavailable".into())
}

#[cfg(not(target_os = "macos"))]
pub(super) fn compact_aac(_: &Path, _: u32) -> Result<AudioCopy, String> {
    Err("audio_compaction_unavailable".into())
}
