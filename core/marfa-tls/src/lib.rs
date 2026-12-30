//! The TLS of every client Marfa's programs build: one crypto provider, which offers the hybrid
//! post-quantum key exchange `X25519MLKEM768` first, and the platform's certificate verifier.
//! It never installs a process-wide provider, so an app's own choice of one stands.

mod check;
mod handshake;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use rustls::ClientConfig;
use rustls::client::danger::ServerCertVerifier;
use rustls::crypto::CryptoProvider;
use ureq::Agent;
use ureq::config::{Config, ConfigBuilder};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::typestate::AgentScope;
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{ConnectProxyConnector, Connector, TcpConnector};

pub use check::Unchecked;
pub use handshake::Handshake;

/// The longest a `ureq` agent waits for the system to check a certificate, where its own time limits are longer.
const CHECK_LIMIT: Duration = Duration::from_secs(10);

/// The crypto provider: aws-lc-rs with its own defaults, `X25519MLKEM768` first.
pub fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

/// A client configuration offering `alpn`, in order. On Apple platforms a check of a certificate that takes longer
/// than `check_limit` ends the handshake with [`Unchecked`]. Fails when the platform's certificate store cannot be read.
pub fn client_config(alpn: &[&[u8]], check_limit: Duration) -> Result<ClientConfig, rustls::Error> {
    let platform = Arc::new(rustls_platform_verifier::Verifier::new(provider())?);
    let verifier: Arc<dyn ServerCertVerifier> = if cfg!(target_vendor = "apple") {
        Arc::new(check::Timed::new(platform, check_limit))
    } else {
        platform
    };
    configured(verifier, alpn)
}

fn configured(
    verifier: Arc<dyn ServerCertVerifier>,
    alpn: &[&[u8]],
) -> Result<ClientConfig, rustls::Error> {
    let mut config = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|protocol| protocol.to_vec()).collect();
    Ok(config)
}

/// The TLS setting of a `ureq` agent. It trusts no certificate, so an agent made without [`connector`], which checks
/// them, reaches no `https` server.
pub fn for_ureq() -> TlsConfig {
    TlsConfig::builder()
        .root_certs(RootCerts::new_with_certs(&[]))
        .unversioned_rustls_crypto_provider(provider())
        .build()
}

/// Where the configuration of every `ureq` agent starts: [`for_ureq`], and otherwise `ureq`'s defaults.
pub fn agent_config() -> ConfigBuilder<AgentScope> {
    Agent::config_builder().tls_config(for_ureq())
}

/// The connector of every `ureq` agent: a proxy, or the server itself, then [`Handshake`].
pub fn connector() -> impl Connector {
    connector_through(Handshake::default())
}

fn connector_through(handshake: Handshake) -> impl Connector {
    ().chain(ConnectProxyConnector::default())
        .chain(TcpConnector::default())
        .chain(handshake)
}

/// An agent that connects through [`connector`]. Start `config` from [`agent_config`].
pub fn agent(config: Config) -> Agent {
    Agent::with_parts(config, connector(), DefaultResolver::default())
}
