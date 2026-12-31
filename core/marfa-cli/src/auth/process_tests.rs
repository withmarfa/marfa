use super::*;
use clap::Parser;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Instant;

const BUDGET: Duration = Duration::from_secs(15);

#[test]
fn credential_process_child() {
    let Ok(operation) = std::env::var("MARFA_TEST_CREDENTIAL_OPERATION") else {
        return;
    };
    assert!(std::env::var_os("MARFA_TEST_CREDENTIAL_STORE").is_some());
    let origin = std::env::var("MARFA_TEST_ORIGIN").unwrap();
    if let Some(ready) = std::env::var_os("MARFA_TEST_READY") {
        std::fs::write(&ready, "ready")
            .unwrap_or_else(|error| panic!("{operation} readiness at {ready:?}: {error}"));
    }
    match operation.as_str() {
        "seed" | "seed-no-revoke" | "seed-fresh" | "seed-closed-door" => {
            credentials::keep(
                &origin,
                &Kept::Token {
                    access_token: "marfa_at_old".into(),
                    refresh_token: Some("marfa_rt_old".into()),
                    expires_at: (operation != "seed-fresh").then_some(0),
                    client_id: "fixture-client".into(),
                    scope: None,
                    token_endpoint: if operation == "seed-closed-door" {
                        "http://127.0.0.1:9/token".into()
                    } else {
                        format!("{origin}/token")
                    },
                    revocation_endpoint: (operation == "seed").then(|| format!("{origin}/revoke")),
                },
            )
            .unwrap();
            credentials::make_current(&origin).unwrap();
        }
        "resolve-refresh" => {
            let remote = Remote::resolve(&crate::remote::Named {
                url: Some(origin.clone()),
                key: None,
                profile: None,
            })
            .unwrap();
            let kept = credentials::read(&origin).unwrap().unwrap();
            assert!(!is_stale(&kept));
            assert!(remote.bearer().as_deref() == Some(kept.bearer()));
        }
        "resolve" | "resolve-unsafe" | "resolve-corrupt" => {
            let resolved = Remote::resolve(&crate::remote::Named {
                url: Some(origin),
                key: None,
                profile: None,
            });
            match operation.as_str() {
                "resolve" => {
                    assert_eq!(resolved.unwrap().bearer().as_deref(), Some("marfa_at_old"))
                }
                "resolve-unsafe" => assert!(matches!(resolved,
                    Err(CliError::Invalid(message)) if message.contains("credential lock"))),
                _ => assert!(matches!(resolved,
                    Err(CliError::Invalid(message)) if message.contains("keychain entry"))),
            }
        }
        "refresh" => {
            let refreshed = refresh(&origin, None).unwrap();
            assert!(!is_stale(&refreshed));
            assert_ne!(refreshed.bearer(), "marfa_at_old");
        }
        "refresh-until-2" | "refresh-until-15" | "refresh-until-1" => {
            let signal = operation.rsplit('-').next().unwrap().parse().unwrap();
            signal_this_thread_when_asked(signal);
            let _ = refresh(&origin, None);
            panic!("the renewal outlived the signal");
        }
        "refresh-fails" => {
            let error = refresh(&origin, None).unwrap_err();
            let kept = credentials::read(&origin).unwrap().unwrap();
            assert_eq!(kept.bearer(), "marfa_at_old");
            crate::errln!("{}: {error}", error.code());
        }
        "refused" => {
            assert_eq!(
                refresh(&origin, Some("marfa_at_old")).unwrap().bearer(),
                "marfa_at_new"
            );
        }
        "signed-out" => assert!(matches!(
            refresh(&origin, None),
            Err(CliError::SignedOut { .. })
        )),
        "logout-human" => {
            crate::run(crate::Cli::try_parse_from(["marfa", "--url", &origin, "logout"]).unwrap())
                .unwrap();
        }
        "logout" => {
            crate::run(
                crate::Cli::try_parse_from(["marfa", "--url", &origin, "--json", "logout"])
                    .unwrap(),
            )
            .unwrap();
        }
        "forget" => {
            crate::run(
                crate::Cli::try_parse_from([
                    "marfa",
                    "--url",
                    &format!("{origin}/?ignored=yes#fragment"),
                    "--json",
                    "keys",
                    "forget",
                ])
                .unwrap(),
            )
            .unwrap();
        }
        "forget-current" => {
            crate::run(crate::Cli::try_parse_from(["marfa", "--json", "keys", "forget"]).unwrap())
                .unwrap();
        }
        "unsafe-lock" | "safe-lock" => {
            let folder = PathBuf::from(std::env::var_os("MARFA_TEST_CREDENTIAL_STORE").unwrap());
            let outcome = lock_file_in(&folder.parent().unwrap().join("locks"), &origin);
            assert_eq!(outcome.is_ok(), operation == "safe-lock", "{outcome:?}");
            assert_eq!(
                credentials::read(&origin).unwrap().unwrap().bearer(),
                "marfa_at_old"
            );
            assert_eq!(
                credentials::current().unwrap().as_deref(),
                Some(origin.as_str())
            );
        }
        "present" => assert_eq!(
            credentials::read(&origin).unwrap().unwrap().bearer(),
            "marfa_at_new"
        ),
        "absent" => {
            assert!(credentials::read(&origin).unwrap().is_none());
            assert!(credentials::current().unwrap().is_none());
        }
        other => panic!("unknown fixture operation: {other}"),
    }
}

