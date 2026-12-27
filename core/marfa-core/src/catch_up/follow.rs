use std::collections::HashSet;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use marfa_rules::catalog::Catalog;
use marfa_rules::wire::WireCatalog;

use super::beneath::{SETTLE_EVERY, may_owe, settle_beneath};
use super::take::{Unexplained, pinned_row, take, unexplained};
use super::{
    Change, ChangeEvent, FollowReport, Gap, Pace, Pending, Slice, adopt, diverged,
    mark_synced_if_same, open, pass_withheld, start,
};
use crate::error::CoreError;
use crate::http::Http;
use crate::priority::inheriting;
use crate::reach::{self, Context};
use crate::read_only;
use crate::restored::{Heard, LogRead};
use crate::sse::Frame;
use crate::store;
use crate::telemetry::Carried;
use crate::{Core, Result};

/// What a follow tells of its stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stream {
    /// No stream is open; the next one is checked again for a restore.
    Closed,
    /// An event before the copy is at the stream's head.
    Behind,
    /// The stream passed its restore checks; `live` where the copy is at its head.
    Checked { live: bool },
}

impl Stream {
    pub(crate) fn live(self) -> bool {
        self == Stream::Checked { live: true }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FollowAs {
    pub(crate) told_unreachable: bool,
    pub(crate) owes_drain: bool,
    pub(crate) drains: bool,
    pub(crate) pace: Pace,
}

pub(crate) fn follow(
    core: &Core,
    http: Arc<Http>,
    stop: &AtomicBool,
    how: FollowAs,
    on_change: &mut dyn FnMut(&Change),
    on_live: &mut dyn FnMut(Stream),
    on_contact: &mut dyn FnMut(),
) -> Result<FollowReport> {
    let poll = how.pace.stop_poll;
    follow_paced(
        core,
        http,
        stop,
        how,
        on_change,
        on_live,
        on_contact,
        &mut |wait| {
            crate::clock::wait(stop, wait, poll);
        },
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn follow_paced(
    core: &Core,
    http: Arc<Http>,
    stop: &AtomicBool,
    how: FollowAs,
    on_change: &mut dyn FnMut(&Change),
    on_live: &mut dyn FnMut(Stream),
    on_contact: &mut dyn FnMut(),
    pause: &mut dyn FnMut(Duration),
) -> Result<FollowReport> {
    let FollowAs {
        told_unreachable,
        owes_drain,
        drains,
        ref pace,
    } = how;
    start(core)?;
    let context = Context::capture(&*core.conn()?)?;
    let http = Arc::new(context.http(&http));
    on_live(Stream::Closed);
    let asked = Mutex::new(Asked::default());
    let (told, heard) = mpsc::channel();
    let look_halt = AtomicBool::new(false);
    let (looked, looks) = mpsc::channel();
    let mut result = thread::scope(|scope| -> Result<FollowReport> {
        // The drains watch the caller's own stop, so none sends a write once it is raised; raised here too so a follow that ends on an error sends none either.
        let _halt = drains.then(|| Raise(stop));
        let _look_halt = Raise(&look_halt);
        let mut look = Look {
            scope,
            core,
            context: &context,
            http: &http,
            pace,
            halt: &look_halt,
            told: looked,
            heard: &looks,
            running: false,
            asked: None,
        };
        let recovery = Recovery {
            scope: drains.then_some(scope),
            core,
            stop,
            asked: &asked,
            told,
            heard: &heard,
        };
        let mut report = FollowReport::default();
        let mut backoff = pace.reconnect_first;
        let mut asked = false;
        // Kept across a reopen for one of these ends, forgotten on any other, so a later stream rereads for a property its type has since made its thumbnail.
        let mut refreshed = HashSet::new();
        let mut told = Told {
            reachable: told_unreachable.then_some(false),
            stalled: told_unreachable,
            contact: on_contact,
        };
        let mut owes_drain = owes_drain;
        let mut synced = None;
        while !stop.load(Ordering::Relaxed) {
            on_live(Stream::Closed);
            recovery.tell(&report.cursor, on_change);
            look.tell(&mut report, on_change)?;
            let (slice, cursor) = start(core)?;
            report.cursor = cursor.clone();
            if asked {
                report.reconnects += 1;
            }
            asked = true;
            let mut opening = crate::restored::Opening::read(&*core.conn()?, &cursor, true)?;
            let Some(reached) = reach(
                &http,
                &opening.from(),
                opening.fingerprint(),
                pace.whole_stream,
                stop,
            ) else {
                break;
            };
            let (fetched, frames) = match reached {
                Ok(reached) => reached,
                Err(error) if error.is_environmental() => {
                    report.failed_opens += 1;
                    let wait = error
                        .retry_after()
                        .map_or(backoff, |named| backoff.max(named));
                    report.last_failure = Some(error.to_string());
                    told.lost(&error, &report.cursor, on_change);
                    pause(wait);
                    backoff = (backoff * 2).min(pace.reconnect_most);
                    continue;
                }
                Err(error) => {
                    if !told.stalled {
                        (told.contact)();
                    }
                    return Err(error);
                }
            };
            #[cfg(debug_assertions)]
            crate::fault::hold(|| "follow-stream-had");
            if !told.stalled {
                if owes_drain && told.reachable != Some(false) {
                    recovery.reachable();
                }
                told.back(&report.cursor, &recovery, on_change);
            }
            owes_drain = false;
            let mut moved = false;
            let catalog = crate::busy::retrying(&core.conn, stop, || {
                adopt(core, &context, &fetched, &mut moved)
            });
            if moved {
                on_change(&Change {
                    event: ChangeEvent::CatalogChanged,
                    item_id: None,
                    edge_id: None,
                    cursor: report.cursor.clone(),
                });
            }
            let catalog = catalog?;
            let opened = (pace.clock)();
            let ended = read_stream(
                core,
                &context,
                &catalog,
                &slice,
                &frames,
                stop,
                pace,
                &crate::clock::now,
                &mut report,
                &mut refreshed,
                &mut synced,
                &mut look,
                &recovery,
                &mut told,
                &mut opening,
                on_change,
                on_live,
            )?;
            on_live(Stream::Closed);
            match ended {
                Ended::Stopped => return Ok(report),
                Ended::Behind => continue,
                Ended::Stalled(error) => {
                    refreshed.clear();
                    told.lost(&error, &report.cursor, on_change);
                    told.stalled = true;
                    recovery.tell(&report.cursor, on_change);
                    pause(backoff);
                    backoff = (backoff * 2).min(pace.reconnect_most);
                    continue;
                }
                Ended::Over => {}
            }
            refreshed.clear();
            if (pace.clock)().saturating_duration_since(opened) >= pace.reconnect_most {
                backoff = pace.reconnect_first;
            } else {
                recovery.tell(&report.cursor, on_change);
                pause(backoff);
                backoff = (backoff * 2).min(pace.reconnect_most);
            }
        }
        Ok(report)
    });
    on_live(Stream::Closed);
    // Every drain it started has ended with the scope.
    let cursor = match &result {
        Ok(report) => report.cursor.clone(),
        Err(_) => core
            .conn()
            .ok()
            .and_then(|conn| {
                store::meta_get(&conn, store::META_EVENT_CURSOR)
                    .ok()
                    .flatten()
            })
            .unwrap_or_default(),
    };
    for event in heard.try_iter() {
        on_change(&Change {
            event,
            item_id: None,
            edge_id: None,
            cursor: cursor.clone(),
        });
    }
    for told in looks.try_iter() {
        if let Err(error) = told.tell(result.as_mut().ok(), &cursor, on_change) {
            result = result.and(Err(error));
        }
    }
    result.map_err(|error| context.failed(core, error).unwrap_or_else(|error| error))
}

pub(super) struct Told<'a> {
    pub(super) reachable: Option<bool>,
    pub(super) stalled: bool,
    pub(super) contact: &'a mut dyn FnMut(),
}

impl Told<'_> {
    fn lost(&mut self, error: &CoreError, cursor: &str, on_change: &mut dyn FnMut(&Change)) {
        if self.reachable != Some(false) {
            self.reachable = Some(false);
            on_change(&Change {
                event: ChangeEvent::ServerUnreachable(error.clone()),
                item_id: None,
                edge_id: None,
                cursor: cursor.to_string(),
            });
        }
    }

    fn back(&mut self, cursor: &str, recovery: &Recovery, on_change: &mut dyn FnMut(&Change)) {
        self.stalled = false;
        (self.contact)();
        if self.reachable == Some(false) {
            on_change(&Change {
                event: ChangeEvent::ServerReachable,
                item_id: None,
                edge_id: None,
                cursor: cursor.to_string(),
            });
            recovery.reachable();
        }
        self.reachable = Some(true);
    }

    fn unstalled(&mut self, cursor: &str, recovery: &Recovery, on_change: &mut dyn FnMut(&Change)) {
        if self.stalled {
            self.back(cursor, recovery, on_change);
        }
    }
}

struct Raise<'a>(&'a AtomicBool);

impl Drop for Raise<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub(super) struct Asked {
    running: bool,
    again: bool,
}

/// `device/follow-drains-reachable`: waits for a drain under way, so one runs at a time; a stream had again meanwhile drains once more after it.
pub(super) struct Recovery<'scope, 'env> {
    pub(super) scope: Option<&'scope thread::Scope<'scope, 'env>>,
    pub(super) core: &'env Core,
    pub(super) stop: &'env AtomicBool,
    pub(super) asked: &'env Mutex<Asked>,
    pub(super) told: Sender<ChangeEvent>,
    pub(super) heard: &'env Receiver<ChangeEvent>,
}

impl Recovery<'_, '_> {
    fn reachable(&self) {
        let Some(scope) = self.scope else { return };
        {
            let mut asked = self.asked.lock().unwrap_or_else(|held| held.into_inner());
            if asked.running {
                asked.again = true;
                return;
            }
            asked.running = true;
        }
        let (core, stop, asked, told) = (self.core, self.stop, self.asked, self.told.clone());
        let carried = Carried::here();
        scope.spawn(inheriting(move || {
            carried.run(|| {
                loop {
                    let event = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        recover(core, stop)
                    }))
                    .unwrap_or_else(|fault| {
                        Some(ChangeEvent::QueueNotDrained(CoreError::Fault(format!(
                            "the drain stopped on a fault in the core: {}",
                            crate::fault_said(fault.as_ref())
                        ))))
                    });
                    if let Some(event) = event {
                        let _ = told.send(event);
                    }
                    let mut asked = asked.lock().unwrap_or_else(|held| held.into_inner());
                    if asked.again && !stop.load(Ordering::Relaxed) {
                        asked.again = false;
                        continue;
                    }
                    *asked = Asked::default();
                    return;
                }
            });
        }));
    }

    fn tell(&self, cursor: &str, on_change: &mut dyn FnMut(&Change)) {
        for event in self.heard.try_iter() {
            on_change(&Change {
                event,
                item_id: None,
                edge_id: None,
                cursor: cursor.to_string(),
            });
        }
    }
}

