//! A refusal: what the server answers when it will not do what was asked.
//! Its status comes from its code, and nothing ever reads its message.

use std::borrow::Cow;
use std::sync::Arc;

use rusqlite::ErrorCode;
use serde_json::{Map, Value};

use crate::telemetry::Fault;

pub type Result<T> = std::result::Result<T, Refusal>;

macro_rules! codes {
    ($($variant:ident = $wire:literal, $status:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Code {
            $($variant,)*
            BulkAtomicRollback { status: u16 },
        }

        impl Code {
            pub const fn wire(self) -> &'static str {
                match self {
                    $(Code::$variant => $wire,)*
                    Code::BulkAtomicRollback { .. } => "bulk_atomic_rollback",
                }
            }

            pub const fn status(self) -> u16 {
                match self {
                    $(Code::$variant => $status,)*
                    Code::BulkAtomicRollback { status } => status,
                }
            }
        }

        #[cfg(test)]
        const FIXED_STATUS: &[(&str, u16)] = &[$(($wire, $status),)*];
    };
}

codes! {
    BulkCapExceeded = "bulk_cap_exceeded", 400;
    BulkConfirmationRequired = "bulk_confirmation_required", 400;
    EdgeConstraintViolation = "edge_constraint_violation", 400;
    EdgeCycle = "edge_cycle", 400;
    InheritanceViolation = "inheritance_violation", 400;
    InvalidClient = "invalid_client", 400;
    InvalidId = "invalid_id", 400;
    InvalidProperties = "invalid_properties", 400;
    InvalidSchema = "invalid_schema", 400;
    InvalidTransition = "invalid_transition", 400;
    MissingRequiredField = "missing_required_field", 400;
    PropertyShadowsField = "property_shadows_field", 400;
    SignatureInvalid = "signature_invalid", 400;
    UnknownType = "unknown_type", 400;
    ValidationError = "validation_error", 400;
    SetupProofInvalid = "setup_proof_invalid", 401;
    Unauthorized = "unauthorized", 401;
    InsufficientUserAuthentication = "insufficient_user_authentication", 401;
    AppSignInRequired = "app_sign_in_required", 403;
    CoreTypeImmutable = "core_type_immutable", 403;
    EdgeTypeNotPermitted = "edge_type_not_permitted", 403;
    Forbidden = "forbidden", 403;
    PluginInstallRequired = "plugin_install_required", 403;
    TypeNotPermitted = "type_not_permitted", 403;
    KeyNotFound = "key_not_found", 404;
    BackupNotFound = "backup_not_found", 404;
    BatchNotFound = "batch_not_found", 404;
    BlobCopyNotFound = "blob_copy_not_found", 404;
    BlobNotFound = "blob_not_found", 404;
    BulkJobNotFound = "bulk_job_not_found", 404;
    TransferNotFound = "transfer_not_found", 404;
    TransferFileNotFound = "transfer_file_not_found", 404;
    ConnectorHostNotFound = "connector_host_not_found", 404;
    ConnectorLinkNotFound = "connector_link_not_found", 404;
    ConnectorNotFound = "connector_not_found", 404;
    ConnectorPreviewNotFound = "connector_preview_not_found", 404;
    DeliveryNotFound = "delivery_not_found", 404;
    EdgeNotFound = "edge_not_found", 404;
    EdgeTypeNotFound = "edge_type_not_found", 404;
    EndpointNotFound = "endpoint_not_found", 404;
    FolderCopyNotFound = "folder_copy_not_found", 404;
    GrantNotFound = "grant_not_found", 404;
    HousekeepingJobNotFound = "housekeeping_job_not_found", 404;
    ItemNotFound = "item_not_found", 404;
    NotFound = "not_found", 404;
    OwnerNotFound = "owner_not_found", 404;
    PasskeyNotFound = "passkey_not_found", 404;
    PluginConnectorNotFound = "plugin_connector_not_found", 404;
    PluginNotFound = "plugin_not_found", 404;
    RowNotFound = "row_not_found", 404;
    SignInNotFound = "sign_in_not_found", 404;
    SourceNotFound = "source_not_found", 404;
    TableNotFound = "table_not_found", 404;
    TypeNotFound = "type_not_found", 404;
    WebhookNotFound = "webhook_not_found", 404;
    RequestTimeout = "request_timeout", 408;
    AncestorUnavailable = "ancestor_unavailable", 409;
    CloudLinkExists = "cloud_link_exists", 409;
    ConfirmationStale = "confirmation_stale", 409;
    Conflict = "conflict", 409;
    ConnectorHeld = "connector_held", 409;
    ConnectorMappingStale = "connector_mapping_stale", 409;
    ConnectorPaused = "connector_paused", 409;
    ConnectorPreviewAnswered = "connector_preview_answered", 409;
    ConnectorPreviewsFull = "connector_previews_full", 409;
    ConnectorNotSignedIn = "connector_not_signed_in", 409;
    ConnectorSignInNotDeclared = "connector_sign_in_not_declared", 409;
    ConnectorSignInRequired = "connector_sign_in_required", 409;
    ConnectorSignInSettingsMissing = "connector_sign_in_settings_missing", 409;
    ConnectorSignInUnavailable = "connector_sign_in_unavailable", 503;
    ConnectorSourceHeld = "connector_source_held", 409;
    CopiesBelowMinimum = "copies_below_minimum", 409;
    BackupFilesMissing = "backup_files_missing", 409;
    BackupPartsMissing = "backup_parts_missing", 409;
    CopyHeldByBackup = "copy_held_by_backup", 409;
    EdgeTypeInUse = "edge_type_in_use", 409;
    EnforcementUnreadable = "enforcement_unreadable", 409;
    ExportEntryUnrestorable = "export_entry_unrestorable", 409;
    FileNotFetched = "file_not_fetched", 409;
    HousekeepingJobRunning = "housekeeping_job_running", 409;
    IdReused = "id_reused", 409;
    IdempotencyKeyInFlight = "idempotency_key_in_flight", 409;
    InstanceChanged = "instance_changed", 409;
    ItemExists = "item_exists", 409;
    LinkTaken = "link_taken", 409;
    LogWentBack = "log_went_back", 409;
    NoBackupDestination = "no_backup_destination", 409;
    NoPublicListener = "no_public_listener", 409;
    OwnerExists = "owner_exists", 409;
    PluginChildConflict = "plugin_child_conflict", 409;
    PluginNarrows = "plugin_narrows", 409;
    PluginNeedsNewerServer = "plugin_needs_newer_server", 409;
    PluginVersionInstalled = "plugin_version_installed", 409;
    PluginVersionOlder = "plugin_version_older", 409;
    ReachChanged = "reach_changed", 409;
    RowChanged = "row_changed", 409;
    SignInAddressChangeUnconfirmed = "sign_in_address_change_unconfirmed", 409;
    SignInAddressCheckFailed = "sign_in_address_check_failed", 409;
    SourceIdConflict = "source_id_conflict", 409;
    StateConflict = "state_conflict", 409;
    TrashPlanChanged = "trash_plan_changed", 409;
    TypeExists = "type_exists", 409;
    TypeChainUnresolvable = "type_chain_unresolvable", 409;
    TypeHasSubtypes = "type_has_subtypes", 409;
    TypeInUse = "type_in_use", 409;
    TypeMismatch = "type_mismatch", 409;
    TypeMoveBlocked = "type_move_blocked", 409;
    TransferLimitReached = "transfer_limit_reached", 409;
    TransferHolderLimitReached = "transfer_holder_limit_reached", 409;
    TransferNotPreviewed = "transfer_not_previewed", 409;
    UndoConflict = "undo_conflict", 409;
    UpdateNotReady = "update_not_ready", 409;
    UpdateUnavailable = "update_unavailable", 409;
    VersionConflict = "version_conflict", 409;
    ContractMismatch = "contract_mismatch", 412;
    RequestTooLarge = "request_too_large", 413;
    RangeNotSatisfiable = "range_not_satisfiable", 416;
    IdempotencyContractChanged = "idempotency_contract_changed", 422;
    IdempotencyKeyReused = "idempotency_key_reused", 422;
    IdempotencyResultNotRetained = "idempotency_result_not_retained", 422;
    RateLimited = "rate_limited", 429;
    InternalError = "internal_error", 500;
    BlobStoreUnavailable = "blob_store_unavailable", 503;
    CloudUnavailable = "cloud_unavailable", 503;
    InboundUnavailable = "inbound_unavailable", 503;
    StreamCapacityExhausted = "stream_capacity_exhausted", 503;
    TooManyConnections = "too_many_connections", 503;
    WriteContention = "write_contention", 503;
    InsufficientStorage = "insufficient_storage", 507;
}

