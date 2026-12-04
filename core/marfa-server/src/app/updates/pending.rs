//! The record of a swap as the server reads and settles it. `marfa server run` counts the new
//! release's starts and puts the old one back when it does not stay up.

use std::fs;
use std::io;
use std::path::Path;

pub use marfa_rules::update_record::{
    ASK_LIMIT, Folder, LOCK, MARFA, Outcome, Pending, SERVER, cannot_put_back, finish_swap,
    keep_aside, keep_served_release, next_marfa, previous_of, put_back, run_within, sync_folder,
};
use marfa_rules::update_record::{Ending, Last};

use crate::settings::DatabasePath;

pub const PROGRAMS: [&str; 2] = [SERVER, MARFA];

/// Cloudflare's tunnel connector, in the archive of a release that carries one; it has its own release.
pub const CONNECTOR: &str = "cloudflared";

pub fn record_of(database: &DatabasePath) -> Option<Folder> {
    database.file().map(|file| Folder::beside(&file))
}

#[derive(Debug, PartialEq, Eq)]
pub struct Kept {
    pub release: Option<String>,
    pub step: String,
    what: String,
}

impl Kept {
    pub fn words(&self) -> String {
        format!("{}, so no update starts. {}", self.what, self.step)
    }
}

pub fn kept(record: &Folder, programs: &Path, running: &str) -> Option<Kept> {
    let restart = "restart this server's service";
    if let Some(unwritten) = unwritten(record) {
        return Some(unwritten);
    }
    let pending = match record.pending() {
        Ok(None) => return None,
        Ok(Some(pending)) => pending,
        Err(error) => {
            // Nothing settles a swap whose record is gone, so its waiting `marfa` goes too.
            let waiting = next_marfa(programs);
            let leftover = if waiting.exists() {
                format!(
                    " and, unless another server using these programs has an update that has not settled, {}",
                    waiting.display()
                )
            } else {
                String::new()
            };
            return Some(Kept {
                release: None,
                step: format!(
                    "On this server's host, check that `marfa` and `marfa-server` report the same release, and if they differ, install the release `marfa-server` reports. Then remove {}{leftover}, and {restart}.",
                    record.path().join("pending.json").display()
                ),
                what: format!("The record of an earlier update could not be read ({error})"),
            });
        }
    };
    let to = &pending.to;
    let (what, step) = match record.last() {
        Ok(Some(last)) if succeeded(&last, &pending) => (
            format!("The update to release {to} succeeded, but its record could not be removed"),
            format!(
                "On this server's host, remove {}, then {restart}.",
                record.path().join("pending.json").display()
            ),
        ),
        Ok(Some(last)) if last.ends(&pending) => (
            format!("The update to release {to} ended and its record is kept"),
            if running == to {
                format!(
                    "Install release {to} on this server's host, then {restart}. If you have done both, wait for the update to settle."
                )
            } else {
                format!("On this server's host, {restart}.")
            },
        ),
        Ok(_) => (
            format!("The update to release {to} has not settled yet"),
            format!("Wait for it to settle. If it does not, {restart} on its host."),
        ),
        Err(error) => (
            format!(
                "The record of the update to release {to} is kept, and how it ended could not be read ({error})"
            ),
            format!(
                "On this server's host, remove {}, then {restart}.",
                record.path().join("last.json").display()
            ),
        ),
    };
    Some(Kept {
        release: Some(pending.to),
        step,
        what,
    })
}

fn unwritten(record: &Folder) -> Option<Kept> {
    if !record.marked().unwrap_or(false) {
        return None;
    }
    let again = "then start the update again";
    let unreadable = record.unreadable_markers().unwrap_or_default();
    if !unreadable.is_empty() {
        let names = unreadable
            .iter()
            .map(|marker| marker.display().to_string())
            .collect::<Vec<_>>()
            .join(" and ");
        return Some(Kept {
            release: None,
            step: format!("On this server's host, remove {names}, {again}."),
            what: format!("How an earlier update ended could not be read from {names}"),
        });
    }
    let last = record.last().ok().flatten();
    let which = last
        .as_ref()
        .map_or("an earlier update".to_string(), |last| {
            format!("the update to release {}", last.release)
        });
    Some(Kept {
        release: last.map(|last| last.release),
        step: format!(
            "On this server's host, free disk space where {} is, {again}.",
            record.path().display()
        ),
        what: format!(
            "How {which} ended could not be written to {}",
            record.path().join("last.json").display()
        ),
    })
}

