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
    use crate::scripted::Scripted;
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
}
