//! Align a visible sequence with the stored conversation and timestamp newly observed bubbles.

use super::{same_message, ChatMessage, OcrLine};
use crate::db::{int, text, RowExt};
use crate::{Result, TimelineStore, Zone};
use chrono::{Datelike, NaiveDate, NaiveTime};
use unicode_normalization::UnicodeNormalization;

pub(super) const NEAR_MS: i64 = 2 * 60_000;
const HISTORY: i64 = 60;

pub(super) struct VisibleMessage {
    pub message: ChatMessage,
    pub marked_at: Option<i64>,
    pub top: Option<i64>,
}

pub(super) struct StoredMessage {
    pub id: String,
    pub at: i64,
    seq: i64,
    capture: Option<i64>,
    pub message: ChatMessage,
}

impl StoredMessage {
    pub(super) fn near(&self, visible_time: i64, capture: i64) -> bool {
        self.at.abs_diff(visible_time) <= NEAR_MS as u64
            || self
                .capture
                .is_some_and(|at| at.abs_diff(capture) <= NEAR_MS as u64)
    }
}

/// Aligns in screen order. Repeated short replies count as separate occurrences unless they match near the
/// observation time or are adjacent to another matching bubble. Long matches can anchor older scrollbacks.
pub(super) fn align(
    known: &[StoredMessage],
    frame: &[VisibleMessage],
    at: i64,
) -> (usize, Vec<Option<usize>>) {
    let mut scores = vec![vec![0; known.len() + 1]; frame.len() + 1];
    let matches = |i: usize, j: usize| {
        let visible = &frame[i];
        let prior = &known[j];
        let expected = visible.marked_at.unwrap_or(at);
        let near = prior.near(expected, at);
        let long = visible
            .message
            .1
            .chars()
            .filter(|c| c.is_alphanumeric())
            .count()
            >= 12;
        let neighbor = i
            .checked_sub(1)
            .zip(j.checked_sub(1))
            .is_some_and(|(i, j)| same_message(&known[j].message, &frame[i].message))
            || frame
                .get(i + 1)
                .zip(known.get(j + 1))
                .is_some_and(|(v, k)| same_message(&k.message, &v.message));
        if (long || near || neighbor) && same_message(&prior.message, &visible.message) {
            (if long { 6 } else { 3 }) + usize::from(near)
        } else {
            0
        }
    };
    for i in 0..frame.len() {
        for j in 0..known.len() {
            scores[i + 1][j + 1] = (scores[i][j] + matches(i, j))
                .max(scores[i][j + 1])
                .max(scores[i + 1][j]);
        }
    }
    let mut alignment = vec![None; frame.len()];
    let (mut i, mut j) = (frame.len(), known.len());
    let score = scores[i][j];
    while i > 0 && j > 0 && scores[i][j] > 0 {
        let strength = matches(i - 1, j - 1);
        if strength > 0 && scores[i][j] == scores[i - 1][j - 1] + strength {
            alignment[i - 1] = Some(j - 1);
            i -= 1;
            j -= 1;
        } else if scores[i][j] == scores[i][j - 1] {
            j -= 1;
        } else {
            i -= 1;
        }
    }
    (score, alignment)
}

/// A frame can span several time separators. Include the nearby capture window and each marked window, then
/// align against their union in timeline order.
pub(super) fn merge_history(known: &mut Vec<StoredMessage>, extra: Vec<StoredMessage>) {
    known.extend(extra);
    known.sort_by_key(|m| (m.at, m.seq));
    known.dedup_by_key(|m| m.seq);
}

impl TimelineStore {
    pub(super) fn chat_history(&self, id: &str, at: i64) -> Result<Vec<StoredMessage>> {
        let rows = "SELECT message_id,sent_ms,seq,actor,text,sender,
            (SELECT MIN(e.start_ms) FROM message_sources s JOIN events e USING(event_id) WHERE s.message_id=m.message_id)
            FROM messages m WHERE conversation_id=?";
        self.db.query(
            &format!(
                "SELECT * FROM ({rows} AND sent_ms<=? ORDER BY sent_ms DESC,seq DESC LIMIT ?)
                     UNION ALL SELECT * FROM ({rows} AND sent_ms>? ORDER BY sent_ms,seq LIMIT ?)
                     ORDER BY sent_ms,seq"
            ),
            &[
                text(id),
                int(at),
                int(HISTORY),
                text(id),
                int(at),
                int(HISTORY),
            ],
            |r| StoredMessage {
                id: r.text(0),
                at: r.int(1),
                seq: r.int(2),
                capture: r.opt_int(6),
                message: (r.text(3), r.text(4), r.opt_text(5)),
            },
        )
    }