pub const INTERNAL_MESSAGE: &str = "Internal server error";

#[derive(Clone, Debug, thiserror::Error)]
#[error("{}: {message}", code.wire())]
pub struct Refusal {
    pub code: Code,
    pub message: Cow<'static, str>,
    pub details: Option<Box<Map<String, Value>>>,
    pub members: Option<Box<Map<String, Value>>>,
    pub fault: Option<Arc<Fault>>,
    /// The commit itself failed, so the write may have landed.
    pub commit_failed: bool,
    pub row: Option<String>,
    pub unread: bool,
}

impl Refusal {
    pub fn new(code: Code, message: impl Into<Cow<'static, str>>) -> Refusal {
        Refusal {
            code,
            message: message.into(),
            details: None,
            members: None,
            fault: None,
            commit_failed: false,
            row: None,
            unread: false,
        }
    }

    pub fn validation(message: impl Into<Cow<'static, str>>) -> Refusal {
        Refusal::new(Code::ValidationError, message)
    }

    pub fn invalid_at(path: &str, message: &str) -> Refusal {
        Refusal::validation(message.to_string()).with_error(path, message)
    }

    /// A fault nothing foresaw. `context` goes to the log and nowhere else.
    pub fn internal(context: &str) -> Refusal {
        tracing::error!(context, "Internal error");
        let mut refusal = Refusal::new(Code::InternalError, INTERNAL_MESSAGE);
        refusal.fault = Some(Arc::new(Fault::internal(context)));
        refusal
    }

