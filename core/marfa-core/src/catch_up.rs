mod beneath;
mod change;
mod confirm;
mod follow;
mod request;
mod stream_end;
mod take;

#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
mod catch_up_stream_tests;
#[cfg(test)]
mod divergence_tests;
#[cfg(test)]
mod follow_drain_tests;
#[cfg(test)]
mod follow_hydration_tests;
#[cfg(test)]
mod follow_look_tests;
#[cfg(test)]
mod follow_stream_tests;
#[cfg(test)]
mod follow_telling_tests;
#[cfg(test)]
mod instance_tests;
#[cfg(test)]
mod set_aside_tests;
#[cfg(test)]
mod skipped_tests;
#[cfg(test)]
mod synced_tests;
#[cfg(test)]
mod take_tests;
#[cfg(test)]
mod test_support;

use std::collections::HashSet;
use std::io::{self, BufReader};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::CoreError;
use crate::http::Http;
use crate::model::{CatchUpReport, SliceTier};
use crate::priority::inheriting;
use crate::reach::{self, Context};
use crate::read_only;
use crate::restored::{Heard, LogRead};
use crate::slice::SliceQuery;
use crate::sse::{Frame, Frames};
use crate::store;
use crate::{Core, Result};
use marfa_rules::catalog::Catalog;
use marfa_rules::wire::WireCatalog;

pub(crate) use beneath::settle_listed;
use beneath::{SETTLE_EVERY, may_owe, settle_beneath};
pub use change::{Change, ChangeEvent, FollowReport};
use confirm::expiring_for_another_instance;
pub(crate) use confirm::{
    confirm_each_attempt, expire_for_another_instance, item_checked_unless_stopped,
    naming_instance, read_confirming, refuse_an_old_server, refuse_another_instance,
    refuse_another_instance_until, write_naming_instance,
};
pub(crate) use follow::{FollowAs, Stream, follow};
pub(crate) use request::{Pending, ask_unless_stopped, refuse_if_stopped, unless_stopped};
pub(crate) use stream_end::{
    CATCHUP_TOO_OLD, RESTORED, credential_ended_the_stream, diverged, divergence, log_went_back,
    renew_for_ended_stream, resume_unchecked, stream_ended,
};
use take::{pinned_row, take, unexplained};

/// Openings in a row that take no event past the cursor before a read of the log gives up.
pub(crate) const IDLE_READS: usize = 3;
const FIRST_FRAME_WAIT: Duration = Duration::from_secs(15);
// The server budgets its head read at five seconds before announcing the cursor; this must outlast that.
const HEAD_WAIT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy)]
pub(crate) struct Pace {
    pub(crate) stop_poll: Duration,
    pub(crate) silence: Duration,
    /// Doubles to `reconnect_most`; a stream open at least that long resets it.
    pub(crate) reconnect_first: Duration,
    pub(crate) reconnect_most: Duration,
    pub(crate) synced_every: Duration,
    pub(crate) read_only_every: Duration,
    pub(crate) read_only_page: usize,
    /// How long a stream may send nothing before its first frame, and between frames after it, before the read gives up.
    pub(crate) first_frame: Duration,
    pub(crate) between_frames: Duration,
    /// How long one opening of a stream read to the log's head may last, whatever it sends.
    pub(crate) whole_stream: Duration,
    pub(crate) clock: &'static (dyn Fn() -> Instant + Sync),
}

impl std::fmt::Debug for Pace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pace")
            .field("stop_poll", &self.stop_poll)
            .field("silence", &self.silence)
            .field("reconnect_first", &self.reconnect_first)
            .field("reconnect_most", &self.reconnect_most)
            .field("synced_every", &self.synced_every)
            .finish_non_exhaustive()
    }
}

