use super::{has_prefix, invalid, Assertion, EntryDraft, ObjectKey};
use crate::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryStatus {
    Preliminary,
    Stable,
    Stale,
    Edited,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct EntryVersion<R> {
    #[serde(flatten)]
    pub entry: EntryDraft<R>,
    pub status: EntryStatus,
    pub version: i64,
    pub updated_at: i64,
}

impl<R> EntryVersion<R> {
    /// Render after core validation and version assignment. Full revision and selector data
    /// remain in the manifest's structured provenance. Markdown keeps human-readable IDs.
    pub fn markdown<'a>(&'a self, ref_id: impl Fn(&'a R) -> &'a str) -> Result<String> {
        let entry = &self.entry;
        ObjectKey::Entry(entry.id.clone()).validate()?;
        entry.validate()?;
        if self.version <= 0 {
            return Err(invalid("entry version must be positive"));
        }
        let mut out = format!(
            "---\nid: {}\nquestion: {}\nstatus: {}\naudience: {}\nversion: {}\nupdated_at: {}\n---\n\n",
            serde_json::to_string(&entry.id)?,
            serde_json::to_string(&entry.question)?,
            serde_json::to_string(&self.status)?,
            serde_json::to_string(&entry.audience)?,
            self.version,
            self.updated_at,
        );
        out.push_str(&sentence_markdown(&entry.line, &ref_id)?);
        out.push_str("\n\n");
        for (index, sentence) in entry.paragraph.iter().enumerate() {
            if index > 0 {
                out.push(' ');
            }
            out.push_str(&sentence_markdown(sentence, &ref_id)?);
        }
        out.push('\n');
        Ok(out)
    }
}

fn sentence_markdown<'a, R>(
    value: &'a Assertion<R>,
    ref_id: &impl Fn(&'a R) -> &'a str,
) -> Result<String> {
    let statement = value.statement.trim();
    let mut ids = BTreeSet::new();
    for reference in &value.refs {
        let id = ref_id(reference);
        if id.is_empty()
            || id
                .chars()
                .any(|ch| ch.is_whitespace() || matches!(ch, ',' | '[' | ']'))
        {
            return Err(invalid("invalid reference id in Markdown"));
        }
        ids.insert(id);
    }
    if statement.contains(['\r', '\n']) || statement.contains("[ref:") {
        return Err(invalid("Markdown assertions must occupy one sentence slot"));
    }
    let ids: Vec<_> = ids.into_iter().collect();
    Ok(format!("{statement} [ref: {}]", ids.join(", ")))
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ChangeNote {
    pub id: String,
    pub at: i64,
    pub changed: BTreeSet<ObjectKey>,
    pub statement: String,
    pub run_id: String,
    pub undoable: bool,
}

impl ChangeNote {
    /// The caller derives `changed` and `undoable` from the actual revision plan.
    pub fn markdown(&self) -> Result<String> {
        if !has_prefix(&self.id, "change:")
            || self.run_id.trim().is_empty()
            || self.changed.is_empty()
            || self.statement.trim().is_empty()
            || self.statement.trim().contains(['\r', '\n'])
        {
            return Err(invalid("invalid change note"));
        }
        for key in &self.changed {
            key.validate()?;
        }
        Ok(format!(
            "---\nid: {}\nat: {}\nchanged: {}\nrun_id: {}\nundoable: {}\n---\n\n{}\n",
            serde_json::to_string(&self.id)?,
            self.at,
            serde_json::to_string(&self.changed)?,
            serde_json::to_string(&self.run_id)?,
            self.undoable,
            self.statement.trim(),
        ))
    }
}
