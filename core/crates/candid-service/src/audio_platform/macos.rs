use super::AudioCopy;
use candid_store::uuid_v4;
use std::{
    fs::DirBuilder,
    os::unix::fs::DirBuilderExt,
    path::Path,
    process::{Command, Stdio},
};

pub(crate) fn decode_mono_pcm(source: &Path) -> Result<AudioCopy, String> {
    convert(
        source,
        "processing.wav",
        &["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"],
        "audio_conversion_failed",
    )
}

pub(crate) fn compact_aac(source: &Path, bitrate: u32) -> Result<AudioCopy, String> {
    convert(
        source,
        "part.m4a",
        &["-f", "m4af", "-d", "aac", "-b", &bitrate.to_string(), "-c", "1"],
        "audio_compaction_failed",
    )
}

fn convert(source: &Path, name: &str, args: &[&str], failure: &str) -> Result<AudioCopy, String> {
    let directory = std::env::temp_dir().join(format!("candid-audio-{}", uuid_v4()));
    DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .map_err(|_| "processing_copy_failed")?;
    let copy = AudioCopy {
        output: directory.join(name),
    };
    let status = Command::new("/usr/bin/afconvert")
        .args(args)
        .arg(source)
        .arg(copy.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if status.is_ok_and(|status| status.success()) {
        Ok(copy)
    } else {
        Err(failure.into())
    }
}
