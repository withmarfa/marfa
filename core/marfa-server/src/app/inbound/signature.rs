use std::collections::BTreeSet;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, KeyInit, Mac};
use marfa_rules::plugin_connector::{HmacAlgorithm, HmacEncoding, Inbound, InboundSignature};
use sha1::Sha1;
use sha2::{Sha256, Sha512};
use subtle::ConstantTimeEq;

pub fn verifies(
    signature: &InboundSignature,
    secret: &str,
    body: &[u8],
    headers: &[(String, String)],
) -> bool {
    verifies_against(signature, headers, || {
        mac_bytes(signature.algorithm, secret.as_bytes(), body)
    })
}

fn verifies_against(
    signature: &InboundSignature,
    headers: &[(String, String)],
    mac: impl FnOnce() -> Option<Vec<u8>>,
) -> bool {
    let mut presented = headers
        .iter()
        .filter(|(name, _)| *name == signature.header)
        .peekable();
    if presented.peek().is_none() {
        return false;
    }
    let Some(mac) = mac() else {
        return false;
    };
    let expected = match signature.encoding {
        HmacEncoding::Hex => hex::encode(mac),
        HmacEncoding::Base64 => STANDARD.encode(mac),
    };
    presented.any(|(_, value)| same_digest(signature, expected.as_bytes(), value))
}

// Compared as text, so a digest with junk after it does not verify.
fn same_digest(signature: &InboundSignature, expected: &[u8], presented: &str) -> bool {
    let Some(digest) = presented.strip_prefix(&signature.prefix) else {
        return false;
    };
    let given = match signature.encoding {
        HmacEncoding::Hex => digest.to_ascii_lowercase(),
        HmacEncoding::Base64 => digest.to_string(),
    };
    let given = given.as_bytes();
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
    if inbound.unread.iter().any(|value| value == event) {
        return true;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn signature() -> InboundSignature {
        InboundSignature {
            header: "x-signature".into(),
            algorithm: HmacAlgorithm::Sha256,
            encoding: HmacEncoding::Hex,
            prefix: "sha256=".into(),
            secret: "signing_secret".into(),
        }
    }

    fn signed(body: &[u8]) -> String {
        let mac = mac_bytes(HmacAlgorithm::Sha256, b"secret", body).unwrap();
        format!("sha256={}", hex::encode(mac))
    }

    fn headers(values: &[&str]) -> Vec<(String, String)> {
        values
            .iter()
            .map(|value| ("x-signature".to_string(), (*value).to_string()))
            .collect()
    }

    #[test]
    fn a_repeated_signature_header_verifies_when_any_value_does_in_either_order() {
        let good = signed(b"body");
        let check = |values: &[&str]| verifies(&signature(), "secret", b"body", &headers(values));
        assert!(check(&["sha256=00", &good]));
        assert!(check(&[&good, "sha256=00"]));
        assert!(check(&[&good]));
        assert!(!check(&["sha256=00", "sha256=11"]));
        assert!(!check(&[]));
        assert!(!check(&[&format!("{good}zz")]));
        let other = vec![("x-other".to_string(), good.clone())];
        assert!(!verifies(&signature(), "secret", b"body", &other));
    }

    #[test]
    fn the_mac_is_computed_once_however_many_values_the_header_carries() {
        let good = signed(b"body");
        let values = headers(&["sha256=00", "sha256=11", "sha256=22", &good]);
        let computed = std::cell::Cell::new(0);
        let counted = || {
            computed.set(computed.get() + 1);
            mac_bytes(HmacAlgorithm::Sha256, b"secret", b"body")
        };
        assert!(verifies_against(&signature(), &values, counted));
        assert_eq!(computed.get(), 1);
        let forged = headers(&["sha256=00", "sha256=11", "sha256=22"]);
        let counted = || {
            computed.set(computed.get() + 1);
            mac_bytes(HmacAlgorithm::Sha256, b"secret", b"body")
        };
        assert!(!verifies_against(&signature(), &forged, counted));
        assert_eq!(computed.get(), 2);
    }
}
