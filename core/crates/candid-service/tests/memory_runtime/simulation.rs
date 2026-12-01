//! In-memory stand-ins for the dispatcher, gateway and publication seam. Only this integration test uses them.

use candid_store::{
    job_priority::{job_cost, Cost},
    power, uuid_v4, TimelineStore,
};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    OnDevice,
    Cloud,
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Audience {
    #[serde(rename = "self")]
    SelfOnly,
    LocalAi,
    External,
}

pub struct Scope {
    pub sources: Vec<&'static str>,
    pub remote_sources: Vec<&'static str>,
}

impl Scope {
    pub fn model_can_read(
        &self,
        destination: Destination,
        audience: Audience,
        sources: &[&str],
    ) -> bool {
        audience != Audience::SelfOnly
            && !sources.is_empty()
            && sources.iter().all(|source| self.sources.contains(source))
            && match destination {
                Destination::OnDevice => true,
                Destination::Cloud => {
                    audience == Audience::External
                        && sources
                            .iter()
                            .all(|source| self.remote_sources.contains(source))
                }
                Destination::Unknown => false,
            }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Limits {
    pub model_calls: usize,
    pub tool_calls: usize,
    pub output_tokens: usize,
    pub request_bytes: usize,
    pub wall_seconds: u64,
}

impl Limits {
    pub fn capped_by(self, configured: Self) -> Self {
        Self {
            model_calls: self.model_calls.min(configured.model_calls),
            tool_calls: self.tool_calls.min(configured.tool_calls),
            output_tokens: self.output_tokens.min(configured.output_tokens),
            request_bytes: self.request_bytes.min(configured.request_bytes),
            wall_seconds: self.wall_seconds.min(configured.wall_seconds),
        }
    }
}

#[derive(Deserialize)]
pub struct Workflow {
    pub stage_tools: Vec<String>,
    pub finish_tool: String,
    pub ceilings: Limits,
}

#[derive(Clone, Copy)]
pub enum Wake {
    None,
    EvidenceCommitted,
    GateChanged,
}

#[derive(Clone, Copy)]
pub enum GatewayProof {
    EnforcedBeforeDispatch,
    ExitReportOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    NoEvent,
    WaitingPower,
    WaitingDestination,
    WaitingGateway,
    AlreadyClaimed,
    AlreadySettled,
    BadCredential,
    Expired,
    Cancelled,
    AccessChanged,
    ForbiddenTool,
    ForbiddenEvidence,
    Budget,
    CallInFlight,
    UsageUnknown,
    ModelFailed,
    InvalidFinish,
}

#[derive(Clone)]
pub struct Credential {
    pub run_id: String,
    pub attempt: u64,
    pub token: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Publication {
    pub input_revision: u64,
    pub staged: Vec<String>,
    pub change_note: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Usage {
    pub completion_tokens: usize,
    pub cost_micros: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelCall {
    pub cap: usize,
    attempt: u64,
    index: usize,
}

pub enum ModelResult {
    Reply(Usage),
    MissingUsage,
    Failed,
}

struct Call {
    reservation: ModelCall,
    result: Option<ModelResult>,
}

struct Attempt {
    credential: Credential,
    grant_revision: u64,
    deadline: u64,
    cost: Cost,
    in_flight: Option<ModelCall>,
    staged: Vec<String>,
    stopped: Option<Refusal>,
}

pub struct Batch<'a> {
    pub grant_revision: u64,
    pub publication: Option<Publication>,
    pub waterline: u64,
    run_id: &'a str,
    input_revision: u64,
    workflow: &'a Workflow,
    limits: Limits,
    visible_evidence: &'a [&'a str],
    attempt: Option<Attempt>,
    calls: Vec<Call>,
    tools_used: usize,
    request_bytes: usize,
}

impl<'a> Batch<'a> {
    pub fn new(
        run_id: &'a str,
        input_revision: u64,
        workflow: &'a Workflow,
        limits: Limits,
        visible_evidence: &'a [&'a str],
    ) -> Self {
        Self {
            grant_revision: 1,
            publication: None,
            waterline: 0,
            run_id,
            input_revision,
            workflow,
            limits: workflow.ceilings.capped_by(limits),
            visible_evidence,
            attempt: None,
            calls: Vec::new(),
            tools_used: 0,
            request_bytes: 0,
        }
    }

    pub fn start(
        &mut self,
        store: &TimelineStore,
        wake: Wake,
        destination: Destination,
        gateway: GatewayProof,
        now: u64,
    ) -> Result<Credential, Refusal> {
        if matches!(wake, Wake::None) {
            return Err(Refusal::NoEvent);
        }
        if self.publication.is_some() {
            return Err(Refusal::AlreadySettled);
        }
        if self.attempt.as_ref().is_some_and(|a| a.stopped.is_none()) {
            return Err(Refusal::AlreadyClaimed);
        }
        let local = match destination {
            Destination::Cloud => false,
            Destination::OnDevice => true,
            Destination::Unknown => return Err(Refusal::WaitingDestination),
        };
        if !matches!(gateway, GatewayProof::EnforcedBeforeDispatch) {
            return Err(Refusal::WaitingGateway);
        }
        let cost = power::resolve(job_cost("agent.skill"), Some(local));
        if store.power_allows(cost, false).is_err() {
            return Err(Refusal::WaitingPower);
        }
        let credential = Credential {
            run_id: self.run_id.into(),
            attempt: self
                .attempt
                .as_ref()
                .map_or(1, |a| a.credential.attempt + 1),
            token: uuid_v4(),
        };
        self.attempt = Some(Attempt {
            credential: credential.clone(),
            grant_revision: self.grant_revision,
            deadline: now + self.limits.wall_seconds,
            cost,
            in_flight: None,
            staged: Vec::new(),
            stopped: None,
        });
        Ok(credential)
    }

    fn authenticate(&mut self, c: &Credential) -> Result<&mut Attempt, Refusal> {
        self.attempt
            .as_mut()
            .filter(|a| {
                a.credential.run_id == c.run_id
                    && a.credential.attempt == c.attempt
                    && a.credential.token == c.token
            })
            .ok_or(Refusal::BadCredential)
    }

    fn live(&mut self, c: &Credential, now: u64) -> Result<&mut Attempt, Refusal> {
        let grant_revision = self.grant_revision;
        let settled = self.publication.is_some();
        let a = self.authenticate(c)?;
        if settled {
            return Err(Refusal::AlreadySettled);
        }
        a.check(grant_revision, now)?;
        Ok(a)
    }

    pub fn cancel(&mut self, c: &Credential, now: u64) -> Result<(), Refusal> {
        let a = self.live(c, now)?;
        a.stopped = Some(Refusal::Cancelled);
        a.staged.clear();
        Ok(())
    }

    pub fn model(
        &mut self,
        store: &TimelineStore,
        c: &Credential,
        now: u64,
        bytes: usize,
        requested_tokens: usize,
    ) -> Result<ModelCall, Refusal> {
        let limits = self.limits;
        let index = self.calls.len();
        let used_or_reserved = self.calls.iter().fold(0usize, |total, call| {
            let tokens = match &call.result {
                Some(ModelResult::Reply(usage)) => usage.completion_tokens,
                _ => call.reservation.cap,
            };
            total.saturating_add(tokens)
        });
        let cap = requested_tokens.min(limits.output_tokens.saturating_sub(used_or_reserved));
        let remaining_bytes = limits.request_bytes - self.request_bytes;
        let a = self.live(c, now)?;
        if store.power_allows(a.cost, false).is_err() {
            return a.stop(Refusal::WaitingPower);
        }
        if a.in_flight.is_some() {
            return Err(Refusal::CallInFlight);
        }
        if cap == 0 || index >= limits.model_calls || bytes > remaining_bytes {
            return a.stop(Refusal::Budget);
        }
        let call = ModelCall {
            cap,
            attempt: c.attempt,
            index,
        };
        a.in_flight = Some(call);
        self.request_bytes += bytes;
        self.calls.push(Call {
            reservation: call,
            result: None,
        });
        Ok(call)
    }

    pub fn model_result(
        &mut self,
        now: u64,
        call: ModelCall,
        result: ModelResult,
    ) -> Result<(), Refusal> {
        let record = self
            .calls
            .get_mut(call.index)
            .filter(|row| row.reservation == call && row.result.is_none())
            .ok_or(Refusal::BadCredential)?;
        let reported = match &result {
            ModelResult::Reply(usage) => Ok(usage.completion_tokens),
            ModelResult::MissingUsage => Err(Refusal::UsageUnknown),
            ModelResult::Failed => Err(Refusal::ModelFailed),
        };
        // Provider completion is independent of the runtime's ability to see the reply.
        record.result = Some(result);
        let a = self
            .attempt
            .as_mut()
            .filter(|a| a.in_flight == Some(call))
            .ok_or(Refusal::Cancelled)?;
        a.check(self.grant_revision, now)?;
        a.in_flight = None;
        match reported {
            Ok(tokens) if tokens <= call.cap => Ok(()),
            Ok(_) => a.stop(Refusal::Budget),
            Err(reason) => a.stop(reason),
        }
    }

    pub fn usage(&self) -> Vec<Option<&Usage>> {
        self.calls
            .iter()
            .map(|call| match &call.result {
                Some(ModelResult::Reply(usage)) => Some(usage),
                Some(ModelResult::MissingUsage | ModelResult::Failed) | None => None,
            })
            .collect()
    }

    pub fn stage(
        &mut self,
        c: &Credential,
        now: u64,
        tool: &str,
        evidence: &str,
    ) -> Result<(), Refusal> {
        let tool_allowed = self.workflow.stage_tools.iter().any(|name| name == tool);
        let refs_allowed = self.visible_evidence.contains(&evidence);
        let a = self.spend_tool(c, now)?;
        if !tool_allowed {
            return Err(Refusal::ForbiddenTool);
        }
        if !refs_allowed {
            return Err(Refusal::ForbiddenEvidence);
        }
        a.staged.push(evidence.into());
        Ok(())
    }

    pub fn finish(
        &mut self,
        c: &Credential,
        now: u64,
        tool: &str,
        note: Option<&str>,
    ) -> Result<Publication, Refusal> {
        let grant_revision = self.grant_revision;
        if tool != self.workflow.finish_tool {
            return Err(Refusal::ForbiddenTool);
        }
        if let Some(receipt) = self.publication.clone() {
            if self.authenticate(c)?.grant_revision != grant_revision {
                return Err(Refusal::AccessChanged);
            }
            return if receipt.change_note.as_deref() == note {
                Ok(receipt)
            } else {
                Err(Refusal::InvalidFinish)
            };
        }
        let input_revision = self.input_revision;
        let a = self.spend_tool(c, now)?;
        if a.in_flight.is_some() {
            return Err(Refusal::CallInFlight);
        }
        if (note.is_none()) != a.staged.is_empty()
            || note.is_some_and(|text| text.trim().is_empty())
        {
            return Err(Refusal::InvalidFinish);
        }
        let publication = Publication {
            input_revision,
            staged: std::mem::take(&mut a.staged),
            change_note: note.map(String::from),
        };
        self.waterline = input_revision;
        self.publication = Some(publication.clone());
        Ok(publication)
    }

    fn spend_tool(&mut self, c: &Credential, now: u64) -> Result<&mut Attempt, Refusal> {
        self.live(c, now)?;
        let a = self.attempt.as_mut().unwrap();
        if self.tools_used >= self.limits.tool_calls {
            return a.stop(Refusal::Budget);
        }
        self.tools_used += 1;
        Ok(a)
    }
}

impl Attempt {
    fn check(&mut self, grant_revision: u64, now: u64) -> Result<(), Refusal> {
        if let Some(reason) = self.stopped {
            return Err(reason);
        }
        if self.grant_revision != grant_revision {
            return self.stop(Refusal::AccessChanged);
        }
        if now >= self.deadline {
            return self.stop(Refusal::Expired);
        }
        Ok(())
    }

    fn stop<T>(&mut self, reason: Refusal) -> Result<T, Refusal> {
        self.staged.clear();
        self.stopped = Some(reason);
        Err(reason)
    }
}
