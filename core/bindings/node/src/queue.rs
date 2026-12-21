use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use napi::bindgen_prelude::*;
use napi_derive::napi;

use crate::{MarfaCore, Stop, count, failure, flag_of, record, rethrown};

/// The kinds of write a queue holds.
#[napi(string_enum = "snake_case")]
pub enum WriteKind {
    CreateItem,
    UpdateItem,
    DeleteItem,
    TrashNamedItem,
    RestoreItem,
    TransitionItem,
    CreateEdge,
    UpdateEdge,
    DeleteEdge,
    ReplaceTags,
    AddTag,
    RemoveTag,
    WriteExtension,
    DeleteExtension,
    UploadBlob,
    WriteRows,
    UndoRows,
}

/// Why a `blocked` write has stopped.
#[napi(string_enum = "snake_case")]
pub enum BlockedReason {
    CredentialRefused,
    KeySpent,
    AncestorUnavailable,
    ConflictUnresolved,
    /// The write keeps meeting an environmental failure while the server answers other writes.
    FailingAlone,
    /// The write was queued against an instance other than the one the copy has been built from since, and is sent only once released.
    InstanceChanged,
    /// The write was carried from a store set aside where a record that decides how it is sent could not be read, and is sent only once released.
    RecordUnread,
    /// The device queued the write to put back what it held that a server restored to an earlier point no longer holds, and it is sent only once released.
    ServerRestored,
    /// The device queued the write to put back what it held that the server no longer shows after the credential's reach changed, where no restore was found, and it is sent only once released.
    ReachChanged,
}

/// What the server made of a write: one of six, and absent while the write is unanswered.
#[napi(discriminant = "verdict", discriminant_case = "camelCase")]
pub enum Verdict {
    Accepted,
    /// The server applied the write over changes made since, field by field.
    Merged {
        fields: Vec<String>,
    },
    /// Only item conflicts have a sibling; row conflicts name the replaced cells.
    Conflicted {
        sibling_id: Option<String>,
        fields: Vec<String>,
        conflicts: Vec<RowConflict>,
    },
    /// The refusal read into its parts.
    Refused {
        refusal: Refusal,
    },
    /// Stopped until something outside the queue changes.
    /// A write held behind another that has no answer yet is not blocked: it has no verdict, and its `waiting` says so.
    Blocked {
        reason: BlockedReason,
        refusal: Option<Refusal>,
    },
    /// Refused until the ceiling; released by id.
    /// The row's `answer` holds the last answer it got.
    Dead,
}

/// Why the server, or the drain for a write it never sent, refused a write.
#[napi(object)]
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    /// The server's code verbatim, or the sentence naming the write this one waited on where that write was refused.
    pub reason: String,
    /// The code in the server's envelope, where the server refused it.
    pub code: Option<String>,
    pub message: Option<String>,
    /// Each property the server would not take, and why.
    pub fields: Vec<FieldRefusal>,
    /// The row the write named is in the bin, and can be restored.
    pub trashed: bool,
    /// The permission the credential's key lacks, where the refusal names one.
    pub grant: Option<MissingGrant>,
    /// An unsent write exceeded the server's request limit.
    pub request_limit: Option<RequestLimit>,
}

/// An unsent write's request size and the server's limit, in bytes.
#[napi(object)]
#[derive(Debug, Clone, PartialEq)]
pub struct RequestLimit {
    /// The bytes of the write's request body.
    pub size: i64,
    /// The most bytes the server takes in one request.
    pub limit: i64,
}

#[napi(object)]
#[derive(Debug, Clone, PartialEq)]
pub struct FieldRefusal {
    pub field: String,
    pub message: String,
}

#[napi(object)]
#[derive(Debug, Clone, PartialEq)]
pub struct MissingGrant {
    pub kind: GrantKind,
    /// The type or edge type id, or the extension namespace.
    pub name: String,
    pub level: GrantLevel,
}

/// What a missing grant is on.
#[napi(string_enum = "snake_case")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GrantKind {
    Type,
    EdgeType,
    Extension,
}

#[napi(string_enum = "snake_case")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GrantLevel {
    Read,
    Write,
}

