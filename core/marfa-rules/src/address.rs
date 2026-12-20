//! The form two addresses of one web page share, so a lookup by address finds the page however it was written.

use percent_encoding::percent_decode;
use url::{Host, Url, form_urlencoded};

/// Names the rules [`normalized`] applies; a release that changes what any address normalizes to raises it.
pub const RULES_VERSION: u32 = 1;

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

const YOUTUBE: &[&str] = &["si", "feature", "pp"];

// Each host, and with a leading dot each host below it, drops these parameters beside `TRACKING`.
const SITE_TRACKING: &[(&str, &[&str])] = &[
    ("youtube.com", YOUTUBE),
    ("m.youtube.com", YOUTUBE),
    ("music.youtube.com", YOUTUBE),
    ("youtu.be", YOUTUBE),
    ("open.spotify.com", &["si"]),
    ("medium.com", &["source"]),
    (".medium.com", &["source"]),
];

/// The normalized form of an absolute URL, or `None` when `text` is not one.
///
/// Two addresses of one web page share it: `http` and `https`, a leading `www.`, credentials,
/// the default port, trailing slashes, an in-page anchor, tracking parameters and query order
/// make no difference. Another scheme keeps its parsed form, with its escapes normalized.
pub fn normalized(text: &str) -> Option<String> {
    let kept: String = text
        .trim()
        .chars()
        .filter(|ch| !matches!(ch, '\t' | '\n' | '\r'))
        .collect();
    let mut url = Url::parse(&kept).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        let path = escapes_normalized(url.path());
        url.set_path(&path);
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
    url.set_fragment(fragment.as_deref().filter(|fragment| is_route(fragment)));
    let site = url.host_str().map(site_tracking).unwrap_or_default();
    let query = url.query().map(|query| sorted_query(query, site));
    url.set_query(query.as_deref().filter(|query| !query.is_empty()));
    Some(url.into())
}

// An in-page anchor such as `#History` or `#L10` names a place on the page; a fragment with any of these
// characters selects content, as an app's hash route or a sheet's `#gid=0` does.
fn is_route(fragment: &str) -> bool {
    fragment.contains(['/', '!', '=', '&', '?'])
}

fn site_tracking(host: &str) -> &'static [&'static str] {
    SITE_TRACKING
        .iter()
        .find(|(site, _)| match site.strip_prefix('.') {
            Some(parent) => host
                .strip_suffix(parent)
                .is_some_and(|below| below.ends_with('.')),
            None => host == *site,
        })
        .map(|(_, names)| *names)
        .unwrap_or_default()
}

