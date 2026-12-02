//! Every activity's screenshots for a stretch of time in one read (docs/specs/local-channel.md#local-channel): the
//! screenshot track under 「今天」 draws a film cell per activity and needs each activity's screenshot list. Reading
//! them one activity at a time costs a grouped read with all observation text each; this groups the stretch once,
//! the same way `app_activities` does (so the anchors match the day list), and returns the screenshot records
//! without their text.

use super::*;

/// At most two days per read (a day plus the stretch before it that an activity may have started in).
const MAX_SPAN_MS: i64 = 2 * 86_400_000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AppDayShotsRequest {
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AppDayShotsResponse {
    /// Activity anchor record ID (as `app_activities` returns it) → its screenshots, oldest first, without text.
    /// Activities without screenshots are absent.
    pub activities: HashMap<String, Vec<AppRecord>>,
}

impl TimelineStore {
    pub fn app_day_shots(&self, req: &AppDayShotsRequest, client_id: &str) -> Result<AppDayShotsResponse> {
        self.audited("app_day_shots", client_id, req, |r: &AppDayShotsResponse| Some(r.activities.len() as i64), |ctx| {
            self.require_internal(client_id)?;
            if req.end_ms <= req.start_ms || req.end_ms - req.start_ms > MAX_SPAN_MS {
                return Err(TimelineError::InvalidInput("app_day_shots 参数".into()).into());
            }
            let sources = self.desktop_sources()?;
            let rows = self.load_rows(&sources, "AND e.start_ms>=? AND e.start_ms<?", vec![int(req.start_ms - LEAD_MS), int(req.end_ms)])?;
            let groups = group_rows(&rows);
            let chosen: Vec<&Group> = groups
                .iter()
                .filter(|g| {
                    let Some(&first) = g.observations.first() else { return false };
                    rows[first].ts < req.end_ms && group_end(&rows, g) >= req.start_ms
                })
                .filter(|g| g.attachments.iter().any(|&i| rows[i].kind == "screenshot"))
                .collect();
            let wanted: Vec<usize> =
                chosen.iter().flat_map(|g| g.attachments.iter().copied().filter(|&i| rows[i].kind == "screenshot")).collect();
            let records = self.records(&rows, &wanted, ctx)?;
            let mut activities = HashMap::new();
            for g in chosen {
                let mut shots: Vec<usize> = g.attachments.iter().copied().filter(|&i| rows[i].kind == "screenshot").collect();
                shots.sort_by(|&a, &b| order(&rows, a, b));
                let list: Vec<AppRecord> = shots
                    .iter()
                    .filter_map(|i| records.get(i).cloned())
                    .map(|mut r| {
                        // The film cells need the image and its place, not what was read on screen.
                        r.context = None;
                        r
                    })
                    .collect();
                if !list.is_empty() {
                    activities.insert(rows[g.observations[0]].key.clone(), list);
                }
            }
            Ok(AppDayShotsResponse { activities })
        })
    }
}