pub(crate) const PACE: Pace = Pace {
    stop_poll: Duration::from_millis(250),
    silence: Duration::from_secs(90),
    reconnect_first: Duration::from_secs(1),
    reconnect_most: Duration::from_secs(30),
    synced_every: Duration::from_secs(30),
    read_only_every: Duration::from_secs(15 * 60),
    read_only_page: 1_000,
    first_frame: FIRST_FRAME_WAIT,
    between_frames: HEAD_WAIT,
    whole_stream: Duration::from_secs(120),
    clock: &crate::clock::now,
};

struct Slice {
    types: Vec<String>,
    tier: SliceTier,
    whole: Vec<String>,
    query: Option<SliceQuery>,
}

fn start(core: &Core) -> Result<(Slice, String)> {
    let mut conn = core.conn()?;
    refuse_unless_current(&mut conn)?;
    start_build(&conn)
}

/// Asked before anything is sent, so the refusal is the same offline. An expired copy is not expired again: that would move its generation, and with it every call begun on the copy.
pub(crate) fn refuse_unless_current(conn: &mut rusqlite::Connection) -> Result<()> {
    if store::refilling(conn)? {
        return Err(CoreError::CopyExpired {
            reason: CATCHUP_TOO_OLD.into(),
            server: None,
        });
    }
    if !store::hydration_complete(conn)? {
        return Err(CoreError::HydrationIncomplete);
    }
    if !store::hydrated(conn)? {
        if store::holds_slice(conn)? {
            if !reach::expired(conn)? {
                let tx = conn.transaction()?;
                reach::expire(&tx)?;
                tx.commit()?;
            }
            return Err(reach::invalid());
        }
        return Err(CoreError::NoCursor);
    }
    Ok(())
}

fn start_build(conn: &rusqlite::Connection) -> Result<(Slice, String)> {
    let cursor = store::meta_get(conn, store::META_EVENT_CURSOR)?.ok_or_else(reach::invalid)?;
    reach::cursor(&cursor).ok_or_else(reach::invalid)?;
    let (types, tier) = store::slice(conn)?.ok_or_else(reach::invalid)?;
    let whole = store::whole_edge_types(conn)?;
    let query = store::slice_query(conn)?;
    Ok((
        Slice {
            types,
            tier,
            whole,
            query,
        },
        cursor,
    ))
}

/// `device/catch-up-query-catalog`: the expiry commits with the catalog, so a retry never finds the new catalog held and the copy left standing.
fn adopt(
    core: &Core,
    context: &Context,
    catalog: &WireCatalog,
    changed: &mut bool,
) -> Result<Catalog> {
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    context.same_copy(&tx)?;
    let reads = match store::slice_query(&tx)? {
        Some(query) => query.reads_status()?,
        None => false,
    };
    let before = reads
        .then(|| crate::catalog::load(&tx).map(|held| held.status_fields()))
        .transpose()?;
    #[cfg(debug_assertions)]
    crate::fault::gate("gate-catalog-adopt");
    let replaced = store::replace_catalog(&tx, catalog)?;
    let adopted = crate::catalog::load(&tx)?;
    let expired = match before {
        Some(before) if before != adopted.status_fields() => {
            #[cfg(debug_assertions)]
            crate::fault::hold(|| format!("catalog-adopt-expiring:{core:p}"));
            Some(context.expire_in(&tx, crate::model::HydrateRestart::CatalogChanged.as_str())?)
        }
        _ => None,
    };
    tx.commit()?;
    *changed |= replaced.is_changed();
    match expired {
        Some(expired) => Err(expired),
        None => Ok(adopted),
    }
}

pub(crate) fn whole_stream(core: &Core) -> Duration {
    match crate::fault::named("whole-stream").and_then(|millis| millis.parse().ok()) {
        Some(millis) => Duration::from_millis(millis),
        None => core.watch.follow_pace().whole_stream,
    }
}