// A signal sent to the process goes to any thread, and only one that reaches the thread in the read can fail that read with `EINTR`.
fn signal_this_thread_when_asked(signal: libc::c_int) {
    let folder = PathBuf::from(std::env::var_os("MARFA_TEST_CREDENTIAL_STORE").unwrap());
    // SAFETY: `pthread_self` takes no arguments and cannot fail.
    let reading = unsafe { libc::pthread_self() };
    std::thread::spawn(move || {
        while !folder.join("send").exists() {
            sleep(Duration::from_millis(5));
        }
        // SAFETY: the thread runs until the signal ends the process.
        assert_eq!(unsafe { libc::pthread_kill(reading, signal) }, 0);
        std::fs::write(folder.join("sent"), "").unwrap();
    });
}

struct Process(Option<Child>);

impl Process {
    fn finish(mut self) -> std::process::Output {
        let child = self.0.as_mut().unwrap();
        let started = Instant::now();
        while child.try_wait().unwrap().is_none() {
            assert!(
                started.elapsed() < BUDGET,
                "credential process did not finish"
            );
            sleep(Duration::from_millis(10));
        }
        let output = self.0.take().unwrap().wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "child failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct Fixture {
    folder: PathBuf,
    origin: String,
}

impl Fixture {
    fn new(origin: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let folder = std::env::temp_dir().join(format!(
            "marfa-credential-process-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&folder).unwrap();
        std::fs::create_dir(folder.join("store")).unwrap();
        let fixture = Self {
            folder,
            origin: origin.into(),
        };
        fixture.spawn("seed", "seed").finish();
        fixture
    }

    fn spawn(&self, operation: &str, name: &str) -> Process {
        let environment = self.folder.join(name);
        std::fs::create_dir_all(&environment).unwrap();
        let ready = environment.join("ready");
        let process = Process(Some(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "auth::process_tests::credential_process_child",
                    "--nocapture",
                ])
                .env_remove("MARFA_API_KEY")
                .env_remove("MARFA_API_URL")
                .env_remove("MARFA_NO_KEYCHAIN")
                .env("MARFA_TEST_CREDENTIAL_OPERATION", operation)
                .env("MARFA_TEST_CREDENTIAL_STORE", self.folder.join("store"))
                .env("MARFA_TEST_ORIGIN", &self.origin)
                .env("MARFA_TEST_READY", &ready)
                .env("TMPDIR", &environment)
                .env("XDG_RUNTIME_DIR", &environment)
                .env("HOME", &environment)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        ));
        let started = Instant::now();
        while !ready.exists() {
            assert!(
                started.elapsed() < BUDGET,
                "child never reached credential operation"
            );
            sleep(Duration::from_millis(10));
        }
        process
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

struct Server {
    origin: String,
    requests: mpsc::Receiver<(String, String)>,
    gate: Arc<(Mutex<bool>, Condvar)>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    fn new(held_path: &'static str) -> Self {
        Self::answering(held_path, None)
    }

    /// `renewal` is every byte sent back for a renewal, where it is not a new pair.
    fn answering(held_path: &'static str, renewal: Option<String>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (sent, requests) = mpsc::channel();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let held = gate.clone();
        let stopping = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut workers = Vec::new();
            while !stopping.load(std::sync::atomic::Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let sent = sent.clone();
                        let held = held.clone();
                        let renewal = renewal.clone();
                        workers.push(std::thread::spawn(move || {
                            respond(stream, held_path, held, sent, renewal)
                        }));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("{error}"),
                }
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        Self {
            origin,
            requests,
            gate,
            stop,
            thread: Some(thread),
        }
    }

    fn entered(&self, path: &str) -> String {
        loop {
            let (found, body) = self
                .requests
                .recv_timeout(BUDGET)
                .expect("expected HTTP request");
            if found == path {
                return body;
            }
            assert_eq!(found, "/");
        }
    }

    fn release(&self) {
        *self.gate.0.lock().unwrap() = true;
        self.gate.1.notify_all();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.release();
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap();
    }
}

fn respond(
    mut stream: TcpStream,
    held_path: &str,
    gate: Arc<(Mutex<bool>, Condvar)>,
    sent: mpsc::Sender<(String, String)>,
    renewal: Option<String>,
) {
    // On macOS, accepted sockets inherit the listener's nonblocking mode.
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(BUDGET)).unwrap();
    let mut request = Vec::new();
    let mut byte = [0];
    while !request.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        request.push(byte[0]);
    }
    let head = String::from_utf8(request).unwrap();
    let path = head.split_whitespace().nth(1).unwrap();
    let length = head
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length: ")
                .and_then(|value| value.parse::<usize>().ok())
        })
        .unwrap_or(0);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    sent.send((path.into(), String::from_utf8(body).unwrap()))
        .unwrap();
    if path == held_path {
        let (released, timed) = gate
            .1
            .wait_timeout_while(gate.0.lock().unwrap(), BUDGET, |released| !*released)
            .unwrap();
        assert!(
            *released && !timed.timed_out(),
            "HTTP response was not released"
        );
    }
    if let Some(answer) = renewal.filter(|_| path == "/token") {
        let _ = stream.write_all(answer.as_bytes());
        return;
    }
    let body = match path {
        "/" => format!(r#"{{"name":"marfa","contract":{}}}"#, marfa_core::contract::CONTRACT_VERSION),
        "/token" => r#"{"access_token":"marfa_at_new","refresh_token":"marfa_rt_new","expires_in":3600,"token_type":"Bearer"}"#.into(),
        "/revoke" => "{}".into(),
        _ => panic!("unexpected path {path}"),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Marfa-Contract: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        marfa_core::contract::CONTRACT_VERSION,
        body.len(),
        body
    );
}

