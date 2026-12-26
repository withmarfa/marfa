//! Checks a release's proof of origin: the Sigstore bundle GitHub records for the files a release workflow made.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

use std::fmt;

use serde::Deserialize;
use serde_json::Value;
use sigstore_verify::trust_root::{SIGSTORE_PRODUCTION_TRUSTED_ROOT, TrustedRoot};
use sigstore_verify::types::{Artifact, Bundle, Sha256Hash, SignatureContent};
use sigstore_verify::{Error, SubjectAltName, VerificationPolicy, Verifier};

mod unknown;

/// The most bytes a proof of origin may be: the recorded ones are 11 and 16 KB, and one naming several hundred files still fits.
pub const MAX_PROOF_BYTES: usize = 128 * 1024;

const MOST_REASON: usize = 400;
const STATEMENT_TYPE: &str = "https://in-toto.io/Statement/v1";
const PREDICATE_TYPE: &str = "https://slsa.dev/provenance/v1";
const UNREADABLE_KIND: &str = "it is of a kind this version cannot read";

/// The one workflow, of one repository, whose run may have made a release's files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

pub const PLUGINS_RELEASES: Signer = Signer {
    issuer: "https://token.actions.githubusercontent.com",
    repository: "https://github.com/withmarfa/plugins",
    repository_id: "1386397592",
    owner_id: "271266828",
    workflow: ".github/workflows/release.yml",
    trigger: "push",
    runner: "github-hosted",
};

impl Signer {
    /// The identity of `version`'s release run, as its certificate names it.
    pub fn run(&self, version: &str) -> String {
        format!("{}/{}@{}", self.repository, self.workflow, tag(version))
    }
}

fn tag(version: &str) -> String {
    format!("refs/tags/v{version}")
}

/// A file a proof's statement names, with the SHA-256 of its bytes in lowercase hex.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenFile {
    pub name: String,
    pub sha256: String,
}

/// Why a proof of origin was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    version: String,
    why: String,
    other_repository: Option<String>,
    outdated: bool,
}

impl Refused {
    /// A refusal of release `version`'s proof, its reason cut to 400 characters.
    pub fn new(version: &str, why: &str) -> Self {
        let mut why: String = why.chars().take(MOST_REASON).collect();
        why.truncate(why.trim_end_matches(['.', ' ']).len());
        Self {
            version: version.to_string(),
            why,
            other_repository: None,
            outdated: false,
        }
    }

    /// The reason, a clause with no closing stop.
    pub fn why(&self) -> &str {
        &self.why
    }

    /// The repository whose workflow made the file, when the proof holds for its bytes but names a repository other than the signer's.
    pub fn other_repository(&self) -> Option<&str> {
        self.other_repository.as_deref()
    }

    /// Whether the proof could not be checked because it names a key, or is of a kind, that this build does not know and a newer one may.
    /// A forged proof can name such a key too, so this never means that the release is genuine.
    pub fn outdated(&self) -> bool {
        self.outdated
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { version, why, .. } = self;
        if self.outdated {
            write!(
                f,
                "This version cannot tell whether the proof of release {version}'s origin holds: {why}. A newer version may be able to check it."
            )
        } else {
            write!(
                f,
                "GitHub's proof of release {version}'s origin does not hold: {why}."
            )
        }
    }
}

impl std::error::Error for Refused {}

/// What a signing certificate says of the run that signed.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "stand-in", derive(Deserialize))]
pub struct Claims {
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

/// An in-toto statement: its type, its predicate's type and the files it names.
#[derive(Debug, Clone, Deserialize)]
pub struct Statement {
    #[serde(rename = "_type")]
    kind: String,
    #[serde(rename = "predicateType")]
    predicate_type: String,
    subject: Vec<Subject>,
}

#[derive(Debug, Clone, Deserialize)]
struct Subject {
    #[serde(default)]
    name: String,
    digest: Digests,
}

#[derive(Debug, Clone, Deserialize)]
struct Digests {
    sha256: Option<String>,
}

impl Statement {
    fn names(&self, name: &str, sha256: &str) -> bool {
        self.subject
            .iter()
            .any(|subject| subject.name == name && subject.digest.sha256.as_deref() == Some(sha256))
    }

