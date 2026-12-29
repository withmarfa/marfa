use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::health::Observing;
use super::judge::Judging;
use super::registry::{self, Reached, Registered};
use super::{
    BeneathReport, CaughtUp, Drained, Folder, PullReport, STATE_DIR, ScanReport,
    SettingsFileReport, Synced,
};
use super::{elsewhere, state};
use crate::directory::Directory;
use crate::drain::Cut;
use crate::error::CoreError;
use crate::http::Renew;
use crate::model::HydrateReport;
use crate::{Result, Server};

// What a run's requests to the server came to: `None` where it asked nothing, which changes nothing the report says.
type Heard = Option<std::result::Result<(), CoreError>>;

/// What one sync of a folder did, step by step.
#[derive(Debug, Clone)]
pub struct SyncReport {
    /// The hydration a copy that did not answer for its slice took first.
    pub hydrated: Option<HydrateReport>,
    pub settings: SettingsFileReport,
    pub scan: ScanReport,
    /// Every write the sync sent, including those the pull queued after the first drain.
    pub drain: Drained,
    /// What the sync did to name the item the query narrows beneath; `None` where the query named no file path.
    pub beneath: Option<BeneathReport>,
    /// The hydration the drain took where the server said the copy's read reach had changed.
    pub rebuilt: Option<HydrateReport>,
    /// Why the catch-up could not reach the server, where it could not; the
    /// sync goes on to write out the copy it holds.
    pub catch_up: std::result::Result<CaughtUp, CoreError>,
    /// `None` where the catch-up failed and left a copy that is expired or not checked against the server. Where the sync pulled again after a rebuild, the later pull's.
    pub pull: Option<PullReport>,
}

/// What a pull that first caught up with the server did.
#[derive(Debug, Clone)]
pub struct CaughtPull {
    /// Why the catch-up could not reach the server, where it could not; the pull then wrote the copy as the last catch-up left it.
    pub catch_up: std::result::Result<CaughtUp, CoreError>,
    pub pull: PullReport,
}

/// What a send-only run of a folder did, step by step.
#[derive(Debug, Clone)]
pub struct SendReport {
    /// The hydration a copy that did not answer for its slice took first.
    pub hydrated: Option<HydrateReport>,
    pub settings: SettingsFileReport,
    pub scan: ScanReport,
    pub drain: Drained,
    /// As for `SyncReport`.
    pub rebuilt: Option<HydrateReport>,
    /// The files held or with a refused change when the run ended.
    pub(super) standing: HashSet<String>,
}

impl Folder {
    /// Everything a folder does, once: resumes an unfinished hydration, sends a settings edit, scans, drains, catches up, pulls, and drains and pulls again where those queued placements. A folder whose first sync waits to be confirmed is only read.
    pub fn sync(&self) -> Result<Synced> {
        self.refuse_while_stopped()?;
        let result = self.sync_observed();
        self.record_run(&result, |synced| match synced {
            Synced::Done(report) => {
                let complete = report.catch_up.is_ok()
                    && report
                        .pull
                        .as_ref()
                        .is_some_and(|pull| pull.limited.is_none())
                    && report.drain.report.unavailable.is_none()
                    && report.drain.report.stopped.is_none()
                    && report.drain.report.undelivered == 0
                    && report.drain.report.unsent == 0
                    && report.drain.report.held == 0
                    && report.drain.report.unmade == 0
                    && report.scan.root_gone.is_none()
                    && report
                        .beneath
                        .as_ref()
                        .is_none_or(|beneath| beneath.waiting.is_none())
                    && !report
                        .scan
                        .directories
                        .iter()
                        .any(|entry| matches!(entry.flag, "unreadable" | "gone"));
                let unavailable = report
                    .catch_up
                    .as_ref()
                    .err()
                    .cloned()
                    .or_else(|| stopped_by(&report.drain.report));
                self.health_observed(Observing {
                    reuse: false,
                    complete,
                    reached: unavailable.is_none(),
                    refresh: true,
                    pull: report.pull.as_ref(),
                    error: unavailable.as_ref(),
                    settings_problem: report.settings.flagged.is_some()
                        || report.settings.unwritten.is_some()
                        || report.pull.as_ref().is_some_and(|pull| {
                            pull.settings.flagged.is_some() || pull.settings.unwritten.is_some()
                        }),
                });
            }
            Synced::Waiting(_) => self.health_observe(false, true, None, None, false),
        });
        self.health_send();
        if matches!(result, Ok(Synced::Done(_))) {
            let _ = self.reclaim_space(&[]);
        }
        result
    }