// Decoded to bytes, not text, so two values that are not UTF-8 stay apart; written back as a browser's
// `URLSearchParams` writes them (application/x-www-form-urlencoded).
fn sorted_query(query: &str, site: &[&str]) -> String {
    let decoded = |text: &str| -> Vec<u8> {
        let spaced = text.replace('+', " ");
        percent_decode(spaced.as_bytes()).collect()
    };
    let mut pairs: Vec<(Vec<u8>, Vec<u8>)> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decoded(name), decoded(value))
        })
        .filter(|(name, _)| !is_tracking(name, site))
        .collect();
    pairs.sort_by(|(one, _), (other, _)| one.cmp(other));
    pairs
        .iter()
        .map(|(name, value)| {
            let name: String = form_urlencoded::byte_serialize(name).collect();
            let value: String = form_urlencoded::byte_serialize(value).collect();
            format!("{name}={value}")
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn is_tracking(name: &[u8], site: &[&str]) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with(b"utm_")
        || TRACKING
            .iter()
            .chain(site)
            .any(|tracking| tracking.as_bytes() == name)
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
            .filter(|digits| digits.iter().all(u8::is_ascii_hexdigit))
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
    use super::{RULES_VERSION, normalized};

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
        ("mailto:a%7eb@example.com", "mailto:a~b@example.com"),
        ("mailto:a~b@example.com", "mailto:a~b@example.com"),
        ("mailto:a%2fb@example.com", "mailto:a%2Fb@example.com"),
        ("urn:a%7Eb", "urn:a~b"),
        ("https://example.com/%+1", "https://example.com/%+1"),
        ("https://example.com/%-1", "https://example.com/%-1"),
        ("https://example.com/a?q=%E9", "https://example.com/a?q=%E9"),
        ("https://example.com/a?q=%e9", "https://example.com/a?q=%E9"),
        (
            "https://example.com/a?b=%FF&a=%E8",
            "https://example.com/a?a=%E8&b=%FF",
        ),
        (
            "https://example.com/a?%E9=1&a=2",
            "https://example.com/a?a=2&%E9=1",
        ),
        ("https://example.com/a?flag", "https://example.com/a?flag="),
        (
            "https://example.com/a?q=a%2Bb",
            "https://example.com/a?q=a%2Bb",
        ),
        ("https://example.com/a#History", "https://example.com/a"),
        ("https://example.com/a#L10", "https://example.com/a"),
        (
            "https://example.com/mail/u/0/#inbox/FMfcgz",
            "https://example.com/mail/u/0#inbox/FMfcgz",
        ),
        (
            "https://example.com/#NOTE/1a2b",
            "https://example.com/#NOTE/1a2b",
        ),
        (
            "https://example.com/d/1/edit#heading=h.x1",
            "https://example.com/d/1/edit#heading=h.x1",
        ),
        (
            "https://example.com/d/1/edit#gid=0",
            "https://example.com/d/1/edit#gid=0",
        ),
        ("https://example.com/#a&b", "https://example.com/#a&b"),
        ("https://example.com/#a?b", "https://example.com/#a?b"),
        (
            "https://example.com/a#History:~:text=quote",
            "https://example.com/a",
        ),
        (
            "https://example.com/a#gid=0:~:text=quote",
            "https://example.com/a#gid=0",
        ),
        (
            "https://www.youtube.com/watch?v=1&si=x&feature=share&pp=y",
            "https://youtube.com/watch?v=1",
        ),
        (
            "https://m.youtube.com/watch?v=1&si=x",
            "https://m.youtube.com/watch?v=1",
        ),
        (
            "https://music.youtube.com/watch?v=1&feature=share",
            "https://music.youtube.com/watch?v=1",
        ),
        ("https://youtu.be/1?si=x&t=4", "https://youtu.be/1?t=4"),
        (
            "https://open.spotify.com/track/1?si=x",
            "https://open.spotify.com/track/1",
        ),
        (
            "https://medium.com/p/1?source=rss",
            "https://medium.com/p/1",
        ),
        (
            "https://blog.medium.com/p/1?source=rss",
            "https://blog.medium.com/p/1",
        ),
        (
            "https://example.com/a?si=x&source=y&feature=z",
            "https://example.com/a?feature=z&si=x&source=y",
        ),
        (
            "https://open.spotify.com/track/1?source=x",
            "https://open.spotify.com/track/1?source=x",
        ),
        (
            "https://notmedium.com/p/1?source=x",
            "https://notmedium.com/p/1?source=x",
        ),
    ];

    #[test]
    fn addresses_of_one_page_take_one_form() {
        let wrong: Vec<_> = SAME_PAGE
            .iter()
            .map(|(text, expected)| (text, expected, normalized(text)))
            .filter(|(_, expected, got)| got.as_deref() != Some(**expected))
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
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
            (
                "https://example.com/mail/u/0/#inbox/1",
                "https://example.com/mail/u/0/#inbox/2",
            ),
            ("https://example.com/a?q=%E9", "https://example.com/a?q=%E8"),
            ("https://example.com/a?q=%E9", "https://example.com/a?q=%FF"),
            ("https://example.com/a?%E9=1", "https://example.com/a?%E8=1"),
            ("https://example.com/%+1", "https://example.com/%01"),
            ("https://example.com/a", "https://example.com/A"),
            ("https://example.com/a?ref=x", "https://example.com/a"),
            ("https://example.com/a", "https://example.com:8443/a"),
            ("https://sub.example.com/a", "https://example.com/a"),
            ("ftp://example.com/a", "https://example.com/a"),
        ];
        let together: Vec<_> = apart
            .iter()
            .filter(|(one, other)| {
                normalized(one).is_none() || normalized(one) == normalized(other)
            })
            .collect();
        assert!(together.is_empty(), "{together:#?}");
    }

    // Each output is what `URLSearchParams.sort()` then `toString()` gives for the query in Node 26, which follows the WHATWG URL standard.
    #[test]
    fn a_utf8_query_sorts_as_a_browser_sorts_it() {
        for (query, sorted) in [
            (
                "b=%C3%A9&a=1&%C3%A9=2&a=0&c=x+y%20z",
                "a=1&a=0&b=%C3%A9&c=x+y+z&%C3%A9=2",
            ),
            (
                "z=~*-._!'()&y=%2B&x=a b",
                "x=a+b&y=%2B&z=%7E*-._%21%27%28%29",
            ),
            ("%E4%B8%AD=1&%C3%A9=2&b=3", "b=3&%C3%A9=2&%E4%B8%AD=1"),
        ] {
            assert_eq!(
                normalized(&format!("https://example.com/a?{query}")),
                Some(format!("https://example.com/a?{sorted}")),
                "{query:?}"
            );
        }
    }

    // Changing what any case normalizes to changes which stored addresses match, so it needs a new version.
    #[test]
    fn the_rules_version_moves_with_the_cases() {
        use sha2::{Digest as _, Sha256};
        let mut hasher = Sha256::new();
        for (text, expected) in SAME_PAGE {
            hasher.update(format!("{text}\n{expected}\n"));
        }
        let pinned = (RULES_VERSION, hex::encode(hasher.finalize()));
        assert_eq!(
            pinned,
            (
                1,
                String::from("3eb2f5406d7e5d1a8328aef76e433bf25071584bc464d5da0ed598f01901ead0")
            ),
            "raise RULES_VERSION when a case's form changes, then pin both"
        );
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
