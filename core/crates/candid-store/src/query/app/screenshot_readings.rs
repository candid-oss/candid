use crate::db::{text, RowExt};
use crate::query::core::ClientContext;
use crate::{Result, TimelineStore};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppScreenshotReading {
    pub id: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub text: String,
}

impl TimelineStore {
    pub(super) fn app_screenshot_readings(&self, ctx: &ClientContext, event: &str) -> Result<Vec<AppScreenshotReading>> {
        if !ctx.scope.text {
            return Ok(Vec::new());
        }
        let (messages, message_params) = reading_visibility(self, ctx, "m", "message_sources", "message_id");
        let (excerpts, excerpt_params) = reading_visibility(self, ctx, "x", "excerpt_sources", "excerpt_id");
        let mut params = vec![text(event)];
        params.extend(message_params);
        params.push(text(event));
        params.extend(excerpt_params);
        // Start from the reverse indexes. Equal hashes or a shared observation do not make two shots equivalent.
        self.db.query(
            &format!(
                "SELECT m.message_id AS id,'message' AS kind,substr(m.sender,1,160) AS speaker,
                        NULL AS title,substr(m.text,1,2048) AS body,m.sent_ms AS at
                 FROM message_sources s JOIN messages m USING(message_id)
                 WHERE s.event_id=? AND {messages}
                 UNION ALL
                 SELECT x.excerpt_id,'excerpt',NULL,substr(x.title,1,160),substr(x.text,1,2048),x.start_ms
                 FROM excerpt_sources s JOIN excerpts x USING(excerpt_id)
                 WHERE s.event_id=? AND {excerpts}
                 ORDER BY at,kind,id LIMIT 64"
            ),
            &params,
            |r| AppScreenshotReading {
                id: r.text(0), kind: r.text(1), speaker: r.opt_text(2), title: r.opt_text(3), text: r.text(4),
            },
        )
    }
}

fn reading_visibility(store: &TimelineStore, ctx: &ClientContext, alias: &str, table: &str, key: &str) -> (String, Vec<crate::db::P>) {
    let (visible, params) = store.curated_visible_pub(ctx, alias, table, key);
    // A tightened storage filter can apply while the older curated rows are still in the index.
    let visible = format!(
        "{visible} AND NOT EXISTS (
             SELECT 1 FROM {table} l JOIN events e USING(event_id) JOIN sources p USING(source_id)
             WHERE l.{key}={alias}.{key} AND (
                 e.sensitivity='protected'
                 OR (p.kind<>'agent.transcript' AND COALESCE(json_extract(p.policy_json,'$.store_text'),0)<>1)
                 OR EXISTS (SELECT 1 FROM json_each(p.policy_json,'$.exclude.apps') x WHERE x.value=e.app_bundle_id)
                 OR EXISTS (SELECT 1 FROM json_each(p.policy_json,'$.exclude.threads') x WHERE x.value=e.thread_id)
                 OR EXISTS (SELECT 1 FROM json_each(p.policy_json,'$.exclude.patterns'))
             )
         )"
    );
    (visible, params)
}
