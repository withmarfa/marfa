//! One file holds all the settings, not only the obvious secrets: `OTEL_EXPORTER_OTLP_HEADERS` carries credentials and an endpoint can carry a user name and password. The agent's own file is readable by others and holds the path alone.

use std::io::Read as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::Path;

pub const FILE_ENV: &str = "MARFA_TELEMETRY_FILE";

pub const FILE_NAME: &str = "folder-watch.env";

pub const NAMES: [&str; 11] = [
    "OTEL_SDK_DISABLED",
    "OTEL_SERVICE_NAME",
    "OTEL_RESOURCE_ATTRIBUTES",
    "OTEL_EXPORTER_OTLP_ENDPOINT",
    "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
    "OTEL_EXPORTER_OTLP_HEADERS",
    "OTEL_EXPORTER_OTLP_TRACES_HEADERS",
    "OTEL_EXPORTER_OTLP_TIMEOUT",
    "OTEL_EXPORTER_OTLP_TRACES_TIMEOUT",
    "OTEL_TRACES_SAMPLER",
    "OTEL_TRACES_SAMPLER_ARG",
];

const HEADER: &str = "# Telemetry settings that `marfa folders autostart on` carried from the shell it ran in. Rewritten each time it runs.\n";

#[derive(Debug, PartialEq, Eq)]
pub struct Carried {
    pub names: Vec<&'static str>,
    pub content: Option<String>,
}

pub fn carry(get: &impl Fn(&str) -> Option<String>) -> Result<Carried, &'static str> {
    let mut names = Vec::new();
    let mut lines = String::new();
    for name in NAMES {
        let Some(value) = marfa_telemetry::environment::text(get, name) else {
            continue;
        };
        if value.chars().any(char::is_control) {
            return Err(name);
        }
        names.push(name);
        lines.push_str(&format!("{name}={value}\n"));
    }
    Ok(Carried {
        content: (!names.is_empty()).then(|| format!("{HEADER}{lines}")),
        names,
    })
}

fn parse(text: &str) -> Vec<(&'static str, String)> {
    text.lines()
        .filter_map(|line| {
            let (name, value) = line.split_once('=')?;
            let name = NAMES.iter().find(|known| **known == name)?;
            Some((*name, value.to_string()))
        })
        .collect()
}

/// Not one already set and not empty, so a command run by hand keeps its own settings.
fn apply(text: &str, get: &impl Fn(&str) -> Option<String>, set: &mut impl FnMut(&str, &str)) {
    for (name, value) in parse(text) {
        if marfa_telemetry::environment::text(get, name).is_none() {
            set(name, &value);
        }
    }
}

/// Opened without following a symbolic link and without waiting, so a link or a named pipe in its place is refused and never blocks the watch.
fn read_private(path: &Path, owner: u32) -> Result<String, String> {
    let said = |why: &str| {
        format!(
            "the telemetry file {} {why}, so this run sends no reports",
            path.display()
        )
    };
    let not_private = || said("is not a file that only you can read");
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP) => not_private(),
            _ => said(&format!("cannot be read ({})", error.kind())),
        })?;
    let meta = file
        .metadata()
        .map_err(|error| said(&format!("cannot be read ({})", error.kind())))?;
    if !meta.is_file() || meta.uid() != owner || meta.mode() & 0o077 != 0 {
        return Err(not_private());
    }
    // Mode bits omit an access control entry, which can let another account
    // read or change the file.
    #[cfg(target_os = "macos")]
    match marfa_acl::content_reach(&file, meta.uid()) {
        Ok(reach) if !reach.itself => {}
        Ok(_) => {
            return Err(said(&format!(
                "can be read or changed by others through an access control entry (run {} on it)",
                marfa_acl::removal_command(false)
            )));
        }
        Err(error) => {
            return Err(said(&format!(
                "has an access control list that cannot be read ({})",
                error.kind()
            )));
        }
    }
    let mut text = String::new();
    file.read_to_string(&mut text)
        .map_err(|error| said(&format!("cannot be read ({})", error.kind())))?;
    Ok(text)
}

const READER: &str = "marfa folders watch";

fn load_with(
    command: &str,
    file: Option<std::ffi::OsString>,
    owner: u32,
    get: &impl Fn(&str) -> Option<String>,
    set: &mut impl FnMut(&str, &str),
) -> Result<(), String> {
    if command != READER {
        return Ok(());
    }
    let Some(path) = file.filter(|path| !path.is_empty()) else {
        return Ok(());
    };
    apply(&read_private(Path::new(&path), owner)?, get, set);
    Ok(())
}

