use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use super::ask_unless_stopped;
use crate::error::CoreError;
use crate::http::{Http, Stage};
use crate::lock::Handle;
use crate::reach::{self, Context};
use crate::store;
use crate::{Core, Result};

/// Nothing is sent while the instance is unconfirmed. A reading handle refuses another instance without expiring the copy; the writer expires it on its next call.
pub(crate) fn refuse_another_instance(core: &Core, http: &Http) -> Result<Http> {
    refuse_another_instance_until(core, http, &crate::NEVER_STOPPED)
}

pub(crate) fn refuse_an_old_server(http: &Http, stop: &AtomicBool) -> Result<crate::http::Served> {
    ask_unless_stopped(stop, http, Http::served)
}

/// The instance may change during credential renewal: before each attempt the
/// root is read and the copy's generation and instance are checked.
pub(crate) fn confirm_each_attempt<'a>(
    core: &'a Core,
    http: &'a Http,
) -> impl Fn(Stage) -> Result<()> + 'a {
    move |stage| match stage {
        Stage::Attempt => {
            let Some(generation) = held_generation(core)? else {
                return Ok(());
            };
            confirm_served(core, &http.served()?, generation)
        }
        Stage::Renewal => Ok(()),
    }
}

/// The copy's generation and instance are checked, and any expiry written, on the calling thread once the request returns.
pub(crate) fn item_checked_unless_stopped(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    id: &str,
) -> Result<Option<crate::wire::WireItemWithMetadata>> {
    let id = id.to_string();
    let Some(generation) = held_generation(core)? else {
        return ask_unless_stopped(stop, http, move |http| http.item_checked(&id, None));
    };
    let held = store::meta_get(&*core.conn()?, store::META_INSTANCE_ID)?.unwrap_or_default();
    let last = Arc::new(Mutex::new(None));
    let seen = Arc::clone(&last);
    let asked = ask_unless_stopped(stop, http, move |http| {
        let before = |stage: Stage| match stage {
            Stage::Attempt => {
                let served = http.served()?;
                let same = served.instance_id == held;
                if let Ok(mut last) = seen.lock() {
                    *last = Some(served);
                }
                if same {
                    Ok(())
                } else {
                    Err(CoreError::expired(crate::http::INSTANCE_CHANGED))
                }
            }
            Stage::Renewal => Ok(()),
        };
        http.item_checked(&id, Some(&before))
    });
    if matches!(asked, Err(CoreError::Canceled)) {
        return asked;
    }
    let served = last.lock().ok().and_then(|mut last| last.take());
    if let Some(served) = served {
        confirm_served(core, &served, generation)?;
    }
    asked
}

pub(crate) fn refuse_another_instance_until(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
) -> Result<Http> {
    let Some(generation) = held_generation(core)? else {
        return Ok(http.clone());
    };
    let served = ask_unless_stopped(stop, http, Http::served)?;
    confirm_served(core, &served, generation)?;
    let confirmed = match http.confirmation() {
        Some(_) => http.clone(),
        None => http.confirming(&crate::http::Confirmation::new(&served.instance_id)),
    };
    confirmed.admit(&served.instance_id)?;
    Ok(confirmed)
}

fn held_generation(core: &Core) -> Result<Option<u64>> {
    let conn = core.conn()?;
    if store::meta_get(&conn, store::META_INSTANCE_ID)?.is_none() {
        return Ok(None);
    }
    reach::generation(&conn).map(Some)
}

fn confirm_served(core: &Core, served: &crate::http::Served, generation: u64) -> Result<()> {
    same_instance(core, &served.instance_id, generation)?;
    match core.handle() {
        Handle::Writer => store::note_request_limit(&*core.conn()?, served.max_request_bytes),
        Handle::Reader => Ok(()),
    }
}

pub(crate) fn naming_instance(core: &Core, http: &Http) -> Result<(Http, u64)> {
    let conn = core.conn()?;
    let generation = reach::generation(&conn)?;
    let named = match store::meta_get(&conn, store::META_INSTANCE_ID)? {
        Some(instance) if !instance.is_empty() => match http.confirmation() {
            Some(_) => http.naming(&instance),
            None => http
                .naming(&instance)
                .confirming(&crate::http::Confirmation::new(&instance)),
        },
        _ => http.clone(),
    };
    Ok((named, generation))
}

/// A copy hydrated again since `generation` is left as it is.
pub(crate) fn expire_for_another_instance(
    tx: &rusqlite::Transaction<'_>,
    generation: u64,
    server: Option<Box<crate::error::ServerAnswer>>,
) -> Result<CoreError> {
    if reach::generation(tx)? != generation {
        return Ok(CoreError::StreamIncomplete {
            reason: "local_copy_changed".into(),
            server,
        });
    }
    reach::expire_for_another_instance(tx)?;
    Ok(CoreError::CopyExpired {
        reason: crate::http::INSTANCE_CHANGED.into(),
        server,
    })
}

pub(crate) fn write_naming_instance<T>(
    core: &Core,
    http: &Http,
    write: impl FnOnce(&Http) -> Result<T>,
) -> Result<T> {
    let (named, generation) = naming_instance(core, http)?;
    expiring_for_another_instance(core, generation, write(&named))
}

pub(crate) fn expiring_for_another_instance<T>(
    core: &Core,
    generation: u64,
    result: Result<T>,
) -> Result<T> {
    match result {
        Err(CoreError::CopyExpired { reason, server })
            if reason == crate::http::INSTANCE_CHANGED && core.handle() == Handle::Writer =>
        {
            let mut conn = core.conn()?;
            let tx = conn.transaction()?;
            let error = expire_for_another_instance(&tx, generation, server)?;
            tx.commit()?;
            Err(error)
        }
        other => other,
    }
}

pub(crate) fn read_confirming<T>(
    core: &Core,
    http: &Http,
    read: impl FnOnce(&Http) -> Result<T>,
) -> Result<T> {
    let (instance, generation) = {
        let conn = core.conn()?;
        (
            store::meta_get(&conn, store::META_INSTANCE_ID)?.filter(|held| !held.is_empty()),
            reach::generation(&conn)?,
        )
    };
    let Some(instance) = instance else {
        return read(http);
    };
    let confirmed = http.confirming(&crate::http::Confirmation::new(&instance));
    expiring_for_another_instance(core, generation, read(&confirmed))
}

fn same_instance(core: &Core, served: &str, generation: u64) -> Result<()> {
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    if reach::generation(&tx)? != generation {
        return Err(Context::changed());
    }
    let held = store::meta_get(&tx, store::META_INSTANCE_ID)?;
    if held.as_deref() == Some(served) {
        if core.handle() == Handle::Writer && store::another_instance_answered(&tx)? {
            store::meta_delete(&tx, store::META_ANOTHER_INSTANCE)?;
            tx.commit()?;
        }
        return Ok(());
    }
    if core.handle() == Handle::Writer {
        reach::expire_for_another_instance(&tx)?;
        tx.commit()?;
    }
    Err(CoreError::expired(crate::http::INSTANCE_CHANGED))
}
