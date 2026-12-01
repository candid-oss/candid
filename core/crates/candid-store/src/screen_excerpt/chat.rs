//! Prepare visible chat bubbles, then merge them into the conversation using their screen order and evidence.

use super::timeline::{
    align, centered_line, merge_history, system_line, time_marker, VisibleMessage, NEAR_MS,
};
use super::{
    chat_app, chat_has_member_count, chat_key, chat_pane, chat_title, in_chat_pane, ocr_header,
    same_message, similarity, ChatMessage, OcrLine, INPUT_BAND_TOP,
};
use crate::curated::NewMessage;
use crate::db::{opt_text, text, RowExt};
use crate::{sha256_hex, Result, TimelineStore};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

impl TimelineStore {
    pub(super) fn write_chat_frame(
        &self,
        shot: &str,
        out: &Value,
        start: i64,
        app: Option<&str>,
        title: Option<&str>,
        producer: &str,
    ) -> Result<Value> {
        let app_name = app.unwrap_or("");
        let lines = self.shot_ocr_lines(shot)?;
        let pane = chat_pane(app_name, &lines);
        let ocr_name = ocr_header(app_name, &lines);
        let image = if pane.is_some() && chat_app(app_name) {
            self.shot_blob(shot)?
                .and_then(|(path, _)| std::fs::read(self.root.join(path)).ok())
                .and_then(|b| crate::webp::decode_rgb(&b))
        } else {
            None
        };
        let mark = |line: &OcrLine| {
            centered_line(line, pane)
                .then(|| time_marker(&line.3, &self.clock.zone, start))
                .flatten()
        };
        let mut markers: Vec<_> = lines.iter().filter_map(|l| Some((l.2, mark(l)?))).collect();
        markers.sort_unstable();
        let frame = out["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let body = m["text"].as_str()?.trim();
                if body.is_empty()
                    || system_line(body)
                    || time_marker(body, &self.clock.zone, start).is_some()
                        && lines
                            .iter()
                            .any(|l| l.3.trim() == body && centered_line(l, pane))
                {
                    return None;
                }
                let actor = match m["from"].as_str()? {
                    "me" => "self",
                    "other" => "other",
                    "unknown" => "unknown",
                    _ => return None,
                };
                let sender = m["sender"].as_str().and_then(|s| clean_sender(s, app_name));
                Some((actor.to_string(), body.to_string(), sender))
            })
            .collect();
        let placed = place_by_geometry(frame, title.unwrap_or(""), &lines, pane, &|b| {
            image
                .as_ref()
                .is_some_and(|img| own_bubble(img, app_name, b))
        });
        let frame: Vec<_> = placed
            .into_iter()
            .map(|(message, y)| {
                let marked_at = y.and_then(|y| {
                    markers
                        .iter()
                        .rev()
                        .find(|(top, _)| *top < y)
                        .map(|(_, t)| *t)
                });
                VisibleMessage {
                    message,
                    marked_at,
                    top: y,
                }
            })
            .collect();
        if frame.is_empty() {
            return Ok(json!({"kind": "chat", "appended": 0}));
        }
        // Prefer the OCR header. Ignore an empty header or an app name, then try the model's title.
        let named = ocr_name
            .as_deref()
            .into_iter()
            .chain(out["title"].as_str())
            .map(str::trim)
            .find(|t| {
                let key = chat_key(t);
                !key.is_empty() && key != chat_key(app_name)
            });
        let recent = self.db.query(
            "SELECT conversation_id,COALESCE(title,''),last_ms FROM conversations WHERE kind='chat' AND app IS ? ORDER BY last_ms DESC LIMIT 500",
            &[opt_text(app)], |r| (r.text(0), r.text(1), r.int(2)),
        )?;
        let (conversation_id, title) = match named {
            Some(t) => {
                let key = chat_key(t);
                let same = recent
                    .iter()
                    .find(|(_, other, _)| chat_key(other) == key)
                    .or_else(|| {
                        recent
                            .iter()
                            .find(|(_, other, _)| similarity(&chat_key(other), &key) >= 0.85)
                    });
                match same {
                    Some((id, _, _)) => (id.clone(), t.to_string()),
                    None => (
                        format!(
                            "chat:{}",
                            &sha256_hex(format!("{app_name}\u{1f}{key}").as_bytes())[..24]
                        ),
                        t.to_string(),
                    ),
                }
            }
            None => match recent
                .iter()
                .find(|(_, _, at)| start.abs_diff(*at) <= 15 * 60_000)
            {
                Some((id, other, _)) => (id.clone(), other.clone()),
                None => return Ok(json!({"kind": "chat", "appended": 0, "note": "untitled"})),
            },
        };
        let mut known = self.chat_history(&conversation_id, start)?;
        let mut read_at = HashSet::new();
        for at in frame
            .iter()
            .filter_map(|m| m.marked_at)
            .filter(|at| read_at.insert(*at))
        {
            merge_history(&mut known, self.chat_history(&conversation_id, at)?);
        }
        let (mut score, mut matches) = align(&known, &frame, start);
        if score < frame.len() * 3 {
            if let Some(anchor) = self.chat_history_anchor(&conversation_id, &frame, start)? {
                if !known.iter().any(|m| m.at == anchor) {
                    merge_history(&mut known, self.chat_history(&conversation_id, anchor)?);
                    (score, matches) = align(&known, &frame, start);
                }
            }
        }
        if named.is_none() && score == 0 {
            return Ok(json!({"kind": "chat", "appended": 0, "note": "untitled"}));
        }

