//! The production verifier and trust root over the proof GitHub holds for release 0.0.121,
//! recorded as its API answered, with the checksum file that release published.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::*;
use crate::app::faults::Faults;

const ANSWER: &str = include_str!("release-0.0.121-attestations.json");
const CHECKSUMS: &str = include_str!("release-0.0.121-checksums.txt");
const VERSION: &str = "0.0.121";

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The digest the release's checksum file gives `name`.
fn listed(name: &str) -> String {
    CHECKSUMS
        .lines()
        .find_map(|line| line.strip_suffix(name))
        .map(|hash| hash.trim().to_string())
        .unwrap()
}

fn judged(answer: &[u8], version: &str, sha256: &str) -> Result<Vouched, String> {
    judge_answer(
        answer,
        ReleaseProof::Sigstore,
        &MARFA_RELEASES,
        version,
        sha256,
    )
}

fn real() -> Result<Vouched, String> {
    judged(ANSWER.as_bytes(), VERSION, &digest(CHECKSUMS.as_bytes()))
}

/// The recorded answer with its one bundle changed.
fn changed(change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut answer: Value = serde_json::from_str(ANSWER).unwrap();
    change(&mut answer["attestations"][0]["bundle"]);
    answer.to_string().into_bytes()
}

fn refused(answer: &[u8]) -> String {
    judged(answer, VERSION, &digest(CHECKSUMS.as_bytes())).unwrap_err()
}

/// Rewrites a base64 member of the bundle.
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
        let why = judged(ANSWER.as_bytes(), VERSION, &digest(sums.as_bytes())).unwrap_err();
        assert!(why.contains("does not hold"), "{why}");
    }
    real().unwrap();
}

#[test]
fn the_proof_of_a_subject_that_is_not_the_checksum_file_is_refused() {
    // The proof names every archive too, so only the name tells the checksum file apart.
    let linux = release::archive_name(VERSION, "linux-x86_64");
    let why = judged(ANSWER.as_bytes(), VERSION, &listed(&linux)).unwrap_err();
    assert!(why.contains("does not name this"), "{why}");
}

#[test]
fn the_proof_of_one_release_does_not_vouch_for_another() {
    let sums = digest(CHECKSUMS.as_bytes());
    for other in ["0.0.120", "0.0.122", "0.0.12"] {
        let why = judged(ANSWER.as_bytes(), other, &sums).unwrap_err();
        assert!(why.contains("does not hold"), "{other}: {why}");
    }
    real().unwrap();
}

#[test]
fn a_proof_signed_by_another_repository_owner_workflow_or_run_is_refused() {
    let sums = digest(CHECKSUMS.as_bytes());
    let under = |signer: Signer| {
        judge_answer(
            ANSWER.as_bytes(),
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
fn an_answer_with_no_proof_in_it_is_refused() {
    let sums = digest(CHECKSUMS.as_bytes());
    for answer in [
        r#"{"attestations":[]}"#,
        r#"{"attestations":[{"bundle":null}]}"#,
        r#"{"attestations":[{"bundle_url":"https://example.com/proof"}]}"#,
        r#"{"attestations":[{"bundle":{}}]}"#,
        r#"{"attestations":[{"bundle":"a bundle"}]}"#,
        r#"{"attestations":null}"#,
        r#"{"message":"Not Found"}"#,
        "<html>unavailable</html>",
        "",
    ] {
        judged(answer.as_bytes(), VERSION, &sums).unwrap_err();
    }
    let none = judged(br#"{"attestations":[]}"#, VERSION, &sums).unwrap_err();
    assert!(none.contains("has no proof"), "{none}");
    let linked = judged(br#"{"attestations":[{"bundle":null}]}"#, VERSION, &sums).unwrap_err();
    assert!(linked.contains("does not carry"), "{linked}");
}

#[test]
fn one_proof_that_passes_is_enough_whatever_else_the_answer_holds() {
    let mut answer: Value = serde_json::from_str(ANSWER).unwrap();
    let proofs = answer["attestations"].as_array_mut().unwrap();
    proofs.insert(0, json!({ "bundle": null }));
    proofs.insert(0, json!({ "bundle": {} }));
    judged(
        answer.to_string().as_bytes(),
        VERSION,
        &digest(CHECKSUMS.as_bytes()),
    )
    .unwrap();
}

#[test]
fn a_stand_ins_proof_is_not_one_without_its_fault() {
    let run = MARFA_RELEASES.run(VERSION);
    let sums = digest(CHECKSUMS.as_bytes());
    let stated = json!({ "attestations": [{ "bundle": {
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
    } }] })
    .to_string();
    refused(stated.as_bytes());
    assert_eq!(Faults::default().release_proof(), ReleaseProof::Sigstore);
    judge_answer(
        stated.as_bytes(),
        ReleaseProof::StandIn,
        &MARFA_RELEASES,
        VERSION,
        &sums,
    )
    .unwrap();
}

/// Answers every request alike and keeps what each asked.
fn github(status: &'static str, body: Vec<u8>) -> (Arc<Faults>, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let kept = asked.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut head = [0u8; 4096];
            let read = stream.read(&mut head).unwrap_or(0);
            kept.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&head[..read]).to_ascii_lowercase());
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

async fn asked_of(faults: Arc<Faults>) -> Result<Vouched, String> {
    let feed = Feed::new(faults);
    let sums = digest(CHECKSUMS.as_bytes());
    tokio::task::spawn_blocking(move || vouch(&feed, VERSION, &sums))
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_proof_is_asked_by_the_checksums_digest_in_the_version_that_carries_it() {
    let (faults, asked) = github("200 OK", ANSWER.as_bytes().to_vec());
    asked_of(faults).await.unwrap();
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    let sums = digest(CHECKSUMS.as_bytes());
    assert!(
        asked[0].starts_with(&format!(
            "get /repos/withmarfa/marfa/attestations/sha256:{sums}?per_page=100 "
        )),
        "{}",
        asked[0]
    );
    assert!(
        asked[0].contains("x-github-api-version: 2022-11-28\r\n"),
        "{}",
        asked[0]
    );
    assert!(!asked[0].contains("authorization:"), "{}", asked[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_github_does_not_give_whole_is_a_refusal_that_says_why() {
    let oversized = vec![b' '; (MAX_ANSWER_BYTES + 1) as usize];
    for (status, body, words) in [
        ("404 Not Found", Vec::new(), "has no proof"),
        ("403 Forbidden", Vec::new(), "asked it too often"),
        ("429 Too Many Requests", Vec::new(), "asked it too often"),
        ("500 Internal Server Error", Vec::new(), "answered 500"),
        ("200 OK", oversized, "larger than a proof"),
    ] {
        let (faults, _) = github(status, body);
        let why = asked_of(faults).await.unwrap_err();
        assert!(why.contains(words), "{status}: {why}");
        assert!(why.contains("nothing was changed"), "{status}: {why}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_proof_given_only_as_a_link_is_not_followed() {
    let linked = br#"{"attestations":[{"bundle":null,"bundle_url":"/elsewhere"}]}"#.to_vec();
    let (faults, asked) = github("200 OK", linked);
    let why = asked_of(faults).await.unwrap_err();
    assert!(why.contains("does not carry"), "{why}");
    assert_eq!(asked.lock().unwrap().len(), 1);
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
        feed.proof(&url, 1024, Duration::from_millis(200), &CHECK_HOSTS)
    })
    .await
    .unwrap();
    assert_eq!(waited, Err(Failed::TimedOut));
    drop(silent);
}
