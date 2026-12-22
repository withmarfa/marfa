//! macOS keeps a program out of some folders until the person allows it: a removable or network
//! volume, Desktop, Documents, Downloads and cloud storage. While it asks, every open there waits.
//! Once refused, every open fails with `EPERM`. In both states `stat` still answers.

use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

/// The folder watch's reason codes, as its record writes them.
pub const ASKING: &str = "macos_asking";
pub const REFUSED: &str = "macos_refused";

const EPERM: i32 = 1;

const STAT_WAIT: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Asking,
    Refused,
}

impl Access {
    pub fn code(self) -> &'static str {
        match self {
            Access::Asking => ASKING,
            Access::Refused => REFUSED,
        }
    }

    pub fn of_code(code: &str) -> Option<Access> {
        match code {
            ASKING => Some(Access::Asking),
            REFUSED => Some(Access::Refused),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    RemovableVolume,
    NetworkVolume,
    Desktop,
    Documents,
    Downloads,
    ICloudDrive,
    CloudStorage,
    Elsewhere,
}

impl Place {
    // The names on macOS 27's switches, and the words its question ends with.
    fn switch(self) -> Option<&'static str> {
        Some(match self {
            Place::RemovableVolume => "Removable Volumes",
            Place::NetworkVolume => "Network Volumes",
            Place::Desktop => "Desktop",
            Place::Documents => "Documents",
            Place::Downloads => "Downloads",
            Place::ICloudDrive => "iCloud Drive",
            Place::CloudStorage => "the service that syncs this folder",
            Place::Elsewhere => return None,
        })
    }

    fn asked(self) -> &'static str {
        match self {
            Place::RemovableVolume => "files on a removable volume",
            Place::NetworkVolume => "files on a network volume",
            Place::Desktop => "files in your Desktop folder",
            Place::Documents => "files in your Documents folder",
            Place::Downloads => "files in your Downloads folder",
            Place::ICloudDrive => "files managed by iCloud Drive",
            Place::CloudStorage | Place::Elsewhere => "these files",
        }
    }
}

/// The name macOS asks about and lists: the program launchd started, or the app a command or a
/// library runs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Marfa,
    App,
}

impl Program {
    /// What macOS names for a server or a watch: the terminal app where a person runs it in one.
    pub fn running() -> Program {
        if io::stdin().is_terminal() {
            Program::App
        } else {
            Program::Marfa
        }
    }
}

/// A folder macOS holds or refuses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Withheld {
    pub access: Access,
    pub place: Place,
}

impl Withheld {
    /// `folder` names the folder within a sentence, such as "the backup folder /Volumes/Disk/M".
    pub fn said(&self, folder: &str, program: Program) -> String {
        let (name, mac, listed, then) = match program {
            Program::Marfa => (
                "Marfa",
                "On the Mac that runs Marfa",
                "marfa",
                "Marfa then uses the folder by itself.",
            ),
            Program::App => (
                "this app",
                "On this Mac",
                "the app (for a command, the terminal app)",
                "Then try again.",
            ),
        };
        let switched = match self.place.switch() {
            Some(switch) => format!("Files & Folders, and turn on {switch} under {listed}"),
            None => format!("Full Disk Access, and turn on {listed}"),
        };
        match self.access {
            Access::Asking => format!(
                "macOS is asking whether {name} can use {folder}. {mac}, choose Allow in the \
                 question about access to {}. {then} If there is no question, check that the \
                 disk responds.",
                self.place.asked()
            ),
            Access::Refused => format!(
                "macOS does not let {name} use {folder}. {mac}, open System Settings > Privacy & \
                 Security > {switched}. {then}"
            ),
        }
    }
}

/// Whether macOS refuses `folder`. It waits for as long as macOS is asking, so call it only where
/// an open may wait.
pub fn refused(folder: &Path) -> Option<Withheld> {
    if !judged() {
        return None;
    }
    let error = opened(&standing(folder)?).err()?;
    (error.raw_os_error() == Some(EPERM)).then(|| Withheld {
        access: Access::Refused,
        place: place_of(folder),
    })
}

/// Whether macOS is asking about `folder`, for one whose open has not answered. Where `stat` does
/// not answer either, the disk does not respond and macOS is not asking.
pub fn asking(folder: &Path) -> Option<Withheld> {
    if !judged() {
        return None;
    }
    let place = placed(folder)?;
    (place != Place::Elsewhere).then_some(Withheld {
        access: Access::Asking,
        place,
    })
}

/// Whether macOS holds or refuses `folder` now. An open there has `wait` to answer.
pub fn withheld(folder: &Path, wait: Duration) -> Option<Withheld> {
    if !judged() {
        return None;
    }
    let looked = folder.to_path_buf();
    answered("open", folder, wait, move || refused(&looked)).unwrap_or_else(|| asking(folder))
}