/// One queued write and what became of it.
#[napi(object)]
pub struct QueuedWrite {
    pub id: String,
    pub kind: WriteKind,
    pub item_id: Option<String>,
    pub to_id: Option<String>,
    pub edge_id: Option<String>,
    pub namespace: Option<String>,
    pub tag: Option<String>,
    /// The blob an upload carries, by its hash.
    pub blob: Option<String>,
    pub base_version: Option<i64>,
    pub idempotency_key: String,
    /// The writes this one cannot go without, and is refused with.
    pub depends_on: Vec<String>,
    /// The write ahead of this one to the same item or edge, which it goes out after and is not refused with.
    pub follows: Option<String>,
    /// Absent while the server has not answered it.
    pub verdict: Option<Verdict>,
    /// Held behind a write that has no answer yet: `depends_on` and `follows` say which.
    pub waiting: bool,
    /// The body the write sends, or sent: a refused write's content stays readable here until it is discarded.
    #[napi(ts_type = "Record<string, unknown>")]
    pub body: serde_json::Value,
    /// The server's answer, whole, as it arrived.
    pub answer: Option<String>,
    pub refusals: i64,
    /// The drains in a row in which the write met an environmental failure.
    pub environmental_streak: i64,
    /// What the write last met when the failure was environmental.
    pub last_failure: Option<LastFailure>,
    /// The table a row write or an undo names.
    pub table: Option<String>,
    /// The row write whose batch this one was sent in.
    pub batched_with: Option<String>,
    /// What a `conflicted` row write replaced unseen.
    pub conflicts: Vec<RowConflict>,
    /// The write's queue number, given when it was queued: higher than that of every write the store queued before it, never given twice and never changed.
    /// Not the order writes are sent in, which a hydration changes when it puts kept row writes first.
    pub seq: i64,
    pub queued_at: String,
    pub answered_at: Option<String>,
    /// The highest `seq` the store had given when the answer was stored, so a write was queued before the answer when its `seq` is no higher.
    /// Absent while unanswered, and for an answer stored before it was kept.
    pub answered_after_seq: Option<i64>,
}

#[napi(object)]
pub struct RowConflict {
    pub row: String,
    pub column: String,
}

fn row_conflicts(conflicts: Vec<marfa_core::RowConflict>) -> Vec<RowConflict> {
    conflicts
        .into_iter()
        .map(|conflict| RowConflict {
            row: conflict.row,
            column: conflict.column,
        })
        .collect()
}

/// What a write met that was no answer to it: the HTTP status, absent where nothing answered, and the start of the answer's body when it is text.
#[napi(object)]
pub struct LastFailure {
    pub status: Option<u32>,
    pub text: Option<String>,
}

/// What became of one write a drain answered, sent or not.
#[napi(object)]
pub struct DrainVerdict {
    pub id: String,
    pub kind: WriteKind,
    /// An edge write's source; otherwise the item written to.
    pub item_id: Option<String>,
    pub edge_id: Option<String>,
    pub verdict: Option<Verdict>,
    pub refusals: i64,
    /// The server answered from its record of this idempotency key rather than writing again.
    pub replayed: bool,
    /// What a `conflicted` row write replaced unseen.
    pub conflicts: Vec<RowConflict>,
}

/// What a drain did.
#[napi(object)]
pub struct DrainReport {
    /// Writes the server answered this drain, whatever it answered.
    pub answered: i64,
    pub held: i64,
    /// Writes it could not deliver, each still waiting, uncounted, for the next drain.
    pub undelivered: i64,
    /// Writes it gave a verdict without sending them: refused for a write they waited on or for bytes no longer held, or settled by another write's answer.
    pub unsent: i64,
    /// Writes whose request could not be made: each is counted against its write and waits for the next drain, or is dead at the ceiling.
    /// The writes a refused credential parks are counted in `stopped`.
    pub unmade: i64,
    /// Why the drain ended before the queue was through: the server could not be reached, failed, or asked to be left alone for a while.
    pub unavailable: Option<String>,
    pub verdicts: Vec<DrainVerdict>,
    /// Why the drain stopped: the server refused the credential, and every write waits until it is replaced.
    pub stopped: Option<String>,
    /// The sources the server said this credential's key does not claim, where a create naming one was refused for it: every create naming one is blocked `credential_refused` until the key claims it.
    pub unclaimed_sources: Vec<String>,
    pub retry_after_seconds: Option<i64>,
}