fn succeeded(last: &Last, pending: &Pending) -> bool {
    last.ends(pending) && last.outcome == Outcome::Succeeded.word()
}

// A marker carries no reason, so the log is the only place it is kept.
fn ended(ending: Ending, outcome: Outcome, reason: Option<&str>) {
    let why = reason
        .map(|reason| format!(" ({reason})"))
        .unwrap_or_default();
    let outcome = outcome.word();
    match ending {
        Ending::Written => {}
        Ending::Marked(error) => tracing::warn!(
            "The outcome of an update, {outcome}{why}, could not be written, so its record is marked as ended: {error}"
        ),
        Ending::Lost { written, marked } => tracing::warn!(
            "The outcome of an update, {outcome}{why}, could not be kept: {written}; nor could its record be marked as ended: {marked}"
        ),
    }
}

fn uncleared(error: &io::Error) {
    tracing::warn!("The ended update's record could not be cleared: {error}");
}

fn end(record: &Folder, at: &str, outcome: Outcome, pending: &Pending, reason: Option<String>) {
    let said = reason.clone();
    ended(
        record.end_keeping(at, outcome, pending, reason),
        outcome,
        said.as_deref(),
    );
}

pub fn close(
    record: &Folder,
    at: &str,
    outcome: Outcome,
    pending: &Pending,
    reason: Option<String>,
) {
    let said = reason.clone();
    let closed = record.close(at, outcome, pending, reason);
    ended(closed.kept, outcome, said.as_deref());
    if let Err(error) = closed.cleared {
        uncleared(&error);
    }
}

