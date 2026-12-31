#[path = "support/quiet.rs"]
mod quiet;

use std::fs::{self, Permissions};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Output;

const STATUS: &[&str] = &["setup", "status"];

struct Home(tempfile::TempDir);

impl Home {
    // Under /tmp, since a socket path holds at most 103 bytes on a Mac.
    fn new() -> Home {
        Home(
            tempfile::Builder::new()
                .prefix("mh-")
                .tempdir_in("/tmp")
                .unwrap(),
        )
    }

    fn path(&self) -> PathBuf {
        fs::canonicalize(self.0.path()).unwrap()
    }

    fn install(&self, folder: &str, lines: &str) -> PathBuf {
        let dir = self.path().join(folder);
        let control = dir.join("data/control");
        fs::create_dir_all(&control).unwrap();
        for private in [dir.join("data"), control.clone()] {
            fs::set_permissions(private, Permissions::from_mode(0o700)).unwrap();
        }
        let settings = format!("MARFA_NAME={folder}\nMARFA_PORT=1\nMARFA_ACCESS=local\n{lines}");
        fs::write(dir.join(".env"), settings).unwrap();
        control.join("marfa.sock")
    }

    fn native(&self, folder: &str) -> PathBuf {
        self.install(folder, "MARFA_RUNTIME=native\nMARFA_SERVICE=systemd-user\n")
    }

    fn serve_by_a_service(&self, folder: &str) {
        let units = self.path().join(".config/systemd/user");
        fs::create_dir_all(&units).unwrap();
        let dir = self.path().join(folder);
        fs::write(
            units.join(format!("marfa-{folder}.service")),
            format!(
                "ExecStart=\"marfa\" \"server\" \"run\" \"--dir\" \"{}\"\n",
                dir.display()
            ),
        )
        .unwrap();
    }

    fn marfa(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut command = quiet::marfa();
        command
            .env_clear()
            .env("OTEL_SDK_DISABLED", "true")
            .env("MARFA_NO_KEYCHAIN", "1")
            .env("HOME", self.path())
            .env("MARFA_AUTOSTART_ROOT", self.path())
            .envs(env.iter().copied())
            .args(args)
            .output()
            .unwrap()
    }

    fn refused(&self, args: &[&str], code: i32) -> String {
        let output = self.marfa(args, &[]);
        let said = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(code), "{said}");
        // A line break in a refusal is printed escaped.
        assert!(!said.contains("\\u{"), "{said}");
        said
    }
}

fn answering_once(socket: &Path) -> std::thread::JoinHandle<()> {
    let listener = UnixListener::bind(socket).unwrap();
    fs::set_permissions(socket, Permissions::from_mode(0o600)).unwrap();
    std::thread::spawn(move || {
        // The look for a running server connects first and sends nothing.
        for connection in listener.incoming() {
            let mut connection = connection.unwrap();
            let mut head = [0; 4096];
            let read = connection.read(&mut head).unwrap_or(0);
            if read == 0 {
                continue;
            }
            assert!(head.starts_with(b"GET /_control/setup/status "));
            let body = r#"{"claimed":false}"#;
            write!(
                connection,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-Marfa-Contract: {}\r\nConnection: close\r\n\r\n{body}",
                body.len(),
                marfa_core::contract::CONTRACT_VERSION
            )
            .unwrap();
            return;
        }
    })
}

fn dead(socket: &Path) {
    drop(UnixListener::bind(socket).unwrap());
}

#[test]
fn the_default_install_is_asked_without_naming_its_socket() {
    let home = Home::new();
    let server = answering_once(&home.native("marfa-server"));
    let output = home.marfa(STATUS, &[]);
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert!(said.contains("claimed"), "{said}");
    server.join().unwrap();
}

#[test]
fn an_install_in_a_folder_of_its_own_is_found_by_its_service() {
    let home = Home::new();
    let socket = home.native("work");
    let said = home.refused(STATUS, 2);
    assert!(said.contains("no Marfa was found"), "{said}");
    home.serve_by_a_service("work");
    let server = answering_once(&socket);
    let output = home.marfa(STATUS, &[]);
    assert!(output.status.success(), "{output:?}");
    server.join().unwrap();
}

