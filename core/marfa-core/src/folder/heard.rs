use std::sync::{MutexGuard, PoisonError};

use super::Folder;
use crate::drain::Cut;
use crate::error::CoreError;
use crate::http::Http;
use crate::{DrainReport, Result, store};

pub(super) const META_UNAVAILABLE: &str = "folder_server_unavailable";

pub(super) fn unavailable(conn: &rusqlite::Connection) -> Result<bool> {
    Ok(store::meta_get(conn, META_UNAVAILABLE)?.is_some())
}

// Kept apart, because a server can refuse the one while it answers the other.
#[derive(Debug, Default)]
pub(super) struct Heard {
    reads_fail: bool,
    writes_fail: bool,
    recorded: Option<bool>,
    // Recorded since the last health report took it.
    anew: bool,
}

// folder-sync/report-own-failure: a full disk and the like say nothing of the server, so only what is listed here does.
fn of_the_server(error: &CoreError) -> bool {
    match error {
        CoreError::RenewalFailed(cause) | CoreError::RenewalUnsure { cause, .. } => {
            of_the_server(cause)
        }
        CoreError::CopyExpired { .. } => super::needs_adding_again(error) || super::unproven(error),
        CoreError::StreamIncomplete { .. } => !super::copy_changed(error),
        CoreError::Unauthorized { .. } => false,
        CoreError::Network(_)
        | CoreError::ConnectionRefused { .. }
        | CoreError::Decoding(_)
        | CoreError::RenewalRefused { .. }
        | CoreError::SignedOut { .. }
        | CoreError::ContractMismatch { .. }
        | CoreError::ServerTooOld { .. } => true,
        error => error.answer().is_some(),
    }
}

// Every read of the server's changes and every drain a folder makes goes through `hearing_read` or `hearing_drain`, which record what the server's part of it came to, so no caller passes that on. A watch's stream says it through `heard_failing` and `heard_well`.
impl Folder {
    pub(super) fn hearing_read<T>(&self, read: impl FnOnce() -> Result<T>) -> Result<T> {
        let before = self.answers();
        let result = read();
        let refused = result.as_ref().is_err_and(of_the_server);
        if let Some(fails) = self.fails_since(before, refused) {
            self.heard(|heard| heard.reads_fail = fails);
        }
        result
    }

    pub(super) fn hearing_drain(
        &self,
        drain: impl FnOnce() -> std::result::Result<DrainReport, Cut>,
    ) -> std::result::Result<DrainReport, Cut> {
        let before = self.answers();
        let result = drain();
        let refused = match &result {
            // A drain also says `unavailable` of a full disk, which fails no request.
            Ok(report) => report.unavailable.is_some() && self.answers().1 > before.1,
            Err(cut) => of_the_server(&cut.error),
        };
        if let Some(fails) = self.fails_since(before, refused) {
            self.heard(|heard| heard.writes_fail = fails);
        }
        result
    }

    // Answers whether the failure is the server's; one of this machine's own records nothing.
    pub(super) fn heard_failing(&self, error: &CoreError) -> bool {
        let fails = of_the_server(error);
        if fails {
            self.heard(|heard| heard.reads_fail = true);
        }
        fails
    }

    // The writes too where neither a write nor the read after one waits, because no drain would then ask again.
    pub(super) fn heard_well(&self) {
        self.heard(|heard| {
            heard.reads_fail = false;
            heard.writes_fail =
                heard.writes_fail && (self.has_unanswered_writes() || self.owes_reads());
        });
    }

    fn owes_reads(&self) -> bool {
        self.core
            .conn()
            .and_then(|conn| crate::drain::any_owed(&conn))
            .unwrap_or(true)
    }

    // A run is judged by its own answers, not by what an earlier one on this handle met.
    pub(super) fn begin_run(&self) {
        *self.last_heard() = Heard::default();
    }

    pub(super) fn server_fails(&self) -> bool {
        let heard = self.last_heard();
        heard.reads_fail || heard.writes_fail
    }

    fn answers(&self) -> (u64, u64) {
        self.core.http().map_or((0, 0), Http::answers)
    }

    // `None` where the server was asked nothing.
    fn fails_since(&self, before: (u64, u64), refused: bool) -> Option<bool> {
        let now = self.answers();
        (now != before).then_some(refused || now.0 == before.0)
    }

    fn heard(&self, change: impl FnOnce(&mut Heard)) {
        // Held until it is written down: of two threads' answers, the later one stays recorded.
        let mut heard = self.last_heard();
        change(&mut heard);
        let unavailable = heard.reads_fail || heard.writes_fail;
        if heard.recorded == Some(unavailable) {
            return;
        }
        let written = self.core.conn().and_then(|conn| match unavailable {
            true => store::meta_set(&conn, META_UNAVAILABLE, &store::now_iso()),
            false => store::meta_delete(&conn, META_UNAVAILABLE),
        });
        heard.recorded = written.is_ok().then_some(unavailable);
        heard.anew = true;
    }

    pub(super) fn heard_anew(&self, next: bool) -> bool {
        std::mem::replace(&mut self.last_heard().anew, next)
    }