/// Called in `main` before any thread starts and before the telemetry settings are read.
pub fn load(command: &str) {
    // SAFETY: `geteuid` cannot fail.
    let owner = unsafe { libc::geteuid() };
    let result = load_with(
        command,
        std::env::var_os(FILE_ENV),
        owner,
        &|name| std::env::var(name).ok(),
        // SAFETY: the process is still single-threaded at this point.
        &mut |name, value| unsafe { std::env::set_var(name, value) },
    );
    if let Err(said) = result {
        crate::errln!("marfa: {said}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn getter<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    }

    #[test]
    fn carries_what_is_set_and_nothing_for_the_rest() {
        let carried = carry(&getter(&[
            ("OTEL_EXPORTER_OTLP_HEADERS", "authorization=Bearer a=b"),
            ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://collector.invalid"),
            ("OTEL_SERVICE_NAME", "   "),
            ("UNRELATED", "x"),
        ]))
        .expect("carried");
        assert_eq!(
            carried.names,
            ["OTEL_EXPORTER_OTLP_ENDPOINT", "OTEL_EXPORTER_OTLP_HEADERS"]
        );
        let content = carried.content.expect("a file");
        assert!(content.contains("OTEL_EXPORTER_OTLP_ENDPOINT=http://collector.invalid\n"));
        assert!(!content.contains("OTEL_SERVICE_NAME"));
        assert!(!content.contains("UNRELATED"));
    }

    #[test]
    fn carries_none_with_no_file() {
        let carried = carry(&getter(&[])).expect("carried");
        assert_eq!(
            carried,
            Carried {
                names: vec![],
                content: None
            }
        );
    }

    #[test]
    fn refuses_a_value_a_line_cannot_hold() {
        assert_eq!(
            carry(&getter(&[(
                "OTEL_SERVICE_NAME",
                "a\nOTEL_SDK_DISABLED=true"
            )])),
            Err("OTEL_SERVICE_NAME")
        );
    }

    #[test]
    fn a_file_round_trips_and_never_overrides_what_is_set() {
        let content = carry(&getter(&[
            ("OTEL_EXPORTER_OTLP_HEADERS", "k=v=w"),
            ("OTEL_SERVICE_NAME", "from-file"),
        ]))
        .expect("carried")
        .content
        .expect("a file");
        let mut set = Vec::new();
        apply(
            &content,
            &getter(&[("OTEL_SERVICE_NAME", "by-hand")]),
            &mut |name, value| {
                set.push((name.to_string(), value.to_string()));
            },
        );
        assert_eq!(
            set,
            [(
                "OTEL_EXPORTER_OTLP_HEADERS".to_string(),
                "k=v=w".to_string()
            )]
        );
    }

    #[test]
    fn a_line_that_is_no_known_setting_is_ignored() {
        assert!(parse("# note\nPATH=/bin\nOTEL_UNKNOWN=1\nnoequals\n").is_empty());
    }

    #[test]
    fn names_every_setting_the_command_line_reads() {
        for source in [
            include_str!("settings.rs"),
            include_str!("otlp.rs"),
            include_str!("../telemetry.rs"),
        ] {
            for quoted in source.split('"').skip(1).step_by(2) {
                let setting = ["OTEL_", "MARFA_OTEL_"]
                    .iter()
                    .any(|prefix| quoted.starts_with(prefix))
                    && quoted.chars().all(|c| c.is_ascii_uppercase() || c == '_')
                    && !quoted.ends_with('_');
                assert!(
                    !setting || NAMES.contains(&quoted),
                    "{quoted} is not carried"
                );
            }
        }
    }

    fn scratch(name: &str) -> crate::scratch::Scratch {
        crate::scratch::scratch(&format!("marfa-carried-{name}-"))
    }

    fn mine() -> u32 {
        // SAFETY: `geteuid` cannot fail.
        unsafe { libc::geteuid() }
    }

    fn file_with(dir: &Path, mode: u32) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let path = dir.join("folder-watch.env");
        std::fs::write(&path, "OTEL_SERVICE_NAME=from-file\n").expect("write");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("mode");
        path
    }

    #[test]
    fn reads_a_regular_file_only_its_owner_can_read() {
        let dir = scratch("ok");
        let path = file_with(&dir, 0o600);
        assert_eq!(
            read_private(&path, mine()).as_deref(),
            Ok("OTEL_SERVICE_NAME=from-file\n")
        );
    }

    #[test]
    fn refuses_a_file_others_can_access() {
        for mode in [0o640, 0o604, 0o660, 0o644, 0o607] {
            let dir = scratch(&format!("mode{mode:o}"));
            let path = file_with(&dir, mode);
            let said = read_private(&path, mine()).expect_err("refused");
            assert!(said.contains("only you can read"), "{mode:o}: {said}");
            assert!(!said.contains("from-file"));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_access_control_entry_that_lets_others_read_or_write_refuses_the_file() {
        let chmod = |args: &[&str], path: &Path| {
            let status = std::process::Command::new("/bin/chmod")
                .args(args)
                .arg(path)
                .status()
                .expect("chmod");
            assert!(status.success(), "chmod {args:?}");
        };
        let dir = scratch("acl");
        let path = file_with(&dir, 0o600);
        let _unlock = marfa_acl::testing::unlocked_after(&path);
        assert!(read_private(&path, mine()).is_ok());
        for entry in ["everyone allow read", "everyone allow writesecurity"] {
            chmod(&["+a", entry], &path);
            let said = read_private(&path, mine()).expect_err(entry);
            assert!(said.contains("access control entry"), "{entry}: {said}");
            assert!(said.contains("chmod -N"), "{said}");
            assert!(said.contains(path.to_str().expect("utf8")), "{said}");
            assert!(!said.contains("from-file"), "{said}");
            chmod(&["-N"], &path);
            assert!(read_private(&path, mine()).is_ok(), "{entry} cleared");
        }
        chmod(&["+a", "everyone allow execute"], &path);
        assert!(read_private(&path, mine()).is_ok(), "execute alone");
        chmod(&["-N"], &path);
        chmod(&["+a", "everyone allow delete_child"], &path);
        assert!(read_private(&path, mine()).is_ok(), "delete_child alone");
    }

    #[test]
    fn refuses_a_file_another_user_owns() {
        let dir = scratch("owner");
        let path = file_with(&dir, 0o600);
        // Witness: the same file is read as its owner.
        assert!(read_private(&path, mine()).is_ok());
        let said = read_private(&path, mine().wrapping_add(1)).expect_err("refused");
        assert!(said.contains("only you can read"), "{said}");
    }

    #[test]
    fn refuses_a_symbolic_link_even_to_a_good_file() {
        let dir = scratch("link");
        let target = file_with(&dir, 0o600);
        let link = dir.join("link.env");
        std::os::unix::fs::symlink(&target, &link).expect("link");
        assert!(read_private(&target, mine()).is_ok());
        let said = read_private(&link, mine()).expect_err("refused");
        assert!(said.contains("only you can read"), "{said}");
    }

    #[test]
    fn refuses_what_is_no_regular_file_and_never_waits_on_it() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = scratch("fifo");
        let pipe = dir.join("pipe.env");
        let made = std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .expect("mkfifo");
        assert!(made.success());
        // Private, so that only the type is what refuses it.
        std::fs::set_permissions(&pipe, std::fs::Permissions::from_mode(0o600)).expect("mode");
        // A pipe with no writer would block a plain open for ever.
        let said = read_private(&pipe, mine()).expect_err("refused");
        assert!(said.contains("only you can read"), "{said}");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("mode");
        let said = read_private(&dir, mine()).expect_err("a directory is refused");
        assert!(said.contains("only you can read"), "{said}");
    }

    #[test]
    fn an_empty_setting_does_not_hold_off_the_file() {
        let mut set = Vec::new();
        apply(
            "OTEL_SERVICE_NAME=from-file\n",
            &getter(&[("OTEL_SERVICE_NAME", "  ")]),
            &mut |name, value| set.push((name.to_string(), value.to_string())),
        );
        assert_eq!(
            set,
            [("OTEL_SERVICE_NAME".to_string(), "from-file".to_string())]
        );
    }

    #[test]
    fn the_watch_gets_the_files_settings_and_no_other_command_reads_it() {
        let dir = scratch("reach");
        let path = file_with(&dir, 0o600);
        let reach = |command: &str| {
            let mut set = Vec::new();
            let result = load_with(
                command,
                Some(path.clone().into_os_string()),
                mine(),
                &getter(&[]),
                &mut |name, value| set.push((name.to_string(), value.to_string())),
            );
            (result, set)
        };
        let (result, set) = reach("marfa folders watch");
        assert_eq!(result, Ok(()));
        assert_eq!(
            set,
            [("OTEL_SERVICE_NAME".to_string(), "from-file".to_string())]
        );
        for command in [
            "marfa folders list",
            "marfa items list",
            "marfa folders autostart on",
        ] {
            assert_eq!(reach(command), (Ok(()), vec![]), "{command}");
        }
        let folder = scratch("reach-loose");
        let loose = file_with(&folder, 0o644);
        let mut set = Vec::new();
        let result = load_with(
            "marfa folders watch",
            Some(loose.into_os_string()),
            mine(),
            &getter(&[]),
            &mut |name, value| set.push((name.to_string(), value.to_string())),
        );
        assert!(result.is_err() && set.is_empty());
    }
}