impl From<marfa_core::WriteKind> for WriteKind {
    fn from(kind: marfa_core::WriteKind) -> Self {
        use marfa_core::WriteKind as K;
        match kind {
            K::CreateItem => WriteKind::CreateItem,
            K::UpdateItem => WriteKind::UpdateItem,
            K::DeleteItem => WriteKind::DeleteItem,
            K::TrashNamedItem => WriteKind::TrashNamedItem,
            K::RestoreItem => WriteKind::RestoreItem,
            K::TransitionItem => WriteKind::TransitionItem,
            K::CreateEdge => WriteKind::CreateEdge,
            K::UpdateEdge => WriteKind::UpdateEdge,
            K::DeleteEdge => WriteKind::DeleteEdge,
            K::ReplaceTags => WriteKind::ReplaceTags,
            K::AddTag => WriteKind::AddTag,
            K::RemoveTag => WriteKind::RemoveTag,
            K::WriteExtension => WriteKind::WriteExtension,
            K::DeleteExtension => WriteKind::DeleteExtension,
            K::UploadBlob => WriteKind::UploadBlob,
            K::WriteRows => WriteKind::WriteRows,
            K::UndoRows => WriteKind::UndoRows,
        }
    }
}

impl From<marfa_core::BlockedReason> for BlockedReason {
    fn from(reason: marfa_core::BlockedReason) -> Self {
        use marfa_core::BlockedReason as R;
        match reason {
            R::CredentialRefused => BlockedReason::CredentialRefused,
            R::KeySpent => BlockedReason::KeySpent,
            R::AncestorUnavailable => BlockedReason::AncestorUnavailable,
            R::ConflictUnresolved => BlockedReason::ConflictUnresolved,
            R::FailingAlone => BlockedReason::FailingAlone,
            R::InstanceChanged => BlockedReason::InstanceChanged,
            R::RecordUnread => BlockedReason::RecordUnread,
            R::ServerRestored => BlockedReason::ServerRestored,
            R::ReachChanged => BlockedReason::ReachChanged,
        }
    }
}

impl From<BlockedReason> for marfa_core::BlockedReason {
    fn from(reason: BlockedReason) -> Self {
        use marfa_core::BlockedReason as R;
        match reason {
            BlockedReason::CredentialRefused => R::CredentialRefused,
            BlockedReason::KeySpent => R::KeySpent,
            BlockedReason::AncestorUnavailable => R::AncestorUnavailable,
            BlockedReason::ConflictUnresolved => R::ConflictUnresolved,
            BlockedReason::FailingAlone => R::FailingAlone,
            BlockedReason::InstanceChanged => R::InstanceChanged,
            BlockedReason::RecordUnread => R::RecordUnread,
            BlockedReason::ServerRestored => R::ServerRestored,
            BlockedReason::ReachChanged => R::ReachChanged,
        }
    }
}

impl From<marfa_core::Refusal> for Refusal {
    fn from(refusal: marfa_core::Refusal) -> Self {
        Refusal {
            reason: refusal.reason,
            code: refusal.code,
            message: refusal.message,
            fields: refusal
                .fields
                .into_iter()
                .map(|field| FieldRefusal {
                    field: field.field,
                    message: field.message,
                })
                .collect(),
            trashed: refusal.trashed,
            grant: refusal.grant.map(|grant| MissingGrant {
                kind: match grant.kind {
                    marfa_core::GrantKind::Type => GrantKind::Type,
                    marfa_core::GrantKind::EdgeType => GrantKind::EdgeType,
                    marfa_core::GrantKind::Extension => GrantKind::Extension,
                },
                name: grant.name,
                level: match grant.level {
                    marfa_core::GrantLevel::Read => GrantLevel::Read,
                    marfa_core::GrantLevel::Write => GrantLevel::Write,
                },
            }),
            request_limit: refusal.request_limit.map(|limit| RequestLimit {
                size: limit.size as i64,
                limit: limit.limit as i64,
            }),
        }
    }
}

