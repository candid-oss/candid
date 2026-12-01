//! Transactional, local question offers and user answers. The delivery rule supplies a
//! current candidate from durable facts; no timer or model generates questions here.

use super::{decode, denied, invalid, records::object_key, MemoryRecord};
use crate::{
    context_blocks::EvidenceRef,
    context_tools::ContextAnswer,
    memory_rules::{Audience, NoteKind, ObjectKey, ObservationStatus},
    sha256_hex, Result, TimelineStore,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const LAST_OFFER: &str = "context.question.last_offer/1";

/// The producer must use the same identity for successive revisions of one unresolved
/// occurrence. When that condition no longer holds, the live rule returns no candidate.
#[derive(Debug, Serialize)]
pub struct ContextQuestion {
    pub id: String,
    pub version: i64,
    pub text: String,
    pub expires_at: i64,
    pub audience: Audience,
    pub basis: Vec<ContextQuestionBasis>,
    pub options: Vec<ContextQuestionChoice>,
}

#[derive(Debug, Serialize)]
pub struct ContextQuestionBasis {
    pub object: ObjectKey,
    pub revision: i64,
}

#[derive(Debug, Serialize)]
pub struct ContextQuestionChoice {
    pub id: String,
    pub label: String,
    pub effect: ContextQuestionEffect,
}

#[derive(Debug, Serialize)]
pub enum ContextQuestionEffect {
    Statement(String),
    NoneOfAbove(String),
    Skip,
}

#[derive(Debug, Serialize)]
pub struct ContextQuestionView {
    pub id: String,
    pub kind: &'static str,
    pub text: String,
    pub expires_at: i64,
    pub needs_user_action: bool,
    pub question_version: i64,
    pub refs: Value,
    pub options: Vec<ContextQuestionOption>,
}

#[derive(Debug, Serialize)]
pub struct ContextQuestionOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ContextQuestionOutcome {
    Answered { id: String },
    Skipped,
}

#[derive(Serialize, Deserialize)]
struct Offer {
    fingerprint: String,
    version: i64,
    disposition: Option<Disposition>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Disposition {
    Answered { choice: String, note_id: String },
    Skipped { choice: String },
}

impl ContextQuestion {
    fn validate(&self) -> Result<()> {
        let mut ids = BTreeSet::new();
        let mut statements = 0;
        let mut neither = 0;
        let mut skip = 0;
        for option in &self.options {
            if option.id.trim().is_empty()
                || option.label.trim().is_empty()
                || !ids.insert(&option.id)
            {
                return Err(invalid("question options require unique IDs and labels"));
            }
            match &option.effect {
                ContextQuestionEffect::Statement(statement) if !statement.trim().is_empty() => {
                    statements += 1
                }
                ContextQuestionEffect::NoneOfAbove(statement) if !statement.trim().is_empty() => {
                    neither += 1
                }
                ContextQuestionEffect::Skip => skip += 1,
                _ => return Err(invalid("question answer needs a statement")),
            }
        }
        if self.id.trim().is_empty()
            || self.version <= 0
            || self.text.trim().is_empty()
            || self.basis.is_empty()
            || self.basis.iter().any(|proof| proof.revision <= 0)
            || statements == 0
            || neither != 1
            || skip != 1
        {
            return Err(invalid(
                "question needs current evidence, a version, answers, neither and skip",
            ));
        }
        Ok(())
    }

    fn fingerprint(&self) -> String {
        sha256_hex(crate::json::canonical_of(self))
    }
}

fn offer_key(id: &str) -> String {
    format!("context.question.offer/1:{}", sha256_hex(id))
}

fn unavailable() -> crate::TimelineError {
    denied("question_unavailable")
}

impl TimelineStore {
    /// Call only from the authenticated App's explicit floating panel expansion.
    /// Ordinary attention reads must not call this method. A successful return consumes
    /// the offer for that occurrence, including across process restarts. The live
    /// rule only reads SQLite state on this store, under the same transaction.
    pub fn take_context_question_on_expand(
        &self,
        client: &str,
        current: impl FnOnce(&TimelineStore) -> Result<Option<ContextQuestion>>,
    ) -> Result<Option<ContextQuestionView>> {
        self.db.transaction(|| {
            let Some((ctx, false)) = self.load_client(client)? else {
                return Ok(None);
            };
            if !self.is_internal(client)? || !ctx.scope.text || !ctx.scope.derived {
                return Ok(None);
            }
            let now = self.clock.now_ms();
            let last = self
                .meta_value(LAST_OFFER)?
                .as_deref()
                .map(decode::<i64>)
                .transpose()?;
            if last.is_some_and(|last| now.saturating_sub(last) < WEEK_MS) {
                return Ok(None);
            }
            let Some(question) = current(self)? else {
                return Ok(None);
            };
            question.validate()?;
            let key = offer_key(&question.id);
            if self.meta_value(&key)?.is_some() {
                return Ok(None);
            }
            let Some(refs) = self.context_question_refs(&question, client, Audience::Owner)? else {
                return Ok(None);
            };
            let fingerprint = question.fingerprint();
            let version = question.version;
            let view = ContextQuestionView {
                id: question.id,
                kind: "question",
                text: question.text,
                expires_at: question.expires_at,
                needs_user_action: true,
                question_version: version,
                refs: self.context_refs(refs.iter())?,
                options: question
                    .options
                    .into_iter()
                    .map(|option| ContextQuestionOption {
                        id: option.id,
                        label: option.label,
                    })
                    .collect(),
            };
            let offered_at = self.clock.now_ms();
            if view.expires_at <= offered_at
                || serde_json::to_vec(&view)?.len() as i64 > ctx.scope.max_result_bytes
            {
                return Ok(None);
            }
            self.wf_put(
                &key,
                &serde_json::to_value(Offer {
                    fingerprint,
                    version,
                    disposition: None,
                })?,
            )?;
            self.wf_put(LAST_OFFER, &Value::from(offered_at))?;
            Ok(Some(view))
        })
    }

    /// Evaluate the same synchronous SQLite read rule used to offer the question,
    /// for the requested occurrence, on this store inside the write transaction.
    pub fn answer_context_question(
        &self,
        client: &str,
        answer: &ContextAnswer,
        current: impl FnOnce(&TimelineStore) -> Result<Option<ContextQuestion>>,
    ) -> Result<ContextQuestionOutcome> {
        self.db.transaction(|| {
            let reader = self.feedback_reader(client, "answer")?;
            let key = offer_key(&answer.question);
            let mut offer: Offer = self
                .meta_value(&key)?
                .as_deref()
                .map(decode)
                .transpose()?
                .filter(|offer: &Offer| offer.disposition.is_none())
                .ok_or_else(unavailable)?;
            let question = current(self)?
                .filter(|question| question.id == answer.question)
                .ok_or_else(unavailable)?;
            question.validate()?;
            if self
                .context_question_refs(&question, client, reader)?
                .is_none()
            {
                return Err(unavailable());
            }
            // A changed statement, dependency, option set or deadline also invalidates
            // the offer even if a producer accidentally reuses its version number.
            if question.version != offer.version || question.fingerprint() != offer.fingerprint {
                return Err(unavailable());
            }
            answer.validate_choice(
                &question.id,
                question.version,
                question.options.iter().map(|option| option.id.as_str()),
            )?;
            let option = question
                .options
                .into_iter()
                .find(|option| option.id == answer.choice)
                .ok_or_else(unavailable)?;
            if question.expires_at <= self.clock.now_ms() {
                return Err(unavailable());
            }
            let (outcome, disposition) = match option.effect {
                ContextQuestionEffect::Skip => (
                    ContextQuestionOutcome::Skipped,
                    Disposition::Skipped { choice: option.id },
                ),
                ContextQuestionEffect::Statement(statement)
                | ContextQuestionEffect::NoneOfAbove(statement) => {
                    let note = self.add_self_note(
                        client,
                        NoteKind::Answer,
                        Some(question.id),
                        &statement,
                    )?;
                    (
                        ContextQuestionOutcome::Answered {
                            id: note.id.clone(),
                        },
                        Disposition::Answered {
                            choice: option.id,
                            note_id: note.id,
                        },
                    )
                }
            };
            offer.disposition = Some(disposition);
            self.wf_put(&key, &serde_json::to_value(offer)?)?;
            Ok(outcome)
        })
    }

    fn context_question_refs(
        &self,
        question: &ContextQuestion,
        client: &str,
        reader: Audience,
    ) -> Result<Option<BTreeSet<EvidenceRef>>> {
        if question.expires_at <= self.clock.now_ms() || reader > question.audience {
            return Ok(None);
        }
        let mut refs = BTreeSet::new();
        for proof in &question.basis {
            let (kind, id) = object_key(&proof.object);
            if self.head_at(kind, id)? != Some(proof.revision)
                || !self.memory_row_visible(kind, id, proof.revision, client, reader)?
            {
                return Ok(None);
            }
            // This transaction already holds the SQLite writer. The proof needs only
            // database metadata; entry Markdown readers take their file pin first.
            let Some((record, _)) = self.read_revision_metadata(kind, id, proof.revision)? else {
                return Ok(None);
            };
            match record {
                MemoryRecord::Observation(observation) => {
                    if observation.status != ObservationStatus::Active {
                        return Ok(None);
                    }
                    refs.insert(EvidenceRef {
                        id: observation.value.id,
                        kind: "observation".into(),
                        revision: proof.revision.to_string(),
                        span: None,
                    });
                }
                MemoryRecord::Thread(thread) => refs.extend(thread.refs),
                MemoryRecord::Entry(entry) => refs.extend(entry.entry.refs().cloned()),
            }
        }
        Ok(Some(refs))
    }

    pub(super) fn question_answer_is_recorded(&self, question: &str, note: &str) -> Result<bool> {
        let offer: Option<Offer> = self
            .meta_value(&offer_key(question))?
            .as_deref()
            .map(decode)
            .transpose()?;
        Ok(matches!(offer.and_then(|offer| offer.disposition),
            Some(Disposition::Answered { note_id, .. }) if note_id == note))
    }
}
