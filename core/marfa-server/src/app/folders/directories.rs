use std::sync::Arc;

use serde_json::{Value, json};

use super::FOLDER_TYPE;
use crate::app::App;
use crate::app::access::{Caller, Level};
use crate::app::answers::{Sliced, sliced};
use crate::app::edges;
use crate::app::items::readable_of;
use crate::app::refusal::Result;

const PLACEMENT: &str = "in-folder";

/// Check the folder first so an edge refusal cannot reveal a hidden folder.
pub async fn read(
    app: &Arc<App>,
    caller: &Caller,
    folder_id: String,
    under: Vec<String>,
) -> Result<Sliced> {
    let mut from: Option<String> = None;
    let mut listed = 0;
    sliced(app, caller, move |read, slice| {
        read.caller.require_reach()?;
        readable_of(read.tx, &read.caller, &folder_id, FOLDER_TYPE)?;
        read.caller.require_edge(PLACEMENT, Level::Read)?;
        let reading = (read.tx, &read.caller, &*read.catalog);
        let level = edges::directories(reading, &folder_id, &under, from.as_deref())?;
        if slice.is_first {
            slice.text = format!(
                "{{\"folder_id\":{},\"under\":{},\"direct_files\":{},\"total_files\":{},\
                 \"unreadable_placements\":{},\"directories\":[",
                Value::from(folder_id.as_str()),
                Value::from(under.join("/")),
                level.direct_files,
                level.total_files,
                level.unreadable
            );
        }
        for (name, counts) in level.directories {
            let path = under.iter().map(String::as_str).chain([name.as_str()]);
            let directory = json!({
                "path": path.collect::<Vec<_>>().join("/"),
                "direct_files": counts.direct,
                "all_files": counts.direct + counts.deeper,
                "has_directories": counts.deeper > 0,
            });
            slice.record(listed, &directory.to_string());
            listed += 1;
        }
        from = level.next;
        if from.is_none() {
            slice.text.push_str("]}");
        }
        Ok(from.is_none())
    })
    .await
}
