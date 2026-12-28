use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, Error, SignatureScheme};
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{ConnectionDetails, Connector, TcpConnector, Transport};

use crate::check::Timed;
use crate::{Handshake, Unchecked, agent_config, configured, connector_through, provider};

const LIMIT: Duration = Duration::from_millis(300);
const LONG: Duration = Duration::from_secs(30);

/// Stands in for the platform: its closure judges every certificate, and signatures are checked as they always are.
struct Platform<F>(F);

impl<F> std::fmt::Debug for Platform<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Platform")
    }
}

impl<F: Fn() -> Result<(), Error> + Send + Sync> ServerCertVerifier for Platform<F> {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        (self.0)().map(|()| ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let algorithms = provider().signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, cert, dss, &algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let algorithms = provider().signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, cert, dss, &algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn timed(limit: Duration, judge: impl Fn() -> Result<(), Error> + Send + Sync + 'static) -> Timed {
    let mut timed = Timed::new(Arc::new(Platform(judge)), limit);
    timed.given_up = Box::leak(Box::new(Mutex::new(Vec::new())));
    timed
}

fn check(verifier: &Timed) -> Result<ServerCertVerified, Error> {
    let name = ServerName::try_from("localhost").unwrap();
    verifier.verify_server_cert(
        &CertificateDer::from(vec![0]),
        &[],
        &name,
        &[],
        UnixTime::now(),
    )
}

fn unchecked(error: &Error) -> Option<&Unchecked> {
    match error {
        Error::Other(other) => other.0.downcast_ref(),
        _ => None,
    }
}

#[test]
fn checks_never_answered_are_refused_few_are_left_behind_and_a_late_answer_lets_new_ones_through() {
    let answers = Arc::new(AtomicBool::new(false));
    let asked = Arc::new(AtomicUsize::new(0));
    let verifier = timed(LIMIT, {
        let (answers, asked) = (answers.clone(), asked.clone());
        move || {
            asked.fetch_add(1, Ordering::SeqCst);
            while !answers.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(())
        }
    });
    let unanswered = |checked: Result<_, Error>| {
        assert_eq!(
            unchecked(&checked.unwrap_err()),
            Some(&Unchecked::Unanswered)
        );
    };
    std::thread::scope(|scope| {
        for _ in 0..10 {
            scope.spawn(|| unanswered(check(&verifier)));
        }
    });
    assert_eq!(asked.load(Ordering::SeqCst), 10);

    let began = Instant::now();
    unanswered(check(&verifier));
    assert!(began.elapsed() < LIMIT, "{:?}", began.elapsed());
    assert_eq!(asked.load(Ordering::SeqCst), 10);

    answers.store(true, Ordering::SeqCst);
    let began = Instant::now();
    while check(&verifier).is_err() {
        assert!(began.elapsed() < LONG, "the client stayed locked out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_refusal_a_panic_and_a_check_that_cannot_start_are_never_trust() {
    let revoked = || Error::InvalidCertificate(CertificateError::Revoked);
    let refused = check(&timed(LONG, move || Err(revoked())));
    assert_eq!(refused.unwrap_err(), revoked());

    let panicking = timed(LONG, || panic!("the platform's own"));
    let panic = catch_unwind(AssertUnwindSafe(|| check(&panicking))).unwrap_err();
    assert_eq!(panic.downcast_ref(), Some(&"the platform's own"));

    let mut threadless = timed(LONG, || Ok(()));
    threadless.start = |_| Err(io::ErrorKind::WouldBlock.into());
    let error = check(&threadless).unwrap_err();
    assert!(matches!(unchecked(&error), Some(Unchecked::Unstarted(_))));
}

/// Answers every request with `ok`, under a certificate it signed itself.
fn server() -> SocketAddr {
    let made = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let key = PrivatePkcs8KeyDer::from(made.signing_key.serialize_der());
    let config = rustls::ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key.into())
        .unwrap();
    let config = Arc::new(config);
    serve(move |mut stream| {
        let mut connection = rustls::ServerConnection::new(config.clone()).unwrap();
        let mut tls = rustls::Stream::new(&mut connection, &mut stream);
        read_head(&mut tls)?;
        tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
    })
}

fn proxy(to: SocketAddr, asked: Arc<AtomicUsize>) -> SocketAddr {
    serve(move |mut client| {
        let head = read_head(&mut client)?;
        assert!(head.starts_with(b"CONNECT localhost:"));
        asked.fetch_add(1, Ordering::SeqCst);
        client.write_all(b"HTTP/1.1 200 OK\r\n\r\n")?;
        let mut server = TcpStream::connect(to)?;
        let (mut from, mut back) = (client.try_clone()?, server.try_clone()?);
        std::thread::spawn(move || io::copy(&mut back, &mut client));
        io::copy(&mut from, &mut server).map(|_| ())
    })
}

fn serve(answer: impl Fn(TcpStream) -> io::Result<()> + Send + Sync + 'static) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let answer = answer.clone();
            std::thread::spawn(move || answer(stream));
        }
    });
    address
}

