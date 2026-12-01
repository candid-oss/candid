use std::{io, path::Path};

pub(super) struct AudioBounds {
    pub(super) seconds: f64,
    pub(super) samples: Option<(u32, u64)>,
}

/// Sample rate and valid sample count from a compressed recording, excluding codec padding.
/// An estimated duration is never sufficient to verify a replacement for an original.
pub fn exact_compressed_audio_samples(path: &Path) -> io::Result<Option<(u32, u64)>> {
    Ok(inspect_compressed_audio(path)?.and_then(|bounds| bounds.samples))
}

#[cfg(target_os = "macos")]
pub(super) fn inspect_compressed_audio(path: &Path) -> io::Result<Option<AudioBounds>> {
    let output = std::process::Command::new("/usr/bin/afinfo")
        .arg(path)
        .env("LC_ALL", "C")
        .output()?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(parse_afinfo(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(not(target_os = "macos"))]
pub(super) fn inspect_compressed_audio(_: &Path) -> io::Result<Option<AudioBounds>> {
    Ok(None)
}

#[cfg(target_os = "macos")]
fn parse_afinfo(info: &str) -> Option<AudioBounds> {
    let frames = info.lines().find_map(|line| {
        let (frames, _) = line.trim().strip_prefix("audio ")?.split_once(" valid frames")?;
        frames.trim().parse::<u64>().ok().filter(|frames| *frames > 0)
    });
    let rate = info.lines().find_map(|line| {
        let format = line.trim().strip_prefix("Data format:")?;
        let hz = format.split(',').find_map(|part| part.trim().strip_suffix("Hz"))?;
        hz.trim().parse::<u32>().ok().filter(|rate| *rate > 0)
    });
    if let (Some(frames), Some(rate)) = (frames, rate) {
        return Some(AudioBounds {
            seconds: frames as f64 / f64::from(rate),
            samples: Some((rate, frames)),
        });
    }
    let seconds = info.lines().find_map(|line| {
        let duration = line.trim().strip_prefix("estimated duration:")?;
        duration.split_whitespace().next()?.parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.)
    })?;
    Some(AudioBounds { seconds, samples: None })
}
