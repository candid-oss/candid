//! What the Today page can say without a model: how long apps were in front and which ones, a readable name for
//! each block that organizing has not named yet, and how many prompts and mails the day had. Built from raw focus
//! switches and window titles, which exist as soon as they are recorded (no background step to wait for), read
//! through the caller's scope like `overview`. See docs/specs/memory-runtime.md#today-glance.
use super::core::{ClientContext, EventFilter};
use crate::{
    db::{int, text, RowExt},
    Result, TimelineStore,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Time one app was in front.
pub(crate) struct FocusSpan {
    pub bundle: String,
    pub app: String,
    pub start: i64,
    pub end: i64,
}

/// A window name longer than this is cut; the page shows one line.
const TITLE_CHARS: usize = 48;

impl TimelineStore {
    /// Front-app spans inside `[ws, we)` under filter `f`. `app.focus` rows only mark switches, so a span without an
    /// explicit end runs until the last observation the same source recorded before the next switch, plus a
    /// one-minute tail.
    pub(crate) fn focus_spans(&self, f: &EventFilter, ws: Option<i64>, we: i64) -> Result<Vec<FocusSpan>> {
        let mut g = EventFilter { clauses: f.clauses.clone(), params: f.params.clone() };
        g.add("e.kind='app.focus' AND e.start_ms IS NOT NULL", vec![]);
        let rows = self.db.query(
            &format!(
                "SELECT e.source_id,COALESCE(e.app_bundle_id,'?'),COALESCE(e.app_name,e.app_bundle_id,'?'),e.start_ms,e.end_ms FROM events e WHERE {} ORDER BY e.source_id,e.start_ms",
                g.sql()
            ),
            &g.params,
            |r| (r.text(0), r.text(1), r.text(2), r.int(3), r.opt_int(4)),
        )?;
        let mut spans = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            let next = rows.get(i + 1).filter(|n| n.0 == r.0).map(|n| n.3);
            let end = match r.4 {
                Some(explicit) => explicit,
                None => {
                    let last = self.db.scalar(
                        "SELECT COALESCE(MAX(start_ms),0) FROM events WHERE source_id=? AND kind IN ('app.focus','window.focus','screen.text','screen.shot') AND start_ms>=? AND start_ms<?",
                        &[text(&r.0), int(r.3), int(next.unwrap_or(i64::MAX))],
                    )?;
                    let mut end = last.max(r.3) + 60_000;
                    if let Some(n) = next {
                        end = end.min(n);
                    }
                    end
                }
            };
            let span = FocusSpan { bundle: r.1.clone(), app: r.2.clone(), start: r.3.max(ws.unwrap_or(r.3)), end: end.min(we) };
            if span.end > span.start {
                spans.push(span);
            }
        }
        Ok(spans)
    }

    /// The day at a glance for `ctx`: `{screen_seconds, apps:[{name,seconds}], prompts, mails}`, plus the spans so
    /// blocks can be named from the same reading.
    pub(crate) fn today_glance(&self, ctx: &ClientContext, start: i64, end: i64) -> Result<(Value, Vec<FocusSpan>)> {
        let f = self.event_filter(ctx, None, None, None, None, Some(start), Some(end), None);
        let spans = self.focus_spans(&f, Some(start), end)?;
        let apps = app_seconds(spans.iter(), start, end);
        let (prompts, mails) = self.day_message_counts(start, end)?;
        let glance = json!({
            "screen_seconds": apps.iter().map(|(_, s)| s).sum::<i64>(),
            "apps": apps.iter().take(5).map(|(name, seconds)| json!({"name": name, "seconds": seconds})).collect::<Vec<_>>(),
            "prompts": prompts,
            "mails": mails,
        });
        Ok((glance, spans))
    }

    /// Window titles seen in `[start, end)` under the caller's scope, read once for the day: (app, title, at).
    pub(crate) fn window_titles(&self, ctx: &ClientContext, start: i64, end: i64) -> Result<Vec<WindowTitle>> {
        let mut f = self.event_filter(ctx, None, None, None, None, Some(start), Some(end), None);
        f.add("e.kind IN ('window.focus','screen.text') AND e.title IS NOT NULL AND TRIM(e.title)<>''", vec![]);
        self.db.query(
            &format!("SELECT COALESCE(e.app_name,e.app_bundle_id,''),COALESCE(e.app_bundle_id,''),TRIM(e.title),e.start_ms FROM events e WHERE {}", f.sql()),
            &f.params,
            |r| WindowTitle { app: r.text(0), bundle: r.text(1), title: r.text(2), at: r.int(3) },
        )
    }
    /// Prompts written to AI tools and mails received in `[start, end)`.
    pub(crate) fn day_message_counts(&self, start: i64, end: i64) -> Result<(i64, i64)> {
        let rows = self.db.query(
            "SELECT c.kind, COUNT(*) FROM messages m JOIN conversations c ON c.conversation_id=m.conversation_id
             WHERE m.sent_ms>=? AND m.sent_ms<? AND ((c.kind='agent' AND m.actor='self') OR (c.kind='mail' AND m.actor<>'self'))
             GROUP BY c.kind",
            &[int(start), int(end)],
            |r| (r.text(0), r.int(1)),
        )?;
        let count = |kind: &str| rows.iter().find(|(k, _)| k == kind).map_or(0, |(_, n)| *n);
        Ok((count("agent"), count("mail")))
    }
}

