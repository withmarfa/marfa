use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::error::CoreError;
use crate::{Core, Result};

#[derive(Default)]
pub(crate) struct SendCheck(Mutex<Due>);

#[derive(Default)]
enum Due {
    #[default]
    Free,
    Owed,
    Passed,
    Failed(CoreError),
}

/// While it lives, each write waits on `Core::cleared_to_send`, and the transport refuses one sent before the check passed.
pub(crate) struct SendsHeld<'a>(&'a Core);

impl Drop for SendsHeld<'_> {
    fn drop(&mut self) {
        self.0.set_due(Due::Free);
    }
}

impl Core {
    pub(crate) fn hold_sends(&self, passed: bool) -> SendsHeld<'_> {
        self.set_due(if passed { Due::Passed } else { Due::Owed });
        SendsHeld(self)
    }

    /// A catch-up made the same checks.
    pub(crate) fn sends_passed(&self) {
        let mut due = self.due();
        if matches!(*due, Due::Owed) {
            *due = Due::Passed;
            self.hold_writes(&due);
        }
    }

    /// `folder-setup/restored-checked-before-send`: made once, before the first write of a run that holds sends.
    pub(crate) fn cleared_to_send(&self, stop: &AtomicBool) -> Result<()> {
        let mut due = self.due();
        match &*due {
            Due::Free | Due::Passed => return Ok(()),
            Due::Failed(error) => return Err(error.clone()),
            Due::Owed => {}
        }
        match self.restore_checked(stop) {
            Ok(()) => *due = Due::Passed,
            Err(CoreError::Canceled) => return Err(CoreError::Canceled),
            Err(error) => *due = Due::Failed(error),
        }
        self.hold_writes(&due);
        match &*due {
            Due::Failed(error) => Err(error.clone()),
            _ => Ok(()),
        }
    }

    pub(crate) fn sends_refused(&self) -> Option<CoreError> {
        match &*self.due() {
            Due::Failed(error) => Some(error.clone()),
            _ => None,
        }
    }

    fn set_due(&self, next: Due) {
        let mut due = self.due();
        *due = next;
        self.hold_writes(&due);
    }

    fn hold_writes(&self, due: &Due) {
        if let Some(http) = self.http.as_deref() {
            http.hold_writes(matches!(due, Due::Owed | Due::Failed(_)));
        }
    }

    fn due(&self) -> MutexGuard<'_, Due> {
        self.send_check
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use crate::http::{Method, Outgoing};
    use crate::scripted::{
        Answer, Scripted, Then, certified, copy_marker, event, item_payload, json, refusal, stream,
    };
    use crate::{Core, CoreError, NEVER_STOPPED, Server};

    fn copy(server: &Scripted) -> Core {
        Core::open_in_memory(Some(Server {
            url: server.url(),
            key: "k".into(),
        }))
        .unwrap()
    }

    fn send(core: &Core) -> crate::Result<()> {
        core.http()?
            .send(&Outgoing {
                method: Method::Post,
                segments: vec!["items".into()],
                params: Vec::new(),
                body: "{}",
                idempotency_key: "key",
            })
            .map(drop)
    }

    #[test]
    fn a_held_write_waits_for_the_check_and_goes_once_it_passed() {
        let server = Scripted::start();
        let core = copy(&server);
        let held = core.hold_sends(false);
        assert!(matches!(send(&core), Err(CoreError::Invalid(_))));
        assert!(!server.paths().contains(&"/items".to_string()));
        core.cleared_to_send(&NEVER_STOPPED).unwrap();
        send(&core).unwrap();
        assert!(
            server.paths().contains(&"/items".to_string()),
            "the witness"
        );
        drop(held);
    }

    #[test]
    fn a_write_goes_once_the_run_lets_go() {
        let server = Scripted::start();
        let core = copy(&server);
        drop(core.hold_sends(false));
        send(&core).unwrap();
        assert!(server.paths().contains(&"/items".to_string()));
    }

    /// A copy of `n00` on, `written` items each written by this device a second ago, with its cursor at 40 and no event of them taken.
    fn written(server: &Scripted, written: usize) -> std::sync::Arc<Core> {
        use crate::hydrate_refill_tests::{put, receipt, row};
        let core = crate::stop_tests::copy(server);
        for id in ids(written) {
            let row = row(&id, 1, &[]);
            put(&core, std::slice::from_ref(&row));
            receipt(&core, &id, 1, false, false);
            server.on(
                &format!("/items/{id}"),
                vec![certified(json(200, &row.to_string()))],
            );
        }
        let conn = core.conn().unwrap();
        conn.execute(
            "UPDATE answer_receipts SET answered_at = answered_at - 1000",
            [],
        )
        .unwrap();
        crate::store::set_cursor(&conn, "40", None).unwrap();
        drop(conn);
        core
    }

    fn ids(count: usize) -> Vec<String> {
        (0..count).map(|at| format!("n{at:02}")).collect()
    }

    /// The write of `n{at}` as the log shows it, at `40 + at`.
    fn shown(at: usize) -> String {
        event(
            &(40 + at).to_string(),
            "item.updated",
            &item_payload("item.updated", &format!("n{at:02}"), "core.note", 1),
        )
    }

    fn log(events: std::ops::Range<usize>, live: bool) -> Vec<String> {
        let mut frames = vec![copy_marker("stream_cursor", "60")];
        frames.extend(events.map(shown));
        frames.extend(live.then(|| copy_marker("stream_live", "60")));
        frames
    }

    fn lasting_past_its_bound(frames: Vec<String>) -> Answer {
        stream(
            frames,
            Then::Hold {
                keepalive: None,
                lasting: None,
            },
        )
    }

    fn check(core: &Core) -> crate::Result<()> {
        let _held = core.hold_sends(false);
        core.cleared_to_send(&NEVER_STOPPED)
    }

    /// Checks the restore, and names the rows it read alone.
    fn read_alone(server: &Scripted, core: &Core) -> (crate::Result<()>, Vec<String>) {
        let before = server.paths().len();
        let checked = check(core);
        let mut read = server.paths().split_off(before);
        read.retain(|path| path.starts_with("/items/"));
        read.sort();
        (checked, read)
    }

    #[test]
    fn a_check_of_many_answered_writes_reads_alone_only_the_row_no_event_shows_and_only_once() {
        let server = Scripted::start();
        let core = written(&server, 12);
        server.on("/events", vec![stream(log(1..12, true), Then::End)]);
        assert_eq!(
            read_alone(&server, &core),
            (Ok(()), vec!["/items/n00".into()])
        );
        assert_eq!(read_alone(&server, &core), (Ok(()), vec![]));
        assert_eq!(server.seen("/events").len(), 2);
    }

    #[test]
    fn a_check_of_a_few_answered_writes_reads_each_row_alone_every_time() {
        let server = Scripted::start();
        let core = written(&server, 3);
        server.on("/events", vec![stream(log(1..3, true), Then::End)]);
        for _ in 0..2 {
            let (checked, read) = read_alone(&server, &core);
            checked.unwrap();
            assert_eq!(read, ["/items/n00", "/items/n01", "/items/n02"]);
        }
    }

    fn bounded(core: &Core) {
        core.watch.set_follow_pace(crate::catch_up::Pace {
            whole_stream: std::time::Duration::from_millis(300),
            ..crate::catch_up::PACE
        });
    }

    #[test]
    fn a_check_longer_than_one_opening_reads_on_from_the_last_event_it_read() {
        let server = Scripted::start();
        let core = written(&server, 12);
        bounded(&core);
        server.on(
            "/events",
            vec![
                lasting_past_its_bound(log(1..5, false)),
                lasting_past_its_bound(log(4..5, false)),
                lasting_past_its_bound(log(4..9, false)),
                stream(log(8..12, true), Then::End),
            ],
        );
        assert_eq!(
            read_alone(&server, &core),
            (Ok(()), vec!["/items/n00".into()])
        );
        // Each from the event before the last read, which the check compares (`device/fingerprint-missing-resumes-before-last`).
        let from: Vec<_> = server.seen("/events");
        let from: Vec<_> = from
            .iter()
            .map(|seen| seen.last_event_id.as_deref())
            .collect();
        assert_eq!(from, [Some("40"), Some("43"), Some("43"), Some("47")]);
    }

    #[test]
    fn a_check_finds_a_server_put_back_between_two_openings() {
        let server = Scripted::start();
        let core = written(&server, 12);
        bounded(&core);
        let mut other = log(5..12, true);
        other.insert(
            1,
            event(
                "44",
                "item.updated",
                &item_payload("item.updated", "another", "core.note", 1),
            ),
        );
        server.on(
            "/events",
            vec![
                lasting_past_its_bound(log(1..5, false)),
                stream(other, Then::End),
            ],
        );
        let (checked, read) = read_alone(&server, &core);
        assert!(
            matches!(checked, Err(CoreError::CopyExpired { .. })),
            "{checked:?}"
        );
        assert_eq!(read, Vec::<String>::new());
    }

    #[test]
    fn a_check_whose_openings_bring_nothing_new_ends_after_three_and_says_so() {
        let server = Scripted::start();
        let core = written(&server, 12);
        bounded(&core);
        server.on(
            "/events",
            vec![
                lasting_past_its_bound(log(1..5, false)),
                lasting_past_its_bound(log(4..5, false)),
            ],
        );
        let (checked, read) = read_alone(&server, &core);
        assert!(
            matches!(&checked, Err(CoreError::Network(said)) if said.contains("no new event in 3 openings")),
            "{checked:?}"
        );
        assert_eq!(read, Vec::<String>::new());
        assert_eq!(server.seen("/events").len(), 4);
    }

    #[test]
    fn a_check_a_limit_ends_among_the_rows_it_reads_alone_does_not_read_them_again() {
        let server = Scripted::start();
        let core = written(&server, 24);
        // The log shows none of them, so each is read alone.
        server.on("/events", vec![stream(log(0..0, true), Then::End)]);
        let row = crate::hydrate_refill_tests::row("n09", 1, &[]).to_string();
        server.on(
            "/items/n09",
            vec![
                certified(refusal(429, "rate_limited")),
                certified(json(200, &row)),
            ],
        );
        let (checked, first) = read_alone(&server, &core);
        assert!(checked.is_err_and(|error| error.is_limit_named()));
        let (checked, second) = read_alone(&server, &core);
        checked.unwrap();
        assert_eq!(first.len() + second.len(), 25);
        assert!(
            first
                .iter()
                .filter(|read| second.contains(read))
                .eq(["/items/n09"])
        );
    }
}
