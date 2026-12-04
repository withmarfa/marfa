use std::time::Duration;

use napi_derive::napi;

/// Recorded operation answers; an absent error means the call succeeded.
#[napi(object)]
pub struct ReentryAnswers {
    pub hydration_error: Option<String>,
    pub catch_up_error: Option<String>,
}

#[napi]
pub struct ReentryProbe {
    inner: marfa_core::ReentryProbe,
}

#[napi]
impl ReentryProbe {
    /// Null until the engine has called the listener.
    #[napi]
    pub fn answers(&self) -> Option<ReentryAnswers> {
        self.inner.answers().map(|answers| ReentryAnswers {
            hydration_error: answers
                .hydration
                .err()
                .map(|error| super::describe(&error).0),
            catch_up_error: answers
                .catch_up
                .err()
                .map(|error| super::describe(&error).0),
        })
    }

    #[napi]
    pub fn stop(&self) {
        self.inner.stop();
    }
}

/// Registers a listener that attempts hydration and catch-up on the engine's dispatcher thread, where a synchronous binding calls back.
#[napi(namespace = "testHooks")]
pub fn probe_reentry(env: napi::Env, core: &super::MarfaCore) -> napi::Result<ReentryProbe> {
    Ok(ReentryProbe {
        inner: core
            .inner
            .probe_watch_reentry()
            .map_err(|error| super::failure(env, error))?,
    })
}

/// A folder's settings change, which the module offers no other way.
#[napi(namespace = "testHooks")]
pub fn change_folder(
    env: napi::Env,
    core: &super::MarfaCore,
    id: String,
    changes: serde_json::Value,
    version: i64,
) -> napi::Result<()> {
    let changes = changes.as_object().cloned().unwrap_or_default();
    core.inner
        .change_folder(&id, &changes, version, None)
        .map(drop)
        .map_err(|error| super::failure(env, error))
}

/// A wait the engine has asked the test clock for.
#[napi(object)]
pub struct ClockWait {
    /// What the engine asked to wait, in milliseconds.
    pub asked_ms: f64,
    /// How many milliseconds the clock has yet to be advanced by, or null for a wait too long to add to the clock.
    pub left_ms: Option<f64>,
}

/// Makes the engine wait at `point` the next time it reaches it, until `release`.
#[napi(namespace = "testHooks")]
pub fn hold(point: String) {
    marfa_core::fault::arm(&point);
}

/// Makes the engine fail at `point` each time it reaches it, until `fail` is called with false.
#[napi(namespace = "testHooks")]
pub fn fail(point: String, on: Option<bool>) {
    marfa_core::fault::set_failing(&point, on.unwrap_or(true));
}

/// Lets go of what waits at `point`, and stops holding it.
#[napi(namespace = "testHooks")]
pub fn release(point: String) {
    marfa_core::fault::release(&point);
}

/// Enables or disables reach counters, without resetting their values.
#[napi(namespace = "testHooks")]
pub fn observe(on: bool) {
    marfa_core::fault::observe(on);
}

/// How many times the engine has reached `point` while observing.
#[napi(namespace = "testHooks")]
pub fn reached(point: String) -> u32 {
    u32::try_from(marfa_core::fault::reached(&point)).unwrap_or(u32::MAX)
}

/// How many calls wait at `point` now.
#[napi(namespace = "testHooks")]
pub fn waiting(point: String) -> u32 {
    u32::try_from(marfa_core::fault::waiting(&point)).unwrap_or(u32::MAX)
}

/// Sets the clock the engine waits by to one that moves only where `advance` moves it, or goes back to the system clock.
#[napi(namespace = "testClock")]
pub fn manual(on: Option<bool>) {
    marfa_core::clock::set_manual(on.unwrap_or(true));
}

/// Moves the manual clock forward by `ms` milliseconds and ends the waits it reaches.
#[napi(namespace = "testClock")]
pub fn advance(ms: f64) -> napi::Result<()> {
    if !ms.is_finite() || ms < 0.0 {
        return Err(napi::Error::new(
            napi::Status::InvalidArg,
            "the clock moves forward by a number of milliseconds, not back",
        ));
    }
    marfa_core::clock::advance(Duration::from_secs_f64(ms / 1000.0));
    Ok(())
}

/// The waits asked of the manual clock that it has not reached, in the order they were asked.
#[napi(namespace = "testClock")]
pub fn waits() -> Vec<ClockWait> {
    marfa_core::clock::waits()
        .into_iter()
        .map(|wait| ClockWait {
            asked_ms: wait.asked.as_secs_f64() * 1000.0,
            left_ms: wait.left.map(|left| left.as_secs_f64() * 1000.0),
        })
        .collect()
}
