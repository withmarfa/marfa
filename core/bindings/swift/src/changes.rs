use crate::{Change, Telling, drained};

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
                reason: reason.clone().into(),
                cursor,
            },
            marfa_core::ChangeEvent::ServerReachable => Change::ServerReachable { cursor },
            marfa_core::ChangeEvent::QueueDrained(report) => match drained(report.clone()) {
                Ok(report) => Change::QueueDrained { report, cursor },
                Err(error) => Change::QueueNotDrained { error, cursor },
            },
            marfa_core::ChangeEvent::QueueNotDrained(error) => Change::QueueNotDrained {
                error: error.clone().into(),
                cursor,
            },
            marfa_core::ChangeEvent::Saved(data_version) => Change::Saved {
                data_version: *data_version,
                cursor,
            },
            marfa_core::ChangeEvent::WatchFailed(reason) => Change::WatchFailed {
                reason: reason.clone().into(),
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

impl marfa_core::WatchListener for Telling {
    fn changed(&self, change: &marfa_core::Change) {
        self.0.changed(change.into());
    }

    fn ended(&self, error: Option<marfa_core::CoreError>) {
        self.0.ended(error.map(Into::into));
    }
}
