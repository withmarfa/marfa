use crate::drain::address::ends_the_drain;
use crate::drain::read_back::ends_the_pass;
use crate::drain::send::{Failed, ends_the_settling, failed};
use crate::error::{ContractRefusal, CoreError, RenewalFailure};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Lookup {
    Fatal,
    Unanswered,
    Refused,
    RefusedTooBig,
}

/// What each place that judges an error decides of it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Decided {
    drain: bool,
    pass: bool,
    settling: bool,
    lookup: Lookup,
}

const fn decided(drain: bool, pass: bool, settling: bool, lookup: Lookup) -> Decided {
    Decided {
        drain,
        pass,
        settling,
        lookup,
    }
}

const ENDS: Decided = decided(true, true, true, Lookup::Fatal);
const STOPPED: Decided = decided(false, true, true, Lookup::Fatal);
const BUSY: Decided = decided(false, false, true, Lookup::Fatal);
const STORE: Decided = decided(false, false, false, Lookup::Fatal);
const RENEWAL_FOR_NOW: Decided = decided(false, false, true, Lookup::Unanswered);
const UNANSWERED: Decided = decided(false, false, false, Lookup::Unanswered);
const REFUSED: Decided = decided(false, false, false, Lookup::Refused);
const TOO_BIG: Decided = decided(false, false, false, Lookup::RefusedTooBig);

fn server(status: u16) -> CoreError {
    CoreError::Server {
        status,
        code: "x".into(),
        message: String::new(),
        details: None,
        request_id: None,
    }
}

fn renewal(cause: CoreError) -> CoreError {
    CoreError::RenewalFailed(Box::new(cause))
}

/// The `match` has no catch-all, so a new variant fails to compile until it has a row.
macro_rules! every_variant {
    ($($pattern:pat => $example:expr => $expected:expr,)*) => {{
        #[allow(dead_code)]
        fn listed(error: &CoreError) {
            match error {
                $($pattern => {})*
            }
        }
        vec![$({
            let example = $example;
            assert!(matches!(example, $pattern), "{example:?} is not its row's variant");
            (example, $expected)
        }),*]
    }};
}

