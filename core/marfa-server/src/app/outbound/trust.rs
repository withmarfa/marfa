//! The `trust:<host>` test fault: a connection to that host accepts one certificate, byte for byte.

use std::sync::Arc;

use marfa_tls::Handshake;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::verify_server_name;
use rustls::crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, SignatureScheme};
use ureq::unversioned::transport::{Connector, TcpConnector};
use x509_parser::certificate::X509Certificate;
use x509_parser::prelude::FromDer;

pub(super) fn connector(
    certificate: CertificateDer<'static>,
) -> Result<impl Connector, ureq::Error> {
    Ok(
        ().chain(TcpConnector::default())
            .chain(handshake(certificate)?),
    )
}

#[allow(
    clippy::disallowed_methods,
    reason = "app::outbound builds every outbound client"
)]
fn handshake(certificate: CertificateDer<'static>) -> Result<Handshake, ureq::Error> {
    let provider = marfa_tls::provider();
    let algorithms = provider.signature_verification_algorithms;
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Exactly {
            certificate,
            algorithms,
        }))
        .with_no_client_auth();
    Ok(Handshake::with(config))
}

/// The certificate pin replaces the chain to a trusted root.
#[derive(Debug)]
struct Exactly {
    certificate: CertificateDer<'static>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for Exactly {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if end_entity.as_ref() != self.certificate.as_ref() {
            return Err(rustls::Error::InvalidCertificate(
                CertificateError::UnknownIssuer,
            ));
        }
        verify_server_name(&ParsedCertificate::try_from(end_entity)?, server_name)?;
        serves_now(end_entity, now).map_err(rustls::Error::InvalidCertificate)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

fn serves_now(end_entity: &CertificateDer<'_>, now: UnixTime) -> Result<(), CertificateError> {
    let (_, certificate) = X509Certificate::from_der(end_entity.as_ref())
        .map_err(|_| CertificateError::BadEncoding)?;
    let now = i64::try_from(now.as_secs()).map_err(|_| CertificateError::Expired)?;
    // webpki refuses an extension it cannot read and a date before 1970; x509-parser reads both as absent or valid.
    if certificate
        .extensions()
        .iter()
        .any(|extension| extension.parsed_extension().error().is_some())
    {
        return Err(CertificateError::BadEncoding);
    }
    let validity = certificate.validity();
    if validity.not_before.timestamp() < 0 || validity.not_after.timestamp() < 0 {
        return Err(CertificateError::BadEncoding);
    }
    if now < validity.not_before.timestamp() {
        return Err(CertificateError::NotValidYet);
    }
    if now > validity.not_after.timestamp() {
        return Err(CertificateError::Expired);
    }
    let constraints = certificate
        .basic_constraints()
        .map_err(|_| CertificateError::BadEncoding)?;
    if constraints.is_some_and(|constraints| constraints.value.ca) {
        return Err(CertificateError::InvalidPurpose);
    }
    let usages = certificate
        .extended_key_usage()
        .map_err(|_| CertificateError::BadEncoding)?;
    if usages.is_some_and(|usages| !usages.value.server_auth) {
        return Err(CertificateError::InvalidPurpose);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_pinned_certificate_production_would_refuse_does_not_serve() {
        let mut serving =
            rcgen::CertificateParams::new(vec!["a.test".to_string()]).expect("params");
        serving.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let mut unreadable = serving.clone();
        unreadable.custom_extensions = vec![rcgen::CustomExtension::from_oid_content(
            &[2, 5, 29, 19],
            vec![0xff, 0x00],
        )];
        let mut before_1970 = serving.clone();
        before_1970.not_before = rcgen::date_time_ymd(1969, 12, 31);
        let now = UnixTime::since_unix_epoch(Duration::from_secs(1_800_000_000));
        for (params, serves) in [(unreadable, false), (before_1970, false), (serving, true)] {
            let key = rcgen::KeyPair::generate().expect("a key");
            let certificate = params.self_signed(&key).expect("a certificate");
            let outcome = serves_now(certificate.der(), now);
            assert_eq!(outcome.is_ok(), serves, "{outcome:?}");
        }
    }
}
