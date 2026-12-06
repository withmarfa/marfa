use clap::{Subcommand, ValueEnum};
use serde_json::{Value, json};

use super::ending::{self, Ask, Ending, Flags};
use crate::error::CliError;
use crate::output::{Printer, printable};
use crate::remote::Remote;
use crate::remote::request::Request;

#[derive(Debug, Subcommand)]
pub enum SignInsCommand {
    /// List every browser, app and key that can reach the server, each with
    /// its name, its kind and when it was last used. Requires
    /// `sign_ins.manage`.
    List,
    /// Give an app or a key a new name. A key's name is its label; a
    /// browser's comes from the browser and can't be changed. Requires
    /// `sign_ins.manage`.
    Rename {
        /// The sign-in's id.
        id: String,
        /// The new name, which may start with `-`.
        #[arg(allow_hyphen_values = true)]
        name: String,
    },
    /// End a sign-in at once: its next request is refused, and an app can't
    /// refresh its tokens. What it wrote stays unless --remove-data is given,
    /// and so do the keys an app minted unless --revoke-keys is given.
    /// Requires `sign_ins.manage`. With --remove-data, also `items.purge`; a
    /// key also needs write on every type under the app's namespaces, and
    /// `schema.write` while a type is registered there.
    ///
    /// To end only what you have seen, run it with --dry-run, then again with
    /// the --confirm value the dry run printed. --remove-data without either
    /// asks at a terminal, and elsewhere ends nothing.
    End {
        /// The sign-in's id.
        id: String,
        /// For an app, also revoke every key it minted, and every key those
        /// keys minted, but an owner's key. Refused for a browser or a key.
        #[arg(long)]
        revoke_keys: bool,
        /// For an app, also delete for good, in the same write, every item and
        /// type of the `app.<vendor>` namespaces it holds. Run `marfa backups
        /// run` first: only a backup taken before brings them back. Refused for
        /// a browser or a key, and above 1,000 items. It goes ahead while
        /// another sign-in of the app uses that data, and then names the
        /// sign-ins and keys that did. `marfa apps list` shows beforehand
        /// which grants hold the same namespaces.
        #[arg(long)]
        remove_data: bool,
        #[command(flatten)]
        flags: Flags,
    },
    /// End every sign-in of the chosen kinds at once, except the ones named
    /// with --keep. With no --kind it ends every browser. It refuses, ending
    /// nothing, when a --keep names no sign-in. It ends them one at a time,
    /// carries on past one it cannot end, says how many it ended and names
    /// each one it could not, with the server's request ID where it sent one.
    /// Requires `sign_ins.manage`.
    EndAll {
        /// The kinds to end. Repeat it for several; the default is browser.
        #[arg(long, value_enum, value_name = "KIND")]
        kind: Vec<Kind>,
        /// A sign-in to leave as it is. Repeat it for several.
        #[arg(long, value_name = "ID")]
        keep: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Kind {
    Browser,
    App,
    Key,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Browser => "browser",
            Kind::App => "app",
            Kind::Key => "key",
        }
    }
}

pub fn list_request() -> Request {
    Request::get(&["owner", "sign-ins"])
}

pub fn rename_request(id: &str, name: &str) -> Request {
    Request::patch(&["owner", "sign-ins", id]).json(json!({ "name": name }))
}

pub fn end_request(ask: &Ask<'_>, dry_run: bool, confirm: Option<&str>) -> Request {
    ending::built(
        Request::delete(&["owner", "sign-ins", ask.id])
            .query_flag("revoke_keys", ask.revoke_keys)
            .query_flag("remove_data", ask.remove_data),
        dry_run,
        confirm,
    )
}

pub fn run(command: SignInsCommand, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    match command {
        SignInsCommand::List => {
            let answer = remote.json(&list_request())?;
            out.report(&answer, listing)
        }
        SignInsCommand::Rename { id, name } => {
            let answer = remote.json(&rename_request(&id, &name))?;
            out.report(&answer, |answer| {
                let named = answer.get("name").and_then(Value::as_str).unwrap_or("");
                format!("renamed sign-in {} to {}", printable(&id), printable(named))
            })
        }
        SignInsCommand::EndAll { kind, keep } => end_all(&kind, &keep, remote, out),
        SignInsCommand::End {
            id,
            revoke_keys,
            remove_data,
            flags,
        } => {
            let ask = Ask {
                id: &id,
                revoke_keys,
                remove_data,
            };
            ending::end(
                &Ending {
                    remove_data,
                    flags: &flags,
                    command: "marfa sign-ins end",
                },
                |dry_run, confirm| end_request(&ask, dry_run, confirm),
                remote,
                out,
                |answer| {
                    ending::with_still_used(format!("ended sign-in {}", printable(&id)), answer)
                },
            )
        }
    }
}

fn chosen(answer: &Value, kinds: &[Kind], keep: &[String]) -> Vec<String> {
    let kinds = if kinds.is_empty() {
        &[Kind::Browser]
    } else {
        kinds
    };
    answer
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|row| {
            let kind = row.get("kind").and_then(Value::as_str).unwrap_or_default();
            kinds.iter().any(|wanted| wanted.word() == kind)
        })
        .filter_map(|row| row.get("id").and_then(Value::as_str))
        .filter(|id| !keep.iter().any(|kept| kept == id))
        .map(str::to_string)
        .collect()
}

/// The `--keep` ids a listing does not hold, so a typo can't leave a sign-in
/// it meant to spare to be ended.
fn unknown_keeps<'a>(answer: &Value, keep: &'a [String]) -> Vec<&'a String> {
    let listed: Vec<&str> = answer
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|row| row.get("id").and_then(Value::as_str))
        .collect();
    let mut unknown: Vec<&String> = Vec::new();
    for id in keep {
        if !listed.contains(&id.as_str()) && !unknown.contains(&id) {
            unknown.push(id);
        }
    }
    unknown
}

