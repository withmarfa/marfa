use crate::{
    BlockedReason, DrainReport, DrainVerdict, Edit, FieldRefusal, GrantKind, GrantLevel,
    JsonObject, LastFailure, MarfaError, MissingGrant, QueuedWrite, Refusal, RequestLimit,
    RowConflict, Verdict, WriteKind, json,
};

impl Edit {
    pub(crate) fn core(self) -> Result<marfa_core::Edit, MarfaError> {
        Ok(marfa_core::Edit {
            properties: self.properties.into_map()?,
            base_version: Some(self.base_version),
            source_id: self.source_id,
            r#type: self.r#type,
            tier: self.tier.map(Into::into),
            occurred_at: self.occurred_at,
            clear_occurred_at: self.clear_occurred_at,
            replace_properties: self.replace_properties,
            clear_properties: self.clear_properties,
            exact: self.exact,
        })
    }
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
                size: limit.size,
                limit: limit.limit,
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
            conflicts: conflicts
                .into_iter()
                .map(|conflict| RowConflict {
                    row: conflict.row,
                    column: conflict.column,
                })
                .collect(),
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

pub(crate) fn queued(write: marfa_core::QueuedWrite) -> Result<QueuedWrite, MarfaError> {
    let (verdict, waiting) = crossed(write.outcome()?);
    Ok(QueuedWrite {
        verdict,
        waiting,
        body: match write.body {
            serde_json::Value::Object(map) => map.into(),
            _ => JsonObject::default(),
        },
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
        answer: write.answer.as_deref().map(json::answer),
        refusals: write.refusals,
        environmental_streak: write.environmental_streak,
        last_failure: write.last_failure.map(|failure| LastFailure {
            status: failure.status,
            text: failure.text,
        }),
        seq: write.seq,
        queued_at: write.queued_at,
        answered_at: write.answered_at,
        answered_after_seq: write.answered_after_seq,
    })
}

pub(crate) fn drained(report: marfa_core::DrainReport) -> Result<DrainReport, MarfaError> {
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
        });
    }
    Ok(DrainReport {
        answered: report.answered as u64,
        held: report.held as u64,
        undelivered: report.undelivered as u64,
        unsent: report.unsent as u64,
        unmade: report.unmade as u64,
        unavailable: report.unavailable,
        verdicts,
        stopped: report.stopped,
        unclaimed_sources: report.unclaimed_sources,
        retry_after_seconds: report.retry_after_seconds,
    })
}
