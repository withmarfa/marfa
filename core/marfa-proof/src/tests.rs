//! The production verifier over the proofs GitHub recorded for Marfa 0.0.121 and plugins 0.0.42.
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::*;

const PROOF: &str = include_str!("../fixtures/marfa-0.0.121-checksums.txt.sigstore.json");
const CHECKSUMS: &str = include_str!("../fixtures/marfa-0.0.121-checksums.txt");
const VERSION: &str = "0.0.121";
const SUMS: &str = "marfa-0.0.121-checksums.txt";

const PLUGINS_PROOF: &str = include_str!("../fixtures/plugins-0.0.42-attestation.sigstore.json");
const PLUGINS_VERSION: &str = "0.0.42";
// As `gh release view v0.0.42 -R withmarfa/plugins` lists them.
const PLUGINS_SUMS: (&str, &str) = (
    "checksums.txt",
    "df40d20310fd23b94be9fd4a0dfec11f44bef380277809a89d9388b518c98611",
);
const PLUGINS_TICKETS: (&str, &str) = (
    "tickets.plugin.json",
    "96ae9c45878a34db67b191aa887a0cf60f6fd43c803b74436417d7d6fc12936d",
);

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn archive(platform: &str) -> String {
    format!("marfa-{VERSION}-{platform}.tar.gz")
}

fn listed(name: &str) -> String {
    CHECKSUMS
        .lines()
        .find_map(|line| line.strip_suffix(name))
        .map(|hash| hash.trim().to_string())
        .unwrap()
}

fn checked(
    proof: &[u8],
    version: &str,
    file: &str,
    sha256: &str,
) -> Result<Vec<ProvenFile>, Refused> {
    check(proof, &MARFA_RELEASES, version, file, sha256)
}

fn real() -> Result<Vec<ProvenFile>, Refused> {
    checked(
        PROOF.as_bytes(),
        VERSION,
        SUMS,
        &digest(CHECKSUMS.as_bytes()),
    )
}

fn plugins() -> Result<Vec<ProvenFile>, Refused> {
    check(
        PLUGINS_PROOF.as_bytes(),
        &PLUGINS_RELEASES,
        PLUGINS_VERSION,
        PLUGINS_SUMS.0,
        PLUGINS_SUMS.1,
    )
}

fn changed(change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut bundle: Value = serde_json::from_str(PROOF).unwrap();
    change(&mut bundle);
    bundle.to_string().into_bytes()
}

fn refused(answer: &[u8]) -> Refused {
    checked(answer, VERSION, SUMS, &digest(CHECKSUMS.as_bytes())).unwrap_err()
}

fn rewritten(member: &mut Value, change: impl FnOnce(&mut Vec<u8>)) {
    let mut bytes = STANDARD.decode(member.as_str().unwrap()).unwrap();
    change(&mut bytes);
    *member = json!(STANDARD.encode(bytes));
}

fn names(files: &[ProvenFile], name: &str, sha256: &str) -> bool {
    files
        .iter()
        .any(|file| file.name == name && file.sha256 == sha256)
}

#[test]
fn the_proof_of_a_marfa_release_vouches_for_its_checksums_and_each_archive() {
    let files = real().unwrap();
    assert!(names(&files, SUMS, &digest(CHECKSUMS.as_bytes())));
    for platform in ["darwin-arm64", "linux-x86_64", "linux-aarch64"] {
        let name = archive(platform);
        assert!(names(&files, &name, &listed(&name)), "{name}");
    }
    // A file is checked by its name, so an archive's own name and digest pass too.
    let linux = archive("linux-x86_64");
    checked(PROOF.as_bytes(), VERSION, &linux, &listed(&linux)).unwrap();
}

#[test]
fn the_proof_of_a_plugins_release_vouches_for_each_file_it_names() {
    let files = plugins().unwrap();
    assert!(names(&files, PLUGINS_SUMS.0, PLUGINS_SUMS.1));
    assert!(names(&files, PLUGINS_TICKETS.0, PLUGINS_TICKETS.1));
    assert!(files.len() > 2, "{files:?}");
}

