use std::cell::RefCell;
use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::ThreadId;

#[derive(Default)]
pub(super) struct Probe {
    thread: Mutex<Option<ThreadId>>,
    passes: AtomicUsize,
    changed: Mutex<Vec<PathBuf>>,
    heard: Mutex<Vec<PathBuf>>,
}

thread_local! {
    static HERE: RefCell<Option<Arc<Probe>>> = const { RefCell::new(None) };
}

pub(super) struct Installed(std::marker::PhantomData<*const ()>);

impl Drop for Installed {
    fn drop(&mut self) {
        HERE.with(|here| here.borrow_mut().take());
    }
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Probe {
    pub(super) fn install(self: &Arc<Self>) -> Installed {
        *held(&self.thread) = Some(std::thread::current().id());
        HERE.with(|here| *here.borrow_mut() = Some(Arc::clone(self)));
        Installed(std::marker::PhantomData)
    }

    pub(super) fn waits_on_the_clock(&self) -> bool {
        self.watched_thread().is_some_and(crate::clock::waiting_on)
    }

    pub(super) fn watched_thread(&self) -> Option<ThreadId> {
        *held(&self.thread)
    }

    pub(super) fn passes(&self) -> usize {
        self.passes.load(Ordering::SeqCst)
    }

    pub(super) fn heard(&self, name: &OsStr) -> bool {
        held(&self.heard)
            .iter()
            .any(|path| path.file_name() == Some(name))
    }

    #[cfg(target_os = "macos")]
    pub(super) fn changes(&self) -> usize {
        held(&self.changed).len()
    }

    pub(super) fn changes_to(&self, name: &OsStr) -> usize {
        held(&self.changed)
            .iter()
            .filter(|path| path.file_name() == Some(name))
            .count()
    }
}

pub(super) fn pass_started() {
    HERE.with(|here| {
        if let Some(probe) = &*here.borrow() {
            probe.passes.fetch_add(1, Ordering::SeqCst);
        }
    });
}

pub(super) fn change_taken(paths: &[PathBuf]) {
    HERE.with(|here| {
        if let Some(probe) = &*here.borrow() {
            held(&probe.changed).extend(paths.iter().cloned());
        }
    });
}

pub(super) fn heard(paths: &[PathBuf]) {
    HERE.with(|here| {
        if let Some(probe) = &*here.borrow() {
            held(&probe.heard).extend(paths.iter().cloned());
        }
    });
}