pub(crate) struct WindowTitle {
    pub app: String,
    pub bundle: String,
    pub title: String,
    pub at: i64,
}

/// A name for `[start, end)` from its top app and the window title seen most in that app (「Ghostty ·
/// release-recovery」), and its top three apps. None when no app was in front.
pub(crate) fn block_label(spans: &[FocusSpan], titles: &[WindowTitle], start: i64, end: i64) -> Option<(String, Vec<Value>)> {
    let apps = app_seconds(spans.iter(), start, end);
    let (top, _) = apps.first()?;
    let bundle = spans.iter().find(|s| &s.app == top).map(|s| s.bundle.as_str()).unwrap_or("");
    let mut counts: BTreeMap<&str, (usize, i64)> = BTreeMap::new();
    for t in titles.iter().filter(|t| t.at >= start && t.at < end && (t.app == *top || (!bundle.is_empty() && t.bundle == bundle))) {
        let entry = counts.entry(&t.title).or_insert((0, t.at));
        entry.0 += 1;
        entry.1 = entry.1.min(t.at);
    }
    let window = counts.into_iter().filter(|(w, _)| w != top).max_by(|a, b| a.1 .0.cmp(&b.1 .0).then(b.1 .1.cmp(&a.1 .1))).map(|(w, _)| w);
    let title = match window {
        Some(w) => format!("{top} · {}", w.chars().take(TITLE_CHARS).collect::<String>()),
        None => top.clone(),
    };
    let apps = apps.iter().take(3).map(|(name, seconds)| json!({"name": name, "seconds": seconds})).collect();
    Some((title, apps))
}

/// The `n` apps longest in front inside `[start, end)`: `{name, bundle}` (the bundle lets the App draw the icon).
pub(crate) fn top_apps(spans: &[FocusSpan], start: i64, end: i64, n: usize) -> Vec<Value> {
    app_seconds(spans.iter(), start, end)
        .into_iter()
        .take(n)
        .map(|(name, _)| {
            let bundle = spans.iter().find(|s| s.app == name).map(|s| s.bundle.clone()).filter(|b| b != "?");
            json!({"name": name, "bundle": bundle})
        })
        .collect()
}

/// Seconds per app inside `[start, end)`, longest first.
fn app_seconds<'a>(spans: impl Iterator<Item = &'a FocusSpan>, start: i64, end: i64) -> Vec<(String, i64)> {
    let mut seconds: BTreeMap<&str, i64> = BTreeMap::new();
    for span in spans {
        let (s, e) = (span.start.max(start), span.end.min(end));
        if e > s {
            *seconds.entry(&span.app).or_default() += (e - s) / 1000;
        }
    }
    let mut apps: Vec<(String, i64)> = seconds.into_iter().filter(|(_, s)| *s > 0).map(|(a, s)| (a.to_string(), s)).collect();
    apps.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    apps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(app: &str, start: i64, end: i64) -> FocusSpan {
        FocusSpan { bundle: format!("bundle.{app}"), app: app.into(), start, end }
    }

    #[test]
    fn a_block_is_named_after_its_top_app_and_most_seen_window() {
        let spans = vec![span("Ghostty", 0, 600_000), span("Chrome", 600_000, 700_000)];
        let t = |app: &str, title: &str, at: i64| WindowTitle { app: app.into(), bundle: format!("bundle.{app}"), title: title.into(), at };
        let titles = vec![t("Ghostty", "SYNTHETIC build", 10), t("Ghostty", "SYNTHETIC build", 20), t("Ghostty", "SYNTHETIC other", 30), t("Chrome", "SYNTHETIC docs", 40)];
        let (title, apps) = block_label(&spans, &titles, 0, 700_000).unwrap();
        assert_eq!(title, "Ghostty · SYNTHETIC build");
        assert_eq!(apps.len(), 2);
        assert_eq!(block_label(&spans, &[], 0, 700_000).unwrap().0, "Ghostty");
        let long = vec![t("Ghostty", &"x".repeat(200), 10)];
        assert_eq!(block_label(&spans, &long, 0, 700_000).unwrap().0.chars().count(), "Ghostty · ".chars().count() + TITLE_CHARS);
        assert!(block_label(&spans, &titles, 800_000, 900_000).is_none());
    }

    #[test]
    fn app_time_is_clipped_to_the_range_and_sorted() {
        let spans = vec![span("Ghostty", 0, 600_000), span("Chrome", 600_000, 900_000), span("Ghostty", 900_000, 1_500_000)];
        assert_eq!(app_seconds(spans.iter(), 0, 1_800_000), vec![("Ghostty".into(), 1200), ("Chrome".into(), 300)]);
        assert_eq!(app_seconds(spans.iter(), 500_000, 700_000), vec![("Chrome".into(), 100), ("Ghostty".into(), 100)]);
        assert!(app_seconds(spans.iter(), 2_000_000, 3_000_000).is_empty());
    }
}
