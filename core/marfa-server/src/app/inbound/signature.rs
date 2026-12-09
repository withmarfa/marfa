use std::collections::BTreeSet;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, KeyInit, Mac};
use marfa_rules::plugin_connector::{HmacAlgorithm, HmacEncoding, Inbound, InboundSignature};
use sha1::Sha1;
use sha2::{Sha256, Sha512};
use subtle::ConstantTimeEq;

// Compared as text, so a digest with junk after it does not verify.
pub fn verifies(
    signature: &InboundSignature,
    secret: &str,
    body: &[u8],
    presented: Option<&str>,
) -> bool {
    if secret.is_empty() {
        return false;
    }
    let Some(presented) = presented else {
        return false;
    };
    if !presented.starts_with(&signature.prefix) {
        return false;
    }
    let digest = &presented[signature.prefix.len()..];
    let given = match signature.encoding {
        HmacEncoding::Hex => digest.to_ascii_lowercase(),
        HmacEncoding::Base64 => digest.to_string(),
    };
    let Some(mac) = mac_bytes(signature.algorithm, secret.as_bytes(), body) else {
        return false;
    };
    let expected = match signature.encoding {
        HmacEncoding::Hex => hex::encode(mac),
        HmacEncoding::Base64 => STANDARD.encode(mac),
    };
    let (given, expected) = (given.as_bytes(), expected.as_bytes());
    given.len() == expected.len() && bool::from(given.ct_eq(expected))
}

fn mac_bytes(algorithm: HmacAlgorithm, secret: &[u8], body: &[u8]) -> Option<Vec<u8>> {
    match algorithm {
        HmacAlgorithm::Sha256 => finish::<Hmac<Sha256>>(secret, body),
        HmacAlgorithm::Sha1 => finish::<Hmac<Sha1>>(secret, body),
        HmacAlgorithm::Sha512 => finish::<Hmac<Sha512>>(secret, body),
    }
}

fn finish<M>(secret: &[u8], body: &[u8]) -> Option<Vec<u8>>
where
    M: Mac + KeyInit,
{
    let mut mac = M::new_from_slice(secret).ok()?;
    mac.update(body);
    Some(mac.finalize().into_bytes().to_vec())
}

pub fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

pub fn declines(
    inbound: &Inbound,
    headers: &[(String, String)],
    enabled: &BTreeSet<String>,
) -> bool {
    let mut named = headers
        .iter()
        .filter(|(key, _)| key == &inbound.event_header);
    let Some((_, value)) = named.next() else {
        return false;
    };
    if named.next().is_some() {
        return false;
    }
    let event = value.as_str();
    if inbound.when_any_kind.iter().any(|value| value == event) {
        return enabled.is_empty();
    }
    let mut readers = false;
    let mut open = false;
    for (kind, values) in &inbound.events {
        if values.iter().any(|value| value == event) {
            readers = true;
            open |= enabled.contains(kind);
        }
    }
    readers && !open
}

pub fn same_secret(left: &str, right: &str) -> bool {
    left.len() == right.len() && bool::from(left.as_bytes().ct_eq(right.as_bytes()))
}
