use std::path::Path;
use std::time::Duration;

use marfa_rules::folder_access::{self, Access, Opener, Program, Withheld};

use super::Unwatched;
use super::bounded;
use crate::error::CoreError;

/// The codes of a listed folder that is not watched because macOS keeps it from the watch: it may
/// be asking the person whether to allow access, or it refuses.
pub const MACOS_ASKING: &str = folder_access::ASKING;
pub const MACOS_REFUSED: &str = folder_access::REFUSED;

// Long enough for a person to answer the question a command of theirs raised.
const COMMAND_WAIT: Duration = Duration::from_secs(30);

fn command_wait() -> Duration {
    crate::fault::named("macos-access-wait")
        .and_then(|ms| ms.parse().ok())
        .map_or(COMMAND_WAIT, Duration::from_millis)
}

fn take_stated() {
    #[cfg(debug_assertions)]
    if let Some(answers) = crate::fault::named("macos-access") {
        folder_access::stated::set(Path::new(&answers));
    }
}

fn withheld(dir: &Path, wait: Duration) -> Option<Withheld> {
    take_stated();
    folder_access::withheld(dir, wait)
}

fn said(withheld: &Withheld, dir: &Path, opener: Opener) -> String {
    withheld.said(&format!("the folder {}", dir.display()), opener)
}

// Comes before the first open of `dir`, which waits for as long as macOS is asking about it.
pub(super) fn allowed(dir: &Path) -> Result<(), CoreError> {
    match withheld(dir, command_wait()) {
        Some(withheld) => Err(CoreError::Io(said(&withheld, dir, Opener::Command))),
        None => Ok(()),
    }
}

pub(super) fn unwatched(dir: &Path) -> Option<Unwatched> {
    let withheld = withheld(dir, bounded::WAIT)?;
    Some(Unwatched {
        code: withheld.access.code().into(),
        message: said(&withheld, dir, Opener::Watch(Program::running())),
    })
}

/// What a watch record's `reason` for `dir` says to the person, where the reason is
/// [`MACOS_ASKING`] or [`MACOS_REFUSED`]. `lists_marfa` is the entry's `macos_lists_marfa`.
pub fn access_said(reason: &str, dir: &Path, lists_marfa: bool) -> Option<String> {
    take_stated();
    let withheld = folder_access::recorded(reason, dir)?;
    let program = if lists_marfa {
        Program::Marfa
    } else {
        Program::App
    };
    Some(said(&withheld, dir, Opener::Watch(program)))
}

/// Whether `dir` is where macOS asks before a program may use it, such as on a removable volume.
pub fn macos_asks_about(dir: &Path) -> bool {
    take_stated();
    folder_access::asks_about(dir)
}

