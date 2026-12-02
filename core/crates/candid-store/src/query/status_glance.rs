//! What the menu bar and the floating ball say at a glance: how far organizing has got today, the one next thing
//! (a meeting starting within 30 minutes or begun in the last 10, else the latest person waiting on you), and the latest block's name and main line.
//! Everything is already readable text; the App only formats times. See docs/specs/memory-runtime.md#status-glance.
use super::context_delivery::CalendarOccurrence;
use crate::{Result, TimelineError, TimelineStore};
use serde_json::{json, Value};

/// A meeting starting within this window is the next thing...
const MEETING_HORIZON: i64 = 30 * 60_000;
/// ...and one that started this recently and is still on stays so (the floating ball names it when the call starts).
const MEETING_STARTED: i64 = 10 * 60_000;
/// A window name in the fallback title is cut so the line fits.
const LINE_CHARS: usize = 80;

impl TimelineStore {
    pub(crate) fn delivery_status_glance(&self, client: &str, calendar: &[CalendarOccurrence]) -> Result<Value> {
        let now = self.clock.now_ms();
        let day = self.clock.zone.local(now).date();
        let start = self.clock.zone.day_start(day);
        let end = day.succ_opt().map_or(start + 86_400_000, |next| self.clock.zone.day_start(next));
        let Some((ctx, false)) = self.load_client(client)? else {
            return Err(TimelineError::Denied("out_of_scope".into()));
        };
        let blocks = self.recent_blocks(&ctx, start, end, 12)?;
        let main_of = |reading: &Option<Value>| {
            reading.as_ref().and_then(|r| r["main"]["statement"].as_str()).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string)
        };
        let organized_until = blocks.iter().filter(|(_, _, r)| main_of(r).is_some()).map(|(_, e, _)| (*e).min(now)).max();

        let latest = match blocks.first() {
            Some((s, e, reading)) => {
                let (title, apps) = if ctx.scope.text {
                    let f = self.event_filter(&ctx, None, None, None, None, Some(*s), Some(*e), None);
                    let spans = self.focus_spans(&f, Some(*s), *e)?;
                    let titles = self.window_titles(&ctx, *s, *e)?;
                    let label = super::today_glance::block_label(&spans, &titles, *s, *e).map(|(t, _)| t);
                    (label, super::today_glance::top_apps(&spans, *s, *e, 3))
                } else {
                    (None, Vec::new())
                };
                let named = reading.as_ref().and_then(|r| r["title"].as_str()).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
                let title = named.or(title).map(|t| t.chars().take(LINE_CHARS).collect::<String>());
                let main = main_of(reading);
                (title.is_some() || main.is_some()).then(|| json!({"start": s, "end": e, "title": title, "main": main, "apps": apps}))
            }
            None => None,
        };

        let meeting = self
            .delivery_schedule(client, calendar, now - MEETING_STARTED, now + MEETING_HORIZON)?
            .into_iter()
            .find(|v| {
                v["start"].as_i64().is_some_and(|ms| (now - MEETING_STARTED..=now + MEETING_HORIZON).contains(&ms))
                    && v["end"].as_i64().is_some_and(|ms| ms > now)
            })
            .map(|v| {
                let people = calendar
                    .iter()
                    .find(|c| Some(c.start) == v["start"].as_i64() && v["title"].as_str() == Some(c.title.as_str()))
                    .map(|c| c.attendees.iter().take(3).cloned().collect::<Vec<_>>())
                    .unwrap_or_default();
                json!({"kind": "meeting", "title": v["title"], "start": v["start"], "people": people})
            });
        let next = match meeting {
            Some(m) => Some(m),
            None => self
                .delivery_loops(client, Some("self"))?
                .into_iter()
                .filter(|v| v["counterpart"].as_str().is_some_and(|n| !n.trim().is_empty()) && v["what"].is_string())
                .max_by_key(|v| v["since"].as_i64().unwrap_or_default())
                .map(|v| json!({"kind": "reply", "who": v["counterpart"], "title": v["what"], "since": v["since"], "id": v["id"]})),
        };
        Ok(json!({"organized_until": organized_until, "next": next, "latest": latest}))
    }
}
