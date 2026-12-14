//! A key file holds a server's address and a key for a watch with no signed-in person to unlock the keychain; the agent holds the file's path, never what is in it.

use std::io::Read as _;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use marfa_core::folder::Registry;

use crate::error::CliError;

const URL_NAME: &str = "MARFA_API_URL";
const KEY_NAME: &str = "MARFA_API_KEY";

const LIMIT: u64 = 16 * 1024;

pub struct KeyFile {
    pub url: String,
    pub key: String,
}

fn refuse(path: &Path, why: impl std::fmt::Display) -> CliError {
    CliError::Invalid(format!("the key file {}: {why}", path.display()))
}

/// Refused, with the reason and never a value, for a link, a file that is not the person's own, one others can read, or one that lacks either name.
pub fn read(path: &Path) -> Result<KeyFile, CliError> {
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        // A link could lead anywhere the person did not mean, and opening a
        // named pipe for reading would wait for a writer.
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP) => refuse(path, "is a link: name the file itself"),
            _ if error.kind() == std::io::ErrorKind::NotFound => refuse(path, "does not exist"),
            _ => refuse(path, format!("cannot be read: {error}")),
        })?;
    let meta = file
        .metadata()
        .map_err(|error| refuse(path, format!("cannot be read: {error}")))?;
    if !meta.is_file() {
        return Err(refuse(path, "is not a file"));
    }
    // SAFETY: `geteuid` cannot fail.
    if meta.uid() != unsafe { libc::geteuid() } {
        return Err(refuse(path, "belongs to another user"));
    }
    let mode = meta.mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(refuse(
            path,
            format!(
                "can be read by others (mode {mode:03o}): run `chmod 600 '{}'`",
                path.display()
            ),
        ));
    }
    // Mode bits omit an access control entry, which can let another account
    // read or change the key.
    #[cfg(target_os = "macos")]
    match marfa_acl::content_reach(&file, meta.uid()) {
        Ok(reach) if !reach.itself => {}
        Ok(_) => {
            return Err(refuse(
                path,
                format!(
                    "can be read or changed by others through an access control entry: run {} on '{}'",
                    marfa_acl::removal_command(false),
                    path.display()
                ),
            ));
        }
        Err(error) => {
            return Err(refuse(
                path,
                format!("has an access control list that cannot be read: {error}"),
            ));
        }
    }
    // A second name for the file may lie inside a folder, which no check of
    // this name can see.
    if meta.nlink() > 1 {
        return Err(refuse(path, "has more than one name (a hard link)"));
    }
    if meta.len() > LIMIT {
        return Err(refuse(path, "is larger than a key file can be"));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)
        .map_err(|_| refuse(path, "is not text"))?;
    let (mut url, mut key) = (None, None);
    for line in text.lines() {
        let line = line.trim();
        let line = line.strip_prefix("export ").map_or(line, str::trim_start);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let value = ['"', '\'']
            .iter()
            .find_map(|quote| value.strip_prefix(*quote)?.strip_suffix(*quote))
            .unwrap_or(value);
        match name.trim() {
            URL_NAME => url = Some(value.to_string()),
            KEY_NAME => key = Some(value.to_string()),
            _ => {}
        }
    }
    match (url.filter(|v| !v.is_empty()), key.filter(|v| !v.is_empty())) {
        (Some(url), Some(key)) => {
            // Said here, with no value in it, rather than by every folder the
            // watch opens.
            if marfa_core::http::origin_of(&url).is_err() {
                return Err(refuse(
                    path,
                    format!("has a {URL_NAME} that is not a server address"),
                ));
            }
            Ok(KeyFile { url, key })
        }
        (None, _) => Err(refuse(path, format!("has no {URL_NAME} line"))),
        (_, None) => Err(refuse(path, format!("has no {KEY_NAME} line"))),
    }
}

static ACTIVE: OnceLock<(PathBuf, Option<PathBuf>)> = OnceLock::new();

pub fn activate(path: &Path, dir: Option<&Path>) -> Result<(), CliError> {
    load(path, dir)?;
    let _ = ACTIVE.set((std::path::absolute(path)?, dir.map(Path::to_path_buf)));
    Ok(())
}