/// The heading for a folder whose reason is one of those two codes.
pub fn access_title(reason: &str) -> Option<&'static str> {
    Some(match Access::of_code(reason)? {
        Access::Asking => "macOS may be asking about access to a folder",
        Access::Refused => "macOS does not let Marfa use a folder",
    })
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::folder::{Folder, MISSING, WatchEnd, WatchEvent, WatchRecord};

    fn made() -> (tempfile::TempDir, std::path::PathBuf) {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let dir = temp.path().join("notes");
        let state = dir.join(crate::folder::STATE_DIR);
        std::fs::create_dir_all(&state).unwrap();
        let core = crate::Core::open(state.join("core.sqlite"), None).unwrap();
        crate::folder::settings_file::bind(&core, "01a00000-0000-7000-8000-000000000001").unwrap();
        drop(core);
        (temp, dir)
    }

    fn answer(answers: &Path, said: &str, dir: &Path) {
        std::fs::write(answers, format!("{said} {}\n", dir.display())).unwrap();
        folder_access::stated::set(answers);
    }

    #[test]
    fn a_folder_macos_holds_or_refuses_is_said_to_be_so_and_not_to_be_no_folder() {
        let temp = tempfile::tempdir().unwrap();
        let answers = temp.path().join("answers");
        let plain = temp.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        answer(&answers, "allowed", &plain);
        // SAFETY: nextest gives this test a process of its own.
        unsafe { std::env::set_var("MARFA_TEST_FAULT", "macos-access-wait=300") };

        // The witness: with no answer from macOS, it is no folder.
        let said = Folder::status_of(&plain).unwrap_err().to_string();
        assert!(said.contains("is not a folder"), "{said}");
        assert!(unwatched(&plain).is_none());

        for (state, code, words) in [
            ("asking", MACOS_ASKING, "macOS may be asking whether"),
            ("refused", MACOS_REFUSED, "macOS does not let"),
        ] {
            let dir = temp.path().join(state);
            std::fs::create_dir(&dir).unwrap();
            answer(&answers, state, &dir);
            let said = Folder::status_of(&dir).unwrap_err().to_string();
            assert!(said.contains(words), "{said}");
            assert!(said.contains(&dir.display().to_string()), "{said}");
            assert_eq!(unwatched(&dir).unwrap().code, code);
            assert!(access_said(code, &dir, true).unwrap().contains(words));
            assert_eq!(access_said("unauthorized", &dir, true), None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_open_folder_macos_comes_to_refuse_says_so_and_not_to_restore_it() {
        let (temp, dir) = made();
        let answers = temp.path().join("answers");
        answer(&answers, "allowed", &dir);
        let folder = Folder::open(&dir, None).unwrap();
        assert_eq!(folder.root_gone(), None);

        let _locked = crate::test_folders::locked(&dir, 0o000);
        // The witness: a folder that cannot be read for another reason is said to be so.
        let plain = folder.root_gone().unwrap();
        assert!(plain.contains("cannot be checked"), "{plain}");

        answer(&answers, "refused", &dir);
        let said = folder.root_gone().unwrap();
        assert!(said.contains("macOS does not let"), "{said}");
    }

    #[cfg(unix)]
    #[test]
    fn the_watch_of_one_folder_records_one_macos_refuses_as_refused_and_not_as_missing() {
        let kept = tempfile::NamedTempFile::new().unwrap();
        let answers = kept.path();
        // The first is the witness: a folder that macOS does not refuse.
        for (said, reason) in [("allowed", MISSING), ("refused", MACOS_REFUSED)] {
            let (temp, dir) = made();
            answer(answers, "allowed", &dir);
            // A server that does not answer, since a watch with none ends.
            let away = crate::Server {
                url: "http://127.0.0.1:1".into(),
                key: "fixture".into(),
            };
            let folder = Folder::open(&dir, Some(away)).unwrap();
            let record = WatchRecord::at(temp.path().join("record"), 1, Duration::from_secs(5));
            let mut locked = None;
            let watched = record.watch_folder(&folder, &AtomicBool::new(false), |event| {
                if matches!(event, WatchEvent::Watching { .. }) {
                    answer(answers, said, &dir);
                    locked = Some(crate::test_folders::locked(&dir, 0o000));
                }
                Ok::<(), ()>(())
            });
            assert!(matches!(watched, Ok(WatchEnd::Gone)), "{watched:?}");
            let state = record.state_of(folder.root());
            assert_eq!(state, Some((false, Some(reason.into()))));
        }
    }

    #[test]
    fn a_listed_folder_macos_refuses_stays_listed_when_it_is_removed() {
        let (temp, dir) = made();
        drop(Folder::open(&dir, None).unwrap());
        let answers = temp.path().join("answers");
        answer(&answers, "refused", &dir);

        let said = Folder::remove_at(&dir).unwrap_err().to_string();
        assert!(said.contains("macOS does not let"), "{said}");
        assert!(
            dir.join(crate::folder::STATE_DIR)
                .join("core.sqlite")
                .exists()
        );

        // The witness: once macOS allows it, the same removal takes the folder away.
        answer(&answers, "allowed", &dir);
        assert!(matches!(
            Folder::remove_at(&dir).unwrap(),
            crate::folder::Removal::Deleted { .. }
        ));
    }
}
