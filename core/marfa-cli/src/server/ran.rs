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

/// One install's programs that last ran, kept as `.<program>.ran.<install>` while a start is
/// kept aside as `.<program>.ran.<install>.<pid>`; an install's name has no dot.
#[derive(Clone)]
pub(super) struct Kept {
    programs: PathBuf,
    install: String,
}

impl Kept {
    pub(super) fn new(programs: PathBuf, install: &str) -> Kept {
        Kept {
            programs,
            install: install.to_string(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.programs.join(format!(".{name}.ran.{}", self.install))
    }

    fn aside(&self, name: &str, pid: u32) -> PathBuf {
        self.programs
            .join(format!(".{name}.ran.{}.{pid}", self.install))
    }

    fn names(&self) -> Vec<&'static str> {
        NAMES
            .into_iter()
            .filter(|name| fs::symlink_metadata(self.path(name)).is_ok())
            .collect()
    }

    fn absent(&self) -> bool {
        [SERVER, MARFA]
            .iter()
            .all(|name| fs::symlink_metadata(self.path(name)).is_err())
    }

    /// The files kept aside by a start of this install, with the process each belongs to.
    fn asides(&self) -> Vec<(PathBuf, u32)> {
        let Ok(entries) = fs::read_dir(&self.programs) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let pid = NAMES.iter().find_map(|program| {
                    name.strip_prefix(&format!(".{program}.ran.{}.", self.install))?
                        .parse::<u32>()
                        .ok()
                })?;
                Some((entry.path(), pid))
            })
            .collect()
    }

    fn sweep(&self) {
        for (path, pid) in self.asides() {
            if !alive(pid) {
                let _ = fs::remove_file(path);
            }
        }
    }

    /// Everything this install kept, and nothing another install in the folder kept.
    pub(super) fn remove(&self) -> io::Result<()> {
        let kept = NAMES.iter().map(|name| self.path(name));
        let asides = self.asides().into_iter().map(|(path, _)| path);
        for path in kept.chain(asides) {
            match fs::remove_file(&path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        sync_folder(&self.programs)
    }
}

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

pub(super) struct Keeping {
    kept: Kept,
    pid: u32,
    made: Vec<&'static str>,
    release: String,
    database: PathBuf,
    before: Option<Identity>,
}

pub(super) fn keep(
    kept: Kept,
    release: &str,
    database: &Path,
    link: impl Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<Keeping> {
    kept.sweep();
    let mut keeping = Keeping {
        kept,
        pid: std::process::id(),
        made: Vec::new(),
        release: release.to_string(),
        database: database.to_path_buf(),
        // Before the server starts, so a record it writes is told from one already there.
        before: identity(&release_record(database)),
    };
    for name in NAMES {
        let live = keeping.kept.programs.join(name);
        if name == CONNECTOR && !live.is_file() {
            continue;
        }
        keeping.made.push(name);
        keep_aside(&live, &keeping.kept.aside(name, keeping.pid), &link)?;
    }
    Ok(keeping)
}

impl Keeping {
    pub(super) fn release(&self) -> &str {
        &self.release
    }

    pub(super) fn ran(&self) -> bool {
        let now = identity(&release_record(&self.database));
        now.is_some()
            && now != self.before
            && served_release(&self.database).ok().flatten().as_deref() == Some(&self.release)
    }

    pub(super) fn promote(self) -> io::Result<()> {
        if !self.made.contains(&CONNECTOR) {
            match fs::remove_file(self.kept.path(CONNECTOR)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        for name in &self.made {
            fs::rename(self.kept.aside(name, self.pid), self.kept.path(name))?;
        }
        sync_folder(&self.kept.programs)
    }
}

impl Drop for Keeping {
    fn drop(&mut self) {
        for name in &self.made {
            let _ = fs::remove_file(self.kept.aside(name, self.pid));
        }
    }
}

pub(super) enum PutBack {
    Absent,
    Left(String),
    Done { left: Vec<String> },
    Partly(String),
}

pub(super) fn put_back(kept: &Kept, dir: &Path, from: &str) -> PutBack {
    put_back_if(kept, dir, from, || None)
}

pub(super) fn put_back_refused(
    kept: &Kept,
    dir: &Path,
    own: &str,
    opens: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(String, Vec<String>), PutBack> {
    if kept.absent() {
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
    let server = kept.path(SERVER);
    let done = put_back_if(kept, dir, &release, || {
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

fn put_back_if(
    kept: &Kept,
    dir: &Path,
    from: &str,
    check: impl FnOnce() -> Option<String>,
) -> PutBack {
    if kept.absent() {
        return PutBack::Absent;
    }
    if let Some(why) = unusable(kept, dir, from).or_else(check) {
        return PutBack::Left(why);
    }
    let programs = &kept.programs;
    for (at, name) in [SERVER, MARFA].iter().enumerate() {
        if let Err(error) = fs::rename(kept.path(name), programs.join(name)) {
            let _ = sync_folder(programs);
            return PutBack::Partly(stopped(kept, from, name, &error, at == 0));
        }
    }
    let left = kept
        .names()
        .into_iter()
        .filter_map(|name| {
            let path = kept.path(name);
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

fn unusable(kept: &Kept, dir: &Path, from: &str) -> Option<String> {
    for name in [SERVER, MARFA] {
        let path = kept.path(name);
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
    moved_on(&real(&kept.programs), &real(dir), from, &installs, served)
}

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

fn stopped(kept: &Kept, from: &str, name: &str, error: &io::Error, first: bool) -> String {
    let release = |name: &str| release_of(&kept.programs.join(name), ASK_LIMIT);
    stopped_words(
        kept,
        from,
        &format!(
            "{} could not be put back: {error}",
            kept.path(name).display()
        ),
        first,
        (release(SERVER), release(MARFA)),
        &kept.names(),
    )
}

fn stopped_words(
    kept: &Kept,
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
        kept.programs.display(),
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
                shell_word(&kept.path(name)),
                shell_word(&kept.programs.join(name))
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
        let programs = Kept::new(PathBuf::from("/opt/it's"), "marfa");
        let programs = &programs;
        let text = stopped_words(
            programs,
            "0.0.1",
            "/opt/it's/.marfa.ran.marfa could not be put back: denied",
            false,
            (Ok("0.0.1".into()), Ok("0.0.2".into())),
            &[MARFA, CONNECTOR],
        );
        assert!(
            text.starts_with("/opt/it's/.marfa.ran.marfa could not be put back: denied. marfa-server was put back, so in /opt/it's, marfa-server is 0.0.1 and marfa is 0.0.2."),
            "{text}"
        );
        assert!(
            text.contains("The server will not start until marfa-server and marfa are both 0.0.1."),
            "{text}"
        );
        assert!(
            text.contains(r"run `mv '/opt/it'\''s/.marfa.ran.marfa' '/opt/it'\''s/marfa'`, then `mv '/opt/it'\''s/.cloudflared.ran.marfa' '/opt/it'\''s/cloudflared'`."),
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
        kept: Kept,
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
            kept: Kept::new(programs.clone(), "marfa"),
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
        let keeping = keep(
            install.kept.clone(),
            "0.0.2",
            &install.database,
            |from, to| fs::hard_link(from, to),
        )
        .unwrap();
        // A record from before the start is not this start's.
        assert!(!keeping.ran(), "the witness: the record was there already");
        update_record::keep_served_release(&install.database, "0.0.2").unwrap();
        assert!(keeping.ran());
        keeping.promote().unwrap();
        assert_eq!(
            names(&install.programs),
            [".marfa-server.ran.marfa", ".marfa.ran.marfa"]
        );
        let same = |name: &str| {
            fs::metadata(install.programs.join(name)).unwrap().ino()
                == fs::metadata(install.kept.path(name)).unwrap().ino()
        };
        assert!(same(SERVER) && same(MARFA));
    }

    #[test]
    fn a_record_of_another_release_does_not_keep_the_start() {
        let install = install("0.0.2");
        let keeping = keep(
            install.kept.clone(),
            "0.0.2",
            &install.database,
            |from, to| fs::hard_link(from, to),
        )
        .unwrap();
        update_record::keep_served_release(&install.database, "0.0.1").unwrap();
        assert!(!keeping.ran());
        drop(keeping);
        assert_eq!(names(&install.programs), Vec::<String>::new());
    }

    #[test]
    fn a_folder_that_refuses_hard_links_gets_copies() {
        let install = install("0.0.2");
        let keeping = keep(install.kept.clone(), "0.0.2", &install.database, |_, _| {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        })
        .unwrap();
        keeping.promote().unwrap();
        let server = install.kept.path(SERVER);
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
        let gone = install.kept.aside(SERVER, 4_000_000_000);
        let live = install.kept.aside(MARFA, std::process::id());
        let others = Kept::new(install.programs.clone(), "other").aside(MARFA, 4_000_000_000);
        for path in [&gone, &live, &others] {
            fs::write(path, "").unwrap();
        }
        install.kept.sweep();
        assert!(!gone.exists());
        assert!(
            live.exists(),
            "the witness: a run that is alive keeps its links"
        );
        assert!(
            others.exists(),
            "another install's links are its own to sweep"
        );
    }

    #[test]
    fn installs_on_the_same_programs_keep_and_put_back_only_their_own() {
        let a = install("0.0.2");
        let b = Kept::new(a.programs.clone(), "b");
        let b_database = a.dir.join("b.db");
        let keep_as = |kept: &Kept, database: &Path| {
            let keeping = keep(kept.clone(), "0.0.2", database, |from, to| {
                fs::hard_link(from, to)
            })
            .unwrap();
            update_record::keep_served_release(database, "0.0.2").unwrap();
            assert!(keeping.ran());
            keeping.promote().unwrap();
        };
        keep_as(&a.kept, &a.database);
        keep_as(&b, &b_database);
        assert_eq!(
            names(&a.programs),
            [
                ".marfa-server.ran.b",
                ".marfa-server.ran.marfa",
                ".marfa.ran.b",
                ".marfa.ran.marfa"
            ]
        );

        for name in [SERVER, MARFA] {
            // A hard link to the live program until removed.
            fs::remove_file(a.kept.path(name)).unwrap();
            program(&a.kept.path(name), "0.0.1", name);
        }
        update_record::keep_served_release(&a.database, "0.0.1").unwrap();
        let (release, _) = put_back_refused(&a.kept, &a.dir, "0.0.2", |_| Ok(()))
            .ok()
            .unwrap();
        assert_eq!(release, "0.0.1");
        assert_eq!(names(&a.programs), [".marfa-server.ran.b", ".marfa.ran.b"]);
        assert_eq!(
            release_of(&b.path(SERVER), ASK_LIMIT).unwrap(),
            "0.0.2",
            "b's kept programs are the ones b ran"
        );
    }

    #[test]
    fn a_refused_start_puts_back_only_the_release_the_database_names_when_it_opens_it() {
        let set = |install: &Install, release: &str| {
            program(&install.kept.path(SERVER), release, SERVER);
            program(&install.kept.path(MARFA), release, MARFA);
        };
        let opens = |_: &Path| Ok(());
        let left = |done: Result<(String, Vec<String>), PutBack>| match done {
            Err(PutBack::Left(why)) => why,
            _ => panic!("the programs were not left"),
        };

        let one = install("0.0.2");
        let done = put_back_refused(&one.kept, &one.dir, "0.0.2", opens);
        assert!(matches!(done, Err(PutBack::Absent)));

        set(&one, "0.0.1");
        let why = left(put_back_refused(&one.kept, &one.dir, "0.0.2", opens));
        assert!(why.contains("does not exist"), "{why}");

        update_record::keep_served_release(&one.database, "0.0.0").unwrap();
        let why = left(put_back_refused(&one.kept, &one.dir, "0.0.2", opens));
        assert!(why.contains("is 0.0.1, not 0.0.0"), "{why}");

        update_record::keep_served_release(&one.database, "0.0.2").unwrap();
        let why = left(put_back_refused(&one.kept, &one.dir, "0.0.2", opens));
        assert!(why.contains("is the one that last ran"), "{why}");

        update_record::keep_served_release(&one.database, "0.0.1").unwrap();
        let why = left(put_back_refused(&one.kept, &one.dir, "0.0.2", |_| {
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
        let why = left(put_back_refused(&one.kept, &one.dir, "0.0.2", opens));
        assert!(why.contains("under way"), "{why}");
        record.clear_pending().unwrap();
        let live = |name: &str| release_of(&one.programs.join(name), ASK_LIMIT).unwrap();
        assert_eq!(live(SERVER), "0.0.2");

        // Witness: with every condition met, the programs are put back.
        let (release, left) = put_back_refused(&one.kept, &one.dir, "0.0.2", opens)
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
