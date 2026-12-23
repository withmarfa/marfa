//! macOS keeps a program out of some folders until the person allows it: a removable or network
//! volume, Desktop, Documents, Downloads and cloud storage. While it asks, every open there waits.
//! Once refused, every open fails with `EPERM`. In both states `stat` still answers.

use std::collections::BTreeSet;
use std::io;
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
            Place::CloudStorage => "the switch for the cloud service, such as Dropbox,",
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
            Place::CloudStorage => "files managed by the cloud service",
            Place::Elsewhere => "these files",
        }
    }
}

/// The job of the folder watch that `marfa folders autostart on` starts.
pub const WATCH_JOB: &str = "so.marfa.folder-watch";
/// What the name of every native install's job begins with.
pub const SERVER_JOBS: &str = "so.marfa.server.";

/// The program macOS asks about and lists: the one launchd started, or the app this runs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Marfa,
    App,
}

impl Program {
    pub fn running() -> Program {
        // launchd gives a job's name to everything the job starts. It gives an app a name that
        // begins with `application.`, and a terminal's shell reads `0`.
        std::env::var("XPC_SERVICE_NAME").map_or(Program::App, |job| Program::of_job(&job))
    }

    fn of_job(job: &str) -> Program {
        if job == WATCH_JOB || job.starts_with(SERVER_JOBS) {
            Program::Marfa
        } else {
            Program::App
        }
    }
}

/// Who opens the folder, which decides the Mac the person goes to and what happens next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opener {
    Server(Program),
    Watch(Program),
    Command,
}

/// A folder macOS holds or refuses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Withheld {
    pub access: Access,
    pub place: Place,
}

impl Withheld {
    /// `folder` names the folder within a sentence, such as "the backup folder /Volumes/Disk/M".
    pub fn said(&self, folder: &str, opener: Opener) -> String {
        let (name, mac, then) = match opener {
            Opener::Server(_) => (
                "Marfa",
                "on the Mac that runs Marfa",
                "Marfa then uses the folder by itself.",
            ),
            Opener::Watch(_) => (
                "Marfa",
                "on this Mac",
                "Marfa then uses the folder by itself.",
            ),
            Opener::Command => ("this app", "on this Mac", "Then try again."),
        };
        let listed = match opener {
            Opener::Server(Program::Marfa) | Opener::Watch(Program::Marfa) => "marfa",
            _ => "the app that asked for access",
        };
        match self.access {
            Access::Asking => format!(
                "{} has not opened. macOS may be asking whether {name} can use it: {mac}, choose \
                 Allow in the question about access to {}. {then} If there is no question, check \
                 that the disk responds.",
                capitalized(folder),
                self.place.asked()
            ),
            Access::Refused => {
                let switched = match self.place.switch() {
                    Some(switch) => format!("Files & Folders, and turn on {switch} under {listed}"),
                    None => format!("Full Disk Access, and turn on {listed}"),
                };
                format!(
                    "macOS does not let {name} use {folder}. {}, open System Settings > Privacy \
                     & Security > {switched}. {then}",
                    capitalized(mac)
                )
            }
        }
    }
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

struct Listings {
    // The folder asked for, and the one listed for it.
    under_way: Vec<(PathBuf, PathBuf)>,
    returned: BTreeSet<PathBuf>,
}

static LISTINGS: Mutex<Listings> = Mutex::new(Listings {
    under_way: Vec::new(),
    returned: BTreeSet::new(),
});

fn listings() -> MutexGuard<'static, Listings> {
    LISTINGS.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Listing<'a>(&'a Path);

impl<'a> Listing<'a> {
    fn begin(folder: &Path, listed: &'a Path) -> Listing<'a> {
        let mut listings = listings();
        if !listings.returned.contains(listed) {
            listings
                .under_way
                .push((folder.to_path_buf(), listed.to_path_buf()));
        }
        Listing(listed)
    }
}

impl Drop for Listing<'_> {
    fn drop(&mut self) {
        let mut listings = listings();
        listings.under_way.retain(|(_, listed)| listed != self.0);
        listings.returned.insert(self.0.to_path_buf());
    }
}

/// Whether this process waits for the first listing it asked of `folder`. macOS answers for the
/// whole process, so a listing after one that returned waits only for the disk.
pub fn first_listing_waits(folder: &Path) -> bool {
    listings().under_way.iter().any(|(at, _)| at == folder)
}