pub fn unmark(record: &Folder) {
    if let Err(error) = record.unmark() {
        tracing::warn!("How an earlier update ended is still not written to its record: {error}");
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Settled {
    Nothing,
    Succeeded,
    PutBack(String),
    Failed,
}

/// Puts the new `marfa` in place first, then ends as `succeeded` only when both programs report the release.
pub fn settle(
    record: &Folder,
    database: Option<&Path>,
    running: &str,
    at: &str,
    cannot_put_back: &dyn Fn(&Pending) -> Option<String>,
    reports: &dyn Fn(&Path) -> Option<String>,
) -> Settled {
    let read = record
        .pending()
        .and_then(|pending| Ok((pending, record.last()?)));
    let (pending, last) = match read {
        Ok((Some(pending), last)) if pending.to == running => (pending, last),
        Ok(_) => return Settled::Nothing,
        Err(error) => {
            tracing::warn!("The update's record could not be read: {error}");
            return Settled::Nothing;
        }
    };
    // Only the removal is left: writing the outcome again would move when the update ended.
    if last.as_ref().is_some_and(|last| succeeded(last, &pending)) {
        if let Err(error) = record.clear_pending() {
            uncleared(&error);
        }
        return Settled::Succeeded;
    }
    let (from, to, programs) = (&pending.from, &pending.to, &pending.programs);
    let waiting = next_marfa(programs).exists();
    let finished = finish_swap(programs);
    // Known before asking: a moved-in `marfa` that does not run is still the one to take out.
    let marfa_moved = waiting && !next_marfa(programs).exists();
    let said = PROGRAMS.map(|name| (name, reports(&programs.join(name))));
    let whole = said
        .iter()
        .all(|(name, said)| said.as_deref() == Some(format!("{name} {to}").as_str()));
    if finished.is_ok() && whole {
        close(record, at, Outcome::Succeeded, &pending, None);
        return Settled::Succeeded;
    }
    let problem = match finished {
        Err(error) => format!("the new marfa could not be put in place: {error}"),
        Ok(()) => said
            .iter()
            .map(|(name, said)| match said {
                Some(said) => format!("{name} reports '{said}'"),
                None => format!("{name} does not run"),
            })
            .collect::<Vec<_>>()
            .join(" and "),
    };
    let marfa_reports_new = said.iter().any(|(name, said)| {
        *name == MARFA && said.as_deref() == Some(format!("{MARFA} {to}").as_str())
    });
    // With the record kept, the old `marfa` goes on starting the new server.
    let keep_old_marfa = || match marfa_moved && !marfa_reports_new {
        true => match fs::rename(previous_of(programs, MARFA), programs.join(MARFA))
            .and_then(|()| sync_folder(programs))
        {
            Ok(()) => format!(" Release {from}'s marfa was put back to keep starting it."),
            Err(error) => format!(" Release {from}'s marfa could not be put back: {error}."),
        },
        false => String::new(),
    };
    if last.is_some_and(|last| last.ends(&pending)) {
        // The update ended with the old release unable to come back, so only the swap is retried.
        let kept_marfa = keep_old_marfa();
        tracing::warn!(
            "Release {to}'s programs are still not all in place ({problem}).{kept_marfa}"
        );
        return Settled::Nothing;
    }
    let reinstall =
        format!("Install release {to} on this host, then restart this server's service.");
    if let Some(cannot) = cannot_put_back(&pending) {
        let kept_marfa = keep_old_marfa();
        end(
            record,
            at,
            Outcome::Failed,
            &pending,
            Some(format!(
                "Release {to} runs, but its programs are not all in place ({problem}), and release {from} cannot be put back: {cannot}.{kept_marfa} {reinstall}"
            )),
        );
        return Settled::Failed;
    }
    let marfa_replaced = marfa_moved || marfa_reports_new;
    match put_back(programs, marfa_replaced) {
        Ok(()) => {
            // Release `from` said it opens the database, and may keep no record of its own.
            if let Some(Err(error)) = database.map(|file| keep_served_release(file, from)) {
                tracing::warn!(
                    "The release put back could not be named beside the database: {error}"
                );
            }
            close(
                record,
                at,
                Outcome::RolledBack,
                &pending,
                Some(format!(
                    "Release {to}'s programs were not all in place ({problem}), so release {from} was put back."
                )),
            );
            Settled::PutBack(from.clone())
        }
        Err(error) => {
            end(
                record,
                at,
                Outcome::Failed,
                &pending,
                Some(format!(
                    "Release {to}'s programs were not all in place ({problem}), and release {from} could not be put back: {error}. {reinstall}"
                )),
            );
            Settled::Failed
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use marfa_rules::update_record::served_release;

    use super::*;

    const AT: &str = "2030-01-02T03:04:05.678Z";

    struct Case {
        dir: PathBuf,
        record: Folder,
    }

    impl Case {
        fn new(name: &str) -> Case {
            let dir =
                std::env::temp_dir().join(format!("marfa-settle-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let bin = dir.join("bin");
            fs::create_dir_all(&bin).unwrap();
            for (file, text) in [
                (SERVER, "marfa-server 0.0.75"),
                (".marfa-server.previous", "marfa-server 0.0.74"),
                (MARFA, "marfa 0.0.74"),
                (".marfa.next", "marfa 0.0.75"),
            ] {
                fs::write(bin.join(file), text).unwrap();
            }
            let record = Folder::beside(&dir.join("data/marfa.db"));
            record
                .keep_pending(&Pending {
                    from: "0.0.74".into(),
                    to: "0.0.75".into(),
                    schema: Some(1),
                    starts: 1,
                    programs: bin,
                    attempt: Some("attempt".into()),
                    limit_ended: None,
                })
                .unwrap();
            Case { dir, record }
        }

        fn bin(&self) -> PathBuf {
            self.dir.join("bin")
        }

        fn database(&self) -> PathBuf {
            self.dir.join("data/marfa.db")
        }

        fn text(&self, name: &str) -> String {
            fs::read_to_string(self.bin().join(name)).unwrap()
        }

        fn settle(&self, schema: Option<u32>) -> Settled {
            self.settle_asking(&|pending| {
                (schema != pending.schema)
                    .then(|| "release 0.0.75 has changed the database's schema".into())
            })
        }

        fn settle_asking(&self, cannot: &dyn Fn(&Pending) -> Option<String>) -> Settled {
            // An empty file stands for a program that does not run.
            let database = self.database();
            settle(
                &self.record,
                Some(&database),
                "0.0.75",
                AT,
                cannot,
                &|program| {
                    fs::read_to_string(program)
                        .ok()
                        .filter(|said| !said.is_empty())
                },
            )
        }

        fn last(&self) -> (String, String) {
            let last = self.record.last().unwrap().unwrap();
            (last.outcome, last.reason.unwrap_or_default())
        }
    }

    impl Drop for Case {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_release_that_stayed_up_puts_its_marfa_in_place_and_settles_once_both_report_it() {
        let case = Case::new("settles");
        assert_eq!(case.settle(Some(1)), Settled::Succeeded);
        assert_eq!(case.text(MARFA), "marfa 0.0.75");
        assert_eq!(case.text(".marfa.previous"), "marfa 0.0.74");
        assert!(!next_marfa(&case.bin()).exists());
        assert_eq!(case.record.pending().unwrap(), None);
        assert_eq!(case.last(), ("succeeded".into(), String::new()));
        assert_eq!(case.settle(Some(1)), Settled::Nothing, "nothing is left");
    }

    #[test]
    fn a_swap_that_lost_the_new_marfa_is_reported_and_put_back_and_never_called_succeeded() {
        let case = Case::new("half");
        fs::remove_file(next_marfa(&case.bin())).unwrap();
        // The new release served on the database before it was found not whole.
        fs::create_dir_all(case.dir.join("data")).unwrap();
        keep_served_release(&case.database(), "0.0.75").unwrap();
        assert_eq!(case.settle(Some(1)), Settled::PutBack("0.0.74".into()));
        assert_eq!(case.text(SERVER), "marfa-server 0.0.74");
        assert_eq!(case.text(MARFA), "marfa 0.0.74");
        assert_eq!(case.record.pending().unwrap(), None);
        // Release 0.0.74 may keep no record of its own, so the one it is put back on names it.
        assert_eq!(
            served_release(&case.database()).unwrap().as_deref(),
            Some("0.0.74")
        );
        let (outcome, reason) = case.last();
        assert_eq!(outcome, "rolled_back");
        assert!(
            reason.contains("marfa reports 'marfa 0.0.74'")
                && reason.contains("0.0.74 was put back"),
            "{reason}"
        );
    }

    #[test]
    fn a_new_marfa_that_does_not_run_in_place_is_put_back_with_the_server() {
        for (name, said) in [("wrong", "marfa 0.0.99"), ("fails", "")] {
            let case = Case::new(name);
            fs::write(next_marfa(&case.bin()), said).unwrap();
            assert_eq!(
                case.settle(Some(1)),
                Settled::PutBack("0.0.74".into()),
                "{name}"
            );
            assert_eq!(case.text(SERVER), "marfa-server 0.0.74", "{name}");
            assert_eq!(case.text(MARFA), "marfa 0.0.74", "{name}");
            assert!(!next_marfa(&case.bin()).exists(), "{name}");
            assert_eq!(case.last().0, "rolled_back", "{name}");
        }
    }

    #[test]
    fn a_new_marfa_that_does_not_run_after_the_database_changed_gives_way_to_the_old_one() {
        let case = Case::new("broken-moved");
        fs::write(next_marfa(&case.bin()), "").unwrap();
        assert_eq!(case.settle(Some(2)), Settled::Failed);
        assert_eq!(
            case.text(SERVER),
            "marfa-server 0.0.75",
            "the new server stays"
        );
        assert_eq!(case.text(MARFA), "marfa 0.0.74", "the old marfa starts it");
        assert!(case.record.pending().unwrap().is_some());
        let (outcome, reason) = case.last();
        assert_eq!(outcome, "failed");
        assert!(reason.contains("0.0.74's marfa was put back"), "{reason}");
    }

    #[test]
    fn a_half_swap_after_the_database_changed_says_how_to_finish_and_keeps_the_record() {
        let case = Case::new("half-moved");
        fs::remove_file(next_marfa(&case.bin())).unwrap();
        assert_eq!(case.settle(Some(2)), Settled::Failed);
        assert_eq!(
            case.text(SERVER),
            "marfa-server 0.0.75",
            "the running release stays"
        );
        let (outcome, reason) = case.last();
        assert_eq!(outcome, "failed");
        assert!(
            reason.contains("cannot be put back") && reason.contains("Install release 0.0.75"),
            "{reason}"
        );
        assert!(
            case.record.pending().unwrap().is_some(),
            "the record stays, so marfa server run still starts this release"
        );
    }

    #[test]
    fn an_update_that_ended_only_finishes_its_swap_and_never_puts_the_old_release_back() {
        let case = Case::new("ended");
        let failed = "release 0.0.74 could not be put back, and 0.0.75's marfa could not be either";
        case.record
            .end(
                AT,
                Outcome::Failed,
                "0.0.75",
                Some(failed.into()),
                Some("attempt"),
            )
            .unwrap();
        let next = next_marfa(&case.bin());
        fs::remove_file(&next).unwrap();
        fs::create_dir(&next).unwrap();
        assert_eq!(case.settle(Some(1)), Settled::Nothing);
        assert_eq!(case.text(SERVER), "marfa-server 0.0.75");
        assert_eq!(case.text(MARFA), "marfa 0.0.74");
        assert!(case.record.pending().unwrap().is_some());
        assert_eq!(case.last(), ("failed".into(), failed.into()));

        fs::remove_dir(&next).unwrap();
        fs::write(&next, "marfa 0.0.75").unwrap();
        assert_eq!(case.settle(Some(1)), Settled::Succeeded, "the witness");
        assert_eq!(case.text(MARFA), "marfa 0.0.75");
        assert_eq!(case.record.pending().unwrap(), None);
        assert_eq!(case.last(), ("succeeded".into(), String::new()));
    }

    #[test]
    fn the_old_server_is_asked_before_it_is_put_back_and_a_refusal_keeps_the_new_release() {
        let case = Case::new("refuses");
        fs::remove_file(next_marfa(&case.bin())).unwrap();
        let settled = case.settle_asking(&|_| {
            Some("release 0.0.74 will not open the database: it is newer".into())
        });
        assert_eq!(settled, Settled::Failed);
        assert_eq!(case.text(SERVER), "marfa-server 0.0.75");
        let (outcome, reason) = case.last();
        assert_eq!(outcome, "failed");
        assert!(
            reason.contains("0.0.74 cannot be put back: release 0.0.74 will not open the database"),
            "{reason}"
        );
        assert!(case.record.pending().unwrap().is_some());
    }

    #[test]
    fn the_step_over_an_ended_update_depends_on_the_release_the_server_runs() {
        let case = Case::new("step");
        case.record
            .end(
                AT,
                Outcome::Failed,
                "0.0.75",
                Some("finish by hand".into()),
                Some("attempt"),
            )
            .unwrap();
        for (running, ends) in [
            (
                "0.0.75",
                "then restart this server's service. If you have done both, wait for the update to settle.",
            ),
            (
                "0.0.74",
                "On this server's host, restart this server's service.",
            ),
        ] {
            let step = kept(&case.record, &case.bin(), running).unwrap().step;
            assert!(step.ends_with(ends), "{running}: {step}");
            assert!(!step.contains("upgrade"), "{running}: {step}");
        }
    }

    #[test]
    fn a_success_whose_record_stayed_is_only_cleared_at_the_next_settle() {
        let case = Case::new("succeeded-kept");
        finish_swap(&case.bin()).unwrap();
        case.record
            .end(AT, Outcome::Succeeded, "0.0.75", None, Some("attempt"))
            .unwrap();
        let settled = settle(
            &case.record,
            None,
            "0.0.75",
            "2030-01-02T04:00:00.000Z",
            &|_| None,
            &|program| fs::read_to_string(program).ok(),
        );
        assert_eq!(settled, Settled::Succeeded);
        assert_eq!(case.record.pending().unwrap(), None);
        assert_eq!(case.record.last().unwrap().unwrap().finished_at, AT);
    }

    #[test]
    fn the_step_over_a_success_whose_record_stayed_names_the_record_to_remove() {
        let case = Case::new("succeeded-step");
        case.record
            .end(AT, Outcome::Succeeded, "0.0.75", None, Some("attempt"))
            .unwrap();
        let kept = kept(&case.record, &case.bin(), "0.0.75").unwrap();
        assert_eq!(
            kept.step,
            format!(
                "On this server's host, remove {}, then restart this server's service.",
                case.record.path().join("pending.json").display()
            )
        );
        let words = kept.words();
        assert!(
            words.contains("succeeded, but its record could not be removed"),
            "{words}"
        );
    }

    #[test]
    fn a_record_that_does_not_read_names_what_to_remove_and_restarts_the_service() {
        let case = Case::new("unreadable");
        let folder = case.record.path();
        fs::write(folder.join("last.json"), "not a record").unwrap();
        let step = kept(&case.record, &case.bin(), "0.0.75").unwrap().step;
        assert_eq!(
            step,
            format!(
                "On this server's host, remove {}, then restart this server's service.",
                folder.join("last.json").display()
            )
        );

        fs::write(folder.join("pending.json"), "not a record").unwrap();
        let kept = kept(&case.record, &case.bin(), "0.0.75").unwrap();
        assert_eq!(kept.release, None);
        assert!(
            kept.step
                .contains("install the release `marfa-server` reports")
                && kept.step.ends_with("and restart this server's service."),
            "{}",
            kept.step
        );
        let waiting = next_marfa(&case.bin());
        assert!(
            kept.step.contains(&waiting.display().to_string())
                && kept.step.ends_with("and restart this server's service."),
            "a waiting marfa is named: {}",
            kept.step
        );

        fs::remove_file(&waiting).unwrap();
        let tidy = kept_over(&case).unwrap().step;
        assert!(!tidy.contains(".marfa.next"), "{tidy}");
    }

    fn kept_over(case: &Case) -> Option<Kept> {
        kept(&case.record, &case.bin(), "0.0.75")
    }

    // A folder where the outcome's partial write goes makes writing it fail, as a full disk does.
    fn unwritable(case: &Case) -> PathBuf {
        let partial = case.record.path().join("last.json.partial");
        fs::create_dir_all(&partial).unwrap();
        partial
    }

    #[test]
    fn a_success_whose_outcome_cannot_be_written_is_marked_and_still_succeeds() {
        let case = Case::new("succeeded-marked");
        let partial = unwritable(&case);
        assert_eq!(case.settle(Some(1)), Settled::Succeeded);
        assert_eq!(case.record.pending().unwrap(), None);
        assert!(case.record.path().join("ended-succeeded.json").exists());
        assert_eq!(case.last(), ("succeeded".into(), String::new()));
        assert_eq!(case.settle(Some(1)), Settled::Nothing, "nothing is left");

        let kept = kept_over(&case).unwrap();
        assert_eq!(kept.release.as_deref(), Some("0.0.75"));
        assert_eq!(
            kept.step,
            format!(
                "On this server's host, free disk space where {} is, then start the update again.",
                case.record.path().display()
            )
        );

        fs::remove_dir(&partial).unwrap();
        unmark(&case.record);
        assert_eq!(kept_over(&case), None, "a start is no longer refused");
        assert_eq!(case.last(), ("succeeded".into(), String::new()));
        assert!(!case.record.path().join("ended-succeeded.json").exists());
    }

    #[test]
    fn a_failure_whose_outcome_cannot_be_written_keeps_the_record_and_marks_it_as_ended() {
        let case = Case::new("failed-marked");
        unwritable(&case);
        fs::remove_file(next_marfa(&case.bin())).unwrap();
        assert_eq!(case.settle(Some(2)), Settled::Failed);
        assert!(case.record.pending().unwrap().is_some(), "the record stays");
        assert!(case.record.path().join("ended-failed.json").exists());
        assert_eq!(case.last().0, "failed");
        assert_eq!(
            case.settle(Some(2)),
            Settled::Nothing,
            "an ended update is never put back later"
        );
        assert_eq!(case.text(SERVER), "marfa-server 0.0.75");
    }

    #[test]
    fn an_unreadable_marker_is_named_in_the_step() {
        let case = Case::new("marker-unread");
        let marker = case.record.path().join("ended-paused.json");
        fs::write(&marker, "{}").unwrap();
        let kept = kept_over(&case).unwrap();
        assert_eq!(kept.release, None);
        assert_eq!(
            kept.step,
            format!(
                "On this server's host, remove {}, then start the update again.",
                marker.display()
            )
        );
    }

    #[test]
    fn an_unreadable_marker_never_stops_an_update_from_settling() {
        let case = Case::new("marker-unread-settles");
        fs::write(case.record.path().join("ended-cancelled.json"), "{}").unwrap();
        assert_eq!(case.settle(Some(1)), Settled::Succeeded);
        assert_eq!(case.record.pending().unwrap(), None);
        assert_eq!(case.last(), ("succeeded".into(), String::new()));
    }

    #[test]
    fn a_server_of_another_release_settles_nothing() {
        let case = Case::new("other");
        let settled = settle(&case.record, None, "0.0.74", AT, &|_| None, &|_| None);
        assert_eq!(settled, Settled::Nothing);
        assert!(case.record.pending().unwrap().is_some());
        assert!(next_marfa(&case.bin()).exists());
    }
}
