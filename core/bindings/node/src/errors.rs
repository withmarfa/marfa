use napi::bindgen_prelude::*;

/// JS errors retain the device's classification beside the server's answer.
pub(crate) fn failure(env: Env, error: marfa_core::CoreError) -> Error {
    match error_value(&env, &error) {
        Ok(thrown) => Error::from(thrown),
        Err(failed) => failed,
    }
}

/// The JS error `failure` throws, for a callback that is handed one.
pub(crate) fn error_value<'env>(
    env: &'env Env,
    error: &marfa_core::CoreError,
) -> Result<Unknown<'env>> {
    error_object(env, error)?.into_unknown(env)
}

pub(crate) fn error_object<'env>(
    env: &'env Env,
    error: &marfa_core::CoreError,
) -> Result<Object<'env>> {
    let (message, fields) = describe(error);
    let mut thrown = env.create_error(Error::new(napi::Status::GenericFailure, message))?;
    // The core's name replaces napi's own status in `code`.
    thrown.set_named_property("code", error.code())?;
    for (name, value) in fields {
        thrown.set_named_property(name, value)?;
    }
    Ok(thrown)
}

/// In `compute`, on a thread that cannot make a JS value: the core's error is kept for `reject`, which can, and the plain message goes meanwhile.
pub(crate) fn record(
    slot: &mut Option<marfa_core::CoreError>,
    error: marfa_core::CoreError,
) -> Error {
    let plain = Error::new(napi::Status::GenericFailure, describe(&error).0);
    *slot = Some(error);
    plain
}

pub(crate) fn rethrown(env: Env, recorded: Option<marfa_core::CoreError>, plain: Error) -> Error {
    match recorded {
        Some(error) => failure(env, error),
        None => plain,
    }
}