    fn files(&self) -> Vec<ProvenFile> {
        self.subject
            .iter()
            .filter_map(|subject| {
                let sha256 = subject.digest.sha256.as_ref()?;
                Some(ProvenFile {
                    name: subject.name.clone(),
                    sha256: sha256.clone(),
                })
            })
            .collect()
    }
}

/// Checks `bundle`, a release's proof of origin, as made by `signer`'s run for `version`, and that its statement names `file` with the bytes whose SHA-256 is `sha256`.
/// Refuses a `bundle` of more than [`MAX_PROOF_BYTES`] before reading it.
/// Fetches nothing: the bundle is verified against the Sigstore trust root built in. Answers every file the statement names, so a caller can check more of the release's files.
pub fn check(
    bundle: &[u8],
    signer: &Signer,
    version: &str,
    file: &str,
    sha256: &str,
) -> Result<Vec<ProvenFile>, Refused> {
    let root = SIGSTORE_PRODUCTION_TRUSTED_ROOT;
    check_against(root, bundle, signer, version, file, sha256)
}

fn check_against(
    root: &str,
    bundle: &[u8],
    signer: &Signer,
    version: &str,
    file: &str,
    sha256: &str,
) -> Result<Vec<ProvenFile>, Refused> {
    if bundle.len() > MAX_PROOF_BYTES {
        return Err(Refused::new(version, "the file is larger than a proof is"));
    }
    let (claims, statement) = serde_json::from_slice(bundle)
        .map_err(|_| {
            "the release's proof file is not one proof"
                .to_string()
                .into()
        })
        .and_then(|bundle| sigstore(root, bundle, signer, sha256))
        .map_err(|unproven| Refused {
            outdated: unproven.outdated,
            ..Refused::new(version, &unproven.why)
        })?;
    judge(&claims, &statement, signer, version, file, sha256)
}

struct Unproven {
    why: String,
    outdated: bool,
}

impl From<String> for Unproven {
    fn from(why: String) -> Self {
        Self {
            why,
            outdated: false,
        }
    }
}

// A key the root does not hold shows as one of four failures; any other stands whatever the bundle names.
fn unproven(error: &Error, bundle: &Bundle, root: &TrustedRoot) -> Unproven {
    let why = match error {
        Error::UnsupportedBundle(_) => Some(UNREADABLE_KIND.to_string()),
        Error::Certificate(_)
        | Error::TransparencyLog(_)
        | Error::Timestamp(_)
        | Error::InvalidTrustRoot(_) => unknown::named(bundle, root)
            .map(|named| format!("it names {named} this version does not know")),
        _ => None,
    };
    Unproven {
        outdated: why.is_some(),
        why: why.unwrap_or_else(|| error.to_string()),
    }
}

fn sigstore(
    root: &str,
    bundle: Value,
    signer: &Signer,
    sha256: &str,
) -> Result<(Claims, Statement), Unproven> {
    let bundle = Bundle::deserialize(&bundle).map_err(|error| {
        if unknown::kind(&bundle) {
            Unproven {
                why: UNREADABLE_KIND.to_string(),
                outdated: true,
            }
        } else {
            format!("it is not a Sigstore bundle ({error})").into()
        }
    })?;
    let logged = &bundle.verification_material.tlog_entries;
    // Only one entry is checked for a proof, so every entry must carry one.
    if logged.is_empty() || logged.iter().any(|entry| entry.inclusion_proof.is_none()) {
        return Err("it does not prove its entry in a transparency log"
            .to_string()
            .into());
    }
    let unrooted = |error: &dyn fmt::Display| {
        format!("the Sigstore trust root built in does not load ({error})")
    };
    let root = TrustedRoot::from_json(root).map_err(|error| unrooted(&error))?;
    let verifier = Verifier::new(&root).map_err(|error| unrooted(&error))?;
    // `judge` holds the identity exactly, so a proof another repository made in full can be named as such.
    let policy = VerificationPolicy::any_identity().require_issuer(signer.issuer);
    let digest = Sha256Hash::from_hex(sha256)
        .map_err(|error| format!("the file's digest does not read ({error})"))?;
    let verified = verifier
        .verify(Artifact::from(digest), &bundle, &policy)
        .map_err(|error| unproven(&error, &bundle, &root))?;
    if !(verified.certificate_verified()
        && verified.sct_verified()
        && verified.tlog_verified()
        && verified.identity_policy_checked())
    {
        return Err("it was not verified in full".to_string().into());
    }
    let certificate = verified
        .certificate()
        .ok_or_else(|| "it carries no signing certificate".to_string())?;
    let ci = &certificate.ci_claims;
    let claims = Claims {
        identity: match verified.identity() {
            Some(SubjectAltName::Uri(uri)) => Some(uri.clone()),
            _ => None,
        },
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
        return Err("it signs no statement".to_string().into());
    };
    let statement = serde_json::from_slice(envelope.payload.as_bytes())
        .map_err(|error| format!("its statement does not read ({error})"))?;
    Ok((claims, statement))
}

#[cfg(feature = "stand-in")]
pub use verdict::judge;
#[cfg(not(feature = "stand-in"))]
use verdict::judge;

mod verdict {
    use super::{
        Claims, PREDICATE_TYPE, ProvenFile, Refused, STATEMENT_TYPE, Signer, Statement, tag,
    };

    /// Holds `claims` and `statement` to `signer`'s run for `version`, and to naming `file` at `sha256`. Every claim must be present and exact.
    /// Verifies no signature: public only with the `stand-in` feature, for a test server's stand-in proof.
    pub fn judge(
        claims: &Claims,
        statement: &Statement,
        signer: &Signer,
        version: &str,
        file: &str,
        sha256: &str,
    ) -> Result<Vec<ProvenFile>, Refused> {
        let refused = |why: &str| Refused::new(version, why);
        if let Some(other) = claims
            .repository
            .as_deref()
            .filter(|claimed| *claimed != signer.repository)
        {
            return Err(Refused {
                other_repository: Some(other.to_string()),
                ..refused(&format!(
                    "it was made in {other}, not {}",
                    signer.repository
                ))
            });
        }
        let (run, tag) = (signer.run(version), tag(version));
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
                return Err(refused(&format!("its {name} is not {expected}")));
            }
        }
        if statement.kind != STATEMENT_TYPE || statement.predicate_type != PREDICATE_TYPE {
            return Err(refused("it is not a record of how a build was made"));
        }
        if !statement.names(file, &sha256.to_ascii_lowercase()) {
            return Err(refused(&format!("it does not name this {file}")));
        }
        Ok(statement.files())
    }
}

#[cfg(test)]
mod tests;
