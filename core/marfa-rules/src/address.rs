//! The form two addresses of one web page share, so a lookup by address finds the page however it was written.

use url::{Host, Url, form_urlencoded};

const TRACKING: [&str; 28] = [
    "fbclid",
    "gclid",
    "gclsrc",
    "dclid",
    "gbraid",
    "wbraid",
    "msclkid",
    "twclid",
    "ttclid",
    "li_fat_id",
    "epik",
    "yclid",
    "igshid",
    "igsh",
    "srsltid",
    "mc_cid",
    "mc_eid",
    "_ga",
    "_gl",
    "_hsenc",
    "_hsmi",
    "__hstc",
    "__hssc",
    "__hsfp",
    "mkt_tok",
    "oly_anon_id",
    "oly_enc_id",
    "vero_id",
];

/// The normalized form of an absolute URL, or `None` when `text` is not one.
///
/// Two addresses of one web page share it: `http` and `https`, a leading `www.`, credentials,
/// the default port, trailing slashes, the fragment (unless a hash route), tracking parameters
/// and query order make no difference. Another scheme keeps its parsed form.
pub fn normalized(text: &str) -> Option<String> {
    let kept: String = text
        .trim()
        .chars()
        .filter(|ch| !matches!(ch, '\t' | '\n' | '\r'))
        .collect();
    let mut url = Url::parse(&kept).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        if !url.cannot_be_a_base() {
            let path = escapes_normalized(url.path());
            url.set_path(&path);
        }
        if let Some(fragment) = url.fragment().map(escapes_normalized) {
            url.set_fragment(Some(&fragment));
        }
        return Some(url.into());
    }
    url.set_scheme("https").ok()?;
    if url.port() == Some(443) {
        url.set_port(None).ok()?;
    }
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    if let Some(Host::Domain(host)) = url.host() {
        let host = host.strip_suffix('.').unwrap_or(host);
        let host = match host.strip_prefix("www.") {
            Some(rest) if rest.contains('.') => rest,
            _ => host,
        }
        .to_string();
        url.set_host(Some(&host)).ok()?;
    }
    let path = escapes_normalized(url.path().trim_end_matches('/'));
    url.set_path(if path.is_empty() { "/" } else { &path });
    let fragment = url.fragment().map(|fragment| {
        let fragment = fragment.split(":~:").next().unwrap_or_default();
        escapes_normalized(fragment)
    });
    url.set_fragment(
        fragment
            .as_deref()
            .filter(|fragment| fragment.starts_with(['/', '!'])),
    );
    let mut pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| !is_tracking(name))
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    pairs.sort_by(|(one, _), (other, _)| one.cmp(other));
    if pairs.is_empty() {
        url.set_query(None);
    } else {
        let query = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(&pairs)
            .finish();
        url.set_query(Some(&query));
    }
    Some(url.into())
}

fn is_tracking(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("utm_") || TRACKING.contains(&name.as_str())
}

