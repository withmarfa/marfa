#[cfg(not(debug_assertions))]
pub(crate) use absent::*;
#[cfg(debug_assertions)]
pub(crate) use injected::*;

#[cfg(debug_assertions)]
mod injected {
    use crate::CoreError;
    use crate::directory::{Directory, Mode, OFlags};
    use std::io::{self, Write};
    use std::path::{Path, PathBuf};

    pub(crate) fn refuse_sync(target: &Path) -> io::Result<()> {
        if named_for(target, "sync-failure") {
            return Err(io::Error::other("sync refused by fixture"));
        }
        Ok(())
    }

    pub(crate) fn refuse_discard(name: &Path) -> io::Result<()> {
        if failing_or_named(name, "discard-unlink-refused") {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Ok(())
    }

    pub(crate) fn refuse_exchange(to: &Path) -> io::Result<()> {
        let refused = failing_here("rename-exchange-unsupported")
            || crate::fault::named("rename-exchange-unsupported")
                .is_some_and(|name| name.is_empty() || is_called(to, &name));
        if refused {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "an atomic swap is unavailable in fixture",
            ));
        }
        Ok(())
    }

    pub(crate) fn refuse_aside(target: &Path) -> io::Result<()> {
        if named_for(target, "rename-new-unsupported") {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "no-replace rename unavailable in fixture",
            ));
        }
        Ok(())
    }

    pub(crate) fn refuse_publication(to: &Path) -> io::Result<()> {
        if failing_or_named(to, "rename-new-unsupported") {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "no-replace publication unavailable in fixture",
            ));
        }
        Ok(())
    }

    pub(crate) fn refuse_withdraw_look(target: &Path) -> io::Result<()> {
        if failing_or_named(target, "withdraw-look-refused") {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Ok(())
    }

    pub(crate) fn refuse_move_record(to: &Path) -> Result<(), CoreError> {
        if named_for(to, "move-record-fails") {
            return Err(CoreError::Store(
                "the move's record failed as MARFA_TEST_FAULT asks".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn move_folder_if_asked(root: &Path) {
        if crate::fault::named("move-folder-before-write").is_some() {
            let _ = std::fs::rename(
                root,
                root.with_file_name(format!(
                    "{}-away",
                    root.file_name().unwrap_or_default().to_string_lossy()
                )),
            );
        }
    }

    pub(crate) fn stop_if_asked(target: &Path, point: &str) {
        crash_if_named(target, point);
        if failing_here(point) {
            panic!("stopped at {point} as the test asks");
        }
    }

    pub(crate) fn crash_if_named(target: &Path, fault: &str) {
        if named_for(target, fault) {
            eprintln!("crashing at {} as MARFA_TEST_FAULT asks", target.display());
            std::process::abort();
        }
    }

    pub(crate) fn appear_at(dir: &Directory, target: &Path, fault: &str) -> io::Result<()> {
        #[cfg(unix)]
        if fault == "create-before-rename" && named_for(target, "symlink-before-rename") {
            return rustix::fs::symlinkat("absent-fixture-target", dir.file(), target)
                .map_err(Into::into);
        }
        if failing_or_named(target, fault) {
            dir.open_file(
                target,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
                Mode::from_raw_mode(0o666),
            )?
            .write_all(b"appeared meanwhile\n")?;
        }
        Ok(())
    }

    pub(crate) fn save_meanwhile(dir: &Directory, target: &Path) {
        if crate::fault::named("save-before-last-look").is_some()
            && target
                .extension()
                .is_some_and(|extension| extension == "md")
            && dir.entry_metadata(target).is_ok()
        {
            let _ = dir
                .open_file(target, OFlags::WRONLY | OFlags::APPEND, Mode::empty())
                .and_then(|mut file| file.write_all(b"saved meanwhile\n"));
        }
    }

    pub(crate) fn save_after_last_look(dir: &Directory, target: &Path) {
        save_over(
            dir,
            target,
            "save-after-last-look",
            b"saved after the last look\n",
        );
    }

    pub(crate) fn save_during_put_back(dir: &Directory, target: &Path) {
        save_over(dir, target, "save-during-put-back", b"saved again\n");
    }

    pub(crate) fn write_before_discard(dir: &Directory, name: &Path) {
        if asked_for(dir, name, "write-before-discard") {
            let _ = dir
                .open_file(name, OFlags::WRONLY | OFlags::APPEND, Mode::empty())
                .and_then(|mut file| file.write_all(b"written before the discard\n"));
        }
    }

    pub(crate) fn replace_before_discard(dir: &Directory, name: &Path) {
        if asked_for(dir, name, "replace-before-discard") {
            let staged = PathBuf::from(format!(".{}.replacing", name.display()));
            let _ = dir
                .open_file(
                    &staged,
                    OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
                    Mode::from_raw_mode(0o666),
                )
                .and_then(|mut file| file.write_all(b"another file\n"))
                .and_then(|()| dir.rename(&staged, dir, name, false));
        }
    }

    pub(crate) fn write_after_last_look(dir: &Directory, target: &Path) {
        if asked_for(dir, target, "write-after-last-look") {
            let _ = dir
                .open_file(target, OFlags::WRONLY | OFlags::APPEND, Mode::empty())
                .and_then(|mut file| file.write_all(b"written after the last look\n"));
        }
    }

    fn is_called(target: &Path, name: &str) -> bool {
        target
            .file_name()
            .is_some_and(|file| file.to_string_lossy() == name)
    }

    fn named_for(target: &Path, fault: &str) -> bool {
        crate::fault::named(fault).is_some_and(|name| is_called(target, &name))
    }

    fn failing_here(point: &str) -> bool {
        crate::fault::fails(|| point)
    }

    fn failing_or_named(target: &Path, fault: &str) -> bool {
        failing_here(fault) || named_for(target, fault)
    }

    fn asked_for(dir: &Directory, target: &Path, fault: &str) -> bool {
        let asked = failing_here(fault)
            || crate::fault::named(fault).is_some_and(|name| {
                if name.is_empty() {
                    target
                        .extension()
                        .is_some_and(|extension| extension == "md")
                } else {
                    is_called(target, &name)
                }
            });
        asked && dir.entry_identity(target).is_ok()
    }

    fn save_over(dir: &Directory, target: &Path, fault: &str, line: &[u8]) {
        if !asked_for(dir, target, fault) {
            return;
        }
        let mut bytes = dir.read(target).unwrap_or_default();
        if target
            .extension()
            .is_some_and(|extension| extension == "yaml")
        {
            bytes.extend_from_slice(b"# ");
        }
        bytes.extend_from_slice(line);
        let staged = PathBuf::from(format!(".{}.saving", target.display()));
        let _ = dir.unlink(&staged);
        let _ = dir
            .open_file(
                &staged,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
                Mode::from_raw_mode(0o666),
            )
            .and_then(|mut file| file.write_all(&bytes))
            .and_then(|()| dir.rename(&staged, dir, target, false));
    }
}

#[cfg(not(debug_assertions))]
mod absent {
    use crate::CoreError;
    use crate::directory::Directory;
    use std::io;
    use std::path::Path;

    pub(crate) fn refuse_sync(_target: &Path) -> io::Result<()> {
        Ok(())
    }

    pub(crate) fn refuse_discard(_name: &Path) -> io::Result<()> {
        Ok(())
    }

    pub(crate) fn refuse_exchange(_to: &Path) -> io::Result<()> {
        Ok(())
    }

    pub(crate) fn refuse_aside(_target: &Path) -> io::Result<()> {
        Ok(())
    }

    pub(crate) fn refuse_publication(_to: &Path) -> io::Result<()> {
        Ok(())
    }

    pub(crate) fn refuse_withdraw_look(_target: &Path) -> io::Result<()> {
        Ok(())
    }

    pub(crate) fn refuse_move_record(_to: &Path) -> Result<(), CoreError> {
        Ok(())
    }

    pub(crate) fn move_folder_if_asked(_root: &Path) {}

    pub(crate) fn stop_if_asked(_target: &Path, _point: &str) {}

    pub(crate) fn crash_if_named(_target: &Path, _fault: &str) {}

    pub(crate) fn appear_at(_dir: &Directory, _target: &Path, _fault: &str) -> io::Result<()> {
        Ok(())
    }

    pub(crate) fn save_meanwhile(_dir: &Directory, _target: &Path) {}

    pub(crate) fn save_after_last_look(_dir: &Directory, _target: &Path) {}

    pub(crate) fn save_during_put_back(_dir: &Directory, _target: &Path) {}

    pub(crate) fn write_before_discard(_dir: &Directory, _name: &Path) {}

    pub(crate) fn replace_before_discard(_dir: &Directory, _name: &Path) {}

    pub(crate) fn write_after_last_look(_dir: &Directory, _target: &Path) {}
}
