//! What each screenshot added over the one before it (docs/specs/local-channel.md#local-channel, `app_frame_changes`):
//! the detail list under 「今天」 shows one line per screenshot. No model: the frames' OCR text (else the screen text
//! read with them) is compared line by line, and the first new line that means something is kept, with
//! ever-changing noise (clocks, timers, counters, dates) left out and cut to about 12 characters. A frame without
//! any text, or with nothing new, gets no line.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::db::{text, RowExt, P};
use crate::store::TimelineStore;
use crate::{Result, TimelineError};

/// At most this many screenshots per call (one detail shows up to a few hundred).
const MAX_FRAMES: usize = 400;
/// The line is cut to this many characters (plus an ellipsis).
const LIMIT: usize = 12;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AppFrameChangesRequest {
    /// Screenshot record IDs in the order they are shown.
    pub screenshot_ids: Vec<String>,
    /// Lines that are not news on their own (the window title, the app name).
    #[serde(default)]
    pub ignore: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AppFrameChangesResponse {
    /// Screenshot record ID → what it added. Frames with nothing found are absent.
    pub changes: HashMap<String, String>,
}

impl TimelineStore {
    pub fn app_frame_changes(&self, req: &AppFrameChangesRequest, client_id: &str) -> Result<AppFrameChangesResponse> {
        self.audited("app_frame_changes", client_id, req, |r: &AppFrameChangesResponse| Some(r.changes.len() as i64), |_| {
            self.require_internal(client_id)?;
            if req.screenshot_ids.len() > MAX_FRAMES {
                return Err(TimelineError::InvalidInput(format!("app_frame_changes 最多 {MAX_FRAMES} 张")).into());
            }
            let ignored: HashSet<String> = req.ignore.iter().map(|s| normalized(s)).collect();
            let mut changes = HashMap::new();
            // Everything read in the earlier frames: OCR reads a sidebar entry a little differently from frame to
            // frame, and comparing with the previous frame alone would report that entry again and again.
            let mut earlier: Option<Lines> = None;
            for id in &req.screenshot_ids {
                let Some(now) = self.frame_ocr_text(id)?.map(|t| Lines::new(&t)) else { continue };
                match &mut earlier {
                    Some(before) => {
                        if let Some(line) = added(before, &now, &ignored) {
                            changes.insert(id.clone(), line);
                        }
                        before.absorb(now);
                    }
                    None => earlier = Some(now),
                }
            }
            Ok(AppFrameChangesResponse { changes })
        })
    }

    /// What a screenshot shows as text: its latest OCR run, else the screen text of the observation it was taken
    /// for (stored only where the source keeps text).
    fn frame_ocr_text(&self, record_id: &str) -> Result<Option<String>> {
        let Some((event, _)) = self.screenshot_event(record_id)? else { return Ok(None) };
        let mut runs = self.recognition_rows(
            "AND json_extract(e.payload_json,'$.method')='ocr' AND e.parent_event_id=?",
            vec![text(&event) as P],
        )?;
        runs.sort_by_key(|r| std::cmp::Reverse(r.completed_ms));
        if let Some(ocr) = runs.into_iter().map(|r| r.text).find(|t| !t.trim().is_empty()) {
            return Ok(Some(ocr));
        }
        let parent = self.db.first("SELECT parent_event_id FROM events WHERE event_id=?", &[text(&event)], |r| r.opt_text(0))?.flatten();
        let Some(parent) = parent else { return Ok(None) };
        Ok(self.texts_for(&[parent.as_str()])?.remove(&parent).map(|(body, _)| body).filter(|b| !b.trim().is_empty()))
    }
}

/// One text split into lines, with the sets a comparison needs, built once.
struct Lines {
    lines: Vec<String>,
    seen: HashSet<String>,
    shapes: HashSet<String>,
}

impl Lines {
    /// Adds another frame's lines to what has been seen.
    fn absorb(&mut self, other: Lines) {
        self.seen.extend(other.seen);
        self.shapes.extend(other.shapes);
    }

    fn new(text: &str) -> Self {
        let lines: Vec<String> = text.lines().map(normalized).filter(|l| !l.is_empty()).collect();
        let seen = lines.iter().cloned().collect();
        let shapes = lines.iter().map(|l| shape(l)).collect();
        Lines { lines, seen, shapes }
    }
}

fn added(previous: &Lines, current: &Lines, ignored: &HashSet<String>) -> Option<String> {
    current
        .lines
        .iter()
        .find(|l| !previous.seen.contains(*l) && !previous.shapes.contains(&shape(l)) && !ignored.contains(*l) && meaningful(l))
        .map(|l| clip(l))
}

fn normalized(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Digits folded, so a ticking clock or counter reads as the line it was.
fn shape(line: &str) -> String {
    line.chars().map(|c| if c.is_numeric() { '#' } else { c }).collect()
}

/// Enough words to say something, not mostly digits, and not a time, date or duration on its own.
fn meaningful(line: &str) -> bool {
    let weight: usize = line.chars().filter(|c| c.is_alphabetic()).map(|c| if c as u32 >= 0x2E80 { 2 } else { 1 }).sum();
    if weight < 4 {
        return false;
    }
    let count = line.chars().count();
    let digits = line.chars().filter(|c| c.is_numeric()).count();
    if digits * 2 >= count {
        return false;
    }
    let short = count <= 20;
    !(short && (has_clock(line) || has_date_unit(line) || has_latin_duration(line) || starts_with_weekday(line)))
}

fn clip(line: &str) -> String {
    if line.chars().count() <= LIMIT { line.to_string() } else { line.chars().take(LIMIT).collect::<String>() + "…" }
}

/// `12:30`, `9：05`.
fn has_clock(line: &str) -> bool {
    let c: Vec<char> = line.chars().collect();
    (0..c.len()).any(|i| {
        let mut j = i;
        while j < c.len() && c[j].is_ascii_digit() && j - i < 2 {
            j += 1;
        }
        j > i && j + 2 < c.len() && matches!(c[j], ':' | '：') && c[j + 1].is_ascii_digit() && c[j + 2].is_ascii_digit()
    })
}

/// A number followed by a Chinese date or time unit: `3 分钟`, `12月`.
fn has_date_unit(line: &str) -> bool {
    let c: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < c.len() {
        if c[i].is_numeric() {
            let mut j = i;
            while j < c.len() && c[j].is_numeric() {
                j += 1;
            }
            let mut k = j;
            while k < c.len() && c[k].is_whitespace() {
                k += 1;
            }
            if k < c.len() && "年月日号时分秒周天".contains(c[k]) {
                return true;
            }
            i = j;
        } else {
            i += 1;
        }
    }
    false
}

/// A number followed by a Latin time unit as its own word: `5 min`, `3pm`, `10s`.
fn has_latin_duration(line: &str) -> bool {
    const UNITS: [&str; 10] = ["am", "pm", "sec", "min", "mins", "hr", "hrs", "h", "m", "s"];
    let c: Vec<char> = line.to_lowercase().chars().collect();
    let word = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut i = 0;
    while i < c.len() {
        if c[i].is_ascii_digit() && (i == 0 || !word(c[i - 1])) {
            let mut j = i;
            while j < c.len() && c[j].is_ascii_digit() {
                j += 1;
            }
            let mut k = j;
            while k < c.len() && c[k].is_whitespace() {
                k += 1;
            }
            let mut end = k;
            while end < c.len() && c[end].is_ascii_alphabetic() {
                end += 1;
            }
            let unit: String = c[k..end].iter().collect();
            if UNITS.contains(&unit.as_str()) && (end == c.len() || !word(c[end])) {
                return true;
            }
            i = j;
        } else {
            i += 1;
        }
    }
    false
}

fn starts_with_weekday(line: &str) -> bool {
    ["星期", "周", "礼拜"].iter().any(|p| {
        line.strip_prefix(p).and_then(|rest| rest.chars().next()).is_some_and(|c| "一二三四五六日天".contains(c))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(before: &str, after: &str) -> Option<String> {
        added(&Lines::new(before), &Lines::new(after), &HashSet::new())
    }

    #[test]
    fn the_first_new_line_that_means_something_is_kept_and_cut() {
        assert_eq!(change("SYNTHETIC 收件箱\n第一封", "SYNTHETIC 收件箱\n第一封\n回复了报价单"), Some("回复了报价单".into()));
        assert_eq!(change("a", "SYNTHETIC 这一行新加的内容超过了十二个字"), Some("SYNTHETIC 这一…".into()));
        assert_eq!(change("SYNTHETIC 同样", "SYNTHETIC 同样"), None);
    }

    #[test]
    fn clocks_counters_and_dates_are_not_news() {
        assert_eq!(change("SYNTHETIC 文档\n已运行 3 分钟", "SYNTHETIC 文档\n已运行 4 分钟"), None);
        assert_eq!(change("x", "12:45"), None);
        assert_eq!(change("x", "下午 3:05 发送"), None);
        assert_eq!(change("x", "12月2日"), None);
        assert_eq!(change("x", "星期三"), None);
        assert_eq!(change("x", "ETA 5 min"), None);
        assert_eq!(change("x", "12345 678"), None);
        assert_eq!(change("x", "build 5 minutes ago and more words here"), Some("build 5 minu…".into()));
    }

    #[test]
    fn a_step_adds_the_first_new_line_that_means_something() {
        // Moved from the App's former EpisodeChange test, same cases.
        let before = "Inbox\n12:41\nDraft reply to Lin\n已用时 00:03:12";
        let after = "Inbox\n12:42\nDraft reply to Lin\n已用时 00:03:27\n周三\n季度预算的修改意见\n第二行";
        assert_eq!(change(before, after), Some("季度预算的修改意见".into()));
        assert_eq!(change("a", "a\nThe quarterly budget review notes"), Some("The quarterl…".into()));
        assert_eq!(change(before, "Inbox\n12:43\nDraft reply to Lin\n已用时 00:04:01"), None);
        let ignored: HashSet<String> = ["Budget.xlsx".to_string()].into_iter().collect();
        assert_eq!(added(&Lines::new("x"), &Lines::new("Budget.xlsx\nLine items for March"), &ignored), Some("Line items f…".into()));
    }

    #[test]
    fn a_line_seen_in_any_earlier_frame_is_not_news_again() {
        let mut earlier = Lines::new("SYNTHETIC 侧栏甲\n正文");
        earlier.absorb(Lines::new("正文\n第二段"));
        // The sidebar entry dropped out of one frame and came back: still not news.
        assert_eq!(added(&earlier, &Lines::new("SYNTHETIC 侧栏甲\n正文\n第二段"), &HashSet::new()), None);
    }

    #[test]
    fn the_window_title_is_not_news() {
        let ignored: HashSet<String> = ["SYNTHETIC 窗口".to_string()].into_iter().collect();
        assert_eq!(added(&Lines::new("a"), &Lines::new("SYNTHETIC 窗口\n新的一段话"), &ignored), Some("新的一段话".into()));
    }
}