#[test]
fn a_digest_in_capitals_is_the_same_digest() {
    let shouted = digest(CHECKSUMS.as_bytes()).to_ascii_uppercase();
    checked(PROOF.as_bytes(), VERSION, SUMS, &shouted).unwrap();
}

#[test]
fn a_proof_is_refused_under_the_other_repositorys_signer_naming_the_repository_that_made_it() {
    let sums = digest(CHECKSUMS.as_bytes());
    let marfa = check(PROOF.as_bytes(), &PLUGINS_RELEASES, VERSION, SUMS, &sums).unwrap_err();
    assert_eq!(marfa.other_repository(), Some(MARFA_RELEASES.repository));
    let plugins_made = check(
        PLUGINS_PROOF.as_bytes(),
        &MARFA_RELEASES,
        PLUGINS_VERSION,
        PLUGINS_SUMS.0,
        PLUGINS_SUMS.1,
    )
    .unwrap_err();
    assert_eq!(
        plugins_made.other_repository(),
        Some(PLUGINS_RELEASES.repository)
    );
    // Bytes the proof does not hold for name no repository, whoever signed it.
    let unheld = check(
        PROOF.as_bytes(),
        &PLUGINS_RELEASES,
        VERSION,
        SUMS,
        &digest(b"other bytes"),
    )
    .unwrap_err();
    assert_eq!(unheld.other_repository(), None);
    real().unwrap();
    plugins().unwrap();
}

#[test]
fn a_file_the_proof_does_not_name_at_this_digest_is_refused() {
    let linux = archive("linux-x86_64");
    let arm = archive("linux-aarch64");
    for (name, sha256) in [
        // Another subject's bytes under this name: the statement names the bytes, not this file.
        (SUMS, listed(&linux)),
        (linux.as_str(), listed(&arm)),
        // A subject's bytes under a name the statement does not hold.
        ("marfa-0.0.121-windows.tar.gz", listed(&linux)),
    ] {
        let why = checked(PROOF.as_bytes(), VERSION, name, &sha256).unwrap_err();
        assert_eq!(why.why(), format!("it does not name this {name}"));
    }
    let mut plugins_sums = PLUGINS_SUMS.0.to_string();
    plugins_sums.insert_str(0, "../");
    let why = check(
        PLUGINS_PROOF.as_bytes(),
        &PLUGINS_RELEASES,
        PLUGINS_VERSION,
        &plugins_sums,
        PLUGINS_SUMS.1,
    )
    .unwrap_err();
    assert!(why.why().contains("does not name this"), "{why}");
}

#[test]
fn bytes_the_proof_was_not_made_for_are_refused() {
    // A replaced archive with a checksum file that matches it.
    let linux = archive("linux-x86_64");
    let replaced = CHECKSUMS.replace(&listed(&linux), &digest(b"a replaced archive"));
    assert_ne!(replaced, CHECKSUMS);
    for sums in [replaced, format!("{CHECKSUMS}\n"), String::new()] {
        let why = checked(PROOF.as_bytes(), VERSION, SUMS, &digest(sums.as_bytes())).unwrap_err();
        assert!(!why.why().is_empty(), "{why}");
    }
    for sha256 in ["", "not hex", "abc"] {
        let why = checked(PROOF.as_bytes(), VERSION, SUMS, sha256).unwrap_err();
        assert!(why.why().contains("digest does not read"), "{why}");
    }
    real().unwrap();
}

#[test]
fn the_proof_of_one_release_does_not_vouch_for_another() {
    let sums = digest(CHECKSUMS.as_bytes());
    for other in ["0.0.120", "0.0.122", "0.0.12"] {
        checked(PROOF.as_bytes(), other, SUMS, &sums).unwrap_err();
    }
    for other in ["0.0.41", "0.0.43"] {
        check(
            PLUGINS_PROOF.as_bytes(),
            &PLUGINS_RELEASES,
            other,
            PLUGINS_SUMS.0,
            PLUGINS_SUMS.1,
        )
        .unwrap_err();
    }
    real().unwrap();
    plugins().unwrap();
}

