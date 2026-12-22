use std::io::IsTerminal as _;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime};

use marfa_core::folder::{WatchRecord, access_said, access_title, macos_asks_about};
use marfa_rules::folder_access::Access;
use serde::Serialize;
use serde_json::Value;

use crate::autostart::RecordFile;
use crate::remote::Remote;
use crate::{interrupt, test_hooks};

const WAIT: Duration = Duration::from_secs(120);

// The watch looks at each folder for two seconds, and launchd can take some to start it.
pub const SETTLES: Duration = Duration::from_secs(10);

const POLL: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Usable,
    Withheld(Access, String),
    Other(String),
    Unknown,
}

/// A folder as a sentence names it, with what the server or the watch found there.
pub type Look = Vec<(String, Found)>;

pub fn backup_folder(remote: &Remote) -> Look {
    match remote.health() {
        Ok(health) => backup_folder_in(&health["backups"]).into_iter().collect(),
        Err(_) => vec![("the backup folder".into(), Found::Unknown)],
    }
}

fn backup_folder_in(backups: &Value) -> Option<(String, Found)> {
    let access = backups.get("folder_access")?;
    let said = backups["store_error"].as_str();
    let found = match (access.as_str(), said) {
        (Some("asking"), Some(said)) => Found::Withheld(Access::Asking, said.into()),
        (Some("refused"), Some(said)) => Found::Withheld(Access::Refused, said.into()),
        (_, Some(said)) => Found::Other(said.into()),
        // The server has not taken the folder yet, so it answers for the store it still uses.
        _ if backups["reason"] == "no_backup_destination" => Found::Unknown,
        _ => Found::Usable,
    };
    Some(("the backup folder".into(), found))
}

pub fn watched_folders(file: &RecordFile, pid: u32, now: SystemTime) -> Option<Look> {
    let process = file
        .processes
        .iter()
        .find(|process| process.pid == pid && process.current(now))
        // The watch writes its entry before it has read which folders to list.
        .filter(|process| !process.folders.is_empty())?;
    let look = process.folders.iter().map(|folder| {
        let dir = Path::new(&folder.dir);
        let found = match folder.reason.as_deref() {
            _ if folder.watching => Found::Usable,
            Some(reason) => match (Access::of_code(reason), access_said(reason, dir)) {
                (Some(access), Some(said)) => Found::Withheld(access, said),
                _ => Found::Other(reason.into()),
            },
            None if macos_asks_about(dir) => Found::Unknown,
            None => Found::Other("not tried yet".into()),
        };
        (format!("the folder {}", folder.dir), found)
    });
    Some(look.collect())
}

/// Says what macOS keeps from the server or the watch and, at a terminal, waits for the answer. It never fails the command, whose own work is done.
pub fn tell(json: bool, settles: Duration, mut look: impl FnMut() -> Look) {
    let settles = Instant::now() + settles;
    let mut found = look();
    while found.iter().any(|(_, found)| *found == Found::Unknown) && Instant::now() < settles {
        std::thread::sleep(POLL);
        found = look();
    }
    let mut asking = Vec::new();
    for (folder, found) in found {
        if let Found::Withheld(access, said) = found {
            crate::errln!("{}", crate::output::printable(&said));
            if access == Access::Asking {
                asking.push(folder);
            }
        }
    }
    let terminal = !json && std::io::stdin().is_terminal() && crate::output::stderr_is_terminal();
    if asking.is_empty() || !terminal {
        return;
    }
    let wait = test_hooks::macos_answer_wait(WAIT);
    interrupt::stop_on_interrupt();
    crate::errln!("Waiting up to two minutes for the answer. To stop waiting, press Control-C.");
    let until = Instant::now() + wait;
    while !asking.is_empty() && Instant::now() < until {
        std::thread::sleep(POLL);
        if interrupt::stop().load(Ordering::SeqCst) {
            break;
        }
        for (folder, found) in look() {
            if !asking.contains(&folder) {
                continue;
            }
            let ended = match found {
                Found::Withheld(Access::Asking, _) | Found::Unknown => continue,
                Found::Withheld(Access::Refused, said) => said,
                Found::Usable => format!("macOS allowed it: Marfa now uses {folder}."),
                Found::Other(why) => {
                    format!(
                        "macOS is no longer asking about {folder}, but Marfa cannot use it: {why}"
                    )
                }
            };
            crate::errln!("{}", crate::output::printable(&ended));
            asking.retain(|asked| *asked != folder);
        }
    }
    for folder in asking {
        crate::errln!(
            "macOS is still asking about {}. Marfa uses it by itself once you choose Allow.",
            crate::output::printable(&folder)
        );
    }
}