    /// A stored value that does not read. `context` goes to the log and nowhere else.
    pub fn unread(context: &str) -> Refusal {
        let mut refusal = Refusal::internal(context);
        refusal.unread = true;
        refusal
    }

    pub fn panicked(context: &str) -> Refusal {
        let mut refusal = Refusal::new(Code::InternalError, INTERNAL_MESSAGE);
        refusal.fault = Some(Arc::new(Fault::panicked(context)));
        refusal
    }

    pub fn with_member(mut self, name: &str, value: impl Into<Value>) -> Refusal {
        self.members
            .get_or_insert_default()
            .insert(name.to_string(), value.into());
        self
    }

    pub fn naming_row(mut self, id: &str) -> Refusal {
        self.row = Some(id.to_string());
        self
    }

    pub fn needs_local(message: &'static str) -> Refusal {
        Refusal::new(Code::Forbidden, message).with_detail("needs", "local")
    }

    pub fn needs_recent_sign_in() -> Refusal {
        Refusal::new(Code::Forbidden, "Sign in again to perform this operation")
            .with_detail("needs", "recent_sign_in")
    }

    pub fn is_needing_recent_sign_in(&self) -> bool {
        self.details
            .as_ref()
            .and_then(|details| details.get("needs"))
            .is_some_and(|needs| needs == "recent_sign_in")
    }

    /// RFC 9470 section 3.
    pub fn insufficient_user_authentication(max_age: i64) -> Refusal {
        Refusal::new(
            Code::InsufficientUserAuthentication,
            "Sign in again to perform this operation.",
        )
        .with_detail("max_age", max_age)
    }

    pub fn app_sign_in_required() -> Refusal {
        Refusal::new(
            Code::AppSignInRequired,
            "Only a person signed in to an app, or the private local command, can do this.",
        )
    }

