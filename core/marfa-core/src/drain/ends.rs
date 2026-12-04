// How far an error met while draining reaches. Every place that goes on past some errors and not others answers from `ends`.

use crate::error::CoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ends {
    // The copy, the credential, the server or the disk has changed.
    Drain,
    // The caller's stop.
    Stopped,
    // Another program holds the store, which no write is to blame for.
    BusyStore,
    // Ends the drain where it is met sending, and is counted against the write where met taking its answer.
    StoreFault,
    // A renewal that failed for now: a request that met it went unanswered.
    RenewalForNow,
    Nothing,
}

pub(super) fn ends(error: &CoreError) -> Ends {
    match error {
        CoreError::RenewalFailed(_) if error.is_environmental() => Ends::RenewalForNow,
        CoreError::RenewalFailed(_)
        | CoreError::Redirected { .. }
        | CoreError::ContractMismatch { .. }
        | CoreError::SignedOut { .. }
        | CoreError::NoKeychain(_)
        | CoreError::StorageFull(_)
        | CoreError::CopyExpired { .. }
        | CoreError::StreamIncomplete { .. } => Ends::Drain,
        CoreError::Canceled => Ends::Stopped,
        CoreError::StoreBusy(_) => Ends::BusyStore,
        CoreError::Store(_) => Ends::StoreFault,
        _ => Ends::Nothing,
    }
}

// Whether a failed request ends the drain, as an error, rather than leaving its write for the next pass.
pub(crate) fn ends_the_drain(error: &CoreError) -> bool {
    ends(error) == Ends::Drain
}

// Whether a failure cannot be gone past. Any other stays with the read it met.
pub(super) fn ends_the_pass(error: &CoreError) -> bool {
    matches!(ends(error), Ends::Drain | Ends::Stopped)
}

// Whether a failure to take an answer ends the drain rather than being counted against the write.
pub(super) fn ends_taking_an_answer(error: &CoreError) -> bool {
    !matches!(ends(error), Ends::StoreFault | Ends::Nothing)
}
