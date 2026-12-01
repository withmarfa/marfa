use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use rustls::server::ParsedCertificate;
use serde::Serialize;
use tokio::sync::watch;

use super::super::blobs::Hash;
use super::super::{attention, housekeeping};
use super::{
    ARCHIVE_LINE_LANE, DEVICE_OWNER_INSTANCE_LANE, Lie, ReleaseFeed, ReleaseProof, Resolved,
    SignInProvider, TYPE_DEFINITION, Volume,
};
use crate::db::Pulse;

const MAX_NTH: u32 = 1_000_000;
const MAX_FREE_BYTES: u64 = 9_007_199_254_740_991;
const MAX_DEADLINE_MS: u64 = 86_400_000;
const MAX_BLOB_HASHES: usize = 1_000;

const BEAT: Duration = Duration::from_millis(25);
const JOB_POINT: &str = "housekeeping:";
/// The time one series may take to unfold in a read of occurrences.
const UNFOLD_DEADLINE: &str = "unfold-deadline";
/// What a `free` fault holds for a volume whose free space cannot be read.
const FREE_UNKNOWN: u64 = u64::MAX;
const STORE_CHECK_DEADLINE: &str = "store-check-deadline";
const RELEASE_FEED: &str = "release-feed";
const RELEASE_PROOF: &str = "release-proof";
const STAND_IN: &str = "stand-in";
const SIGN_IN_PROVIDER: &str = "sign-in-provider";
const SIGN_IN_DEADLINE: &str = "sign-in-deadline";
const LOSE_BLOB: &str = "lose:blob";
const UNREADABLE_BLOB: &str = "damage:blob-unreadable";
const DAMAGE_BLOB: &str = "damage:blob";
const LIES: [(&str, Lie); 3] = [
    (LOSE_BLOB, Lie::Lost),
    (UNREADABLE_BLOB, Lie::Unreadable),
    (DAMAGE_BLOB, Lie::Damaged),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Hold,
    Fail,
    Refuse,
}

impl Kind {
    const fn prefix(self) -> &'static str {
        match self {
            Kind::Hold => "hold",
            Kind::Fail => "fail",
            Kind::Refuse => "refuse",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Argument {
    None,
    Nth,
    Write,
}

#[derive(Debug)]
pub struct Point {
    pub kind: Kind,
    pub name: &'static str,
    pub argument: Argument,
}

macro_rules! points {
    ($($constant:ident = $kind:ident $name:literal $argument:ident;)*) => {
        $(pub const $constant: &Point = &Point {
            kind: Kind::$kind,
            name: $name,
            argument: Argument::$argument,
        };)*
        const POINTS: &[&Point] = &[$($constant),*];
    };
}

point_list!(points);

const ATTENTION: &str = "attention";

fn check_names() -> String {
    let names: Vec<&str> = attention::CHECKS.iter().map(|(check, _)| *check).collect();
    names.join(", ")
}

impl Volume {
    const fn name(self) -> &'static str {
        match self {
            Volume::Database => "free:database",
            Volume::Blobs => "free:blobs",
            Volume::Backups => "free:backups",
        }
    }

    const fn size_name(self) -> &'static str {
        match self {
            Volume::Database => "size:database",
            Volume::Blobs => "size:blobs",
            Volume::Backups => "size:backups",
        }
    }
}

const HIDE_POSITION: &str = "hide:webhook-position";
const HIDE_EVENTS: &str = "hide:event";
const RESOLVE: &str = "resolve:";
const TRUST: &str = "trust:";
/// The argument prefix that makes every lookup of a host take the milliseconds after it.
const STALL: &str = "stall:";
/// The argument suffix that has a `fail` fault act on every reach of its write.
const ALWAYS: &str = "always";

const FAIL_JOB: &Point = &Point {
    kind: Kind::Fail,
    name: "housekeeping:<job>",
    argument: Argument::Nth,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Aim {
    action: Option<String>,
    /// `None` acts on every reach.
    nth: Option<u32>,
}

#[derive(Debug)]
struct Armed {
    name: String,
    arg: Option<String>,
    aim: Option<Aim>,
    seen: u32,
    fired: u32,
    number: Option<u64>,
    gate: watch::Sender<bool>,
    waiting: Arc<AtomicU64>,
    held_when_answered: Option<Vec<String>>,
    hashes: HashSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Listed {
    pub name: String,
    pub arg: Option<String>,
    pub waiting: u64,
    pub fired: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held_when_answered: Option<Vec<String>>,
}

#[must_use]
pub struct Released {
    names: Vec<String>,
}

/// Each admitted write's number and audit action, in the order the writer runs them.
type Queue = Arc<Mutex<Vec<(u64, Option<&'static str>)>>>;

#[derive(Debug, Default)]
pub struct Faults {
    armed: Mutex<Vec<Armed>>,
    queued: Queue,
    next_queued: AtomicU64,
}

/// A write the writer has admitted and not yet started, listed until it is dropped.
pub struct QueuedWrite {
    queued: Queue,
    number: u64,
}

impl QueuedWrite {
    pub fn started(self) {}
}

impl Drop for QueuedWrite {
    fn drop(&mut self) {
        self.queued
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(number, _)| *number != self.number);
    }
}

fn point(kind: Kind, name: &str) -> Option<&'static Point> {
    POINTS
        .iter()
        .find(|point| point.kind == kind && point.name == name)
        .copied()
}

fn nth(text: &str) -> Option<u32> {
    let plain = text.bytes().all(|byte| byte.is_ascii_digit()) && !text.starts_with('0');
    plain
        .then(|| text.parse::<u32>().ok())
        .flatten()
        .filter(|value| (1..=MAX_NTH).contains(value))
}

fn is_action(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_.-".contains(&byte)
        })
}

fn aim(point: &Point, arg: Option<&str>) -> Result<Option<Aim>, String> {
    let name = point.name;
    let Some(arg) = arg else {
        let counted = point.kind != Kind::Hold && point.argument != Argument::None;
        return Ok(counted.then_some(Aim {
            action: None,
            nth: Some(1),
        }));
    };
    if point.argument == Argument::None {
        return Err(format!("{name} takes no argument"));
    }
    if let Some(whole) = nth(arg) {
        return Ok(Some(Aim {
            action: None,
            nth: Some(whole),
        }));
    }
    if point.argument != Argument::Write {
        return Err(format!(
            "{name} takes the number of the time it acts, from 1"
        ));
    }
    let (action, count) = match arg.rsplit_once('@') {
        Some((action, ALWAYS)) if point.kind == Kind::Fail => (action, Some(None)),
        Some((action, count)) => (action, nth(count).map(Some)),
        None => (arg, Some(Some(1))),
    };
    match count.filter(|_| is_action(action)) {
        Some(nth) => Ok(Some(Aim {
            action: Some(action.to_string()),
            nth,
        })),
        None => Err(format!(
            "{name} takes <n>, <action>, <action>@<n> or, to fail, <action>@{ALWAYS}"
        )),
    }
}

