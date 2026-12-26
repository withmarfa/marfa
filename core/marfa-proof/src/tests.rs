//! The production verifier over the proofs GitHub recorded for Marfa 0.0.121 and plugins 0.0.42.
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sigstore_verify::trust_root::SIGSTORE_STAGING_TRUSTED_ROOT;

use super::*;

const PROOF: &str = include_str!("../fixtures/marfa-0.0.121-checksums.txt.sigstore.json");
const CHECKSUMS: &str = include_str!("../fixtures/marfa-0.0.121-checksums.txt");
const VERSION: &str = "0.0.121";
const SUMS: &str = "marfa-0.0.121-checksums.txt";

const TIMESTAMP: &str = include_str!("../fixtures/sigstore-timestamp.base64");

// `a.dsse.staging-rekor-v2.txt.sigstore.json` of `sigstore/sigstore-python` at 71b63df (Apache-2.0), as
// `sigstore-verify` 0.17 carries it: a Rekor v2 proof from Sigstore's staging instance, and the digest of `a.txt`.
const STAGING_PROOF: &str =
    include_str!("../fixtures/sigstore-python-staging-rekor-v2.sigstore.json");
const STAGING_SHA256: &str = "a0cfc71271d6e278e57cd332ff957c3f7043fdda354c4cbb190a30d56efa01bf";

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

// GitHub's proof of release 0.0.121 judged against the root built in, as `change` leaves it.
fn against(change: impl FnOnce(&mut Value), proof: &[u8]) -> Result<Vec<ProvenFile>, Refused> {
    let mut root: Value = serde_json::from_str(SIGSTORE_PRODUCTION_TRUSTED_ROOT).unwrap();
    change(&mut root);
    check_against(
        &root.to_string(),
        proof,
        &MARFA_RELEASES,
        VERSION,
        SUMS,
        &digest(CHECKSUMS.as_bytes()),
    )
}

fn without(member: &'static str, index: usize) -> impl Fn(&mut Value) {
    move |root| {
        root[member].as_array_mut().unwrap().remove(index);
    }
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
        assert!(!why.outdated(), "{what}: {why}");
    }
    // The witness: the same rewrite that changes nothing passes.
    let untouched = changed(|bundle| rewritten(&mut bundle["dsseEnvelope"]["payload"], |_| {}));
    checked(&untouched, VERSION, SUMS, &digest(CHECKSUMS.as_bytes())).unwrap();
}

fn with_log(id: &[u8]) -> impl Fn(&mut Value) {
    let id = STANDARD.encode(id);
    move |bundle| {
        bundle["verificationMaterial"]["tlogEntries"][0]["logId"]["keyId"] = json!(id);
    }
}

// A token of Sigstore's timestamp authority over another signature, from `sigstore-verify` 0.17's `cosign-v3-blob.sigstore.json`.
fn with_timestamp(bundle: &mut Value) {
    bundle["verificationMaterial"]["timestampVerificationData"] =
        json!({ "rfc3161Timestamps": [{ "signedTimestamp": TIMESTAMP.trim() }] });
}

// The older bundle format, which carries the certificates above the signing one.
fn with_chain(above: &[&Value]) -> impl Fn(&mut Value) {
    let above: Vec<Value> = above.iter().map(|&held| held.clone()).collect();
    move |bundle| {
        bundle["mediaType"] = json!("application/vnd.dev.sigstore.bundle+json;version=0.2");
        let material = bundle["verificationMaterial"].as_object_mut().unwrap();
        let mut chain = vec![material.remove("certificate").unwrap()];
        chain.extend(above.clone());
        material.insert(
            "x509CertificateChain".to_string(),
            json!({ "certificates": chain }),
        );
    }
}

