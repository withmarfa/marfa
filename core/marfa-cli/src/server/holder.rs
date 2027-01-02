//! What holds the name of a service: one service of a name stands for one folder's install.

use std::path::{Path, PathBuf};

use serde_json::json;

use super::prompt::Prompter;
use super::registered;
use super::service::{Manager, Service};
use super::{DEFAULT_NAME, Folder, UninstallArgs, check_name};
use crate::error::CliError;
use crate::hint::shell_word;
use crate::output::Printer;

#[derive(Debug, PartialEq, Eq)]
pub struct Holder {
    pub file: PathBuf,
    /// `None` when the file runs no `marfa server`.
    pub install: Option<registered::Install>,
    pub made_by_marfa: bool,
}

impl Holder {
    fn names(&self, dir: &Path) -> bool {
        self.install
            .as_ref()
            .is_some_and(|install| followed(&install.dir) == followed(dir))
    }

    fn left_behind_by(&self, dir: &Path) -> Option<&registered::Install> {
        self.install
            .as_ref()
            .filter(|_| self.made_by_marfa && self.names(dir))
    }

    fn not_made(&self, service: &Service) -> String {
        let names = self
            .install
            .as_ref()
            .map(|install| format!(", which names {},", install.dir.display()))
            .unwrap_or_default();
        format!(
            "{} already exists, and its file {}{names} doesn't show that Marfa made it",
            service.describe(),
            self.file.display()
        )
    }
}

// Follows a link that leads to a folder that is gone too, as on a disk that is not connected.
fn followed(path: &Path) -> PathBuf {
    const MOST_LINKS: usize = 40;
    let mut path = path.to_path_buf();
    for _ in 0..MOST_LINKS {
        path = super::resolved(path);
        let Some((link, to)) = path
            .ancestors()
            .find_map(|part| Some((part, std::fs::read_link(part).ok()?)))
        else {
            break;
        };
        let from = link.parent().unwrap_or(link).join(to);
        let rest = path.strip_prefix(link).unwrap_or(Path::new(""));
        path = from.components().chain(rest.components()).collect();
    }
    path
}

fn holds_no_install(dir: &Path) -> bool {
    let folder = Folder {
        dir: super::resolved(dir.to_path_buf()),
    };
    matches!(folder.state(), Ok(None))
}

fn uninstall_command(service: &Service, dir: &Path) -> String {
    let sudo = match service.manager {
        Manager::SystemdSystem => "sudo ",
        _ => "",
    };
    let dir = shell_word(&dir.display().to_string());
    let name = if service.name == DEFAULT_NAME {
        String::new()
    } else {
        format!(" --name {}", service.name)
    };
    format!("`{sudo}marfa server uninstall --dir {dir}{name}`")
}

fn names_a_gone_install(service: &Service, by: &Path) -> String {
    format!(
        "{} names {by}, which holds no install, so nothing was changed. If {by} is on a disk that isn't connected, connect it first. If that server is gone for good, or you moved its folder, remove its service with {}, then run this again",
        service.describe(),
        uninstall_command(service, by),
        by = by.display()
    )
}

fn belongs_to(service: &Service, by: &Path) -> String {
    format!(
        "{} belongs to the server in {}, so nothing was changed",
        service.describe(),
        by.display()
    )
}

/// The other folder that the service of this name stands for.
pub fn another(service: &Service) -> Option<PathBuf> {
    let holder = service.holder()?;
    let names_it = holder.names(service.dir);
    holder
        .install
        .filter(|_| !names_it)
        .map(|install| install.dir)
}

/// Refuses a service that stands for another folder's install.
pub fn refuse_another(service: &Service) -> Result<(), CliError> {
    let Some(by) = another(service) else {
        return Ok(());
    };
    Err(CliError::Usage(if holds_no_install(&by) {
        names_a_gone_install(service, &by)
    } else {
        format!(
            "{}. Two installs can't share the name {}: to use the one in {}, first run {}, which keeps the other one's data",
            belongs_to(service, &by),
            service.name,
            service.dir.display(),
            uninstall_command(service, &by)
        )
    }))
}

pub fn already_uninstalled(service: &Service, by: &Path, data: &str) -> CliError {
    let gone = if holds_no_install(by) {
        format!(
            ". {} holds no install: if it is on a disk that isn't connected, connect it first, and if not, {} removes that service",
            by.display(),
            uninstall_command(service, by)
        )
    } else {
        String::new()
    };
    CliError::Usage(format!(
        "{dir} is already uninstalled: its data is in {data}, and its settings in {dir}. Nothing was changed, and {}, which names {}, was left alone. To delete the data and settings, add --delete-data{gone}",
        service.describe(),
        by.display(),
        dir = service.dir.display()
    ))
}

