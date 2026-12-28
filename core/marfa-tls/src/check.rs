//! The platform's certificate check, given a time limit.

use std::cell::Cell;
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use std::{fmt, io};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, DistinguishedName, Error, OtherError, SignatureScheme};

/// The server's certificate was not checked, so no connection was made and nothing was sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unchecked {
    /// The system gave no answer in time.
    Unanswered,
    /// The check could not start, for this reason.
    Unstarted(String),
}

impl fmt::Display for Unchecked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unchecked::Unanswered => f.write_str(
                "the system did not answer the check of the server's certificate; on a Mac, a \
                 locked keychain or an open password prompt is the usual cause",
            ),
            Unchecked::Unstarted(reason) => write!(
                f,
                "the check of the server's certificate could not start: {reason}"
            ),
        }
    }
}

impl std::error::Error for Unchecked {}

impl From<Unchecked> for Error {
    fn from(unchecked: Unchecked) -> Error {
        Error::Other(OtherError(Arc::new(unchecked)))
    }
}

pub(crate) type Work = Box<dyn FnOnce() + Send>;
pub(crate) type Checks = Mutex<Vec<JoinHandle<()>>>;

/// At this many checks given up and still waiting, a new one fails at once.
const MOST_GIVEN_UP: usize = 4;

static GIVEN_UP: Checks = Mutex::new(Vec::new());

thread_local! {
    static ENDS_BY: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// While held, a check on this thread ends by `deadline`, or by its verifier's own limit if that is sooner.
pub(crate) struct EndsBy;

impl EndsBy {
    pub(crate) fn hold(deadline: Option<Instant>) -> EndsBy {
        ENDS_BY.set(deadline);
        EndsBy
    }
}

impl Drop for EndsBy {
    fn drop(&mut self) {
        ENDS_BY.set(None);
    }
}

/// `SecTrustEvaluateWithError`, which `rustls-platform-verifier` 0.7.1 calls on Apple platforms, waits for as long as
/// the system does and cannot be canceled, so each check has a thread that can be left behind.
#[derive(Debug)]
pub(crate) struct Timed {
    platform: Arc<dyn ServerCertVerifier>,
    limit: Duration,
    pub(crate) given_up: &'static Checks,
    pub(crate) start: fn(Work) -> io::Result<JoinHandle<()>>,
}

impl Timed {
    pub(crate) fn new(platform: Arc<dyn ServerCertVerifier>, limit: Duration) -> Timed {
        Timed {
            platform,
            limit,
            given_up: &GIVEN_UP,
            start: |work| {
                std::thread::Builder::new()
                    .name("certificate-check".into())
                    .spawn(work)
            },
        }
    }

    fn given_up<T>(&self, with: impl FnOnce(&mut Vec<JoinHandle<()>>) -> T) -> T {
        with(&mut self.given_up.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl ServerCertVerifier for Timed {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let crowded = self.given_up(|checks| {
            checks.retain(|check| !check.is_finished());
            checks.len() >= MOST_GIVEN_UP
        });
        if crowded {
            return Err(Unchecked::Unanswered.into());
        }
        let limit = ENDS_BY.get().map_or(self.limit, |deadline| {
            deadline
                .saturating_duration_since(Instant::now())
                .min(self.limit)
        });
        let (answer, answered) = sync_channel(1);
        let check = {
            let platform = Arc::clone(&self.platform);
            let end_entity = end_entity.clone().into_owned();
            let intermediates: Vec<_> = intermediates
                .iter()
                .map(|certificate| certificate.clone().into_owned())
                .collect();
            let server_name = server_name.to_owned();
            let ocsp_response = ocsp_response.to_vec();
            (self.start)(Box::new(move || {
                let _ = answer.send(platform.verify_server_cert(
                    &end_entity,
                    &intermediates,
                    &server_name,
                    &ocsp_response,
                    now,
                ));
            }))
            .map_err(|error| Unchecked::Unstarted(error.to_string()))?
        };
        match answered.recv_timeout(limit) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Timeout) => {
                self.given_up(|checks| checks.push(check));
                Err(Unchecked::Unanswered.into())
            }
            Err(RecvTimeoutError::Disconnected) => match check.join() {
                Err(panic) => std::panic::resume_unwind(panic),
                Ok(()) => Err(Unchecked::Unanswered.into()),
            },
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.platform.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.platform.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.platform.supported_verify_schemes()
    }

    fn requires_raw_public_keys(&self) -> bool {
        self.platform.requires_raw_public_keys()
    }

    fn root_hint_subjects(&self) -> Option<&[DistinguishedName]> {
        self.platform.root_hint_subjects()
    }
}