pub(super) struct Looked {
    held: u64,
    ended: Result<()>,
}

impl Looked {
    fn tell(
        self,
        report: Option<&mut FollowReport>,
        cursor: &str,
        on_change: &mut dyn FnMut(&Change),
    ) -> Result<()> {
        if let Some(report) = report {
            report.read_only_held += self.held;
        }
        if self.held > 0 {
            on_change(&Change {
                event: ChangeEvent::Applied("item.updated".into()),
                item_id: None,
                edge_id: None,
                cursor: cursor.to_string(),
            });
        }
        self.ended.or_else(read_only::contained)
    }
}

/// A frame that lands while it runs can be overtaken by its answer, and the next look puts that right.
pub(super) struct Look<'scope, 'env> {
    pub(super) scope: &'scope thread::Scope<'scope, 'env>,
    pub(super) core: &'env Core,
    pub(super) context: &'env Context,
    pub(super) http: &'env Http,
    pub(super) pace: &'env Pace,
    pub(super) halt: &'env AtomicBool,
    pub(super) told: Sender<Looked>,
    pub(super) heard: &'env Receiver<Looked>,
    pub(super) running: bool,
    pub(super) asked: Option<Instant>,
}

impl Look<'_, '_> {
    fn start_if_owed(&mut self, now: &dyn Fn() -> Instant) -> Result<()> {
        let at = now();
        if self.running
            || self
                .asked
                .is_some_and(|last| at.saturating_duration_since(last) < self.pace.read_only_every)
            || !store::read_only_owed(&*self.core.conn()?, self.pace.read_only_every)?
        {
            return Ok(());
        }
        self.asked = Some(at);
        self.running = true;
        let (core, context) = (self.core, self.context);
        // A look is an operation of its own, however long the stream has held, so it confirms the instance afresh.
        let http = self
            .http
            .confirming(&crate::http::Confirmation::new(&context.instance));
        let (pace, halt, told) = (self.pace, self.halt, self.told.clone());
        let carried = Carried::here();
        self.scope.spawn(inheriting(move || {
            carried.run(|| {
                let mut held = 0;
                let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    read_only::refresh(core, context, &http, halt, pace, &mut held)
                }))
                .unwrap_or_else(|fault| {
                    Err(CoreError::Fault(format!(
                        "the look at read_only stopped on a fault in the core: {}",
                        crate::fault_said(fault.as_ref())
                    )))
                });
                let _ = told.send(Looked { held, ended });
            });
        }));
        Ok(())
    }

    fn tell(
        &mut self,
        report: &mut FollowReport,
        on_change: &mut dyn FnMut(&Change),
    ) -> Result<()> {
        for looked in self.heard.try_iter() {
            self.running = false;
            let cursor = report.cursor.clone();
            looked.tell(Some(report), &cursor, on_change)?;
        }
        Ok(())
    }
}

