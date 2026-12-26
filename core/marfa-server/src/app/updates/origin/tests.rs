//! The server's use of the proof GitHub recorded for release 0.0.121.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use marfa_proof::MARFA_RELEASES;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::*;
use crate::app::faults::Faults;

const PROOF: &str =
    include_str!("../../../../../marfa-proof/fixtures/marfa-0.0.121-checksums.txt.sigstore.json");
const CHECKSUMS: &str =
    include_str!("../../../../../marfa-proof/fixtures/marfa-0.0.121-checksums.txt");
const VERSION: &str = "0.0.121";

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn listed(name: &str) -> String {
    CHECKSUMS
        .lines()
        .find_map(|line| line.strip_suffix(name))
        .map(|hash| hash.trim().to_string())
        .unwrap()
}

fn judged(proof: &[u8], version: &str, sha256: &str) -> Result<Vouched, String> {
    judge_proof(proof, ReleaseProof::Sigstore, version, sha256)
}

fn real() -> Result<Vouched, String> {
    judged(PROOF.as_bytes(), VERSION, &digest(CHECKSUMS.as_bytes()))
}

#[test]
fn the_proof_of_a_published_release_vouches_for_its_checksums_and_each_archive() {
    let vouched = real().unwrap();
    for platform in ["darwin-arm64", "linux-x86_64", "linux-aarch64"] {
        let name = release::archive_name(VERSION, platform);
        vouched.covers(&name, &listed(&name)).unwrap();
    }
}

#[test]
fn an_archive_the_proof_does_not_name_with_these_bytes_is_refused() {
    let vouched = real().unwrap();
    let linux = release::archive_name(VERSION, "linux-x86_64");
    let arm = release::archive_name(VERSION, "linux-aarch64");
    for (name, sha256) in [
        (linux.as_str(), digest(b"another archive")),
        // Another subject's bytes under this name.
        (linux.as_str(), listed(&arm)),
        ("marfa-0.0.121-windows.tar.gz", listed(&linux)),
    ] {
        let why = vouched.covers(name, &sha256).unwrap_err();
        assert!(why.contains("does not name this"), "{why}");
    }
    vouched.covers(&linux, &listed(&linux)).unwrap();
}

#[test]
fn the_proof_of_a_subject_that_is_not_the_checksum_file_is_refused() {
    // The proof names every archive too, so only the name tells the checksum file apart.
    let linux = release::archive_name(VERSION, "linux-x86_64");
    let why = judged(PROOF.as_bytes(), VERSION, &listed(&linux)).unwrap_err();
    assert!(why.contains("does not name this"), "{why}");
}

#[test]
fn a_proof_naming_a_log_this_server_does_not_know_says_how_to_install_the_release_by_hand() {
    let unlisted = PROOF.replace("wNI9atQGlz", "AAAAAAAAAA");
    let why = judged(unlisted.as_bytes(), VERSION, &digest(CHECKSUMS.as_bytes())).unwrap_err();
    assert_eq!(
        why,
        "The proof of release 0.0.121's origin could not be checked, so nothing was changed: it names a transparency log this version does not know. This server may be too old to check it, and a newer Marfa may be able to. To install the release by hand, run the install script on this server's host with `MARFA_VERSION=0.0.121` and `MARFA_REQUIRE_PROOF=1`, which checks the proof with the GitHub CLI or cosign, then run `marfa server upgrade`."
    );
    real().unwrap();
}

#[test]
fn a_stand_ins_proof_is_not_one_without_its_fault() {
    let run = MARFA_RELEASES.run(VERSION);
    let sums = digest(CHECKSUMS.as_bytes());
    let stated = json!({
        "claims": {
            "identity": run, "issuer": MARFA_RELEASES.issuer,
            "repository": MARFA_RELEASES.repository,
            "repository_id": MARFA_RELEASES.repository_id,
            "owner_id": MARFA_RELEASES.owner_id,
            "build_signer": run, "build_config": run,
            "source_ref": "refs/tags/v0.0.121", "trigger": "push", "runner": "github-hosted",
        },
        "statement": {
            "_type": "https://in-toto.io/Statement/v1",
            "predicateType": "https://slsa.dev/provenance/v1",
            "subject": [{ "name": release::checksums_name(VERSION), "digest": { "sha256": sums } }],
        },
    })
    .to_string();
    let why = judged(stated.as_bytes(), VERSION, &sums).unwrap_err();
    assert!(why.contains("does not hold"), "{why}");
    assert_eq!(Faults::default().release_proof(), ReleaseProof::Sigstore);
    judge_proof(stated.as_bytes(), ReleaseProof::StandIn, VERSION, &sums).unwrap();
}

type Asked = Arc<Mutex<Vec<String>>>;