type Looks = Vec<(&'static str, PathBuf)>;

static LOOKS: Mutex<Looks> = Mutex::new(Vec::new());
static ENDED: Condvar = Condvar::new();

fn looks() -> MutexGuard<'static, Looks> {
    LOOKS.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Look(&'static str, PathBuf);

impl Drop for Look {
    fn drop(&mut self) {
        looks().retain(|(kind, folder)| *kind != self.0 || *folder != self.1);
        ENDED.notify_all();
    }
}

// A look that never answers keeps its thread, so each folder has one of a kind at most.
fn answered<T: Send + 'static>(
    kind: &'static str,
    folder: &Path,
    wait: Duration,
    look: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let until = Instant::now() + wait;
    let mut out = looks();
    while out.iter().any(|(k, at)| *k == kind && at == folder) {
        let left = until.checked_duration_since(Instant::now())?;
        out = ENDED
            .wait_timeout(out, left)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
    out.push((kind, folder.to_path_buf()));
    drop(out);
    let held = Look(kind, folder.to_path_buf());
    let (answer, answers) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("marfa-folder-access".into())
        .spawn(move || {
            let found = look();
            drop(held);
            let _ = answer.send(found);
        })
        .ok()?;
    answers
        .recv_timeout(until.saturating_duration_since(Instant::now()))
        .ok()
}

/// What a record's reason `code` says of `folder`.
pub fn recorded(code: &str, folder: &Path) -> Option<Withheld> {
    Access::of_code(code).map(|access| Withheld {
        access,
        place: placed(folder).unwrap_or(Place::Elsewhere),
    })
}

fn placed(folder: &Path) -> Option<Place> {
    let looked = folder.to_path_buf();
    answered("stat", folder, STAT_WAIT, move || {
        standing(&looked).map(|_| place_of(&looked))
    })?
}

/// Whether this system has these states.
pub fn judged() -> bool {
    #[cfg(any(debug_assertions, feature = "test-hooks"))]
    if stated::named() {
        return true;
    }
    cfg!(target_os = "macos")
}

// A folder not made yet is held as the one it would be made in is.
fn standing(folder: &Path) -> Option<PathBuf> {
    folder
        .ancestors()
        .find(|at| at.metadata().is_ok())
        .map(Path::to_path_buf)
}

fn opened(folder: &Path) -> io::Result<()> {
    #[cfg(any(debug_assertions, feature = "test-hooks"))]
    stated::opened(folder)?;
    folder.read_dir()?.next().transpose().map(|_| ())
}

fn place_of(folder: &Path) -> Place {
    #[cfg(any(debug_assertions, feature = "test-hooks"))]
    if stated::named() {
        return stated::place(folder);
    }
    #[cfg(target_os = "macos")]
    if let Some(place) = standing(folder).and_then(|at| at.canonicalize().ok()) {
        return in_home(&place).unwrap_or_else(|| on_volume(&place));
    }
    let _ = folder;
    Place::Elsewhere
}

#[cfg(target_os = "macos")]
fn in_home(folder: &Path) -> Option<Place> {
    let home = std::env::home_dir()?.canonicalize().ok()?;
    let within = folder.strip_prefix(home).ok()?;
    [
        ("Desktop", Place::Desktop),
        ("Documents", Place::Documents),
        ("Downloads", Place::Downloads),
        ("Library/Mobile Documents", Place::ICloudDrive),
        ("Library/CloudStorage", Place::CloudStorage),
    ]
    .into_iter()
    .find(|(name, _)| within.starts_with(name))
    .map(|(_, place)| place)
}

#[cfg(target_os = "macos")]
fn on_volume(folder: &Path) -> Place {
    // From the macOS 27 SDK's sys/mount.h.
    const MNT_REMOVABLE: u32 = 0x200;
    const MNT_LOCAL: u32 = 0x1000;
    match rustix::fs::statfs(folder) {
        Ok(found) if found.f_flags & MNT_LOCAL == 0 => Place::NetworkVolume,
        Ok(found) if found.f_flags & MNT_REMOVABLE != 0 => Place::RemovableVolume,
        _ => Place::Elsewhere,
    }
}

/// Stands in for macOS's answers where a test names a file. Each line of it is `asking <folder>`
/// or `refused <folder>`, for that folder and everything in it, and it is read at every open.
#[cfg(any(debug_assertions, feature = "test-hooks"))]
pub mod stated {
    use super::Duration;
    use super::{Access, EPERM, Path, PathBuf, Place, io};
    use std::sync::OnceLock;

    static ANSWERS: OnceLock<PathBuf> = OnceLock::new();

    pub fn set(answers: &Path) {
        let _ = ANSWERS.set(answers.to_path_buf());
    }

    pub(super) fn named() -> bool {
        ANSWERS.get().is_some()
    }

    fn answer(folder: &Path) -> Option<Access> {
        let folder = super::standing(folder)?.canonicalize().ok()?;
        let said = std::fs::read_to_string(ANSWERS.get()?).unwrap_or_default();
        said.lines().find_map(|line| {
            let (access, named) = line.split_once(' ')?;
            let named = Path::new(named);
            let named = named.canonicalize().unwrap_or_else(|_| named.into());
            folder
                .starts_with(named)
                .then_some(match access {
                    "asking" => Some(Access::Asking),
                    "refused" => Some(Access::Refused),
                    _ => None,
                })
                .flatten()
        })
    }

    pub(super) fn opened(folder: &Path) -> io::Result<()> {
        loop {
            match answer(folder) {
                Some(Access::Asking) => std::thread::sleep(Duration::from_millis(20)),
                Some(Access::Refused) => return Err(io::Error::from_raw_os_error(EPERM)),
                None => return Ok(()),
            }
        }
    }

    pub(super) fn place(folder: &Path) -> Place {
        match answer(folder) {
            Some(_) => Place::RemovableVolume,
            None => Place::Elsewhere,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_with_no_answer_is_asked_about_or_refused_or_neither() {
        let dir = tempfile::tempdir().unwrap();
        let (held, plain) = (dir.path().join("held"), dir.path().join("plain"));
        for folder in [&held, &plain] {
            std::fs::create_dir(folder).unwrap();
        }
        let answers = dir.path().join("answers");
        std::fs::write(&answers, format!("refused {}\n", held.display())).unwrap();
        stated::set(&answers);

        let refusal = refused(&held).unwrap();
        assert_eq!(refusal.access.code(), REFUSED);
        assert_eq!(refused(&held.join("not made yet")), Some(refusal));
        assert_eq!(refused(&plain), None);
        assert_eq!(asking(&plain), None);

        std::fs::write(&answers, format!("asking {}\n", held.display())).unwrap();
        let short = Duration::from_millis(200);
        for _ in 0..3 {
            let found = withheld(&held, short).unwrap();
            assert_eq!(found.access.code(), ASKING);
        }
        assert_eq!(looks().len(), 1, "one look waits on the folder");
        assert_eq!(withheld(&plain, short), None);
        std::fs::write(&answers, "").unwrap();
        // The look that waited ends, and the next one lists the folder.
        assert_eq!(withheld(&held, short * 50), None);
        assert_eq!(looks().len(), 0);
    }

    #[test]
    fn what_is_said_names_the_folder_and_the_switch() {
        let refusal = Withheld {
            access: Access::Refused,
            place: Place::RemovableVolume,
        };
        assert_eq!(
            refusal.said("the backup folder /Volumes/Disk/M", Program::Marfa),
            "macOS does not let Marfa use the backup folder /Volumes/Disk/M. On the Mac that runs \
             Marfa, open System Settings > Privacy & Security > Files & Folders, and turn on \
             Removable Volumes under marfa. Marfa then uses the folder by itself."
        );
        let asking = Withheld {
            access: Access::Asking,
            place: Place::Documents,
        };
        assert_eq!(
            asking.said("the folder /Users/me/Documents/M", Program::Marfa),
            "macOS is asking whether Marfa can use the folder /Users/me/Documents/M. On the Mac \
             that runs Marfa, choose Allow in the question about access to files in your \
             Documents folder. Marfa then uses the folder by itself. If there is no question, \
             check that the disk responds."
        );
        let elsewhere = Withheld {
            place: Place::Elsewhere,
            ..refusal
        };
        assert_eq!(
            elsewhere.said("the folder /Users/me/Library/Mail", Program::App),
            "macOS does not let this app use the folder /Users/me/Library/Mail. On this Mac, open \
             System Settings > Privacy & Security > Full Disk Access, and turn on the app (for a \
             command, the terminal app). Then try again."
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_the_sandbox_refuses_as_macos_does_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let held = dir.path().canonicalize().unwrap();
        let rule = format!(
            "(version 1)(allow default)(deny file-read-data (subpath \"{}\"))",
            held.display()
        );
        // The witness: without the rule the same look finds nothing.
        for (rule, found) in [
            ("(version 1)(allow default)", "none"),
            (rule.as_str(), "refused"),
        ] {
            let ran = std::process::Command::new("/usr/bin/sandbox-exec")
                .args(["-p", rule])
                .arg(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "folder_access::tests::looks_where_it_is_told",
                    "--nocapture",
                ])
                .env("LOOK_AT", &held)
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&ran.stdout).into_owned();
            assert!(said.contains(&format!("found {found}")), "{said}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn looks_where_it_is_told() {
        if let Some(folder) = std::env::var_os("LOOK_AT") {
            let found = refused(Path::new(&folder)).map_or("none", |_| "refused");
            println!("found {found}");
        }
    }
}