/// The reading thread keeps the connection until the server's next keepalive or `bound`, after the frames are let go.
pub(crate) fn open(
    http: &Http,
    cursor: &str,
    fingerprint: Option<&str>,
    bound: Duration,
) -> Result<Receiver<io::Result<Frame>>> {
    // Every type the key reads, not the slice's alone: the server narrows a stream by a row's current type.
    let reader = http.open_events(Some(cursor), fingerprint, bound)?;
    let (sender, frames) = mpsc::sync_channel::<io::Result<Frame>>(256);
    thread::spawn(inheriting(move || {
        let mut frames = Frames::new(BufReader::new(reader));
        loop {
            match frames.next_frame() {
                Ok(Some(frame)) => {
                    if sender.send(Ok(frame)).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    let _ = sender.send(Err(error));
                    break;
                }
            }
        }
    }));
    Ok(frames)
}

/// What a stream resumed after an event the log no longer holds leaves to be asked about, found once before the copy goes past that event.
#[derive(Default)]
struct Gap {
    looked: bool,
    unshown: Vec<String>,
}

impl Gap {
    fn look(
        &mut self,
        core: &Core,
        context: &Context,
        http: &Http,
        stop: &AtomicBool,
        opening: &crate::restored::Opening,
    ) -> Result<()> {
        // A fill compares the whole copy itself.
        if !self.looked
            && !context.building()
            && opening.fingerprint().is_some()
            && !opening.proven()
        {
            self.unshown = crate::folder::unshown_by_log(core, http, stop)?;
        }
        self.looked = true;
        Ok(())
    }
}

/// Withheld frames are never sent, so the replay's marker is the only sign this reader is past them. Never moves the cursor back.
fn pass_withheld(
    core: &Core,
    context: &Context,
    held: &str,
    live: &crate::wire::EventPayload,
    gap: &Gap,
) -> Result<Option<String>> {
    let fingerprint = live.cursor_fingerprint.as_deref();
    let Some(live) = live.cursor.as_deref() else {
        return Ok(None);
    };
    let (Ok(reached), Ok(have)) = (live.parse::<u64>(), held.parse::<u64>()) else {
        return Ok(None);
    };
    if reached <= have {
        return Ok(None);
    }
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    context.same_copy(&tx)?;
    crate::folder::descents_unshown(&tx, &gap.unshown)?;
    store::set_cursor(&tx, live, fingerprint)?;
    tx.commit()?;
    Ok(Some(live.to_string()))
}