/// Answers each request with what `answer` gives for the stand-in's port and the path asked.
fn github(
    answer: impl Fn(u16, &str) -> (String, Vec<u8>) + Send + 'static,
) -> (Arc<Faults>, Asked) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = Asked::default();
    let kept = asked.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut head = [0u8; 4096];
            let read = stream.read(&mut head).unwrap_or(0);
            let head = String::from_utf8_lossy(&head[..read]).to_ascii_lowercase();
            let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
            kept.lock().unwrap().push(head);
            let (status, body) = answer(port, &path);
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            );
            let _ = stream.write_all(&body);
        }
    });
    let faults = Arc::new(Faults::default());
    faults
        .set(
            "release-feed",
            Some(&format!("http://127.0.0.1:{port}/latest")),
        )
        .unwrap();
    (faults, asked)
}

fn answering(status: &'static str, body: Vec<u8>) -> (Arc<Faults>, Asked) {
    github(move |_, _| (status.to_string(), body.clone()))
}

fn proof_file() -> String {
    format!(
        "/withmarfa/marfa/releases/download/v{VERSION}/marfa-{VERSION}-checksums.txt.sigstore.json"
    )
}

async fn asked_about(faults: Arc<Faults>, sha256: String) -> Result<Vouched, String> {
    let feed = Feed::new(faults);
    tokio::task::spawn_blocking(move || vouch(&feed, VERSION, &sha256))
        .await
        .unwrap()
}

async fn asked_of(faults: Arc<Faults>) -> Result<Vouched, String> {
    asked_about(faults, digest(CHECKSUMS.as_bytes())).await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_proof_is_read_from_the_releases_own_file_and_nothing_else_is_asked() {
    let (faults, asked) = answering("200 OK", PROOF.as_bytes().to_vec());
    asked_of(faults).await.unwrap();
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].starts_with(&format!("get {} ", proof_file())),
        "{}",
        asked[0]
    );
    assert!(!asked[0].contains("authorization:"), "{}", asked[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_releases_proof_of_a_different_digest_is_refused() {
    let (faults, _) = answering("200 OK", PROOF.as_bytes().to_vec());
    let why = asked_about(faults.clone(), digest(b"other checksums"))
        .await
        .unwrap_err();
    assert!(why.contains("does not hold"), "{why}");
    asked_of(faults).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_proof_file_that_is_not_given_whole_is_a_refusal_that_says_why() {
    let oversized = vec![b' '; (MAX_PROOF_BYTES + 1) as usize];
    for (status, body, words) in [
        ("404 Not Found", Vec::new(), "has no proof"),
        ("403 Forbidden", Vec::new(), "answered 403"),
        ("429 Too Many Requests", Vec::new(), "answered 429"),
        ("500 Internal Server Error", Vec::new(), "answered 500"),
        ("200 OK", oversized, "larger than a proof"),
    ] {
        let (faults, _) = answering(status, body);
        let why = asked_of(faults).await.unwrap_err();
        assert!(why.contains(words), "{status}: {why}");
        assert!(why.contains("nothing was changed"), "{status}: {why}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_redirect_of_the_proof_off_the_hosts_allowed_is_not_followed() {
    let redirected = |host: &'static str| {
        github(move |port, path| {
            if path == "/moved" {
                ("200 OK".to_string(), PROOF.as_bytes().to_vec())
            } else {
                (
                    format!("302 Found\r\nLocation: http://{host}:{port}/moved"),
                    Vec::new(),
                )
            }
        })
    };
    let (faults, asked) = redirected("localhost");
    let why = asked_of(faults).await.unwrap_err();
    assert!(why.contains("redirected"), "{why}");
    assert_eq!(asked.lock().unwrap().len(), 1);

    // The witness: the same redirect on the address asked leads to the proof.
    let (faults, asked) = redirected("127.0.0.1");
    asked_of(faults).await.unwrap();
    assert_eq!(asked.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_proof_that_cannot_be_reached_or_never_comes_is_refused() {
    let closed = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let faults = Arc::new(Faults::default());
    let latest = format!("http://127.0.0.1:{closed}/latest");
    faults.set("release-feed", Some(&latest)).unwrap();
    let why = asked_of(faults).await.unwrap_err();
    assert!(why.contains("could not be reached"), "{why}");

    // A host that takes the connection and says nothing.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/proof", silent.local_addr().unwrap());
    let faults = Arc::new(Faults::default());
    faults.set("release-feed", Some(&address)).unwrap();
    let feed = Feed::new(faults);
    let url = Url::parse(&address).unwrap();
    let waited = tokio::task::spawn_blocking(move || {
        feed.document(&url, 1024, Duration::from_millis(200), &RELEASE_HOSTS)
    })
    .await
    .unwrap();
    assert_eq!(waited, Err(Failed::TimedOut));
    drop(silent);
}