#[test]
fn refresh_processes_with_different_environments_rotate_once() {
    for (first_operation, second_operation) in [
        ("refresh", "refresh"),
        ("refresh", "refused"),
        ("resolve-refresh", "resolve-refresh"),
    ] {
        let server = Server::new("/token");
        let fixture = Fixture::new(&server.origin);
        let first = fixture.spawn(first_operation, "one");
        assert!(
            server
                .entered("/token")
                .contains("refresh_token=marfa_rt_old")
        );
        let second = fixture.spawn(second_operation, "two");
        let extra = server.requests.recv_timeout(Duration::from_millis(400));
        server.release();
        first.finish();
        second.finish();
        assert!(
            matches!(extra, Err(mpsc::RecvTimeoutError::Timeout)),
            "second process reached HTTP while refresh was held: {extra:?}"
        );
        assert!(
            matches!(server.requests.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "token rotated more than once"
        );
        fixture.spawn("present", "read").finish();
    }
}

#[test]
fn a_signal_during_a_renewal_ends_the_process_only_once_the_new_pair_is_kept() {
    use std::os::unix::process::ExitStatusExt;
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        let server = Server::new("/token");
        let fixture = Fixture::new(&server.origin);
        let mut refresh = fixture.spawn(&format!("refresh-until-{signal}"), "one");
        server.entered("/token");
        let store = fixture.folder.join("store");
        std::fs::write(store.join("send"), "").unwrap();
        let started = Instant::now();
        while !store.join("sent").exists() {
            assert!(started.elapsed() < BUDGET, "signal {signal} was not held");
            sleep(Duration::from_millis(5));
        }
        server.release();
        let output = refresh.0.take().unwrap().wait_with_output().unwrap();
        assert_eq!(
            output.status.signal(),
            Some(signal),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        fixture.spawn("present", "read").finish();
    }
}

#[test]
fn a_renewal_says_the_sign_in_may_have_ended_only_where_the_server_may_have_spent_it() {
    let answer = |status: &str, named: bool, body: &str| {
        let contract = if named {
            format!(
                "X-Marfa-Contract: {}\r\n",
                marfa_core::contract::CONTRACT_VERSION
            )
        } else {
            String::new()
        };
        format!(
            "HTTP/1.1 {status}\r\n{contract}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    };
    let page = "<html>Bad gateway</html>";
    let own = r#"{"error":{"code":"internal","message":"the server's own words"}}"#;
    let failed = |server: &Server, seed: Option<&str>| {
        let fixture = Fixture::new(&server.origin);
        if let Some(seed) = seed {
            fixture.spawn(seed, "again").finish();
        }
        let output = fixture.spawn("refresh-fails", "one").finish();
        String::from_utf8(output.stderr).unwrap()
    };
    for (sent_back, code) in [
        (String::new(), "network"),
        (answer("200 OK", true, page), "decoding"),
        (answer("200 OK", true, "{}"), "invalid"),
        (answer("200 OK", false, page), "contract_mismatch"),
        (answer("502 Bad Gateway", false, page), "unnamed_answer"),
        (answer("502 Bad Gateway", true, page), "server"),
    ] {
        let said = failed(&Server::answering("", Some(sent_back)), None);
        assert!(said.contains(&format!("{code}: ")), "{said}");
        assert!(said.contains("your sign-in may have ended"), "{said}");
        assert!(said.contains("run marfa login"), "{said}");
    }
    let refused = Server::answering("", Some(answer("500 Internal Server Error", true, own)));
    let said = failed(&refused, None);
    assert!(said.contains("the server's own words"), "{said}");
    assert!(!said.contains("may have ended"), "{said}");
    let said = failed(&Server::new(""), Some("seed-closed-door"));
    assert!(said.contains("network: "), "{said}");
    assert!(!said.contains("may have ended"), "{said}");
}

#[test]
fn credential_removal_waits_for_refresh_and_cannot_be_undone_by_it() {
    for operation in ["logout", "forget"] {
        let server = Server::new("/token");
        let fixture = Fixture::new(&server.origin);
        let refresh = fixture.spawn("refresh", "one");
        server.entered("/token");
        let mut removal = fixture.spawn(operation, "two");
        sleep(Duration::from_millis(400));
        let finished_early = removal.0.as_mut().unwrap().try_wait().unwrap().is_some();
        server.release();
        refresh.finish();
        removal.finish();
        assert!(
            !finished_early,
            "{operation} finished during a refresh and could be undone by it"
        );
        if operation == "logout" {
            assert!(server.entered("/revoke").contains("token=marfa_rt_new"));
        }
        fixture.spawn("absent", "read").finish();
    }
}

#[test]
fn refresh_waits_for_logout_then_observes_the_removed_credential() {
    let server = Server::new("/revoke");
    let fixture = Fixture::new(&server.origin);
    let logout = fixture.spawn("logout", "one");
    assert!(server.entered("/revoke").contains("token=marfa_rt_old"));
    let refresh = fixture.spawn("signed-out", "two");
    let extra = server.requests.recv_timeout(Duration::from_millis(400));
    server.release();
    logout.finish();
    refresh.finish();
    assert!(
        matches!(extra, Err(mpsc::RecvTimeoutError::Timeout)),
        "refresh reached HTTP during logout: {extra:?}"
    );
    fixture.spawn("absent", "read").finish();
}

#[test]
fn local_forgetting_needs_no_refresh_or_network_for_expired_tokens() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    for origin in [&origin, &format!("{origin}/api")] {
        for operation in ["forget", "forget-current"] {
            let fixture = Fixture::new(origin);
            fixture.spawn(operation, "remove").finish();
            fixture.spawn("absent", "read").finish();
        }
    }
}

#[test]
fn credential_lock_rejects_insecure_paths_before_touching_credentials() {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink};
    let fixture = Fixture::new("http://127.0.0.1:9");
    let dir = fixture.folder.join("locks");
    fixture.spawn("safe-lock", "witness").finish();
    let path = dir.join(format!("{}.lock", fingerprint(&fixture.origin)));
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    fixture.spawn("unsafe-lock", "directory-mode").finish();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    fixture.spawn("unsafe-lock", "file-mode").finish();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let target = fixture.folder.join("other-file");
    std::fs::rename(&path, &target).unwrap();
    symlink(&target, &path).unwrap();
    fixture.spawn("unsafe-lock", "file-link").finish();
    std::fs::remove_file(&path).unwrap();
    std::fs::hard_link(&target, &path).unwrap();
    fixture.spawn("unsafe-lock", "hard-link").finish();
    std::fs::remove_file(&path).unwrap();
    let fifo = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: The path is a NUL-terminated fixture path and mkfifo retains no pointer.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    fixture.spawn("unsafe-lock", "fifo").finish();
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(&dir).unwrap();
    let other = fixture.folder.join("other-directory");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&other)
        .unwrap();
    symlink(&other, &dir).unwrap();
    fixture.spawn("unsafe-lock", "directory-link").finish();
    assert!(!other.join(path.file_name().unwrap()).exists());
    std::fs::remove_file(&dir).unwrap();
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&dir)
        .unwrap();
    fixture.spawn("unsafe-lock", "not-directory").finish();
}