#[test]
fn no_install_says_what_to_pass_for_a_folder_and_for_a_container() {
    let home = Home::new();
    let said = home.refused(&["setup", "code"], 2);
    let default = home.path().join("marfa-server");
    for part in [
        default.to_str().unwrap(),
        "marfa --socket <folder>/data/control/marfa.sock setup code",
        "docker exec -it <container> marfa --socket /data/control/marfa.sock setup code",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
}

#[test]
fn two_installs_are_named_and_neither_is_chosen() {
    let home = Home::new();
    let sockets = [home.native("marfa-server"), home.native("work")];
    home.serve_by_a_service("work");
    // One answers and the other is stopped, which is no reason to pick the first.
    let listener = UnixListener::bind(&sockets[0]).unwrap();
    listener.set_nonblocking(true).unwrap();
    let said = home.refused(&["setup", "code"], 2);
    assert!(said.contains("more than one Marfa"), "{said}");
    for socket in &sockets {
        let command = format!("marfa --socket {} setup code", socket.display());
        assert!(said.contains(&command), "{command}: {said}");
    }
    assert!(listener.accept().is_err(), "a Marfa was asked");
}

#[test]
fn an_install_that_does_not_answer_is_said_to_be_stopped() {
    let home = Home::new();
    let socket = home.native("marfa-server");
    for left_behind in [false, true] {
        if left_behind {
            dead(&socket);
        }
        let said = home.refused(STATUS, 3);
        assert!(said.contains("isn't running"), "{said}");
        assert!(said.contains("`marfa server start`"), "{said}");
        assert!(!said.contains("not found"), "{said}");
    }
    let named = home.refused(
        &["--socket", socket.to_str().unwrap(), "setup", "status"],
        3,
    );
    assert!(named.contains("isn't running"), "{named}");
}

#[test]
fn an_install_in_docker_is_answered_with_the_command_to_run_inside_it() {
    let home = Home::new();
    home.install(
        "marfa-server",
        "MARFA_RUNTIME=docker\nMARFA_RELEASE=0.0.1\n",
    );
    let said = home.refused(&["setup", "open", "--no-browser"], 2);
    let command = "docker exec -it marfa-server marfa --socket /data/control/marfa.sock setup open --no-browser";
    assert!(said.contains(command), "{said}");
}

#[test]
fn an_install_whose_settings_do_not_read_is_not_passed_over() {
    let home = Home::new();
    home.native("marfa-server");
    home.native("work");
    home.serve_by_a_service("work");
    fs::write(home.path().join("work/.env"), "MARFA_NAME=work\n").unwrap();
    let said = home.refused(STATUS, 2);
    assert!(said.contains("more than one Marfa"), "{said}");
}

#[test]
fn a_server_named_another_way_is_never_swapped_for_the_one_here() {
    let home = Home::new();
    let socket = home.native("marfa-server");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let elsewhere = "https://marfa.example.com";
    for (args, env) in [
        (&["--url", elsewhere, "setup", "code"][..], &[][..]),
        (&["setup", "code"], &[("MARFA_API_URL", elsewhere)]),
        (&["setup", "code"], &[("MARFA_PROFILE", "work")]),
    ] {
        let output = home.marfa(args, env);
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{said}");
        assert!(said.contains("--socket PATH"), "{said}");
    }
    assert!(listener.accept().is_err(), "the Marfa here was asked");
}

#[test]
fn recovering_the_password_still_asks_for_the_socket_and_gives_the_likely_one() {
    let home = Home::new();
    let socket = home.native("marfa-server");
    let said = home.refused(&["owner", "recover", "--stdin"], 2);
    let command = format!("marfa --socket {} owner recover --stdin", socket.display());
    assert!(said.contains("requires --socket PATH"), "{said}");
    assert!(said.contains(&command), "{said}");
}
