//! Every object store connection: to public addresses only, unless the owner allows others.

use std::error::Error;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use object_store::ClientOptions;
use object_store::aws::{AmazonS3, AmazonS3Builder};
use object_store::client::{
    HttpClient, HttpConnector, HttpError, HttpErrorKind, HttpRequest, HttpResponse, HttpService,
};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use url::Host;

use super::address::Machine;
use super::{Lookup, Unanswered};
use crate::app::faults::Faults;

pub const METADATA_ENDPOINT: &str = "http://169.254.169.254";
const METADATA_HOST: &str = "169.254.169.254";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    Bucket,
    Credentials,
}

impl Refused {
    pub fn reason(self) -> &'static str {
        match self {
            Refused::Bucket => {
                "the object store's address is not public, and allow_private_addresses is false"
            }
            Refused::Credentials => {
                "the address the object store's credentials are fetched from is not public, and \
                 allow_private_addresses is false; set an access key and secret, or turn \
                 allow_private_addresses on"
            }
        }
    }

    pub fn in_chain(error: &(dyn Error + 'static)) -> Option<Refused> {
        in_chain(error).copied()
    }

    fn of(uri: &http::Uri) -> Refused {
        match uri.host() {
            Some(METADATA_HOST) => Refused::Credentials,
            _ => Refused::Bucket,
        }
    }
}

fn in_chain<'a, E: Error + 'static>(error: &'a (dyn Error + 'static)) -> Option<&'a E> {
    let mut cause = Some(error);
    while let Some(error) = cause {
        if let Some(found) = error.downcast_ref::<E>() {
            return Some(found);
        }
        if let Some(inner) = error
            .downcast_ref::<io::Error>()
            .and_then(io::Error::get_ref)
            && let Some(found) = in_chain(inner)
        {
            return Some(found);
        }
        cause = error.source();
    }
    None
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason())
    }
}

impl Error for Refused {}

#[derive(Debug)]
pub struct OwnUntried(HttpError);

impl OwnUntried {
    pub const REASON: &str = "the object store could not be reached, and its address in this \
                              server's own IPv6 network was not tried, because \
                              allow_private_addresses is false";

    pub fn is_in_chain(error: &(dyn Error + 'static)) -> bool {
        in_chain::<OwnUntried>(error).is_some()
    }
}

impl std::fmt::Display for OwnUntried {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", OwnUntried::REASON, self.0)
    }
}

impl Error for OwnUntried {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.0)
    }
}

#[derive(Debug, Default)]
pub struct Guarded {
    bucket: AtomicBool,
    credentials: AtomicBool,
    own_left_out: AtomicBool,
}

impl Guarded {
    pub fn refused(&self) -> Option<Refused> {
        if self.credentials.load(Ordering::SeqCst) {
            Some(Refused::Credentials)
        } else if self.bucket.load(Ordering::SeqCst) {
            Some(Refused::Bucket)
        } else {
            None
        }
    }

    fn note(&self, request: Refused, refused: bool) {
        let flag = match request {
            Refused::Bucket => &self.bucket,
            Refused::Credentials => &self.credentials,
        };
        flag.store(refused, Ordering::SeqCst);
    }
}

const CONNECT_LIMIT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub struct Connector(Addresses);

#[derive(Debug)]
enum Addresses {
    Public {
        faults: Arc<Faults>,
        guarded: Arc<Guarded>,
    },
    Any {
        proxy: bool,
    },
}

pub fn connector(
    private_allowed: bool,
    endpoint: Option<&str>,
    faults: &Arc<Faults>,
    guarded: &Arc<Guarded>,
) -> Connector {
    Connector(if private_allowed {
        Addresses::Any {
            proxy: endpoint.is_none_or(marfa_telemetry::host::may_use_proxy),
        }
    } else {
        Addresses::Public {
            faults: faults.clone(),
            guarded: guarded.clone(),
        }
    })
}