/// Read each time a folder is opened, so a rotated key is the one used, and a file that has since become unsafe, or lies inside a folder added since, is refused for that folder alone.
pub fn active() -> Option<Result<KeyFile, CliError>> {
    let (path, dir) = ACTIVE.get()?;
    Some(load(path, dir.as_deref()))
}

fn load(path: &Path, dir: Option<&Path>) -> Result<KeyFile, CliError> {
    let path = placed(path, dir)?;
    read(&path)
}

/// Refused inside a folder the registry lists or inside `also`, because the watch would send the key to the server as a file of that folder.
pub fn placed(path: &Path, also: Option<&Path>) -> Result<PathBuf, CliError> {
    let absolute = std::path::absolute(path)?;
    let real = std::fs::canonicalize(&absolute).unwrap_or_else(|_| absolute.clone());
    let mut folders: Vec<PathBuf> = also.map(Path::to_path_buf).into_iter().collect();
    if let Some(registry) = Registry::located() {
        // `read` lists what the file says and rewrites nothing; `folders`
        // would drop from the file an entry whose directory is gone.
        let listed = registry.read().ok().flatten().unwrap_or_default();
        folders.extend(listed.into_iter().map(|folder| folder.dir));
    }
    for folder in folders {
        let dir = std::fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone());
        if real.starts_with(&dir) {
            return Err(refuse(
                &absolute,
                format!(
                    "lies inside the folder {}, which the watch would send to the server: keep it outside every folder",
                    folder.display()
                ),
            ));
        }
    }
    Ok(absolute)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn scratch() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("marfa-keyfile-")
            .tempdir()
            .unwrap()
    }

    fn file(dir: &std::path::Path, name: &str, mode: u32, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    fn said(error: CliError) -> String {
        match error {
            CliError::Invalid(said) => said,
            other => panic!("not an invalid: {other:?}"),
        }
    }

    #[test]
    fn the_address_and_key_are_read_from_lines_with_comments_quotes_and_export() {
        let dir = scratch();
        let path = file(
            dir.path(),
            "good",
            0o600,
            "# for the folder\nexport MARFA_API_URL=\"https://marfa.example\"\nMARFA_API_KEY='marfa_k_secret'\nOTHER=x\n",
        );
        let read = read(&path).unwrap();
        assert_eq!(read.url, "https://marfa.example");
        assert_eq!(read.key, "marfa_k_secret");
        // Stricter than owner-only is fine.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
        assert!(super::read(&path).is_ok());
    }

    #[test]
    fn a_file_others_can_read_is_refused_by_its_mode_and_never_shows_the_key() {
        let dir = scratch();
        for mode in [0o640, 0o604, 0o644, 0o660] {
            let path = file(
                dir.path(),
                "loose",
                mode,
                "MARFA_API_URL=https://m.example\nMARFA_API_KEY=marfa_k_secret\n",
            );
            let said = said(read(&path).err().unwrap());
            assert!(said.contains("can be read by others"), "{mode:o}: {said}");
            assert!(said.contains("chmod 600"), "{said}");
            assert!(!said.contains("marfa_k_secret"), "{said}");
        }
        // The witness: owner-only is read.
        let path = file(
            dir.path(),
            "loose",
            0o600,
            "MARFA_API_URL=https://m.example\nMARFA_API_KEY=marfa_k_secret\n",
        );
        assert!(read(&path).is_ok());
    }

    #[test]
    fn a_link_a_missing_file_and_a_file_lacking_a_name_are_refused() {
        let dir = scratch();
        let real = file(
            dir.path(),
            "real",
            0o600,
            "MARFA_API_URL=https://m.example\nMARFA_API_KEY=k\n",
        );
        let link = real.with_file_name("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(said(read(&link).err().unwrap()).contains("is a link"));
        assert!(
            said(read(&real.with_file_name("absent")).err().unwrap()).contains("does not exist")
        );
        let no_key = file(
            dir.path(),
            "nokey",
            0o600,
            "MARFA_API_URL=https://m.example\n",
        );
        assert!(said(read(&no_key).err().unwrap()).contains("no MARFA_API_KEY line"));
        let no_url = file(
            dir.path(),
            "nourl",
            0o600,
            "MARFA_API_KEY=k\nMARFA_API_URL=\n",
        );
        assert!(said(read(&no_url).err().unwrap()).contains("no MARFA_API_URL line"));
    }

    #[test]
    fn a_hard_link_a_named_pipe_and_an_address_that_is_no_server_are_refused() {
        let dir = scratch();
        let real = file(
            dir.path(),
            "linked",
            0o600,
            "MARFA_API_URL=https://m.example\nMARFA_API_KEY=k\n",
        );
        let second = real.with_file_name("linked-again");
        let _ = std::fs::remove_file(&second);
        std::fs::hard_link(&real, &second).unwrap();
        assert!(said(read(&real).err().unwrap()).contains("hard link"));
        std::fs::remove_file(&second).unwrap();
        // The witness: with one name it is read.
        assert!(read(&real).is_ok());

        let pipe = real.with_file_name("pipe");
        let _ = std::fs::remove_file(&pipe);
        let c = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: `c` is a valid C string.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        // It returns at once instead of waiting for a writer.
        assert!(said(read(&pipe).err().unwrap()).contains("is not a file"));

        let bad = file(
            dir.path(),
            "badurl",
            0o600,
            "MARFA_API_URL=not a url\nMARFA_API_KEY=secret-k\n",
        );
        let said = said(read(&bad).err().unwrap());
        assert!(said.contains("not a server address"), "{said}");
        assert!(
            !said.contains("not a url") && !said.contains("secret-k"),
            "{said}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_access_control_entry_that_lets_others_read_or_write_refuses_the_file() {
        let chmod = |args: &[&str], path: &std::path::Path| {
            let status = std::process::Command::new("/bin/chmod")
                .args(args)
                .arg(path)
                .status()
                .unwrap();
            assert!(status.success(), "chmod {args:?}");
        };
        let dir = scratch();
        let text = "MARFA_API_URL=https://m.example\nMARFA_API_KEY=marfa_k_secret\n";
        let path = file(dir.path(), "acl", 0o600, text);
        let _unlock = marfa_acl::testing::unlocked_after(&path);
        assert!(read(&path).is_ok());
        for entry in [
            "everyone allow read",
            "everyone allow write",
            "everyone allow append",
            "everyone allow delete",
            "everyone allow writesecurity",
        ] {
            chmod(&["+a", entry], &path);
            let said = said(read(&path).err().unwrap_or_else(|| panic!("{entry}")));
            assert!(said.contains("access control entry"), "{entry}: {said}");
            assert!(said.contains("chmod -N"), "{said}");
            assert!(said.contains(path.to_str().unwrap()), "{said}");
            assert!(
                !said.contains("marfa_k_secret") && !said.contains("m.example"),
                "{said}"
            );
            chmod(&["-N"], &path);
            assert!(read(&path).is_ok(), "{entry} cleared");
        }
        for entry in [
            "everyone allow execute",
            "everyone allow readattr,readsecurity",
            "everyone allow delete_child",
        ] {
            chmod(&["+a", entry], &path);
            assert!(read(&path).is_ok(), "{entry}");
            chmod(&["-N"], &path);
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
        assert!(read(&path).is_ok());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_inherited_execute_entry_from_the_folder_leaves_the_file_readable() {
        let dir = scratch();
        let status = std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone allow execute,file_inherit,only_inherit"])
            .arg(dir.path())
            .status()
            .unwrap();
        assert!(status.success());
        let _unlock = marfa_acl::testing::unlocked_after(dir.path());
        let path = file(
            dir.path(),
            "key",
            0o600,
            "MARFA_API_URL=https://m.example\nMARFA_API_KEY=k\n",
        );
        assert!(read(&path).is_ok());
    }

    #[test]
    fn a_path_with_a_space_is_quoted_in_the_advice() {
        let dir = scratch();
        let path = file(
            dir.path(),
            "with space",
            0o644,
            "MARFA_API_URL=https://m.example\nMARFA_API_KEY=k\n",
        );
        let said = said(read(&path).err().unwrap());
        assert!(said.contains("chmod 600 '"), "{said}");
    }
}