#[test]
fn a_proof_that_names_a_key_the_root_does_not_hold_is_refused_as_outdated() {
    let real = PROOF.as_bytes();
    let unlisted = changed(with_log(&[7; 32]));
    let stamped = changed(with_timestamp);
    let (rekor, fulcio, ctfe) = (
        without("tlogs", 0),
        without("certificateAuthorities", 1),
        without("ctlogs", 1),
    );
    let tsa = without("timestampAuthorities", 0);
    // The only certificate log is one of another key algorithm than the certificate's timestamp uses.
    let other_algorithm = |root: &mut Value| {
        let log = root["tlogs"][1].clone();
        assert_eq!(log["publicKey"]["keyDetails"], "PKIX_ED25519");
        root["ctlogs"] = json!([log]);
    };
    for (named, answer) in [
        ("a transparency log", against(|_| {}, &unlisted)),
        ("a transparency log", against(rekor, real)),
        ("a certificate authority", against(fulcio, real)),
        ("a certificate transparency log", against(ctfe, real)),
        (
            "a certificate transparency log",
            against(other_algorithm, real),
        ),
        ("a timestamp authority", against(tsa, &stamped)),
    ] {
        let why = answer.unwrap_err();
        assert!(why.outdated(), "{named}: {why}");
        assert_eq!(
            why.to_string(),
            format!(
                "This version cannot tell whether the proof of release 0.0.121's origin holds: it names {named} this version does not know. A newer version may be able to check it."
            )
        );
    }
    against(|_| {}, real).unwrap();
    // The root holds the authority that signed this token, which is over another signature.
    let why = against(|_| {}, &stamped).unwrap_err();
    assert!(!why.outdated(), "{why}");
}

#[test]
fn a_key_the_root_holds_is_not_unknown_outside_its_window() {
    let past = json!({ "start": "2021-01-12T11:53:27Z", "end": "2021-06-01T00:00:00Z" });
    let key = |member: &'static str, index: usize| {
        let past = past.clone();
        move |root: &mut Value| root[member][index]["publicKey"]["validFor"] = past
    };
    let authority = |root: &mut Value| root["certificateAuthorities"][1]["validFor"] = past.clone();
    let real = PROOF.as_bytes();
    for (what, answer) in [
        ("log", against(key("tlogs", 0), real)),
        ("certificate authority", against(authority, real)),
        ("certificate log", against(key("ctlogs", 1), real)),
    ] {
        let why = answer.unwrap_err();
        assert!(!why.outdated(), "{what}: {why}");
        assert!(why.to_string().contains("does not hold"), "{what}: {why}");
    }
}

#[test]
fn an_intermediate_the_proof_carries_leads_to_the_authority_it_names() {
    let shipped: Value = serde_json::from_str(SIGSTORE_PRODUCTION_TRUSTED_ROOT).unwrap();
    let held = &shipped["certificateAuthorities"][1]["certChain"]["certificates"];
    let (intermediate, top) = (&held[0], &held[1]);
    let only_top = |root: &mut Value| {
        root["certificateAuthorities"][1]["certChain"]["certificates"] = json!([top]);
    };
    let carried = changed(with_chain(&[intermediate]));
    against(only_top, &carried).unwrap();

    let forged = changed(|bundle| {
        with_chain(&[intermediate])(bundle);
        rewritten(&mut bundle["dsseEnvelope"]["signatures"][0]["sig"], |sig| {
            let last = sig.len() - 1;
            sig[last] ^= 1;
        });
    });
    let why = against(only_top, &forged).unwrap_err();
    assert!(!why.outdated(), "{why}");

    // Each chain ends at an authority the root does not hold; the last ends at one that names itself.
    for above in [&[][..], &[intermediate], &[intermediate, top]] {
        let proof = changed(with_chain(above));
        let why = against(without("certificateAuthorities", 1), &proof).unwrap_err();
        assert!(why.outdated(), "{}: {why}", above.len());
    }
}

#[test]
fn a_proof_of_a_kind_this_build_cannot_read_is_refused_as_outdated() {
    let other = changed(|bundle| {
        bundle["dsseEnvelope"]["payloadType"] = json!("application/vnd.example+json");
    });
    let why = refused(&other);
    assert!(why.outdated(), "{why}");
    assert_eq!(why.why(), "it is of a kind this version cannot read");
}