fn judge_job(
    kind: &str,
    job: &str,
    arg: Option<&str>,
) -> Result<(Option<Aim>, Option<u64>), String> {
    if !housekeeping::is_job(job) {
        return Err(format!("no job is named {job}"));
    }
    match (kind, arg) {
        ("fail", _) if !housekeeping::runs_statements(job) => {
            Err(format!("{job} runs no database statement"))
        }
        ("fail", _) => Ok((aim(FAIL_JOB, arg)?, None)),
        ("hold" | "release", None) => Ok((None, None)),
        ("hold" | "release", Some(_)) => Err(format!("{kind}:{JOB_POINT}{job} takes no argument")),
        _ => Err(format!("{kind} is not a fault on a job")),
    }
}

fn milliseconds(arg: Option<&str>) -> Result<u64, String> {
    arg.filter(|text| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|text| text.parse::<u64>().ok())
        .filter(|ms| (1..=MAX_DEADLINE_MS).contains(ms))
        .ok_or_else(|| {
            format!("a deadline takes a whole number of ms, from 1 to {MAX_DEADLINE_MS}")
        })
}

fn deadline_of(job: &str, arg: Option<&str>) -> Result<u64, String> {
    if !housekeeping::is_job(job) {
        return Err(format!("no job is named {job}"));
    }
    milliseconds(arg)
}

fn blob_hashes(arg: Option<&str>) -> Result<HashSet<String>, String> {
    let hashes: Vec<&str> = arg
        .filter(|arg| !arg.is_empty())
        .map_or_else(Vec::new, |arg| arg.split(',').collect());
    if hashes.is_empty()
        || hashes.len() > MAX_BLOB_HASHES
        || !hashes.iter().all(|h| Hash::parse(h).is_ok())
    {
        return Err(format!(
            "a blob fault takes up to {MAX_BLOB_HASHES} sha256: names separated by ,"
        ));
    }
    Ok(hashes.into_iter().map(str::to_string).collect())
}

fn unfold_deadline_of(arg: Option<&str>) -> Result<u64, String> {
    arg.filter(|text| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|text| text.parse::<u64>().ok())
        .filter(|check| (1..=u64::from(MAX_NTH)).contains(check))
        .ok_or_else(|| {
            format!("{UNFOLD_DEADLINE} takes a deadline check number, from 1 to {MAX_NTH}")
        })
}
const LIMIT_LANES: [&str; 2] = [DEVICE_OWNER_INSTANCE_LANE, ARCHIVE_LINE_LANE];
const MAX_LIMIT: u64 = 1_000_000;

const UNREADABLE_STORED: [&str; 1] = [TYPE_DEFINITION];

