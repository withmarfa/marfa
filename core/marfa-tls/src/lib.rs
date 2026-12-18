//! The TLS of every client Marfa's programs build: one crypto provider, which offers the hybrid
//! post-quantum key exchange `X25519MLKEM768` first, and the platform's certificate verifier.
//! It never installs a process-wide provider, so it changes nothing for the app it runs in.

#[cfg(any(test, feature = "testing"))]
pub mod testing;

use std::sync::Arc;

use rustls::ClientConfig;
use rustls::crypto::CryptoProvider;
use rustls_platform_verifier::BuilderVerifierExt;
use ureq::config::ConfigBuilder;
use ureq::tls::{RootCerts, TlsConfig};
use ureq::typestate::AgentScope;

/// The crypto provider: aws-lc-rs with its own defaults, `X25519MLKEM768` first.
pub fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

/// A client configuration offering `alpn`, in order. Fails when the platform's certificate
/// store cannot be read.
pub fn client_config(alpn: &[&[u8]]) -> Result<ClientConfig, rustls::Error> {
    let mut config = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()?
        .with_platform_verifier()?
        .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|protocol| protocol.to_vec()).collect();
    Ok(config)
}

/// The provider and the platform's verifier, for a `ureq` agent.
pub fn for_ureq() -> TlsConfig {
    TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(provider())
        .build()
}

/// Where every `ureq` agent starts: [`for_ureq`], and otherwise `ureq`'s defaults.
pub fn agent_config() -> ConfigBuilder<AgentScope> {
    ureq::Agent::config_builder().tls_config(for_ureq())
}