/// A sign-in that is gone by the time its turn comes was ended by someone else.
fn is_already_ended(error: &CliError) -> bool {
    matches!(error, CliError::Refused { status: 404, code, .. } if code == "sign_in_not_found")
}

struct Outcome {
    ended: Vec<String>,
    failed: Vec<(String, CliError)>,
}

impl Outcome {
    fn json(&self) -> Value {
        json!({
            "ended": self.ended.len(),
            "ids": self.ended,
            "failed": self.failed
                .iter()
                .map(|(id, error)| {
                    json!({ "id": id, "error": error.to_string(), "request_id": error.request_id() })
                })
                .collect::<Vec<_>>(),
        })
    }

    fn text(&self) -> String {
        let mut lines = vec![match self.ended.len() {
            1 => "ended 1 sign-in".to_string(),
            count => format!("ended {count} sign-ins"),
        }];
        for (id, error) in &self.failed {
            lines.push(format!(
                "could not end {}: {}",
                printable(id),
                printable(&error.to_string())
            ));
            if let Some(request_id) = error.request_id() {
                lines.push(format!("Request ID: {}", printable(&request_id)));
            }
        }
        lines.join("\n")
    }
}

fn end_chosen(kinds: &[Kind], keep: &[String], remote: &Remote) -> Result<Outcome, CliError> {
    let listing = remote.json(&list_request())?;
    let unknown = unknown_keeps(&listing, keep);
    if !unknown.is_empty() {
        return Err(CliError::Refused {
            status: 400,
            code: "validation_error".to_string(),
            message: format!(
                "--keep names no sign-in: {}; nothing was ended",
                unknown
                    .iter()
                    .map(|id| printable(id))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            retry_after_seconds: None,
            request_id: None,
            details: None,
        });
    }
    let found = chosen(&listing, kinds, keep);
    let mut outcome = Outcome {
        ended: Vec::new(),
        failed: Vec::new(),
    };
    for id in found {
        let ask = Ask {
            id: &id,
            revoke_keys: false,
            remove_data: false,
        };
        match remote.json(&end_request(&ask, false, None)) {
            Ok(_) => outcome.ended.push(id),
            Err(error) if is_already_ended(&error) => outcome.ended.push(id),
            Err(error) => outcome.failed.push((id, error)),
        }
    }
    Ok(outcome)
}

fn end_all(
    kinds: &[Kind],
    keep: &[String],
    remote: &Remote,
    out: &Printer,
) -> Result<(), CliError> {
    let outcome = end_chosen(kinds, keep, remote)?;
    out.report(&outcome.json(), |_| outcome.text())?;
    match outcome.failed.into_iter().next() {
        Some((_, error)) => Err(error),
        None => Ok(()),
    }
}

fn listing(answer: &Value) -> String {
    let rows = answer
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if rows.is_empty() {
        return "no sign-ins".to_string();
    }
    rows.iter()
        .map(|row| {
            let text =
                |field: &str| printable(row.get(field).and_then(Value::as_str).unwrap_or(""));
            let used = match text("last_used_at").as_str() {
                "" => "never used".to_string(),
                at => format!("last used {at}"),
            };
            format!(
                "{}  {:7}  {}  {used}",
                text("id"),
                text("kind"),
                text("name")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_sends_the_name_and_end_sends_a_delete() {
        use crate::remote::request::{Body, Method};
        let rename = rename_request("g1", "Work laptop");
        assert_eq!(rename.method, Method::Patch);
        assert_eq!(rename.segments, ["owner", "sign-ins", "g1"]);
        assert_eq!(rename.body, Body::Json(json!({ "name": "Work laptop" })));
        let ask = |revoke_keys, remove_data| Ask {
            id: "g1",
            revoke_keys,
            remove_data,
        };
        let end = end_request(&ask(false, false), false, None);
        assert_eq!(end.method, Method::Delete);
        assert_eq!(end.segments, ["owner", "sign-ins", "g1"]);
        assert_eq!(end.body, Body::None);
        assert!(end.query.is_empty());
        let with_keys = end_request(&ask(true, false), false, None);
        assert_eq!(
            with_keys.query,
            [("revoke_keys".to_string(), "true".to_string())]
        );
        let with_data = end_request(&ask(false, true), false, None);
        assert_eq!(
            with_data.query,
            [("remove_data".to_string(), "true".to_string())]
        );
    }

    #[test]
    fn a_listing_escapes_a_name_that_would_forge_a_row() {
        let answer = json!({
            "data": [
                {"id": "g1", "kind": "app",
                 "name": "marfa\r\u{1b}[2Kk1  key  trusted\u{202e}",
                 "last_used_at": null},
            ],
            "next_cursor": null,
        });
        let line = listing(&answer);
        assert!(!line.contains('\r') && !line.contains('\u{1b}') && !line.contains('\u{202e}'));
        assert_eq!(
            line,
            "g1  app      marfa\\u{d}\\u{1b}[2Kk1  key  trusted\\u{202e}  never used"
        );
    }

    #[test]
    fn rename_takes_a_name_that_starts_with_a_hyphen() {
        use clap::Parser;
        let cli = crate::Cli::try_parse_from(["marfa", "sign-ins", "rename", "g1", "-studio-"])
            .expect("a name starting with a hyphen parses");
        match cli.command {
            crate::Command::SignIns {
                command: SignInsCommand::Rename { id, name },
            } => {
                assert_eq!(id, "g1");
                assert_eq!(name, "-studio-");
            }
            other => panic!("parsed as {other:?}"),
        }
    }
}
