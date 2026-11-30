//! The private Unix socket that serves the tunnel while the link is active.

use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use crate::control_socket::Claim;
use tokio::net::UnixListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::app::App;

/// How long a closed listener's requests in flight have before they are cut.
const GRACE: Duration = Duration::from_secs(2);

pub type Stop = Pin<Box<dyn Future<Output = ()> + Send>>;
pub type Serving = Pin<Box<dyn Future<Output = io::Result<()>> + Send>>;
/// Serves the app on a listener until the stop ends.
pub type Serve = Box<dyn Fn(UnixListener, Stop) -> Serving + Send + Sync>;

struct Open {
    _socket: Bound,
    close: watch::Sender<bool>,
    task: JoinHandle<io::Result<()>>,
}

#[derive(Default)]
pub struct Tunnel {
    serve: OnceLock<Serve>,
    open: Mutex<Option<Open>>,
    unavailable: std::sync::atomic::AtomicBool,
}

pub(super) struct Bound(Claim);

impl Drop for Bound {
    fn drop(&mut self) {
        self.0.unpublish();
    }
}

pub(super) fn path(app: &App) -> io::Result<PathBuf> {
    socket_path(
        &std::fs::canonicalize(app.settings.start.database.folder())?,
        &app.settings.start.control_socket,
        &app.instance_id,
    )
}

fn supported(path: &std::path::Path, control: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let aliases_control = || match (std::fs::metadata(path), std::fs::metadata(control)) {
        (Ok(candidate), Ok(control)) => {
            (candidate.dev(), candidate.ino()) == (control.dev(), control.ino())
        }
        _ => false,
    };
    path != control
        && !aliases_control()
        && crate::control_socket::check_path(path).is_ok()
        && path.to_str().is_some_and(|s| {
            // Printable ASCII is accepted by every Worker Unicode version.
            s.is_ascii()
                && !s
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '%' | '?' | '#' | '\\'))
        })
}

fn socket_path(
    directory: &std::path::Path,
    control: &std::path::Path,
    instance_id: &str,
) -> io::Result<PathBuf> {
    let socket = directory.join("connector").join("marfa-cloud.sock");
    if supported(&socket, control) {
        return Ok(socket);
    }
    let tmp = std::fs::canonicalize("/tmp")?;
    let id = uuid::Uuid::parse_str(instance_id).map_err(io::Error::other)?;
    let fallback = tmp.join(format!("marfa-{id}")).join("marfa-cloud.sock");
    if !supported(&fallback, control) {
        return Err(io::Error::other("no private socket path fits"));
    }
    Ok(fallback)
}

pub(super) fn bind(app: &App) -> io::Result<(UnixListener, Bound)> {
    let socket = path(app)?;
    let mut claim = Claim::take(&socket).map_err(io::Error::other)?;
    let listener = UnixListener::from_std(claim.bind().map_err(io::Error::other)?)?;
    Ok((listener, Bound(claim)))
}

impl Tunnel {
    /// Gives the listener what serves it; a server with no public listener gives nothing.
    pub fn install(&self, serve: Serve) {
        let _ = self.serve.set(serve);
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Option<Open>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn unavailable(&self) -> bool {
        self.unavailable.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(super) fn open(&self, app: &App, fresh: Option<(UnixListener, Bound)>) -> bool {
        let Some(serve) = self.serve.get() else {
            return false;
        };
        let mut held = self.held();
        if held.as_ref().is_some_and(|open| !open.task.is_finished()) {
            return true;
        }
        if *app.stopping().borrow() {
            return false;
        }
        if let Some(open) = held.take() {
            close(open);
        }
        let (listener, socket) = match fresh.map_or_else(|| bind(app), Ok) {
            Ok(bound) => bound,
            Err(error) => {
                tracing::debug!(%error, "The tunnel socket could not be opened");
                self.unavailable
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                return false;
            }
        };
        self.unavailable
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let (closing, closed) = watch::channel(false);
        let stop: Stop = Box::pin(stopped(app.stopping(), closed));
        let task = tokio::spawn(serve(listener, stop));
        *held = Some(Open {
            _socket: socket,
            close: closing,
            task,
        });
        true
    }

    pub fn close(&self) {
        self.unavailable
            .store(false, std::sync::atomic::Ordering::Relaxed);
        if let Some(open) = self.held().take() {
            close(open);
        }
    }

    /// Waits for the listener to end once the server stops.
    pub async fn settle(&self) {
        let task = self.held().take().map(|open| open.task);
        if let Some(task) = task {
            let _ = task.await;
        }
    }
}

async fn stopped(mut stopping: watch::Receiver<bool>, mut closed: watch::Receiver<bool>) {
    tokio::select! {
        _ = stopping.wait_for(|stopping| *stopping) => {}
        _ = closed.wait_for(|closed| *closed) => {}
    }
}

fn close(open: Open) {
    open.close.send_replace(true);
    let mut task = open.task;
    tokio::spawn(async move {
        if tokio::time::timeout(GRACE, &mut task).await.is_err() {
            task.abort();
        }
    });
}

pub fn install(
    app: &Arc<App>,
    serve: impl Fn(Arc<App>, UnixListener, Stop) -> Serving + Send + Sync + 'static,
) {
    let weak = Arc::downgrade(app);
    app.cloud
        .tunnel
        .install(Box::new(move |listener, stop| match weak.upgrade() {
            Some(app) => serve(app, listener, stop),
            None => Box::pin(async { Ok(()) }),
        }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    #[test]
    fn an_alias_of_the_control_socket_uses_the_short_socket() {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let directory = root.path().canonicalize().unwrap();
        let folder = directory.join("connector");
        std::fs::create_dir(&folder).unwrap();
        let control = folder.join("MARFA-CLOUD.SOCK");
        let preferred = folder.join("marfa-cloud.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&control).unwrap();
        if !preferred.exists() {
            std::fs::hard_link(&control, &preferred).unwrap();
        }
        let id = "00000000-0000-4000-8000-000000000001";
        assert_ne!(socket_path(&directory, &control, id).unwrap(), preferred);
        assert_eq!(
            socket_path(&directory, &folder.join("other.sock"), id).unwrap(),
            preferred
        );
    }

    #[test]
    fn chooses_a_short_socket_for_ambiguous_or_overlong_names_and_keeps_spaces() {
        let id = "00000000-0000-4000-8000-000000000001";
        let control = Path::new("/example/control.sock");
        let select = |directory: &str| socket_path(Path::new(directory), control, id).unwrap();
        let fallback = select("/example/%");
        for name in [
            "/example/a?b",
            "/example/a\u{200d}b",
            "/example/a#b",
            "/example/a\\b",
            "/example/a\nb",
            &format!("/{}", "é".repeat(54)),
        ] {
            assert_eq!(select(name), fallback);
        }
        assert!(supported(&fallback, control));
        assert_eq!(
            select("/example/two words"),
            Path::new("/example/two words/connector/marfa-cloud.sock")
        );
    }
}
