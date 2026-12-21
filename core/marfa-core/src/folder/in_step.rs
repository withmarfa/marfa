use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::away::{self, Away, admitted_at};
use super::every::{RETRY_MISSING_MOST, RETRY_UNOPENED};
use super::paused::{PAUSE_LOOK, resumed};
use super::registry::Registry;
use super::taking_back::{TakeBack, Timing, taking_back};
use super::watch::{WatchEnd, WatchError, WatchEvent};
use super::{Folder, WatchRecord};
use crate::Result;
use crate::error::CoreError;
use crate::priority::lowered;

/// What a watch kept in step tells its caller, each when it happens.
pub enum StepEvent<'a> {
    /// What the watch itself tells, with the folder it holds. The first [`WatchEvent::Watching`] after the folder was let go is not told: [`StepEvent::TakenBack`] or [`StepEvent::WatchedAgain`] stands in for it.
    Watch {
        folder: &'a Folder,
        event: WatchEvent,
    },
    /// A command or another call asked for the folder, and the watch let it go. Told once until the folder is watched again.
    HandedOver,
    /// The directory's sync is paused, and the watch let the folder go and waits, holding nothing, until it resumes. Told for each pause.
    Paused,
    /// Another process, with no command or call asking for it, keeps the folder past the time a caller waits. Told once; the watch takes the folder back once that process lets it go.
    HeldElsewhere,
    /// The folder is watched again after the command or call it was let go to ended.
    TakenBack,
    /// The folder is watched again after a pause ended, after another process that held it let it go, or after its directory came back.
    WatchedAgain,
    /// The command the folder was let go to removed the folder, so the watch ends.
    Removed,
    /// The folder was taken off the registry while the watch had let it go, so the watch ends.
    Unlisted,
}

#[derive(Clone, Copy)]
struct Pace {
    taking: Timing,
    look: Duration,
    reread: Duration,
    away: (Duration, Duration),
}

