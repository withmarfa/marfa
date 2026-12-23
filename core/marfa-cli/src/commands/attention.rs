use serde_json::Value;

use crate::error::CliError;
use crate::macos_access::{self, Kept};
use crate::output::{Printer, printable};
use crate::remote::Remote;
use crate::remote::request::Request;

pub fn request() -> Request {
    Request::get(&["attention"])
}

pub fn run(remote: &Remote, out: &Printer) -> Result<(), CliError> {
    let mut answer = remote.json(&request())?;
    let here = macos_access::kept_from_the_watch();
    let text = describe_all(&answer, &here);
    if let Some(answer) = answer.as_object_mut() {
        answer.insert("this_machine".into(), serde_json::to_value(&here)?);
    }
    out.report(&answer, |_| text)
}

fn text<'a>(concern: &'a Value, field: &str) -> &'a str {
    concern
        .get(field)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn describe_all(answer: &Value, here: &[Kept]) -> String {
    if here.is_empty() {
        return describe(answer);
    }
    let asked = match answer["data"].as_array() {
        Some(data) if !data.is_empty() => describe(answer),
        _ => "nothing on the server needs attention".to_string(),
    };
    let here = here
        .iter()
        .map(|kept| {
            format!(
                "folder  {}\n  {}\n  {}",
                kept.title,
                printable(&kept.description),
                printable(&kept.dir)
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    format!("{asked}\n\non this machine, from its folder watch:\n\n{here}")
}

fn describe(answer: &Value) -> String {
    let concerns = answer
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if concerns.is_empty() {
        return "nothing needs attention".to_string();
    }
    concerns
        .iter()
        .map(|concern| {
            format!(
                "{}  {}\n  {}\n  {}",
                printable(text(concern, "kind")),
                printable(text(concern, "title")),
                printable(text(concern, "description")),
                printable(text(concern, "reference")),
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_empty_list_says_so_and_a_concern_takes_three_lines() {
        assert_eq!(describe(&json!({ "data": [] })), "nothing needs attention");
        let answer = json!({ "data": [
            { "kind": "key", "reference": "k1", "title": "Backup expires soon", "description": "It expires soon." },
            { "kind": "job", "reference": "audit-cleanup", "title": "audit-cleanup failed", "description": "The last run failed." },
        ] });
        assert_eq!(
            describe(&answer),
            "key  Backup expires soon\n  It expires soon.\n  k1\n\n\
             job  audit-cleanup failed\n  The last run failed.\n  audit-cleanup"
        );
    }

    #[test]
    fn a_folder_macos_keeps_from_this_machines_watch_stands_apart_from_the_servers_answer() {
        let kept = Kept {
            dir: "/Volumes/Disk/Notes".into(),
            reason: "macos_refused".into(),
            title: "macOS does not let Marfa use a folder",
            description: "Turn it on.".into(),
        };
        let nothing = json!({ "data": [] });
        assert_eq!(describe_all(&nothing, &[]), "nothing needs attention");
        assert_eq!(
            describe_all(&nothing, std::slice::from_ref(&kept)),
            "nothing on the server needs attention\n\n\
             on this machine, from its folder watch:\n\n\
             folder  macOS does not let Marfa use a folder\n  Turn it on.\n  /Volumes/Disk/Notes"
        );
    }

    #[test]
    fn a_title_that_would_move_the_cursor_is_escaped() {
        let answer = json!({ "data": [
            { "kind": "connector", "reference": "c", "title": "x\u{1b}[2K", "description": "d" },
        ] });
        assert!(!describe(&answer).contains('\u{1b}'));
    }
}