    fn last_heard(&self) -> MutexGuard<'_, Heard> {
        self.heard.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::held_links_tests::{nothing_found, online_folder};
    use crate::scripted::{self, INSTANCE};

    fn says(folder: &Folder) -> bool {
        unavailable(&folder.core.conn().unwrap()).unwrap()
    }

    fn drained(why: Option<&str>) -> std::result::Result<DrainReport, Cut> {
        let mut report = DrainReport::empty();
        report.unavailable = why.map(str::to_string);
        Ok(report)
    }

    #[test]
    fn a_drain_stopped_by_a_full_disk_says_nothing_of_the_server_and_one_it_refused_does() {
        let (_dir, folder, server) = online_folder(nothing_found());
        let full = Some("local storage is full");
        folder.hearing_drain(|| drained(full)).unwrap();
        assert!(!says(&folder), "nothing was asked");
        let ask = |why| {
            let _ = folder.core.http().unwrap().served();
            drained(why)
        };
        server.on("/", vec![scripted::refusal(503, "unavailable")]);
        folder.hearing_drain(|| ask(full)).unwrap();
        assert!(says(&folder), "the witness: the server refused the request");
        folder.hearing_drain(|| drained(None)).unwrap();
        assert!(says(&folder), "nothing was asked");
        server.on("/", vec![scripted::root(INSTANCE)]);
        folder.hearing_drain(|| ask(full)).unwrap();
        assert!(!says(&folder), "the server answered, and the disk is full");
        assert!(!folder.heard_failing(&CoreError::StorageFull("full".into())));
        assert!(!says(&folder), "a stream cut by the same full disk");
        assert!(folder.heard_failing(&CoreError::Network("away".into())));
        assert!(says(&folder), "the witness: a stream the server cut");
    }

    #[test]
    fn a_refused_drain_outlasts_a_good_read_of_the_same_run_and_not_the_next_run() {
        let (_dir, folder, server) = online_folder(nothing_found());
        server.on(
            "/",
            vec![
                scripted::refusal(503, "unavailable"),
                scripted::root(INSTANCE),
            ],
        );
        let ask = || folder.core.http().unwrap().served().map(drop);
        let drain = || {
            let failed = ask().err().map(|error| error.to_string());
            drained(failed.as_deref())
        };
        folder.hearing_drain(drain).unwrap();
        folder.hearing_read(ask).unwrap();
        assert!(says(&folder), "the edits still wait");
        folder.begin_run();
        assert!(says(&folder), "a run that asks nothing changes nothing");
        folder.hearing_read(ask).unwrap();
        assert!(!says(&folder));

        folder.heard_failing(&CoreError::Network("away".into()));
        folder.hearing_drain(drain).unwrap();
        assert!(says(&folder), "a drain under way as the stream was lost");
        folder.heard_well();
        assert!(!says(&folder));
    }

    #[test]
    fn a_read_refused_with_no_proof_is_the_servers_and_a_copy_changed_meanwhile_is_not() {
        assert!(!of_the_server(&crate::reach::Context::changed()));
        assert!(!of_the_server(&CoreError::expired("reach_changed")));
        assert!(of_the_server(&crate::reach::invalid()), "the witness");
    }

    #[test]
    fn a_stream_that_opens_and_then_says_nothing_is_no_usable_answer() {
        let (_dir, folder, server) = online_folder(nothing_found());
        server.on("/", vec![scripted::root(INSTANCE)]);
        let read = folder.hearing_read(|| {
            folder.core.http().unwrap().served()?;
            Err::<(), _>(CoreError::Network("the event stream sent nothing".into()))
        });
        assert!(read.is_err());
        assert!(says(&folder));
    }

    #[test]
    fn a_change_heard_on_the_stream_does_not_end_a_refusal_of_writes_that_still_wait() {
        let (dir, folder, server) = online_folder(nothing_found());
        std::fs::write(dir.path().join("typed.md"), "typed\n").unwrap();
        folder.scan().unwrap();
        let waits = folder.has_unanswered_writes();
        server.on("/", vec![scripted::refusal(503, "unavailable")]);
        folder
            .hearing_drain(|| {
                let failed = folder.core.http().unwrap().served().err();
                drained(failed.map(|error| error.to_string()).as_deref())
            })
            .unwrap();
        assert!(says(&folder));
        folder.heard_well();
        assert_eq!((waits, says(&folder)), (true, true));
    }

    #[test]
    fn a_restore_check_that_passed_before_a_settings_edit_is_a_usable_answer() {
        let (_dir, folder, server) = online_folder(nothing_found());
        let live = vec![
            scripted::copy_marker("stream_cursor", "10"),
            scripted::copy_marker("stream_live", "10"),
        ];
        server.on("/events", vec![scripted::stream(live, scripted::Then::End)]);
        folder.heard_failing(&CoreError::Network("away".into()));
        folder.begin_run();
        let _held = folder.core.hold_sends(false);
        folder
            .hearing_read(|| folder.core.cleared_to_send(&crate::NEVER_STOPPED))
            .unwrap();
        assert!(!says(&folder));
    }
}
