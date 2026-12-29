//! Asks a new sign-in address, at a fixed path and following no redirect, whether it answers as this instance.

use std::io::Read;
use std::net::SocketAddr;
use std::sync::LazyLock;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Semaphore, SemaphorePermit};
use ureq::http::header;
use url::Url;

use super::App;
use super::addresses::Address;
use super::outbound::address::Machine;
use super::outbound::{self, Asker, Policy, Reach, To, UserAgent};
use super::refusal::{Code, Refusal};
use crate::settings::registry::ALLOW_PRIVATE_ADDRESSES;

const TIME: Duration = Duration::from_secs(5);
const MOST_ADDRESSES: usize = 16;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: u64 = 64 * 1024;

static IN_FLIGHT: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(2));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failed {
    Unreachable,
    TimedOut,
    NotThisInstance,
}

impl Failed {
    fn word(self) -> &'static str {
        match self {
            Failed::Unreachable => "unreachable",
            Failed::TimedOut => "timed_out",
            Failed::NotThisInstance => "not_this_instance",
        }
    }

    pub fn refusal(self) -> Refusal {
        let message = match self {
            Failed::Unreachable => {
                "Nothing answered at the new sign-in address, so it was not changed."
            }
            Failed::TimedOut => {
                "The new sign-in address did not answer in time, so it was not changed."
            }
            Failed::NotThisInstance => {
                "The new sign-in address did not answer as this instance, so it was not changed."
            }
        };
        Refusal::new(Code::SignInAddressCheckFailed, message).with_detail("reason", self.word())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checked {
    Asked(Result<(), Failed>),
    NeedsRecentSignIn,
}

pub fn to_json(checked: Checked) -> Value {
    match checked {
        Checked::Asked(Ok(())) => json!({ "passed": true }),
        Checked::Asked(Err(failed)) => json!({ "passed": false, "reason": failed.word() }),
        Checked::NeedsRecentSignIn => json!({ "passed": null, "reason": "needs_recent_sign_in" }),
    }
}

struct Asking {
    url: Url,
    pinned: Vec<SocketAddr>,
    left_out: bool,
    told: bool,
    _held: SemaphorePermit<'static>,
}

pub async fn check(app: &App, address: &Address) -> Result<(), Failed> {
    sent(app, prepared(app, address, true).await?).await
}

/// Without `allow_private_addresses`, asks only public addresses unless the caller `may_move`.
pub async fn check_for(app: &App, address: &Address, may_move: bool) -> Checked {
    match prepared(app, address, may_move).await {
        Err(failed) => Checked::Asked(Err(failed)),
        Ok(asking) if asking.pinned.is_empty() => Checked::NeedsRecentSignIn,
        Ok(asking) => {
            let left_out = asking.left_out;
            match sent(app, asking).await {
                Err(_) if left_out => Checked::NeedsRecentSignIn,
                answered => Checked::Asked(answered),
            }
        }
    }
}

async fn prepared(app: &App, address: &Address, may_move: bool) -> Result<Asking, Failed> {
    let url = Url::parse(address.origin())
        .and_then(|origin| origin.join("/"))
        .map_err(|_| Failed::Unreachable)?;
    let port = url.port_or_known_default().ok_or(Failed::Unreachable)?;
    let held = IN_FLIGHT.acquire().await.map_err(|_| Failed::Unreachable)?;
    let targets = match outbound::reach(&app.faults, &url, true, Asker::SignInAddress).await {
        Reach::Targets { targets, .. } => targets,
        Reach::Unresolved | Reach::NoSlot | Reach::NotPublic => return Err(Failed::Unreachable),
    };
    let allowed = if app.settings.live().get(ALLOW_PRIVATE_ADDRESSES) {
        targets.clone()
    } else {
        Machine::of(&app.faults).public_among(targets.clone())
    };
    let told = !allowed.is_empty();
    let left_out = !may_move && allowed.len() < targets.len();
    let asked = if may_move { targets } else { allowed };
    let pinned = asked
        .into_iter()
        .take(MOST_ADDRESSES)
        .map(|target| SocketAddr::new(target.connected, port))
        .collect();
    Ok(Asking {
        url,
        pinned,
        left_out,
        told,
        _held: held,
    })
}

async fn sent(app: &App, asking: Asking) -> Result<(), Failed> {
    let Asking {
        url,
        pinned,
        told,
        _held,
        ..
    } = asking;
    let instance_id = app.instance_id.clone();
    let asked = tokio::task::spawn_blocking(move || ask(&url, pinned, &instance_id));
    let answered = match tokio::time::timeout(TIME + Duration::from_secs(1), asked).await {
        Ok(Ok(answered)) => answered,
        Ok(Err(_)) => Err(Failed::Unreachable),
        Err(_) => Err(Failed::TimedOut),
    };
    answered.map_err(|failed| {
        if told {
            failed
        } else {
            Failed::NotThisInstance
        }
    })
}

fn ask(url: &Url, pinned: Vec<SocketAddr>, instance_id: &str) -> Result<(), Failed> {
    let agent = outbound::agent(Policy {
        to: To::Pinned(pinned),
        https_only: false,
        time: TIME,
        connect_time: None,
        most_header_bytes: MAX_HEADER_BYTES,
        user_agent: UserAgent::Plain,
    });
    let mut response = agent
        .get(url.as_str())
        .header(header::ACCEPT, "application/json")
        .header(header::ACCEPT_ENCODING, "identity")
        .call()
        .map_err(|error| match error {
            ureq::Error::Timeout(_) => Failed::TimedOut,
            _ => Failed::Unreachable,
        })?;
    if response.status().as_u16() != 200 {
        return Err(Failed::NotThisInstance);
    }
    let mut body = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_BODY_BYTES)
        .read_to_end(&mut body)
        .map_err(|_| Failed::NotThisInstance)?;
    let answered = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|root| root.get("instance_id")?.as_str().map(str::to_string));
    if answered.as_deref() == Some(instance_id) {
        Ok(())
    } else {
        Err(Failed::NotThisInstance)
    }
}
