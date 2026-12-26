use serde_json::json;

use super::levers::Holding;
use super::{Axis, Caller, Level, Permission};
use crate::app::items::Writer;
use crate::app::refusal::{Code, Refusal, Result};

const MAX_WRITER_NAME: usize = 200;

pub fn printable(name: &str) -> String {
    name.chars()
        .filter(|at| {
            !at.is_control() && !matches!(at, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(MAX_WRITER_NAME)
        .collect()
}

impl Caller {
    pub fn may_read_type(&self, name: &str) -> bool {
        self.level_on(Axis::Type, name) >= Level::Read
    }

    pub fn may_write_type(&self, name: &str) -> bool {
        self.level_on(Axis::Type, name) >= Level::Write
    }

    // The owner's browser session reads no item, and still lists an app's data by name.
    pub fn may_name_host(&self, type_id: &str) -> bool {
        matches!(self, Caller::Owner(_)) || self.may_read_type(type_id)
    }

    pub fn may_read_every_type(&self) -> bool {
        self.holds_every_type(Level::Read)
    }

    pub fn may_write_every_type(&self) -> bool {
        self.holds_every_type(Level::Write)
    }

    fn holds_every_type(&self, at: Level) -> bool {
        match self {
            Caller::Local(_) | Caller::Server => true,
            Caller::Owner(_) => false,
            Caller::Key(key) | Caller::App { key, .. } => {
                key.grants.map(Axis::Type).holds_every_name(at)
                    && key.grants.holds(Permission::GrantsManage)
            }
        }
    }

    pub fn writer(&self) -> Option<Writer> {
        let writer = match self {
            Caller::Server => return None,
            Caller::Local(_) => Writer {
                kind: "local".to_string(),
                id: "local".to_string(),
                name: "Local command".to_string(),
            },
            Caller::Key(key) => Writer {
                kind: "key".to_string(),
                id: key.id.clone(),
                name: key.shown_name().to_string(),
            },
            Caller::Owner(session) => Writer {
                kind: "browser".to_string(),
                id: session.id.clone(),
                name: printable(&session.name()),
            },
            Caller::App { key, grant } => Writer {
                kind: "app".to_string(),
                id: grant.grant_id.clone(),
                name: key.shown_name().to_string(),
            },
        };
        Some(writer)
    }

    /// Tokens of one app and person are one credential. No two kinds share a handle: the server makes
    /// a key's ID, a UUID, and an app's source starts with `oauth:`.
    pub fn credential_handle(&self) -> String {
        match self {
            Caller::Local(_) => "local".to_string(),
            Caller::Server => "server".to_string(),
            Caller::Key(key) => key.id.clone(),
            Caller::App { key, .. } => key.source.clone(),
            Caller::Owner(session) => format!("owner:{}", session.id),
        }
    }

    pub fn reaches_a_type(&self) -> bool {
        match self {
            Caller::Key(key) | Caller::App { key, .. } => key.grants.map(Axis::Type).grants_any(),
            _ => true,
        }
    }

    pub fn writes_a_type(&self) -> bool {
        match self {
            Caller::Key(key) | Caller::App { key, .. } => key.grants.map(Axis::Type).grants_write(),
            _ => true,
        }
    }

    /// Refused so that a read says nothing about what exists.
    pub fn require_reach(&self) -> Result<()> {
        match self {
            Caller::Key(key) | Caller::App { key, .. }
                if !key.grants.map(Axis::Type).grants_any() && !self.mapping_reaches_any() =>
            {
                Err(Refusal::new(
                    Code::TypeNotPermitted,
                    "This credential's type permissions reach no type, so there is nothing on \
                     the data plane it may read.",
                ))
            }
            _ => Ok(()),
        }
    }

    pub fn require_view_write(&self) -> Result<()> {
        self.require_reach()?;
        self.require_type_map("system.view", Level::Write)
    }

    pub fn require_folder_write(&self) -> Result<()> {
        self.require_reach()?;
        self.require_type_map("system.folder", Level::Write)
    }

    pub fn withdraws_every_folder_report(&self) -> bool {
        self.may_write_type("system.folder")
    }

    pub fn require_folder_report_withdrawal(&self, reported_it: bool) -> Result<()> {
        if reported_it || self.withdraws_every_folder_report() {
            return Ok(());
        }
        Err(Refusal::new(
            Code::Forbidden,
            "Only the sign-in that reported this copy, or a credential that writes \
             system.folder, withdraws its report.",
        ))
    }

    pub fn may_read_extension(&self, namespace: &str) -> bool {
        self.level_on(Axis::Extension, namespace) >= Level::Read
    }

    pub fn require_extension(&self, namespace: &str, level: Level) -> Result<()> {
        if self.level_on(Axis::Extension, namespace) >= level {
            return Ok(());
        }
        Err(Refusal::new(
            Code::Forbidden,
            format!(
                "No {} access to extension namespace \"{namespace}\"",
                level.word()
            ),
        )
        .with_detail(
            "grant",
            json!({ "kind": "extension", "name": namespace, "level": level.word() }),
        ))
    }

    pub fn own_source(&self) -> &str {
        match self {
            Caller::Local(_) | Caller::Owner(_) => "unknown",
            Caller::Server => "server",
            Caller::Key(key) | Caller::App { key, .. } => &key.source,
        }
    }

    // The server's own writes derive from what the item holds, so they leave it its source's alone.
    pub fn writes_as_source(&self, source: &str) -> bool {
        match self {
            Caller::Server => true,
            Caller::Local(_) | Caller::Owner(_) => false,
            Caller::Key(key) | Caller::App { key, .. } => {
                key.grants.holds_source(&key.source, source)
            }
        }
    }

    /// The server's own work answers to no lever: a job that could not see a row could never clear it.
    pub fn levers(&self) -> Result<&Holding> {
        const NOTHING: &Holding = &Holding::NOTHING;
        match self {
            Caller::Local(standing) => standing.holding(),
            Caller::Owner(session) => session.standing.holding(),
            Caller::Key(key) | Caller::App { key, .. } => key.standing.holding(),
            Caller::Server => Ok(NOTHING),
        }
    }
}
