//! The private Unix socket that serves the tunnel while the link is active.

use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::control_socket::Claim;
use tokio::net::UnixListener;
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;

use crate::app::App;

/// How long a closed listener's requests in flight have before they are cut.
const GRACE: Duration = Duration::from_secs(2);

pub type Stop = Pin<Box<dyn Future<Output = ()> + Send>>;
pub type Serving = Pin<Box<dyn Future<Output = io::Result<()>> + Send>>;
/// Serves the app on a listener until the stop ends.
pub type Serve = Box<dyn Fn(UnixListener, Stop) -> Serving + Send + Sync>;

struct Open {
    socket: Bound,
    close: watch::Sender<bool>,
    task: JoinHandle<io::Result<()>>,
}

#[derive(Default)]
pub struct Tunnel {
    serve: OnceLock<Serve>,
    open: Mutex<Option<Open>>,
    unavailable: std::sync::atomic::AtomicBool,
}

pub(super) struct Bound {
    pub(super) path: PathBuf,
    claim: Option<Claim>,
}

impl Bound {
    fn release(&mut self) -> Option<JoinHandle<()>> {
        self.claim
            .take()
            .map(|claim| tokio::task::spawn_blocking(move || claim.unpublish()))
    }
}

impl Drop for Bound {
    fn drop(&mut self) {
        self.release();
    }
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

pub(super) async fn bind(app: &Arc<App>) -> io::Result<(UnixListener, Bound)> {
    let app = Arc::clone(app);
    bind_at(move || {
        socket_path(
            &std::fs::canonicalize(app.settings.start.database.folder())?,
            &app.settings.start.control_socket,
            &app.instance_id,
        )
    })
    .await
}

async fn bind_at(
    choose_path: impl FnOnce() -> io::Result<PathBuf> + Send + 'static,
) -> io::Result<(UnixListener, Bound)> {
    let (listener, bound) = tokio::task::spawn_blocking(move || {
        let path = choose_path()?;
        let mut claim = Claim::take(&path).map_err(io::Error::other)?;
        let listener = claim.bind().map_err(io::Error::other)?;
        Ok::<_, io::Error>((
            listener,
            Bound {
                path,
                claim: Some(claim),
            },
        ))
    })
    .await
    .map_err(io::Error::other)??;
    Ok((UnixListener::from_std(listener)?, bound))
}

impl Tunnel {
    /// Gives the listener what serves it; a server with no public listener gives nothing.
    pub fn install(&self, serve: Serve) {
        let _ = self.serve.set(serve);
    }

    pub fn unavailable(&self) -> bool {
        self.unavailable.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(super) async fn open(
        &self,
        app: &Arc<App>,
        fresh: Option<(UnixListener, Bound)>,
    ) -> Option<PathBuf> {
        let serve = self.serve.get()?;
        let mut held = self.open.lock().await;
        if *app.stopping().borrow() {
            return None;
        }
        if let Some(open) = held.as_ref().filter(|open| !open.task.is_finished()) {
            return Some(open.socket.path.clone());
        }
        if let Some(open) = held.take() {
            close(open).await;
        }
        let bound = match fresh {
            Some(bound) => Ok(bound),
            None => bind(app).await,
        };
        let (listener, socket) = match bound {
            Ok(bound) => bound,
            Err(error) => {
                tracing::debug!(%error, "The tunnel socket could not be opened");
                self.unavailable
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                return None;
            }
        };
        if *app.stopping().borrow() {
            return None;
        }
        let path = socket.path.clone();
        self.unavailable
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let (closing, closed) = watch::channel(false);
        let stop: Stop = Box::pin(stopped(app.stopping(), closed));
        let task = tokio::spawn(serve(listener, stop));
        *held = Some(Open {
            socket,
            close: closing,
            task,
        });
        Some(path)
    }

    pub async fn close(&self) {
        let mut held = self.open.lock().await;
        self.unavailable
            .store(false, std::sync::atomic::Ordering::Relaxed);
        if let Some(open) = held.take() {
            close(open).await;
        }
    }

    /// Waits for the listener to end once the server stops.
    pub async fn settle(&self) {
        let mut held = self.open.lock().await;
        if let Some(mut open) = held.take() {
            if let Some(cleanup) = open.socket.release() {
                let _ = cleanup.await;
            }
            let _ = open.task.await;
        }
    }
}

async fn stopped(mut stopping: watch::Receiver<bool>, mut closed: watch::Receiver<bool>) {
    tokio::select! {
        _ = stopping.wait_for(|stopping| *stopping) => {}
        _ = closed.wait_for(|closed| *closed) => {}
    }
}

async fn close(mut open: Open) {
    open.close.send_replace(true);
    let mut task = open.task;
    tokio::spawn(async move {
        if tokio::time::timeout(GRACE, &mut task).await.is_err() {
            task.abort();
        }
    });
    if let Some(cleanup) = open.socket.release() {
        let _ = cleanup.await;
    }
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

    #[tokio::test]
    async fn http_answers_on_one_worker_while_a_socket_path_is_being_checked() {
        use std::io::{Read, Write};
        use std::sync::mpsc;

        let directory = tempfile::tempdir_in("/tmp").unwrap();
        let socket = directory
            .path()
            .canonicalize()
            .unwrap()
            .join("control")
            .join("listener.sock");
        let http = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let address = http.local_addr().unwrap();
        let service =
            axum::Router::new().route("/health", axum::routing::get(|| async { "healthy" }));
        let serving = tokio::spawn(axum::serve(http, service).into_future());
        let (checking, entered) = mpsc::channel();
        let (resume, paused) = mpsc::channel();
        let probe = std::thread::spawn(move || {
            entered.recv_timeout(Duration::from_secs(5)).unwrap();
            let mut stream = std::net::TcpStream::connect(address).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .write_all(b"GET /health HTTP/1.0\r\nHost: localhost\r\n\r\n")
                .unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            assert!(answer.ends_with("healthy"));
            resume.send(()).unwrap();
        });
        let selected = socket.clone();
        let (_listener, mut bound) = bind_at(move || {
            checking.send(()).unwrap();
            paused
                .recv_timeout(Duration::from_secs(6))
                .map_err(io::Error::other)?;
            Ok(selected)
        })
        .await
        .unwrap();
        assert_eq!(bound.path, socket);
        probe.join().unwrap();
        bound.release().unwrap().await.unwrap();
        serving.abort();
        let _ = serving.await;
    }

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