#[test]
fn a_proof_of_a_newer_bundle_or_log_entry_format_is_refused_as_outdated() {
    let set =
        |at: &'static str, value: Value| changed(|bundle| *bundle.pointer_mut(at).unwrap() = value);
    let media = "/mediaType";
    let kind = "/verificationMaterial/tlogEntries/0/kindVersion";
    let newer = "application/vnd.dev.sigstore.bundle.v0.4+json";
    for (what, proof) in [
        ("media type", set(media, json!(newer))),
        (
            "entry kind",
            set(kind, json!({"kind": "dsse", "version": "0.0.2"})),
        ),
    ] {
        let why = refused(&proof);
        assert!(why.outdated(), "{what}: {why}");
        assert_eq!(
            why.why(),
            "it is of a kind this version cannot read",
            "{what}"
        );
    }
    for (what, proof) in [
        ("another media type", set(media, json!("application/json"))),
        ("a media type that is no string", set(media, json!(4))),
        (
            "a kind that is no string",
            set(kind, json!({"kind": 2, "version": "0.0.2"})),
        ),
        ("no version", set(kind, json!({"kind": "dsse"}))),
    ] {
        let why = refused(&proof);
        assert!(!why.outdated(), "{what}: {why}");
        assert!(
            why.why().starts_with("it is not a Sigstore bundle"),
            "{what}: {why}"
        );
    }
}

#[test]
fn a_real_proof_from_a_log_the_root_does_not_hold_is_refused_as_outdated() {
    let judged = |root| {
        check_against(
            root,
            STAGING_PROOF.as_bytes(),
            &MARFA_RELEASES,
            VERSION,
            "a.txt",
            STAGING_SHA256,
        )
        .unwrap_err()
    };
    let why = judged(SIGSTORE_PRODUCTION_TRUSTED_ROOT);
    assert!(why.outdated(), "{why}");
    assert_eq!(
        why.why(),
        "it names a transparency log this version does not know"
    );
    // The witness: under staging's own root the proof holds, and is refused for who made it.
    let why = judged(SIGSTORE_STAGING_TRUSTED_ROOT);
    assert!(!why.outdated(), "{why}");
    assert!(why.other_repository().is_some(), "{why}");
}

#[test]
fn a_proof_that_does_not_parse_is_not_outdated_whatever_it_names() {
    let unlisted = with_log(&[7; 32]);
    let certificate = changed(|bundle| {
        unlisted(bundle);
        let held = &mut bundle["verificationMaterial"]["certificate"]["rawBytes"];
        rewritten(held, |der| der.truncate(der.len() / 2));
    });
    let statement = changed(|bundle| {
        unlisted(bundle);
        rewritten(&mut bundle["dsseEnvelope"]["payload"], |payload| {
            payload.truncate(payload.len() / 2);
        });
    });
    for (what, proof) in [("certificate", certificate), ("statement", statement)] {
        let why = refused(&proof);
        assert!(!why.outdated(), "{what}: {why}");
    }
    assert!(refused(&changed(unlisted)).outdated());
}

#[test]
fn every_authority_of_the_root_built_in_has_the_key_identifier_a_certificate_names_it_by() {
    let root = TrustedRoot::from_json(SIGSTORE_PRODUCTION_TRUSTED_ROOT).unwrap();
    let held = root.certificate_authorities.iter();
    let held: Vec<_> = held.flat_map(|ca| &ca.cert_chain.certificates).collect();
    assert_eq!(held.len(), 3);
    assert_eq!(unknown::authority_keys(&root).len(), held.len());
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
        assert!(!why.outdated(), "{file:.40}: {why}");
        assert!(
            why.why().starts_with("it is not a Sigstore bundle"),
            "{file:.40}: {why}"
        );
    }
    real().unwrap();
}

#[test]
fn a_proof_file_larger_than_a_proof_is_refused_before_it_is_read() {
    // Padded with the whitespace JSON allows after a value.
    let padded = |size: usize| {
        let mut proof = PROOF.as_bytes().to_vec();
        proof.resize(size, b' ');
        proof
    };
    let sums = digest(CHECKSUMS.as_bytes());
    for size in [MAX_PROOF_BYTES - 1, MAX_PROOF_BYTES] {
        checked(&padded(size), VERSION, SUMS, &sums).unwrap();
    }
    // A file that is not a proof at all shows that nothing of it was read.
    for proof in [padded(MAX_PROOF_BYTES + 1), vec![b'<'; MAX_PROOF_BYTES + 1]] {
        let why = refused(&proof);
        assert_eq!(why.why(), "the file is larger than a proof is");
        assert!(!why.outdated(), "{why}");
    }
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
