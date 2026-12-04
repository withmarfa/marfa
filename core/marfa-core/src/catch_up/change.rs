use std::fmt;

use serde::Serialize;

use crate::drain::DrainReport;
use crate::error::CoreError;

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub event: ChangeEvent,
    pub item_id: Option<String>,
    pub edge_id: Option<String>,
    pub cursor: String,
}

impl Serialize for Change {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let saved = match &self.event {
            ChangeEvent::Saved(version) => Some(version),
            _ => None,
        };
        let filled = match &self.event {
            ChangeEvent::TableFilled(table) => Some(table),
            _ => None,
        };
        let mut change = serializer.serialize_struct(
            "Change",
            6 + usize::from(saved.is_some()) + usize::from(filled.is_some()),
        )?;
        change.serialize_field("event", self.event.as_str())?;
        change.serialize_field("item_id", &self.item_id)?;
        change.serialize_field("edge_id", &self.edge_id)?;
        change.serialize_field("cursor", &self.cursor)?;
        let reason = match &self.event {
            ChangeEvent::ServerUnreachable(reason) => Some(reason.to_string()),
            ChangeEvent::QueueNotDrained(error) | ChangeEvent::WatchFailed(error) => {
                Some(error.to_string())
            }
            _ => None,
        };
        change.serialize_field("reason", &reason)?;
        let drained = match &self.event {
            ChangeEvent::QueueDrained(report) => Some(report),
            _ => None,
        };
        change.serialize_field("drain", &drained)?;
        if let Some(version) = saved {
            change.serialize_field("data_version", version)?;
        }
        if let Some(table) = filled {
            change.serialize_field("table", table)?;
        }
        change.end()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChangeEvent {
    Applied(String),
    CatalogChanged,
    ServerUnreachable(CoreError),
    ServerReachable,
    QueueDrained(DrainReport),
    QueueNotDrained(CoreError),
    Saved(i64),
    WatchFailed(CoreError),
    TableFilled(String),
}

impl ChangeEvent {
    pub fn as_str(&self) -> &str {
        match self {
            ChangeEvent::Applied(event) => event,
            ChangeEvent::CatalogChanged => "catalog.changed",
            ChangeEvent::ServerUnreachable(_) => "server.unreachable",
            ChangeEvent::ServerReachable => "server.reachable",
            ChangeEvent::QueueDrained(_) => "queue.drained",
            ChangeEvent::QueueNotDrained(_) => "queue.not_drained",
            ChangeEvent::Saved(_) => "store.saved",
            ChangeEvent::WatchFailed(_) => "watch.failed",
            ChangeEvent::TableFilled(_) => "table.filled",
        }
    }
}

impl fmt::Display for ChangeEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct FollowReport {
    pub applied: u64,
    pub skipped: u64,
    pub read_only_held: u64,
    pub cursor: String,
    pub reconnects: u64,
    pub failed_opens: u64,
    pub tables_failed: u64,
    pub last_failure: Option<String>,
}
