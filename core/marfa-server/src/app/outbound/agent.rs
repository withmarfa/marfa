//! Every `ureq` agent the server builds, from one `Policy`.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use ureq::Agent;
#[allow(
    clippy::disallowed_types,
    reason = "app::outbound builds every outbound client"
)]
use ureq::config::Config;
use ureq::http::Uri;
use ureq::tls::TlsConfig;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{Connector, NextTimeout};
use url::Url;

use super::Lookup;
use super::unsaid::{Unsaid, noting};
use crate::app::faults::Faults;

pub struct Policy {
    pub to: To,
    pub https_only: bool,
    pub time: Duration,
    pub connect_time: Option<Duration>,
    pub most_header_bytes: usize,
    pub user_agent: UserAgent,
}

pub enum To {
    Pinned(Vec<SocketAddr>),
    Unpinned(Unpinned),
}

// Made only here, so no other module can let a client look a name up unjudged.
pub struct Unpinned {
    proxy: bool,
}

#[derive(Clone, Copy)]
pub enum UserAgent {
    // The release check promises GitHub this one.
    Plain,
    Versioned,
}

impl UserAgent {
    pub(super) fn text(self) -> &'static str {
        match self {
            UserAgent::Plain => "marfa-server",
            UserAgent::Versioned => concat!("marfa-server/", env!("CARGO_PKG_VERSION")),
        }
    }
}

pub fn agent(policy: Policy) -> Agent {
    assemble(policy, marfa_tls::for_ureq(), marfa_tls::connector())
}

pub fn agent_noting(policy: Policy, unsaid: Arc<Unsaid>) -> Agent {
    let connector = noting(marfa_tls::connector(), unsaid);
    assemble(policy, marfa_tls::for_ureq(), connector)
}

#[cfg(any(test, feature = "test-hooks"))]
pub enum Trust {
    #[cfg(test)]
    Root(Vec<u8>),
    #[cfg(feature = "test-hooks")]
    Exactly(rustls::pki_types::CertificateDer<'static>),
}

#[cfg(any(test, feature = "test-hooks"))]
pub fn agent_trusting(policy: Policy, trust: Trust) -> Result<Agent, ureq::Error> {
    match trust {
        #[cfg(test)]
        Trust::Root(der) => {
            let root = ureq::tls::Certificate::from_der(&der).to_owned();
            let tls = TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::new_with_certs(&[root]))
                .unversioned_rustls_crypto_provider(marfa_tls::provider())
                .build();
            Ok(assemble(
                policy,
                tls,
                ureq::unversioned::transport::DefaultConnector::default(),
            ))
        }
        #[cfg(feature = "test-hooks")]
        Trust::Exactly(certificate) => Ok(assemble(
            policy,
            marfa_tls::for_ureq(),
            super::trust::connector(certificate)?,
        )),
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "app::outbound builds every outbound client"
)]
pub(super) fn assemble(policy: Policy, tls: TlsConfig, connector: impl Connector) -> Agent {
    let config = Agent::config_builder()
        .tls_config(tls)
        .https_only(policy.https_only)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(policy.time))
        .timeout_connect(policy.connect_time)
        .max_response_header_size(policy.most_header_bytes)
        .user_agent(policy.user_agent.text());
    match policy.to {
        To::Pinned(addresses) => {
            Agent::with_parts(config.proxy(None).build(), connector, Pinned(addresses))
        }
        To::Unpinned(Unpinned { proxy }) => {
            let config = if proxy { config } else { config.proxy(None) };
            Agent::with_parts(config.build(), connector, DefaultResolver::default())
        }
    }
}

