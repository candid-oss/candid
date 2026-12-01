//! Age-based reductions on existing rows and blobs. The background worker runs a bounded pass in the job queue.
use crate::{
    db::{int, text, RowExt},
    sha256_hex, uuid_v4, webp, Result, TimelineError, TimelineStore,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Cursor, Read},
    path::PathBuf,
};

pub const RETENTION_JOB: &str = "store.retention";
const DRAFT_AGE: i64 = 30 * 86_400_000;
const RETENTION_AGE: i64 = 90 * 86_400_000;
const THUMB_EDGE: usize = 512;
const MAX_IMAGE_BYTES: u64 = 64 << 20;
const MAX_IMAGE_PIXELS: usize = 40_000_000;
const SHOT_BATCH: i64 = 16;
const ROW_BATCH: i64 = 500;
const WRITER: &str = "library";
pub(crate) const RETRY_KEY: &str = "retention.image_retry/";
pub(crate) const FINGERPRINT_KEY: &str = "retention.image_fingerprint/";

/// The latest rev is also the revision counter. Keep it even if no revision is currently visible. Explicit episode
/// references in memories or entity mentions continue to resolve to the exact historical revision.
const OLD_EPISODES: &str = "status='superseded' AND producer<>'user'
    AND NOT EXISTS(SELECT 1 FROM corrections c WHERE c.target_type='episode' AND c.target_id=e.episode_id
                   AND c.action='confirm' AND COALESCE(json_extract(c.value_json,'$.from_rev'),e.rev)=e.rev)
    AND EXISTS(SELECT 1 FROM episodes newer WHERE newer.episode_id=e.episode_id AND newer.rev>e.rev)
    AND NOT EXISTS(SELECT 1 FROM memory_sources r WHERE r.ref_type='episode' AND r.ref_id=e.episode_id AND r.ref_rev=e.rev)
    AND NOT EXISTS(SELECT 1 FROM entity_mentions r WHERE r.ref_type='episode' AND r.ref_id=e.episode_id AND r.ref_rev=e.rev)";
const OLD_DIGESTS: &str = "status='superseded' AND producer<>'user'
    AND NOT EXISTS(SELECT 1 FROM corrections c WHERE c.target_type='digest' AND c.target_id=d.digest_id
                   AND c.action='confirm' AND COALESCE(json_extract(c.value_json,'$.from_rev'),d.rev)=d.rev)
    AND EXISTS(SELECT 1 FROM digests newer WHERE newer.digest_id=d.digest_id AND newer.rev>d.rev)";

const SCREENSHOTS: &str = "FROM events e JOIN event_blobs eb ON eb.event_id=e.event_id AND eb.role='original'
    JOIN blobs b ON b.sha256=eb.sha256
    LEFT JOIN store_meta retry ON retry.key='retention.image_retry/'||b.sha256
    WHERE e.kind='screen.shot' AND e.start_ms IS NOT NULL AND b.mime_type IN ('image/webp','image/jpeg','image/png')";

const LOGS: &[(&str, &str)] = &[
    ("access_log", "at_ms"),
    ("ai_calls", "started_ms"),
    ("changes", "at_ms"),
];

pub struct ScreenshotOriginal {
    event_id: String,
    sha256: String,
    path: PathBuf,
    mime: String,
}

pub struct ScreenshotPreview {
    bytes: Vec<u8>,
    width: usize,
    height: usize,
}

impl ScreenshotOriginal {
    /// File I/O, decode and encode run outside the store mutex.
    pub fn preview(&self) -> Result<ScreenshotPreview> {
        let bytes = read_original(&self.path)?;
        let (width, height, pixels, format) = match self.mime.as_str() {
            "image/png" => decode_png(&bytes)?,
            "image/jpeg" => {
                let (w, h, bgra) =
                    crate::library_conversion::decode_jpeg_bgra(&bytes, MAX_IMAGE_PIXELS)
                        .map_err(TimelineError::InvalidInput)?;
                (w as usize, h as usize, bgra, PixelFormat::Bgra)
            }
            _ => {
                let (w, h) = webp::dimensions(&bytes).ok_or_else(invalid_image)?;
                check_dimensions(w, h)?;
                let (w, h, rgb) = webp::decode_rgb(&bytes).ok_or_else(invalid_image)?;
                (w, h, rgb, PixelFormat::Rgb(3))
            }
        };
        let longest = width.max(height);
        let edge = THUMB_EDGE.min(longest.div_ceil(2));
        let tw = (width * edge / longest).max(1);
        let th = (height * edge / longest).max(1);
        let mut sampled = Vec::with_capacity(tw * th * 4);
        for y in 0..th {
            for x in 0..tw {
                let index = (y * height / th) * width + x * width / tw;
                sampled.extend_from_slice(&format.bgra(&pixels, index));
            }
        }
        let bytes = webp::encode_bgra(
            &sampled,
            tw as u32,
            th as u32,
            tw * 4,
            webp::DEFAULT_QUALITY,
        )
        .map_err(TimelineError::InvalidInput)?;
        Ok(ScreenshotPreview {
            bytes,
            width: tw,
            height: th,
        })
    }
}

