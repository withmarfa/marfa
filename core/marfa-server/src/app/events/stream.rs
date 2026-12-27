//! Each log page and its credential share one read snapshot.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bytes::Bytes;
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};
use tokio::time::{Instant, sleep_until, timeout, timeout_at};

use super::fingerprint;
use super::frame::{Filter, Judge, Verdict, marker};
use super::page::{self, Next};
use crate::app::App;
use crate::app::access::reach::{Demand, Judge as Reach};
use crate::app::clock::Stamp;
use crate::app::faults::{
    FAIL_STREAM_CREDENTIAL, FAIL_STREAM_REPLAY, FAIL_STREAM_REPLAY_ROW, FAIL_STREAM_REPLAY_UNTYPED,
    Faults, HOLD_STREAM_DRAIN, HOLD_STREAM_HEAD, HOLD_STREAM_REPLAY,
};
use crate::app::items::{Reader, reading_under};
use crate::app::query::Secret;
use crate::app::refusal::{Code, Refusal, Result};
use crate::app::room::{Held, SMALL_BYTES, leaving};
use crate::db::io_refusal;

pub const PING: Duration = Duration::from_secs(30);
const PAGE_ROWS: usize = 200;
const PAGE_BYTES: usize = 1 << 20;
const PIECE_BYTES: usize = 64 * 1024;
const CLOSING_SEND: Duration = Duration::from_secs(3);
const CLOSE_ACK: Duration = Duration::from_secs(1);
const MIN_EXPIRY_WAIT: Duration = Duration::from_millis(50);

#[derive(Clone, Default)]
pub struct Viewers(Arc<AtomicU64>);

pub struct Viewer(Arc<AtomicU64>);

impl Viewers {
    pub fn admit(&self, cap: u64) -> Option<Viewer> {
        let mut open = self.0.load(Ordering::Acquire);
        loop {
            if cap != 0 && open >= cap {
                return None;
            }
            match self
                .0
                .compare_exchange_weak(open, open + 1, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return Some(Viewer(self.0.clone())),
                Err(now) => open = now,
            }
        }
    }