/// Whether macOS refuses `folder`. It waits for as long as macOS is asking, so call it only where
/// an open may wait.
pub fn refused(folder: &Path) -> Option<Withheld> {
    if !judged() {
        return None;
    }
    let listed = standing(folder)?;
    let listing = Listing::begin(folder, &listed);
    let answer = opened(&listed);
    drop(listing);
    let error = answer.err()?;
    (error.raw_os_error() == Some(EPERM)).then(|| Withheld {
        access: Access::Refused,
        place: place_of(folder),
    })
}

/// Whether macOS may be asking about `folder`: this process waits for its first listing of it, in
/// a place macOS asks about. Where `stat` does not answer either, the disk does not respond.
pub fn asking(folder: &Path) -> Option<Withheld> {
    if !judged() || !first_listing_waits(folder) {
        return None;
    }
    let place = placed(folder)?;
    (place != Place::Elsewhere).then_some(Withheld {
        access: Access::Asking,
        place,
    })
}

/// Whether macOS asks before a program may use `folder`.
pub fn asks_about(folder: &Path) -> bool {
    judged() && placed(folder).is_some_and(|place| place != Place::Elsewhere)
}

fn looked_at(folder: &Path, wait: Duration) -> Option<Option<Withheld>> {
    let looked = folder.to_path_buf();
    answered("open", folder, wait, move || refused(&looked))
}

/// Whether macOS refuses `folder` now, for one already in use. An open there has `wait` to answer.
pub fn refused_within(folder: &Path, wait: Duration) -> Option<Withheld> {
    if !judged() {
        return None;
    }
    looked_at(folder, wait).flatten()
}

