//! A folder's sync and watch against a real server: `MARFA_TEST_URL` and
//! `MARFA_TEST_KEY` name it, `scripts/server-up.sh` provides both. Ignored
//! by default; run with `cargo nextest run -p marfa-core --run-ignored
//! only`.
//!
//! Every folder lists itself in a registry under a temporary directory,
//! never the machine's own.

use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use marfa_core::folder::{REGISTRY_ENV, Registry};
use marfa_core::{CoreError, Folder, Server, SyncReport, Synced, WatchError, WatchEvent};

fn temporary_folder() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
}

fn server() -> Server {
    let url = std::env::var("MARFA_TEST_URL").expect("MARFA_TEST_URL names the server");
    let key = std::env::var("MARFA_TEST_KEY").expect("MARFA_TEST_KEY holds a working key");
    Server { url, key }
}

struct Door {
    url: String,
    open: Arc<AtomicBool>,
    held: Arc<Mutex<Vec<TcpStream>>>,
}

impl Door {
    fn new() -> Door {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let target = server()
            .url
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .to_string();
        let open = Arc::new(AtomicBool::new(true));
        let held = Arc::new(Mutex::new(Vec::<TcpStream>::new()));
        let (still, streams) = (Arc::clone(&open), Arc::clone(&held));
        std::thread::spawn(move || {
            // Dropped once shut, so a connection is refused as by a server that is down.
            let listener = listener;
            while still.load(Ordering::SeqCst) {
                let Ok((client, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                client.set_nonblocking(false).unwrap();
                let upstream = TcpStream::connect(&target).unwrap();
                let mut held = streams.lock().unwrap();
                held.push(client.try_clone().unwrap());
                held.push(upstream.try_clone().unwrap());
                for (mut from, mut to) in [
                    (client.try_clone().unwrap(), upstream.try_clone().unwrap()),
                    (upstream, client),
                ] {
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut from, &mut to);
                        let _ = to.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        Door { url, open, held }
    }

    fn server(&self) -> Server {
        Server {
            url: self.url.clone(),
            key: server().key,
        }
    }

    fn shut(&self) {
        self.open.store(false, Ordering::SeqCst);
        for stream in self.held.lock().unwrap().drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
        // The accept loop polls every 10 ms.
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct Raise<'a>(&'a AtomicBool);

impl Drop for Raise<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn seed(args: &[&str]) -> String {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../scripts/seed.sh");
    let output = Command::new(script)
        .args(args)
        .output()
        .expect("seed.sh runs");
    assert!(
        output.status.success(),
        "seed.sh {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn nonce() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    format!("zq{}{}", now.as_secs(), now.subsec_micros())
}

static REGISTRY: Once = Once::new();
static REGISTRY_FOLDER: OnceLock<PathBuf> = OnceLock::new();

extern "C" fn remove_registry_folder() {
    if let Some(folder) = REGISTRY_FOLDER.get() {
        let _ = std::fs::remove_dir_all(folder);
    }
}

fn registry() -> Registry {
    REGISTRY.call_once(|| {
        let dir = REGISTRY_FOLDER.get_or_init(|| temporary_folder().keep());
        // SAFETY: the function takes no arguments and removes only the folder
        // made here.
        unsafe { libc::atexit(remove_registry_folder) };
        // SAFETY: under the `Once`, before any thread this file starts reads
        // the environment.
        unsafe { std::env::set_var(REGISTRY_ENV, dir.join("folders.json")) };
    });
    Registry::located().expect("the registry is named")
}

fn added(dir: &Path, through: Server) -> Folder {
    added_tagged(dir, through).0
}

fn added_tagged(dir: &Path, through: Server) -> (Folder, String) {
    registry();
    let tag = nonce();
    let settings = serde_json::json!({
        "query": { "types": ["core.note"], "filter": format!("tags contains \"{tag}\"") },
        "defaults": { "tags": [tag] },
    });
    let id = seed(&["folder", &nonce(), &settings.to_string()]);
    let folder = Folder::add(dir, &id, Some(through), None).unwrap();
    folder.confirm_first_sync().unwrap();
    (folder, tag)
}

fn ran(folder: &Folder) -> SyncReport {
    match folder.sync().unwrap() {
        Synced::Done(report) => *report,
        Synced::Waiting(plan) => panic!("the first sync waits for confirmation: {plan:?}"),
    }
}

fn note(dir: &Path, name: &str) {
    std::fs::write(
        dir.join(format!("{name}.md")),
        format!("---\ntitle: {name}\n---\nWritten by a test.\n"),
    )
    .unwrap();
}

// Not `scan.created`: a pass before the stream passes its checks takes a file and a later
// pass sends it (`folder-setup/restored-checked-before-send`).
fn sent_a_write(event: &WatchEvent) -> bool {
    matches!(event, WatchEvent::Passed(pass) if pass.drain.report.answered >= 1)
}

#[test]
#[ignore = "needs a running server"]
fn a_sync_sends_what_changed_and_writes_back_what_the_server_holds() {
    let dir = temporary_folder();
    let folder = added(dir.path(), server());
    note(dir.path(), "First");
    let synced = ran(&folder);
    assert!(synced.hydrated.is_some(), "a new folder hydrates first");
    assert_eq!(synced.scan.created, 1, "{:?}", synced.scan);
    assert!(synced.drain.report.answered >= 1, "{:?}", synced.drain);
    assert!(synced.catch_up.is_ok(), "{:?}", synced.catch_up);
    assert!(synced.pull.is_some());

    let again = ran(&folder);
    assert!(again.hydrated.is_none());
    assert_eq!(
        (again.scan.created, again.scan.updated, again.scan.unchanged),
        (0, 0, 1)
    );
    let status = Folder::status_of(dir.path()).unwrap();
    assert!(
        status.files.iter().all(|file| file.status == "in_step"),
        "{status:?}"
    );
}

#[test]
#[ignore = "needs a running server"]
fn one_sync_leaves_the_files_it_wrote_in_step_and_counts_their_placements() {
    let dir = temporary_folder();
    let (folder, tag) = added_tagged(dir.path(), server());
    for title in ["Alpha", "Beta", "Gamma"] {
        seed(&["note", title, "Made elsewhere.", &tag]);
    }
    let synced = ran(&folder);
    let pulled = synced.pull.as_ref().expect("the sync pulled");
    assert_eq!(pulled.written, 3, "{pulled:?}");
    assert_eq!(
        synced.drain.report.answered, 3,
        "the placements the pull queued were left for the next sync: {:?}",
        synced.drain
    );
    let status = Folder::status_of(dir.path()).unwrap();
    assert_eq!(status.files.len(), 3, "{status:?}");
    assert!(
        status.files.iter().all(|file| file.status == "in_step"),
        "{status:?}"
    );
    let again = ran(&folder);
    assert_eq!(again.drain.report.answered, 0, "{:?}", again.drain);
}

#[test]
#[ignore = "needs a running server"]
fn a_sync_with_the_server_out_of_reach_says_why_and_keeps_the_write() {
    let dir = temporary_folder();
    let door = Door::new();
    let folder = added(dir.path(), door.server());
    ran(&folder);
    door.shut();
    note(dir.path(), "Offline");
    let synced = ran(&folder);
    assert!(
        matches!(&synced.catch_up, Err(error) if error.is_environmental()),
        "{:?}",
        synced.catch_up
    );
    assert!(
        synced.drain.report.unavailable.is_some(),
        "{:?}",
        synced.drain
    );
    assert_eq!(synced.scan.created, 1);
    let status = Folder::status_of(dir.path()).unwrap();
    assert!(
        status
            .files
            .iter()
            .any(|file| file.path == "Offline.md" && file.status == "waiting"),
        "{status:?}"
    );
}

#[test]
#[ignore = "needs a running server"]
fn a_folder_with_writes_waiting_is_not_removed_and_one_sent_is() {
    let dir = temporary_folder();
    let folder = added(dir.path(), server());
    ran(&folder);
    note(dir.path(), "Waiting");
    folder.scan().unwrap();
    drop(folder);
    let refused = Folder::remove_at(dir.path());
    assert!(
        matches!(&refused, Err(CoreError::Invalid(why)) if why.contains("not yet sent")),
        "{refused:?}"
    );
    assert!(dir.path().join(".marfa").exists());

    Folder::open(dir.path(), Some(server()))
        .unwrap()
        .sync()
        .unwrap();
    Folder::remove_at(dir.path()).unwrap();
    assert!(!dir.path().join(".marfa/core.sqlite").exists());
    assert!(dir.path().join("Waiting.md").exists(), "its files stay");
    let listed = registry().folders().unwrap();
    assert!(!listed.iter().any(|entry| entry.dir.ends_with(dir.path())));
}

#[test]
#[ignore = "needs a running server"]
fn a_folder_whose_directory_is_gone_is_taken_off_the_registry() {
    let parent = temporary_folder();
    let dir = parent.path().join("gone");
    drop(added(&dir, server()));
    let resolved = std::fs::canonicalize(&dir).unwrap();
    // The witness: the registry lists it before the directory goes.
    assert!(
        registry()
            .folders()
            .unwrap()
            .iter()
            .any(|entry| entry.dir == resolved)
    );
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(matches!(
        Folder::status_of(&dir),
        Err(CoreError::Invalid(why)) if why.contains("is not a folder")
    ));
    Folder::remove_at(&dir).unwrap();
    assert!(
        !registry()
            .folders()
            .unwrap()
            .iter()
            .any(|entry| entry.dir == resolved)
    );
}

#[test]
#[ignore = "needs a running server"]
fn a_watch_holds_its_folder_until_its_stop_and_then_lets_it_go() {
    let dir = temporary_folder();
    let folder = added(dir.path(), server());
    let stop = AtomicBool::new(false);
    let (told, events) = mpsc::channel::<WatchEvent>();
    let watched = std::thread::scope(|scope| {
        let raise = Raise(&stop);
        let watch = scope.spawn(|| {
            folder.watch(&stop, |event| {
                let _ = told.send(event);
                Ok::<(), ()>(())
            })
        });
        let deadline = Instant::now() + Duration::from_secs(60);
        let wait_for = |what: &str, found: &dyn Fn(&WatchEvent) -> bool| loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match events.recv_timeout(left) {
                Ok(event) if found(&event) => return event,
                Ok(_) => {}
                Err(_) => panic!("the watch never told {what}"),
            }
        };
        wait_for("that it watches", &|event| {
            matches!(event, WatchEvent::Watching { .. })
        });
        assert!(
            matches!(
                Folder::open(dir.path(), None),
                Err(CoreError::ReadingHandle)
            ),
            "a second opener was handed the folder the watch holds"
        );
        note(dir.path(), "Watched");
        wait_for("a pass that sent the new file", &sent_a_write);
        let status = Folder::status_of(dir.path());
        assert!(
            status.is_ok(),
            "status did not answer beside a watch: {status:?}"
        );
        drop(raise);
        let stopped = Instant::now();
        let watched = watch.join().unwrap();
        assert!(
            stopped.elapsed() < Duration::from_secs(10),
            "the watch took {:?} to end after its stop",
            stopped.elapsed()
        );
        watched
    });
    assert!(watched.is_ok(), "{watched:?}");
    drop(folder);
    Folder::open(dir.path(), None).expect("the watch let the folder go");
}

#[test]
#[ignore = "needs a running server"]
fn a_stop_raised_during_a_pass_ends_the_watch_once_that_pass_is_done() {
    let dir = temporary_folder();
    let door = Door::new();
    let folder = added(dir.path(), door.server());
    ran(&folder);
    door.shut();
    note(dir.path(), "Mid");
    let stop = AtomicBool::new(false);
    let mut passes = 0;
    let watched = folder.watch(&stop, |event| {
        if let WatchEvent::Passed(pass) = &event {
            passes += 1;
            assert_eq!(pass.scan.created, 1, "{:?}", pass.scan);
            stop.store(true, Ordering::SeqCst);
        }
        Ok::<(), ()>(())
    });
    assert!(watched.is_ok(), "{watched:?}");
    assert_eq!(passes, 1, "a pass ran after the stop");
    let status = Folder::status_of(dir.path()).unwrap();
    assert!(
        status
            .files
            .iter()
            .any(|file| file.path == "Mid.md" && file.status == "waiting"),
        "the write the stopped watch queued is kept: {status:?}"
    );
}

#[test]
#[ignore = "needs a running server"]
fn a_watch_whose_tell_fails_ends_with_that_failure() {
    let dir = temporary_folder();
    let folder = added(dir.path(), server());
    let stop = AtomicBool::new(false);
    let watched = folder.watch(&stop, |_| Err("the caller went away"));
    assert!(
        matches!(watched, Err(WatchError::Told("the caller went away"))),
        "{watched:?}"
    );
}

#[test]
#[ignore = "needs a running server"]
fn a_watch_whose_tell_panics_ends_and_lets_the_folder_go() {
    let dir = temporary_folder();
    let folder = added(dir.path(), server());
    ran(&folder);
    let (done, ended) = mpsc::channel();
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let watched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            folder.watch(&stop, |_| -> Result<(), ()> {
                panic!("the caller faulted")
            })
        }));
        drop(folder);
        let _ = done.send(watched.is_err());
    });
    let panicked = ended
        .recv_timeout(Duration::from_secs(30))
        .expect("a watch whose tell panicked never ended, and holds its folder");
    assert!(panicked, "the panic did not reach the caller");
    Folder::open(dir.path(), None).expect("the watch let the folder go");
}

#[cfg(debug_assertions)]
fn passes() -> usize {
    marfa_core::fault::reached("folder-pass-start")
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "needs a running server"]
fn a_watch_of_a_quiet_folder_runs_no_pass_and_one_for_a_file_it_takes() {
    marfa_core::fault::observe(true);
    registry();
    let dir = temporary_folder();
    let tag = nonce();
    let settings = serde_json::json!({
        "query": { "types": ["core.note"], "filter": format!("tags contains \"{tag}\"") },
        "defaults": { "tags": [tag] },
        "ignore": ["/Repos/"],
    });
    let id = seed(&["folder", &nonce(), &settings.to_string()]);
    let folder = Folder::add(dir.path(), &id, Some(server()), None).unwrap();
    folder.confirm_first_sync().unwrap();
    note(dir.path(), "Before");

    let stop = AtomicBool::new(false);
    let (told, events) = mpsc::channel::<WatchEvent>();
    std::thread::scope(|scope| {
        let _raise = Raise(&stop);
        scope.spawn(|| {
            folder.watch(&stop, |event| {
                let _ = told.send(event);
                Ok::<(), ()>(())
            })
        });
        let until = Instant::now() + Duration::from_secs(60);
        // At rest once the file is sent and no pass has started for longer than a few ticks.
        let mut sent = false;
        let mut seen = (passes(), Instant::now());
        loop {
            std::thread::sleep(Duration::from_millis(100));
            for event in events.try_iter() {
                sent |= sent_a_write(&event);
            }
            let now = passes();
            if now != seen.0 {
                seen = (now, Instant::now());
            }
            if sent && seen.1.elapsed() > Duration::from_secs(4) {
                break;
            }
            assert!(
                Instant::now() < until,
                "{}",
                if sent {
                    "the watch kept running passes on a folder with nothing to do"
                } else {
                    "the watch never sent the file"
                }
            );
        }

        let before = passes();
        for round in 0..10 {
            let build = dir.path().join(format!("Repos/app/target/{round}"));
            std::fs::create_dir_all(&build).unwrap();
            std::fs::write(build.join("out.o"), "object").unwrap();
            std::thread::sleep(Duration::from_millis(150));
        }
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(passes(), before, "an ignored folder's files started a pass");

        // The witness: a file the folder takes does.
        note(dir.path(), "After");
        let until = Instant::now() + Duration::from_secs(30);
        while passes() == before {
            assert!(Instant::now() < until, "a new note started no pass");
            std::thread::sleep(Duration::from_millis(100));
        }
        let found = loop {
            match events.recv_timeout(Duration::from_secs(30)) {
                Ok(WatchEvent::Passed(pass)) if pass.scan.created == 1 => break pass,
                Ok(_) => {}
                Err(_) => panic!("the new note was never sent"),
            }
        };
        assert!(found.drain.report.answered >= 1, "{:?}", found.drain);
    });
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "needs a running server"]
fn a_watch_sends_a_file_its_first_pass_took_before_the_stream_passed_its_checks() {
    marfa_core::fault::observe(true);
    let dir = temporary_folder();
    let folder = added(dir.path(), server());
    note(dir.path(), "Early");
    // Holds the stream between its opening and its restore checks.
    marfa_core::fault::arm("follow-stream-had");
    let stop = AtomicBool::new(false);
    let (told, events) = mpsc::channel::<WatchEvent>();
    std::thread::scope(|scope| {
        let _raise = Raise(&stop);
        scope.spawn(|| {
            folder.watch(&stop, |event| {
                let _ = told.send(event);
                Ok::<(), ()>(())
            })
        });
        let until = Instant::now() + Duration::from_secs(30);
        while marfa_core::fault::reached("folder-pass-ended") == 0
            || marfa_core::fault::waiting("follow-stream-had") == 0
        {
            assert!(
                Instant::now() < until,
                "no pass ended while the stream waited for its checks"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !events.try_iter().any(|event| sent_a_write(&event)),
            "a pass sent before the stream passed its checks"
        );
        let status = Folder::status_of(dir.path()).unwrap();
        assert!(
            status
                .files
                .iter()
                .any(|file| file.path == "Early.md" && file.status == "waiting"),
            "the first pass did not take the file: {status:?}"
        );

        // The witness: once the stream passes its checks, the file the held pass took is sent.
        marfa_core::fault::release("follow-stream-had");
        loop {
            match events.recv_timeout(Duration::from_secs(30)) {
                Ok(event) if sent_a_write(&event) => break,
                Ok(_) => {}
                Err(_) => panic!("the file the held pass took was never sent"),
            }
        }
    });
}