fn is_stored_id(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && text.len() <= 128
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn hidden_range(text: &str) -> Option<(i64, i64)> {
    let id = |part: &str| {
        (!part.starts_with('0') && part.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| part.parse::<i64>().ok())
            .flatten()
            .filter(|id| *id >= 1)
    };
    let (first, last) = match text.split_once('-') {
        Some((first, last)) => (id(first)?, id(last)?),
        None => (id(text)?, id(text)?),
    };
    (first <= last).then_some((first, last))
}

fn judge_hide(rest: &str, arg: Option<&str>) -> Result<(Option<Aim>, Option<u64>), String> {
    match (rest, arg) {
        ("webhook-position", None) => Ok((None, None)),
        ("webhook-position", Some(_)) => Err(format!("{HIDE_POSITION} takes no argument")),
        ("event", Some(text)) if hidden_range(text).is_some() => Ok((None, None)),
        ("event", _) => Err(format!(
            "{HIDE_EVENTS} takes an event id, or two joined by -, from 1"
        )),
        _ => Err(format!("no hide is named {rest}")),
    }
}

fn judge(name: &str, arg: Option<&str>) -> Result<(Option<Aim>, Option<u64>), String> {
    if name == STORE_CHECK_DEADLINE || name == SIGN_IN_DEADLINE {
        return milliseconds(arg).map(|ms| (None, Some(ms)));
    }
    let (kind, rest) = name.split_once(':').unwrap_or((name, ""));
    if let Some(job) = rest.strip_prefix(JOB_POINT) {
        return judge_job(kind, job, arg);
    }
    match kind {
        "hold" | "fail" | "refuse" => {
            let kind = match kind {
                "hold" => Kind::Hold,
                "fail" => Kind::Fail,
                _ => Kind::Refuse,
            };
            let found = point(kind, rest)
                .ok_or_else(|| format!("no {} point is named {rest}", kind.prefix()))?;
            let aimed = aim(found, arg)?;
            if let (true, Some(Aim { action, .. })) = (rest == ATTENTION, &aimed) {
                let known = attention::CHECKS
                    .iter()
                    .any(|(check, _)| Some(*check) == action.as_deref());
                if !known {
                    return Err(format!(
                        "{rest} takes the check it acts on: {}",
                        check_names()
                    ));
                }
            }
            Ok((aimed, None))
        }
        "release" => {
            point(Kind::Hold, rest).ok_or_else(|| format!("no hold point is named {rest}"))?;
            match arg {
                None => Ok((None, None)),
                Some(_) => Err("a release fault takes no argument".to_string()),
            }
        }
        "free" | "size" => {
            if !["database", "blobs", "backups"].contains(&rest) {
                return Err(format!(
                    "{rest} is not a volume: database, blobs or backups"
                ));
            }
            if arg == Some("unknown") {
                return Ok((None, Some(FREE_UNKNOWN)));
            }
            let bytes = arg
                .filter(|text| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|text| text.parse::<u64>().ok())
                .filter(|bytes| *bytes <= MAX_FREE_BYTES)
                .ok_or_else(|| {
                    format!("a {kind} fault takes a whole number of bytes, or unknown")
                })?;
            Ok((None, Some(bytes)))
        }
        "deadline" => deadline_of(rest, arg).map(|ms| (None, Some(ms))),
        UNFOLD_DEADLINE if rest.is_empty() => {
            unfold_deadline_of(arg).map(|check| (None, Some(check)))
        }
        "resolve" => {
            if rest.is_empty()
                || !rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
            {
                return Err("a resolve fault is named for a host name".to_string());
            }
            let arg = arg.ok_or("a resolve fault takes the addresses the host resolves to")?;
            match arg.strip_prefix(STALL) {
                Some(ms) => milliseconds(Some(ms))
                    .map(|ms| (None, Some(ms)))
                    .map_err(|_| {
                        format!("{STALL} takes a whole number of ms, up to {MAX_DEADLINE_MS}")
                    }),
                None => answers(arg).map(|_| (None, None)),
            }
        }
        "trust" => {
            if rest.is_empty()
                || !rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
            {
                return Err("a trust fault is named for a host name".to_string());
            }
            match arg.and_then(one_certificate) {
                Some(_) => Ok((None, None)),
                None => Err("a trust fault takes one PEM certificate section and nothing else".to_string()),
            }
        }
        "limit" => {
            if !LIMIT_LANES.contains(&rest) {
                return Err(format!(
                    "{rest} is not a limit: {}",
                    LIMIT_LANES.join(" or ")
                ));
            }
            let count = arg
                .filter(|text| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|text| text.parse::<u64>().ok())
                .filter(|count| (1..=MAX_LIMIT).contains(count))
                .ok_or_else(|| {
                    format!("a limit fault takes a whole number, from 1 to {MAX_LIMIT}")
                })?;
            Ok((None, Some(count)))
        }
        "unreadable" => {
            if !UNREADABLE_STORED.contains(&rest) {
                return Err(format!(
                    "{rest} is not stored here: {}",
                    UNREADABLE_STORED.join(" or ")
                ));
            }
            if arg.is_some_and(is_stored_id) {
                Ok((None, None))
            } else {
                Err("an unreadable fault takes the ID of the stored value".to_string())
            }
        }
        "hide" => judge_hide(rest, arg),
        SIGN_IN_PROVIDER if rest.is_empty() => {
            let origin = arg
                .and_then(|text| url::Url::parse(text).ok())
                .is_some_and(|url| {
                    matches!(url.scheme(), "http" | "https")
                        && url.host().is_some()
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.path() == "/"
                        && url.query().is_none()
                });
            if origin {
                Ok((None, None))
            } else {
                Err(format!(
                    "{SIGN_IN_PROVIDER} takes the http or https origin that stands in for a sign-in provider"
                ))
            }
        }
        RELEASE_FEED if rest.is_empty() => {
            let plain = arg
                .and_then(|text| url::Url::parse(text).ok())
                .is_some_and(|url| {
                    matches!(url.scheme(), "http" | "https")
                        && url.host().is_some()
                        && url.username().is_empty()
                        && url.password().is_none()
                });
            if plain {
                Ok((None, None))
            } else {
                Err(format!(
                    "{RELEASE_FEED} takes the http or https address the release check asks"
                ))
            }
        }
        RELEASE_PROOF if rest.is_empty() => {
            if arg == Some(STAND_IN) {
                Ok((None, None))
            } else {
                Err(format!("{RELEASE_PROOF} takes {STAND_IN}"))
            }
        }
        _ => Err(
            "a fault is named hold:<point>, fail:<point>, refuse:<point>, release:<point>, \
             deadline:<job>, unfold-deadline, free:<volume>, size:<volume>, resolve:<host>, trust:<host>, limit:<lane>, \
             unreadable:<stored>, lose:blob, damage:blob, damage:blob-unreadable, \
             store-check-deadline, hide:event, hide:webhook-position, release-feed, release-proof, sign-in-provider \
             or sign-in-deadline"
                .to_string(),
        ),
    }
}

/// One answer for each lookup, separated by `;`, each a list of addresses separated by `,`.
fn answers(arg: &str) -> Result<Vec<Resolved>, String> {
    let refused = || {
        format!(
            "{arg} is not what a host resolves to: write the addresses of each lookup \
             separated by ',', the lookups separated by ';', and an address as <judged>><reached> \
             to judge one and reach another"
        )
    };
    arg.split(';')
        .map(|lookup| {
            let mut resolved = Resolved {
                judged: Vec::new(),
                reached: Vec::new(),
            };
            for entry in lookup.split(',') {
                let (judged, reached) = entry.split_once('>').unwrap_or((entry, entry));
                resolved
                    .judged
                    .push(judged.trim().parse().map_err(|_| refused())?);
                resolved
                    .reached
                    .push(reached.trim().parse().map_err(|_| refused())?);
            }
            Ok(resolved)
        })
        .collect()
}

/// Host names are matched without regard to case, so a fault is stored under one spelling.
fn normal(name: &str) -> std::borrow::Cow<'_, str> {
    if name.starts_with(RESOLVE) || name.starts_with(TRUST) {
        name.to_ascii_lowercase().into()
    } else {
        name.into()
    }
}

const PEM_BEGIN: &str = "-----BEGIN CERTIFICATE-----";
const PEM_END: &str = "-----END CERTIFICATE-----";

/// The DER of a PEM text that is one X.509 certificate's section and nothing else but whitespace.
fn one_certificate(pem: &str) -> Option<CertificateDer<'static>> {
    let text = pem.trim();
    if !text.starts_with(PEM_BEGIN)
        || !text.ends_with(PEM_END)
        || text.matches("-----BEGIN ").count() != 1
        || text.matches("-----END ").count() != 1
    {
        return None;
    }
    let certificate = CertificateDer::from_pem_slice(text.as_bytes()).ok()?;
    ParsedCertificate::try_from(&certificate).ok()?;
    Some(certificate)
}

/// The certificate alone, as PEM, so no other text the argument carried is kept or listed.
fn certificate_pem(certificate: &CertificateDer<'_>) -> String {
    let encoded = STANDARD.encode(certificate.as_ref());
    let mut pem = format!("{PEM_BEGIN}\n");
    for line in encoded.as_bytes().chunks(64) {
        pem.push_str(&String::from_utf8_lossy(line));
        pem.push('\n');
    }
    pem.push_str(PEM_END);
    pem.push('\n');
    pem
}