/// Whether macOS refuses `folder` now or may be asking about it. An open there has `wait` to
/// answer.
pub fn withheld(folder: &Path, wait: Duration) -> Option<Withheld> {
    if !judged() {
        return None;
    }
    looked_at(folder, wait).unwrap_or_else(|| asking(folder))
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

/// Stands in for macOS's answers where a test names a file. Each line of it is `asking <folder>`,
/// `refused <folder>` or `allowed <folder>`, for that folder and everything in it, which is then
/// where macOS asks. It is read at every open.
#[cfg(any(debug_assertions, feature = "test-hooks"))]
pub mod stated {
    use super::Duration;
    use super::{EPERM, Path, PathBuf, Place, io};
    use std::sync::OnceLock;

    static ANSWERS: OnceLock<PathBuf> = OnceLock::new();

    pub fn set(answers: &Path) {
        let _ = ANSWERS.set(answers.to_path_buf());
    }

    pub(super) fn named() -> bool {
        ANSWERS.get().is_some()
    }

    #[derive(Clone, Copy)]
    enum Answer {
        Asking,
        Refused,
        Allowed,
    }

    fn answer(folder: &Path) -> Option<Answer> {
        let folder = super::standing(folder)?.canonicalize().ok()?;
        let said = std::fs::read_to_string(ANSWERS.get()?).unwrap_or_default();
        said.lines().find_map(|line| {
            let (answer, named) = line.split_once(' ')?;
            let named = Path::new(named);
            let named = named.canonicalize().unwrap_or_else(|_| named.into());
            let answer = match answer {
                "asking" => Answer::Asking,
                "refused" => Answer::Refused,
                "allowed" => Answer::Allowed,
                _ => return None,
            };
            folder.starts_with(named).then_some(answer)
        })
    }

    pub(super) fn opened(folder: &Path) -> io::Result<()> {
        loop {
            match answer(folder) {
                Some(Answer::Asking) => std::thread::sleep(Duration::from_millis(20)),
                Some(Answer::Refused) => return Err(io::Error::from_raw_os_error(EPERM)),
                Some(Answer::Allowed) | None => return Ok(()),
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
    fn only_a_first_listing_that_waits_is_said_to_be_one_macos_asks_about() {
        let dir = tempfile::tempdir().unwrap();
        let (held, plain) = (dir.path().join("held"), dir.path().join("plain"));
        for folder in [&held, &plain] {
            std::fs::create_dir(folder).unwrap();
        }
        let answers = dir.path().join("answers");
        std::fs::write(&answers, format!("asking {}\n", held.display())).unwrap();
        stated::set(&answers);

        let short = Duration::from_millis(200);
        assert_eq!(asking(&held), None, "nothing has listed it");
        for _ in 0..3 {
            let found = withheld(&held, short).unwrap();
            assert_eq!(found.access.code(), ASKING);
        }
        assert_eq!(looks().len(), 1, "one look waits on the folder");
        assert_eq!(refused_within(&held, short), None);
        assert_eq!(withheld(&plain, short), None);

        std::fs::write(&answers, format!("allowed {}\n", held.display())).unwrap();
        // The look that waited ends, and the next one lists the folder.
        assert_eq!(withheld(&held, short * 50), None);
        assert_eq!(looks().len(), 0);
        assert!(asks_about(&held) && !asks_about(&plain));

        // The first listing returned, so this wait is the disk's.
        std::fs::write(&answers, format!("asking {}\n", held.display())).unwrap();
        assert_eq!(withheld(&held, short), None);

        std::fs::write(&answers, format!("refused {}\n", held.display())).unwrap();
        let refusal = refused(&held).unwrap();
        assert_eq!(refusal.access.code(), REFUSED);
        assert_eq!(refused(&held.join("not made yet")), Some(refusal.clone()));
        assert_eq!(refused_within(&held, short), Some(refusal));
        assert_eq!(refused(&plain), None);
    }

    #[test]
    fn what_is_said_names_the_folder_the_mac_and_the_switch() {
        let refusal = |place| Withheld {
            access: Access::Refused,
            place,
        };
        let asking = |place| Withheld {
            access: Access::Asking,
            place,
        };
        let (backups, notes) = (
            "the backup folder /Volumes/Disk/M",
            "the folder /Users/me/Documents/M",
        );
        for (said, expected) in [
            (
                asking(Place::RemovableVolume).said(backups, Opener::Server(Program::Marfa)),
                "The backup folder /Volumes/Disk/M has not opened. macOS may be asking whether \
                 Marfa can use it: on the Mac that runs Marfa, choose Allow in the question about \
                 access to files on a removable volume. Marfa then uses the folder by itself. If \
                 there is no question, check that the disk responds.",
            ),
            (
                refusal(Place::RemovableVolume).said(backups, Opener::Server(Program::Marfa)),
                "macOS does not let Marfa use the backup folder /Volumes/Disk/M. On the Mac that \
                 runs Marfa, open System Settings > Privacy & Security > Files & Folders, and \
                 turn on Removable Volumes under marfa. Marfa then uses the folder by itself.",
            ),
            (
                asking(Place::Documents).said(notes, Opener::Watch(Program::App)),
                "The folder /Users/me/Documents/M has not opened. macOS may be asking whether \
                 Marfa can use it: on this Mac, choose Allow in the question about access to \
                 files in your Documents folder. Marfa then uses the folder by itself. If there \
                 is no question, check that the disk responds.",
            ),
            (
                refusal(Place::Documents).said(notes, Opener::Watch(Program::App)),
                "macOS does not let Marfa use the folder /Users/me/Documents/M. On this Mac, open \
                 System Settings > Privacy & Security > Files & Folders, and turn on Documents \
                 under the app that asked for access. Marfa then uses the folder by itself.",
            ),
            (
                refusal(Place::CloudStorage).said(notes, Opener::Watch(Program::Marfa)),
                "macOS does not let Marfa use the folder /Users/me/Documents/M. On this Mac, open \
                 System Settings > Privacy & Security > Files & Folders, and turn on the switch \
                 for the cloud service, such as Dropbox, under marfa. Marfa then uses the folder \
                 by itself.",
            ),
            (
                refusal(Place::Elsewhere).said(notes, Opener::Command),
                "macOS does not let this app use the folder /Users/me/Documents/M. On this Mac, \
                 open System Settings > Privacy & Security > Full Disk Access, and turn on the \
                 app that asked for access. Then try again.",
            ),
        ] {
            assert_eq!(said, expected);
        }
    }

    #[test]
    fn only_a_job_the_launcher_starts_is_listed_as_marfa() {
        for (job, program) in [
            ("so.marfa.folder-watch", Program::Marfa),
            ("so.marfa.server.marfa", Program::Marfa),
            ("so.marfa.connector-host", Program::App),
            ("application.so.marfa.server.app.1.2", Program::App),
            ("0", Program::App),
        ] {
            assert_eq!(Program::of_job(job), program, "{job}");
        }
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