/// The head probe must not apply events or advance the copy's cursor.
pub(crate) fn last_carried(
    core: &Core,
    http: &Http,
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<Option<u64>> {
    let (context, cursor, fingerprint) = {
        let conn = core.conn()?;
        let context = Context::capture(&conn)?;
        let cursor =
            store::meta_get(&conn, store::META_EVENT_CURSOR)?.ok_or_else(reach::invalid)?;
        (context, cursor, store::cursor_fingerprint(&conn)?)
    };
    let carried = match head_of(&context, http, cursor, fingerprint, deadline, stop) {
        Err(error @ CoreError::CopyExpired { .. }) if restored(&error) => {
            Err(context.failed(core, error)?)
        }
        carried => carried,
    };
    expiring_for_another_instance(core, context.generation, carried)
}

/// `device/expire-log-went-back`, and a log the head probe finds behind the cursor.
pub(crate) fn restored(error: &CoreError) -> bool {
    matches!(error, CoreError::CopyExpired { reason, .. }
        if divergence(reason) == Some(crate::model::HydrateRestart::HeadPastLog))
}

fn head_of(
    context: &Context,
    http: &Http,
    cursor: String,
    fingerprint: Option<String>,
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<Option<u64>> {
    let bound = deadline.saturating_duration_since(Instant::now());
    let sent = fingerprint.is_some();
    let held = cursor.clone();
    let frames = ask_unless_stopped(stop, &context.http(http), move |http| {
        open(http, &cursor, fingerprint.as_deref(), bound)
    })?;
    let unended = |reason: &str| CoreError::StreamIncomplete {
        reason: reason.into(),
        server: None,
    };
    let mut head = None;
    let mut last = None;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let frame = match next_frame(&frames, left, stop)? {
            Ok(Ok(frame)) => frame,
            Ok(Err(error)) => return Err(CoreError::Network(error.to_string())),
            Err(_) => return Err(unended("read_failed")),
        };
        let Frame::Event { id, name, data } = frame else {
            continue;
        };
        let payload = reach::event_payload(name.as_deref(), id.as_deref(), &data)?;
        let kind = name.as_deref().unwrap_or(&payload.event_type);
        if let Some(reason) =
            diverged(kind, &payload, &held).filter(|reason| reason.ends_with(RESTORED))
        {
            return Err(CoreError::expired(reason));
        }
        match (kind, id, head) {
            ("stream_cursor", None, None) if sent && payload.resume_checked.is_none() => {
                return Err(resume_unchecked());
            }
            ("stream_cursor", None, None) => head = Some(context.marker(&payload, kind)?),
            ("stream_live", None, Some(head)) => {
                let live = context.marker(&payload, kind)?;
                return if live < head || last.is_some_and(|last| last > live) {
                    Err(reach::invalid())
                } else {
                    Ok(last)
                };
            }
            ("stream_cursor" | "stream_live", _, _) => return Err(reach::invalid()),
            (_, Some(id), Some(_)) => {
                last = Some(reach::cursor(&id).ok_or_else(reach::invalid)?);
            }
            (kind, _, _) => return Err(unended(kind)),
        }
    }
}

pub(crate) fn next_frame<T>(
    frames: &Receiver<T>,
    wait: Duration,
    stop: &AtomicBool,
) -> Result<std::result::Result<T, RecvTimeoutError>> {
    let started = Instant::now();
    loop {
        refuse_if_stopped(stop)?;
        let left = wait.saturating_sub(started.elapsed());
        match frames.recv_timeout(left.min(PACE.stop_poll)) {
            Err(RecvTimeoutError::Timeout) if !left.is_zero() => {}
            other => {
                refuse_if_stopped(stop)?;
                return Ok(other);
            }
        }
    }
}

/// `catalog_changed` is set on success and on failure alike: the catalog a
/// catch-up commits stays committed whatever ends it.
pub(crate) fn catch_up(
    core: &Core,
    http: &Http,
    idle: Duration,
    stop: &AtomicBool,
    catalog_changed: &mut bool,
) -> Result<CatchUpReport> {
    refuse_if_stopped(stop)?;
    start(core)?;
    let _log = core.long_log()?;
    let served = refuse_an_old_server(http, stop)?;
    let tables_before = store::last_table_change(&*core.conn()?)?;
    let context = Context::capture(&*core.conn()?)?;
    let scoped = context.http(http);
    let result = scoped
        .admit(&served.instance_id)
        .and_then(|()| replay_build(core, &scoped, &context, idle, stop, catalog_changed))
        .map_err(|error| context.failed(core, error).unwrap_or_else(|error| error));
    let mut report = unless_stopped(result, stop)?;
    mark_synced_if_same(core, &context)?;
    read_only::refresh(
        core,
        &context,
        &scoped,
        stop,
        &PACE,
        &mut report.read_only_held,
    )
    .or_else(read_only::contained)
    .map_err(|error| context.failed(core, error).unwrap_or_else(|error| error))?;
    report.tables = crate::tables::fill_after_events(core, &context, stop)?;
    report.changed_tables = crate::tables::ChangedTable::of(
        store::tables_changed_since(&*core.conn()?, tables_before, usize::MAX)?.unwrap_or_default(),
    );
    Ok(report)
}

/// `folder-setup/restored-checked-before-send`: the restore checks a catch-up makes, when its stream opens and at the log's head, taking no event. A copy that cannot catch up is left to the catch-up.
pub(crate) fn restore_checked(core: &Core, http: &Http, stop: &AtomicBool) -> Result<()> {
    refuse_if_stopped(stop)?;
    let Ok((_, cursor)) = start(core) else {
        return Ok(());
    };
    let served = refuse_an_old_server(http, stop)?;
    let context = Context::capture(&*core.conn()?)?;
    let scoped = context.http(http);
    scoped
        .admit(&served.instance_id)
        .and_then(|()| probe(core, &scoped, &cursor, stop))
        .map_err(|error| context.failed(core, error).unwrap_or_else(|error| error))
}

/// Past this many answered writes no event has shown, the check reads the events themselves in place of each written row.
const ROWS_READ_ALONE: usize = 10;

fn no_new_event(bound: Duration) -> CoreError {
    CoreError::Network(format!(
        "the event stream brought no new event in {IDLE_READS} openings of {} seconds each",
        bound.as_secs()
    ))
}

fn probe(core: &Core, http: &Http, cursor: &str, stop: &AtomicBool) -> Result<()> {
    let reads_events = store::restored::unseen_count(&*core.conn()?)? > ROWS_READ_ALONE;
    let bound = whole_stream(core);
    let mut shown = HashSet::new();
    let mut reached: Option<store::LogProgress> = None;
    let mut idle_reads = 0;
    let mut opening = 'openings: loop {
        let mut opening = match &reached {
            Some(reached) => {
                let (from, fingerprint, anchor) = reached.reading();
                crate::restored::Opening::compared(&from, fingerprint, anchor)?
            }
            None => crate::restored::Opening::read(&*core.conn()?, cursor, true)?,
        };
        let frames = open(http, &opening.from(), opening.fingerprint(), bound)?;
        let (mut connected, mut head, mut took) = (false, false, false);
        loop {
            let wait = if connected {
                HEAD_WAIT
            } else {
                FIRST_FRAME_WAIT
            };
            let ended = match next_frame(&frames, wait, stop)? {
                Ok(Ok(Frame::Event { id, name, data })) => {
                    connected = true;
                    let payload = reach::event_payload(name.as_deref(), id.as_deref(), &data)?;
                    let kind = name.as_deref().unwrap_or(&payload.event_type);
                    match opening.heard(kind, id.as_deref(), &payload) {
                        Heard::Went(reason) => return Err(CoreError::expired(reason)),
                        Heard::Unchecked => return Err(resume_unchecked()),
                        // The log no longer holds the anchor, which the catch-up's fill compares instead.
                        Heard::AgedOut => break 'openings opening,
                        Heard::Take if reads_events && id.is_some() => {
                            let conn = core.conn()?;
                            let life = store::restored::life_before(&conn, kind, &payload)?;
                            let receipts =
                                store::restored::shown_by(&conn, kind, &payload, life.as_deref())?;
                            shown.extend(receipts.into_iter().map(|receipt| receipt.write_id));
                            reached = id.map(|id| store::LogProgress::at(id, kind, &payload));
                            took = true;
                            continue;
                        }
                        Heard::Take | Heard::Again => {}
                    }
                    let from = reached.as_ref().map_or(cursor, |reached| &reached.cursor);
                    if let Some(reason) = diverged(kind, &payload, from) {
                        if divergence(&reason) == Some(crate::model::HydrateRestart::HeadPastLog) {
                            return Err(CoreError::expired(reason));
                        }
                        break 'openings opening;
                    }
                    head |= kind == "stream_cursor";
                    if kind == "stream_live" || (head && opening.settled() && !reads_events) {
                        break 'openings opening;
                    }
                    continue;
                }
                Ok(Ok(Frame::Comment(_))) => {
                    connected = true;
                    continue;
                }
                Ok(Err(error)) => Some(error),
                Err(_) => None,
            };
            idle_reads = if took { 0 } else { idle_reads + 1 };
            if ended.as_ref().is_some_and(past_its_bound) {
                if idle_reads == IDLE_READS {
                    return Err(no_new_event(bound));
                }
            } else if !(head && opening.settled()) {
                return Err(CoreError::Network(match ended {
                    Some(error) => error.to_string(),
                    None => "the event stream ended before its head".into(),
                }));
            } else if idle_reads > 0 {
                // The rows whose events a broken stream did not bring are read alone.
                break 'openings opening;
            }
            continue 'openings;
        }
    };
    let read = LogRead::Looked {
        shown,
        marks: reads_events,
    };
    crate::restored::went_back(core, http, stop, &mut opening, &read)
}