/// The message of a core error, and the fields that ride on the error beside it.
pub(crate) fn describe(
    error: &marfa_core::CoreError,
) -> (String, Vec<(&'static str, serde_json::Value)>) {
    use marfa_core::CoreError as E;
    use serde_json::json;
    if let E::RenewalFailed(cause) | E::RenewalUnsure { cause, .. } = error {
        return describe(cause);
    }
    let code = error.code();
    let detail = match error {
        E::RenewalFailed(_) | E::RenewalUnsure { .. } => {
            unreachable!("renewal cause was unwrapped")
        }
        E::NotFound { code, message, .. }
        | E::Unauthorized { code, message, .. }
        | E::Forbidden { code, message, .. }
        | E::Validation { code, message, .. }
        | E::RateLimited { code, message, .. } => server_detail(error.code(), Some(code), message),
        E::UnknownType { message, .. } => server_detail(error.code(), None, message),
        E::Server {
            status,
            code,
            message,
            ..
        } => format!("answered {status} ({code}): {message}"),
        E::Io(message)
        | E::Network(message)
        | E::Decoding(message)
        | E::Store(message)
        | E::StoreBusy(message)
        | E::StorageFull(message)
        | E::NoKeychain(message)
        | E::Invalid(message)
        | E::NotAnswerable(message)
        | E::Fault(message) => message.clone(),
        E::ConnectionRefused { .. }
        | E::Unnamed { .. }
        | E::Redirected { .. }
        | E::SignedOut { .. }
        | E::RenewalRefused { .. }
        | E::NoServer
        | E::NoCursor
        | E::HydrationIncomplete
        | E::NoCatalog
        | E::WrongSchema { .. }
        | E::StoreDamaged { .. }
        | E::UnsentDiffers { .. }
        | E::ReadingHandle
        | E::OpenedToRead
        | E::CopyExpired { .. }
        | E::StreamIncomplete { .. }
        | E::WrongServer { .. }
        | E::BytesAbsent { .. }
        | E::NoRoom { .. }
        | E::ContractMismatch { .. }
        | E::ServerTooOld { .. }
        | E::FirstSyncWaiting
        | E::SyncPaused
        | E::Canceled => error.to_string(),
    };
    let mut fields = match error {
        E::NotFound { .. }
        | E::Unauthorized { .. }
        | E::Forbidden { .. }
        | E::Validation { .. }
        | E::UnknownType { .. }
        | E::Server { .. } => Vec::new(),
        E::RateLimited {
            retry_after_seconds,
            ..
        } => vec![("retryAfterSeconds", json!(retry_after_seconds))],
        E::Unnamed {
            origin,
            retry_after_seconds,
            ..
        } => vec![
            ("origin", json!(origin)),
            ("retryAfterSeconds", json!(retry_after_seconds)),
        ],
        E::Redirected {
            origin, location, ..
        } => vec![("origin", json!(origin)), ("location", json!(location))],
        E::SignedOut { origin } => vec![("origin", json!(origin))],
        E::WrongSchema {
            path,
            reason,
            unsent,
            ..
        } => vec![
            ("path", json!(path)),
            ("reason", json!(reason)),
            ("unsent", json!(unsent)),
        ],
        E::StoreDamaged {
            path,
            reason,
            unsent,
            set_aside_stopped,
        } => vec![
            ("path", json!(path)),
            ("reason", json!(reason)),
            ("unsent", json!(unsent)),
            ("setAsideStopped", json!(set_aside_stopped)),
        ],
        E::UnsentDiffers { path, unsent } => {
            vec![("path", json!(path)), ("unsent", json!(unsent))]
        }
        E::CopyExpired { reason, .. } | E::StreamIncomplete { reason, .. } => {
            vec![("reason", json!(reason))]
        }
        E::WrongServer { expected, got } => {
            vec![("expected", json!(expected)), ("got", json!(got))]
        }
        E::BytesAbsent { hash, reason } => {
            vec![("hash", json!(hash)), ("reason", json!(reason))]
        }
        E::NoRoom { hash, size, free } => {
            vec![
                ("hash", json!(hash)),
                ("size", json!(size)),
                ("free", json!(free)),
            ]
        }
        E::ContractMismatch {
            origin,
            served,
            expected,
            write_sent,
            ..
        } => vec![
            ("origin", json!(origin)),
            ("served", json!(served)),
            ("expected", json!(expected)),
            ("writeSent", json!(write_sent)),
        ],
        E::ServerTooOld { served, oldest } => {
            vec![("served", json!(served)), ("oldest", json!(oldest))]
        }
        E::RenewalFailed(_)
        | E::RenewalUnsure { .. }
        | E::RenewalRefused { .. }
        | E::Io(_)
        | E::Network(_)
        | E::ConnectionRefused { .. }
        | E::Decoding(_)
        | E::Store(_)
        | E::StoreBusy(_)
        | E::StorageFull(_)
        | E::NoKeychain(_)
        | E::NoServer
        | E::NoCursor
        | E::HydrationIncomplete
        | E::NoCatalog
        | E::ReadingHandle
        | E::OpenedToRead
        | E::FirstSyncWaiting
        | E::SyncPaused
        | E::Canceled
        | E::Invalid(_)
        | E::NotAnswerable(_)
        | E::Fault(_) => Vec::new(),
    };
    if let Some(answer) = error.answer() {
        fields.push((
            "server",
            json!({
                "status": answer.status,
                "code": answer.code,
                "details": answer.details,
                "requestId": answer.request_id,
            }),
        ));
    }
    if let Some((code, details)) = error.local() {
        fields.push(("local", json!({ "code": code, "details": details })));
    }
    (format!("{code}: {detail}"), fields)
}

fn server_detail(kind: &str, code: Option<&str>, message: &str) -> String {
    let human = kind.replace('_', " ");
    let prefix = format!("{human}:");
    let message = if message.to_lowercase().starts_with(&prefix) {
        message[prefix.len()..].trim_start()
    } else {
        message
    };
    match code.filter(|code| *code != kind) {
        Some(code) if message.is_empty() => format!("({code})"),
        Some(code) => format!("({code}) {message}"),
        None => message.into(),
    }
}
