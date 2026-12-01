//! GitHub's proof that Marfa's release workflow built a release's files. The release's own
//! checksums say a download is whole, and only this says who made it.
//!
//! GitHub takes attestations from anyone who may write to the repository, so nothing it answers
//! counts until the signature and the signer are verified here.

use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use sigstore_verify::trust_root::{SIGSTORE_PRODUCTION_TRUSTED_ROOT, TrustedRoot};
use sigstore_verify::types::{Artifact, Bundle, Sha256Hash, SignatureContent};
use sigstore_verify::{IdentityMatcher, VerificationPolicy, Verifier};
use url::Url;

use super::feed::{CHECK_HOSTS, Failed, Feed};
use super::release;
use crate::app::faults::ReleaseProof;

/// Later versions of GitHub's API leave the proof out of the answer and link to a host that an
/// update may not use.
pub const API_VERSION: &str = "2022-11-28";

const MAX_ANSWER_BYTES: u64 = 4 << 20;
const MOST_PROOFS: usize = 100;
const PROOF_TIME: Duration = Duration::from_secs(60);
const MOST_REASON: usize = 400;

/// Who may have made a release's files: the run of one workflow file of one repository, named by
/// GitHub's own numbers for it, on a tag named for the release.
pub struct Signer {
    pub issuer: &'static str,
    pub repository: &'static str,
    pub repository_id: &'static str,
    pub owner_id: &'static str,
    pub workflow: &'static str,
    pub trigger: &'static str,
    pub runner: &'static str,
}

pub const MARFA_RELEASES: Signer = Signer {
    issuer: "https://token.actions.githubusercontent.com",
    repository: "https://github.com/withmarfa/marfa",
    repository_id: "1196506282",
    owner_id: "271266828",
    workflow: ".github/workflows/release.yml",
    trigger: "push",
    runner: "github-hosted",
};

const STATEMENT_TYPE: &str = "https://in-toto.io/Statement/v1";
const PREDICATE_TYPE: &str = "https://slsa.dev/provenance/v1";

impl Signer {
    fn tag(version: &str) -> String {
        format!("refs/tags/v{version}")
    }

    fn run(&self, version: &str) -> String {
        format!(
            "{}/{}@{}",
            self.repository,
            self.workflow,
            Signer::tag(version)
        )
    }
}

