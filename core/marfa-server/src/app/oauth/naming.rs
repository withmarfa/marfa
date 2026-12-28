use rusqlite::Connection;
use url::{Host, Url};

use super::metadata_document::check_url;
use super::redirect::{is_registered, only_native_receives, origin};
use super::store::{self, Client};
use crate::app::clock::Stamp;
use crate::app::refusal::Result;

const VERIFIED_FOR_MS: i64 = 24 * 3_600_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SendsBack {
    Website(String),
    ThisDevice,
}

impl SendsBack {
    fn of(redirect_uri: &str) -> Option<SendsBack> {
        if only_native_receives(redirect_uri) {
            return Some(SendsBack::ThisDevice);
        }
        website_of(&Url::parse(redirect_uri).ok()?).map(SendsBack::Website)
    }

    pub fn every(redirect_uris: &[String]) -> Vec<SendsBack> {
        let mut places = Vec::new();
        for place in redirect_uris.iter().filter_map(|uri| SendsBack::of(uri)) {
            if !places.contains(&place) {
                places.push(place);
            }
        }
        places.sort_by_key(|place| *place == SendsBack::ThisDevice);
        places
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Mark {
    Verified { website: String },
    Unverified { sends_back: Option<SendsBack> },
}

impl Mark {
    pub fn of(tx: &Connection, client: &Client, redirect_uri: &str, now: Stamp) -> Result<Mark> {
        let fetched_at = store::document_fetched_at(tx, &client.id)?;
        Ok(
            match verified_website(client, redirect_uri, fetched_at, now) {
                Some(website) => Mark::Verified { website },
                None => Mark::Unverified {
                    sends_back: SendsBack::of(redirect_uri),
                },
            },
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppNamed {
    pub name: String,
    pub mark: Mark,
}

fn website_of(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

fn verified_website(
    client: &Client,
    redirect_uri: &str,
    fetched_at: Option<Stamp>,
    now: Stamp,
) -> Option<String> {
    let document = check_url(&client.id).ok()?;
    let Some(Host::Domain(_)) = document.host() else {
        return None;
    };
    let own = origin(document.as_str())?;
    let listed = &client.registration.redirect_uris;
    let stays = listed
        .iter()
        .all(|uri| origin(uri).is_some_and(|found| found == own));
    let age = now.ms().checked_sub(fetched_at?.ms())?;
    (stays && is_registered(listed, redirect_uri) && (0..=VERIFIED_FOR_MS).contains(&age))
        .then(|| website_of(&document))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::super::client::{GrantType, Registration, ResponseType};
    use super::super::redirect::AppKind;
    use super::super::scope::ScopeSet;
    use super::*;

    const ID: &str = "https://notes.example/client.json";
    const BACK: &str = "https://notes.example/callback";
    const FETCHED: i64 = 1_800_000_000_000;

    fn client(id: &str, redirects: &[&str]) -> Client {
        Client {
            id: id.to_string(),
            created_at: at(0),
            registration: Registration {
                application_type: AppKind::Native,
                grant_types: vec![GrantType::AuthorizationCode],
                response_types: vec![ResponseType::Code],
                redirect_uris: redirects.iter().map(|uri| (*uri).to_string()).collect(),
                scope: ScopeSet::default(),
                client_name: Some("Notes".to_string()),
                client_uri: None,
                logo_uri: None,
                tos_uri: None,
                policy_uri: None,
                contacts: Vec::new(),
                software_id: None,
                software_version: None,
            },
        }
    }

    fn at(after_ms: i64) -> Stamp {
        Stamp::from_ms(FETCHED + after_ms).unwrap()
    }

    fn asked(id: &str, redirects: &[&str], redirect_uri: &str) -> Option<String> {
        verified_website(&client(id, redirects), redirect_uri, Some(at(0)), at(1))
    }

    #[test]
    fn a_document_whose_redirects_stay_on_its_origin_is_verified_for_that_website() {
        assert_eq!(asked(ID, &[BACK], BACK).as_deref(), Some("notes.example"));
        let two = ["https://NOTES.example:443/a", BACK];
        assert_eq!(asked(ID, &two, BACK).as_deref(), Some("notes.example"));
        assert_eq!(
            asked(
                "https://notes.example:8443/client.json",
                &["https://notes.example:8443/callback"],
                "https://notes.example:8443/callback"
            )
            .as_deref(),
            Some("notes.example:8443")
        );
        assert_eq!(
            asked(
                "https://xn--bcher-kva.example/client.json",
                &["https://bücher.example/callback"],
                "https://bücher.example/callback"
            )
            .as_deref(),
            Some("xn--bcher-kva.example")
        );
    }

    #[test]
    fn one_redirect_off_the_origin_takes_the_mark_from_every_request() {
        for other in [
            "com.example.notes:/callback",
            "http://127.0.0.1/callback",
            "http://localhost/callback",
            "http://notes.example/callback",
            "https://notes.example:8443/callback",
            "https://notes.example./callback",
            "https://app.notes.example/callback",
            "https://notes.example.evil.example/callback",
            "not a uri",
        ] {
            assert_eq!(asked(ID, &[BACK, other], BACK), None, "{other}");
            assert_eq!(asked(ID, &[other, BACK], BACK), None, "{other}");
        }
    }

    #[test]
    fn a_redirect_the_document_does_not_list_is_not_verified() {
        assert_eq!(asked(ID, &[BACK], "https://notes.example/other"), None);
        assert_eq!(asked(ID, &[], BACK), None);
    }

    #[test]
    fn only_a_document_at_a_domain_name_is_verified() {
        for (id, back) in [
            ("https://93.184.216.34/c.json", "https://93.184.216.34/back"),
            (
                "https://[2606:4700::1111]/c.json",
                "https://[2606:4700::1111]/back",
            ),
        ] {
            assert!(check_url(id).is_ok(), "{id} is a client the server takes");
            assert_eq!(asked(id, &[back], back), None, "{id}");
        }
        for id in ["mcp_client_1", "http://notes.example/client.json"] {
            assert_eq!(asked(id, &[BACK], BACK), None, "{id}");
        }
    }

    #[test]
    fn a_copy_older_than_a_day_or_of_no_known_age_is_not_verified() {
        let app = client(ID, &[BACK]);
        let judged = |fetched, now| verified_website(&app, BACK, fetched, now).is_some();
        assert!(judged(Some(at(0)), at(VERIFIED_FOR_MS)));
        assert!(!judged(Some(at(0)), at(VERIFIED_FOR_MS + 1)));
        assert!(!judged(Some(at(1)), at(0)));
        assert!(!judged(None, at(0)));
    }

    #[test]
    fn every_place_is_given_once_with_this_device_last() {
        let uris = [
            "http://127.0.0.1/callback",
            "https://b.example/callback",
            "com.example.notes:/callback",
            "https://a.example:8443/callback",
            "https://B.example:443/other",
        ]
        .map(str::to_string);
        let website = |text: &str| SendsBack::Website(text.to_string());
        assert_eq!(
            SendsBack::every(&uris),
            [
                website("b.example"),
                website("a.example:8443"),
                SendsBack::ThisDevice
            ]
        );
    }

    #[test]
    fn a_request_sends_back_to_its_own_redirect() {
        let website = |text: &str| Some(SendsBack::Website(text.to_string()));
        for (uri, sends_back) in [
            ("https://NOTES.example/callback", website("notes.example")),
            (
                "https://notes.example:8443/a?b=c",
                website("notes.example:8443"),
            ),
            (
                "https://bücher.example/callback",
                website("xn--bcher-kva.example"),
            ),
            ("http://127.0.0.1:9/callback", Some(SendsBack::ThisDevice)),
            ("https://localhost/callback", Some(SendsBack::ThisDevice)),
            ("com.example.notes:/callback", Some(SendsBack::ThisDevice)),
            ("not a uri", None),
        ] {
            assert_eq!(SendsBack::of(uri), sends_back, "{uri}");
        }
    }
}
