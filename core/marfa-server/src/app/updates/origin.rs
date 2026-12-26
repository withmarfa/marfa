use std::time::Duration;

use marfa_proof::{MARFA_RELEASES, ProvenFile, Refused};
use url::Url;

use super::feed::{Failed, Feed, RELEASE_HOSTS};
use super::release;
use crate::app::faults::ReleaseProof;

const MAX_PROOF_BYTES: u64 = 4 << 20;
const PROOF_TIME: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub struct Vouched {
    version: String,
    files: Vec<ProvenFile>,
}

impl Vouched {
    pub fn covers(&self, name: &str, sha256: &str) -> Result<(), String> {
        if self
            .files
            .iter()
            .any(|file| file.name == name && file.sha256 == sha256)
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

fn refused(version: &str, refusal: &Refused) -> String {
    let why = refusal.why();
    if refusal.outdated() {
        format!(
            "The proof of release {version}'s origin could not be checked, so nothing was changed: {why}. This server may be too old to check it, and a newer Marfa may be able to. To install the release by hand, run the install script on this server's host with `MARFA_VERSION={version}` and `MARFA_REQUIRE_PROOF=1`, which checks the proof with the GitHub CLI or cosign, then run `marfa server upgrade`."
        )
    } else {
        format!(
            "GitHub's proof of release {version}'s origin does not hold, so nothing was changed: {why}."
        )
    }
}

fn unproven(version: &str) -> String {
    format!(
        "Release {version} has no proof that Marfa's release workflow made its checksums, so nothing was changed."
    )
}

pub fn vouch(feed: &Feed, version: &str, sha256: &str) -> Result<Vouched, String> {
    let unfetched = |why: String| {
        format!(
            "The proof of release {version}'s origin could not be fetched, so nothing was changed: {why}."
        )
    };
    let name = release::proof_name(version);
    let address = release::download_url(&feed.downloads(), version, &name);
    let address = Url::parse(&address).map_err(|_| unfetched(Failed::Unaddressable.words()))?;
    let answer = feed.document(&address, MAX_PROOF_BYTES, PROOF_TIME, &RELEASE_HOSTS);
    let body = answer.map_err(|failed| match failed {
        Failed::Status(404) => unproven(version),
        Failed::TooLarge => unfetched("the file is larger than a proof is".to_string()),
        failed => unfetched(failed.words()),
    })?;
    judge_proof(&body, feed.release_proof(), version, sha256)
}

fn judge_proof(
    body: &[u8],
    proof: ReleaseProof,
    version: &str,
    sha256: &str,
) -> Result<Vouched, String> {
    let checksums = release::checksums_name(version);
    let files = match proof {
        ReleaseProof::Sigstore => {
            marfa_proof::check(body, &MARFA_RELEASES, version, &checksums, sha256)
        }
        #[cfg(feature = "test-hooks")]
        ReleaseProof::StandIn => stand_in(body, version, &checksums, sha256),
    }
    .map_err(|refusal| refused(version, &refusal))?;
    Ok(Vouched {
        version: version.to_string(),
        files,
    })
}

#[cfg(feature = "test-hooks")]
fn stand_in(
    body: &[u8],
    version: &str,
    file: &str,
    sha256: &str,
) -> Result<Vec<ProvenFile>, Refused> {
    #[derive(serde::Deserialize)]
    struct Stated {
        claims: marfa_proof::Claims,
        statement: marfa_proof::Statement,
    }
    let stated: Stated = serde_json::from_slice(body)
        .map_err(|error| Refused::new(version, &format!("it is not a stand-in proof ({error})")))?;
    marfa_proof::judge(
        &stated.claims,
        &stated.statement,
        &MARFA_RELEASES,
        version,
        file,
        sha256,
    )
}

#[cfg(test)]
mod tests;