fn invalid_image() -> TimelineError {
    TimelineError::InvalidInput("截图原件无法解码或超过尺寸上限".into())
}

fn read_original(path: &std::path::Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(invalid_image());
    }
    Ok(bytes)
}

fn check_dimensions(width: usize, height: usize) -> Result<()> {
    match width.checked_mul(height) {
        Some(pixels) if (1..=MAX_IMAGE_PIXELS).contains(&pixels) => Ok(()),
        _ => Err(invalid_image()),
    }
}

enum PixelFormat {
    Bgra,
    Rgb(usize),
    Gray(usize),
}

impl PixelFormat {
    fn bgra(&self, pixels: &[u8], index: usize) -> [u8; 4] {
        match *self {
            Self::Bgra => {
                let i = index * 4;
                [pixels[i], pixels[i + 1], pixels[i + 2], 255]
            }
            Self::Rgb(channels) => {
                let i = index * channels;
                [pixels[i + 2], pixels[i + 1], pixels[i], 255]
            }
            Self::Gray(channels) => {
                let g = pixels[index * channels];
                [g, g, g, 255]
            }
        }
    }
}

fn decode_png(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>, PixelFormat)> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let header = decoder.read_header_info().map_err(|_| invalid_image())?;
    check_dimensions(header.width as usize, header.height as usize)?;
    let mut reader = decoder.read_info().map_err(|_| invalid_image())?;
    let mut pixels = vec![0; reader.output_buffer_size().ok_or_else(invalid_image)?];
    let info = reader
        .next_frame(&mut pixels)
        .map_err(|_| invalid_image())?;
    let format = match info.color_type {
        png::ColorType::Rgb => PixelFormat::Rgb(3),
        png::ColorType::Rgba => PixelFormat::Rgb(4),
        png::ColorType::Grayscale => PixelFormat::Gray(1),
        png::ColorType::GrayscaleAlpha => PixelFormat::Gray(2),
        png::ColorType::Indexed => return Err(invalid_image()),
    };
    Ok((info.width as usize, info.height as usize, pixels, format))
}

impl TimelineStore {
    pub(crate) fn retention_screenshots_scan(&self) -> Result<Value> {
        self.retention_scan(|| {
            if !self.desktop_direct()? {
                return Ok(None);
            }
            let captured = self.db.first(
                &format!("SELECT e.start_ms {SCREENSHOTS} AND retry.value IS NULL ORDER BY e.start_ms LIMIT 1"),
                &[], |r| r.int(0),
            )?.map(|ms| ms.saturating_add(RETENTION_AGE));
            let retry = self.db.first(
                "SELECT MIN(MAX(e.start_ms+?, CAST(m.value AS INTEGER))) FROM store_meta m
                 CROSS JOIN event_blobs eb ON eb.sha256=substr(m.key,?) AND eb.role='original'
                 JOIN events e ON e.event_id=eb.event_id
                 WHERE m.key GLOB 'retention.image_retry/*' AND e.kind='screen.shot'",
                &[int(RETENTION_AGE), int(RETRY_KEY.len() as i64 + 1)], |r| r.opt_int(0),
            )?.flatten();
            Ok(captured.into_iter().chain(retry).min())
        })
    }