    pub fn plugin_install_required() -> Refusal {
        Refusal::new(
            Code::PluginInstallRequired,
            "A connector registers only through a plugin install: install a plugin with a connector, \
             assign it to a connector host, and register with the key that host mints for it.",
        )
    }

    pub fn with_detail(mut self, name: &str, value: impl Into<Value>) -> Refusal {
        self.details
            .get_or_insert_default()
            .insert(name.to_string(), value.into());
        self
    }

    pub fn with_error(self, path: &str, message: &str) -> Refusal {
        self.with_detail(
            "errors",
            serde_json::json!([{ "path": path, "message": message }]),
        )
    }

    pub fn repointed(mut self, to: impl Fn(&str) -> String) -> Refusal {
        for entry in self
            .details
            .as_mut()
            .and_then(|details| details.get_mut("errors"))
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(path) = entry.get("path").and_then(Value::as_str) {
                entry["path"] = Value::from(to(path));
            }
        }
        self
    }

    /// A check a query parameter and a body member share names either bare; this one was sent in a body.
    pub fn in_body(self) -> Refusal {
        self.repointed(|path| match path.starts_with('/') {
            true => path.to_string(),
            false => marfa_rules::pointer::pointer([path]),
        })
    }

    pub fn within(self, parent: &str) -> Refusal {
        let mut refusal = self.repointed(|path| format!("{parent}{path}"));
        if let Some(details) = refusal.details.as_mut()
            && let Some(Value::String(field)) = details.get_mut("field")
        {
            *field = format!("{}.{field}", marfa_rules::pointer::dotted(parent));
        }
        refusal
    }

    /// Never reaches the envelope.
    pub fn database_code(&self) -> Option<&'static str> {
        self.fault.as_deref().and_then(Fault::database_code)
    }

    pub fn cause(&self) -> String {
        match self.database_code() {
            Some(code) => format!("Database operation failed ({code})"),
            None => self.message.to_string(),
        }
    }

    pub fn is_damage(&self) -> bool {
        matches!(
            self.database_code(),
            Some("SQLITE_CORRUPT" | "SQLITE_NOTADB")
        )
    }
}

/// The name of SQLite's primary result code, which is all of a failed
/// statement that is safe to report.
pub fn sqlite_code_name(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::InternalMalfunction => "SQLITE_INTERNAL",
        ErrorCode::PermissionDenied => "SQLITE_PERM",
        ErrorCode::OperationAborted => "SQLITE_ABORT",
        ErrorCode::DatabaseBusy => "SQLITE_BUSY",
        ErrorCode::DatabaseLocked => "SQLITE_LOCKED",
        ErrorCode::OutOfMemory => "SQLITE_NOMEM",
        ErrorCode::ReadOnly => "SQLITE_READONLY",
        ErrorCode::OperationInterrupted => "SQLITE_INTERRUPT",
        ErrorCode::SystemIoFailure => "SQLITE_IOERR",
        ErrorCode::DatabaseCorrupt => "SQLITE_CORRUPT",
        ErrorCode::NotFound => "SQLITE_NOTFOUND",
        ErrorCode::DiskFull => "SQLITE_FULL",
        ErrorCode::CannotOpen => "SQLITE_CANTOPEN",
        ErrorCode::FileLockingProtocolFailed => "SQLITE_PROTOCOL",
        ErrorCode::SchemaChanged => "SQLITE_SCHEMA",
        ErrorCode::TooBig => "SQLITE_TOOBIG",
        ErrorCode::ConstraintViolation => "SQLITE_CONSTRAINT",
        ErrorCode::TypeMismatch => "SQLITE_MISMATCH",
        ErrorCode::ApiMisuse => "SQLITE_MISUSE",
        ErrorCode::NoLargeFileSupport => "SQLITE_NOLFS",
        ErrorCode::AuthorizationForStatementDenied => "SQLITE_AUTH",
        ErrorCode::ParameterOutOfRange => "SQLITE_RANGE",
        ErrorCode::NotADatabase => "SQLITE_NOTADB",
        _ => "SQLITE_ERROR",
    }
}

