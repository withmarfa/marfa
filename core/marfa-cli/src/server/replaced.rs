//! The programs the install script replaced, which it keeps beside the new ones as
//! `.<program>.replaced` until `marfa server upgrade` has moved the install.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use marfa_rules::update_record::{
    self, ASK_LIMIT, MARFA, SERVER, release_of, served_release, sync_folder,
};

use super::{native, registered, shell_word};

pub(super) fn kept(programs: &Path, name: &str) -> PathBuf {
    programs.join(format!(".{name}.replaced"))
}

/// The programs kept in `programs`, `marfa-server` and `marfa` first, of those that are there.
fn kept_names(programs: &Path) -> Vec<String> {
    let mut others: Vec<String> = fs::read_dir(programs)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let live = name
                .strip_prefix('.')?
                .strip_suffix(".replaced")?
                .to_string();
            fs::symlink_metadata(programs.join(&live)).ok()?;
            Some(live)
        })
        .filter(|live| live != SERVER && live != MARFA)
        .collect();
    others.sort();
    [SERVER, MARFA]
        .iter()
        .map(|name| name.to_string())
        .filter(|name| fs::symlink_metadata(kept(programs, name)).is_ok())
        .chain(others)
        .collect()
}

/// The folder whose programs a service running `program` runs.
pub(super) fn programs_of(program: &Path) -> PathBuf {
    let real = fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
    real.parent().unwrap_or(&real).to_path_buf()
}

pub(super) enum PutBack {
    /// The install script kept no programs here.
    Absent,
    /// It kept them, and they stay where they are, for the reason given.
    Left(String),
    /// `marfa-server` and `marfa` are back; `left` says which other kept program could not be.
    Done { left: Vec<String> },
    /// `marfa-server` or `marfa` could not be put back, so the server will not start as it stands.
    Partly(String),
}

/// Puts back the programs `from` ran, which the install script kept in `programs`, for the
/// install in `dir`. Nothing is moved unless both kept programs are `from`'s and no other
/// install that runs the programs in `programs` has moved on from `from`.
pub(super) fn put_back(programs: &Path, dir: &Path, from: &str) -> PutBack {
    if [SERVER, MARFA]
        .iter()
        .all(|name| fs::symlink_metadata(kept(programs, name)).is_err())
    {
        return PutBack::Absent;
    }
    if let Some(why) = unusable(programs, dir, from) {
        return PutBack::Left(why);
    }
    for (at, name) in [SERVER, MARFA].iter().enumerate() {
        if let Err(error) = fs::rename(kept(programs, name), programs.join(name)) {
            let _ = sync_folder(programs);
            return PutBack::Partly(stopped(programs, from, name, &error, at == 0));
        }
    }
    let left = kept_names(programs)
        .into_iter()
        .filter_map(|name| {
            let path = kept(programs, &name);
            fs::rename(&path, programs.join(&name)).err().map(|error| {
                format!(
                    "{name} stays the one installed last, because {} could not be put back: {error}",
                    path.display()
                )
            })
        })
        .collect();
    let _ = sync_folder(programs);
    PutBack::Done { left }
}

fn unusable(programs: &Path, dir: &Path, from: &str) -> Option<String> {
    for name in [SERVER, MARFA] {
        let path = kept(programs, name);
        if !path.is_file() {
            return Some(format!("{} is missing", path.display()));
        }
        match release_of(&path, ASK_LIMIT) {
            Ok(release) if release == from => {}
            Ok(release) => {
                return Some(format!(
                    "{} is {release}, not {from}, the release that last ran on this install",
                    path.display()
                ));
            }
            Err(error) => return Some(error),
        }
    }
    let database = native::Layout::new(dir).database();
    match update_record::Folder::beside(&database).pending() {
        Ok(None) => {}
        Ok(Some(_)) => {
            return Some(
                "the server has an update of its own programs under way, which it finishes itself"
                    .into(),
            );
        }
        Err(error) => {
            return Some(format!(
                "the record of the server's own updates cannot be read: {error}"
            ));
        }
    }
    let installs: Vec<(PathBuf, PathBuf)> = registered::installs()
        .into_iter()
        .filter(|install| install.native)
        .map(|install| {
            let dir = fs::canonicalize(&install.dir).unwrap_or(install.dir);
            (dir, programs_of(&install.program))
        })
        .collect();
    let served = |dir: &Path| served_release(&native::Layout::new(dir).database()).ok()?;
    let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    moved_on(&real(programs), &real(dir), from, &installs, served)
}

/// Another install whose service runs the programs in `programs` and last served a release
/// other than `from`, or one that cannot be told, would be moved back by putting `from` back.
fn moved_on(
    programs: &Path,
    dir: &Path,
    from: &str,
    installs: &[(PathBuf, PathBuf)],
    served: impl Fn(&Path) -> Option<String>,
) -> Option<String> {
    installs
        .iter()
        .filter(|(other, runs)| runs == programs && other != dir)
        .find_map(|(other, _)| match served(other) {
            Some(release) if release == from => None,
            Some(release) => Some(format!(
                "the install in {} runs the same programs and last ran {release}",
                other.display()
            )),
            None => Some(format!(
                "the install in {} runs the same programs, and which release last ran on it cannot be told",
                other.display()
            )),
        })
}