    pub(crate) fn retention_drafts_scan(&self) -> Result<Value> {
        self.retention_scan(|| {
            let mut next = None;
            for (table, alias, filter) in [
                ("episodes", "e", OLD_EPISODES),
                ("digests", "d", OLD_DIGESTS),
            ] {
                let oldest = self
                    .db
                    .first(
                        &format!("SELECT MIN(created_ms) FROM {table} {alias} WHERE {filter}"),
                        &[],
                        |r| r.opt_int(0),
                    )?
                    .flatten();
                next = next.into_iter().chain(oldest).min();
            }
            Ok(next.map(|ms| ms.saturating_add(DRAFT_AGE)))
        })
    }

    pub(crate) fn retention_audit_scan(&self) -> Result<Value> {
        self.retention_scan(|| {
            let access = self
                .db
                .first("SELECT MIN(at_ms) FROM access_log", &[], |r| r.opt_int(0))?
                .flatten();
            let calls = self
                .db
                .first("SELECT MIN(started_ms) FROM ai_calls", &[], |r| {
                    r.opt_int(0)
                })?
                .flatten();
            Ok(access
                .into_iter()
                .chain(calls)
                .min()
                .map(|ms| ms.saturating_add(RETENTION_AGE)))
        })
    }

    pub(crate) fn retention_changes_scan(&self) -> Result<Value> {
        self.retention_scan(|| {
            // The append cursor gives a deadline without a full scan on each event. At that deadline the actual
            // deletion uses timestamps, so a wall-clock adjustment cannot erase newer rows ahead of time.
            let first =
                self.db
                    .first("SELECT at_ms FROM changes ORDER BY seq LIMIT 1", &[], |r| {
                        r.int(0)
                    })?;
            Ok(first.map(|ms| ms.saturating_add(RETENTION_AGE)))
        })
    }

    /// Queues at most one pass. The job state re-arms every deadline when a pass completes.
    fn retention_scan(&self, deadline: impl FnOnce() -> Result<Option<i64>>) -> Result<Value> {
        let active = self.db.scalar(
            "SELECT EXISTS(SELECT 1 FROM jobs INDEXED BY jobs_pending WHERE state IN ('queued','running') AND kind=?)",
            &[text(RETENTION_JOB)],
        )? != 0;
        if active {
            return Ok(json!({}));
        }
        let next = deadline()?;
        if next.is_some_and(|due| due <= self.clock.now_ms()) {
            let failed = self.db.first(
                "SELECT state,updated_ms FROM jobs WHERE kind=? ORDER BY updated_ms DESC,rowid DESC LIMIT 1",
                &[text(RETENTION_JOB)],
                |r| (r.text(0), r.int(1)),
            )?;
            if let Some((state, at)) = failed {
                let retry = at.saturating_add(crate::background::RETRY_FAILED_MS);
                if state == "failed" && retry > self.clock.now_ms() {
                    return Ok(json!({"next_due_ms": retry}));
                }
            }
            self.enqueue_job(RETENTION_JOB, WRITER, &uuid_v4(), None, None)?;
            return Ok(json!({"changed": true}));
        }
        Ok(json!({"next_due_ms": next}))
    }

    pub fn retention_candidates(&self) -> Result<Vec<ScreenshotOriginal>> {
        if !self.desktop_direct()? {
            return Ok(Vec::new());
        }
        let now = self.clock.now_ms();
        self.db.query(
            &format!(
                "SELECT e.event_id,b.sha256,b.rel_path,b.mime_type {SCREENSHOTS}
                AND e.start_ms<=? AND COALESCE(CAST(retry.value AS INTEGER),0)<=?
                ORDER BY e.start_ms,e.event_id,b.sha256 LIMIT ?"
            ),
            &[
                int(now.saturating_sub(RETENTION_AGE)),
                int(now),
                int(SHOT_BATCH),
            ],
            |r| ScreenshotOriginal {
                event_id: r.text(0),
                sha256: r.text(1),
                path: self.root.join(r.text(2)),
                mime: r.text(3),
            },
        )
    }

    /// A broken or temporarily unavailable image should not stall the rest of the library's retention.
    pub fn defer_retention_image(&self, original: &ScreenshotOriginal) -> Result<()> {
        if !self.original_is_current(original)? {
            return Ok(());
        }
        let retry = self.clock.now_ms().saturating_add(86_400_000);
        self.db.execute(
            "INSERT OR REPLACE INTO store_meta(key,value) VALUES(?,?)",
            &[
                text(format!("{RETRY_KEY}{}", original.sha256)),
                text(retry.to_string()),
            ],
        )
    }