impl Folder {
    /// Keeps the folder watched until `stop` is raised, letting it go to each command or call that asks for it and taking it back once that ends, and tells each step through `tell`. A directory paused before this is called is refused, as by [`Folder::watch`]; one paused while it runs is waited for. `reopen` opens the folder at the path it is given, without asking for it. With a `record`, the watch is kept in it as [`WatchRecord::watch_folder`] does. Ends with `Ok` on a stop, and after [`StepEvent::Removed`] or [`StepEvent::Unlisted`].
    pub fn watch_in_step<E>(
        self,
        stop: &AtomicBool,
        record: Option<&WatchRecord>,
        reopen: impl FnMut(&Path) -> Result<Folder>,
        tell: impl FnMut(StepEvent<'_>) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), WatchError<E>> {
        let _lowered = lowered();
        stepping(
            self,
            stop,
            Pace {
                taking: Timing::HANDED,
                look: PAUSE_LOOK,
                reread: REREAD,
                away: (RETRY_UNOPENED, RETRY_MISSING_MOST),
            },
            Folder::listed_at,
            |folder, tell| match record {
                Some(record) => record.watch_folder(folder, stop, tell),
                None => folder.watch_handing_over(stop, tell),
            },
            reopen,
            tell,
        )
    }
}

fn stepping<E>(
    mut folder: Folder,
    stop: &AtomicBool,
    pace: Pace,
    listed_at: impl Fn(&Path) -> Option<bool>,
    mut watch: impl FnMut(
        &Folder,
        &mut dyn FnMut(WatchEvent) -> std::result::Result<(), E>,
    ) -> std::result::Result<WatchEnd, WatchError<E>>,
    mut reopen: impl FnMut(&Path) -> Result<Folder>,
    mut tell: impl FnMut(StepEvent<'_>) -> std::result::Result<(), E>,
) -> std::result::Result<(), WatchError<E>> {
    let mut back: Option<StepEvent<'static>> = None;
    let mut let_go = false;
    let mut begun = false;
    loop {
        // A directory paused before the watch began is refused; one paused under it is waited for.
        let paused = begun && folder.is_paused()?;
        let end = if paused {
            WatchEnd::HandedOver
        } else {
            watch(&folder, &mut |event| {
                if matches!(event, WatchEvent::Watching { .. })
                    && let Some(again) = back.take()
                {
                    let_go = false;
                    return tell(again);
                }
                tell(StepEvent::Watch {
                    folder: &folder,
                    event,
                })
            })?
        };
        if end == WatchEnd::Stopped {
            return Ok(());
        }
        begun = true;
        // The path it was opened by, which reaches it however it was named.
        let root = folder.root().to_path_buf();
        let listed = listed_at(&root);
        if end == WatchEnd::Gone {
            let away = Away::of(&folder);
            drop(folder);
            folder = match returning(&root, &away, listed, stop, pace, &listed_at, || {
                reopen(&root)
            }) {
                TakeBack::Folder { folder, .. } => {
                    back = Some(StepEvent::WatchedAgain);
                    *folder
                }
                TakeBack::Stopped => return Ok(()),
                TakeBack::Removed => return tell(StepEvent::Removed).map_err(WatchError::Told),
                TakeBack::Unlisted => return tell(StepEvent::Unlisted).map_err(WatchError::Told),
            };
            continue;
        }
        drop(folder);
        if paused {
            let_go = true;
            tell(StepEvent::Paused).map_err(WatchError::Told)?;
            if !resumed(&root, stop, pace.look) {
                return Ok(());
            }
        } else if !let_go {
            let_go = true;
            tell(StepEvent::HandedOver).map_err(WatchError::Told)?;
        }
        let taken = taking_back(
            &root,
            listed,
            stop,
            pace.taking,
            &listed_at,
            || reopen(&root),
            || tell(StepEvent::HeldElsewhere),
        )?;
        folder = match taken {
            TakeBack::Folder { folder, held } => {
                back = Some(if paused || held {
                    StepEvent::WatchedAgain
                } else {
                    StepEvent::TakenBack
                });
                *folder
            }
            TakeBack::Stopped => return Ok(()),
            TakeBack::Removed => return tell(StepEvent::Removed).map_err(WatchError::Told),
            TakeBack::Unlisted => return tell(StepEvent::Unlisted).map_err(WatchError::Told),
        };
    }
}

const REREAD: Duration = Duration::from_secs(2);

fn returning(
    root: &Path,
    away: &Away,
    listed_before: Option<bool>,
    stop: &AtomicBool,
    pace: Pace,
    listed: &impl Fn(&Path) -> Option<bool>,
    mut reopen: impl FnMut() -> Result<Folder>,
) -> TakeBack {
    let (mut wait, most) = pace.away;
    let mut due = crate::clock::now() + wait;
    let mut admitted = admitted_at(root);
    loop {
        crate::clock::wait(stop, pace.reread, pace.reread);
        if stop.load(Ordering::SeqCst) {
            return TakeBack::Stopped;
        }
        if listed_before == Some(true) && listed(root) == Some(false) {
            return TakeBack::Unlisted;
        }
        let now = admitted_at(root);
        let added = now != admitted;
        admitted = now;
        if !added && crate::clock::now() < due {
            continue;
        }
        wait = match away.back(root, Registry::located().as_ref()) {
            None => (wait * 2).min(most),
            Some(back) => match away::expecting(back, &mut reopen) {
                Some(Ok(folder)) => {
                    return TakeBack::Folder {
                        folder: Box::new(folder),
                        held: false,
                    };
                }
                None => (wait * 2).min(most),
                Some(Err(CoreError::ReadingHandle)) => pace.taking.retry,
                Some(Err(_)) => pace.away.0,
            },
        };
        due = crate::clock::now() + wait;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Instant;

    use super::*;
    use crate::directory::Directory;
    use crate::directory_vfs::DirectoryVfs;
    use crate::error::CoreError;
    use crate::folder::{STATE_DIR, handover};
    use crate::lock::{Handle, WriterLock};

    const PACE: Pace = Pace {
        taking: Timing {
            retry: Duration::from_millis(20),
            held: Duration::from_millis(200),
        },
        look: Duration::from_millis(20),
        reread: Duration::from_millis(20),
        away: (Duration::from_millis(40), Duration::from_millis(160)),
    };

    type Told = mpsc::Receiver<&'static str>;
    type Said = std::result::Result<(), ()>;
    type Watched = std::result::Result<WatchEnd, WatchError<()>>;

    fn bound_folder() -> (tempfile::TempDir, std::path::PathBuf) {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let dir = temp.path().join("notes");
        std::fs::create_dir_all(dir.join(STATE_DIR)).unwrap();
        let core = crate::Core::open(dir.join(STATE_DIR).join("core.sqlite"), None).unwrap();
        crate::folder::settings_file::bind(&core, "01a00000-0000-7000-8000-000000000001").unwrap();
        drop(core);
        (temp, dir)
    }

    fn asking(dir: &Path) -> WriterLock {
        let state = Directory::open(&dir.join(STATE_DIR)).unwrap();
        let vfs = DirectoryVfs::new(state.file()).unwrap();
        let request = WriterLock::claim_named(&vfs, handover::REQUEST_LOCK, true).unwrap();
        assert_eq!(request.handle(), Handle::Writer);
        request
    }

    fn named(event: &StepEvent<'_>) -> &'static str {
        match event {
            StepEvent::Watch {
                event: WatchEvent::Watching { .. },
                ..
            } => "Watching",
            StepEvent::Watch { .. } => "Watch",
            StepEvent::HandedOver => "HandedOver",
            StepEvent::Paused => "Paused",
            StepEvent::HeldElsewhere => "HeldElsewhere",
            StepEvent::TakenBack => "TakenBack",
            StepEvent::WatchedAgain => "WatchedAgain",
            StepEvent::Removed => "Removed",
            StepEvent::Unlisted => "Unlisted",
        }
    }

    fn told_by(
        sender: mpsc::Sender<&'static str>,
    ) -> impl FnMut(StepEvent) -> std::result::Result<(), ()> {
        move |event| {
            let _ = sender.send(named(&event));
            Ok(())
        }
    }

    fn until(told: &Told, wanted: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match told.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(event) if event == wanted => return,
                Ok(_) => {}
                Err(_) => panic!("the watch never told {wanted}"),
            }
        }
    }

    // Tells `Watching` unless a command already asks, then holds the folder until a command asks or the stop is raised, as the real watch does.
    fn holding(
        stop: &AtomicBool,
    ) -> impl FnMut(&Folder, &mut dyn FnMut(WatchEvent) -> Said) -> Watched {
        move |folder, tell| {
            let root = folder.root().to_path_buf();
            if !Folder::asked_at(&root) {
                tell(WatchEvent::Watching {
                    dir: root.clone(),
                    storage: None,
                })
                .map_err(WatchError::Told)?;
            }
            loop {
                if stop.load(Ordering::SeqCst) {
                    return Ok(WatchEnd::Stopped);
                }
                if Folder::asked_at(&root) {
                    return Ok(WatchEnd::HandedOver);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn reopening(root: &Path) -> Result<Folder> {
        Folder::open(root, None)
    }

    fn all_listed(_: &Path) -> Option<bool> {
        Some(true)
    }

    #[test]
    fn a_pause_a_handover_and_a_take_back_after_another_process_held_the_folder_are_each_told() {
        let (_temp, dir) = bound_folder();
        let folder = Folder::open(&dir, None).unwrap();
        let stop = AtomicBool::new(false);
        let (sender, told) = mpsc::channel();
        std::thread::scope(|scope| {
            let watching = scope.spawn(|| {
                stepping(
                    folder,
                    &stop,
                    PACE,
                    all_listed,
                    holding(&stop),
                    reopening,
                    told_by(sender),
                )
            });
            until(&told, "Watching");

            // A command pauses the directory.
            let request = asking(&dir);
            until(&told, "HandedOver");
            let command = Folder::open(&dir, None).unwrap();
            assert!(command.pause_sync().unwrap());
            drop(command);
            drop(request);
            until(&told, "Paused");
            std::thread::sleep(5 * PACE.look);
            assert!(!watching.is_finished());

            // Resumed, the folder is watched again, not taken back.
            assert!(Folder::open(&dir, None).unwrap().resume_sync().unwrap());
            until(&told, "WatchedAgain");

            // Another process keeps the folder once a command has let it go.
            let request = asking(&dir);
            until(&told, "HandedOver");
            let keeper = Folder::open(&dir, None).unwrap();
            drop(request);
            until(&told, "HeldElsewhere");
            std::thread::sleep(2 * PACE.taking.held);
            drop(keeper);
            until(&told, "WatchedAgain");

            stop.store(true, Ordering::SeqCst);
            assert!(watching.join().unwrap().is_ok());
        });
    }

    #[test]
    fn a_pause_that_ends_while_the_folder_is_handed_over_is_taken_back_without_a_pause_told() {
        let (_temp, dir) = bound_folder();
        let folder = Folder::open(&dir, None).unwrap();
        let stop = AtomicBool::new(false);
        let (sender, told) = mpsc::channel();
        std::thread::scope(|scope| {
            let watching = scope.spawn(|| {
                stepping(
                    folder,
                    &stop,
                    PACE,
                    all_listed,
                    holding(&stop),
                    reopening,
                    told_by(sender),
                )
            });
            until(&told, "Watching");
            let request = asking(&dir);
            until(&told, "HandedOver");
            let command = Folder::open(&dir, None).unwrap();
            assert!(command.pause_sync().unwrap());
            assert!(command.resume_sync().unwrap());
            drop(command);
            drop(request);
            // `Paused` is not among what is told before the take-back.
            let mut seen = Vec::new();
            while seen.last() != Some(&"TakenBack") {
                seen.push(
                    told.recv_timeout(Duration::from_secs(20))
                        .expect("the watch never took the folder back"),
                );
            }
            assert_eq!(seen, ["TakenBack"]);
            stop.store(true, Ordering::SeqCst);
            assert!(watching.join().unwrap().is_ok());
        });
    }

    #[test]
    fn a_handover_is_told_once_until_the_folder_is_watched_again() {
        let (_temp, dir) = bound_folder();
        let folder = Folder::open(&dir, None).unwrap();
        let stop = AtomicBool::new(false);
        let (sender, told) = mpsc::channel();
        let calls = AtomicUsize::new(0);
        // Calls 1 and 3 watch and are asked; 2 is asked before it begins and tells nothing; 4 watches.
        let watch =
            |folder: &Folder, tell: &mut dyn FnMut(WatchEvent) -> std::result::Result<(), ()>| {
                let call = calls.fetch_add(1, Ordering::SeqCst) + 1;
                if call != 2 {
                    tell(WatchEvent::Watching {
                        dir: folder.root().to_path_buf(),
                        storage: None,
                    })
                    .map_err(WatchError::Told)?;
                }
                if call == 4 {
                    stop.store(true, Ordering::SeqCst);
                    return Ok(WatchEnd::Stopped);
                }
                Ok(WatchEnd::HandedOver)
            };
        stepping(
            folder,
            &stop,
            PACE,
            all_listed,
            watch,
            reopening,
            told_by(sender),
        )
        .unwrap();
        assert_eq!(
            told.try_iter().collect::<Vec<_>>(),
            [
                "Watching",
                "HandedOver",
                "TakenBack",
                "HandedOver",
                "TakenBack"
            ]
        );
    }

    #[test]
    fn a_reopen_that_fails_for_good_ends_the_watch_with_the_failure_and_one_that_can_clear_is_tried_again()
     {
        let (_temp, dir) = bound_folder();
        let stop = AtomicBool::new(false);
        let handing = |_: &Folder, _: &mut dyn FnMut(WatchEvent) -> std::result::Result<(), ()>| {
            Ok(WatchEnd::HandedOver)
        };

        let (sender, told) = mpsc::channel();
        let ended = stepping(
            Folder::open(&dir, None).unwrap(),
            &stop,
            PACE,
            all_listed,
            handing,
            |_| Err(CoreError::Store("unreadable".into())),
            told_by(sender),
        );
        assert!(matches!(ended, Err(WatchError::Core(CoreError::Store(_)))));
        assert_eq!(told.try_iter().collect::<Vec<_>>(), ["HandedOver"]);

        // The witness: a failure that can clear is tried again, and the folder taken back.
        let tries = AtomicUsize::new(0);
        let (sender, told) = mpsc::channel();
        let again =
            |_: &Folder, tell: &mut dyn FnMut(WatchEvent) -> std::result::Result<(), ()>| {
                if tries.load(Ordering::SeqCst) == 0 {
                    return Ok(WatchEnd::HandedOver);
                }
                tell(WatchEvent::Watching {
                    dir: dir.clone(),
                    storage: None,
                })
                .map_err(WatchError::Told)?;
                stop.store(true, Ordering::SeqCst);
                Ok(WatchEnd::Stopped)
            };
        stepping(
            Folder::open(&dir, None).unwrap(),
            &stop,
            PACE,
            all_listed,
            again,
            |root| {
                if tries.fetch_add(1, Ordering::SeqCst) < 2 {
                    Err(CoreError::Network("away".into()))
                } else {
                    reopening(root)
                }
            },
            told_by(sender),
        )
        .unwrap();
        assert_eq!(
            told.try_iter().collect::<Vec<_>>(),
            ["HandedOver", "TakenBack"]
        );
        assert_eq!(tries.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn a_stop_ends_the_watch_while_the_folder_waits_out_a_pause_or_a_command() {
        let (_temp, dir) = bound_folder();
        let handing = |_: &Folder, _: &mut dyn FnMut(WatchEvent) -> std::result::Result<(), ()>| {
            Ok(WatchEnd::HandedOver)
        };

        // Away to a command that never ends.
        let request = asking(&dir);
        let stop = AtomicBool::new(false);
        let (sender, told) = mpsc::channel();
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| {
                stepping(
                    Folder::open(&dir, None).unwrap(),
                    &stop,
                    PACE,
                    all_listed,
                    handing,
                    reopening,
                    told_by(sender),
                )
            });
            until(&told, "HandedOver");
            std::thread::sleep(3 * PACE.taking.retry);
            assert!(!waiting.is_finished());
            stop.store(true, Ordering::SeqCst);
            assert!(waiting.join().unwrap().is_ok());
        });
        drop(request);

        // Away to a pause that never ends.
        assert!(Folder::open(&dir, None).unwrap().pause_sync().unwrap());
        let stop = AtomicBool::new(false);
        let (sender, told) = mpsc::channel();
        let calls = AtomicUsize::new(0);
        let handed_once =
            |_: &Folder, _: &mut dyn FnMut(WatchEvent) -> std::result::Result<(), ()>| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(WatchEnd::HandedOver)
            };
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| {
                stepping(
                    Folder::open(&dir, None).unwrap(),
                    &stop,
                    PACE,
                    all_listed,
                    handed_once,
                    reopening,
                    told_by(sender),
                )
            });
            until(&told, "HandedOver");
            until(&told, "Paused");
            std::thread::sleep(3 * PACE.look);
            assert!(!waiting.is_finished());
            stop.store(true, Ordering::SeqCst);
            assert!(waiting.join().unwrap().is_ok());
        });
    }

    #[test]
    fn a_folder_the_command_removed_or_took_off_the_registry_ends_the_watch_once_told() {
        let (_temp, dir) = bound_folder();
        let stop = AtomicBool::new(false);
        let handing = |_: &Folder, _: &mut dyn FnMut(WatchEvent) -> std::result::Result<(), ()>| {
            Ok(WatchEnd::HandedOver)
        };

        let calls = AtomicUsize::new(0);
        let (sender, told) = mpsc::channel();
        stepping(
            Folder::open(&dir, None).unwrap(),
            &stop,
            PACE,
            |_| Some(calls.fetch_add(1, Ordering::SeqCst) == 0),
            handing,
            reopening,
            told_by(sender),
        )
        .unwrap();
        assert_eq!(
            told.try_iter().collect::<Vec<_>>(),
            ["HandedOver", "Unlisted"]
        );

        let (sender, told) = mpsc::channel();
        let folder = Folder::open(&dir, None).unwrap();
        Directory::open(&dir)
            .unwrap()
            .child(Path::new(STATE_DIR), false)
            .unwrap()
            .clear()
            .unwrap();
        stepping(
            folder,
            &stop,
            PACE,
            all_listed,
            handing,
            reopening,
            told_by(sender),
        )
        .unwrap();
        assert_eq!(
            told.try_iter().collect::<Vec<_>>(),
            ["HandedOver", "Removed"]
        );
    }

    // Tells `Watching`, then ends as a watch whose pass found its directory gone; once reopened, holds the folder as `holding` does.
    fn gone_once(
        stop: &AtomicBool,
    ) -> impl FnMut(&Folder, &mut dyn FnMut(WatchEvent) -> Said) -> Watched {
        let mut first = true;
        let mut hold = holding(stop);
        move |folder, tell| {
            if !std::mem::replace(&mut first, false) {
                return hold(folder, tell);
            }
            tell(WatchEvent::Watching {
                dir: folder.root().to_path_buf(),
                storage: None,
            })
            .map_err(WatchError::Told)?;
            Ok(WatchEnd::Gone)
        }
    }

    #[test]
    fn a_directory_that_went_away_is_watched_again_once_it_is_back_and_a_copy_in_its_place_is_not()
    {
        let (temp, dir) = bound_folder();
        let away = temp.path().join("away");
        let folder = Folder::open(&dir, None).unwrap();
        let stop = AtomicBool::new(false);
        let reopened = AtomicUsize::new(0);
        let (sender, told) = mpsc::channel();
        std::fs::rename(&dir, &away).unwrap();
        std::thread::scope(|scope| {
            let watching = scope.spawn(|| {
                stepping(
                    folder,
                    &stop,
                    PACE,
                    all_listed,
                    gone_once(&stop),
                    |root| {
                        reopened.fetch_add(1, Ordering::SeqCst);
                        Folder::open(root, None)
                    },
                    told_by(sender),
                )
            });
            until(&told, "Watching");
            std::thread::sleep(10 * PACE.away.1);
            assert_eq!(
                reopened.load(Ordering::SeqCst),
                0,
                "nothing was at its path"
            );

            std::fs::create_dir_all(dir.join(STATE_DIR)).unwrap();
            let core = crate::Core::open(dir.join(STATE_DIR).join("core.sqlite"), None).unwrap();
            crate::folder::settings_file::bind(&core, "01a00000-0000-7000-8000-000000000001")
                .unwrap();
            drop(core);
            std::thread::sleep(10 * PACE.away.1);
            assert_eq!(
                reopened.load(Ordering::SeqCst),
                0,
                "a copy in its place was opened"
            );
            assert!(!watching.is_finished());

            std::fs::remove_dir_all(&dir).unwrap();
            std::fs::rename(&away, &dir).unwrap();
            until(&told, "WatchedAgain");
            assert_eq!(reopened.load(Ordering::SeqCst), 1);
            stop.store(true, Ordering::SeqCst);
            assert!(watching.join().unwrap().is_ok());
        });
    }

    #[test]
    fn a_directory_back_but_held_by_another_process_is_tried_again_without_waiting_longer() {
        let (_temp, dir) = bound_folder();
        let folder = Folder::open(&dir, None).unwrap();
        let stop = AtomicBool::new(false);
        let tried: std::sync::Mutex<Vec<Instant>> = std::sync::Mutex::new(Vec::new());
        let (sender, told) = mpsc::channel();
        let pace = Pace {
            away: (Duration::from_millis(40), Duration::from_secs(10)),
            ..PACE
        };
        std::thread::scope(|scope| {
            let watching = scope.spawn(|| {
                stepping(
                    folder,
                    &stop,
                    pace,
                    all_listed,
                    gone_once(&stop),
                    |root| {
                        let mut tried = tried.lock().unwrap();
                        tried.push(Instant::now());
                        if tried.len() <= 4 {
                            return Err(CoreError::ReadingHandle);
                        }
                        Folder::open(root, None)
                    },
                    told_by(sender),
                )
            });
            until(&told, "WatchedAgain");
            stop.store(true, Ordering::SeqCst);
            assert!(watching.join().unwrap().is_ok());
        });
        let tried = tried.into_inner().unwrap();
        assert_eq!(tried.len(), 5);
        let longest = tried
            .windows(2)
            .map(|pair| pair[1].duration_since(pair[0]))
            .max()
            .unwrap();
        assert!(
            longest < Duration::from_millis(300),
            "a held folder waited {longest:?} between tries"
        );
    }

    #[test]
    fn a_directory_swapped_in_as_it_is_opened_again_is_not_watched() {
        let (temp, dir) = bound_folder();
        let folder = Folder::open(&dir, None).unwrap();
        let aside = temp.path().join("aside");
        let swapped = AtomicBool::new(false);
        let stop = AtomicBool::new(false);
        let (sender, told) = mpsc::channel();
        std::thread::scope(|scope| {
            let watching = scope.spawn(|| {
                stepping(
                    folder,
                    &stop,
                    PACE,
                    all_listed,
                    gone_once(&stop),
                    |root| {
                        if !swapped.swap(true, Ordering::SeqCst) {
                            std::fs::rename(root, &aside).unwrap();
                            std::fs::create_dir_all(root.join(STATE_DIR)).unwrap();
                            let core =
                                crate::Core::open(root.join(STATE_DIR).join("core.sqlite"), None)
                                    .unwrap();
                            crate::folder::settings_file::bind(
                                &core,
                                "01a00000-0000-7000-8000-000000000001",
                            )
                            .unwrap();
                        }
                        Folder::open(root, None)
                    },
                    told_by(sender),
                )
            });
            until(&told, "Watching");
            while !swapped.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(10 * PACE.away.1);
            let watched_copy = told.try_iter().any(|event| event == "WatchedAgain");
            if !watched_copy {
                std::fs::remove_dir_all(&dir).unwrap();
                std::fs::rename(&aside, &dir).unwrap();
                until(&told, "WatchedAgain");
            }
            stop.store(true, Ordering::SeqCst);
            assert!(watching.join().unwrap().is_ok());
            assert!(!watched_copy, "the copy swapped in was watched");
        });
    }

    #[test]
    fn a_directory_that_went_away_and_was_taken_off_the_registry_ends_the_watch() {
        let (temp, dir) = bound_folder();
        let stop = AtomicBool::new(false);
        let calls = AtomicUsize::new(0);
        let (sender, told) = mpsc::channel();
        let folder = Folder::open(&dir, None).unwrap();
        std::fs::rename(&dir, temp.path().join("away")).unwrap();
        stepping(
            folder,
            &stop,
            PACE,
            |_| Some(calls.fetch_add(1, Ordering::SeqCst) < 3),
            gone_once(&stop),
            |_| panic!("a folder taken off the registry was opened again"),
            told_by(sender),
        )
        .unwrap();
        assert_eq!(
            told.try_iter().collect::<Vec<_>>(),
            ["Watching", "Unlisted"]
        );
    }

    #[test]
    fn a_failing_tell_ends_the_watch_with_it() {
        let (_temp, dir) = bound_folder();
        let stop = AtomicBool::new(false);
        let handing =
            |_: &Folder, _: &mut dyn FnMut(WatchEvent) -> std::result::Result<(), &'static str>| {
                Ok(WatchEnd::HandedOver)
            };
        let ended = stepping(
            Folder::open(&dir, None).unwrap(),
            &stop,
            PACE,
            all_listed,
            handing,
            reopening,
            |_| Err("the caller went away"),
        );
        assert!(matches!(
            ended,
            Err(WatchError::Told("the caller went away"))
        ));
    }
}
