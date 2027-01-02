use std::path::{Path, PathBuf};

use marfa_rules::environment::SERVICE;

use crate::autostart::{line_value, unquoted};
use crate::launcher;
use crate::server::launchd;
use crate::server::systemd::{self, Scope};

/// A server's service: the folder it serves and the program it runs, which runs the
/// `marfa-server` beside it when the service is `native`.
#[derive(Debug, PartialEq, Eq)]
pub struct Install {
    pub dir: PathBuf,
    pub program: PathBuf,
    pub native: bool,
}

fn install_of(arguments: &[String]) -> Option<Install> {
    if !arguments.iter().any(|argument| argument == "server") {
        return None;
    }
    let at = arguments.iter().position(|argument| argument == "--dir")?;
    let dir = arguments
        .get(at + 1)
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())?;
    Some(Install {
        dir,
        program: PathBuf::from(arguments.first()?),
        native: arguments.iter().any(|argument| argument == "run"),
    })
}

fn from_plist(text: &str) -> Option<Install> {
    install_of(&launcher::program_of(text)?)
}

fn from_unit(text: &str) -> Option<Install> {
    install_of(&unquoted(line_value(text, "ExecStart=")?)?)
}

/// The install that an agent's file runs, and whether Marfa wrote the file.
pub fn in_plist(text: &str) -> (Option<Install>, bool) {
    let marked = text.contains(&format!("<key>{SERVICE}</key>"));
    (from_plist(text), marked)
}

/// As `in_plist`, for a systemd unit.
pub fn in_unit(text: &str) -> (Option<Install>, bool) {
    let marked = line_value(text, &format!("Environment={SERVICE}=")).is_some();
    (from_unit(text), marked)
}

fn scan(
    dir: &Path,
    prefix: &str,
    suffix: &str,
    read: fn(&str) -> Option<Install>,
    found: &mut Vec<Install>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(prefix) && name.ends_with(suffix))
        })
        .collect();
    files.sort();
    for path in files {
        if let Some(install) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| read(&text))
            && !found.contains(&install)
        {
            found.push(install);
        }
    }
}

pub fn installs() -> Vec<Install> {
    let mut found = Vec::new();
    if let Ok(home) = launchd::home() {
        scan(
            &home.join("Library/LaunchAgents"),
            &launchd::label(""),
            ".plist",
            from_plist,
            &mut found,
        );
    }
    for scope in [Scope::User, Scope::System] {
        if let Some(dir) = systemd::file(scope, "")
            .ok()
            .and_then(|file| file.parent().map(Path::to_path_buf))
        {
            scan(&dir, "marfa-", ".service", from_unit, &mut found);
        }
    }
    found
}

pub fn folders() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    for install in installs() {
        if !found.contains(&install.dir) {
            found.push(install.dir);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::launchd::{Agent, Job};
    use crate::server::systemd::Unit;

    #[test]
    fn the_folder_is_read_back_from_the_files_the_installer_writes() {
        let dir = PathBuf::from("/srv/it's <here> & there/marfa");
        let agent = Agent {
            name: "work".into(),
            job: Job::Server {
                launcher: launcher::path(Path::new("/srv/home")),
            },
            binary: PathBuf::from("/usr/local/bin/marfa"),
            dir: dir.clone(),
            stdout: PathBuf::from("/tmp/out.log"),
            at_login: true,
        };
        let marfa = PathBuf::from("/usr/local/bin/marfa");
        let read = |install: Option<Install>| {
            install.map(|install| (install.dir, install.program, install.native))
        };
        assert_eq!(
            read(from_plist(&agent.plist().unwrap())),
            Some((dir.clone(), marfa.clone(), true))
        );
        let container = Agent {
            job: Job::Container,
            ..agent
        };
        assert_eq!(
            read(from_plist(&container.plist().unwrap())),
            Some((dir.clone(), marfa.clone(), false))
        );
        let unit = Unit {
            name: "work".into(),
            binary: PathBuf::from("/usr/local/bin/marfa"),
            dir: dir.clone(),
            scope: Scope::User,
            protect_home: false,
        };
        assert_eq!(
            read(from_unit(&unit.text().unwrap())),
            Some((dir, marfa, true))
        );
    }

    #[test]
    fn a_service_that_does_not_run_a_server_names_no_folder() {
        let watch = ["/usr/bin/marfa", "folders", "watch", "--dir", "/tmp/x"]
            .map(String::from)
            .to_vec();
        assert_eq!(install_of(&watch), None);
        let relative = ["marfa", "server", "run", "--dir", "marfa-server"]
            .map(String::from)
            .to_vec();
        assert_eq!(install_of(&relative), None);
        assert_eq!(from_unit("ExecStart=\"a\" \"b\"\n"), None);
        assert_eq!(from_plist("not a plist"), None);
    }
}