fn read_head(stream: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte)?;
        head.push(byte[0]);
    }
    Ok(head)
}

fn asked_of(
    server: SocketAddr,
    verifier: Timed,
    proxy: Option<SocketAddr>,
) -> Result<String, ureq::Error> {
    let config = agent_config()
        .timeout_connect(Some(LIMIT))
        .proxy(proxy.map(|at| ureq::Proxy::new(&format!("http://{at}")).unwrap()))
        .build();
    let handshake = Handshake::with(configured(Arc::new(verifier), &[]).unwrap());
    ureq::Agent::with_parts(
        config,
        connector_through(handshake),
        DefaultResolver::default(),
    )
    .get(format!("https://localhost:{}/", server.port()))
    .call()?
    .body_mut()
    .read_to_string()
}

#[test]
fn a_connection_waits_for_a_check_no_longer_than_its_own_limit_and_says_why_it_ended() {
    let server = server();
    assert_eq!(
        asked_of(server, timed(LONG, || Ok(())), None).unwrap(),
        "ok"
    );

    let began = Instant::now();
    let never = timed(LONG, || {
        std::thread::sleep(LONG);
        Ok(())
    });
    let error = asked_of(server, never, None).unwrap_err();
    assert!(began.elapsed() < LONG / 3, "{:?}", began.elapsed());
    let ureq::Error::Io(error) = error else {
        panic!("{error:?}");
    };
    let said = error.get_ref().and_then(|error| error.downcast_ref());
    assert_eq!(said, Some(&Unchecked::Unanswered));
}

#[derive(Debug)]
struct Slow(Duration);

impl<In: Transport> Connector<In> for Slow {
    type Out = In;

    fn connect(
        &self,
        _: &ConnectionDetails,
        chained: Option<In>,
    ) -> Result<Option<In>, ureq::Error> {
        std::thread::sleep(self.0);
        Ok(chained)
    }
}

#[test]
fn the_handshake_ends_within_the_connections_deadline() {
    let limit = Duration::from_millis(1000);
    // The kernel completes TCP connects to a listener that never answers TLS.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let connector =
        ().chain(TcpConnector::default())
            .chain(Slow(Duration::from_millis(600)))
            .chain(Handshake::with(
                configured(Arc::new(timed(LONG, || Ok(()))), &[]).unwrap(),
            ));
    let config = agent_config()
        .proxy(None)
        .timeout_global(Some(limit))
        .build();
    let agent = ureq::Agent::with_parts(config, connector, DefaultResolver::default());
    let began = Instant::now();
    let outcome = agent.get(format!("https://localhost:{port}/")).call();
    let elapsed = began.elapsed();
    assert!(outcome.is_err());
    assert!(elapsed < limit + Duration::from_millis(300), "{elapsed:?}");
    drop(silent);
}

#[test]
fn a_server_behind_a_proxy_is_checked_too() {
    let server = server();
    let asked = Arc::new(AtomicUsize::new(0));
    let proxy = proxy(server, asked.clone());
    let trusted = asked_of(server, timed(LONG, || Ok(())), Some(proxy));
    assert_eq!(trusted.unwrap(), "ok");
    let refused = timed(LONG, || {
        Err(Error::InvalidCertificate(CertificateError::Expired))
    });
    assert!(asked_of(server, refused, Some(proxy)).is_err());
    assert_eq!(asked.load(Ordering::SeqCst), 2);
}

#[test]
fn an_agent_made_without_the_connector_trusts_no_server() {
    let agent = ureq::Agent::from(agent_config().proxy(None).build());
    let error = agent
        .get(format!("https://localhost:{}/", server().port()))
        .call()
        .unwrap_err();
    assert!(error.to_string().contains("UnknownIssuer"), "{error}");
}