/// Refuses a name that any service holds, for a folder that holds no install yet.
pub fn refuse_any(service: &Service) -> Result<(), CliError> {
    let Some(holder) = service.holder() else {
        return Ok(());
    };
    Err(CliError::Usage(match &holder.install {
        Some(install) if holder.made_by_marfa && holds_no_install(&install.dir) => format!(
            "{}. Or choose another --name",
            names_a_gone_install(service, &install.dir)
        ),
        Some(install) if holder.made_by_marfa => format!(
            "{}: choose another --name",
            belongs_to(service, &install.dir)
        ),
        _ => format!("{}: choose another --name", holder.not_made(service)),
    }))
}

pub fn uninstall_left_behind(
    args: &UninstallArgs,
    folder: &Folder,
    out: &Printer,
) -> Result<(), CliError> {
    let name = args.name.as_deref().unwrap_or(DEFAULT_NAME);
    check_name(name)?;
    let Ok(manager) = Manager::here() else {
        return Err(folder.no_install());
    };
    let service = Service {
        manager,
        name,
        dir: &folder.dir,
        trace: !out.json,
    };
    let Some(holder) = service.holder() else {
        return Err(folder.no_install());
    };
    let dir = folder.dir.display();
    let Some(install) = holder.left_behind_by(&folder.dir) else {
        let why = match &holder.install {
            Some(install) if holder.made_by_marfa => {
                format!("{} names {}", service.describe(), install.dir.display())
            }
            _ => holder.not_made(&service),
        };
        return Err(CliError::Usage(format!(
            "no install in {dir}, and {why}. Nothing was changed"
        )));
    };
    let prompter = Prompter::new(args.yes);
    args.can_delete(&prompter)?;
    if prompter.asking() {
        let found = if folder.dir.exists() {
            "holds no install"
        } else {
            "isn't there"
        };
        crate::errln!(
            "{dir} {found}. If it's on a disk that isn't connected, the server needs its service when the disk comes back."
        );
        let question = format!("Remove {}?", service.describe());
        if !prompter.yes_no(&question, false)? {
            return Err(CliError::Usage("not confirmed; nothing was removed".into()));
        }
        if folder.state()?.is_some() || service.holder().as_ref() != Some(&holder) {
            return Err(CliError::Usage(format!(
                "{dir} or {} changed while you were asked, so nothing was removed: run this again",
                service.describe()
            )));
        }
    }
    Service {
        dir: &install.dir,
        ..service
    }
    .off()?;
    let report = json!({
        "name": name,
        "stopped": true,
        "data_deleted": false,
        "tailscale_unserved": false,
        "service_removed": service.describe(),
        "dir": install.dir,
    });
    out.report(&report, |_| {
        let empty = match std::fs::read_dir(&folder.dir) {
            Ok(mut entries) => entries.next().is_none(),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        };
        let data = if !install.native {
            format!("Its Docker container {name} and volume {name}-data were not removed.")
        } else if empty {
            "No data was there to remove.".to_string()
        } else {
            format!("Nothing else in {dir} was removed.")
        };
        format!(
            "Removed {}, which named {}. {data}",
            service.describe(),
            install.dir.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn the_command_that_removes_a_system_service_is_run_with_sudo() {
        for (manager, command) in [
            (
                Manager::SystemdSystem,
                "`sudo marfa server uninstall --dir /srv/a`",
            ),
            (
                Manager::SystemdUser,
                "`marfa server uninstall --dir /srv/a`",
            ),
        ] {
            let service = Service {
                manager,
                name: DEFAULT_NAME,
                dir: Path::new("/srv/b"),
                trace: false,
            };
            let said = names_a_gone_install(&service, Path::new("/srv/a"));
            assert!(said.contains(command), "{said}");
        }
    }

    #[test]
    fn a_path_is_followed_through_links_to_folders_that_are_gone() {
        let scratch = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(scratch.path()).unwrap();
        symlink("disk/marfa", root.join("link")).unwrap();
        symlink(root.join("link"), root.join("second")).unwrap();
        symlink("loop", root.join("loop")).unwrap();
        let real = root.join("disk/marfa");
        for path in ["link", "second", "disk/marfa", "link/"] {
            assert_eq!(followed(&root.join(path)), real, "{path}");
        }
        assert_eq!(followed(&root.join("link/in")), real.join("in"));
        assert_ne!(followed(&root.join("other")), real);
        let _ = followed(&root.join("loop"));
    }
}
