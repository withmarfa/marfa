//! The production verifier over the proof GitHub recorded for release 0.0.121.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::*;
use crate::app::faults::Faults;

const PROOF: &str = include_str!("release-0.0.121-checksums.txt.sigstore.json");
const CHECKSUMS: &str = include_str!("release-0.0.121-checksums.txt");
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
    judge_proof(
        proof,
        ReleaseProof::Sigstore,
        &MARFA_RELEASES,
        version,
        sha256,
    )
}

fn real() -> Result<Vouched, String> {
    judged(PROOF.as_bytes(), VERSION, &digest(CHECKSUMS.as_bytes()))
}

fn changed(change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut bundle: Value = serde_json::from_str(PROOF).unwrap();
    change(&mut bundle);
    bundle.to_string().into_bytes()
}

fn refused(answer: &[u8]) -> String {
    judged(answer, VERSION, &digest(CHECKSUMS.as_bytes())).unwrap_err()
}

fn rewritten(member: &mut Value, change: impl FnOnce(&mut Vec<u8>)) {
    let mut bytes = STANDARD.decode(member.as_str().unwrap()).unwrap();
    change(&mut bytes);
    *member = json!(STANDARD.encode(bytes));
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
fn a_checksum_file_the_proof_was_not_made_for_is_refused() {
    // A replaced archive with a checksum file that matches it.
    let linux = release::archive_name(VERSION, "linux-x86_64");
    let replaced = CHECKSUMS.replace(&listed(&linux), &digest(b"a replaced archive"));
    assert_ne!(replaced, CHECKSUMS);
    for sums in [replaced, format!("{CHECKSUMS}\n"), String::new()] {
        let why = judged(PROOF.as_bytes(), VERSION, &digest(sums.as_bytes())).unwrap_err();
        assert!(why.contains("does not hold"), "{why}");
    }
    real().unwrap();
}

#[test]
fn the_proof_of_a_subject_that_is_not_the_checksum_file_is_refused() {
    // The proof names every archive too, so only the name tells the checksum file apart.
    let linux = release::archive_name(VERSION, "linux-x86_64");
    let why = judged(PROOF.as_bytes(), VERSION, &listed(&linux)).unwrap_err();
    assert!(why.contains("does not name this"), "{why}");
}

#[test]
fn the_proof_of_one_release_does_not_vouch_for_another() {
    let sums = digest(CHECKSUMS.as_bytes());
    for other in ["0.0.120", "0.0.122", "0.0.12"] {
        let why = judged(PROOF.as_bytes(), other, &sums).unwrap_err();
        assert!(why.contains("does not hold"), "{other}: {why}");
    }
    real().unwrap();
}

#[test]
fn a_proof_signed_by_another_repository_owner_workflow_or_run_is_refused() {
    let sums = digest(CHECKSUMS.as_bytes());
    let under = |signer: Signer| {
        judge_proof(
            PROOF.as_bytes(),
            ReleaseProof::Sigstore,
            &signer,
            VERSION,
            &sums,
        )
    };
    let others = [
        Signer {
            issuer: "https://accounts.example.com",
            ..MARFA_RELEASES
        },
        Signer {
            repository: "https://github.com/withmarfa/other",
            ..MARFA_RELEASES
        },
        Signer {
            repository_id: "1196506283",
            ..MARFA_RELEASES
        },
        Signer {
            owner_id: "271266829",
            ..MARFA_RELEASES
        },
        Signer {
            workflow: ".github/workflows/ci.yml",
            ..MARFA_RELEASES
        },
        Signer {
            trigger: "workflow_dispatch",
            ..MARFA_RELEASES
        },
        Signer {
            runner: "self-hosted",
            ..MARFA_RELEASES
        },
    ];
    for signer in others {
        under(signer).unwrap_err();
    }
    under(MARFA_RELEASES).unwrap();
}

#[test]
fn each_claim_of_the_certificate_must_be_there_and_exact() {
    let run = MARFA_RELEASES.run(VERSION);
    let right = || Claims {
        identity: Some(run.clone()),
        issuer: Some(MARFA_RELEASES.issuer.to_string()),
        repository: Some(MARFA_RELEASES.repository.to_string()),
        repository_id: Some(MARFA_RELEASES.repository_id.to_string()),
        owner_id: Some(MARFA_RELEASES.owner_id.to_string()),
        build_signer: Some(run.clone()),
        build_config: Some(run.clone()),
        source_ref: Some("refs/tags/v0.0.121".to_string()),
        trigger: Some("push".to_string()),
        runner: Some("github-hosted".to_string()),
    };
    let statement = |kind: &str, predicate_type: &str| Statement {
        kind: kind.to_string(),
        predicate_type: predicate_type.to_string(),
        subject: Vec::new(),
    };
    let provenance = statement(STATEMENT_TYPE, PREDICATE_TYPE);
    let held =
        |claims: &Claims, statement: &Statement| judge(claims, statement, &MARFA_RELEASES, VERSION);
    held(&right(), &provenance).unwrap();
    type Field = fn(&mut Claims) -> &mut Option<String>;
    let fields: [Field; 10] = [
        |claims| &mut claims.identity,
        |claims| &mut claims.issuer,
        |claims| &mut claims.repository,
        |claims| &mut claims.repository_id,
        |claims| &mut claims.owner_id,
        |claims| &mut claims.build_signer,
        |claims| &mut claims.build_config,
        |claims| &mut claims.source_ref,
        |claims| &mut claims.trigger,
        |claims| &mut claims.runner,
    ];
    for field in fields {
        for wrong in [None, Some("refs/heads/main".to_string())] {
            let mut claims = right();
            *field(&mut claims) = wrong;
            held(&claims, &provenance).unwrap_err();
        }
    }
    for other in [
        statement("https://in-toto.io/Statement/v0.1", PREDICATE_TYPE),
        statement(STATEMENT_TYPE, "https://slsa.dev/provenance/v0.2"),
        statement(STATEMENT_TYPE, "https://spdx.dev/Document"),
    ] {
        held(&right(), &other).unwrap_err();
    }
}

#[test]
fn a_proof_that_was_changed_after_it_was_signed_is_refused() {
    let linux = listed(&release::archive_name(VERSION, "linux-x86_64"));
    let statement = changed(|bundle| {
        rewritten(&mut bundle["dsseEnvelope"]["payload"], |payload| {
            let text = String::from_utf8(payload.clone()).unwrap();
            let other = text.replace(&linux, &digest(b"a replaced archive"));
            assert_ne!(other, text);
            *payload = other.into_bytes();
        });
    });
    let signature = changed(|bundle| {
        rewritten(&mut bundle["dsseEnvelope"]["signatures"][0]["sig"], |sig| {
            let last = sig.len() - 1;
            sig[last] ^= 1;
        });
    });
    let certificate = changed(|bundle| {
        rewritten(
            &mut bundle["verificationMaterial"]["certificate"]["rawBytes"],
            |der| {
                let last = der.len() - 1;
                der[last] ^= 1;
            },
        );
    });
    let entry = changed(|bundle| {
        rewritten(
            &mut bundle["verificationMaterial"]["tlogEntries"][0]["canonicalizedBody"],
            |body| {
                let middle = body.len() / 2;
                body[middle] ^= 1;
            },
        );
    });
    let time = changed(|bundle| {
        let at = &mut bundle["verificationMaterial"]["tlogEntries"][0]["integratedTime"];
        let seconds: i64 = at.as_str().unwrap().parse().unwrap();
        *at = json!((seconds - 1).to_string());
    });
    for (what, answer) in [
        ("statement", statement),
        ("signature", signature),
        ("certificate", certificate),
        ("log entry", entry),
        ("signed time", time),
    ] {
        let why = refused(&answer);
        assert!(why.contains("does not hold"), "{what}: {why}");
    }
    // The witness: the same rewrite that changes nothing passes.
    let untouched = changed(|bundle| rewritten(&mut bundle["dsseEnvelope"]["payload"], |_| {}));
    judged(&untouched, VERSION, &digest(CHECKSUMS.as_bytes())).unwrap();
}

#[test]
fn a_proof_without_its_transparency_log_is_refused() {
    let log = |bundle: &mut Value| {
        bundle["verificationMaterial"]["tlogEntries"]
            .as_array_mut()
            .unwrap()
            .clone()
    };
    let none = changed(|bundle| bundle["verificationMaterial"]["tlogEntries"] = json!([]));
    let unproven = changed(|bundle| {
        bundle["verificationMaterial"]["tlogEntries"][0]
            .as_object_mut()
            .unwrap()
            .remove("inclusionProof");
    });
    // One entry that proves nothing beside one that does.
    let beside = changed(|bundle| {
        let mut entries = log(bundle);
        let mut bare = entries[0].clone();
        bare.as_object_mut().unwrap().remove("inclusionProof");
        bare.as_object_mut().unwrap().remove("inclusionPromise");
        entries.push(bare);
        bundle["verificationMaterial"]["tlogEntries"] = Value::Array(entries);
    });
    for answer in [none, unproven, beside] {
        refused(&answer);
    }
    real().unwrap();
}

#[test]
fn a_file_that_is_not_one_proof_is_refused() {
    let sums = digest(CHECKSUMS.as_bytes());
    let listed = format!(r#"{{"attestations":[{{"bundle":{PROOF}}}]}}"#);
    let twice = format!("{PROOF}{PROOF}");
    for file in [
        "{}",
        "null",
        r#""a bundle""#,
        r#"{"message":"Not Found"}"#,
        "<html>unavailable</html>",
        "",
        &listed,
        &twice,
    ] {
        let why = judged(file.as_bytes(), VERSION, &sums).unwrap_err();
        assert!(why.contains("does not hold"), "{file:.40}: {why}");
    }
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
            "_type": STATEMENT_TYPE,
            "predicateType": PREDICATE_TYPE,
            "subject": [{ "name": release::checksums_name(VERSION), "digest": { "sha256": sums } }],
        },
    })
    .to_string();
    refused(stated.as_bytes());
    assert_eq!(Faults::default().release_proof(), ReleaseProof::Sigstore);
    judge_proof(
        stated.as_bytes(),
        ReleaseProof::StandIn,
        &MARFA_RELEASES,
        VERSION,
        &sums,
    )
    .unwrap();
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