#[test]
fn credential_lock_fingerprint_is_stable() {
    assert_eq!(
        fingerprint(""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        fingerprint("abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn resolution_checks_the_lock_before_reading_even_a_fresh_credential() {
    use std::os::unix::fs::PermissionsExt;
    let origin = format!(
        "https://resolve-{}-{}.invalid",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let fixture = Fixture::new(&origin);
    let path = fixture
        .folder
        .join("store.locks")
        .join(format!("{}.lock", fingerprint(&origin)));
    fixture.spawn("seed-fresh", "fresh").finish();
    fixture.spawn("resolve", "safe-fresh").finish();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let account: String = origin.bytes().map(|byte| format!("{byte:02x}")).collect();
    std::fs::write(
        fixture.folder.join("store").join(account),
        "not a credential",
    )
    .unwrap();
    fixture.spawn("resolve-unsafe", "unsafe-corrupt").finish();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    fixture.spawn("resolve-corrupt", "safe-corrupt").finish();
    fixture.spawn("seed-fresh", "replace-fresh").finish();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    fixture.spawn("resolve-unsafe", "unsafe-fresh").finish();
}

#[test]
fn a_run_under_a_store_of_its_own_locks_beside_it_and_never_in_the_home() {
    let origin = format!(
        "https://beside-{}-{}.invalid",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let fixture = Fixture::new(&origin);
    let home = user_home()
        .unwrap()
        .join(".marfa-credential-locks")
        .join(format!("{}.lock", fingerprint(&origin)));
    let mut beside =
        fd_lock::RwLock::new(lock_file_in(&fixture.folder.join("store.locks"), &origin).unwrap());
    let held = beside.write().unwrap();
    let mut forget = fixture.spawn("forget", "waiting");
    sleep(Duration::from_millis(400));
    let finished_early = forget.0.as_mut().unwrap().try_wait().unwrap().is_some();
    drop(held);
    forget.finish();
    // The witness: the command took the lock that sits beside its store.
    assert!(
        !finished_early,
        "keys forget did not wait on the lock beside its store"
    );
    assert!(
        !home.exists(),
        "a run under a store of its own took a lock in the home directory"
    );
    fixture.spawn("absent", "read").finish();
}

#[test]
fn every_name_for_a_store_finds_one_lock_directory() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new("http://127.0.0.1:9");
    let home = fixture.folder.join("home");
    let keychains = home.join("Library/Keychains");
    std::fs::create_dir_all(&keychains).unwrap();
    let home_locks = home.join(".marfa-credential-locks");
    let locks = |name: &std::path::Path| lock_directory_for(&resolved(name).unwrap(), &home);
    let keychain = fixture.folder.join("named.keychain-db");
    std::fs::write(&keychain, "").unwrap();
    let link = fixture.folder.join("link.keychain-db");
    symlink(&keychain, &link).unwrap();
    let canonical = std::fs::canonicalize(&fixture.folder).unwrap();
    let beside = canonical.join("named.keychain-db.locks");
    assert_eq!(locks(&keychain), beside);
    assert_eq!(locks(&link), beside);
    assert_eq!(
        locks(&fixture.folder.join("missing.keychain-db")),
        canonical.join("missing.keychain-db.locks")
    );
    assert!(matches!(
        resolved(&fixture.folder.join("gone").join("run.keychain-db")),
        Err(CliError::NoKeychain(message)) if message.contains("credential locks")
    ));
    let own = keychains.join("login.keychain-db");
    std::fs::write(&own, "").unwrap();
    let elsewhere = fixture.folder.join("own.keychain-db");
    symlink(&own, &elsewhere).unwrap();
    assert_eq!(locks(&own), home_locks);
    assert_eq!(locks(&elsewhere), home_locks);
    // The witness for this run's own store: its locks are beside it, not in
    // the home directory.
    let run = credential_lock_directory().unwrap();
    assert_ne!(run, user_home().unwrap().join(".marfa-credential-locks"));
    let store = resolved(credentials::location().unwrap()).unwrap();
    assert_eq!(run.parent(), store.parent());
}

#[test]
fn logout_without_a_revocation_endpoint_does_not_claim_revocation() {
    for operation in ["logout", "logout-human"] {
        let fixture = Fixture::new("http://127.0.0.1:9");
        fixture.spawn("seed-no-revoke", "replace").finish();
        let output = fixture.spawn(operation, "remove").finish();
        let printed = String::from_utf8(output.stdout).unwrap();
        if operation == "logout" {
            assert!(printed.contains("\"revoked\": false"), "{printed}");
        } else {
            assert!(printed.contains("no revocation endpoint"), "{printed}");
        }
        fixture.spawn("absent", "read").finish();
    }
}