// RFC 3986 6.2.2.2: an escaped unreserved character is the character, and other escapes take uppercase hex.
fn escapes_normalized(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut kept = String::with_capacity(text.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        match escaped {
            Some(byte) if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) => {
                kept.push(char::from(byte));
                at += 3;
            }
            Some(byte) => {
                kept.push_str(&format!("%{byte:02X}"));
                at += 3;
            }
            None => {
                let ch = text[at..].chars().next().unwrap_or_default();
                kept.push(ch);
                at += ch.len_utf8().max(1);
            }
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::normalized;

    const SAME_PAGE: &[(&str, &str)] = &[
        ("https://example.com/a", "https://example.com/a"),
        ("http://example.com/a", "https://example.com/a"),
        ("https://www.example.com/a", "https://example.com/a"),
        ("https://example.com/a/", "https://example.com/a"),
        ("https://example.com/a//", "https://example.com/a"),
        ("https://example.com", "https://example.com/"),
        ("https://example.com/", "https://example.com/"),
        ("https://example.com/a#top", "https://example.com/a"),
        ("https://example.com/a#", "https://example.com/a"),
        ("https://example.com/a?", "https://example.com/a"),
        (
            "https://www.example.com/a/?utm_source=x&utm_medium=y#top",
            "https://example.com/a",
        ),
        (
            "https://example.com/a?UTM_Source=x&fbclid=1&gclid=2",
            "https://example.com/a",
        ),
        (
            "https://example.com/a?vero_id=1&_hsenc=2&mc_eid=3",
            "https://example.com/a",
        ),
        (
            "https://example.com/a?b=2&a=1",
            "https://example.com/a?a=1&b=2",
        ),
        (
            "https://example.com/a?a=1&b=2",
            "https://example.com/a?a=1&b=2",
        ),
        (
            "https://example.com/a?b=1&a=2&b=0",
            "https://example.com/a?a=2&b=1&b=0",
        ),
        (
            "https://example.com/a?ref=home&si=x",
            "https://example.com/a?ref=home&si=x",
        ),
        (
            "https://example.com/a?q=two+words",
            "https://example.com/a?q=two+words",
        ),
        (
            "https://example.com/a?q=two%20words",
            "https://example.com/a?q=two+words",
        ),
        ("https://example.com:443/a", "https://example.com/a"),
        ("http://example.com:80/a", "https://example.com/a"),
        ("http://example.com:443/a", "https://example.com/a"),
        ("https://example.com:8443/a", "https://example.com:8443/a"),
        ("https://example.com./a", "https://example.com/a"),
        ("HTTPS://WWW.Example.COM/A", "https://example.com/A"),
        ("https://user:secret@example.com/a", "https://example.com/a"),
        (
            "https://bücher.example/a",
            "https://xn--bcher-kva.example/a",
        ),
        (
            "https://www.bücher.example/a",
            "https://xn--bcher-kva.example/a",
        ),
        ("https://www.com/a", "https://www.com/a"),
        ("https://www.example.com./a", "https://example.com/a"),
        ("https://127.0.0.1/a", "https://127.0.0.1/a"),
        ("https://[::1]/a", "https://[::1]/a"),
        ("https://example.com/a/../b", "https://example.com/b"),
        ("https://example.com/%7euser", "https://example.com/~user"),
        ("https://example.com/%7Euser", "https://example.com/~user"),
        (
            "https://example.com/caf%c3%a9",
            "https://example.com/caf%C3%A9",
        ),
        ("https://example.com/café", "https://example.com/caf%C3%A9"),
        ("https://example.com/a%2fb", "https://example.com/a%2Fb"),
        ("https://example.com/#/inbox", "https://example.com/#/inbox"),
        (
            "https://example.com/#!/inbox",
            "https://example.com/#!/inbox",
        ),
        ("https://example.com/#/a%7eb", "https://example.com/#/a~b"),
        (
            "https://example.com/a#:~:text=quote",
            "https://example.com/a",
        ),
        (
            "https://example.com/a#top:~:text=quote",
            "https://example.com/a",
        ),
        (
            "https://example.com/#/inbox:~:text=quote",
            "https://example.com/#/inbox",
        ),
        ("  https://example.com/a \n", "https://example.com/a"),
        ("https://exa\tmple.com/a\r\n", "https://example.com/a"),
        ("ftp://Example.com/a/", "ftp://example.com/a/"),
        ("ftp://example.com/a#top", "ftp://example.com/a#top"),
        ("mailto:Someone@Example.com", "mailto:Someone@Example.com"),
        ("urn:isbn:0451450523", "urn:isbn:0451450523"),
        ("file:///tmp/a%7eb", "file:///tmp/a~b"),
    ];

    #[test]
    fn addresses_of_one_page_take_one_form() {
        for (text, expected) in SAME_PAGE {
            assert_eq!(normalized(text).as_deref(), Some(*expected), "{text:?}");
        }
    }

    #[test]
    fn other_content_stays_apart() {
        let apart = [
            (
                "https://example.com/a?page=2",
                "https://example.com/a?page=3",
            ),
            (
                "https://example.com/watch?v=1",
                "https://example.com/watch?v=2",
            ),
            ("https://example.com/#/inbox", "https://example.com/#/sent"),
            ("https://example.com/a", "https://example.com/A"),
            ("https://example.com/a?ref=x", "https://example.com/a"),
            ("https://example.com/a", "https://example.com:8443/a"),
            ("https://sub.example.com/a", "https://example.com/a"),
            ("ftp://example.com/a", "https://example.com/a"),
        ];
        for (one, other) in apart {
            assert_ne!(normalized(one), normalized(other), "{one:?} and {other:?}");
            assert!(normalized(one).is_some() && normalized(other).is_some());
        }
    }

    #[test]
    fn text_that_is_not_an_absolute_url_has_no_form() {
        for text in [
            "",
            "   ",
            "example.com/a",
            "/a/b",
            "not a url",
            "https://",
            "https://exa mple.com/",
            "http://[::1/",
        ] {
            assert_eq!(normalized(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_very_long_address_keeps_its_path() {
        let path = "a".repeat(20_000);
        let text = format!("https://www.example.com/{path}/?utm_source=x");
        assert_eq!(
            normalized(&text),
            Some(format!("https://example.com/{path}"))
        );
    }
}