    // Every way a command syncs records here, or `folders status` goes on saying what an earlier run found.
    fn record_run<T>(&self, result: &Result<T>, observe: impl FnOnce(&T)) {
        match result {
            Ok(report) => observe(report),
            Err(error) => self.health_observe(false, true, None, Some(error), false),
        }
    }

    /// Catches up with the server, then pulls, and sends nothing. Where the server cannot be reached, pulls the copy as the last catch-up left it and says why in the report; a server found restored stops the folder before any file is written.
    pub fn catch_up_and_pull(&self) -> Result<CaughtPull> {
        self.refuse_while_stopped()?;
        self.refuse_while_waiting()?;
        let result = self.catch_up_then_pull();
        // Recorded and not sent (`folder-sync/pull-sends-nothing`): the next run that sends a report carries it.
        self.record_run(&result, |caught| {
            let failed = caught.catch_up.as_ref().err();
            let settings = &caught.pull.settings;
            self.health_observed(Observing {
                reuse: false,
                complete: false,
                reached: failed.is_none(),
                refresh: true,
                pull: Some(&caught.pull),
                error: failed,
                settings_problem: settings.flagged.is_some() || settings.unwritten.is_some(),
            });
        });
        result
    }

    fn catch_up_then_pull(&self) -> Result<CaughtPull> {
        let catch_up = match self.catch_up() {
            Ok(caught) => Ok(caught),
            Err(error) if error.is_environmental() => Err(error),
            Err(error) => return Err(error),
        };
        let pull = match (self.pull(), &catch_up) {
            (Ok(pulled), _) => pulled,
            (Err(error), Err(unreached))
                if matches!(error, CoreError::HydrationIncomplete)
                    || super::pull::unchecked_copy(&error) =>
            {
                return Err(unreached.clone());
            }
            (Err(error), _) => return Err(error),
        };
        Ok(CaughtPull { catch_up, pull })
    }

    /// Scans the folder and sends what it holds, and goes no further: it writes no file into the directory and removes none. A copy that never hydrated hydrates first. Refused while the first sync waits to be confirmed.
    pub fn send_only(&self) -> Result<SendReport> {
        self.refuse_while_stopped()?;
        self.refuse_while_waiting()?;
        let result = self.send_only_observed();
        self.record_run(&result, |(report, heard)| {
            self.health_observed(Observing {
                reuse: false,
                complete: false,
                reached: matches!(heard, Some(Ok(()))),
                refresh: true,
                pull: None,
                error: heard.as_ref().and_then(|heard| heard.as_ref().err()),
                settings_problem: report.settings.flagged.is_some()
                    || report.settings.unwritten.is_some(),
            });
        });
        self.health_send();
        result.map(|(report, _)| report)
    }

    fn send_only_observed(&self) -> Result<(SendReport, Heard)> {
        let hydrated = self.resume()?;
        let caught_up = match self.read_own_writes() {
            Err(error) if error.is_environmental() => {
                let report = SendReport {
                    hydrated,
                    settings: SettingsFileReport::default(),
                    scan: ScanReport::default(),
                    drain: self.unchecked(&error)?,
                    rebuilt: None,
                    standing: HashSet::new(),
                };
                return Ok((report, Some(Err(error))));
            }
            read => read?,
        };
        let _held = self.core.hold_sends(hydrated.is_some() || caught_up);
        let (settings, refused) = self.settings_checked()?;
        let scan = self.scan_keeping_files()?;
        let mut rebuilt = None;
        let drained = match refused {
            Some(error) => Err(error),
            None => self.held_back(self.drain_rebuilding(&mut rebuilt))?,
        };
        let mut unchecked = None;
        let mut drain = match drained {
            Ok(drained) => drained,
            Err(error) => {
                let drain = self.unchecked(&error)?;
                unchecked = Some(error);
                drain
            }
        };
        drain.flagged.extend(self.copied_flags()?);
        let standing = state::bound_held_or_refused(&*self.core.conn()?)?
            .into_iter()
            .map(|bound| bound.path)
            .collect();
        let asked = hydrated.is_some() || caught_up || settings.sent || drain.report.answered > 0;
        let heard = match unchecked.or_else(|| stopped_by(&drain.report)) {
            Some(error) => Some(Err(error)),
            None => asked.then_some(Ok(())),
        };
        let report = SendReport {
            hydrated,
            settings,
            scan,
            drain,
            rebuilt,
            standing,
        };
        Ok((report, heard))
    }

