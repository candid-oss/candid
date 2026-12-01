//! Runs the store's retention job without holding the store lock while decoding or encoding screenshots.
use crate::router::{lock, SharedStore};
use serde_json::{json, Value};

pub(crate) fn run(store: &SharedStore) -> Result<Value, String> {
    let candidates = lock(store).retention_candidates().map_err(|e| e.code())?;
    let mut reduced = 0;
    let mut deferred = 0;
    for original in candidates {
        let result = original
            .preview()
            .and_then(|preview| lock(store).retain_screenshot_preview(&original, &preview));
        match result {
            Ok(swapped) => reduced += u64::from(swapped),
            Err(_) => {
                lock(store)
                    .defer_retention_image(&original)
                    .map_err(|e| e.code())?;
                deferred += 1;
            }
        }
    }
    let mut counts = lock(store).retain_aged_rows().map_err(|e| e.code())?;
    counts["screenshots"] = json!(reduced);
    counts["deferred"] = json!(deferred);
    Ok(counts)
}