struct Waiting(Arc<AtomicU64>);

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Faults {
    fn armed(&self) -> MutexGuard<'_, Vec<Armed>> {
        self.armed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Re-arming starts a fault again; a hold's waiters stay held. A refused fault is never armed.
    pub fn set(&self, name: &str, arg: Option<&str>) -> Result<(), String> {
        let (aim, number, hashes) = if LIES.iter().any(|(lie, _)| *lie == name) {
            (None, None, blob_hashes(arg)?)
        } else {
            let (aim, number) = judge(name, arg)?;
            (aim, number, HashSet::new())
        };
        let name = normal(name);
        let name = name.as_ref();
        let mut armed = self.armed();
        let arg = if name.starts_with(TRUST) {
            arg.and_then(one_certificate)
                .map(|certificate| certificate_pem(&certificate))
        } else {
            arg.map(str::to_string)
        };
        if let Some(fault) = armed.iter_mut().find(|fault| fault.name == name) {
            fault.arg = arg;
            fault.aim = aim;
            fault.number = number;
            fault.seen = 0;
            fault.fired = 0;
            fault.held_when_answered = None;
            fault.hashes = hashes;
        } else {
            armed.push(Armed {
                name: name.to_string(),
                arg,
                aim,
                seen: 0,
                fired: 0,
                number,
                gate: watch::Sender::new(false),
                waiting: Arc::default(),
                held_when_answered: None,
                hashes,
            });
        }
        Ok(())
    }

    pub fn clear(&self, name: Option<&str>) {
        let name = name.map(normal);
        self.armed().retain(|fault| {
            let keep = name.as_deref().is_some_and(|name| fault.name != name);
            if !keep {
                fault.gate.send_replace(true);
            }
            keep
        });
    }

    pub fn list(&self) -> Vec<Listed> {
        self.armed()
            .iter()
            .map(|fault| Listed {
                name: fault.name.clone(),
                arg: fault.arg.clone(),
                waiting: fault.waiting.load(Ordering::SeqCst),
                fired: fault.fired,
                held_when_answered: fault.held_when_answered.clone(),
            })
            .collect()
    }

    pub fn queue_write(&self, action: Option<&'static str>) -> QueuedWrite {
        let number = self.next_queued.fetch_add(1, Ordering::SeqCst);
        self.queued
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((number, action));
        QueuedWrite {
            queued: self.queued.clone(),
            number,
        }
    }

    /// The audit action of each write waiting on the writer, in the order it will run.
    pub fn queued_writes(&self) -> Vec<Option<&'static str>> {
        self.queued
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(_, action)| *action)
            .collect()
    }

    /// An uncounted hold selects every caller.
    fn selected(
        &self,
        point: &str,
        action: Option<&str>,
    ) -> Option<(watch::Receiver<bool>, Waiting)> {
        let name = format!("hold:{point}");
        let mut armed = self.armed();
        let fault = armed.iter_mut().find(|fault| fault.name == name)?;
        if let Some(aim) = &fault.aim {
            if aim
                .action
                .as_deref()
                .is_some_and(|aimed| Some(aimed) != action)
            {
                return None;
            }
            fault.seen += 1;
            if aim.nth.is_some_and(|nth| fault.seen != nth) {
                return None;
            }
        }
        fault.waiting.fetch_add(1, Ordering::SeqCst);
        Some((fault.gate.subscribe(), Waiting(fault.waiting.clone())))
    }

    pub async fn hold(&self, point: &Point, action: Option<&str>) {
        if let Some((mut gate, _waiting)) = self.selected(point.name, action) {
            let _ = gate.wait_for(|open| *open).await;
        }
    }

    pub async fn hold_job(&self, job: &str) {
        let point = format!("{JOB_POINT}{job}");
        if let Some((mut gate, _waiting)) = self.selected(&point, None) {
            let _ = gate.wait_for(|open| *open).await;
        }
    }

    /// Holds a write with an open transaction; queued writes wait while it is held.
    pub fn hold_beating(&self, point: &Point, pulse: &Pulse) {
        if let Some((gate, _waiting)) = self.selected(point.name, None) {
            let _holding = pulse.hold();
            while !*gate.borrow() {
                std::thread::sleep(BEAT);
            }
        }
    }

    /// Holds a write that has an open transaction without beating, so writes queued behind it
    /// meet the busy budget as they would behind a long write.
    pub fn hold_writing(&self, point: &Point) {
        if let Some((gate, _waiting)) = self.selected(point.name, None) {
            while !*gate.borrow() {
                std::thread::sleep(BEAT);
            }
        }
    }

    pub fn hold_blocking(&self, point: &Point) {
        if let Some((mut gate, _waiting)) = self.selected(point.name, None) {
            let _ = tokio::runtime::Handle::current()
                .block_on(gate.wait_for(|open| *open))
                .map(|_| ());
        }
    }

    pub fn fail(&self, point: &Point, action: Option<&str>) -> bool {
        self.fail_named(point.name, action)
    }

    pub fn fail_job(&self, job: &str) -> bool {
        self.fail_named(&format!("{JOB_POINT}{job}"), None)
    }

    fn fail_named(&self, point: &str, action: Option<&str>) -> bool {
        let name = format!("fail:{point}");
        let mut armed = self.armed();
        let Some(fault) = armed.iter_mut().find(|fault| fault.name == name) else {
            return false;
        };
        let Some(aim) = &fault.aim else {
            return false;
        };
        if aim
            .action
            .as_deref()
            .is_some_and(|aimed| Some(aimed) != action)
        {
            return false;
        }
        fault.seen += 1;
        if aim.nth.is_some_and(|nth| fault.seen != nth) {
            return false;
        }
        fault.fired += 1;
        true
    }

    /// Each lookup fires once; the last scripted answer repeats.
    pub fn resolve(&self, host: &str) -> Option<Resolved> {
        let name = format!("{RESOLVE}{}", host.to_ascii_lowercase());
        let mut armed = self.armed();
        let fault = armed.iter_mut().find(|fault| fault.name == name)?;
        let lookups = answers(fault.arg.as_deref()?).ok()?;
        let at = (fault.seen as usize).min(lookups.len().saturating_sub(1));
        fault.seen = fault.seen.saturating_add(1);
        fault.fired += 1;
        lookups.into_iter().nth(at)
    }

    /// The one certificate a metadata document fetch from `host` accepts, byte for byte.
    pub fn trusted_certificate(&self, host: &str) -> Option<CertificateDer<'static>> {
        let name = format!("{TRUST}{}", host.to_ascii_lowercase());
        let mut armed = self.armed();
        let fault = armed.iter_mut().find(|fault| fault.name == name)?;
        let certificate = fault.arg.as_deref().and_then(one_certificate)?;
        fault.fired += 1;
        Some(certificate)
    }

    /// How long a lookup of `host` takes before it answers, when a fault stalls it.
    pub fn stall(&self, host: &str) -> Option<Duration> {
        let name = format!("{RESOLVE}{}", host.to_ascii_lowercase());
        let mut armed = self.armed();
        let fault = armed
            .iter_mut()
            .find(|fault| fault.name == name && fault.number.is_some())?;
        fault.fired += 1;
        fault.number.map(Duration::from_millis)
    }

    pub fn deadline(&self, job: &str) -> Option<Duration> {
        let name = format!("deadline:{job}");
        self.armed()
            .iter()
            .find(|fault| fault.name == name)
            .and_then(|fault| fault.number)
            .map(Duration::from_millis)
    }

    /// How long a store is given to answer, when a test has shortened it.
    pub fn store_check_deadline(&self) -> Option<Duration> {
        self.armed()
            .iter()
            .find(|fault| fault.name == STORE_CHECK_DEADLINE)
            .and_then(|fault| fault.number)
            .map(Duration::from_millis)
    }

    /// What a blob fault makes the disk store read of `hash`, if one names it.
    pub fn lie(&self, hash: &str) -> Option<Lie> {
        let armed = self.armed();
        LIES.iter()
            .find(|(name, _)| {
                armed
                    .iter()
                    .any(|fault| fault.name == *name && fault.hashes.contains(hash))
            })
            .map(|(_, lie)| *lie)
    }

    /// The disk store deleted `hash`, which ends every blob fault on it, or placed it,
    /// which ends only its loss.
    pub fn heal(&self, hash: &str, placed: bool) {
        for fault in self.armed().iter_mut() {
            if fault.name == LOSE_BLOB
                || (!placed && (fault.name == DAMAGE_BLOB || fault.name == UNREADABLE_BLOB))
            {
                fault.hashes.remove(hash);
            }
        }
    }

    pub fn release_feed(&self) -> ReleaseFeed {
        self.armed()
            .iter()
            .find(|fault| fault.name == RELEASE_FEED)
            .and_then(|fault| fault.arg.clone())
            .map_or(ReleaseFeed::Nowhere, ReleaseFeed::At)
    }

    pub fn release_proof(&self) -> ReleaseProof {
        let stand_in = self.armed().iter().any(|fault| fault.name == RELEASE_PROOF);
        if stand_in {
            ReleaseProof::StandIn
        } else {
            ReleaseProof::Sigstore
        }
    }

    pub fn sign_in_provider(&self) -> SignInProvider {
        self.armed()
            .iter()
            .find(|fault| fault.name == SIGN_IN_PROVIDER)
            .and_then(|fault| fault.arg.clone())
            .map_or(SignInProvider::Nowhere, SignInProvider::At)
    }

    pub fn sign_in_deadline(&self) -> Option<Duration> {
        self.armed()
            .iter()
            .find(|fault| fault.name == SIGN_IN_DEADLINE)
            .and_then(|fault| fault.number)
            .map(Duration::from_millis)
    }

    pub fn unfold_deadline(&self) -> Option<u64> {
        self.armed()
            .iter()
            .find(|fault| fault.name == UNFOLD_DEADLINE)
            .and_then(|fault| fault.number)
    }

    pub fn limit(&self, lane: &str) -> Option<i64> {
        let name = format!("limit:{lane}");
        self.armed()
            .iter()
            .find(|fault| fault.name == name)
            .and_then(|fault| fault.number)
            .and_then(|count| i64::try_from(count).ok())
    }

    pub fn unreadable(&self, stored: &str, id: &str) -> bool {
        let name = format!("unreadable:{stored}");
        self.armed()
            .iter()
            .any(|fault| fault.name == name && fault.arg.as_deref() == Some(id))
    }

    /// What a `free` fault sets for the volume: its bytes, or `None` for free space that cannot be read.
    pub fn free(&self, volume: Volume) -> Option<Option<u64>> {
        self.armed()
            .iter()
            .find(|fault| fault.name == volume.name())
            .and_then(|fault| fault.number)
            .map(|bytes| (bytes != FREE_UNKNOWN).then_some(bytes))
    }

    /// What a `size` fault sets for the volume: its bytes, or `None` for a size that cannot be read.
    pub fn size(&self, volume: Volume) -> Option<Option<u64>> {
        self.armed()
            .iter()
            .find(|fault| fault.name == volume.size_name())
            .and_then(|fault| fault.number)
            .map(|bytes| (bytes != FREE_UNKNOWN).then_some(bytes))
    }

    /// Whether `refuse:<point>` is armed, without counting a refusal.
    pub fn is_refusing(&self, point: &Point) -> bool {
        let name = format!("refuse:{}", point.name);
        self.armed().iter().any(|fault| fault.name == name)
    }

    /// Whether `refuse:<point>` is armed. Each call that finds it counts one refusal.
    pub fn refusing(&self, point: &Point) -> bool {
        let name = format!("refuse:{}", point.name);
        let mut armed = self.armed();
        let Some(fault) = armed.iter_mut().find(|fault| fault.name == name) else {
            return false;
        };
        fault.fired += 1;
        true
    }

    pub fn hides_position(&self) -> bool {
        self.armed().iter().any(|fault| fault.name == HIDE_POSITION)
    }

    /// The ids `hide:event` makes the log read as absent.
    pub fn hidden_events(&self) -> Option<(i64, i64)> {
        self.armed()
            .iter()
            .find(|fault| fault.name == HIDE_EVENTS)
            .and_then(|fault| fault.arg.as_deref())
            .and_then(hidden_range)
    }

    pub fn health_admitted(&self) -> Option<Released> {
        let mut armed = self.armed();
        let mut names = Vec::new();
        let mut holds = Vec::new();
        for fault in armed.iter_mut() {
            if let Some(point) = fault.name.strip_prefix("release:")
                && fault.fired == 0
            {
                fault.fired = 1;
                names.push(fault.name.clone());
                holds.push(format!("hold:{point}"));
            }
        }
        armed.retain(|fault| {
            let keep = !holds.contains(&fault.name);
            if !keep {
                fault.gate.send_replace(true);
            }
            keep
        });
        (!names.is_empty()).then_some(Released { names })
    }

    pub fn health_answered(&self, released: Released) {
        let mut armed = self.armed();
        let held: Vec<String> = armed
            .iter()
            .filter(|fault| {
                fault.name.starts_with("hold:") && fault.waiting.load(Ordering::SeqCst) > 0
            })
            .map(|fault| fault.name.clone())
            .collect();
        for fault in armed.iter_mut() {
            if released.names.contains(&fault.name) {
                fault.held_when_answered = Some(held.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;
    use std::time::Duration;

    use super::*;

    fn refused(name: &str, arg: Option<&str>) -> bool {
        let faults = Faults::default();
        let refused = faults.set(name, arg).is_err();
        assert_eq!(faults.list().is_empty(), refused, "{name}");
        refused
    }

    #[test]
    fn a_trust_fault_holds_one_x509_certificate_and_clears_in_any_case() {
        let one = rcgen::generate_simple_self_signed(vec!["a.test".to_string()])
            .expect("a certificate")
            .cert
            .pem();
        let two = format!("{one}{one}");
        assert!(refused("trust:a.test", Some(&two)));
        let key = rcgen::KeyPair::generate().expect("a key").serialize_pem();
        assert!(refused("trust:a.test", Some(&format!("{one}{key}"))));
        assert!(refused("trust:a.test", Some(&format!("{key}{one}"))));
        assert!(refused(
            "trust:a.test",
            Some(&format!("{one}trailing text"))
        ));
        assert!(refused(
            "trust:a.test",
            Some(&format!("leading text\n{one}"))
        ));
        let padded = Faults::default();
        padded
            .set("trust:a.test", Some(&format!("\n  {one}\n\n")))
            .expect("a certificate with whitespace around it");
        assert_eq!(
            padded.list()[0].arg.as_deref(),
            Some(one.replace("\r\n", "\n").as_str())
        );
        let faults = Faults::default();
        faults
            .set("trust:Example.TEST", Some(&one))
            .expect("a trust fault");
        assert!(faults.trusted_certificate("example.test").is_some());
        faults.clear(Some("trust:Example.TEST"));
        assert!(faults.list().is_empty());
        assert!(faults.trusted_certificate("example.test").is_none());
        faults
            .set("resolve:Example.TEST", Some("8.8.8.8"))
            .expect("a resolve fault");
        faults.clear(Some("resolve:EXAMPLE.test"));
        assert!(faults.list().is_empty());
    }

    #[test]
    fn refuses_what_is_not_registered_and_arms_nothing() {
        assert!(refused("hold:nowhere", None));
        assert!(refused("fail:nowhere", None));
        assert!(refused("release:nowhere", None));
        assert!(refused("deadline:no-such-job", Some("1")));
        assert!(refused("free:elsewhere", Some("1")));
        assert!(refused("free:database", Some("9007199254740992")));
        assert!(refused("free:database", None));
        assert!(refused("limit:elsewhere", Some("1")));
        assert!(refused("limit:device-owner-instance", None));
        assert!(refused("limit:device-owner-instance", Some("0")));
        assert!(refused("limit:device-owner-instance", Some("1000001")));
        assert!(refused("something", None));
        assert!(refused("refuse:nowhere", None));
        assert!(refused("refuse:read", Some("1")));
        assert!(refused("free:database", Some("lots")));
        assert!(refused("size:elsewhere", Some("1")));
        assert!(refused("size:blobs", None));
        assert!(refused("size:blobs", Some("lots")));
        assert!(refused("hold:read-snapshot", Some("1")));
        assert!(refused("fail:lock", Some("item.create")));
        assert!(refused("fail:lock", Some("0")));
        assert!(refused("fail:lock", Some("01")));
        assert!(refused("fail:lock", Some("1000001")));
        assert!(refused("hold:write", Some("<action>@<n>")));
        assert!(refused("hold:write", Some("Item@1")));
        assert!(refused("hold:write", Some("item@")));
    }

    #[test]
    fn a_limit_lowers_a_lane_to_the_count_it_is_set_to() {
        let faults = Faults::default();
        assert_eq!(faults.limit("device-owner-instance"), None);
        faults
            .set("limit:device-owner-instance", Some("3"))
            .unwrap();
        assert_eq!(faults.limit("device-owner-instance"), Some(3));
        faults.clear(None);
        assert_eq!(faults.limit("device-owner-instance"), None);
    }

    #[test]
    fn an_unreadable_value_reads_as_damaged_for_its_id_alone() {
        let faults = Faults::default();
        assert!(!faults.unreadable(TYPE_DEFINITION, "a1"));
        faults
            .set("unreadable:type-definition", Some("a1"))
            .unwrap();
        assert!(faults.unreadable(TYPE_DEFINITION, "a1"));
        assert!(!faults.unreadable(TYPE_DEFINITION, "a2"));
        faults
            .set("unreadable:type-definition", Some("a2"))
            .unwrap();
        assert!(!faults.unreadable(TYPE_DEFINITION, "a1"));
        assert!(faults.unreadable(TYPE_DEFINITION, "a2"));
        faults.clear(None);
        assert!(!faults.unreadable(TYPE_DEFINITION, "a2"));
    }

    #[test]
    fn refuses_an_unreadable_value_nothing_reads_and_an_argument_that_is_no_id() {
        assert!(refused("unreadable:elsewhere", Some("a1")));
        assert!(refused("unreadable:sign-in-record", Some("a1")));
        assert!(refused("unreadable:type-definition", None));
        for arg in ["", " ", "a b", "/x", "-a"] {
            assert!(refused("unreadable:type-definition", Some(arg)), "{arg}");
        }
        assert!(refused(
            "unreadable:type-definition",
            Some(&"a".repeat(129))
        ));
        assert!(!refused(
            "unreadable:type-definition",
            Some(&"a".repeat(128))
        ));
    }

    #[test]
    fn takes_a_job_only_by_a_name_this_build_runs() {
        assert!(refused("hold:housekeeping:no-such-job", None));
        assert!(refused("release:housekeeping:no-such-job", None));
        assert!(refused("fail:housekeeping:no-such-job", None));
        assert!(refused("fail:housekeeping:heartbeat", None));
        assert!(refused("deadline:trash-purge", None));
        assert!(refused("deadline:trash-purge", Some("0")));
        assert!(refused("deadline:trash-purge", Some("86400001")));
        assert!(!refused("deadline:trash-purge", Some("86400000")));
        assert!(!refused("hold:housekeeping:trash-purge", None));
        assert!(!refused("release:housekeeping:trash-purge", None));
        assert!(!refused("fail:housekeeping:trash-purge", Some("2")));
        assert!(!refused("deadline:trash-purge", Some("300")));
    }

    #[test]
    fn an_attention_fault_names_a_check_this_build_runs() {
        assert!(refused("fail:attention", None));
        assert!(refused("hold:attention", Some("elsewhere")));
        assert!(refused("fail:attention", Some("keys@0")));
        assert!(!refused("fail:attention", Some("keys")));
        assert!(!refused("hold:attention", Some("folders@2")));
    }

    #[test]
    fn the_unfold_deadline_names_a_deadline_check() {
        assert!(refused("unfold-deadline", None));
        assert!(refused("unfold-deadline", Some("0")));
        assert!(refused("unfold-deadline", Some("soon")));
        assert!(refused("unfold-deadline", Some("1000001")));
        assert!(!refused("unfold-deadline", Some("1000000")));
        let faults = Faults::default();
        assert_eq!(faults.unfold_deadline(), None);
        faults.set("unfold-deadline", Some("1")).unwrap();
        assert_eq!(faults.unfold_deadline(), Some(1));
    }

    #[test]
    fn takes_the_session_points_with_a_count_alone() {
        for name in ["session-lookup", "session-delete", "session-use"] {
            assert!(!refused(&format!("fail:{name}"), None));
            assert!(!refused(&format!("fail:{name}"), Some("2")));
            assert!(refused(&format!("fail:{name}"), Some("item.create")));
            assert!(refused(&format!("hold:{name}"), None));
        }
    }

    #[test]
    fn a_refusal_stays_until_cleared_and_counts_each_refusal() {
        let faults = Faults::default();
        faults.set("refuse:read", None).unwrap();
        assert!(faults.refusing(REFUSE_READ));
        assert!(faults.refusing(REFUSE_READ));
        assert!(!faults.refusing(REFUSE_WRITE));
        assert_eq!(faults.list()[0].fired, 2);
        faults.clear(None);
        assert!(!faults.refusing(REFUSE_READ));
    }

    #[test]
    fn a_volume_size_is_set_in_bytes_or_unknown_beside_its_free_space() {
        let faults = Faults::default();
        assert_eq!(faults.size(Volume::Blobs), None);
        faults.set("size:blobs", Some("4096")).unwrap();
        assert_eq!(faults.size(Volume::Blobs), Some(Some(4096)));
        assert_eq!(faults.free(Volume::Blobs), None);
        assert_eq!(faults.size(Volume::Database), None);
        faults.set("size:blobs", Some("unknown")).unwrap();
        assert_eq!(faults.size(Volume::Blobs), Some(None));
    }

    #[test]
    fn free_space_is_set_in_bytes_or_unknown() {
        let faults = Faults::default();
        assert_eq!(faults.free(Volume::Blobs), None);
        faults.set("free:blobs", Some("2048")).unwrap();
        assert_eq!(faults.free(Volume::Blobs), Some(Some(2048)));
        faults.set("free:blobs", Some("unknown")).unwrap();
        assert_eq!(faults.free(Volume::Blobs), Some(None));
    }

    #[test]
    fn takes_the_points_the_fixtures_arm() {
        for (name, arg) in [
            ("hold:bulk-page", Some("2")),
            ("hold:blob-read", None),
            ("hold:blob-read", Some("2")),
            ("fail:health-write", None),
            ("refuse:read", None),
            ("refuse:write", None),
            ("refuse:write-lock", None),
            ("refuse:blob-store", None),
            ("free:database", Some("unknown")),
        ] {
            assert!(!refused(name, arg), "{name}");
        }
        assert!(refused("hold:bulk-page", Some("two")));
    }

    #[test]
    fn takes_hides_and_scripted_lookups_in_their_own_forms() {
        assert!(!refused("hide:webhook-position", None));
        assert!(refused("hide:webhook-position", Some("1")));
        assert!(!refused("hide:event", Some("7")));
        assert!(!refused("hide:event", Some("1-9")));
        assert!(refused("hide:event", Some("9-1")));
        assert!(refused("hide:event", Some("0")));
        assert!(refused("hide:event", None));
        assert!(refused("hide:elsewhere", None));
        assert!(refused("trust:", Some("-----BEGIN CERTIFICATE-----")));
        assert!(refused("trust:a.test", None));
        assert!(refused("trust:a.test", Some("not a certificate")));
        assert!(refused(
            "trust:a.test",
            Some("-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n")
        ));
        assert!(refused("resolve:", Some("127.0.0.1")));
        assert!(refused("resolve:a.test", None));
        assert!(refused("resolve:a.test", Some("not-an-address")));
        assert!(!refused(
            "resolve:a.test",
            Some("93.184.216.34>127.0.0.1;::1")
        ));
    }

    #[test]
    fn a_stalled_host_is_stalled_and_not_scripted() {
        let faults = Faults::default();
        faults.set("resolve:Slow.test", Some("stall:250")).unwrap();
        assert_eq!(faults.stall("slow.test"), Some(Duration::from_millis(250)));
        assert!(faults.set("resolve:slow.test", Some("stall:soon")).is_err());
        assert_eq!(faults.resolve("slow.test"), None);
        assert_eq!(faults.stall("other.test"), None);
        assert_eq!(faults.list()[0].fired, 1);
    }

    #[test]
    fn a_scripted_lookup_answers_in_turn_and_repeats_the_last() {
        let faults = Faults::default();
        faults
            .set(
                "resolve:Rebind.test",
                Some("93.184.216.34>127.0.0.1;::1,10.0.0.1"),
            )
            .unwrap();
        let ip = |text: &str| text.parse::<IpAddr>().unwrap();
        let first = faults.resolve("rebind.test").unwrap();
        assert_eq!(first.judged, vec![ip("93.184.216.34")]);
        assert_eq!(first.reached, vec![ip("127.0.0.1")]);
        let later = Resolved {
            judged: vec![ip("::1"), ip("10.0.0.1")],
            reached: vec![ip("::1"), ip("10.0.0.1")],
        };
        assert_eq!(faults.resolve("rebind.test").unwrap(), later);
        assert_eq!(faults.resolve("rebind.test").unwrap(), later);
        assert_eq!(faults.resolve("other.test"), None);
        assert_eq!(faults.list()[0].fired, 3);
    }

    #[test]
    fn takes_every_form_of_a_write_argument() {
        for arg in [None, Some("3"), Some("item.create"), Some("item.create@2")] {
            assert!(!refused("fail:commit", arg));
        }
    }

    #[test]
    fn a_fail_acts_once_on_the_reach_it_is_aimed_at() {
        let faults = Faults::default();
        faults.set("fail:commit", Some("item.create@2")).unwrap();
        assert!(!faults.fail(FAIL_COMMIT, Some("item.update")));
        assert!(!faults.fail(FAIL_COMMIT, Some("item.create")));
        assert!(faults.fail(FAIL_COMMIT, Some("item.create")));
        assert!(!faults.fail(FAIL_COMMIT, Some("item.create")));
        assert_eq!(faults.list()[0].fired, 1);
    }

    #[test]
    fn a_fail_aimed_always_acts_on_every_reach_of_its_write() {
        let faults = Faults::default();
        faults
            .set("fail:commit", Some("item.create@always"))
            .unwrap();
        assert!(!faults.fail(FAIL_COMMIT, Some("item.update")));
        assert!(faults.fail(FAIL_COMMIT, Some("item.create")));
        assert!(faults.fail(FAIL_COMMIT, Some("item.create")));
        assert_eq!(faults.list()[0].fired, 2);
        assert!(refused("hold:write", Some("item.create@always")));
    }

    #[test]
    fn a_store_check_deadline_takes_milliseconds_alone() {
        assert!(refused("store-check-deadline", None));
        assert!(refused("store-check-deadline", Some("0")));
        assert!(refused("store-check-deadline:disk", Some("10")));
        let faults = Faults::default();
        faults.set("store-check-deadline", Some("200")).unwrap();
        assert_eq!(
            faults.store_check_deadline(),
            Some(Duration::from_millis(200))
        );
    }

    #[test]
    fn a_blob_fault_names_its_blobs_and_ends_as_the_store_deletes_or_places_them() {
        let (one, two) = (
            format!("sha256:{}", "a".repeat(64)),
            format!("sha256:{}", "b".repeat(64)),
        );
        assert!(refused("lose:blob", None));
        assert!(refused("lose:blob", Some("")));
        assert!(refused("damage:blob", Some(&"a".repeat(64))));
        assert!(refused("damage:blob", Some(&format!("{one},"))));
        assert!(refused("damage:blob", Some(&one.to_uppercase())));
        assert!(refused("lose:blobs", Some(&one)));
        let many = vec![one.as_str(); MAX_BLOB_HASHES + 1].join(",");
        assert!(refused("lose:blob", Some(&many)));

        let faults = Faults::default();
        faults
            .set("damage:blob", Some(&format!("{one},{two}")))
            .unwrap();
        faults.set("lose:blob", Some(&one)).unwrap();
        assert_eq!(faults.lie(&one), Some(Lie::Lost));
        assert_eq!(faults.lie(&two), Some(Lie::Damaged));
        faults.heal(&one, true);
        assert_eq!(faults.lie(&one), Some(Lie::Damaged));
        faults.heal(&two, true);
        assert_eq!(faults.lie(&two), Some(Lie::Damaged));
        faults.heal(&two, false);
        assert_eq!(faults.lie(&two), None);
        faults.set("damage:blob", Some(&two)).unwrap();
        assert_eq!(faults.lie(&one), None);
        assert_eq!(faults.lie(&two), Some(Lie::Damaged));
        faults.set("damage:blob-unreadable", Some(&two)).unwrap();
        assert_eq!(faults.lie(&two), Some(Lie::Unreadable));
        faults.clear(Some("damage:blob-unreadable"));
        assert_eq!(faults.lie(&two), Some(Lie::Damaged));
    }

    #[tokio::test]
    async fn a_counted_hold_with_no_count_holds_every_caller() {
        let faults = Arc::new(Faults::default());
        faults.set("hold:blob-read", None).unwrap();
        let held: Vec<_> = (0..2)
            .map(|_| {
                let faults = faults.clone();
                tokio::spawn(async move { faults.hold(HOLD_BLOB_READ, None).await })
            })
            .collect();
        while faults.list()[0].waiting < 2 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        faults.set("hold:blob-read", Some("2")).unwrap();
        faults.hold(HOLD_BLOB_READ, None).await;
        faults.clear(None);
        for task in held {
            task.await.unwrap();
        }
    }

    async fn waiting_after(faults: &Arc<Faults>, reaches: usize, point: &'static Point) -> u64 {
        let tasks: Vec<_> = (0..reaches)
            .map(|_| {
                let faults = faults.clone();
                tokio::spawn(async move { faults.hold(point, None).await })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let waiting = faults.list()[0].waiting;
        faults.clear(None);
        for task in tasks {
            task.await.unwrap();
        }
        waiting
    }

    #[tokio::test]
    async fn an_unnumbered_hold_holds_every_reach() {
        for point in [HOLD_BLOB_READ, HOLD_BULK_PAGE, HOLD_WRITE] {
            let faults = Arc::new(Faults::default());
            faults.set(&format!("hold:{}", point.name), None).unwrap();
            assert_eq!(waiting_after(&faults, 3, point).await, 3, "{}", point.name);
        }
    }

    #[tokio::test]
    async fn a_numbered_hold_holds_only_that_reach() {
        let faults = Arc::new(Faults::default());
        faults.set("hold:blob-read", Some("2")).unwrap();
        assert_eq!(waiting_after(&faults, 3, HOLD_BLOB_READ).await, 1);
    }

    #[tokio::test]
    async fn a_hold_waits_until_it_is_cleared_and_counts_who_waits() {
        let faults = Arc::new(Faults::default());
        faults.set("hold:write", Some("key.create")).unwrap();
        let held = {
            let faults = faults.clone();
            tokio::spawn(async move { faults.hold(HOLD_WRITE, Some("key.create")).await })
        };
        while faults.list()[0].waiting == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        faults.hold(HOLD_WRITE, Some("key.create")).await;
        assert!(!held.is_finished());
        faults.clear(None);
        held.await.unwrap();
    }

    #[tokio::test]
    async fn a_release_clears_its_hold_when_health_is_admitted() {
        let faults = Faults::default();
        faults.set("hold:read-snapshot", None).unwrap();
        faults.set("hold:read-hydration", None).unwrap();
        faults.set("release:read-snapshot", None).unwrap();
        let released = faults.health_admitted().unwrap();
        assert!(faults.health_admitted().is_none());
        faults.health_answered(released);
        let listed = faults.list();
        let names: Vec<&str> = listed.iter().map(|fault| fault.name.as_str()).collect();
        assert_eq!(names, ["hold:read-hydration", "release:read-snapshot"]);
        assert_eq!(listed[1].fired, 1);
        assert_eq!(listed[1].held_when_answered, Some(Vec::new()));
    }
}