        // Position an unmatched bubble at its own observation time. Nearby anchors preserve the screen
        // order when several frames overlap. Distant anchors do not move undated bubbles into old history.
        let mut appended = 0;
        let mut ordinal = 0;
        let mut previous = None;
        let mut used: HashSet<_> = matches.iter().flatten().copied().collect();
        if named.is_some_and(|name| chat_has_member_count(app_name, name))
            && recent
                .iter()
                .any(|(id, old, _)| *id == conversation_id && !chat_has_member_count(app_name, old))
        {
            self.db.execute(
                "UPDATE conversations SET title=? WHERE conversation_id=?",
                &[text(&title), text(&conversation_id)],
            )?;
        }
        let current_pane = pane_text(&lines, pane);
        let mut earlier_panes = HashMap::new();
        for (i, visible) in frame.into_iter().enumerate() {
            let base = visible.marked_at.unwrap_or(start);
            let at = base + ordinal as i64;
            if let Some(j) = matches[i] {
                previous = Some(self.observe_earlier_chat_message(
                    &known[j],
                    shot,
                    start,
                    base + i as i64,
                )?);
                continue;
            }
            // OCR and media cards occasionally come back in a different order. Recover repeats left outside
            // the ordered alignment without letting two visible bubbles claim the same stored occurrence.
            let long = visible
                .message
                .1
                .chars()
                .filter(|c| c.is_alphanumeric())
                .count()
                >= 12;
            if let Some((j, _)) = known
                .iter()
                .enumerate()
                .filter(|(j, prior)| !used.contains(j) && (long || prior.near(base, start)))
                .filter(|(_, prior)| same_message(&prior.message, &visible.message))
                .min_by_key(|(_, prior)| prior.at.abs_diff(base))
            {
                used.insert(j);
                self.observe_earlier_chat_message(&known[j], shot, start, base + i as i64)?;
                continue;
            }
            // A scroll can change which timestamp separator is visible. The same unique OCR bubble
            // moving together with surrounding lines is stronger evidence than the inferred time.
            let body_key = bubble_text(&visible.message.1);
            if let Some(top) = visible.top {
                if current_pane
                    .get(&body_key)
                    .is_some_and(|points| points.iter().any(|&(_, y)| y == top))
                {
                    let mut repeated = false;
                    for (j, prior) in known.iter().enumerate().filter(|(j, prior)| {
                        !used.contains(j)
                            && prior.message.0 == visible.message.0
                            && bubble_text(&prior.message.1) == body_key
                    }) {
                        let Some(source) = self.chat_source(&prior.id)? else {
                            continue;
                        };
                        let earlier = match earlier_panes.entry(source.clone()) {
                            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                            std::collections::hash_map::Entry::Vacant(entry) => {
                                let earlier_lines = self.shot_ocr_lines(&source)?;
                                let earlier_pane = chat_pane(app_name, &earlier_lines);
                                entry.insert(pane_text(&earlier_lines, earlier_pane))
                            }
                        };
                        if same_visible_bubble(&body_key, top, earlier, &current_pane) {
                            used.insert(j);
                            self.observe_earlier_chat_message(prior, shot, start, base + i as i64)?;
                            repeated = true;
                            break;
                        }
                    }
                    if repeated {
                        continue;
                    }
                }
            }
            let next = matches[i + 1..]
                .iter()
                .flatten()
                .next()
                .map(|&j| known[j].at);
            let mut at = at;
            if let Some(left) = previous.filter(|t: &i64| t.abs_diff(base) <= NEAR_MS as u64) {
                at = at.max(left + 1);
            }
            if let Some(right) = next.filter(|t| {
                t.abs_diff(base) <= NEAR_MS as u64 && previous.is_none_or(|left| left + 1 < *t)
            }) {
                at = at.min(right - 1);
            }
            let (actor, body, sender) = visible.message;
            self.upsert_conversation(&conversation_id, "chat", app, Some(&title), at, producer)?;
            appended += self.insert_message(&NewMessage {
                message_id: format!(
                    "sx:{}",
                    &sha256_hex(format!("{shot}\u{1f}{ordinal}").as_bytes())[..32]
                ),
                conversation_id: &conversation_id,
                sent_ms: at,
                actor: &actor,
                sender,
                text: body,
                producer,
                sources: vec![shot.to_string()],
            })?;
            ordinal += 1;
            previous = Some(at);
        }
        Ok(json!({"kind": "chat", "conversation_id": conversation_id, "appended": appended}))
    }
}