/// What a verified signing certificate says of the run that signed.
#[derive(Debug, Default, Deserialize)]
struct Claims {
    identity: Option<String>,
    issuer: Option<String>,
    repository: Option<String>,
    repository_id: Option<String>,
    owner_id: Option<String>,
    build_signer: Option<String>,
    build_config: Option<String>,
    source_ref: Option<String>,
    trigger: Option<String>,
    runner: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Statement {
    #[serde(rename = "_type")]
    kind: String,
    #[serde(rename = "predicateType")]
    predicate_type: String,
    subject: Vec<Subject>,
}

#[derive(Debug, Deserialize)]
struct Subject {
    #[serde(default)]
    name: String,
    digest: Digests,
}

#[derive(Debug, Deserialize)]
struct Digests {
    sha256: Option<String>,
}

impl Statement {
    fn names(&self, name: &str, sha256: &str) -> bool {
        self.subject
            .iter()
            .any(|subject| subject.name == name && subject.digest.sha256.as_deref() == Some(sha256))
    }
}

/// The statements that passed every check, each naming the release's checksums.
#[derive(Debug)]
pub struct Vouched {
    version: String,
    statements: Vec<Statement>,
}

impl Vouched {
    /// Whether one proof that names the checksums names this file with these bytes too.
    pub fn covers(&self, name: &str, sha256: &str) -> Result<(), String> {
        if self
            .statements
            .iter()
            .any(|statement| statement.names(name, sha256))
        {
            Ok(())
        } else {
            Err(format!(
                "The proof of release {}'s origin does not name this {name}, so it was not used.",
                self.version
            ))
        }
    }
}

fn refused(version: &str, why: &str) -> String {
    let mut why: String = why.chars().take(MOST_REASON).collect();
    why.truncate(why.trim_end_matches(['.', ' ']).len());
    format!(
        "GitHub's proof of release {version}'s origin does not hold, so nothing was changed: {why}."
    )
}

fn unproven(version: &str) -> String {
    format!(
        "GitHub has no proof that Marfa's release workflow made release {version}'s checksums, so nothing was changed."
    )
}

/// Asks GitHub for the proofs of the checksum file with this digest, and verifies them. Blocks
/// on network I/O.
pub fn vouch(feed: &Feed, version: &str, sha256: &str) -> Result<Vouched, String> {
    let unfetched = |why: String| {
        format!(
            "The proof of release {version}'s origin could not be fetched, so nothing was changed: {why}."
        )
    };
    let address = format!(
        "{}/repos/withmarfa/marfa/attestations/sha256:{sha256}?per_page={MOST_PROOFS}",
        feed.api()
    );
    let address = Url::parse(&address).map_err(|_| unfetched(Failed::Unaddressable.words()))?;
    let answer = feed.proof(&address, MAX_ANSWER_BYTES, PROOF_TIME, &CHECK_HOSTS);
    let body = answer.map_err(|failed| match failed {
        Failed::Status(404) => unproven(version),
        Failed::Status(status @ (403 | 429)) => unfetched(format!(
            "GitHub answered {status}, which it does when this address has asked it too often; try again in an hour"
        )),
        Failed::TooLarge => unfetched("GitHub's answer is larger than a proof is".to_string()),
        failed => unfetched(failed.words()),
    })?;
    judge_answer(
        &body,
        feed.release_proof(),
        &MARFA_RELEASES,
        version,
        sha256,
    )
}

#[derive(Deserialize)]
struct Answer {
    attestations: Vec<Attestation>,
}

#[derive(Deserialize)]
struct Attestation {
    #[serde(default)]
    bundle: Value,
}

/// Holds each proof in GitHub's answer to `signer`, and gives those that pass.
fn judge_answer(
    body: &[u8],
    proof: ReleaseProof,
    signer: &Signer,
    version: &str,
    sha256: &str,
) -> Result<Vouched, String> {
    let answer: Answer = serde_json::from_slice(body)
        .map_err(|_| refused(version, "GitHub's answer was not a list of proofs"))?;
    let checksums = release::checksums_name(version);
    let mut statements = Vec::new();
    let mut first_failure = None;
    for attestation in answer.attestations.into_iter().take(MOST_PROOFS) {
        let judged = signed(attestation.bundle, proof, signer, version, sha256).and_then(
            |(claims, statement)| {
                judge(&claims, &statement, signer, version)?;
                if statement.names(&checksums, sha256) {
                    Ok(statement)
                } else {
                    Err(format!("it does not name this {checksums}"))
                }
            },
        );
        match judged {
            Ok(statement) => statements.push(statement),
            Err(why) => {
                first_failure.get_or_insert(why);
            }
        }
    }
    match (statements.is_empty(), first_failure) {
        (false, _) => Ok(Vouched {
            version: version.to_string(),
            statements,
        }),
        (true, Some(why)) => Err(refused(version, &why)),
        (true, None) => Err(unproven(version)),
    }
}

/// What a proof says, once its signature is known to be the signer's own.
fn signed(
    bundle: Value,
    proof: ReleaseProof,
    signer: &Signer,
    version: &str,
    sha256: &str,
) -> Result<(Claims, Statement), String> {
    if bundle.is_null() {
        return Err("GitHub's answer does not carry the proof itself".to_string());
    }
    match proof {
        ReleaseProof::Sigstore => sigstore(bundle, signer, version, sha256),
        #[cfg(feature = "test-hooks")]
        ReleaseProof::StandIn => stand_in(bundle),
    }
}

/// Verifies the certificate chain to Sigstore's root, its transparency log entry and signed
/// time, the signature over the statement, and that the log entry is this signature's.
fn sigstore(
    bundle: Value,
    signer: &Signer,
    version: &str,
    sha256: &str,
) -> Result<(Claims, Statement), String> {
    let bundle: Bundle = serde_json::from_value(bundle)
        .map_err(|error| format!("it is not a Sigstore bundle ({error})"))?;
    let logged = &bundle.verification_material.tlog_entries;
    // `sigstore-verify` asks only one entry for a proof, and checks no entry that carries none.
    if logged.is_empty() || logged.iter().any(|entry| entry.inclusion_proof.is_none()) {
        return Err("it does not prove its entry in a transparency log".to_string());
    }
    let unrooted = |error: &dyn std::fmt::Display| {
        format!("this server's Sigstore trust root does not load ({error})")
    };
    let root = TrustedRoot::from_json(SIGSTORE_PRODUCTION_TRUSTED_ROOT)
        .map_err(|error| unrooted(&error))?;
    let verifier = Verifier::new(&root).map_err(|error| unrooted(&error))?;
    let policy = VerificationPolicy::new(
        IdentityMatcher::Uri(signer.run(version)),
        signer.issuer.to_string(),
    );
    let digest = Sha256Hash::from_hex(sha256)
        .map_err(|error| format!("the checksums' digest does not read ({error})"))?;
    let verified = verifier
        .verify(Artifact::from(digest), &bundle, &policy)
        .map_err(|error| error.to_string())?;
    if !(verified.certificate_verified()
        && verified.sct_verified()
        && verified.tlog_verified()
        && verified.identity_policy_checked())
    {
        return Err("it was not verified in full".to_string());
    }
    let certificate = verified
        .certificate()
        .ok_or_else(|| "it carries no signing certificate".to_string())?;
    let ci = &certificate.ci_claims;
    let claims = Claims {
        identity: verified.identity().map(|name| name.as_str().to_string()),
        issuer: verified.issuer().map(str::to_string),
        repository: ci.source_repository_uri.clone(),
        repository_id: ci.source_repository_identifier.clone(),
        owner_id: ci.source_repository_owner_identifier.clone(),
        build_signer: ci.build_signer_uri.clone(),
        build_config: ci.build_config_uri.clone(),
        source_ref: ci.source_repository_ref.clone(),
        trigger: ci.build_trigger.clone(),
        runner: ci.runner_environment.clone(),
    };
    let SignatureContent::DsseEnvelope(envelope) = &bundle.content else {
        return Err("it signs no statement".to_string());
    };
    let statement = serde_json::from_slice(envelope.payload.as_bytes())
        .map_err(|error| format!("its statement does not read ({error})"))?;
    Ok((claims, statement))
}

/// A test's proof: the claims and the statement as stated, with no signature. The policy that
/// judges them is the one a real proof is held to.
#[cfg(feature = "test-hooks")]
fn stand_in(bundle: Value) -> Result<(Claims, Statement), String> {
    #[derive(Deserialize)]
    struct Stated {
        claims: Claims,
        statement: Statement,
    }
    let stated: Stated = serde_json::from_value(bundle)
        .map_err(|error| format!("it is not a stand-in proof ({error})"))?;
    Ok((stated.claims, stated.statement))
}

/// The release's policy: every claim must be present and exact.
fn judge(
    claims: &Claims,
    statement: &Statement,
    signer: &Signer,
    version: &str,
) -> Result<(), String> {
    let (run, tag) = (signer.run(version), Signer::tag(version));
    let wanted = [
        ("signer", &claims.identity, run.as_str()),
        ("identity provider", &claims.issuer, signer.issuer),
        ("repository", &claims.repository, signer.repository),
        (
            "repository number",
            &claims.repository_id,
            signer.repository_id,
        ),
        ("owner number", &claims.owner_id, signer.owner_id),
        ("signing workflow", &claims.build_signer, run.as_str()),
        ("build workflow", &claims.build_config, run.as_str()),
        ("tag", &claims.source_ref, tag.as_str()),
        ("event", &claims.trigger, signer.trigger),
        ("runner", &claims.runner, signer.runner),
    ];
    for (name, claimed, expected) in wanted {
        if claimed.as_deref() != Some(expected) {
            return Err(format!("its {name} is not the one Marfa's releases have"));
        }
    }
    if statement.kind != STATEMENT_TYPE || statement.predicate_type != PREDICATE_TYPE {
        return Err("it is not a record of how a build was made".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