    pub fn open(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub struct Hangup {
    pub close: Box<dyn Fn() + Send + Sync>,
    pub closed: Pin<Box<dyn Future<Output = ()> + Send>>,
}

pub struct Opening {
    pub filter: Filter,
    pub resume: Option<i64>,
    pub markers: Markers,
    pub reach: Option<String>,
}

#[derive(Clone, Copy)]
pub enum Markers {
    // Released devices expire their copy on a copy stream marker with a member they do not know.
    Bare,
    Fingerprinted { resume_checked: Option<bool> },
}

impl Markers {
    fn fingerprinted(self) -> bool {
        matches!(self, Markers::Fingerprinted { .. })
    }
}

struct Copying {
    judge: Reach,
    reach: Option<String>,
}

impl Copying {
    fn demand(&self) -> Option<Demand> {
        self.reach
            .clone()
            .map(|reach| Demand::new(self.judge.clone(), reach))
    }
}

pub fn open(
    app: Arc<App>,
    caller: crate::app::access::Caller,
    opening: Opening,
    viewer: Viewer,
    hangup: Option<Hangup>,
) -> mpsc::Receiver<Bytes> {
    let (frames, feed) = mpsc::channel(1);
    let copy = opening.filter.copy.then(|| Copying {
        judge: Reach::of(&app),
        reach: opening.reach,
    });
    let run = Run {
        stopping: app.stopping(),
        commits: app.db.commits(),
        app,
        holder: caller.credential_handle(),
        caller,
        filter: opening.filter,
        resume: opening.resume,
        markers: opening.markers,
        copy,
        frames,
        hangup,
        started: 0,
        position: 0,
        fingerprint: None,
        live: false,
        sent: None,
        torn: false,
        room: None,
        own: Arc::new(Semaphore::new(1)),
        last_output: Instant::now(),
        checked: Instant::now(),
        expiry: None,
        viewer,
    };
    tokio::spawn(run.drive());
    feed
}

struct Run {
    app: Arc<App>,
    caller: crate::app::access::Caller,
    holder: String,
    filter: Filter,
    resume: Option<i64>,
    markers: Markers,
    copy: Option<Copying>,
    frames: mpsc::Sender<Bytes>,
    hangup: Option<Hangup>,
    stopping: watch::Receiver<bool>,
    commits: watch::Receiver<u64>,
    started: i64,
    position: i64,
    /// Of the row at `position`; `None` where the log holds none there or the markers are bare.
    fingerprint: Option<String>,
    /// `stream_live` was sent, so no page's closing fingerprint is read again.
    live: bool,
    sent: Option<i64>,
    /// Part of a frame was handed over and the rest was not, so nothing may follow it.
    torn: bool,
    // For the next page, which begins with an event that needs it.
    room: Option<PageRoom>,
    // The one page in flight that found no room among the credential's streams.
    own: Arc<Semaphore>,
    last_output: Instant,
    checked: Instant,
    expiry: Option<Instant>,
    viewer: Viewer,
}

struct PageRoom {
    bytes: usize,
    held: PageHeld,
}

enum PageHeld {
    Shared(Held),
    Own { _place: OwnedSemaphorePermit },
}

enum Tail {
    Whole(Option<i64>),
    Cut,
}

enum Ending {
    Gone,
    Closing(String),
}

#[derive(Default)]
struct Page {
    frames: Vec<(i64, String)>,
    position: i64,
    fingerprint: Option<String>,
    more: bool,
    bytes: usize,
    // The size of the event the next page begins with, where that is more than this one may hold.
    wants: Option<usize>,
    oldest: Option<i64>,
    gap: bool,
    damaged: Option<i64>,
    expires_at: Option<String>,
}

fn read_page(
    read: &Reader<'_, '_>,
    secret: &Secret,
    marked: bool,
    filter: &Filter,
    after: i64,
    most: usize,
    replay: Option<&Faults>,
) -> Result<Page> {
    let bounds = page::bounds(read.tx)?;
    let mut page = Page {
        position: after,
        oldest: bounds.oldest,
        expires_at: read.caller.key().and_then(|key| key.expires_at.clone()),
        ..Page::default()
    };
    if bounds
        .oldest
        .is_some_and(|oldest| oldest > after.saturating_add(1))
    {
        page.gap = true;
        return Ok(page);
    }
    let judge = Judge {
        caller: &read.caller,
        levers: read.caller.levers()?,
        rules: &read.catalog.rules,
        read_only: &read.read_only,
        links: &read.links,
        filter,
        own: !filter.copy,
    };
    let scope = fingerprint::scope(secret)?;
    let mut scanned = 0;
    page::scan(read.tx, after, PAGE_ROWS, |entry| {
        scanned += 1;
        let Some(kind) = judge.wants(&entry.head()) else {
            page.position = entry.id;
            return Ok(Next::Continue);
        };
        let size = entry.payload_bytes()?;
        if page.bytes.saturating_add(size) > most {
            page.wants = page.frames.is_empty().then_some(size);
            return Ok(Next::Stop);
        }
        let mut payload = entry.payload()?;
        if let Some(faults) = replay {
            let (invalid, untyped) = (
                faults.fail(FAIL_STREAM_REPLAY_ROW, None),
                faults.fail(FAIL_STREAM_REPLAY_UNTYPED, None),
            );
            if invalid {
                payload = "not json".to_string();
            } else if untyped {
                payload = without_item_type(payload);
            }
        }
        match judge.render(&entry.head(), kind, payload, || entry.fingerprint(&scope))? {
            Verdict::Send(text) => {
                page.bytes += text.len();
                page.frames.push((entry.id, text));
                page.position = entry.id;
                Ok(Next::Continue)
            }
            Verdict::Withhold => {
                page.position = entry.id;
                Ok(Next::Continue)
            }
            Verdict::Unreadable => {
                page.damaged = Some(entry.id);
                Ok(Next::Stop)
            }
        }
    })?;
    if scanned == 0 {
        page.position = bounds.head.max(after);
    }
    page.more = scanned > 0 && page.damaged.is_none() && page.position < bounds.head;
    if marked {
        page.fingerprint = fingerprint::at(read.tx, secret, page.position)?;
    }
    Ok(page)
}

fn head(
    read: &Reader<'_, '_>,
    secret: &Secret,
    marked: bool,
) -> Result<(page::Bounds, Option<String>)> {
    let bounds = page::bounds(read.tx)?;
    let at_head = match marked {
        true => fingerprint::at(read.tx, secret, bounds.head)?,
        false => None,
    };
    Ok((bounds, at_head))
}

/// The viewer's slot is freed once the connection is closed, or `ack` after it was told to close.
async fn release(hangup: Option<Hangup>, viewer: Viewer, deadline: Instant, ack: Duration) {
    if let Some(Hangup { close, closed }) = hangup {
        let mut closed = closed;
        if timeout_at(deadline, &mut closed).await.is_err() {
            close();
            let _ = timeout(ack, closed).await;
        }
    }
    drop(viewer);
}

impl Run {
    /// Hyper can hold a response's end for a reader that takes nothing, so its connection is closed at the deadline.
    async fn drive(mut self) {
        let ending = self.run().await;
        let deadline = Instant::now() + CLOSING_SEND;
        if let Err(Ending::Closing(text)) = ending {
            let _ = timeout_at(deadline, self.frames.send(Bytes::from(text))).await;
        }
        let Run {
            frames,
            hangup,
            viewer,
            ..
        } = self;
        drop(frames);
        release(hangup, viewer, deadline, CLOSE_ACK).await;
    }

    async fn run(&mut self) -> std::result::Result<(), Ending> {
        self.check_stop()?;
        let (head, at_head) = self.opening().await?;
        self.check_stop()?;
        self.announce("stream_cursor", head, at_head.clone())
            .await?;
        // Retention may have passed the cursor since the head was read.
        let mut resumed = self.resume.is_some();
        if resumed {
            self.app.faults.hold(HOLD_STREAM_REPLAY, None).await;
        }
        while resumed || self.position < head {
            resumed = false;
            self.check_stop()?;
            let faults = self.app.faults.clone();
            if faults.fail(FAIL_STREAM_REPLAY, None) {
                return Err(self.failure(&io_refusal()));
            }
            self.page(Some(faults)).await?;
        }
        if self.copy.is_some() {
            // Only a log read to its end under the reach lets the marker certify the copy.
            self.app.faults.hold(HOLD_STREAM_DRAIN, None).await;
            self.drain().await?;
            self.certify().await?;
        }
        if self.position < head {
            self.position = head;
            self.fingerprint = at_head;
        }
        let at_position = self.fingerprint.take();
        self.announce("stream_live", self.position, at_position)
            .await?;
        self.live = true;
        let mut stopping = self.stopping.clone();
        loop {
            self.drain().await?;
            if self.last_output.elapsed() >= PING {
                self.send(":ping\n\n".to_string()).await?;
            }
            let wake = self.expiry.map_or(self.last_output + PING, |expiry| {
                expiry.min(self.last_output + PING)
            });
            tokio::select! {
                biased;
                _ = stopping.wait_for(|stopping| *stopping) => {
                    return Err(self.incomplete("server_stopping"));
                }
                _ = self.frames.closed() => return Err(Ending::Gone),
                changed = self.commits.changed() => {
                    if changed.is_err() {
                        return Err(Ending::Gone);
                    }
                }
                () = sleep_until(wake) => {}
            }
        }
    }

    async fn announce(
        &mut self,
        name: &str,
        cursor: i64,
        fingerprint: Option<String>,
    ) -> std::result::Result<(), Ending> {
        let mut fields: Vec<(&str, Value)> = vec![("cursor", cursor.to_string().into())];
        if let Markers::Fingerprinted { resume_checked } = self.markers {
            fields.push(("cursor_fingerprint", fingerprint.into()));
            if let (Some(checked), "stream_cursor") = (resume_checked, name) {
                fields.push(("resume_checked", checked.into()));
            }
        }
        if let Some(copy) = &self.copy {
            let reach = copy.reach.clone().ok_or(Ending::Gone)?;
            fields.push(("instance_id", copy.judge.instance_id().into()));
            fields.push(("reach", reach.into()));
        }
        self.send(frame(marker(name, fields))?).await
    }

    /// Reads the head and its row's fingerprint, in the snapshot that settles the reach of a copy stream.
    async fn head(&mut self) -> std::result::Result<(page::Bounds, Option<String>), Ending> {
        let (secret, marked) = (self.app.cursor_secret.clone(), self.markers.fingerprinted());
        let read = match &self.copy {
            None => {
                reading_under(&self.app, &self.caller, None, move |read| {
                    Ok((head(read, &secret, marked)?, None))
                })
                .await
            }
            Some(copy) => {
                let (judge, asked) = (copy.judge.clone(), copy.reach.clone());
                reading_under(&self.app, &self.caller, None, move |read| {
                    let reach = match asked {
                        Some(asked) => {
                            judge.require(read.tx, &read.caller, &asked)?;
                            asked
                        }
                        None => judge.reach(read.tx, &read.caller)?,
                    };
                    Ok((head(read, &secret, marked)?, Some(reach)))
                })
                .await
            }
        };
        match read {
            Ok((head, reach)) => {
                if let (Some(copy), Some(reach)) = (self.copy.as_mut(), reach) {
                    copy.reach = Some(reach);
                }
                Ok(head)
            }
            Err(refusal) => Err(self.failure(&refusal)),
        }
    }

    async fn opening(&mut self) -> std::result::Result<(i64, Option<String>), Ending> {
        if self
            .app
            .faults
            .fail(crate::app::faults::FAIL_STREAM_HEAD, None)
        {
            return Err(self.failure(&io_refusal()));
        }
        let (bounds, at_head) = self.head().await?;
        self.app.faults.hold(HOLD_STREAM_HEAD, None).await;
        let Some(cursor) = self.resume else {
            self.started = bounds.head;
            self.position = bounds.head;
            self.fingerprint = at_head.clone();
            return Ok((bounds.head, at_head));
        };
        self.started = cursor;
        let too_old = bounds
            .oldest
            .filter(|oldest| *oldest > cursor.saturating_add(1));
        if cursor > bounds.head || too_old.is_some() {
            self.announce("stream_cursor", bounds.head, at_head.clone())
                .await?;
        }
        if cursor > bounds.head {
            return Err(ending(marker(
                "cursor_ahead",
                vec![
                    ("requested", cursor.to_string().into()),
                    ("head", bounds.head.to_string().into()),
                ],
            )));
        }
        if let Some(oldest) = too_old {
            return Err(self.too_old(oldest));
        }
        self.position = cursor;
        Ok((bounds.head, at_head))
    }

    async fn drain(&mut self) -> std::result::Result<(), Ending> {
        loop {
            self.check_stop()?;
            self.commits.borrow_and_update();
            if !self.page(None).await?.more {
                return Ok(());
            }
        }
    }

    /// The credential is read again in the same snapshot as the log.
    async fn page(&mut self, replay: Option<Arc<Faults>>) -> std::result::Result<Page, Ending> {
        if self.app.faults.fail(FAIL_STREAM_CREDENTIAL, None) {
            return Err(self.failure(&io_refusal()));
        }
        let (filter, after) = (self.filter.clone(), self.position);
        let secret = self.app.cursor_secret.clone();
        let marked = self.markers.fingerprinted() && !self.live;
        let demand = self.copy.as_ref().and_then(Copying::demand);
        let room = match self.room.take() {
            Some(room) => room,
            None => self.page_room().await?,
        };
        let most = room.bytes;
        let read = reading_under(&self.app, &self.caller, demand, move |read| {
            read_page(
                read,
                &secret,
                marked,
                &filter,
                after,
                most,
                replay.as_deref(),
            )
        })
        .await;
        let mut page = match read {
            Ok(page) => page,
            Err(refusal) => return Err(self.failure(&refusal)),
        };
        self.credential_read(page.expires_at.as_deref());
        if page.gap {
            return Err(self.too_old(page.oldest.unwrap_or(after)));
        }
        let mut held = room.held;
        if let PageHeld::Shared(held) = &mut held {
            held.resize(page.bytes);
        }
        self.send_frames(std::mem::take(&mut page.frames), held)
            .await?;
        self.position = page.position;
        self.fingerprint = page.fingerprint.take();
        if let Some(id) = page.damaged {
            tracing::error!(
                event_id = id,
                "A logged event does not read, and ends the streams that reach it"
            );
            return Err(self.too_old(page.oldest.unwrap_or(id)));
        }
        if let Some(bytes) = page.wants {
            let (app, holder) = (self.app.clone(), self.holder.clone());
            let held = self.waited(app.streams.wait(&holder, bytes)).await?;
            self.room = Some(PageRoom {
                bytes,
                held: PageHeld::Shared(held),
            });
        }
        Ok(page)
    }

    // A page of small events never waits for another stream. While the others leave it no room, it
    // is short, and follows the short one before it once that is taken.
    async fn page_room(&mut self) -> std::result::Result<PageRoom, Ending> {
        if let Some(held) = self.app.streams.take(&self.holder, PAGE_BYTES) {
            return Ok(PageRoom {
                bytes: PAGE_BYTES,
                held: PageHeld::Shared(held),
            });
        }
        let own = self.own.clone().acquire_owned();
        let place = self.waited(async { own.await.ok() }).await?;
        Ok(PageRoom {
            bytes: SMALL_BYTES,
            held: PageHeld::Own { _place: place },
        })
    }

    // Only between two frames, since a heartbeat can go out meanwhile.
    async fn waited<T>(
        &mut self,
        waiting: impl Future<Output = Option<T>>,
    ) -> std::result::Result<T, Ending> {
        tokio::pin!(waiting);
        let mut stopping = self.stopping.clone();
        let mut commits = self.commits.clone();
        loop {
            let ping = self.last_output + PING;
            let pings = tokio::select! {
                biased;
                _ = stopping.wait_for(|stopping| *stopping) => {
                    return Err(self.incomplete("server_stopping"));
                }
                _ = self.frames.closed() => return Err(Ending::Gone),
                done = &mut waiting => return done.ok_or(Ending::Gone),
                changed = commits.changed() => {
                    if changed.is_err() {
                        return Err(Ending::Gone);
                    }
                    false
                }
                () = sleep_until(self.recheck_at()) => false,
                () = sleep_until(ping) => true,
            };
            if pings {
                self.send(":ping\n\n".to_string()).await?;
            } else {
                self.recheck().await?;
            }
        }
    }

    fn recheck_at(&self) -> Instant {
        let heartbeat = self.checked + PING;
        self.expiry
            .map_or(heartbeat, |expiry| expiry.min(heartbeat))
    }

    fn credential_read(&mut self, expires_at: Option<&str>) {
        self.checked = Instant::now();
        self.expiry = expires_at.map(|at| match Stamp::read(at) {
            Ok(at) => {
                let wait = Duration::from_millis(
                    u64::try_from(at.ms() - self.app.clock.instant().ms()).unwrap_or(0),
                );
                Instant::now() + wait.max(MIN_EXPIRY_WAIT)
            }
            Err(_) => Instant::now(),
        });
    }

    async fn recheck(&mut self) -> std::result::Result<(), Ending> {
        if self.app.faults.fail(FAIL_STREAM_CREDENTIAL, None) {
            return Err(self.read_refused(&io_refusal()));
        }
        self.reread().await
    }

    /// The last reach check before `stream_live`. The watch is marked seen first, so a commit after the read wakes the hand-over of the marker.
    async fn certify(&mut self) -> std::result::Result<(), Ending> {
        self.commits.borrow_and_update();
        self.reread().await
    }

    async fn reread(&mut self) -> std::result::Result<(), Ending> {
        let demand = self.copy.as_ref().and_then(Copying::demand);
        let read = reading_under(&self.app, &self.caller, demand, |read| {
            Ok(read.caller.key().and_then(|key| key.expires_at.clone()))
        })
        .await;
        match read {
            Ok(expires_at) => {
                self.credential_read(expires_at.as_deref());
                Ok(())
            }
            Err(refusal) => Err(self.read_refused(&refusal)),
        }
    }

    fn read_refused(&self, refusal: &Refusal) -> Ending {
        if self.torn {
            tracing::debug!(error = %refusal, "A stream ended inside a frame");
            return self.give_up();
        }
        self.failure(refusal)
    }

    /// A closing frame cannot follow part of a frame, so a torn stream is closed without one.
    fn cut_short(&self, reason: &str) -> Ending {
        if self.torn {
            self.give_up()
        } else {
            self.incomplete(reason)
        }
    }

    fn check_stop(&self) -> std::result::Result<(), Ending> {
        if *self.stopping.borrow() {
            return Err(self.incomplete("server_stopping"));
        }
        Ok(())
    }

    async fn send(&mut self, text: String) -> std::result::Result<(), Ending> {
        self.hand(Bytes::from(text), Tail::Whole(None)).await
    }

    async fn send_frames(
        &mut self,
        frames: Vec<(i64, String)>,
        held: PageHeld,
    ) -> std::result::Result<(), Ending> {
        let held = Arc::new(held);
        for (piece, tail) in pieces(frames) {
            self.hand(leaving(piece, held.clone()), tail).await?;
        }
        Ok(())
    }

    /// A stop, a commit, a heartbeat and the credential's expiry come before the send.
    async fn hand(&mut self, piece: Bytes, tail: Tail) -> std::result::Result<(), Ending> {
        let mut stopping = self.stopping.clone();
        // A clone, so the live loop still sees a commit made while this waits.
        let mut commits = self.commits.clone();
        let frames = self.frames.clone();
        // No limit here: the connection ends one whose client takes nothing (`http/patience.rs`).
        let handing = frames.send(piece);
        tokio::pin!(handing);
        let handed = loop {
            let recheck = self.recheck_at();
            let stopped = tokio::select! {
                biased;
                _ = stopping.wait_for(|stopping| *stopping) => true,
                changed = commits.changed() => {
                    if changed.is_err() {
                        return Err(Ending::Gone);
                    }
                    false
                }
                () = sleep_until(recheck) => false,
                handed = &mut handing => break handed,
            };
            if stopped {
                return Err(self.cut_short("server_stopping"));
            }
            self.recheck().await?;
        };
        if handed.is_err() {
            return Err(Ending::Gone);
        }
        self.last_output = Instant::now();
        match tail {
            Tail::Whole(id) => {
                self.torn = false;
                if id.is_some() {
                    self.sent = id;
                }
            }
            Tail::Cut => self.torn = true,
        }
        Ok(())
    }

    /// Hyper may keep a stalled connection open after its body ends.
    fn give_up(&self) -> Ending {
        if let Some(hangup) = &self.hangup {
            (hangup.close)();
        }
        Ending::Gone
    }

    fn failure(&self, refusal: &Refusal) -> Ending {
        if refusal.code == Code::ReachChanged {
            return ending(marker("reach_changed", Vec::new()));
        }
        if refusal.code == Code::Unauthorized {
            return self.incomplete("credential_ended");
        }
        tracing::warn!(error = %refusal.cause(), "A stream could not read the log");
        self.incomplete("read_failed")
    }

    fn incomplete(&self, reason: &str) -> Ending {
        let cursor = self.sent.map_or(Value::Null, |id| json!(id.to_string()));
        ending(marker(
            "stream_incomplete",
            vec![("reason", reason.into()), ("cursor", cursor)],
        ))
    }

    fn too_old(&self, oldest: i64) -> Ending {
        ending(marker(
            "catchup_too_old",
            vec![
                ("min_retained_id", oldest.to_string().into()),
                ("requested", self.started.to_string().into()),
            ],
        ))
    }
}

/// Keep frame boundaries unless a frame exceeds `PIECE_BYTES`, which is cut where it is held.
fn pieces(frames: Vec<(i64, String)>) -> Vec<(Bytes, Tail)> {
    let mut out = Vec::new();
    let mut piece: Vec<u8> = Vec::new();
    let mut last = None;
    for (id, text) in frames {
        if !piece.is_empty() && piece.len() + text.len() > PIECE_BYTES {
            out.push((std::mem::take(&mut piece).into(), Tail::Whole(last.take())));
        }
        let mut rest = Bytes::from(text);
        while rest.len() > PIECE_BYTES {
            out.push((rest.split_to(PIECE_BYTES), Tail::Cut));
        }
        piece.extend_from_slice(&rest);
        last = Some(id);
    }
    if !piece.is_empty() {
        out.push((piece.into(), Tail::Whole(last)));
    }
    out
}

fn without_item_type(payload: String) -> String {
    let Ok(mut body) = serde_json::from_str::<Value>(&payload) else {
        return payload;
    };
    match body.get_mut("item").and_then(Value::as_object_mut) {
        Some(item) => {
            item.remove("type");
            body.to_string()
        }
        None => payload,
    }
}

fn frame(text: Result<String>) -> std::result::Result<String, Ending> {
    text.map_err(|_| Ending::Gone)
}

fn ending(text: Result<String>) -> Ending {
    text.map_or(Ending::Gone, Ending::Closing)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use tokio::time::sleep;

    use super::*;

    #[test]
    fn a_viewer_is_counted_until_it_is_dropped() {
        let viewers = Viewers::default();
        let first = viewers.admit(2).unwrap();
        let second = viewers.admit(2).unwrap();
        assert_eq!(viewers.open(), 2);
        assert!(viewers.admit(2).is_none());
        assert_eq!(viewers.open(), 2, "a refused viewer is not counted");
        drop(first);
        assert_eq!(viewers.open(), 1);
        let third = viewers.admit(2).unwrap();
        assert!(viewers.admit(2).is_none());
        drop((second, third));
        assert_eq!(viewers.open(), 0);
    }

    #[test]
    fn a_cap_of_zero_admits_every_viewer() {
        let viewers = Viewers::default();
        let held: Vec<_> = (0..100).map(|_| viewers.admit(0).unwrap()).collect();
        assert_eq!(viewers.open(), 100);
        drop(held);
        assert_eq!(viewers.open(), 0);
    }

    fn frames(sizes: &[usize]) -> Vec<(i64, String)> {
        (1..)
            .zip(sizes)
            .map(|(id, size)| (id, char::from(b'a' + id as u8).to_string().repeat(*size)))
            .collect()
    }

    #[test]
    fn a_page_is_cut_into_pieces_that_end_where_frames_end() {
        let page = frames(&[PIECE_BYTES / 2, PIECE_BYTES / 2, PIECE_BYTES / 4, 10]);
        let whole: String = page.iter().map(|(_, text)| text.as_str()).collect();
        let cut = pieces(page);
        assert!(cut.iter().all(|(piece, _)| piece.len() <= PIECE_BYTES));
        let joined: Vec<u8> = cut.iter().flat_map(|(piece, _)| piece.to_vec()).collect();
        assert_eq!(joined, whole.as_bytes());
        let ends: Vec<_> = cut
            .iter()
            .map(|(_, tail)| match tail {
                Tail::Whole(id) => *id,
                Tail::Cut => None,
            })
            .collect();
        assert_eq!(ends, [Some(2), Some(4)]);
    }

    #[test]
    fn a_frame_longer_than_a_piece_is_cut_and_only_its_last_piece_names_it() {
        let cut = pieces(frames(&[10, 3 * PIECE_BYTES + 5, 10]));
        assert!(cut.iter().all(|(piece, _)| piece.len() <= PIECE_BYTES));
        let tails: Vec<_> = cut
            .iter()
            .map(|(_, tail)| match tail {
                Tail::Whole(id) => format!("whole {id:?}"),
                Tail::Cut => "cut".to_string(),
            })
            .collect();
        assert_eq!(
            tails,
            ["whole Some(1)", "cut", "cut", "cut", "whole Some(3)"]
        );
        assert!(pieces(Vec::new()).is_empty());
    }

    #[tokio::test]
    async fn a_viewer_slot_is_held_until_the_connection_has_closed() {
        let viewers = Viewers::default();
        let viewer = viewers.admit(1).unwrap();
        let asked = Arc::new(AtomicBool::new(false));
        let (closed_tx, closed_rx) = tokio::sync::oneshot::channel::<()>();
        let hangup = Hangup {
            close: Box::new({
                let asked = asked.clone();
                move || asked.store(true, Ordering::Release)
            }),
            closed: Box::pin(async move {
                let _ = closed_rx.await;
            }),
        };
        let releasing = tokio::spawn(release(
            Some(hangup),
            viewer,
            Instant::now(),
            Duration::from_secs(30),
        ));
        while !asked.load(Ordering::Acquire) {
            sleep(Duration::from_millis(5)).await;
        }
        sleep(Duration::from_millis(100)).await;
        assert_eq!(viewers.open(), 1, "the slot was freed before the close");
        assert!(viewers.admit(1).is_none());
        closed_tx.send(()).unwrap();
        releasing.await.unwrap();
        assert_eq!(viewers.open(), 0);
        assert!(viewers.admit(1).is_some());
    }

    async fn copy_run() -> (tempfile::TempDir, Run, mpsc::Receiver<Bytes>) {
        use crate::app::access::Caller;
        use crate::settings::{Environment, Settings};

        let dir = tempfile::TempDir::new().unwrap();
        let (database, blobs, socket) = (
            dir.path().join("marfa.db"),
            dir.path().join("blobs"),
            dir.path().join("s.sock"),
        );
        let pairs = [
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
            ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
            ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
        ];
        let app = App::start(Settings::read(Environment::from_pairs(&pairs)).unwrap())
            .await
            .unwrap();
        let judge = Reach::of(&app);
        let (asked, clock) = (judge.clone(), app.clock.clone());
        let reach = app
            .db
            .read(move |tx| {
                let caller = Caller::local().current(tx, &clock.stamp())?;
                asked.reach(tx, &caller)
            })
            .await
            .unwrap();
        let (frames, feed) = mpsc::channel(1);
        frames.send(Bytes::from_static(b"held")).await.unwrap();
        let run = Run {
            stopping: app.stopping(),
            commits: app.db.commits(),
            app,
            caller: Caller::local(),
            holder: "local".to_string(),
            filter: Filter {
                types: Vec::new(),
                edges: true,
                copy: true,
            },
            resume: None,
            markers: Markers::Bare,
            copy: Some(Copying {
                judge,
                reach: Some(reach),
            }),
            frames,
            hangup: None,
            started: 0,
            position: 0,
            fingerprint: None,
            live: false,
            sent: None,
            torn: false,
            room: None,
            own: Arc::new(Semaphore::new(1)),
            last_output: Instant::now(),
            checked: Instant::now(),
            expiry: None,
            viewer: Viewers::default().admit(0).unwrap(),
        };
        (dir, run, feed)
    }

    async fn move_reach(run: &Run) {
        run.app
            .db
            .write(crate::db::Write::own(), |tx| {
                crate::app::instance::raise_reach(tx)
            })
            .await
            .unwrap();
    }

    fn closed_by(ending: std::result::Result<(), Ending>) -> String {
        match ending {
            Err(Ending::Closing(text)) => text,
            Err(Ending::Gone) => panic!("the stream ended without a closing frame"),
            Ok(()) => panic!("the stream went on"),
        }
    }

    #[tokio::test]
    async fn a_piece_whose_channel_has_room_is_handed_over_when_the_reach_holds() {
        let (_dir, mut run, mut feed) = copy_run().await;
        run.commits.borrow_and_update();
        assert_eq!(feed.recv().await.as_deref(), Some(&b"held"[..]));
        run.hand(Bytes::from_static(b"piece"), Tail::Whole(Some(7)))
            .await
            .unwrap_or_else(|_| panic!("the piece was not handed over"));
        assert_eq!(feed.recv().await.as_deref(), Some(&b"piece"[..]));
        assert_eq!(run.sent, Some(7));
    }

    #[tokio::test]
    async fn a_piece_ready_to_send_waits_for_the_reach_check_a_commit_asks_for() {
        let (_dir, mut run, mut feed) = copy_run().await;
        run.commits.borrow_and_update();
        move_reach(&run).await;
        // Nothing has polled the hand-over yet, so the commit and the room are ready together.
        assert_eq!(feed.recv().await.as_deref(), Some(&b"held"[..]));
        let closing = closed_by(
            run.hand(Bytes::from_static(b"piece"), Tail::Whole(Some(7)))
                .await,
        );
        assert!(closing.contains("reach_changed"), "{closing}");
        assert!(
            feed.try_recv().is_err(),
            "the piece was sent past the check"
        );
        assert_eq!(run.sent, None);
    }

    #[tokio::test]
    async fn a_reach_that_moves_after_the_last_check_stops_stream_live_when_the_channel_has_room() {
        let (_dir, mut run, mut feed) = copy_run().await;
        run.certify()
            .await
            .unwrap_or_else(|_| panic!("the reach had not moved"));
        move_reach(&run).await;
        assert_eq!(feed.recv().await.as_deref(), Some(&b"held"[..]));
        let closing = closed_by(run.announce("stream_live", 0, None).await);
        assert!(closing.contains("reach_changed"), "{closing}");
        assert!(feed.try_recv().is_err(), "stream_live was sent");
    }

    #[tokio::test]
    async fn a_reach_that_moved_before_the_last_check_ends_the_stream_there() {
        let (_dir, mut run, _feed) = copy_run().await;
        move_reach(&run).await;
        let closing = closed_by(run.certify().await);
        assert!(closing.contains("reach_changed"), "{closing}");
    }

    #[tokio::test]
    async fn stream_live_is_handed_over_when_the_reach_holds_at_the_last_check() {
        let (_dir, mut run, mut feed) = copy_run().await;
        run.certify()
            .await
            .unwrap_or_else(|_| panic!("the reach had not moved"));
        assert_eq!(feed.recv().await.as_deref(), Some(&b"held"[..]));
        run.announce("stream_live", 0, None)
            .await
            .unwrap_or_else(|_| panic!("stream_live was not announced"));
        let sent = feed.recv().await.unwrap();
        assert!(String::from_utf8_lossy(&sent).contains("stream_live"));
    }

    #[tokio::test]
    async fn a_connection_that_never_confirms_its_close_does_not_hold_the_slot_forever() {
        let viewers = Viewers::default();
        let viewer = viewers.admit(1).unwrap();
        let hangup = Hangup {
            close: Box::new(|| {}),
            closed: Box::pin(std::future::pending()),
        };
        let started = std::time::Instant::now();
        release(
            Some(hangup),
            viewer,
            Instant::now(),
            Duration::from_millis(80),
        )
        .await;
        assert!(started.elapsed() >= Duration::from_millis(80));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(viewers.open(), 0);
    }
}