/// `None` where private addresses are not allowed and `url` leads to one. Where they are, the
/// client looks the name up itself, through a proxy where one is set. It blocks.
pub fn notice_agent(
    faults: &Faults,
    url: &str,
    total: Duration,
    connect: Duration,
    private_allowed: bool,
) -> Option<Agent> {
    let to = if private_allowed {
        To::Unpinned(Unpinned {
            proxy: marfa_telemetry::host::may_use_proxy(url),
        })
    } else {
        let url = Url::parse(url).ok()?;
        let port = url.port_or_known_default()?;
        let addresses = Lookup::of(faults, url.host()?, port)
            .addresses(false)
            .ok()?
            .targets
            .into_iter()
            .map(|target| SocketAddr::new(target.connected, port))
            .collect();
        To::Pinned(addresses)
    };
    Some(agent(Policy {
        to,
        https_only: false,
        time: total,
        connect_time: Some(connect),
        most_header_bytes: 64 * 1024,
        user_agent: UserAgent::Versioned,
    }))
}

/// `ureq` 3.5 holds at most 16 resolved addresses and its `push` panics past them.
const MOST_PINNED: usize = 16;

/// So nothing between the check and the connection can look the name up again.
#[derive(Debug)]
pub(super) struct Pinned(pub(super) Vec<SocketAddr>);

#[allow(
    clippy::disallowed_types,
    reason = "app::outbound builds every outbound client"
)]
impl Resolver for Pinned {
    fn resolve(
        &self,
        _uri: &Uri,
        _config: &Config,
        _timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let mut answers = self.empty();
        for address in self.0.iter().take(MOST_PINNED) {
            answers.push(*address);
        }
        Ok(answers)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn an_agent_offers_post_quantum_key_exchange_first() {
        let listener = marfa_tls::testing::Listener::start();
        let policy = Policy {
            to: To::Pinned(vec![listener.address()]),
            https_only: true,
            time: Duration::from_secs(5),
            connect_time: None,
            most_header_bytes: 16 * 1024,
            user_agent: UserAgent::Plain,
        };
        let url = format!("https://agent.test:{}/", listener.address().port());
        assert!(agent(policy).get(&url).call().is_err());
        listener.offered().assert_post_quantum_first();
    }

    #[test]
    fn more_addresses_than_the_client_holds_are_cut_to_what_it_holds() {
        let many: Vec<SocketAddr> = (1..=20)
            .map(|last| SocketAddr::from(([93, 184, 216, last], 443)))
            .collect();
        let answers = Pinned(many.clone())
            .resolve(
                &Uri::from_static("https://many.test/"),
                &Config::default(),
                NextTimeout {
                    after: ureq::unversioned::transport::time::Duration::NotHappening,
                    reason: ureq::Timeout::Global,
                    per_read: None,
                    per_write: None,
                },
            )
            .unwrap();
        assert_eq!(answers[..], many[..16]);
    }

    fn user_agent_sent(user_agent: UserAgent) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut buffer = [0u8; 1024];
            while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).unwrap();
                assert!(read > 0, "the request ended before its head did");
                seen.extend_from_slice(&buffer[..read]);
            }
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .unwrap();
            String::from_utf8(seen).unwrap()
        });
        let policy = Policy {
            to: To::Pinned(vec![address]),
            https_only: false,
            time: Duration::from_secs(5),
            connect_time: None,
            most_header_bytes: 16 * 1024,
            user_agent,
        };
        let answer = agent(policy)
            .get(&format!("http://agent.test:{}/", address.port()))
            .call()
            .unwrap();
        assert_eq!(answer.status(), 204);
        served
            .join()
            .unwrap()
            .split("\r\n")
            .find_map(|line| {
                let (name, value) = line.split_once(": ")?;
                name.eq_ignore_ascii_case("user-agent")
                    .then(|| value.to_string())
            })
            .unwrap()
    }

    #[test]
    fn each_user_agent_names_the_server_as_promised() {
        assert_eq!(user_agent_sent(UserAgent::Plain), "marfa-server");
        assert_eq!(
            user_agent_sent(UserAgent::Versioned),
            concat!("marfa-server/", env!("CARGO_PKG_VERSION"))
        );
    }
}