impl From<rusqlite::Error> for Refusal {
    fn from(error: rusqlite::Error) -> Refusal {
        if let rusqlite::Error::FromSqlConversionFailure(..)
        | rusqlite::Error::InvalidColumnType(..)
        | rusqlite::Error::IntegralValueOutOfRange(..) = error
        {
            return Refusal::unread("a stored value did not read");
        }
        let code = error.sqlite_error_code();
        match code {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => {
                Refusal::new(Code::WriteContention, "The database is busy; try again.")
            }
            Some(ErrorCode::DiskFull) => Refusal::new(
                Code::InsufficientStorage,
                "The volume the instance writes to has no room for the request.",
            ),
            _ => {
                let name = code.map_or("SQLITE_ERROR", sqlite_code_name);
                tracing::error!(sqlite_code = name, "Database operation failed");
                let mut refusal = Refusal::new(Code::InternalError, INTERNAL_MESSAGE);
                refusal.fault = Some(Arc::new(Fault::database(name)));
                refusal
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::clock::Stamp;

    #[test]
    fn holds_every_code_the_contract_tables_with_its_status() {
        let spec = include_str!("../../../../conformance/spec/errors.md");
        let table = spec
            .split("<!-- errors-table:start -->")
            .nth(1)
            .and_then(|rest| rest.split("<!-- errors-table:end -->").next())
            .expect("errors.md holds the table");
        let mut rows = 0;
        for row in table.lines().filter(|line| line.starts_with("| `")) {
            let mut cells = row.split('|').map(str::trim).skip(1);
            let code = cells.next().unwrap_or_default().trim_matches('`');
            let status = cells.next().unwrap_or_default();
            rows += 1;
            if code == "bulk_atomic_rollback" {
                continue;
            }
            let held = FIXED_STATUS.iter().find(|(wire, _)| *wire == code);
            assert_eq!(
                held.map(|(_, status)| status.to_string()).as_deref(),
                Some(status),
                "{code}"
            );
        }
        assert_eq!(rows, FIXED_STATUS.len() + 1);
    }

    #[test]
    fn a_rollback_answers_the_status_of_the_refusal_inside_it() {
        let code = Code::BulkAtomicRollback { status: 409 };
        assert_eq!((code.wire(), code.status()), ("bulk_atomic_rollback", 409));
    }

    #[test]
    fn a_failed_statement_keeps_its_code_on_its_fault_alone() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY); INSERT INTO t VALUES (1)")
            .unwrap();
        let refusal = Refusal::from(db.execute("INSERT INTO t VALUES (1)", []).unwrap_err());
        assert_eq!(refusal.code, Code::InternalError);
        assert_eq!(refusal.database_code(), Some("SQLITE_CONSTRAINT"));
        let fault = refusal.fault.as_deref().unwrap();
        assert_eq!(fault.database_code(), Some("SQLITE_CONSTRAINT"));
        assert_eq!(Refusal::internal("context").database_code(), None);
        assert!(!refusal.unread);
    }

    #[test]
    fn a_stored_value_that_does_not_read_is_told_apart_from_a_database_fault() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE t (at TEXT, n INTEGER); INSERT INTO t VALUES ('0', 1)")
            .unwrap();
        let time = db
            .query_row("SELECT at FROM t", [], |row| row.get::<_, Stamp>(0))
            .unwrap_err();
        let number = db
            .query_row("SELECT at FROM t", [], |row| row.get::<_, i64>(0))
            .unwrap_err();
        for refused in [Refusal::from(time), Refusal::from(number)] {
            assert!(refused.unread);
            assert_eq!(refused.code, Code::InternalError);
            assert_eq!(refused.database_code(), None);
        }
        assert!(Stamp::read("0").unwrap_err().unread);
        let fault = db.execute("SELECT * FROM gone", []).unwrap_err();
        assert!(!Refusal::from(fault).unread);
        assert!(!Refusal::internal("context").unread);
    }
}