// Given no connector, `AmazonS3Builder::build` makes a client of its own.
#[allow(
    clippy::disallowed_methods,
    reason = "app::outbound builds every outbound client"
)]
pub fn build(
    builder: AmazonS3Builder,
    connector: impl HttpConnector,
) -> object_store::Result<AmazonS3> {
    builder.with_http_connector(connector).build()
}

impl HttpConnector for Connector {
    fn connect(&self, _options: &ClientOptions) -> object_store::Result<HttpClient> {
        let connected = match &self.0 {
            Addresses::Public { faults, guarded } => client(
                CONNECT_LIMIT,
                Names::Ours(Arc::new(PublicNames {
                    faults: faults.clone(),
                    guarded: guarded.clone(),
                })),
            )
            .map(|client| {
                HttpClient::new(RequestsJudged {
                    client,
                    guarded: guarded.clone(),
                    faults: faults.clone(),
                })
            }),
            Addresses::Any { proxy } => {
                client(CONNECT_LIMIT, Names::System { proxy: *proxy }).map(HttpClient::new)
            }
        };
        connected.map_err(|source| object_store::Error::Generic {
            store: "S3",
            source,
        })
    }
}

// A proxy would look a name up unjudged, so a resolver of ours never has one.
enum Names {
    Ours(Arc<dyn Resolve>),
    System { proxy: bool },
}

/// A redirect would reach its address unjudged, so a `3xx` is answered to the store as it came.
#[allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "app::outbound builds every outbound client"
)]
fn client(
    connect_timeout: Duration,
    names: Names,
) -> Result<reqwest::Client, Box<dyn Error + Send + Sync>> {
    let tls = marfa_tls::client_config(&[b"h2", b"http/1.1"])?;
    // No total limit: every call is bounded where it is made, and a transfer may be large.
    let client = reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .user_agent(super::UserAgent::Versioned.text())
        .connect_timeout(connect_timeout)
        .redirect(reqwest::redirect::Policy::none())
        // A decoded body would not match the `Content-Length` the store reads sizes from.
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate();
    let client = match names {
        Names::Ours(names) => client.no_proxy().dns_resolver(names),
        Names::System { proxy: true } => client,
        Names::System { proxy: false } => client.no_proxy(),
    };
    Ok(client.build()?)
}

#[allow(
    clippy::disallowed_types,
    reason = "app::outbound builds every outbound client"
)]
#[derive(Debug)]
struct RequestsJudged {
    client: reqwest::Client,
    guarded: Arc<Guarded>,
    faults: Arc<Faults>,
}

