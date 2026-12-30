use crate::{CatchUpError, JsonValue, MarfaError, ServerAnswer};

impl std::fmt::Display for CatchUpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let CatchUpError::Failed { error, .. } = self;
        error.fmt(f)
    }
}

impl From<marfa_core::CatchUpFailed> for CatchUpError {
    fn from(failed: marfa_core::CatchUpFailed) -> Self {
        CatchUpError::Failed {
            error: failed.error.into(),
            catalog_changed: failed.catalog_changed,
        }
    }
}

impl From<marfa_core::ServerAnswer> for ServerAnswer {
    fn from(answer: marfa_core::ServerAnswer) -> Self {
        Self {
            status: answer.status,
            code: answer.code,
            details: answer.details.map(JsonValue::from),
            request_id: answer.request_id,
        }
    }
}

impl MarfaError {
    pub fn message(&self) -> &str {
        match self {
            MarfaError::NotFound { message, .. }
            | MarfaError::Unauthorized { message, .. }
            | MarfaError::Forbidden { message, .. }
            | MarfaError::Validation { message, .. }
            | MarfaError::UnknownType { message, .. }
            | MarfaError::RateLimited { message, .. }
            | MarfaError::Server { message, .. }
            | MarfaError::Io { message }
            | MarfaError::Network { message }
            | MarfaError::Unnamed { message, .. }
            | MarfaError::Decoding { message }
            | MarfaError::Store { message }
            | MarfaError::StoreBusy { message }
            | MarfaError::Redirected { message, .. }
            | MarfaError::StorageFull { message }
            | MarfaError::SignedOut { message, .. }
            | MarfaError::NoKeychain { message }
            | MarfaError::NoServer { message }
            | MarfaError::NoCursor { message }
            | MarfaError::HydrationIncomplete { message }
            | MarfaError::NoCatalog { message }
            | MarfaError::WrongSchema { message, .. }
            | MarfaError::StoreDamaged { message, .. }
            | MarfaError::ReadingHandle { message }
            | MarfaError::UnsentDiffers { message, .. }
            | MarfaError::CopyExpired { message, .. }
            | MarfaError::StreamIncomplete { message, .. }
            | MarfaError::WrongServer { message, .. }
            | MarfaError::BytesAbsent { message, .. }
            | MarfaError::NoRoom { message, .. }
            | MarfaError::ContractMismatch { message, .. }
            | MarfaError::ServerTooOld { message, .. }
            | MarfaError::Canceled { message }
            | MarfaError::FirstSyncWaiting { message }
            | MarfaError::SyncPaused { message }
            | MarfaError::RenewalRefused { message, .. }
            | MarfaError::Invalid { message }
            | MarfaError::NotAnswerable { message }
            | MarfaError::Fault { message } => message,
        }
    }
}

impl std::fmt::Display for MarfaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl From<marfa_core::CoreError> for MarfaError {
    fn from(error: marfa_core::CoreError) -> Self {
        use marfa_core::CoreError as E;
        let message = error.to_string();
        let server = error.answer().map(ServerAnswer::from);
        match error {
            E::RenewalFailed(cause) | E::RenewalUnsure { cause, .. } => Self::from(*cause),
            E::NotFound { code, .. } => MarfaError::NotFound {
                code,
                message,
                server,
            },
            E::Unauthorized { code, .. } => MarfaError::Unauthorized {
                code,
                message,
                server,
            },
            E::Forbidden { code, .. } => MarfaError::Forbidden {
                code,
                message,
                server,
            },
            E::Validation { code, details, .. } => MarfaError::Validation {
                code,
                message,
                details: details.map(|details| JsonValue::from(*details)),
                server,
            },
            E::UnknownType { .. } => MarfaError::UnknownType { message, server },
            E::RateLimited {
                code,
                retry_after_seconds,
                ..
            } => MarfaError::RateLimited {
                code,
                message,
                retry_after_seconds,
                server,
            },
            E::Server {
                status,
                code,
                details,
                ..
            } => MarfaError::Server {
                status,
                code,
                message,
                details: details.map(|details| JsonValue::from(*details)),
                server,
            },
            E::Io(_) => MarfaError::Io { message },
            E::Network(_) | E::ConnectionRefused { .. } => MarfaError::Network { message },
            E::Unnamed { status, .. } => MarfaError::Unnamed {
                status,
                message,
                server,
            },
            E::Decoding(_) => MarfaError::Decoding { message },
            E::Store(_) => MarfaError::Store { message },
            E::StoreBusy(_) => MarfaError::StoreBusy { message },
            E::Redirected {
                origin,
                status,
                location,
            } => MarfaError::Redirected {
                origin,
                status,
                location,
                message,
                server,
            },
            E::StorageFull(_) => MarfaError::StorageFull { message },
            E::SignedOut { origin } => MarfaError::SignedOut { origin, message },
            E::NoKeychain(_) => MarfaError::NoKeychain { message },
            E::NoServer => MarfaError::NoServer { message },
            E::NoCursor => MarfaError::NoCursor { message },
            E::HydrationIncomplete => MarfaError::HydrationIncomplete { message },
            E::NoCatalog => MarfaError::NoCatalog { message },
            E::WrongSchema {
                path,
                reason,
                unsent,
                ..
            } => MarfaError::WrongSchema {
                path,
                reason,
                unsent,
                message,
            },
            E::ReadingHandle | E::OpenedToRead => MarfaError::ReadingHandle { message },
            E::StoreDamaged {
                path,
                reason,
                unsent,
                set_aside_stopped,
            } => MarfaError::StoreDamaged {
                path,
                reason,
                unsent,
                set_aside_stopped,
                message,
            },
            E::UnsentDiffers { path, unsent } => MarfaError::UnsentDiffers {
                path,
                unsent,
                message,
            },
            E::CopyExpired { reason, .. } => MarfaError::CopyExpired {
                reason,
                message,
                server,
            },
            E::StreamIncomplete { reason, .. } => MarfaError::StreamIncomplete {
                reason,
                message,
                server,
            },
            E::WrongServer { expected, got } => MarfaError::WrongServer {
                expected,
                got,
                message,
            },
            E::BytesAbsent { hash, reason } => MarfaError::BytesAbsent {
                hash,
                reason,
                message,
            },
            E::NoRoom { hash, size, free } => MarfaError::NoRoom {
                hash,
                size,
                free,
                message,
            },
            E::ContractMismatch {
                served,
                expected,
                status,
                write_sent,
                ..
            } => MarfaError::ContractMismatch {
                served,
                expected,
                status,
                write_sent,
                message,
                server,
            },
            E::ServerTooOld { served, oldest } => MarfaError::ServerTooOld {
                served,
                oldest,
                message,
            },
            E::Canceled => MarfaError::Canceled { message },
            E::FirstSyncWaiting => MarfaError::FirstSyncWaiting { message },
            E::SyncPaused => MarfaError::SyncPaused { message },
            E::RenewalRefused { reason, .. } => MarfaError::RenewalRefused {
                reason: reason.into(),
                message,
            },
            E::Invalid(_) => MarfaError::Invalid { message },
            E::NotAnswerable(_) => MarfaError::NotAnswerable { message },
            E::Fault(_) => MarfaError::Fault { message },
        }
    }
}