    fn sync_observed(&self) -> Result<Synced> {
        if self.awaiting_confirmation()?
            && let Some(plan) = self.plan_first_sync()?
        {
            return Ok(Synced::Waiting(plan));
        }
        self.sync_confirmed()
            .map(|report| Synced::Done(Box::new(report)))
    }

    fn sync_confirmed(&self) -> Result<SyncReport> {
        let hydrated = self.resume()?;
        let caught_up = match self.read_own_writes() {
            Err(error) if error.is_environmental() => {
                return Ok(SyncReport {
                    hydrated,
                    settings: SettingsFileReport::default(),
                    scan: ScanReport::default(),
                    drain: self.unchecked(&error)?,
                    beneath: None,
                    rebuilt: None,
                    catch_up: Err(error),
                    pull: None,
                });
            }
            read => read?,
        };
        let _held = self.core.hold_sends(hydrated.is_some() || caught_up);
        // First, so the rest of the sync works on the new settings.
        let (settings, refused) = self.settings_checked()?;
        // After the edit, so a person can mend a bad path in the settings file.
        self.check_beneath_file()?;
        let mut scan = self.scan()?;
        let mut rebuilt = None;
        let sent = match refused {
            Some(error) => Err(error),
            None => self.held_back(self.send_naming_beneath(&mut scan, &mut rebuilt))?,
        };
        let (mut drain, beneath) = match sent {
            Ok(sent) => sent,
            Err(error) => {
                // The copy as earlier checked streams left it is still written out.
                let pull = match self.pull() {
                    Ok(pulled) => Some(pulled),
                    Err(CoreError::HydrationIncomplete) => None,
                    Err(error) if super::pull::unchecked_copy(&error) => None,
                    Err(error) => return Err(error),
                };
                return Ok(SyncReport {
                    hydrated,
                    settings,
                    scan,
                    drain: self.unchecked(&error)?,
                    beneath: None,
                    rebuilt,
                    catch_up: Err(error),
                    pull,
                });
            }
        };
        // After the file is sent, and before the catch-up reads the copy under the id.
        let catch_up = match self.catch_up() {
            Ok(caught) => {
                self.core.sends_passed();
                Ok(caught)
            }
            Err(error) if error.is_environmental() => Err(error),
            Err(error) => return Err(error),
        };
        let mut pull = match self.pull() {
            Ok(pulled) => Some(pulled),
            Err(CoreError::HydrationIncomplete) if catch_up.is_err() => None,
            Err(error) if catch_up.is_err() && super::pull::unchecked_copy(&error) => None,
            Err(error) => return Err(error),
        };
        if sends_again(catch_up.is_ok(), &drain.report) && pull.as_ref().is_some_and(places) {
            let rebuilt_before = rebuilt.is_some();
            drain.absorb(self.drain_rebuilding(&mut rebuilt)?);
            // A body rewritten for a retitled link was written at the version it was sent from, so the directory is brought to the copy once more.
            let relinked = pull.as_ref().is_some_and(|pulled| pulled.relinked > 0);
            if !rebuilt_before && rebuilt.is_some() || relinked {
                match self.pull() {
                    Ok(mut again) => {
                        let places_again = places(&again);
                        if let Some(first) = &pull {
                            again.add_writes(first);
                        }
                        if sends_again(true, &drain.report) && places_again {
                            drain.absorb(self.drain_rebuilding(&mut rebuilt)?);
                        }
                        pull = Some(again);
                    }
                    // The drain that owes the read says why.
                    Err(error) if super::pull::unchecked_copy(&error) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(SyncReport {
            hydrated,
            settings,
            scan,
            drain,
            beneath,
            rebuilt,
            catch_up,
            pull,
        })
    }

    fn send_naming_beneath(
        &self,
        scan: &mut ScanReport,
        rebuilt: &mut Option<HydrateReport>,
    ) -> Result<(Drained, Option<BeneathReport>)> {
        let mut drain = self.drain_rebuilding(rebuilt)?;
        let beneath = self.resolve_beneath()?;
        if scan.held_outside > 0 && beneath.as_ref().is_some_and(|said| said.resolved.is_some()) {
            scan.absorb_rescan(self.scan()?);
            drain.absorb(self.drain_rebuilding(rebuilt)?);
        }
        Ok((drain, beneath))
    }

    // The error is the failed restore check that holds back every write in the run.
    fn settings_checked(&self) -> Result<(SettingsFileReport, Option<CoreError>)> {
        if self.settings_edit_waits()? {
            self.refuse_if_restored()?;
            if let Err(error) = self.held_back(self.core.cleared_to_send(&crate::NEVER_STOPPED))? {
                return Ok((self.settings_edit_unchecked(&error)?, Some(error)));
            }
        }
        Ok((self.send_settings_edit()?, None))
    }

    // Once the restore checks failed, any error is that failure as `Ok(Err(..))`, unless it needs the folder added again.
    fn held_back<T>(&self, result: Result<T>) -> Result<std::result::Result<T, CoreError>> {
        let Err(error) = result else {
            return result.map(Ok);
        };
        let Some(refused) = self.core.sends_refused() else {
            return Err(error);
        };
        match self.stopped_if_rolled_back(refused) {
            error if super::needs_adding_again(&error) => Err(error),
            error => Ok(Err(error)),
        }
    }

    /// What a run that could not pass the restore checks reports in place of a drain: each write it would have sent first was not delivered.
    fn unchecked(&self, error: &CoreError) -> Result<Drained> {
        let mut report = crate::DrainReport::empty();
        report.unavailable = Some(error.to_string());
        if let Some(limited) = super::Limited::by(error) {
            report.limited = true;
            report.retry_after_seconds = limited.retry_after_seconds;
        }
        let writes = crate::store::queued_writes(&*self.core.conn()?)?;
        let waiting: HashSet<&str> = writes
            .iter()
            .filter(|write| state::unsent(write))
            .map(|write| write.id.as_str())
            .collect();
        report.undelivered = writes
            .iter()
            .filter(|write| {
                waiting.contains(write.id.as_str())
                    && !write
                        .depends_on
                        .iter()
                        .any(|ahead| waiting.contains(ahead.as_str()))
            })
            .count();
        Ok(Drained {
            report,
            gave_way: 0,
            withdrawn: HashSet::new(),
            flagged: Vec::new(),
            judging: Judging::default(),
        })
    }

    pub(super) fn drain_rebuilding(&self, rebuilt: &mut Option<HydrateReport>) -> Result<Drained> {
        self.refuse_if_restored()?;
        let _log = self.core.long_log()?;
        match self.drain_keeping(false) {
            Ok(drained) => Ok(drained),
            Err(Cut {
                error: CoreError::CopyExpired { reason, .. },
                settled,
            }) if reason == "reach_changed"
                && rebuilt.is_none()
                && self.core.sends_refused().is_none() =>
            {
                *rebuilt = Some(self.hydrate()?);
                let mut drained = *settled;
                drained.absorb(self.drain()?);
                Ok(drained)
            }
            Err(cut) => Err(cut.error),
        }
    }

    /// Takes the folder at `dir` off this machine: its own state goes and its files stay. Refused while writes wait, unless the first sync still waits to be confirmed or another instance answered at the folder's server. No symbolic link is followed.
    pub fn remove_at(dir: impl AsRef<Path>) -> Result<Removal> {
        Folder::remove_waiting(dir.as_ref(), None, None, None)
    }

    /// As `remove_at`, but where another process holds the folder, asks it to let go and waits up to `HANDOVER_WAIT`.
    /// With a `server`, first asks it to drop this copy's status report, renewing a refused token with `renew`; the folder is removed whatever it answers.
    pub fn remove_at_asking(
        dir: impl AsRef<Path>,
        server: Option<Server>,
        renew: Option<Renew>,
    ) -> Result<Removal> {
        Folder::remove_waiting(dir.as_ref(), server, renew, Some(super::HANDOVER_WAIT))
    }

    /// Whether `dir` holds a folder's store, read without opening it.
    pub fn is_at(dir: impl AsRef<Path>) -> bool {
        held(dir.as_ref())
    }

    /// Whether a command asks for, or works, the folder at `dir`, read
    /// without opening its store.
    pub fn asked_at(dir: impl AsRef<Path>) -> bool {
        Directory::open(dir.as_ref())
            .and_then(|root| root.child(Path::new(STATE_DIR), false))
            .is_ok_and(|state| super::handover::asked_at(&state))
    }

    fn remove_waiting(
        dir: &Path,
        server: Option<Server>,
        renew: Option<Renew>,
        wait: Option<Duration>,
    ) -> Result<Removal> {
        let spelled = registry::absolute(dir);
        let listed = registry::listing();
        if let Some(entry) = listed.iter().find(|entry| entry.dir == spelled) {
            return Folder::remove_listed(entry.clone(), server, renew, wait);
        }
        if let Some(link) = registry::first_link(&spelled) {
            let instead = match registry::reach(dir)? {
                Reached::Listed(entry) => format!(
                    "the folder it reaches is listed at {}; to remove that folder, name that path, as `folders list` shows it",
                    entry.dir.display()
                ),
                Reached::Unlisted(_) => "name the folder by a path without symbolic links".into(),
            };
            return Err(CoreError::Invalid(format!(
                "{} passes through the symbolic link {}, and `folders remove` takes a path through a link only where it is the path the folder registry lists; {instead}",
                spelled.display(),
                link.display()
            )));
        }
        let root = registry::named(dir)?;
        match registry::listed_at(&root, &listed) {
            Some(entry) => Folder::remove_listed(entry, server, renew, wait),
            None => {
                super::access::allowed(&root)?;
                let folder =
                    Folder::open_without_listing(root.clone(), server, wait)?.renewing(renew);
                let id = folder.folder_id().to_string();
                let (unsent, report) = folder.remove()?;
                Ok(Removal::Deleted {
                    dir: root,
                    folder: id,
                    unsent,
                    report,
                })
            }
        }
    }

    fn renewing(self, renew: Option<Renew>) -> Folder {
        if let Some(renew) = renew {
            self.core.renew_credential_with(renew);
        }
        self
    }

    fn remove_listed(
        entry: Registered,
        server: Option<Server>,
        renew: Option<Renew>,
        wait: Option<Duration>,
    ) -> Result<Removal> {
        if entry.dir.is_dir() {
            super::access::allowed(&entry.dir)?;
        }
        let reason = if let Some(link) = registry::first_link(&entry.dir) {
            format!("{} is now a symbolic link", link.display())
        } else if !held(&entry.dir) {
            "no folder state is there".to_string()
        } else {
            let folder =
                Folder::open_without_listing(entry.dir.clone(), server, wait)?.renewing(renew);
            match (&entry.store, elsewhere::listed_store(&folder.core)) {
                (Some(listed), Some(found)) if *listed == found => {
                    let id = folder.folder_id().to_string();
                    let (unsent, report) = folder.remove()?;
                    return Ok(Removal::Deleted {
                        dir: entry.dir,
                        folder: id,
                        unsent,
                        report,
                    });
                }
                (None, _) => "the registry lists no store for it, so the state there cannot be shown to be its own".to_string(),
                (Some(_), None) => "no store id can be read from the folder state there, so it cannot be shown to be its own".to_string(),
                (Some(_), Some(found)) => format!(
                    "the folder state there is not the one the registry lists for it; {}",
                    whose(&found)
                ),
            }
        };
        Folder::forget(&entry.dir)?;
        Ok(Removal::Unlisted {
            dir: entry.dir,
            reason,
            folder: entry.folder,
            copy: entry.store,
        })
    }
}

/// Why the folder's server may still hold the status report of a copy only taken off the registry.
pub const UNLISTED_REPORT_KEPT: &str =
    "only the registry entry went, so the folder's server was not asked to drop it";

/// What a removal did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removal {
    /// The folder's own state at this directory went; its files stay. `unsent` is what waited that no server could take, because another instance answers at the folder's server.
    Deleted {
        dir: PathBuf,
        folder: String,
        unsent: super::UnsentChanges,
        report: super::CopyReport,
    },
    /// Only the registry entry for this directory went, and nothing was
    /// deleted, for the reason given. `copy` is the store the registry listed,
    /// whose status report `marfa folders withdraw` drops once that copy is gone.
    Unlisted {
        dir: PathBuf,
        reason: String,
        folder: String,
        copy: Option<String>,
    },
}

fn whose(store: &str) -> String {
    let holder = registry::listing()
        .into_iter()
        .find(|entry| entry.store.as_deref() == Some(store));
    match holder {
        Some(entry) => format!(
            "it is the state of the folder listed at {}",
            entry.dir.display()
        ),
        None => "it is the state of a folder the registry does not list".to_string(),
    }
}

fn held(root: &Path) -> bool {
    Directory::open(root)
        .and_then(|root| root.child(Path::new(STATE_DIR), false))
        .and_then(|state| state.entry_identity(Path::new("core.sqlite")))
        .is_ok()
}

fn stopped_by(drain: &crate::DrainReport) -> Option<CoreError> {
    drain
        .unavailable
        .as_ref()
        .map(|_| CoreError::Network("unavailable".into()))
        .or_else(|| {
            drain.stopped.as_ref().map(|_| CoreError::Unauthorized {
                server: drain.refused_by.clone(),
                code: "unauthorized".into(),
                message: "credential refused".into(),
            })
        })
}

fn places(pulled: &PullReport) -> bool {
    pulled.placed + pulled.ended + pulled.relinked > 0 || pulled.linked
}

fn sends_again(caught_up: bool, first: &crate::DrainReport) -> bool {
    caught_up && first.unavailable.is_none() && first.stopped.is_none() && first.undelivered == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drained() -> crate::DrainReport {
        crate::DrainReport {
            answered: 1,
            held: 0,
            undelivered: 0,
            unsent: 0,
            unmade: 0,
            unavailable: None,
            limited: false,
            verdicts: Vec::new(),
            stopped: None,
            refused_by: None,
            unclaimed_sources: Vec::new(),
            retry_after_seconds: None,
        }
    }

    #[test]
    fn a_verdict_an_earlier_drain_told_leaves_with_a_write_a_later_drain_withdrew() {
        let told = |id: &str| crate::drain::DrainVerdict {
            id: id.into(),
            kind: crate::model::WriteKind::CreateEdge,
            item_id: None,
            edge_id: None,
            verdict: Some(crate::model::Verdict::Refused),
            reason: Some("edge_duplicate".into()),
            refusal: None,
            conflicted_copy_id: None,
            refusals: 0,
            replayed: false,
            merged_fields: Vec::new(),
            conflicts: Vec::new(),
        };
        let drained = |verdicts, withdrawn: &[&str]| Drained {
            report: crate::DrainReport {
                verdicts,
                ..drained()
            },
            gave_way: 0,
            withdrawn: withdrawn.iter().map(|id| id.to_string()).collect(),
            flagged: Vec::new(),
            judging: Judging::default(),
        };
        let mut first = drained(vec![told("kept"), told("withdrawn"), told("cleared")], &[]);
        first.absorb(drained(vec![told("later")], &["withdrawn"]));
        assert_eq!(
            first
                .report
                .verdicts
                .iter()
                .map(|verdict| verdict.id.as_str())
                .collect::<Vec<_>>(),
            vec!["kept", "cleared", "later"],
            "a withdrawn write kept its verdict, or another write lost its own"
        );
    }

    #[test]
    fn a_second_drain_goes_only_where_nothing_showed_the_server_unable_to_take_writes() {
        assert!(sends_again(true, &drained()), "the witness: it goes");
        assert!(!sends_again(false, &drained()), "the catch-up failed");
        let unreachable = crate::DrainReport {
            unavailable: Some("the server did not answer".into()),
            ..drained()
        };
        assert!(!sends_again(true, &unreachable));
        let refused = crate::DrainReport {
            stopped: Some("the server refused the credential".into()),
            ..drained()
        };
        assert!(!sends_again(true, &refused));
        let undelivered = crate::DrainReport {
            undelivered: 1,
            ..drained()
        };
        assert!(!sends_again(true, &undelivered));
    }
}