    /// If the screen scrolled well outside the nearby history, find a plausible older window with a verbatim
    /// long bubble. Do one indexed trigram lookup rather than loading the conversation into memory.
    pub(super) fn chat_history_anchor(
        &self,
        id: &str,
        frame: &[VisibleMessage],
        at: i64,
    ) -> Result<Option<i64>> {
        let Some(body) = frame
            .iter()
            .map(|m| &m.message.1)
            .filter(|t| t.chars().filter(|c| c.is_alphanumeric()).count() >= 12)
            .max_by_key(|t| t.len())
        else {
            return Ok(None);
        };
        let phrase = format!("\"{}\"", body.replace('"', "\"\""));
        self.db.first(
            "SELECT m.sent_ms FROM messages_fts f JOIN messages m ON m.seq=f.rowid
             WHERE messages_fts MATCH ? AND m.conversation_id=? AND m.text=?
             ORDER BY abs(m.sent_ms-?),m.seq DESC LIMIT 1",
            &[text(phrase), text(id), text(body), int(at)],
            |r| r.int(0),
        )
    }

    pub(super) fn chat_source(&self, message: &str) -> Result<Option<String>> {
        self.db.first(
            "SELECT e.event_id FROM message_sources s JOIN events e USING(event_id)
             WHERE s.message_id=? AND e.kind='screen.shot' ORDER BY e.start_ms,e.ingest_seq LIMIT 1",
            &[text(message)], |r| r.text(0),
        )
    }

    pub(super) fn observe_earlier_chat_message(
        &self,
        previous: &StoredMessage,
        shot: &str,
        capture: i64,
        at: i64,
    ) -> Result<i64> {
        if at >= previous.at {
            return Ok(previous.at);
        }
        let first = self.db.first(
            "SELECT MIN(e.start_ms) FROM message_sources s JOIN events e USING(event_id) WHERE s.message_id=?",
            &[text(&previous.id)], |r| r.get::<_, Option<i64>>(0).unwrap_or(None),
        )?.flatten();
        if first.is_some_and(|t| capture < t && (t..t + 1000).contains(&previous.at)) {
            self.db.execute(
                "UPDATE messages SET sent_ms=? WHERE message_id=?",
                &[int(at), text(&previous.id)],
            )?;
            self.db.execute(
                "UPDATE conversations SET started_ms=MIN(started_ms,?) WHERE conversation_id=(SELECT conversation_id FROM messages WHERE message_id=?)",
                &[int(at), text(&previous.id)],
            )?;
            self.db.execute(
                "INSERT OR IGNORE INTO message_sources(message_id,event_id) VALUES(?,?)",
                &[text(&previous.id), text(shot)],
            )?;
            return Ok(at);
        }
        Ok(previous.at)
    }
}

/// Timestamp the screen shows above a run of bubbles. Unsupported or ambiguous formats use the capture time.
pub(super) fn time_marker(body: &str, zone: &Zone, capture: i64) -> Option<i64> {
    let folded: String = body.nfkc().collect();
    let (prefix, hour_minute) = folded
        .trim()
        .rsplit_once(' ')
        .unwrap_or(("", folded.trim()));
    let time = ["%H:%M", "%I:%M%p"]
        .iter()
        .find_map(|f| NaiveTime::parse_from_str(hour_minute, f).ok())?;
    let today = zone.local(capture).date();
    let date = match prefix.trim().to_ascii_lowercase().as_str() {
        "" | "今天" | "today" => today,
        "昨天" | "yesterday" => today.pred_opt()?,
        s => ["%Y-%m-%d", "%Y/%m/%d", "%Y年%m月%d日"]
            .iter()
            .find_map(|f| NaiveDate::parse_from_str(s, f).ok())
            .or_else(|| {
                NaiveDate::parse_from_str(&format!("{}年{s}", today.year()), "%Y年%m月%d日").ok()
            })?,
    };
    let at = zone.instant(date.and_time(time));
    (at <= capture).then_some(at)
}

pub(super) fn centered_line(line: &OcrLine, pane: Option<(i64, i64)>) -> bool {
    let Some((left, bottom)) = pane else {
        return false;
    };
    let mid = (line.0 + line.1) / 2;
    // QQ may show a member list at the right. Accept either center while requiring a narrow label.
    (80..bottom).contains(&line.2)
        && line.1 - line.0 <= 220
        && ((mid - (left + 1000) / 2).abs() <= 55 || (mid - (left + 835) / 2).abs() <= 40)
}

pub(super) fn system_line(body: &str) -> bool {
    let body = body.trim().trim_matches(['-', '—', ' ', '。']);
    matches!(
        body,
        "以下为新消息"
            | "以下是新消息"
            | "以下为历史消息"
            | "以上为历史消息"
            | "查看更多消息"
            | "加载更多"
            | "你撤回了一条消息"
            | "您撤回了一条消息"
            | "New Messages"
            | "Unread Messages"
            | "You recalled a message"
    ) || (body.starts_with(['"', '“', '「'])
        && ["撤回了一条消息", "加入群聊", "退出了群聊"]
            .iter()
            .any(|s| body.ends_with(s)))
}