/// A folder of this machine that macOS keeps from the watch running here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Kept {
    pub dir: String,
    pub reason: String,
    pub title: &'static str,
    pub description: String,
}

pub fn kept_from_the_watch() -> Vec<Kept> {
    WatchRecord::located()
        .and_then(|record| RecordFile::read(record.path()))
        .map(|file| kept_in(&file, SystemTime::now()))
        .unwrap_or_default()
}

fn kept_in(file: &RecordFile, now: SystemTime) -> Vec<Kept> {
    let mut kept: Vec<Kept> = Vec::new();
    let folders = file
        .processes
        .iter()
        .filter(|process| process.current(now))
        .flat_map(|process| &process.folders)
        .filter(|folder| !folder.watching);
    for folder in folders {
        let Some(reason) = folder.reason.as_deref() else {
            continue;
        };
        if let (Some(title), Some(description)) = (
            access_title(reason),
            access_said(reason, Path::new(&folder.dir)),
        ) && !kept.iter().any(|kept| kept.dir == folder.dir)
        {
            kept.push(Kept {
                dir: folder.dir.clone(),
                reason: reason.into(),
                title,
                description,
            });
        }
    }
    kept
}

pub fn kept_at(dir: &Path) -> Option<Kept> {
    let real = |dir: &Path| dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let at = real(dir);
    kept_from_the_watch()
        .into_iter()
        .find(|kept| real(Path::new(&kept.dir)) == at)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    // 1 January 2026, 00:00:10 UTC, ten seconds after the entry below was written.
    const NOW: u64 = 1_767_225_610;

    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(NOW)
    }

    fn record(heartbeat_at: &str) -> RecordFile {
        let folder = |dir: &str, watching: bool, reason: Value| json!({ "dir": dir, "folder": null, "watching": watching, "reason": reason });
        serde_json::from_value(json!({ "version": 1, "processes": [{
            "pid": 7,
            "heartbeat_at": heartbeat_at,
            "heartbeat_interval_seconds": 30,
            "ended_at": null,
            "folders": [
                folder("/asked", false, json!("macos_asking")),
                folder("/refused", false, json!("macos_refused")),
                folder("/watched", true, Value::Null),
                folder("/away", false, json!("missing")),
            ],
        }] }))
        .unwrap()
    }

    #[test]
    fn a_health_answer_says_whether_macos_keeps_the_backup_folder_from_the_server() {
        let found = |backups: Value| backup_folder_in(&backups).map(|(_, found)| found);
        assert_eq!(
            found(json!({ "folder_access": "asking", "store_error": "macOS is asking." })),
            Some(Found::Withheld(Access::Asking, "macOS is asking.".into()))
        );
        assert_eq!(
            found(json!({ "folder_access": "refused", "store_error": "macOS does not." })),
            Some(Found::Withheld(Access::Refused, "macOS does not.".into()))
        );
        assert_eq!(
            found(json!({ "folder_access": null, "store_error": null })),
            Some(Found::Usable)
        );
        assert_eq!(
            found(json!({ "folder_access": null, "store_error": "The disk is full." })),
            Some(Found::Other("The disk is full.".into()))
        );
        assert_eq!(
            found(json!({ "folder_access": null, "reason": "no_backup_destination" })),
            Some(Found::Unknown)
        );
        // A key that may not read it is given no such field.
        assert_eq!(found(json!({ "status": "ok" })), None);
    }

    #[test]
    fn the_record_says_which_folders_macos_keeps_from_the_watch_that_runs() {
        let file = record("2026-01-01T00:00:00.000Z");
        let look = watched_folders(&file, 7, now()).unwrap();
        let found: Vec<_> = look.iter().map(|(_, found)| found).collect();
        assert!(
            matches!(
                found[..],
                [
                    Found::Withheld(Access::Asking, _),
                    Found::Withheld(Access::Refused, _),
                    Found::Usable,
                    Found::Other(_)
                ]
            ),
            "{found:?}"
        );
        assert_eq!(watched_folders(&file, 8, now()), None);

        let kept = kept_in(&file, now());
        let dirs: Vec<_> = kept.iter().map(|kept| kept.dir.as_str()).collect();
        assert_eq!(dirs, ["/asked", "/refused"]);
        assert!(kept[0].description.contains("/asked"), "{kept:?}");
    }

    #[test]
    fn a_watch_that_stopped_writing_its_record_says_nothing_of_its_folders() {
        let file = record("2025-12-31T23:00:00.000Z");
        assert_eq!(kept_in(&file, now()), []);
        assert_eq!(watched_folders(&file, 7, now()), None);
    }
}