#[test]
fn a_proof_signed_by_another_repository_owner_workflow_or_run_is_refused() {
    let sums = digest(CHECKSUMS.as_bytes());
    let under = |signer: Signer| check(PROOF.as_bytes(), &signer, VERSION, SUMS, &sums);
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
        let why = under(signer).unwrap_err();
        let elsewhere = signer.repository != MARFA_RELEASES.repository;
        assert_eq!(why.other_repository().is_some(), elsewhere, "{why}");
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
    let sums = digest(CHECKSUMS.as_bytes());
    let statement = |kind: &str, predicate_type: &str| Statement {
        kind: kind.to_string(),
        predicate_type: predicate_type.to_string(),
        subject: vec![Subject {
            name: SUMS.to_string(),
            digest: Digests {
                sha256: Some(sums.clone()),
            },
        }],
    };
    let provenance = statement(STATEMENT_TYPE, PREDICATE_TYPE);
    let held = |claims: &Claims, statement: &Statement| {
        judge(claims, statement, &MARFA_RELEASES, VERSION, SUMS, &sums)
    };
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
        let why = held(&right(), &other).unwrap_err();
        assert_eq!(why.why(), "it is not a record of how a build was made");
    }
}

#[test]
fn a_proof_that_was_changed_after_it_was_signed_is_refused() {
    let linux = listed(&archive("linux-x86_64"));
    let statement = changed(|bundle| {
        rewritten(&mut bundle["dsseEnvelope"]["payload"], |payload| {
            let text = String::from_utf8(payload.clone()).unwrap();
            let other = text.replace(&linux, &digest(b"a replaced archive"));
            assert_ne!(other, text);
            *payload = other.into_bytes();
        });
    });
    let payload_byte = changed(|bundle| {
        rewritten(&mut bundle["dsseEnvelope"]["payload"], |payload| {
            let middle = payload.len() / 2;
            payload[middle] ^= 1;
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
        ("payload byte", payload_byte),
        ("signature", signature),
        ("certificate", certificate),
        ("log entry", entry),
        ("signed time", time),
    ] {
        let why = refused(&answer);
        assert!(!why.why().is_empty(), "{what}: {why}");
    }
    // The witness: the same rewrite that changes nothing passes.
    let untouched = changed(|bundle| rewritten(&mut bundle["dsseEnvelope"]["payload"], |_| {}));
    checked(&untouched, VERSION, SUMS, &digest(CHECKSUMS.as_bytes())).unwrap();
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
        let why = refused(&answer);
        assert_eq!(
            why.why(),
            "it does not prove its entry in a transparency log"
        );
    }
    real().unwrap();
}

#[test]
fn a_file_that_is_not_one_proof_is_refused() {
    let listed = format!(r#"{{"attestations":[{{"bundle":{PROOF}}}]}}"#);
    let twice = format!("{PROOF}{PROOF}");
    for file in ["<html>unavailable</html>", "", &twice] {
        let why = refused(file.as_bytes());
        assert_eq!(
            why.why(),
            "the release's proof file is not one proof",
            "{file:.40}"
        );
    }
    for file in [
        "{}",
        "null",
        r#""a bundle""#,
        r#"{"message":"Not Found"}"#,
        &listed,
    ] {
        let why = refused(file.as_bytes());
        assert!(
            why.why().starts_with("it is not a Sigstore bundle"),
            "{file:.40}: {why}"
        );
    }
    real().unwrap();
}

#[test]
fn a_refusal_is_one_sentence_of_at_most_400_characters_of_reason() {
    let long = Refused::new(VERSION, &format!("{}.", "x".repeat(1_000)));
    assert_eq!(long.why().chars().count(), MOST_REASON);
    let short = Refused::new(VERSION, "it was signed elsewhere. ");
    assert_eq!(short.why(), "it was signed elsewhere");
    assert_eq!(
        short.to_string(),
        "GitHub's proof of release 0.0.121's origin does not hold: it was signed elsewhere."
    );
}