/// The verdict, and whether the write waits behind another instead.
pub(crate) fn crossed(outcome: Option<marfa_core::Outcome>) -> (Option<Verdict>, bool) {
    use marfa_core::Outcome as O;
    let verdict = match outcome {
        None => return (None, false),
        Some(O::Waiting) => return (None, true),
        Some(O::Accepted) => Verdict::Accepted,
        Some(O::Merged { fields }) => Verdict::Merged { fields },
        Some(O::Conflicted {
            sibling_id,
            fields,
            conflicts,
        }) => Verdict::Conflicted {
            sibling_id,
            fields,
            conflicts: row_conflicts(conflicts),
        },
        Some(O::Refused(refusal)) => Verdict::Refused {
            refusal: refusal.into(),
        },
        Some(O::Blocked { reason, refusal }) => Verdict::Blocked {
            reason: reason.into(),
            refusal: refusal.map(Into::into),
        },
        Some(O::Dead) => Verdict::Dead,
    };
    (Some(verdict), false)
}

pub(crate) fn queued(env: Env, write: marfa_core::QueuedWrite) -> Result<QueuedWrite> {
    let (verdict, waiting) = crossed(write.outcome().map_err(|error| failure(env, error))?);
    Ok(QueuedWrite {
        verdict,
        waiting,
        body: write.body,
        id: write.id,
        kind: write.kind.into(),
        item_id: write.item_id,
        to_id: write.to_id,
        edge_id: write.edge_id,
        namespace: write.namespace,
        tag: write.tag,
        blob: write.blob,
        base_version: write.base_version,
        idempotency_key: write.idempotency_key,
        depends_on: write.depends_on,
        follows: write.follows,
        answer: write.answer,
        refusals: write.refusals,
        environmental_streak: write.environmental_streak,
        last_failure: write.last_failure.map(|failure| LastFailure {
            status: failure.status.map(u32::from),
            text: failure.text,
        }),
        table: write.table,
        batched_with: write.batched_with,
        conflicts: row_conflicts(write.conflicts),
        seq: write.seq,
        queued_at: write.queued_at,
        answered_at: write.answered_at,
        answered_after_seq: write.answered_after_seq,
    })
}

fn drained(env: Env, report: marfa_core::DrainReport) -> Result<DrainReport> {
    report_of(report).map_err(|error| failure(env, error))
}

pub(crate) fn report_of(
    report: marfa_core::DrainReport,
) -> std::result::Result<DrainReport, marfa_core::CoreError> {
    let mut verdicts = Vec::with_capacity(report.verdicts.len());
    for entry in report.verdicts {
        verdicts.push(DrainVerdict {
            verdict: crossed(entry.outcome()?).0,
            id: entry.id,
            kind: entry.kind.into(),
            item_id: entry.item_id,
            edge_id: entry.edge_id,
            refusals: entry.refusals,
            replayed: entry.replayed,
            conflicts: row_conflicts(entry.conflicts),
        });
    }
    Ok(DrainReport {
        answered: count(report.answered as u64),
        held: count(report.held as u64),
        undelivered: count(report.undelivered as u64),
        unsent: count(report.unsent as u64),
        unmade: count(report.unmade as u64),
        unavailable: report.unavailable,
        verdicts,
        stopped: report.stopped,
        unclaimed_sources: report.unclaimed_sources,
        retry_after_seconds: report.retry_after_seconds.map(count),
    })
}

pub struct Drain {
    core: Arc<marfa_core::Core>,
    stop: Arc<AtomicBool>,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for Drain {
    type Output = marfa_core::DrainReport;
    type JsValue = DrainReport;

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }

    fn compute(&mut self) -> Result<Self::Output> {
        self.core
            .drain_until(&self.stop)
            .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, env: Env, report: Self::Output) -> Result<Self::JsValue> {
        drained(env, report)
    }
}

#[napi]
impl MarfaCore {
    /// Every queued write and what became of it.
    #[napi]
    pub fn queue(&self, env: Env) -> Result<Vec<QueuedWrite>> {
        self.inner
            .queue()
            .map_err(|error| failure(env, error))?
            .into_iter()
            .map(|write| queued(env, write))
            .collect()
    }

    /// Sends what the queue holds and records what came back. One pass.
    #[napi]
    pub fn drain(&self, stop: Option<&Stop>) -> AsyncTask<Drain> {
        AsyncTask::new(Drain {
            core: Arc::clone(&self.inner),
            failed: None,
            stop: flag_of(stop),
        })
    }
}