/// A copy replaced while the pull ran was not the one it brought up to date,
/// so it keeps whatever its own pulls recorded.
fn mark_synced_if_same(core: &Core, context: &Context) -> Result<()> {
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    if context.same_copy(&tx).is_ok() {
        store::mark_synced(&tx)?;
        tx.commit()?;
    }
    Ok(())
}

/// However it ends, the cursor the replay deferred past skipped events is
/// committed first, so only a crash leaves it behind the last event taken.
pub(crate) fn replay_build(
    core: &Core,
    http: &Http,
    context: &Context,
    idle: Duration,
    stop: &AtomicBool,
    catalog_changed: &mut bool,
) -> Result<CatchUpReport> {
    let mut behind = Behind::default();
    let result = replay(
        core,
        http,
        context,
        idle,
        stop,
        catalog_changed,
        &mut behind,
    );
    // A stop must not keep the commit from being made.
    let flushed = commit_cursor(core, context, &mut behind, &AtomicBool::new(false));
    match result {
        Ok(report) => flushed.map(|()| report),
        Err(error) => Err(error),
    }
}

fn replay(
    core: &Core,
    http: &Http,
    context: &Context,
    idle: Duration,
    stop: &AtomicBool,
    catalog_changed: &mut bool,
    behind: &mut Behind,
) -> Result<CatchUpReport> {
    crate::busy::transaction(core, context, stop, crate::tables::forget_reread)?;
    let (slice, cursor) = start_build(&*core.conn()?)?;
    let catalog = ask_unless_stopped(stop, http, Http::catalog)?;
    refuse_if_stopped(stop)?;
    let mut catalog = adopt(core, context, &catalog, catalog_changed)?;
    let mut opening = crate::restored::Opening::read(&*core.conn()?, &cursor, !context.building())?;
    let mut unchecked = false;
    let mut gap = Gap::default();
    let bound = whole_stream(core);
    let mut frames = open(http, &opening.from(), opening.fingerprint(), bound)?;
    let mut opened_under = http.authorization();
    refuse_if_stopped(stop)?;
    // So a type the server will not describe costs one read of the catalog
    // rather than one for every event naming it.
    let mut refreshed = HashSet::new();

    let mut report = CatchUpReport {
        applied: 0,
        skipped: 0,
        read_only_held: 0,
        cursor: cursor.clone(),
        catalog_changed: false,
        tables: crate::tables::FillReport::default(),
        changed_tables: Vec::new(),
    };
    let mut reached_head = false;
    let mut head: Option<u64> = None;
    let mut greatest = reach::cursor(&cursor).ok_or_else(reach::invalid)?;
    let mut connected = false;
    let mut prologue_seen = false;
    let mut unsettled = 0;
    // A stream that ends again before an event is not renewed for again.
    let mut renewed_at: Option<String> = None;
    let (mut idle_reads, mut opened_at) = (0, cursor.clone());
    loop {
        let wait = if prologue_seen {
            idle
        } else if connected {
            HEAD_WAIT
        } else {
            FIRST_FRAME_WAIT
        };
        let frame = match next_frame(&frames, wait, stop)? {
            Ok(Ok(frame)) => frame,
            Ok(Err(error)) if past_its_bound(&error) => {
                idle_reads = if report.cursor == opened_at {
                    idle_reads + 1
                } else {
                    0
                };
                if idle_reads == IDLE_READS {
                    return Err(no_new_event(bound));
                }
                commit_cursor(core, context, behind, stop)?;
                (opening, frames) = opened_again(core, context, http, &report.cursor, bound, stop)?;
                gap = Gap::default();
                opened_at.clone_from(&report.cursor);
                opened_under = http.authorization();
                head = None;
                connected = false;
                prologue_seen = false;
                continue;
            }
            Ok(Err(error)) => match error.kind() {
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock if connected => break,
                // Read again, the same stream says the same thing.
                io::ErrorKind::InvalidData => return Err(CoreError::Decoding(error.to_string())),
                _ => return Err(CoreError::Network(error.to_string())),
            },
            Err(RecvTimeoutError::Timeout) if connected => break,
            Err(RecvTimeoutError::Timeout) => {
                return Err(CoreError::Network("the event stream sent nothing".into()));
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match frame {
            Frame::Comment(_) => connected = true,
            Frame::Event { id, name, data } => {
                connected = true;
                prologue_seen = true;
                let payload = reach::event_payload(name.as_deref(), id.as_deref(), &data)?;
                let kind = name.as_deref().unwrap_or(&payload.event_type);
                match opening.heard(kind, id.as_deref(), &payload) {
                    Heard::Take => {}
                    Heard::Again => continue,
                    Heard::Went(reason) => return Err(CoreError::expired(reason)),
                    Heard::Unchecked => return Err(resume_unchecked()),
                    Heard::AgedOut => {
                        drop(frames);
                        crate::restored::forget_anchor(core)?;
                        return replay(core, http, context, idle, stop, catalog_changed, behind);
                    }
                }
                if let Some(reason) = diverged(kind, &payload, &report.cursor) {
                    return Err(CoreError::expired(reason));
                }
                match kind {
                    "reach_changed" => {
                        return Err(CoreError::CopyExpired {
                            reason: "reach_changed".into(),
                            server: None,
                        });
                    }
                    "stream_cursor" => {
                        if id.is_some() || head.is_some() {
                            return Err(reach::invalid());
                        }
                        head = Some(context.marker(&payload, kind)?);
                    }
                    "stream_live" => {
                        if id.is_some() {
                            return Err(reach::invalid());
                        }
                        let live = context.marker(&payload, kind)?;
                        if head.is_none_or(|head| live < head)
                            || live < greatest
                            || live < reach::cursor(&report.cursor).ok_or_else(reach::invalid)?
                        {
                            return Err(reach::invalid());
                        }
                        commit_cursor(core, context, behind, stop)?;
                        gap.look(core, context, http, stop, &opening)?;
                        if let Some(cursor) =
                            pass_withheld(core, context, &report.cursor, &payload, &gap)?
                        {
                            report.cursor = cursor;
                        }
                        settle_beneath(
                            core,
                            context,
                            http,
                            &catalog,
                            &slice,
                            stop,
                            &mut report.applied,
                        )?;
                        reached_head = true;
                        break;
                    }
                    "stream_incomplete" => {
                        let ended = stream_ended(&payload);
                        if !credential_ended_the_stream(&ended)
                            || renewed_at.as_deref() == Some(report.cursor.as_str())
                        {
                            return Err(ended);
                        }
                        commit_cursor(core, context, behind, stop)?;
                        renew_for_ended_stream(http, stop, opened_under, ended)?;
                        renewed_at = Some(report.cursor.clone());
                        (opening, frames) =
                            opened_again(core, context, http, &report.cursor, bound, stop)?;
                        gap = Gap::default();
                        opened_at.clone_from(&report.cursor);
                        opened_under = http.authorization();
                        head = None;
                        connected = false;
                        prologue_seen = false;
                    }
                    kind => {
                        let Some(id) = id else {
                            return Err(reach::invalid());
                        };
                        if head.is_none() || reach::cursor(&id).is_none() {
                            return Err(reach::invalid());
                        }
                        greatest = greatest.max(reach::cursor(&id).ok_or_else(reach::invalid)?);
                        let pinned = pinned_row(core, &payload)?;
                        while let Some(named) =
                            unexplained(&catalog, &slice, kind, &payload, &refreshed, pinned)
                        {
                            refreshed.insert(named);
                            let refreshed_catalog = http.catalog()?;
                            refuse_if_stopped(stop)?;
                            catalog = adopt(core, context, &refreshed_catalog, catalog_changed)?;
                        }
                        gap.look(core, context, http, stop, &opening)?;
                        if !unchecked && !context.building() {
                            store::restored::taking_unchecked(&*core.conn()?)?;
                            unchecked = true;
                        }
                        let taken = take(
                            core,
                            context,
                            &catalog,
                            &slice,
                            &id,
                            kind,
                            &payload,
                            &gap.unshown,
                            true,
                            stop,
                        )?;
                        gap.unshown.clear();
                        if taken.behind {
                            behind.last = Some(id.clone());
                            behind.fingerprint = payload.event_fingerprint.clone();
                            behind.print = Some(store::restored::event_print(kind, &payload));
                            behind.count += 1;
                            if behind.count >= SKIPPED_PER_COMMIT {
                                commit_cursor(core, context, behind, stop)?;
                            }
                        } else {
                            *behind = Behind::default();
                        }
                        if taken.change.is_some() {
                            report.applied += 1;
                        } else {
                            report.skipped += 1;
                            #[cfg(debug_assertions)]
                            if crate::fault::named("crash-after-skipped")
                                .is_some_and(|after| after == report.skipped.to_string())
                            {
                                std::process::abort();
                            }
                        }
                        report.cursor = id.clone();
                        unsettled += usize::from(may_owe(kind));
                        if unsettled >= SETTLE_EVERY {
                            unsettled = 0;
                            settle_beneath(
                                core,
                                context,
                                http,
                                &catalog,
                                &slice,
                                stop,
                                &mut report.applied,
                            )?;
                        }
                    }
                }
            }
        }
    }
    if !reached_head {
        return Err(CoreError::StreamIncomplete {
            reason: "read_failed".into(),
            server: None,
        });
    }
    // A fill compares what it set aside instead, and clears what any other
    // receipt names.
    if context.building() {
        store::restored::caught_up(&*core.conn()?, opening.opened())?;
    } else {
        crate::restored::went_back(core, http, stop, &mut opening, &LogRead::Taken)?;
    }
    report.catalog_changed = *catalog_changed;
    Ok(report)
}

fn opened_again(
    core: &Core,
    context: &Context,
    http: &Http,
    cursor: &str,
    bound: Duration,
    stop: &AtomicBool,
) -> Result<(crate::restored::Opening, Receiver<io::Result<Frame>>)> {
    let opening = crate::restored::Opening::read(&*core.conn()?, cursor, !context.building())?;
    let from = opening.from();
    let fingerprint = opening.fingerprint().map(str::to_string);
    let frames = ask_unless_stopped(stop, http, move |http| {
        open(http, &from, fingerprint.as_deref(), bound)
    })?;
    Ok((opening, frames))
}

// ureq 3.6 gives a body read past its limit as `ErrorKind::Other` around its own timeout (`Error::into_io`).
pub(crate) fn past_its_bound(error: &io::Error) -> bool {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<ureq::Error>())
        .is_some_and(|inner| matches!(inner, ureq::Error::Timeout(ureq::Timeout::RecvBody)))
}

const SKIPPED_PER_COMMIT: usize = 1_000;

#[derive(Default)]
struct Behind {
    last: Option<String>,
    fingerprint: Option<String>,
    print: Option<String>,
    count: usize,
}

fn commit_cursor(
    core: &Core,
    context: &Context,
    behind: &mut Behind,
    stop: &AtomicBool,
) -> Result<()> {
    if let Some(id) = behind.last.take() {
        let print = behind.print.take();
        let fingerprint = behind.fingerprint.take();
        crate::busy::transaction(core, context, stop, |tx| {
            store::set_cursor(tx, &id, fingerprint.as_deref())?;
            match &print {
                Some(print) => store::restored::set_anchor(tx, &id, print),
                None => Ok(()),
            }
        })?;
    }
    behind.count = 0;
    Ok(())
}