fn recover(core: &Core, stop: &AtomicBool) -> Option<ChangeEvent> {
    match core.drain_what_remains(stop)? {
        Ok(report) => Some(ChangeEvent::QueueDrained(report)),
        Err(CoreError::Canceled) => None,
        Err(error) => Some(ChangeEvent::QueueNotDrained(error)),
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Ended {
    Stopped,
    Behind,
    Stalled(CoreError),
    Over,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn read_stream(
    core: &Core,
    context: &Context,
    catalog: &Catalog,
    slice: &Slice,
    frames: &Receiver<io::Result<Frame>>,
    stop: &AtomicBool,
    pace: &Pace,
    now: &dyn Fn() -> Instant,
    report: &mut FollowReport,
    refreshed: &mut HashSet<Unexplained>,
    synced: &mut Option<Instant>,
    look: &mut Look,
    recovery: &Recovery,
    told: &mut Told<'_>,
    opening: &mut crate::restored::Opening,
    on_change: &mut dyn FnMut(&Change),
    on_live: &mut dyn FnMut(Stream),
) -> Result<Ended> {
    let mut heard = now();
    let mut head = None;
    let mut live_confirmed = false;
    let mut greatest = reach::cursor(&report.cursor).unwrap_or(0);
    // A settle a stop or a failure cut short is owed from before this stream.
    let mut unsettled = 1;
    crate::busy::transaction(core, context, stop, |tx| {
        crate::tables::forget_reread(tx)?;
        crate::tables::reconcile_all(tx)
    })?;
    let mut pass = crate::tables::Pass::default();
    let mut filling = pass.owes(&*core.conn()?, now())?;
    let mut unchecked = false;
    let mut gap = Gap::default();
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(Ended::Stopped);
        }
        #[cfg(debug_assertions)]
        crate::fault::hold(|| format!("follow-looked:{core:p}"));
        if core.tables_owed.swap(false, Ordering::SeqCst) || (!filling && pass.retry_due(now())) {
            filling = pass.owes(&*core.conn()?, now())?;
        }
        recovery.tell(&report.cursor, on_change);
        look.tell(report, on_change)?;
        let wait = if filling {
            Duration::ZERO
        } else {
            pace.stop_poll
        };
        let frame = match frames.recv_timeout(wait) {
            Ok(Ok(frame)) => frame,
            Ok(Err(error)) if error.kind() == io::ErrorKind::InvalidData => {
                return Err(CoreError::Decoding(error.to_string()));
            }
            Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => return Ok(Ended::Over),
            Err(RecvTimeoutError::Timeout)
                if now().saturating_duration_since(heard) > pace.silence =>
            {
                return Ok(Ended::Over);
            }
            Err(RecvTimeoutError::Timeout) if filling => {
                match pass.step(core, context, now(), stop) {
                    Ok(crate::tables::Step::Done) => filling = false,
                    Ok(crate::tables::Step::Moved) => {}
                    Ok(crate::tables::Step::Settled { item, table }) => on_change(&Change {
                        event: ChangeEvent::TableFilled(table),
                        item_id: Some(item),
                        edge_id: None,
                        cursor: report.cursor.clone(),
                    }),
                    Ok(crate::tables::Step::Failed(failure)) => {
                        report.tables_failed += 1;
                        report.last_failure = Some(failure);
                    }
                    Err(error) if error.is_environmental() => {
                        report.failed_opens += 1;
                        report.last_failure = Some(error.to_string());
                        return Ok(Ended::Over);
                    }
                    Err(error) => return Err(error),
                }
                continue;
            }
            Err(RecvTimeoutError::Timeout) if unsettled > 0 => {
                unsettled = 0;
                if let Some(ended) =
                    settle_following(core, context, catalog, slice, stop, report, on_change)?
                {
                    return Ok(ended);
                }
                continue;
            }
            Err(RecvTimeoutError::Timeout) => continue,
        };
        heard = now();
        let Frame::Event { id, name, data } = frame else {
            // A change of this device's own, or the answer to one, owes a
            // settle no event may follow.
            unsettled = unsettled.max(1);
            if live_confirmed {
                mark_synced_while_live(core, context, pace, now, synced, stop)?;
                look.start_if_owed(now)?;
            }
            continue;
        };
        let payload = reach::event_payload(name.as_deref(), id.as_deref(), &data)?;
        let kind = name.as_deref().unwrap_or(&payload.event_type);
        match opening.heard(kind, id.as_deref(), &payload) {
            Heard::Take => {}
            Heard::Again => continue,
            Heard::Went(reason) => return Err(CoreError::expired(reason)),
            Heard::Unchecked => return Err(super::resume_unchecked()),
            Heard::AgedOut => {
                crate::restored::forget_anchor(core)?;
                return Ok(Ended::Behind);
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
                let live = context.marker(&payload, kind)?;
                if id.is_some()
                    || head.is_none_or(|head| live < head)
                    || live < greatest
                    || live < reach::cursor(&report.cursor).ok_or_else(reach::invalid)?
                {
                    return Err(reach::invalid());
                }
                match core.http().and_then(|http| {
                    let http = context.http(http);
                    gap.look(core, context, &http, stop, opening)?;
                    crate::restored::went_back(core, &http, stop, opening, &LogRead::Taken)
                }) {
                    Err(error) if error.is_environmental() => {
                        report.failed_opens += 1;
                        report.last_failure = Some(error.to_string());
                        return Ok(Ended::Stalled(error));
                    }
                    other => other?,
                }
                if let Some(cursor) = pass_withheld(core, context, &report.cursor, &payload, &gap)?
                {
                    report.cursor = cursor;
                }
                unsettled = 0;
                if let Some(ended) =
                    settle_following(core, context, catalog, slice, stop, report, on_change)?
                {
                    return Ok(ended);
                }
                live_confirmed = reach::cursor(&report.cursor).is_some_and(|cursor| cursor >= live);
                told.unstalled(&report.cursor, recovery, on_change);
                on_live(Stream::Checked {
                    live: live_confirmed,
                });
                if live_confirmed {
                    mark_synced_while_live(core, context, pace, now, synced, stop)?;
                    look.start_if_owed(now)?;
                }
            }
            "stream_incomplete" => return Ok(Ended::Over),
            kind => {
                on_live(Stream::Behind);
                let Some(id) = id else {
                    return Err(reach::invalid());
                };
                if head.is_none() || reach::cursor(&id).is_none() {
                    return Err(reach::invalid());
                }
                greatest = greatest.max(reach::cursor(&id).ok_or_else(reach::invalid)?);
                // Left untaken with the cursor before it, so the reopened
                // stream replays it after reading the catalog.
                let pinned = pinned_row(core, &payload)?;
                if let Some(named) = unexplained(catalog, slice, kind, &payload, refreshed, pinned)
                {
                    refreshed.insert(named);
                    return Ok(Ended::Behind);
                }
                // A read that fails for a reason that clears reopens the
                // stream from before this event rather than ending.
                if !unchecked && !opening.checked() {
                    store::restored::taking_unchecked(&*core.conn()?)?;
                    unchecked = true;
                }
                let looked = core
                    .http()
                    .and_then(|http| gap.look(core, context, &context.http(http), stop, opening));
                let taken = match looked.and_then(|()| {
                    take(
                        core,
                        context,
                        catalog,
                        slice,
                        &id,
                        kind,
                        &payload,
                        &gap.unshown,
                        false,
                        stop,
                    )
                }) {
                    Err(ref error) if crate::folder::copy_changed(error) => {
                        context.same_copy(&*core.conn()?)?;
                        // Pins changed during an awaited read. Replay this event
                        // against the new set without advancing its cursor.
                        return Ok(Ended::Behind);
                    }
                    Err(error) if error.is_environmental() => {
                        report.failed_opens += 1;
                        report.last_failure = Some(error.to_string());
                        return Ok(Ended::Stalled(error));
                    }
                    other => other?,
                };
                gap.unshown.clear();
                told.unstalled(&report.cursor, recovery, on_change);
                match &taken.change {
                    Some(change) => {
                        report.applied += 1;
                        on_change(change);
                    }
                    None => report.skipped += 1,
                }
                for change in &taken.rows {
                    on_change(change);
                }
                report.cursor = id;
                filling = pass.owes(&*core.conn()?, now())?;
                unsettled += usize::from(may_owe(kind));
                if unsettled >= SETTLE_EVERY {
                    unsettled = 0;
                    if let Some(ended) =
                        settle_following(core, context, catalog, slice, stop, report, on_change)?
                    {
                        return Ok(ended);
                    }
                }
                on_live(match live_confirmed {
                    true => Stream::Checked { live: true },
                    false => Stream::Behind,
                });
                if live_confirmed {
                    mark_synced_while_live(core, context, pace, now, synced, stop)?;
                }
            }
        }
    }
}

/// A failure ends the stream; the settle stays owed, so the next stream makes it.
pub(super) fn settle_following(
    core: &Core,
    context: &Context,
    catalog: &Catalog,
    slice: &Slice,
    stop: &AtomicBool,
    report: &mut FollowReport,
    on_change: &mut dyn FnMut(&Change),
) -> Result<Option<Ended>> {
    let mut changed = 0;
    let settled = core
        .http()
        .and_then(|http| settle_beneath(core, context, http, catalog, slice, stop, &mut changed));
    if changed > 0 {
        report.applied += 1;
        on_change(&Change {
            event: ChangeEvent::Applied("edge.updated".into()),
            item_id: None,
            edge_id: None,
            cursor: report.cursor.clone(),
        });
    }
    match settled {
        Ok(()) => Ok(None),
        Err(CoreError::Canceled) if stop.load(Ordering::Relaxed) => Ok(Some(Ended::Stopped)),
        Err(ref error) if crate::folder::copy_changed(error) => {
            context.same_copy(&*core.conn()?)?;
            Ok(Some(Ended::Behind))
        }
        Err(error) if error.is_environmental() => {
            report.failed_opens += 1;
            report.last_failure = Some(error.to_string());
            Ok(Some(Ended::Over))
        }
        Err(error) => Err(error),
    }
}

/// Events applied before the stream reaches the head are a backlog that can
/// still be cut off part way, so only a follow at the head records a sync.
fn mark_synced_while_live(
    core: &Core,
    context: &Context,
    pace: &Pace,
    now: &dyn Fn() -> Instant,
    synced: &mut Option<Instant>,
    stop: &AtomicBool,
) -> Result<()> {
    let at = now();
    if synced.is_some_and(|last| at.saturating_duration_since(last) < pace.synced_every) {
        return Ok(());
    }
    crate::busy::retrying(&core.conn, stop, || mark_synced_if_same(core, context))?;
    *synced = Some(at);
    Ok(())
}

type Reached = Result<(WireCatalog, Receiver<io::Result<Frame>>)>;

fn reach(
    http: &Http,
    cursor: &str,
    fingerprint: Option<&str>,
    bound: Duration,
    stop: &AtomicBool,
) -> Option<Reached> {
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    let (cursor, fingerprint) = (cursor.to_string(), fingerprint.map(str::to_string));
    let reached = Pending::start(http, move |http| {
        http.confirm_again()?;
        let catalog = http.catalog()?;
        let frames = open(http, &cursor, fingerprint.as_deref(), bound)?;
        Ok((catalog, frames))
    })
    .answer(stop);
    match reached {
        Err(CoreError::Canceled) if stop.load(Ordering::Relaxed) => None,
        reached => Some(reached),
    }
}
