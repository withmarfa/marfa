use std::iter::successors;
use std::str::FromStr;

use cms::content_info::ContentInfo;
use cms::signed_data::{SignedData, SignerIdentifier};
use serde::Deserialize;
use serde_json::Value;
use sigstore_verify::trust_root::TrustedRoot;
use sigstore_verify::types::bundle::VerificationMaterialContent;
use sigstore_verify::types::{Bundle, DerCertificate, KindVersion, MediaType};
use x509_cert::Certificate;
use x509_cert::der::asn1::OctetString;
use x509_cert::der::{Any, Decode};
use x509_cert::ext::pkix::{
    AuthorityKeyIdentifier, SignedCertificateTimestampList, SubjectKeyIdentifier,
};

// The library's error says which format it does not know only in its text, so the members are read on their own.
pub fn kind(bundle: &Value) -> bool {
    let media_type = bundle["mediaType"].as_str().is_some_and(|named| {
        named.starts_with("application/vnd.dev.sigstore.bundle")
            && MediaType::from_str(named).is_err()
    });
    let entries = bundle["verificationMaterial"]["tlogEntries"].as_array();
    let entry_kind = entries.into_iter().flatten().any(|entry| {
        let named = &entry["kindVersion"];
        named["kind"].is_string()
            && named["version"].is_string()
            && KindVersion::deserialize(named).is_err()
    });
    media_type || entry_kind
}

// What `bundle` names that `root` does not hold. A key the root holds is known whatever its validity window.
pub fn named(bundle: &Bundle, root: &TrustedRoot) -> Option<&'static str> {
    let leaf = read(bundle.signing_certificate()?)?;
    let material = &bundle.verification_material;
    let unknown_log = material
        .tlog_entries
        .iter()
        .any(|entry| !root.tlogs.iter().any(|log| log.log_id == entry.log_id));
    let unknown_ct_log = certificate_logs(&leaf).iter().any(|named| {
        !root
            .ctlogs
            .iter()
            .any(|log| log.log_id.key_id.as_bytes() == named)
    });
    let unknown_tsa = material
        .timestamp_verification_data
        .rfc3161_timestamps
        .iter()
        .filter_map(|stamp| timestamp_signer(stamp.signed_timestamp.as_bytes()))
        .any(|signer| !signs_timestamps(&signer, root));
    let unknown_authority = authority_is_unknown(&leaf, &material.content, root);
    [
        (unknown_log, "a transparency log"),
        (unknown_authority, "a certificate authority"),
        (unknown_ct_log, "a certificate transparency log"),
        (unknown_tsa, "a timestamp authority"),
    ]
    .into_iter()
    .find_map(|(unknown, what)| unknown.then_some(what))
}

fn read(certificate: &DerCertificate) -> Option<Certificate> {
    Certificate::from_der(certificate.as_bytes()).ok()
}

fn own_key(certificate: &Certificate) -> Option<OctetString> {
    let held = certificate.tbs_certificate.get::<SubjectKeyIdentifier>();
    Some(held.ok()??.1.0)
}

fn issuer_key(certificate: &Certificate) -> Option<OctetString> {
    let held = certificate.tbs_certificate.get::<AuthorityKeyIdentifier>();
    held.ok()??.1.key_identifier
}

pub fn authority_keys(root: &TrustedRoot) -> Vec<OctetString> {
    root.certificate_authorities
        .iter()
        .flat_map(|authority| &authority.cert_chain.certificates)
        .filter_map(|held| own_key(&read(&held.raw_bytes)?))
        .collect()
}

// By key identifier, because Sigstore has given several authorities one name.
fn authority_is_unknown(
    leaf: &Certificate,
    material: &VerificationMaterialContent,
    root: &TrustedRoot,
) -> bool {
    let carried: Vec<_> = match material {
        VerificationMaterialContent::X509CertificateChain { certificates } => certificates
            .iter()
            .filter_map(|held| read(&held.raw_bytes))
            .map(|held| (own_key(&held), issuer_key(&held)))
            .collect(),
        _ => Vec::new(),
    };
    let above = |key: &OctetString| {
        let issuer = carried.iter().find(|(own, _)| own.as_ref() == Some(key));
        issuer?.1.clone()
    };
    // `take` ends a chain that leads back to itself.
    let named: Vec<_> = successors(issuer_key(leaf), above)
        .take(carried.len() + 1)
        .collect();
    let known = authority_keys(root);
    !named.is_empty() && !named.iter().any(|key| known.contains(key))
}

fn certificate_logs(leaf: &Certificate) -> Vec<[u8; 32]> {
    let listed = leaf
        .tbs_certificate
        .get::<SignedCertificateTimestampList>()
        .ok()
        .flatten()
        .and_then(|(_, list)| list.parse_timestamps().ok());
    listed
        .iter()
        .flatten()
        .filter_map(|held| Some(held.parse_timestamp().ok()?.log_id.key_id))
        .collect()
}

fn timestamp_signer(token: &[u8]) -> Option<SignerIdentifier> {
    // RFC 3161: the token alone, or the authority's whole answer, which holds it after a status.
    let token: ContentInfo = ContentInfo::from_der(token)
        .ok()
        .or_else(|| Vec::<Any>::from_der(token).ok()?.get(1)?.decode_as().ok())?;
    let signed: SignedData = token.content.decode_as().ok()?;
    Some(signed.signer_infos.0.get(0)?.sid.clone())
}

fn signs_timestamps(signer: &SignerIdentifier, root: &TrustedRoot) -> bool {
    root.timestamp_authorities
        .iter()
        .filter_map(|authority| read(&authority.cert_chain.certificates.first()?.raw_bytes))
        .any(|held| match signer {
            SignerIdentifier::IssuerAndSerialNumber(named) => {
                held.tbs_certificate.issuer == named.issuer
                    && held.tbs_certificate.serial_number == named.serial_number
            }
            SignerIdentifier::SubjectKeyIdentifier(named) => {
                own_key(&held).as_ref() == Some(&named.0)
            }
        })
}
