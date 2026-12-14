//! The programs that last ran on an install, which its `marfa server run` keeps beside them as
//! `.<program>.ran` once their release has named itself beside the database.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use marfa_rules::update_record::{
    self, ASK_LIMIT, MARFA, SERVER, keep_aside, release_of, release_record, served_release,
    sync_folder,
};

use super::{native, registered, shell_word};

const CONNECTOR: &str = "cloudflared";

const NAMES: [&str; 3] = [SERVER, MARFA, CONNECTOR];

pub(super) fn kept(programs: &Path, name: &str) -> PathBuf {
    programs.join(format!(".{name}.ran"))
}

fn aside(programs: &Path, name: &str, pid: u32) -> PathBuf {
    programs.join(format!(".{name}.ran.{pid}"))
}

/// The programs kept in `programs`, `marfa-server` and `marfa` first, of those that are there.
fn kept_names(programs: &Path) -> Vec<&'static str> {
    NAMES
        .into_iter()
        .filter(|name| fs::symlink_metadata(kept(programs, name)).is_ok())
        .collect()
}

/// The folder whose programs a service running `program` runs.
pub(super) fn programs_of(program: &Path) -> PathBuf {
    let real = fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
    real.parent().unwrap_or(&real).to_path_buf()
}

type Identity = (u64, u64, i64, i64);

fn identity(path: &Path) -> Option<Identity> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.dev(), meta.ino(), meta.mtime(), meta.mtime_nsec()))
}

fn alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only asks whether the process exists.
    let sent = unsafe { libc::kill(pid, 0) };
    sent == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// Links a `marfa server run` that ended without its own clean-up left behind.
