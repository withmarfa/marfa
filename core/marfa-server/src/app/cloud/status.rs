use serde_json::{Map, Value, json};

use super::connector::Connector;
use super::store::{Link, Move, State};
use super::tunnel::Tunnel;
use crate::app::addresses::Address;
use crate::app::clock::Stamp;

pub const MOVE_WINDOW_MS: i64 = 60 * 60 * 1000;
const LATE_MS: i64 = 10 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    NotLinked,
    Linking,
    Linked,
    Failed,
}

pub struct Seen<'a> {
    pub link: Option<&'a Link>,
    pub opens: bool,
    pub sign_in: &'a Address,
    pub now_ms: i64,
    pub connector: &'a Connector,
    pub tunnel: &'a Tunnel,
    pub untold: bool,
    pub put_back: Option<Address>,
}

impl Seen<'_> {
    pub fn standing(&self) -> Standing {
        let Some(link) = self.link else {
            return Standing::NotLinked;
        };
        if self.unreadable(link) {
            return Standing::Failed;
        }
        match link.state {
            State::Linking => Standing::Linking,
            State::Linked => Standing::Linked,
            State::Failed => Standing::Failed,
            State::Ended => Standing::NotLinked,
        }
    }

    pub fn unreadable(&self, link: &Link) -> bool {
        !self.opens || !reads(link)
    }

    fn failure(&self, link: &Link) -> Value {
        if self.unreadable(link) {
            return json!({ "reason": "unreadable" });
        }
        let mut failure = Map::new();
        failure.insert("reason".into(), link.failure_reason.clone().into());
        if let Some(message) = &link.failure_message {
            failure.insert("message".into(), message.clone().into());
        }
        Value::Object(failure)
    }

    pub fn moved(&self) -> bool {
        self.link
            .and_then(cloud_address)
            .is_some_and(|address| address == *self.sign_in)
    }

    fn sign_in_state(&self, link: &Link) -> &'static str {
        if self.moved() {
            return "moved";
        }
        match link.sign_in_move {
            Move::Keep | Move::Done => "kept",
            Move::Waiting => "waiting",
            Move::Authorized if move_lapsed(link, self.now_ms) => "waiting",
            Move::Authorized => "pending",
        }
    }

    fn sign_in_address(&self, link: &Link, linked: bool) -> Value {
        let state = self.sign_in_state(link);
        let mut shown = Map::new();
        shown.insert("state".into(), state.into());
        shown.insert("address".into(), self.sign_in.origin().into());
        if let (true, "waiting", Some(address)) = (linked, state, cloud_address(link)) {
            shown.insert("next_step".into(), next_step(&address));
        }
        Value::Object(shown)
    }

    fn not_put_back(&self, link: &Link) -> Value {
        let mut shown = Map::new();
        shown.insert("state".into(), "not_put_back".into());
        shown.insert("address".into(), self.sign_in.origin().into());
        if let Some(reason) = &link.put_back_failure {
            shown.insert("failure".into(), json!({ "reason": reason }));
        }
        if let Some(address) = &self.put_back {
            shown.insert("next_step".into(), next_step(address));
        }
        Value::Object(shown)
    }

    pub fn to_json(&self) -> Value {
        let standing = self.standing();
        let mut body = Map::new();
        if standing == Standing::NotLinked && self.untold {
            body.insert("service_told".into(), false.into());
        }
        let Some(link) = self.link else {
            body.insert("state".into(), "not_linked".into());
            return Value::Object(body);
        };
        match standing {
            Standing::NotLinked => {
                body.insert("state".into(), "not_linked".into());
                let mut ended = Map::new();
                ended.insert("reason".into(), link.failure_reason.clone().into());
                if let Some(ended_at) = link.ended_at {
                    ended.insert("ended_at".into(), ended_at.text().into());
                }
                body.insert("ended".into(), Value::Object(ended));
                if self.moved() {
                    body.insert("sign_in_address".into(), self.not_put_back(link));
                }
            }
            Standing::Linking => {
                body.insert("state".into(), "linking".into());
                let mut linking = json!({
                    "user_code": link.user_code,
                    "approval_url": link.approval_url,
                    "expires_at": link.expires_at.text(),
                });
                if self.tunnel.unavailable() {
                    linking["socket_unavailable"] = true.into();
                }
                body.insert("linking".into(), linking);
                body.insert("sign_in_address".into(), self.sign_in_address(link, false));
            }
            Standing::Linked => {
                body.insert("state".into(), "linked".into());
                body.insert("name".into(), link.name.clone().into());
                body.insert("address".into(), link.address.clone().into());
                if let Some(linked_at) = link.linked_at {
                    body.insert("linked_at".into(), linked_at.text().into());
                }
                body.insert("connector".into(), self.connector.to_json());
                body.insert("sign_in_address".into(), self.sign_in_address(link, true));
            }
            Standing::Failed => {
                body.insert("state".into(), "failed".into());
                body.insert("failure".into(), self.failure(link));
                if self.moved() {
                    body.insert("sign_in_address".into(), self.sign_in_address(link, false));
                }
            }
        }
        Value::Object(body)
    }
}

fn reads(link: &Link) -> bool {
    match link.state {
        State::Linked => link.name.is_some() && link.address.is_some(),
        State::Failed | State::Ended => link.failure_reason.is_some(),
        State::Linking => true,
    }
}

pub fn ceiling_ms(expires_at: Stamp) -> i64 {
    expires_at.ms().saturating_add(LATE_MS)
}

pub fn expired(link: &Link, now_ms: i64) -> bool {
    link.state == State::Linking
        && link.link_credential.is_none()
        && now_ms >= ceiling_ms(link.expires_at)
}

pub fn move_lapsed(link: &Link, now_ms: i64) -> bool {
    link.approved_at
        .is_some_and(|approved| now_ms > approved.ms().saturating_add(MOVE_WINDOW_MS))
}

pub fn cloud_address(link: &Link) -> Option<Address> {
    Address::parse(link.address.as_deref()?).ok()
}

fn next_step(address: &Address) -> Value {
    let origin = address.origin();
    json!({
        "request": {
            "method": "PATCH",
            "path": "/config",
            "body": { "sign_in_address": origin, "confirm_sign_in_address_change": true },
        },
        "command": format!("marfa config set sign_in_address {origin} --confirm-address-change"),
    })
}
