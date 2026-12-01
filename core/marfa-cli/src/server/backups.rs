//! What a server's `/health` says of backups, in words for the person who installed it.

use serde_json::{Value, json};

const TURNED_OFF: &str = "Scheduled backups are turned off, because backup_interval_seconds is 0. \
                          A backup is taken only when you ask for one.";

/// The `backups` object of a public `/health` answer.
#[derive(Debug, PartialEq, Eq)]
pub struct Said {
    status: String,
    reason: Option<String>,
}

impl Said {
    pub fn of(health: &Value) -> Option<Said> {
        let backups = health.get("backups")?;
        Some(Said {
            status: backups.get("status")?.as_str()?.to_string(),
            reason: backups
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }

    /// What the server answers now, or `None` when it does not answer.
    pub fn ask(agent: &ureq::Agent, port: u16) -> Option<Said> {
        let mut response = agent.get(&super::health_url(port)).call().ok()?;
        Said::of(&response.body_mut().read_json::<Value>().ok()?)
    }

    /// What a person should be told, or `None` when backups are running well. `docker` is
    /// whether the server runs in a container, where a folder must be mounted into it first.
    /// Commands name `address`, or they reach the server the machine used last.
    pub fn words(&self, docker: bool, address: &str) -> Option<String> {
        let server = format!("--url {}", crate::hint::shell_word(address));
        match (self.status.as_str(), self.reason.as_deref()) {
            ("off", Some("no_backup_destination")) => {
                let folder = if docker {
                    "a folder on another disk that is mounted into the container"
                } else {
                    "a folder on another disk"
                };
                Some(format!(
                    "No backups are kept: this server has nowhere to put them. Sign in with \
                     `marfa login {server} --fresh-sign-in`, then run \
                     `marfa config set backup_path <folder> {server}`, naming {folder}. For an \
                     object store, set object_store_bucket and object_store_access_key_id the \
                     same way, with object_store_endpoint for a store other than Amazon S3, and \
                     set object_store_secret_access_key last. \
                     `marfa docs run/back-up-and-restore` has the steps."
                ))
            }
            ("off", Some("turned_off")) => Some(TURNED_OFF.to_string()),
            ("failing", reason) => {
                let failing =
                    format!("Backups are failing. See why with `marfa attention {server}`.");
                Some(match reason {
                    Some("turned_off") => format!("{failing} {TURNED_OFF}"),
                    _ => failing,
                })
            }
            _ => None,
        }
    }

    pub fn json(&self, words: Option<&str>) -> Value {
        json!({ "status": self.status, "reason": self.reason, "say": words })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(backups: Value) -> Said {
        Said::of(&json!({ "status": "ok", "backups": backups })).unwrap()
    }

    const HERE: &str = "https://marfa.example.com";

    #[test]
    fn no_destination_names_both_settings_and_the_commands_that_set_them_on_this_server() {
        let off = said(json!({ "status": "off", "reason": "no_backup_destination" }));
        let words = off.words(false, HERE).unwrap();
        for part in [
            "No backups are kept",
            "`marfa login --url https://marfa.example.com --fresh-sign-in`",
            "`marfa config set backup_path <folder> --url https://marfa.example.com`",
            "object_store_bucket",
            "object_store_access_key_id",
            "object_store_endpoint",
            "set object_store_secret_access_key last",
        ] {
            assert!(words.contains(part), "{part}: {words}");
        }
        assert!(!words.contains("--socket"), "{words}");
        assert!(!words.contains("mounted"));
        assert!(
            off.words(true, HERE)
                .unwrap()
                .contains("mounted into the container")
        );
    }

    #[test]
    fn turned_off_is_told_apart_from_no_destination() {
        let off = said(json!({ "status": "off", "reason": "turned_off" }));
        let words = off.words(false, HERE).unwrap();
        assert!(words.contains("turned off"), "{words}");
        assert!(!words.contains("No backups are kept"), "{words}");
        assert!(!words.contains("backup_path"), "{words}");
    }

    #[test]
    fn working_backups_say_nothing_and_a_failing_one_points_at_attention() {
        assert_eq!(said(json!({ "status": "ok" })).words(false, HERE), None);
        let failing = said(json!({ "status": "failing" }));
        let words = failing.words(false, HERE).unwrap();
        assert!(
            words.contains("`marfa attention --url https://marfa.example.com`"),
            "{words}"
        );
    }

    #[test]
    fn an_address_a_shell_would_read_as_a_pattern_is_quoted() {
        let failing = said(json!({ "status": "failing" }));
        let words = failing.words(false, "http://[::1]:8600").unwrap();
        assert!(words.contains("--url 'http://[::1]:8600'"), "{words}");
    }

    #[test]
    fn failing_backups_that_are_turned_off_say_both() {
        let failing = said(json!({ "status": "failing", "reason": "turned_off" }));
        let words = failing.words(false, HERE).unwrap();
        assert!(words.contains("Backups are failing"), "{words}");
        assert!(words.contains("turned off"), "{words}");
        assert!(!words.contains("No backups are kept"), "{words}");
    }

    #[test]
    fn a_health_answer_without_backups_says_nothing() {
        assert_eq!(Said::of(&json!({ "status": "ok" })), None);
    }
}