fn rows() -> Vec<(CoreError, Decided)> {
    let text = String::new;
    let mut rows = every_variant! {
        CoreError::NotFound { .. } => CoreError::not_held("x") => REFUSED,
        CoreError::Unauthorized { .. } => CoreError::Unauthorized { code: text(), message: text(), server: None } => UNANSWERED,
        CoreError::Forbidden { .. } => CoreError::Forbidden { code: text(), message: text(), server: None } => REFUSED,
        CoreError::Validation { .. } => CoreError::Validation { code: text(), message: text(), details: None, server: None } => TOO_BIG,
        CoreError::UnknownType { .. } => CoreError::UnknownType { message: text(), server: None } => REFUSED,
        CoreError::RateLimited { .. } => CoreError::RateLimited { code: text(), message: text(), retry_after_seconds: Some(7), details: None, request_id: None } => UNANSWERED,
        CoreError::Server { .. } => server(503) => UNANSWERED,
        CoreError::Io(_) => CoreError::Io(text()) => UNANSWERED,
        CoreError::Network(_) => CoreError::Network(text()) => UNANSWERED,
        CoreError::ConnectionRefused { .. } => CoreError::ConnectionRefused { origin: text() } => UNANSWERED,
        CoreError::Unnamed { .. } => CoreError::Unnamed { origin: text(), status: 404, retry_after_seconds: None } => UNANSWERED,
        CoreError::Decoding(_) => CoreError::Decoding(text()) => REFUSED,
        CoreError::RenewalFailed(_) => renewal(CoreError::Network(text())) => RENEWAL_FOR_NOW,
        CoreError::RenewalRefused { .. } => CoreError::RenewalRefused { reason: RenewalFailure::Refused, message: text() } => REFUSED,
        CoreError::SignedOut { .. } => CoreError::SignedOut { origin: text() } => ENDS,
        CoreError::NoKeychain(_) => CoreError::NoKeychain(text()) => ENDS,
        CoreError::StorageFull(_) => CoreError::StorageFull(text()) => ENDS,
        CoreError::Store(_) => CoreError::Store(text()) => STORE,
        CoreError::StoreBusy(_) => CoreError::StoreBusy(text()) => BUSY,
        CoreError::Redirected { .. } => CoreError::Redirected { origin: text(), status: 302, location: None } => ENDS,
        CoreError::NoServer => CoreError::NoServer => REFUSED,
        CoreError::NoCursor => CoreError::NoCursor => REFUSED,
        CoreError::HydrationIncomplete => CoreError::HydrationIncomplete => REFUSED,
        CoreError::NoCatalog => CoreError::NoCatalog => REFUSED,
        CoreError::ReadingHandle => CoreError::ReadingHandle => REFUSED,
        CoreError::OpenedToRead => CoreError::OpenedToRead => REFUSED,
        CoreError::WrongSchema { .. } => CoreError::WrongSchema { path: text(), reason: text(), unsent: None, folder: None, release: None } => REFUSED,
        CoreError::StoreDamaged { .. } => CoreError::StoreDamaged { path: text(), reason: text(), unsent: None, set_aside_stopped: false } => REFUSED,
        CoreError::UnsentDiffers { .. } => CoreError::UnsentDiffers { path: text(), unsent: None } => REFUSED,
        CoreError::CopyExpired { .. } => CoreError::expired("x") => ENDS,
        CoreError::StreamIncomplete { .. } => CoreError::StreamIncomplete { reason: text(), server: None } => ENDS,
        CoreError::WrongServer { .. } => CoreError::WrongServer { expected: text(), got: text() } => REFUSED,
        CoreError::BytesAbsent { .. } => CoreError::BytesAbsent { hash: text(), reason: text() } => REFUSED,
        CoreError::NoRoom { .. } => CoreError::NoRoom { hash: text(), size: 1, free: 0 } => REFUSED,
        CoreError::ContractMismatch { .. } => CoreError::ContractMismatch { origin: text(), served: None, expected: 1, status: None, write_sent: false, refusal: ContractRefusal::Unread } => ENDS,
        CoreError::ServerTooOld { .. } => CoreError::ServerTooOld { served: text(), oldest: text() } => REFUSED,
        CoreError::Canceled => CoreError::Canceled => STOPPED,
        CoreError::FirstSyncWaiting => CoreError::FirstSyncWaiting => REFUSED,
        CoreError::SyncPaused => CoreError::SyncPaused => REFUSED,
        CoreError::Invalid(_) => CoreError::Invalid(text()) => REFUSED,
        CoreError::NotAnswerable(_) => CoreError::NotAnswerable(text()) => REFUSED,
        CoreError::Fault(_) => CoreError::Fault(text()) => REFUSED,
    };
    // The variants whose cause or status changes the answer.
    rows.extend([
        (renewal(server(503)), RENEWAL_FOR_NOW),
        (renewal(CoreError::StorageFull(text())), RENEWAL_FOR_NOW),
        (renewal(CoreError::SignedOut { origin: text() }), ENDS),
        (renewal(CoreError::NoKeychain(text())), ENDS),
        (renewal(CoreError::Invalid(text())), ENDS),
        (
            renewal(renewal(CoreError::Network(text()))),
            RENEWAL_FOR_NOW,
        ),
        (server(400), REFUSED),
        (server(408), UNANSWERED),
        (server(413), TOO_BIG),
        (server(429), UNANSWERED),
    ]);
    rows
}

#[test]
fn each_place_that_judges_an_error_decides_every_one_of_them() {
    for (error, expected) in rows() {
        let found = Decided {
            drain: ends_the_drain(&error),
            pass: ends_the_pass(&error),
            settling: ends_the_settling(&error),
            lookup: match failed(error.clone()) {
                Failed::Fatal(_) => Lookup::Fatal,
                Failed::Unanswered(_) => Lookup::Unanswered,
                Failed::Refused(false) => Lookup::Refused,
                Failed::Refused(true) => Lookup::RefusedTooBig,
            },
        };
        assert_eq!(found, expected, "{error:?}");
    }
}

/// A request's own failure ends the pass where it ends the drain or the caller stopped it.
#[test]
fn a_pass_ends_where_the_drain_does_and_at_a_stop() {
    for (error, _) in rows() {
        assert_eq!(
            ends_the_pass(&error),
            ends_the_drain(&error) || error == CoreError::Canceled,
            "{error:?}"
        );
    }
}