fn sweep(programs: &Path) {
    let Ok(entries) = fs::read_dir(programs) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(pid) = NAMES.iter().find_map(|program| {
            name.strip_prefix(&format!(".{program}.ran."))?
                .parse::<u32>()
                .ok()
        }) else {
            continue;
        };
        if !alive(pid) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// The programs of one start, linked aside until its release names itself beside the database.
pub(super) struct Keeping {
    programs: PathBuf,
    pid: u32,
    made: Vec<&'static str>,
    release: String,
    database: PathBuf,
    before: Option<Identity>,
}

/// Links the programs in `programs`, which are `release`'s, aside for the start about to run
/// on `database`. `link` stands in for a hard link in tests.
pub(super) fn keep(
    programs: &Path,
    release: &str,
    database: &Path,
    link: impl Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<Keeping> {
    sweep(programs);
    let mut keeping = Keeping {
        programs: programs.to_path_buf(),
        pid: std::process::id(),
        made: Vec::new(),
        release: release.to_string(),
        database: database.to_path_buf(),
        // Before the server starts, so a record it writes is told from one already there.
        before: identity(&release_record(database)),
    };
    for name in NAMES {
        let live = programs.join(name);
        if name == CONNECTOR && !live.is_file() {
            continue;
        }
        keeping.made.push(name);
        keep_aside(&live, &aside(programs, name, keeping.pid), &link)?;
    }
    Ok(keeping)
}

impl Keeping {
    pub(super) fn release(&self) -> &str {
        &self.release
    }

    /// Whether the release record was written since the start and names this start's release.
    pub(super) fn ran(&self) -> bool {
        let now = identity(&release_record(&self.database));
        now.is_some()
            && now != self.before
            && served_release(&self.database).ok().flatten().as_deref() == Some(&self.release)
    }

    /// Makes the programs of this start the ones that last ran.
    pub(super) fn promote(self) -> io::Result<()> {
        if !self.made.contains(&CONNECTOR) {
            match fs::remove_file(kept(&self.programs, CONNECTOR)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        for name in &self.made {
            fs::rename(
                aside(&self.programs, name, self.pid),
                kept(&self.programs, name),
            )?;
        }
        sync_folder(&self.programs)
    }
}

impl Drop for Keeping {
    fn drop(&mut self) {
        for name in &self.made {
            let _ = fs::remove_file(aside(&self.programs, name, self.pid));
        }
    }
}

pub(super) enum PutBack {
    /// No programs are kept here.
    Absent,
    /// They are kept, and they stay where they are, for the reason given.
    Left(String),
    /// `marfa-server` and `marfa` are back; `left` says which other kept program could not be.
    Done { left: Vec<String> },
    /// `marfa-server` or `marfa` could not be put back, so the server will not start as it stands.
    Partly(String),
}

/// Puts back the programs `from` ran, kept in `programs`, for the install in `dir`. Nothing is
/// moved unless both kept programs are `from`'s and no other install that runs the programs in
/// `programs` has moved on from `from`.
pub(super) fn put_back(programs: &Path, dir: &Path, from: &str) -> PutBack {
    put_back_if(programs, dir, from, || None)
}

/// Puts back the programs that last ran on the install in `dir` after a release refused its
/// database, when the release the database names is not `own` and `opens` says its kept
/// `marfa-server` opens the database. Gives that release and what of the rest stayed, or what
/// became of the programs when they were not put back.
pub(super) fn put_back_refused(
    programs: &Path,
    dir: &Path,
    own: &str,
    opens: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(String, Vec<String>), PutBack> {
    if absent(programs) {
        return Err(PutBack::Absent);
    }
    let database = native::Layout::new(dir).database();
    let release = match served_release(&database) {
        Ok(Some(release)) => release,
        Ok(None) => {
            return Err(PutBack::Left(format!(
                "{} does not exist, so the release that last ran on this install cannot be told",
                release_record(&database).display()
            )));
        }
        Err(error) => {
            return Err(PutBack::Left(format!(
                "{} cannot be read: {error}",
                release_record(&database).display()
            )));
        }
    };
    if release == own {
        return Err(PutBack::Left(format!(
            "{own}, the release that refused, is the one that last ran on this install"
        )));
    }
    let server = kept(programs, SERVER);
    let done = put_back_if(programs, dir, &release, || {
        opens(&server).err().map(|why| {
            format!(
                "{release}'s {SERVER}, kept as {}, will not open the database: {why}",
                server.display()
            )
        })
    });
    match done {
        PutBack::Done { left } => Ok((release, left)),
        other => Err(other),
    }
}

fn absent(programs: &Path) -> bool {
    [SERVER, MARFA]
        .iter()
        .all(|name| fs::symlink_metadata(kept(programs, name)).is_err())
}

fn put_back_if(
    programs: &Path,
    dir: &Path,
    from: &str,
    check: impl FnOnce() -> Option<String>,
) -> PutBack {
    if absent(programs) {
        return PutBack::Absent;
    }
    if let Some(why) = unusable(programs, dir, from).or_else(check) {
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
            let path = kept(programs, name);
            fs::rename(&path, programs.join(name)).err().map(|error| {
                format!(
                    "{name} stays as it was, because {} could not be put back: {error}",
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
    let left: Vec<&str> = kept_names(programs);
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
    left: &[&str],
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
        .map(|name| {
            format!(
                "`mv {} {}`",
                shell_word(&kept(programs, name)),
                shell_word(&programs.join(name))
            )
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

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
        let text = stopped_words(
            programs,
            "0.0.1",
            "/opt/it's/.marfa.ran could not be put back: denied",
            false,
            (Ok("0.0.1".into()), Ok("0.0.2".into())),
            &[MARFA, CONNECTOR],
        );
        assert!(
            text.starts_with("/opt/it's/.marfa.ran could not be put back: denied. marfa-server was put back, so in /opt/it's, marfa-server is 0.0.1 and marfa is 0.0.2."),
            "{text}"
        );
        assert!(
            text.contains("The server will not start until marfa-server and marfa are both 0.0.1."),
            "{text}"
        );
        assert!(
            text.contains(r"run `mv '/opt/it'\''s/.marfa.ran' '/opt/it'\''s/marfa'`, then `mv '/opt/it'\''s/.cloudflared.ran' '/opt/it'\''s/cloudflared'`."),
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
            &[MARFA],
        );
        assert!(
            !both.contains("will not start") && !both.contains("mv "),
            "{both}"
        );
    }

    fn program(path: &Path, release: &str, name: &str) {
        fs::write(path, format!("#!/bin/sh\necho '{name} {release}'\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    struct Install {
        _root: tempfile::TempDir,
        programs: PathBuf,
        dir: PathBuf,
        database: PathBuf,
    }

    fn install(live: &str) -> Install {
        let root = tempfile::tempdir().unwrap();
        let programs = root.path().join("bin");
        let dir = root.path().join("install");
        fs::create_dir_all(&programs).unwrap();
        fs::create_dir_all(dir.join("data")).unwrap();
        program(&programs.join(SERVER), live, SERVER);
        program(&programs.join(MARFA), live, MARFA);
        let database = native::Layout::new(&dir).database();
        Install {
            programs,
            dir,
            database,
            _root: root,
        }
    }

    fn names(programs: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(programs)
            .unwrap()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.contains(".ran"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_start_is_kept_once_its_release_names_itself_after_the_start() {
        let install = install("0.0.2");
        update_record::keep_served_release(&install.database, "0.0.2").unwrap();
        let keeping = keep(&install.programs, "0.0.2", &install.database, |from, to| {
            fs::hard_link(from, to)
        })
        .unwrap();
        // A record from before the start is not this start's.
        assert!(!keeping.ran(), "the witness: the record was there already");
        update_record::keep_served_release(&install.database, "0.0.2").unwrap();
        assert!(keeping.ran());
        keeping.promote().unwrap();
        assert_eq!(
            names(&install.programs),
            [".marfa-server.ran", ".marfa.ran"]
        );
        let same = |name: &str| {
            fs::metadata(install.programs.join(name)).unwrap().ino()
                == fs::metadata(kept(&install.programs, name)).unwrap().ino()
        };
        assert!(same(SERVER) && same(MARFA));
    }

    #[test]
    fn a_record_of_another_release_does_not_keep_the_start() {
        let install = install("0.0.2");
        let keeping = keep(&install.programs, "0.0.2", &install.database, |from, to| {
            fs::hard_link(from, to)
        })
        .unwrap();
        update_record::keep_served_release(&install.database, "0.0.1").unwrap();
        assert!(!keeping.ran());
        drop(keeping);
        assert_eq!(names(&install.programs), Vec::<String>::new());
    }

    #[test]
    fn a_folder_that_refuses_hard_links_gets_copies() {
        let install = install("0.0.2");
        let keeping = keep(&install.programs, "0.0.2", &install.database, |_, _| {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        })
        .unwrap();
        keeping.promote().unwrap();
        let server = kept(&install.programs, SERVER);
        let meta = fs::metadata(&server).unwrap();
        assert_ne!(
            meta.ino(),
            fs::metadata(install.programs.join(SERVER)).unwrap().ino()
        );
        assert_eq!(meta.permissions().mode() & 0o777, 0o755);
        assert_eq!(release_of(&server, ASK_LIMIT).unwrap(), "0.0.2");
    }

    #[test]
    fn links_of_a_run_that_is_gone_are_swept_and_a_live_ones_stay() {
        let install = install("0.0.2");
        // No process has this ID: it is above every system's limit.
        let gone = install.programs.join(".marfa.ran.4000000000");
        let live = aside(&install.programs, MARFA, std::process::id());
        fs::write(&gone, "").unwrap();
        fs::write(&live, "").unwrap();
        sweep(&install.programs);
        assert!(!gone.exists());
        assert!(
            live.exists(),
            "the witness: a run that is alive keeps its links"
        );
    }

    #[test]
    fn a_refused_start_puts_back_only_the_release_the_database_names_when_it_opens_it() {
        let set = |install: &Install, release: &str| {
            program(&kept(&install.programs, SERVER), release, SERVER);
            program(&kept(&install.programs, MARFA), release, MARFA);
        };
        let opens = |_: &Path| Ok(());
        let left = |done: Result<(String, Vec<String>), PutBack>| match done {
            Err(PutBack::Left(why)) => why,
            _ => panic!("the programs were not left"),
        };

        let one = install("0.0.2");
        let done = put_back_refused(&one.programs, &one.dir, "0.0.2", opens);
        assert!(matches!(done, Err(PutBack::Absent)));

        set(&one, "0.0.1");
        let why = left(put_back_refused(&one.programs, &one.dir, "0.0.2", opens));
        assert!(why.contains("does not exist"), "{why}");

        update_record::keep_served_release(&one.database, "0.0.0").unwrap();
        let why = left(put_back_refused(&one.programs, &one.dir, "0.0.2", opens));
        assert!(why.contains("is 0.0.1, not 0.0.0"), "{why}");

        update_record::keep_served_release(&one.database, "0.0.2").unwrap();
        let why = left(put_back_refused(&one.programs, &one.dir, "0.0.2", opens));
        assert!(why.contains("is the one that last ran"), "{why}");

        update_record::keep_served_release(&one.database, "0.0.1").unwrap();
        let why = left(put_back_refused(&one.programs, &one.dir, "0.0.2", |_| {
            Err("the schema is newer".into())
        }));
        assert!(
            why.contains("will not open the database: the schema is newer"),
            "{why}"
        );

        let pending = update_record::Pending {
            from: "0.0.1".into(),
            to: "0.0.3".into(),
            schema: None,
            starts: 0,
            programs: one.programs.clone(),
            attempt: None,
            limit_ended: None,
        };
        let record = update_record::Folder::beside(&one.database);
        record.keep_pending(&pending).unwrap();
        let why = left(put_back_refused(&one.programs, &one.dir, "0.0.2", opens));
        assert!(why.contains("under way"), "{why}");
        record.clear_pending().unwrap();
        let live = |name: &str| release_of(&one.programs.join(name), ASK_LIMIT).unwrap();
        assert_eq!(live(SERVER), "0.0.2");

        // Witness: with every condition met, the programs are put back.
        let (release, left) = put_back_refused(&one.programs, &one.dir, "0.0.2", opens)
            .ok()
            .unwrap();
        assert_eq!((release.as_str(), left.len()), ("0.0.1", 0));
        assert_eq!(
            (live(SERVER), live(MARFA)),
            ("0.0.1".into(), "0.0.1".into())
        );
        assert_eq!(names(&one.programs), Vec::<String>::new());
    }
}