fn fit(uri: &http::Uri, machine: &Machine) -> bool {
    let Ok(url) = url::Url::parse(&uri.to_string()) else {
        return false;
    };
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.host() {
        Some(url::Host::Ipv4(ip)) => machine.is_public(IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => machine.is_public(IpAddr::V6(ip)),
        Some(url::Host::Domain(_)) => true,
        None => false,
    }
}

#[async_trait]
impl HttpService for RequestsJudged {
    async fn call(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        let asked = Refused::of(request.uri());
        if !fit(request.uri(), &Machine::of(&self.faults)) {
            self.guarded.note(asked, true);
            return Err(HttpError::new(HttpErrorKind::Unknown, asked));
        }
        let answer = self.client.call(request).await;
        let refused = answer
            .as_ref()
            .is_err_and(|error| Refused::in_chain(error).is_some());
        self.guarded.note(asked, refused);
        answer.map_err(|error| {
            if self.guarded.own_left_out.load(Ordering::SeqCst) && unconnected(&error) {
                HttpError::new(error.kind(), OwnUntried(error))
            } else {
                error
            }
        })
    }
}

// A connection that timed out is `HttpErrorKind::Timeout`, as an answer that did is.
fn unconnected(error: &HttpError) -> bool {
    error
        .source()
        .and_then(|cause| cause.downcast_ref::<reqwest::Error>())
        .is_some_and(reqwest::Error::is_connect)
}

/// The client's resolver, which fills in the port itself.
#[derive(Debug)]
struct PublicNames {
    faults: Arc<Faults>,
    guarded: Arc<Guarded>,
}

impl Resolve for PublicNames {
    fn resolve(&self, name: Name) -> Resolving {
        let lookup = Lookup::of(&self.faults, Host::Domain(name.as_str()), 0);
        let guarded = self.guarded.clone();
        Box::pin(async move {
            let answered = tokio::task::spawn_blocking(move || lookup.addresses(false))
                .await
                .map_err(io::Error::other)?;
            let own_left_out = answered.as_ref().is_ok_and(|found| found.own_left_out);
            guarded.own_left_out.store(own_left_out, Ordering::SeqCst);
            match answered {
                Ok(found) => Ok(Box::new(
                    found
                        .targets
                        .into_iter()
                        .map(|target| SocketAddr::new(target.connected, 0)),
                ) as Addrs),
                Err(Unanswered::Failed(error)) => Err(error.into()),
                Err(Unanswered::Empty | Unanswered::NotPublic) => Err(Refused::Bucket.into()),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::super::{Asker, Reach, UserAgent, notice_agent, reach};
    use super::*;

    fn public_names(faults: Arc<Faults>) -> PublicNames {
        PublicNames {
            faults,
            guarded: Arc::default(),
        }
    }

    /// Says every name is the loopback address, as a public name an attacker controls could.
    struct Everywhere(SocketAddr);

    impl Resolve for Everywhere {
        fn resolve(&self, _: Name) -> Resolving {
            let at = self.0;
            Box::pin(async move { Ok(Box::new(std::iter::once(at)) as Addrs) })
        }
    }

    #[tokio::test]
    async fn the_client_offers_post_quantum_key_exchange_first() {
        let listener = marfa_tls::testing::Listener::start();
        let client = client(
            Duration::from_secs(5),
            Names::Ours(Arc::new(Everywhere(listener.address()))),
        )
        .unwrap();
        let url = format!(
            "https://store.example.com:{}/b/k",
            listener.address().port()
        );
        assert!(client.get(url).send().await.is_err());
        listener.offered().assert_post_quantum_first();
    }

    #[tokio::test]
    async fn a_redirect_from_the_store_is_never_followed() {
        let (at, asked) = redirecting_store().await;
        let client = client(
            Duration::from_secs(5),
            Names::Ours(Arc::new(Everywhere(at))),
        )
        .unwrap();
        let direct = client
            .get(format!("http://store.example.com:{}/secret", at.port()))
            .send()
            .await
            .unwrap();
        assert_eq!(
            direct.status(),
            200,
            "the witness: the private answer is reachable"
        );
        let redirected = client
            .get(format!("http://store.example.com:{}/bucket/key", at.port()))
            .send()
            .await
            .unwrap();
        assert_eq!(redirected.status(), 302);
        assert_eq!(secrets_asked(&asked), 1);
    }

    #[tokio::test]
    async fn a_store_at_a_private_address_is_reached_by_the_same_client() {
        let (at, asked) = redirecting_store().await;
        let endpoint = format!("http://{at}");
        let store = connector(true, Some(&endpoint), &Arc::default(), &Arc::default())
            .connect(&ClientOptions::new())
            .unwrap();
        let direct = store
            .execute(get(&format!("{endpoint}/secret")))
            .await
            .unwrap();
        assert_eq!(
            direct.status(),
            200,
            "the witness: a private address is reached"
        );
        let redirected = store
            .execute(get(&format!("{endpoint}/b/k")))
            .await
            .unwrap();
        assert_eq!(redirected.status(), 302);
        assert_eq!(secrets_asked(&asked), 1);
        let sent = format!("user-agent: {}", UserAgent::Versioned.text());
        for head in asked.lock().unwrap().iter() {
            assert!(
                head.lines().any(|line| line.eq_ignore_ascii_case(&sent)),
                "{head}"
            );
        }
    }

    type Asked = Arc<std::sync::Mutex<Vec<String>>>;

    // Answers `/secret`, and redirects anything else there.
    async fn redirecting_store() -> (SocketAddr, Asked) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let asked = Asked::default();
        let heads = asked.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut head = vec![0u8; 4096];
                let read = socket.read(&mut head).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&head[..read]).into_owned();
                let answer = if head.starts_with("GET /secret") {
                    "HTTP/1.1 200 OK\r\ncontent-length: 6\r\nconnection: close\r\n\r\nsecret"
                        .to_string()
                } else {
                    format!(
                        "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:{}/secret\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                        at.port()
                    )
                };
                heads.lock().unwrap().push(head);
                let _ = socket.write_all(answer.as_bytes()).await;
            }
        });
        (at, asked)
    }

    fn secrets_asked(asked: &Asked) -> usize {
        asked
            .lock()
            .unwrap()
            .iter()
            .filter(|head| head.starts_with("GET /secret"))
            .count()
    }

    async fn counted_listener() -> (SocketAddr, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let seen = connections.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                seen.fetch_add(1, Ordering::SeqCst);
                drop(socket);
            }
        });
        (at, connections)
    }

    fn get(url: &str) -> HttpRequest {
        http::Request::get(url)
            .body(object_store::client::HttpRequestBody::empty())
            .unwrap()
    }

    fn hosts(alphabet: &str, longest: u32, port: u16) -> Vec<(String, Option<url::Host>)> {
        let mut grown = vec![String::new()];
        let mut found = Vec::new();
        for _ in 0..longest {
            grown = grown
                .iter()
                .flat_map(|host| alphabet.chars().map(move |c| format!("{host}{c}")))
                .collect();
            for host in &grown {
                let url = format!("http://{host}:{port}/b/k");
                if url.parse::<http::Uri>().is_ok() {
                    let read = url::Url::parse(&url)
                        .ok()
                        .and_then(|url| url.host().map(|host| host.to_owned()));
                    found.push((url, read));
                }
            }
        }
        found
    }

    fn is_loopback(read: &Option<url::Host>) -> bool {
        match read {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        }
    }

    #[tokio::test]
    async fn a_request_to_a_loopback_host_is_refused_before_any_connection() {
        let (at, connections) = counted_listener().await;
        let port = at.port();
        let service = judging(Arc::new(public_names(Arc::default())));
        // The witness: the listener does take a connection when nothing refuses it.
        let _ = service
            .client
            .get(format!("http://127.0.0.1:{port}/"))
            .send()
            .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(connections.swap(0, Ordering::SeqCst), 1);
        let loopback: Vec<String> = hosts("0127fx.", 6, port)
            .into_iter()
            .filter(|(_, read)| is_loopback(read))
            .map(|(url, _)| url)
            .chain([
                format!("http://127.0.0.1:{port}/b/k"),
                format!("http://[::1]:{port}/b/k"),
                format!("http://localhost:{port}/b/k"),
            ])
            .collect();
        assert!(loopback.len() > 3, "{loopback:?}");
        for url in loopback {
            assert!(service.call(get(&url)).await.is_err(), "{url}");
        }
        for url in [
            format!("http://user@127.0.0.1:{port}/b"),
            format!("http://user:pass@store.example.com:{port}/b"),
            format!("http://user@store.example.com:{port}/b"),
        ] {
            assert!(service.call(get(&url)).await.is_err(), "{url}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(connections.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_host_is_judged_by_its_address() {
        let machine = Machine::of(&Faults::default());
        let (mut fits, mut refused) = (0, 0);
        for (url, read) in hosts("0127fx.", 6, 9000) {
            let public = match read {
                Some(url::Host::Ipv4(ip)) => machine.is_public(IpAddr::V4(ip)),
                Some(url::Host::Ipv6(ip)) => machine.is_public(IpAddr::V6(ip)),
                Some(url::Host::Domain(_)) => true,
                None => false,
            };
            let judged = fit(&url.parse().unwrap(), &machine);
            assert_eq!(judged, public, "{url}");
            if judged {
                fits += 1;
            } else {
                refused += 1;
            }
        }
        assert!(fits > 0 && refused > 0, "{fits} fit, {refused} refused");
    }

    #[test]
    fn a_public_name_and_a_public_address_are_judged_fit() {
        let machine = Machine::of(&Faults::default());
        for url in [
            "https://s3.us-east-1.amazonaws.com/bucket/key",
            "https://bucket.s3.eu-west-2.amazonaws.com/key",
            "https://abc.r2.cloudflarestorage.com/bucket",
            "https://8.8.8.8/bucket",
            "https://[2606:4700:4700::1111]/bucket",
            "http://store.example.com:9000/bucket",
        ] {
            assert!(fit(&url.parse().unwrap(), &machine), "{url}");
        }
        for url in [
            "http://10.0.0.1/b",
            "http://169.254.169.254/b",
            "http://192.168.1.1/b",
            "http://[fe80::1]/b",
        ] {
            assert!(!fit(&url.parse().unwrap(), &machine), "{url}");
        }
    }

    fn judging(names: Arc<dyn Resolve>) -> RequestsJudged {
        RequestsJudged {
            client: client(Duration::from_secs(2), Names::Ours(names)).unwrap(),
            guarded: Arc::default(),
            faults: Arc::default(),
        }
    }

    async fn answering_listener() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut asked = vec![0u8; 4096];
                let _ = socket.read(&mut asked).await;
                let _ = socket
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                    .await;
            }
        });
        at
    }

    #[tokio::test]
    async fn a_refusal_names_its_request_and_holds_until_that_request_passes() {
        let service = judging(Arc::new(public_names(Arc::default())));
        let port = answering_listener().await.port();
        let by_lookup = service
            .call(get(&format!("http://localhost:{port}/b/k")))
            .await
            .unwrap_err();
        assert_eq!(Refused::in_chain(&by_lookup), Some(Refused::Bucket));
        assert_eq!(service.guarded.refused(), Some(Refused::Bucket));
        let credentials = service
            .call(get("http://169.254.169.254/latest/api/token"))
            .await
            .unwrap_err();
        assert_eq!(Refused::in_chain(&credentials), Some(Refused::Credentials));
        assert_eq!(service.guarded.refused(), Some(Refused::Credentials));
        let wrapped = io::Error::other(object_store::Error::Generic {
            store: "S3",
            source: Box::new(credentials),
        });
        assert_eq!(Refused::in_chain(&wrapped), Some(Refused::Credentials));

        // The same kinds of request, now let through, clear what they set.
        let passing = RequestsJudged {
            client: client(
                Duration::from_secs(2),
                Names::Ours(Arc::new(Everywhere(SocketAddr::from((
                    [127, 0, 0, 1],
                    port,
                ))))),
            )
            .unwrap(),
            guarded: service.guarded.clone(),
            faults: Arc::default(),
        };
        service.guarded.note(Refused::Credentials, false);
        assert_eq!(service.guarded.refused(), Some(Refused::Bucket));
        let answer = passing
            .call(get(&format!("http://store.example.com:{port}/b/k")))
            .await
            .unwrap();
        assert_eq!(answer.status(), 200);
        assert_eq!(service.guarded.refused(), None);
    }

    async fn taken(faults: &Arc<Faults>, host: &str) -> [bool; 3] {
        let url = format!("https://{host}/");
        let reached = reach(faults, &url.parse().unwrap(), false, Asker::FileFetch("a")).await;
        let (faults_of_notice, notice) = (faults.clone(), url.clone());
        let noticed = tokio::task::spawn_blocking(move || {
            let bound = Duration::from_secs(1);
            notice_agent(&faults_of_notice, &notice, bound, bound, false).is_some()
        })
        .await
        .unwrap();
        // The client resolves names only; it judges a literal address before it asks.
        let stored = if host.starts_with('[') {
            fit(&url.parse().unwrap(), &Machine::of(faults))
        } else {
            public_names(faults.clone())
                .resolve(host.parse().unwrap())
                .await
                .is_ok()
        };
        [matches!(reached, Reach::Targets { .. }), noticed, stored]
    }

    #[tokio::test]
    async fn every_way_out_refuses_the_same_answers() {
        for (answers, public) in [
            ("93.184.216.34,2606:4700:4700::1111", true),
            ("::ffff:93.184.216.34", true),
            ("93.184.216.34,10.0.0.1", false),
            ("10.0.0.1,93.184.216.34", false),
            ("93.184.216.34,::ffff:10.0.0.1", false),
            ("::ffff:127.0.0.1", false),
            ("::ffff:169.254.169.254", false),
        ] {
            let faults = Arc::new(Faults::default());
            faults.set("resolve:answers.test", Some(answers)).unwrap();
            assert_eq!(
                taken(&faults, "answers.test").await,
                [public; 3],
                "{answers}"
            );
            assert_eq!(faults.list()[0].fired, 3, "each asked the fault: {answers}");
        }
        let faults = Arc::default();
        assert_eq!(taken(&faults, "[::ffff:93.184.216.34]").await, [true; 3]);
        assert_eq!(taken(&faults, "[::ffff:127.0.0.1]").await, [false; 3]);
    }

    #[tokio::test]
    async fn every_way_out_leaves_out_the_machines_own_ipv6_network() {
        let faults = Arc::new(Faults::default());
        for (held, public) in [
            ("2a00:1450:4009:90b::5/64", true),
            ("93.184.216.34/24,2a00:1450:4009:80b::5/64", false),
        ] {
            faults.set("interfaces", Some(held)).unwrap();
            for (host, answers, public) in [
                ("own.test", "2a00:1450:4009:80b::1", public),
                ("[2a00:1450:4009:80b::1]", "2a00:1450:4009:80b::1", public),
                ("own.test", "2a00:1450:4009:80b::1,93.184.216.34", true),
                ("[::ffff:93.184.216.34]", "93.184.216.34", true),
            ] {
                faults.set("resolve:own.test", Some(answers)).unwrap();
                assert_eq!(
                    taken(&faults, host).await,
                    [public; 3],
                    "{host} at {answers} beside {held}"
                );
            }
        }
    }

    #[tokio::test]
    async fn every_way_out_waits_out_a_stalled_lookup() {
        let faults = Arc::new(Faults::default());
        faults.set("resolve:slow.test", Some("stall:300")).unwrap();
        let began = std::time::Instant::now();
        assert_eq!(
            taken(&faults, "slow.test").await,
            [false; 3],
            "the name is nobody's"
        );
        assert!(began.elapsed() >= Duration::from_millis(900));
        assert_eq!(faults.list()[0].fired, 3);
    }

    #[tokio::test]
    async fn a_store_that_does_not_answer_is_not_a_refusal() {
        let service = judging(Arc::new(Everywhere(SocketAddr::from(([127, 0, 0, 1], 9)))));
        service.guarded.note(Refused::Bucket, true);
        let silent = service
            .call(get("http://store.example.com:9/b/k"))
            .await
            .unwrap_err();
        assert_eq!(Refused::in_chain(&silent), None);
        assert_eq!(service.guarded.refused(), None);
    }

    #[tokio::test]
    async fn a_client_without_keys_reports_its_credentials_refused() {
        let guarded = Arc::new(Guarded::default());
        let store = object_store::aws::AmazonS3Builder::new()
            .with_bucket_name("b")
            .with_region("us-east-1")
            .with_endpoint("http://store.example.com:9")
            .with_metadata_endpoint(METADATA_ENDPOINT)
            .with_retry(object_store::RetryConfig {
                max_retries: 0,
                ..Default::default()
            })
            .with_http_connector(connector(false, None, &Arc::default(), &guarded))
            .build()
            .unwrap();
        let failed =
            object_store::ObjectStoreExt::head(&store, &object_store::path::Path::from("k"))
                .await
                .unwrap_err();
        assert_eq!(guarded.refused(), Some(Refused::Credentials));
        assert_eq!(
            Refused::in_chain(&io::Error::from(failed)),
            Some(Refused::Credentials)
        );
    }
}
