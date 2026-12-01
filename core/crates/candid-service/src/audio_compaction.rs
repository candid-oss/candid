//! After processing, new recording parts are re-encoded from WAV to AAC with the system encoder (data model v1
//! §9.4: `.m4a`, mono, 48 kbps, the part's own sample rate). Encoding and verification run without the store lock;
//! the store swaps the original only if the part is still idle, and deletes the WAV.
use crate::{
    audio_platform::compact_aac,
    router::{lock, SharedStore},
};
use candid_store::{exact_compressed_audio_samples, media_compaction::COMPACT_AUDIO_BITRATE};
use std::{path::Path, time::Duration};

/// Quiet time after the last import or job before a part counts as processed.
pub const GRACE: Duration = Duration::from_secs(10 * 60);
const PER_PASS: usize = 8;

/// One pass at a time. When it runs is decided by the background loop (`background.rs`: once at start, then once
/// `GRACE` after media or jobs last changed, on the store clock); this only runs a pass and says when parts left
/// waiting out their grace period become due, so the loop can sleep until then.
pub(crate) struct Compactor {
    /// Whether some WAV may still be compacted. Until the first pass we do not know, so it starts true. When it is
    /// false only a new audio original can bring work, so the loop watches the media tables alone, not every job.
    pub waiting: bool,
}

impl Default for Compactor {
    fn default() -> Self {
        Compactor { waiting: true }
    }
}

impl Compactor {
    /// Runs one pass; returns the store-clock time a further pass is due, if any.
    pub fn run(&mut self, store: &SharedStore) -> Option<i64> {
        let done = pass(store, GRACE, PER_PASS);
        let s = lock(store);
        let (next, waiting) = s.media_compaction_next_ms(GRACE.as_millis() as i64).unwrap_or((None, true));
        self.waiting = waiting;
        if done >= PER_PASS {
            return Some(s.clock.now_ms());
        }
        next
    }
}

/// One pass; returns how many originals were compacted. Errors leave the WAV in place for a later pass.
pub fn pass(store: &SharedStore, grace: Duration, limit: usize) -> usize {
    let candidates = match lock(store).media_compaction_candidates(grace.as_millis() as i64, limit) {
        Ok(c) => c,
        Err(_) => return 0,
    };
    let mut done = 0;
    for candidate in candidates {
        let Ok(encoded) = compact_aac(&candidate.path, COMPACT_AUDIO_BITRATE) else {
            continue;
        };
        let verification = verify(
            &candidate.path,
            encoded.path(),
            candidate.sample_count,
            candidate.sample_rate,
        );
        if verification.is_ok()
            && lock(store)
                .media_compact_original(&candidate, encoded.path())
                .unwrap_or(false)
        {
            done += 1;
        }
    }
    done
}

/// The AAC must decode to exactly the WAV's frames at the WAV's rate (recording parts carry sample coordinates).
fn verify(wav: &Path, aac: &Path, count: Option<u64>, rate: Option<u32>) -> Result<(), String> {
    let source = crate::audio_chunks::AudioChunks::open(wav)?;
    if count.is_some_and(|c| c != source.frames) || rate.is_some_and(|r| r != source.rate) {
        return Err("part_bounds_mismatch".into());
    }
    let samples = exact_compressed_audio_samples(aac).map_err(|error| error.to_string())?;
    if samples != Some((source.rate, source.frames)) {
        return Err("compacted_frames_mismatch".into());
    }
    Ok(())
}