type PaneText = HashMap<String, Vec<(i64, i64)>>;

fn bubble_text(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn pane_text(ocr: &[OcrLine], pane: Option<(i64, i64)>) -> PaneText {
    let Some((left, bottom)) = pane else {
        return PaneText::new();
    };
    let mut words = PaneText::new();
    for line in ocr.iter().filter(|line| in_chat_pane(line, left, bottom)) {
        let key = bubble_text(&line.3);
        if !key.is_empty() {
            words.entry(key).or_default().push((line.0, line.2));
        }
    }
    words
}

/// The earlier frame must locate one unique bubble. In the current frame use the exact line that
/// was assigned to this message. Both need two unique text neighbors moving with the bubble.
fn same_visible_bubble(body: &str, top: i64, earlier: &PaneText, current: &PaneText) -> bool {
    let (Some(&[(old_x, old_y)]), Some(&(x, y))) = (
        earlier.get(body).map(Vec::as_slice),
        current
            .get(body)
            .and_then(|points| points.iter().find(|&&(_, y)| y == top)),
    ) else {
        return false;
    };
    if old_x.abs_diff(x) > 20 {
        return false;
    }
    current
        .iter()
        .filter(|(key, point)| {
            if key.as_str() == body || key.chars().count() < 2 {
                return false;
            }
            let ([(new_x, new_y)], Some(&[(prev_x, prev_y)])) =
                (point.as_slice(), earlier.get(*key).map(Vec::as_slice))
            else {
                return false;
            };
            let offset = *new_y - y;
            (1..=265).contains(&offset.abs())
                && offset.abs_diff(prev_y - old_y) <= 8
                && new_x.abs_diff(prev_x) <= 20
        })
        .take(2)
        .count()
        == 2
}

/// Assigns each message a side and an order from the OCR line it matches. The conversation title's line marks the
/// left edge of the main area (a sidebar with the same name lies further left and is ignored): other people's
/// bubbles start next to it, the user's own are far to the right. Messages without a confident match keep the
/// model's side and stay after the message before them.
/// Use several pixels beside the first text line to avoid taking a glyph, artwork or compression edge as a bubble.
pub(super) fn own_bubble(img: &(usize, usize, Vec<u8>), app: &str, b: (i64, i64, i64)) -> bool {
    let (w, h, px) = img;
    [(-6, 5), (-6, 10), (-6, 15), (-3, 7), (-3, 13)]
        .into_iter()
        .filter(|&(dx, dy)| {
            let x = (b.0 + dx).clamp(0, 999) as usize * w / 1000;
            let y = (b.2 + dy).clamp(0, 999) as usize * h / 1000;
            let i = (y * w + x) * 3;
            let Some(p) = px.get(i..i + 3) else {
                return false;
            };
            let (r, g, blue) = (p[0] as i32, p[1] as i32, p[2] as i32);
            match app {
                "微信" | "WeChat" => g >= 95 && g - r >= 38 && g - blue >= 35,
                "QQ" => blue >= 125 && blue - r >= 45 && g - r >= 10 && blue >= g - 15,
                _ => false,
            }
        })
        .count()
        >= 3
}

pub(super) fn clean_sender(sender: &str, app: &str) -> Option<String> {
    let mut name = sender.trim().trim_end_matches([':', '：']).trim();
    if app == "QQ" {
        let badge = |raw: &str| {
            let raw = raw.trim();
            matches!(raw, "群主" | "管理员")
                || raw.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("lv"))
                    && raw[2..]
                        .trim_start_matches('.')
                        .trim()
                        .parse::<u16>()
                        .is_ok()
        };
        loop {
            let remainder = if name.starts_with(['[', '［', '【', '(', '（']) {
                name.find([']', '］', '】', ')', '）']).and_then(|end| {
                    badge(&name[name.chars().next()?.len_utf8()..end])
                        .then(|| {
                            name[end..]
                                .chars()
                                .next()
                                .map(|bracket| name[end + bracket.len_utf8()..].trim_start())
                        })
                        .flatten()
                })
            } else {
                name.split_once(char::is_whitespace)
                    .filter(|(word, _)| badge(word))
                    .map(|(_, rest)| rest.trim_start())
            };
            let Some(rest) = remainder else { break };
            name = rest;
        }
    }
    (!name.is_empty()).then(|| name.to_string())
}

