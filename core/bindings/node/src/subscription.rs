use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use napi::bindgen_prelude::*;
use napi::threadsafe_function::{ThreadsafeCallContext, ThreadsafeFunctionCallMode};
use napi_derive::napi;

use crate::{DrainReport, error_value, report_of};

/// What a held stream changed in the copy, what became of the server, or what became of the queue it drained then, told apart by `kind`; and, from a watch only, a save or a failure.
#[napi(discriminant = "kind", discriminant_case = "camelCase")]
pub enum Change {
    /// An event the stream applied, by the event's type, with the item or edge it was about.
    Applied {
        event: String,
        item_id: Option<String>,
        edge_id: Option<String>,
        cursor: String,
    },
    /// A stream it opened read a catalog that differs from the one held.
    CatalogChanged { cursor: String },
    /// No stream can be had, for `reason`; told once until one is had again.
    ServerUnreachable { reason: String, cursor: String },
    /// A stream is had again.
    /// Where a drain has work queued, the follow drains once and tells `queueDrained` or `queueNotDrained`.
    ServerReachable { cursor: String },
    /// The queue was drained once a stream was had again, and what that drain did, as `drain` returns it.
    QueueDrained { report: DrainReport, cursor: String },
    /// The drain started once a stream was had again ended with an error: `code` is the same word a thrown error carries, and `reason` its message.
    /// The answers it had recorded stay recorded.
    QueueNotDrained {
        code: String,
        reason: String,
        cursor: String,
    },
    /// Told by a watch of a reading handle: another process saved to the store, which now has this data version.
    Saved { data_version: i64, cursor: String },
    /// Told by a watch, once, when what feeds it fails: `code` is the same word a thrown error carries, and `reason` its message.
    /// A follow that failed holds no stream until the next hydration or catch-up; a reading handle's reads go on, and the first that works is told as `saved`.
    WatchFailed {
        code: String,
        reason: String,
        cursor: String,
    },
    /// The follow finished filling this table or found it over the cap.
    TableFilled {
        item_id: String,
        table: String,
        cursor: String,
    },
}

impl From<&marfa_core::Change> for Change {
    fn from(change: &marfa_core::Change) -> Self {
        let cursor = change.cursor.clone();
        match &change.event {
            marfa_core::ChangeEvent::Applied(event) => Change::Applied {
                event: event.clone(),
                item_id: change.item_id.clone(),
                edge_id: change.edge_id.clone(),
                cursor,
            },
            marfa_core::ChangeEvent::CatalogChanged => Change::CatalogChanged { cursor },
            marfa_core::ChangeEvent::ServerUnreachable(reason) => Change::ServerUnreachable {
                reason: reason.to_string(),
                cursor,
            },
            marfa_core::ChangeEvent::ServerReachable => Change::ServerReachable { cursor },
            marfa_core::ChangeEvent::QueueDrained(report) => match report_of(report.clone()) {
                Ok(report) => Change::QueueDrained { report, cursor },
                Err(error) => not_drained(&error, cursor),
            },
            marfa_core::ChangeEvent::QueueNotDrained(error) => not_drained(error, cursor),
            marfa_core::ChangeEvent::Saved(data_version) => Change::Saved {
                data_version: *data_version,
                cursor,
            },
            marfa_core::ChangeEvent::WatchFailed(error) => Change::WatchFailed {
                code: error.code().to_string(),
                reason: error.to_string(),
                cursor,
            },
            marfa_core::ChangeEvent::TableFilled(table) => Change::TableFilled {
                item_id: change.item_id.clone().unwrap_or_default(),
                table: table.clone(),
                cursor,
            },
        }
    }
}

fn not_drained(error: &marfa_core::CoreError, cursor: String) -> Change {
    Change::QueueNotDrained {
        code: error.code().to_string(),
        reason: error.to_string(),
        cursor,
    }
}

pub(crate) enum Told {
    Change(Change),
    End(Option<marfa_core::CoreError>),
}

/// A held stream or a place in a store's watch, stopped by `stop` or by being collected.
/// A follow ends within a quarter second of either, and `onEnd` is called once it has.
#[napi]
pub struct Subscription {
    pub(crate) ending: Ending,
}

pub(crate) enum Ending {
    Flag(Arc<AtomicBool>),
    Listening(Arc<marfa_core::Listening>),
}

#[napi]
impl Subscription {
    #[napi]
    pub fn stop(&self) {
        match &self.ending {
            Ending::Flag(stop) => stop.store(true, Ordering::Relaxed),
            Ending::Listening(listening) => listening.stop(),
        }
    }
}

/// The follow's thread holds the core, and with it the writer's claim on the store, so a subscription nobody holds any more must end it.
impl Drop for Subscription {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Both callbacks of a listener on one queue, so `onEnd` runs after every `onChange` sent before it; two would keep no order between them.
pub(crate) fn told_by(
    env: Env,
    on_change: Function<Change, ()>,
    on_end: Function<Option<Unknown<'static>>, ()>,
    stop: impl Fn() + Send + 'static,
) -> Result<impl Fn(Told) + Send + Sync + 'static> {
    let on_change = on_change.create_ref()?;
    let on_end = on_end.create_ref()?;
    let mut threw: Option<String> = None;
    let tell = env
        .create_function_from_closure::<(), (), _>("listener", |_| Ok(()))?
        .build_threadsafe_function::<Told>()
        .callee_handled::<false>()
        .weak::<true>()
        .build_callback(move |context: ThreadsafeCallContext<Told>| {
            match context.value {
                Told::Change(change) => {
                    if threw.is_none()
                        && let Err(thrown) = on_change.borrow_back(&context.env)?.call(change)
                    {
                        threw = Some(thrown.reason);
                        stop();
                    }
                }
                Told::End(error) => {
                    let env = &context.env;
                    let error = match (threw.take(), error) {
                        (Some(thrown), _) => {
                            let mut made = env.create_error(Error::new(
                                napi::Status::GenericFailure,
                                format!("listener_threw: onChange threw {thrown}"),
                            ))?;
                            made.set_named_property("code", "listener_threw")?;
                            Some(made.into_unknown(env)?)
                        }
                        (None, Some(error)) => Some(error_value(env, &error)?),
                        (None, None) => None,
                    };
                    on_end.borrow_back(env)?.call(error)?;
                }
            }
            Ok(())
        })?;
    Ok(move |told| {
        tell.call(told, ThreadsafeFunctionCallMode::NonBlocking);
    })
}

/// Hands a watch's changes to the callbacks of an app.
pub(crate) struct Telling<F: Fn(Told) + Send + Sync>(pub(crate) F);

impl<F: Fn(Told) + Send + Sync> marfa_core::WatchListener for Telling<F> {
    fn changed(&self, change: &marfa_core::Change) {
        (self.0)(Told::Change(change.into()));
    }

    fn ended(&self, error: Option<marfa_core::CoreError>) {
        (self.0)(Told::End(error));
    }
}
