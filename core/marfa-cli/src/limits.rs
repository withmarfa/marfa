//! A folder command waits out the server's limit with the folder let go, so another command or a watch can take it meanwhile.

use std::path::Path;
use std::time::Duration;

use marfa_core::folder::{Limited, RETRY_MOST, Turn};
use marfa_core::http::Renew;
use marfa_core::{CoreError, Folder, Server};

use crate::error::CliError;
use crate::folders::{self, Renewal};
use crate::remote::{Session, renewing};

/// Turns in a row in which nothing got through before the command gives up.
const IDLE_TURNS: usize = 3;

pub struct Opening<'a> {
    dir: &'a Path,
    server: Option<Server>,
    renew: Option<Renewal>,
}

impl<'a> Opening<'a> {
    /// The session is read once, so no turn asks a keychain again.
    pub fn new(dir: &'a Path, session: Option<Session>) -> Self {
        let (server, renew) = match session.map(folders::kept_session) {
            Some((server, renew)) => (Some(server), renew),
            None => (None, None),
        };
        Opening { dir, server, renew }
    }

    /// A watch holding the folder is asked to let it go, and takes it back once the folder is dropped.
    pub fn open(&self) -> Result<Folder, CliError> {
        let folder =
            Folder::open_asking(self.dir, self.server.clone()).map_err(folders::asked(self.dir))?;
        folders::say_replaced(&folder);
        renewing(folder.core(), self.renewed());
        Ok(folder)
    }

    pub fn add(&self, folder: &str) -> Result<Folder, CliError> {
        let folder = Folder::add(self.dir, folder, self.server.clone(), self.renewed())
            .map_err(folders::asked(self.dir))?;
        folders::say_replaced(&folder);
        Ok(folder)
    }

    fn renewed(&self) -> Option<Renew> {
        let renew = self.renew.clone()?;
        Some(Box::new(move |refused: &str| renew(refused)))
    }
}

/// What a command did over all its turns. `error` is what ended it, where a turn after the first failed or the limit held to the end; `report` then holds the turns before.
pub struct Ran<T> {
    pub folder: Option<Folder>,
    pub report: Option<T>,
    pub error: Option<CliError>,
}

impl<T> Ran<T> {
    /// The report, with what ended the command after it; what ended a command that reports nothing is the error.
    pub fn reported(self) -> Result<(T, Option<CliError>), CliError> {
        match (self.report, self.error) {
            (Some(report), error) => Ok((report, error)),
            (None, Some(error)) => Err(error),
            (None, None) => unreachable!("a turn ends with a report or an error"),
        }
    }

    fn failed(report: Option<T>, error: CliError) -> Self {
        Ran {
            folder: None,
            report,
            error: Some(error),
        }
    }
}

/// Runs `turn` until the server's limit keeps nothing back, waiting as long as the server asks between turns. `each` reads a turn's own report while its folder is open.
pub fn waited_out<T: Turn>(
    opening: &Opening<'_>,
    first: Folder,
    mut turn: impl FnMut(&Folder) -> Result<T, CoreError>,
    mut each: impl FnMut(&Folder, &T),
) -> Ran<T> {
    let mut folder = first;
    let mut report: Option<T> = None;
    let mut idle = 0;
    loop {
        let before = folder.progress().ok();
        let (limited, got_through, error) = match turn(&folder) {
            Ok(ran) => {
                each(&folder, &ran);
                let (limited, got_through) = (ran.limited(), ran.got_through());
                match &mut report {
                    Some(report) => report.absorb(ran),
                    None => report = Some(ran),
                }
                (limited, got_through, None)
            }
            Err(error) => (Limited::by(&error), false, Some(CliError::from(error))),
        };
        let Some(limited) = limited else {
            return Ran {
                folder: Some(folder),
                report,
                error,
            };
        };
        let got_through = got_through || folder.progress().ok() != before;
        idle = if got_through { 0 } else { idle + 1 };
        let wait = limited
            .retry_after_seconds
            .map_or(RETRY_MOST, Duration::from_secs)
            .max(Duration::from_secs(1));
        if idle == IDLE_TURNS {
            crate::errln!(
                "marfa: gave up, since the server is still limiting requests and nothing got through in {IDLE_TURNS} turns in a row; it asks for another {}s before the next request",
                wait.as_secs()
            );
            return Ran {
                folder: Some(folder),
                report,
                error,
            };
        }
        drop(folder);
        crate::errln!(
            "the server is limiting requests; waiting {}s",
            wait.as_secs()
        );
        std::thread::sleep(wait);
        folder = match opening.open() {
            Ok(folder) => folder,
            Err(error) => return Ran::failed(report, error),
        };
    }
}