pub(super) fn place_by_geometry(
    frame: Vec<ChatMessage>,
    title: &str,
    ocr: &[OcrLine],
    pane: Option<(i64, i64)>,
    own: &dyn Fn((i64, i64, i64)) -> bool,
) -> Vec<(ChatMessage, Option<i64>)> {
    if ocr.is_empty() {
        return frame
            .into_iter()
            .map(|(actor, body, sender)| {
                let sender = (actor == "other").then_some(sender).flatten();
                ((actor, body, sender), None)
            })
            .collect();
    }
    let best = |text: &str, pool: &[&(i64, i64, i64, String)]| -> Option<(i64, i64, i64)> {
        let top = pool
            .iter()
            .map(|l| similarity(&l.3, text))
            .fold(0.0, f64::max);
        if top < 0.6 {
            return None;
        }
        // Among equally good lines, the rightmost: sidebars and their previews are on the left.
        pool.iter()
            .filter(|l| similarity(&l.3, text) >= top - 0.05)
            .max_by_key(|l| l.1)
            .map(|l| (l.0, l.1, l.2))
    };
    let all: Vec<&(i64, i64, i64, String)> = ocr.iter().collect();
    let title = chat_title(title);
    // The header is the rightmost line naming the chat; a sidebar entry with the same name lies to its left.
    let left = pane.map(|(left, _)| left).or_else(|| {
        ocr.iter()
            .filter(|l| {
                !title.is_empty() && l.2 < 80 && similarity(&chat_title(&l.3), &title) >= 0.8
            })
            .map(|l| l.0)
            .max()
    });
    let pool: Vec<&(i64, i64, i64, String)> = match left {
        Some(l) => ocr.iter().filter(|o| o.0 >= l - 50).collect(),
        None => all.clone(),
    };
    let mut used = HashSet::new();
    let mut occurrences = HashSet::new();
    let placed: Vec<_> = frame
        .into_iter()
        .filter_map(|m| {
            if m.1 == "[图片]" {
                return Some((m, None));
            }
            let message_pool: Vec<_> = pool
                .iter()
                .copied()
                .filter(|l| {
                    pane.is_none_or(|(left, bottom)| in_chat_pane(l, left, bottom))
                        && !used.contains(&(l.0, l.1, l.2))
                })
                .collect();
            let key = bubble_text(&m.1);
            let media = m.1.starts_with('[') && m.1.ends_with(']');
            let repeated =
                pane.is_some() && !media && !key.is_empty() && !occurrences.insert(key.clone());
            let candidates: Vec<_> = message_pool
                .into_iter()
                .filter(|line| {
                    if !repeated {
                        return true;
                    }
                    let ocr_key = bubble_text(&line.3);
                    ocr_key == key
                        || (ocr_key.chars().count().abs_diff(key.chars().count()) <= 1
                            && similarity(&ocr_key, &key) >= 0.85)
                })
                .collect();
            if let Some(b) = best(&m.1, &candidates) {
                if b.2 >= pane.map(|(_, bottom)| bottom).unwrap_or(INPUT_BAND_TOP) {
                    return None;
                }
                used.insert(b);
                // The model's text is kept: OCR places a bubble but is no better at characters (Apple Vision drops 「的」
                // from Chinese lines consistently, whatever the scale or language settings).
                return Some((m, Some(b)));
            }
            // A second reading needs its own bubble. A line confined to another pane is also not evidence.
            if pane.is_some() && (repeated || all.iter().any(|l| similarity(&l.3, &m.1) >= 0.9)) {
                return None;
            }
            // A long bubble wraps over several OCR lines, so no single line matches; its text must still be in the pane.
            // Text that is nowhere in the pane was misread or made up (a group name read as a message, say).
            if let (Some((left, bottom)), false) = (pane, media) {
                let in_pane: Vec<&str> = ocr
                    .iter()
                    .filter(|o| in_chat_pane(o, left, bottom))
                    .map(|o| o.3.as_str())
                    .collect();
                if coverage(&m.1, &in_pane) < 0.5 {
                    return None;
                }
            }
            Some((m, None))
        })
        .collect();
    let hits: Vec<(i64, i64, i64)> = placed.iter().filter_map(|(_, b)| *b).collect();
    let side = |b: (i64, i64, i64)| -> Option<&'static str> {
        match left {
            Some(l) => Some(if b.0 < l + 100 { "other" } else { "self" }),
            None if hits.len() >= 2 => {
                let lo = hits.iter().map(|h| h.0).min()?;
                let hi = hits.iter().map(|h| h.1).max()?;
                // Left-aligned lines are other people's; only lines clearly off the left edge and reaching the
                // right one are the user's (when every message is on one side, they all start at the left edge).
                Some(if b.0 <= lo + 30 {
                    "other"
                } else if b.1 >= hi - 30 && b.0 > lo + 100 {
                    "self"
                } else {
                    "other"
                })
            }
            None => None,
        }
    };
    let mut keyed = vec![];
    let mut last = -1.0;
    for (i, ((actor, body, sender), b)) in placed.into_iter().enumerate() {
        // Colour first (a green bubble is the user's), then the side of the pane, then the model's guess.
        let actor = match b {
            Some(b) if own(b) => "self".to_string(),
            _ => b.and_then(side).map(String::from).unwrap_or(actor),
        };
        let sender = if actor == "other" { sender } else { None };
        let y = b.map(|b| b.2 as f64).unwrap_or(last + 0.5);
        last = y;
        keyed.push((y, i, ((actor, body, sender), b.map(|b| b.2))));
    }
    // Keep a picture or another unmatched bubble in the order reported by the model.
    if hits.len() == keyed.len() {
        keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    }
    keyed.into_iter().map(|k| k.2).collect()
}

/// Share of a message's character pairs found in the given OCR lines.
pub(super) fn coverage(text: &str, lines: &[&str]) -> f64 {
    let pairs = |s: &str| {
        let v: Vec<char> = s
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        v.windows(2).map(|w| (w[0], w[1])).collect::<HashSet<_>>()
    };
    let want = pairs(text);
    if want.is_empty() {
        return 1.0;
    }
    let have: HashSet<_> = lines.iter().flat_map(|l| pairs(l)).collect();
    want.iter().filter(|p| have.contains(p)).count() as f64 / want.len() as f64
}