fn stopped(programs: &Path, from: &str, name: &str, error: &io::Error, first: bool) -> String {
    let release = |name: &str| release_of(&programs.join(name), ASK_LIMIT);
    let left: Vec<PathBuf> = kept_names(programs)
        .iter()
        .map(|name| kept(programs, name))
        .collect();
    stopped_words(
        programs,
        from,
        &format!(
            "{} could not be put back: {error}",
            kept(programs, name).display()
        ),
        first,
        (release(SERVER), release(MARFA)),
        &left,
    )
}

fn stopped_words(
    programs: &Path,
    from: &str,
    failed: &str,
    first: bool,
    (server, marfa): (Result<String, String>, Result<String, String>),
    left: &[PathBuf],
) -> String {
    let say = |name: &str, release: &Result<String, String>| match release {
        Ok(release) => format!("{name} is {release}"),
        Err(error) => format!("{name} cannot be told: {error}"),
    };
    let moved = match first {
        true => "Nothing was moved".to_string(),
        false => format!("{SERVER} was put back"),
    };
    let mut text = format!(
        "{failed}. {moved}, so in {}, {} and {}.",
        programs.display(),
        say(SERVER, &server),
        say(MARFA, &marfa),
    );
    if server.as_deref() == Ok(from) && marfa.as_deref() == Ok(from) {
        return text;
    }
    text.push_str(&format!(
        " The server will not start until {SERVER} and {MARFA} are both {from}."
    ));
    let moves: Vec<String> = left
        .iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?;
            let live = name.strip_prefix('.')?.strip_suffix(".replaced")?;
            Some(format!(
                "`mv {} {}`",
                shell_word(path),
                shell_word(&programs.join(live))
            ))
        })
        .collect();
    if !moves.is_empty() {
        text.push_str(&format!(
            " To put back the rest of {from}'s programs, run {}.",
            moves.join(", then ")
        ));
    }
    text
}

/// Called once an upgrade has moved the install, when the kept programs can no longer be used.
pub(super) fn remove(programs: &Path) -> Vec<String> {
    kept_names(programs)
        .iter()
        .map(|name| kept(programs, name))
        .filter_map(|path| match fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                Some(format!("{} could not be removed: {error}", path.display()))
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installs(list: &[(&str, &str)]) -> Vec<(PathBuf, PathBuf)> {
        list.iter()
            .map(|(dir, programs)| (PathBuf::from(dir), PathBuf::from(programs)))
            .collect()
    }

    #[test]
    fn another_install_on_the_same_programs_that_moved_on_keeps_them() {
        let programs = Path::new("/opt/bin");
        let dir = Path::new("/srv/a");
        let served = |dir: &Path| match dir.to_str() {
            Some("/srv/b") => Some("0.0.2".to_string()),
            Some("/srv/c") => Some("0.0.1".to_string()),
            _ => None,
        };
        let all = installs(&[("/srv/a", "/opt/bin"), ("/srv/b", "/opt/bin")]);
        let why = moved_on(programs, dir, "0.0.1", &all, served).unwrap();
        assert!(
            why.contains("/srv/b") && why.contains("last ran 0.0.2"),
            "{why}"
        );

        let unknown = installs(&[("/srv/d", "/opt/bin")]);
        let why = moved_on(programs, dir, "0.0.1", &unknown, served).unwrap();
        assert!(why.contains("cannot be told"), "{why}");

        // Witness: installs that are on `from`, or run other programs, do not.
        let others = installs(&[
            ("/srv/a", "/opt/bin"),
            ("/srv/c", "/opt/bin"),
            ("/srv/b", "/usr/local/bin"),
            ("/srv/d", "/usr/local/bin"),
        ]);
        assert_eq!(moved_on(programs, dir, "0.0.1", &others, served), None);
    }

    #[test]
    fn a_put_back_that_stopped_part_way_names_each_program_and_the_moves_left() {
        let programs = Path::new("/opt/it's");
        let left = [kept(programs, MARFA), kept(programs, "tunnel")];
        let text = stopped_words(
            programs,
            "0.0.1",
            "/opt/it's/.marfa.replaced could not be put back: denied",
            false,
            (Ok("0.0.1".into()), Ok("0.0.2".into())),
            &left,
        );
        assert!(
            text.starts_with("/opt/it's/.marfa.replaced could not be put back: denied. marfa-server was put back, so in /opt/it's, marfa-server is 0.0.1 and marfa is 0.0.2."),
            "{text}"
        );
        assert!(
            text.contains("The server will not start until marfa-server and marfa are both 0.0.1."),
            "{text}"
        );
        assert!(
            text.contains(r"run `mv '/opt/it'\''s/.marfa.replaced' '/opt/it'\''s/marfa'`, then `mv '/opt/it'\''s/.tunnel.replaced' '/opt/it'\''s/tunnel'`."),
            "{text}"
        );

        let unknown = stopped_words(
            programs,
            "0.0.1",
            "failed",
            true,
            (Err("did not answer".into()), Ok("0.0.2".into())),
            &[],
        );
        assert!(
            unknown.contains("Nothing was moved, so in /opt/it's, marfa-server cannot be told: did not answer and marfa is 0.0.2.")
                && unknown.contains("will not start"),
            "{unknown}"
        );

        // Witness: when both are `from`, nothing more is asked of the owner.
        let both = stopped_words(
            programs,
            "0.0.1",
            "failed",
            false,
            (Ok("0.0.1".into()), Ok("0.0.1".into())),
            &left,
        );
        assert!(
            !both.contains("will not start") && !both.contains("mv "),
            "{both}"
        );
    }
}