    fn original_is_current(&self, original: &ScreenshotOriginal) -> Result<bool> {
        Ok(self.db.scalar(
            "SELECT EXISTS(SELECT 1 FROM event_blobs WHERE event_id=? AND sha256=? AND role='original')",
            &[text(&original.event_id), text(&original.sha256)],
        )? != 0)
    }

    /// The original is unlinked only once a preview is durable. Other records sharing the original still own it.
    pub fn retain_screenshot_preview(
        &self,
        original: &ScreenshotOriginal,
        preview: &ScreenshotPreview,
    ) -> Result<bool> {
        let sha = sha256_hex(&preview.bytes);
        let rel = format!("blobs/sha256/{}/{}.webp", &sha[..2], sha);
        let path = self.root.join(&rel);
        let mut created = false;
        let mut files = Vec::new();
        let result = self.db.transaction(|| {
            if !self.original_is_current(original)? {
                return Ok(false);
            }
            let fingerprint = self.fingerprint_stored(&original.event_id)?;
            self.db.execute("INSERT OR IGNORE INTO store_meta(key,value) VALUES(?,?)",
                &[text(format!("{FINGERPRINT_KEY}{}", original.event_id)), text(fingerprint)])?;
            if self.db.scalar("SELECT COUNT(*) FROM blobs WHERE sha256=?", &[text(&sha)])? == 0 {
                crate::json_blobs::write_blob_file(&path, &preview.bytes)?;
                created = true;
                self.db.execute(
                    "INSERT INTO blobs(sha256,byte_count,mime_type,rel_path,pixel_w,pixel_h,created_ms) VALUES(?,?,'image/webp',?,?,?,?)",
                    &[text(&sha), int(preview.bytes.len() as i64), text(&rel), int(preview.width as i64),
                      int(preview.height as i64), int(self.clock.now_ms())],
                )?;
                self.record_change("blob", &sha, "insert")?;
            } else if !self.db.first("SELECT rel_path FROM blobs WHERE sha256=?", &[text(&sha)], |r| r.text(0))?
                .is_some_and(|stored| self.root.join(stored).is_file()) {
                return Err(TimelineError::Io("已有的截图缩略图文件缺失".into()));
            }
            self.db.execute("INSERT OR IGNORE INTO event_blobs(event_id,sha256,role) VALUES(?,?,'preview')",
                &[text(&original.event_id), text(&sha)])?;
            self.db.execute("DELETE FROM event_blobs WHERE event_id=? AND sha256=? AND role='original'",
                &[text(&original.event_id), text(&original.sha256)])?;
            self.drop_unreferenced_blobs([original.sha256.clone()], &mut files)?;
            self.db.execute("DELETE FROM store_meta WHERE key=?", &[text(format!("{RETRY_KEY}{}", original.sha256))])?;
            self.record_change("event", &original.event_id, "update")?;
            Ok(true)
        });
        if result.is_err() && created {
            let _ = fs::remove_file(path);
        }
        for file in files.into_iter().filter(|_| result.is_ok()) {
            let _ = fs::remove_file(file);
        }
        result
    }

    /// SQL-only aging. Each pass is bounded and leaves tombstones, corrections, current drafts and memories intact.
    pub fn retain_aged_rows(&self) -> Result<Value> {
        let now = self.clock.now_ms();
        self.db.transaction(|| {
            let mut revisions = 0;
            for (table, alias, filter) in [("episodes", "e", OLD_EPISODES), ("digests", "d", OLD_DIGESTS)] {
                self.db.execute(
                    &format!("DELETE FROM {table} WHERE rowid IN
                        (SELECT rowid FROM {table} {alias} WHERE created_ms<=? AND {filter} ORDER BY created_ms,rowid LIMIT ?)"),
                    &[int(now.saturating_sub(DRAFT_AGE)), int(ROW_BATCH)],
                )?;
                revisions += self.db.changes();
            }
            let mut logs = 0;
            for (table, time) in LOGS {
                self.db.execute(
                    &format!("DELETE FROM {table} WHERE rowid IN
                        (SELECT rowid FROM {table} WHERE {time}<=? ORDER BY {time},rowid LIMIT ?)"),
                    &[int(now.saturating_sub(RETENTION_AGE)), int(ROW_BATCH)],
                )?;
                logs += self.db.changes();
            }
            Ok(json!({"revisions": revisions, "logs": logs}))
        })
    }
}
