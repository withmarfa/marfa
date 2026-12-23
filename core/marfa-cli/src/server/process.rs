use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

/// A server that `marfa server run` started, known by its start as well as its ID, which the system gives to another program once it has ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Server {
    pub id: u32,
    began: (u64, u64),
}

impl Server {
    fn with_id(id: libc::pid_t) -> Option<Server> {
        Some(Server {
            id: u32::try_from(id).ok()?,
            began: system::began(id)?,
        })
    }

    pub fn runs(&self) -> bool {
        Server::with_id(self.id as libc::pid_t) == Some(*self)
    }

    /// Reads the process again first, so that no other program is sent the signal.
    pub fn ask_to_end(&self, dir: &Path) {
        let id = self.id as libc::pid_t;
        if system::is_server_of(id, dir) && self.runs() {
            // SAFETY: `kill` takes no pointer.
            unsafe { libc::kill(id, libc::SIGTERM) };
        }
    }
}

/// The server of the install in `dir`, whichever process is its parent now. systemd ends every process of its unit, so only macOS needs this.
pub fn server_of(dir: &Path) -> Option<Server> {
    system::processes()
        .into_iter()
        .filter(|id| system::is_server_of(*id, dir))
        .find_map(Server::with_id)
}

/// Whether a process began before the file now at `path` was put there.
pub fn began_before(id: u32, path: &Path) -> bool {
    let (Some((seconds, micros)), Ok(file)) =
        (system::began(id as libc::pid_t), std::fs::metadata(path))
    else {
        return false;
    };
    // A rename sets the change time. The time of the last write may be the copied file's own.
    (seconds as i64, micros as i64) < (file.ctime(), file.ctime_nsec() / 1000)
}

/// The process a launcher started.
pub fn child_of(parent: u32) -> Option<u32> {
    system::processes()
        .into_iter()
        .find(|id| system::is_child_of(*id, parent))
        .and_then(|id| u32::try_from(id).ok())
}

#[cfg(target_os = "macos")]
mod system {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use marfa_rules::environment::INSTALL_DIR;
    use marfa_rules::update_record::SERVER;

    pub fn processes() -> Vec<libc::pid_t> {
        // SAFETY: a null buffer asks only for the count.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        // Others may start between the two calls.
        let mut ids: Vec<libc::pid_t> = vec![0; usize::try_from(count).unwrap_or(0) + 64];
        // SAFETY: the buffer is as long as it is said to be.
        let listed = unsafe {
            libc::proc_listallpids(
                ids.as_mut_ptr().cast(),
                std::mem::size_of_val(ids.as_slice()) as libc::c_int,
            )
        };
        ids.truncate(usize::try_from(listed).unwrap_or(0));
        ids
    }

    pub fn began(id: libc::pid_t) -> Option<(u64, u64)> {
        about(id).map(|info| (info.pbi_start_tvsec, info.pbi_start_tvusec))
    }

    pub fn is_child_of(id: libc::pid_t, parent: u32) -> bool {
        about(id).is_some_and(|info| info.pbi_ppid == parent)
    }

    fn about(id: libc::pid_t) -> Option<libc::proc_bsdinfo> {
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: every field is an integer or an array of them, for which zero is valid.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        // SAFETY: the buffer is as long as it is said to be.
        let read = unsafe {
            libc::proc_pidinfo(id, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size)
        };
        (read == size).then_some(info)
    }

    /// The program's path, its arguments and its environment, as the kernel lays them out: a count of the arguments, then each string with a zero byte after it. Another account's process, and one of the system's own programs, answer nothing or no environment.
    fn started_with(id: libc::pid_t) -> Option<Vec<u8>> {
        let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, id];
        let mut size: libc::size_t = 0;
        let mut ask = |buffer: *mut libc::c_void, size: &mut libc::size_t| {
            // SAFETY: `name` holds the three parts it is said to, and `buffer` is null or `size` long.
            unsafe { libc::sysctl(name.as_mut_ptr(), 3, buffer, size, std::ptr::null_mut(), 0) }
        };
        if ask(std::ptr::null_mut(), &mut size) != 0 {
            return None;
        }
        let mut held = vec![0u8; size];
        if ask(held.as_mut_ptr().cast(), &mut size) != 0 {
            return None;
        }
        held.truncate(size);
        Some(held)
    }

    pub fn is_server_of(id: libc::pid_t, dir: &Path) -> bool {
        started_with(id).is_some_and(|held| names_server_of(&held, dir))
    }

    // The path the program was started by is read, because macOS names a running program by the
    // newest of its hard links, such as the one `ran` keeps.
    pub(super) fn names_server_of(held: &[u8], dir: &Path) -> bool {
        let Some((count, rest)) = held.split_first_chunk::<4>() else {
            return false;
        };
        let arguments = usize::try_from(i32::from_ne_bytes(*count)).unwrap_or(0);
        let mut parts = rest.split(|byte| *byte == 0);
        let program = parts.next().unwrap_or_default();
        if Path::new(OsStr::from_bytes(program)).file_name() != Some(OsStr::new(SERVER)) {
            return false;
        }
        // `marfa server run` gives its server no arguments; a run with some only answers a question, such as `--can-open`.
        if arguments != 1 {
            return false;
        }
        let wanted = [INSTALL_DIR.as_bytes(), b"=", dir.as_os_str().as_bytes()].concat();
        parts
            .skip_while(|part| part.is_empty())
            .skip(arguments)
            .any(|part| part == wanted)
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use std::path::Path;

    pub fn processes() -> Vec<libc::pid_t> {
        Vec::new()
    }

    pub fn began(_id: libc::pid_t) -> Option<(u64, u64)> {
        None
    }

    pub fn is_child_of(_id: libc::pid_t, _parent: u32) -> bool {
        false
    }

    pub fn is_server_of(_id: libc::pid_t, _dir: &Path) -> bool {
        false
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn held(program: &str, arguments: &[&str], environment: &[&str]) -> Vec<u8> {
        let mut held = (arguments.len() as i32).to_ne_bytes().to_vec();
        held.extend(program.as_bytes());
        held.extend([0; 5]);
        for part in arguments.iter().chain(environment) {
            held.extend(part.as_bytes());
            held.push(0);
        }
        held
    }

    #[test]
    fn a_server_is_known_by_its_program_and_the_install_in_its_environment() {
        let dir = Path::new("/srv/marfa");
        let program = "/opt/bin/marfa-server";
        let set = "MARFA_INSTALL_DIR=/srv/marfa";
        let is = |held: &[u8]| system::names_server_of(held, dir);
        assert!(is(&held(program, &[program], &["HOME=/x", set])));
        for (program, arguments, environment) in [
            ("/opt/bin/marfa", vec!["marfa"], vec![set]),
            (program, vec![program, set], vec!["HOME=/x"]),
            (
                program,
                vec![program, "--can-open", "/srv/marfa/data/marfa.db"],
                vec![set],
            ),
            (
                program,
                vec![program],
                vec!["MARFA_INSTALL_DIR=/srv/marfa2"],
            ),
            (program, vec![program], vec![]),
        ] {
            assert!(
                !is(&held(program, &arguments, &environment)),
                "{program} {arguments:?} {environment:?}"
            );
        }
        assert!(!is(&[]) && !is(&[1, 0, 0, 0]));
    }

    #[test]
    fn a_process_id_given_to_another_program_is_not_the_server() {
        let own = Server::with_id(std::process::id() as libc::pid_t).unwrap();
        assert!(own.runs(), "the witness");
        let earlier = Server {
            began: (own.began.0 - 1, own.began.1),
            ..own
        };
        assert!(!earlier.runs());
    }
}
