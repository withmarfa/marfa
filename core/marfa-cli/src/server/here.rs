use std::ffi::OsString;
use std::io::ErrorKind;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use crate::error::CliError;
use crate::hint::{same_command, shell_word};

use super::{CONTAINER_SOCKET, DirArgs, Folder, Runtime, Serving, native};

enum Found {
    Install(Serving),
    Container(PathBuf),
    // A folder that holds an install, or may, whose settings this account cannot read.
    Unread(PathBuf, CliError),
}

impl Found {
    fn way(&self, command: &str) -> String {
        match self {
            Found::Install(install) => match install.state.runtime {
                Runtime::Native => with_socket(&install.socket(), command),
                Runtime::Docker => in_container(&shell_word(&install.state.name), command),
            },
            Found::Container(socket) => with_socket(socket, command),
            Found::Unread(dir, _) => with_socket(&native::Layout::new(dir).socket(), command),
        }
    }
}

fn with_socket(socket: &Path, command: &str) -> String {
    format!(
        "marfa --socket {} {command}",
        shell_word(&socket.display().to_string())
    )
}

fn in_container(name: &str, command: &str) -> String {
    format!("docker exec -it {name} marfa --socket {CONTAINER_SOCKET} {command}")
}

fn found(container: &Path) -> Vec<Found> {
    let mut found: Vec<Found> = super::install_folders()
        .into_iter()
        .filter_map(|(folder, default)| match folder.state() {
            Ok(Some((state, _))) => Some(Found::Install(Serving {
                folder,
                state,
                default,
            })),
            Ok(None) => None,
            Err(error) => Some(Found::Unread(folder.dir, error)),
        })
        .collect();
    let there = match std::fs::symlink_metadata(container) {
        Ok(_) => true,
        Err(error) => error.kind() == ErrorKind::PermissionDenied,
    };
    let listed = found
        .iter()
        .any(|one| matches!(one, Found::Install(install) if install.socket() == container));
    if there && !listed {
        found.push(Found::Container(container.to_path_buf()));
    }
    found
}

fn none(command: &str) -> CliError {
    let default = Folder::new(&DirArgs { dir: None }).map_or_else(
        |_| "the default folder".to_string(),
        |folder| folder.dir.display().to_string(),
    );
    CliError::Usage(format!(
        "no Marfa was found on this machine, in {default} or run as a service. For one in another folder, name its private socket: `marfa --socket <folder>/data/control/marfa.sock {command}`. For one in a container, run the command inside it: `{}`.",
        in_container("<container>", command)
    ))
}

fn several(found: &[Found], command: &str) -> CliError {
    let ways: Vec<String> = found
        .iter()
        .map(|one| format!("`{}`", one.way(command)))
        .collect();
    CliError::Usage(format!(
        "more than one Marfa is on this machine, so say which one: {}",
        ways.join(" or ")
    ))
}

// The private socket of the one Marfa on this machine. It never picks between two.
pub fn socket(args: &[OsString]) -> Result<PathBuf, CliError> {
    choose(found(Path::new(CONTAINER_SOCKET)), &same_command(args))
}

fn choose(mut found: Vec<Found>, command: &str) -> Result<PathBuf, CliError> {
    if found.len() > 1 {
        return Err(several(&found, command));
    }
    match found.pop() {
        None => Err(none(command)),
        Some(Found::Container(socket)) => {
            running(&socket, None)?;
            Ok(socket)
        }
        Some(Found::Unread(dir, error)) => Err(CliError::Usage(format!(
            "the Marfa in {} can't be asked: {error}. If you know its private socket, name it with --socket PATH.",
            dir.display()
        ))),
        Some(Found::Install(install)) if install.state.runtime == Runtime::Docker => {
            Err(CliError::Usage(format!(
                "the Marfa in {} runs in a container, so run the command inside it: `{}`",
                install.dir().display(),
                in_container(&shell_word(&install.state.name), command)
            )))
        }
        Some(Found::Install(install)) => {
            let socket = install.socket();
            running(&socket, Some(&install.command("start")))?;
            Ok(socket)
        }
    }
}

fn running(socket: &Path, start: Option<&str>) -> Result<(), CliError> {
    match UnixStream::connect(socket) {
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused
            ) =>
        {
            Err(stopped(socket, start))
        }
        _ => Ok(()),
    }
}

// A path the person gave may be mistyped, so only a socket that is there is called a stopped Marfa.
pub fn answers(socket: &Path) -> Result<(), CliError> {
    match UnixStream::connect(socket) {
        Err(error) if error.kind() == ErrorKind::ConnectionRefused => Err(stopped(socket, None)),
        _ => Ok(()),
    }
}

fn stopped(socket: &Path, start: Option<&str>) -> CliError {
    let start = start.map_or_else(
        || "Start it".to_string(),
        |start| format!("Start it with `{start}`"),
    );
    CliError::Install(format!(
        "the Marfa with its private socket at {} isn't running. {start}, then run this again.",
        socket.display()
    ))
}

// For a command that a wrong guess would point at the wrong Marfa.
pub fn must_name(why: &str, args: &[OsString]) -> CliError {
    let command = same_command(args);
    let found = found(Path::new(CONTAINER_SOCKET));
    let ways = if found.is_empty() {
        vec![format!(
            "marfa --socket <folder>/data/control/marfa.sock {command}"
        )]
    } else {
        found.iter().map(|one| one.way(&command)).collect()
    };
    CliError::Usage(format!(
        "{why}, so this command requires --socket PATH to say which Marfa: `{}`",
        ways.join("` or `")
    ))
}
