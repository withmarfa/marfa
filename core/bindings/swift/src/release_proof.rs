use crate::guard::guarded;

/// The repository whose release workflow made a release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReleaseSource {
    Marfa,
    Plugins,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProvenFile {
    pub name: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum ProofError {
    /// The proof does not hold; `reason` is one sentence saying why.
    Refused {
        reason: String,
    },
    /// This version cannot check the proof, and a newer one may be able to: it says nothing of whether the release is genuine. `reason` says what this version does not know.
    Outdated {
        reason: String,
    },
    Fault {
        message: String,
    },
}

impl std::fmt::Display for ProofError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProofError::Refused { reason: message }
            | ProofError::Outdated { reason: message }
            | ProofError::Fault { message } => f.write_str(message),
        }
    }
}

guarded! {
    pub fn release_proof(
        source: ReleaseSource,
        version: String,
        bundle: Vec<u8>,
        file: String,
        sha256: String,
    ) -> Result<Vec<ProvenFile>, ProofError> {
        let signer = match source {
            ReleaseSource::Marfa => &marfa_proof::MARFA_RELEASES,
            ReleaseSource::Plugins => &marfa_proof::PLUGINS_RELEASES,
        };
        let files = marfa_proof::check(&bundle, signer, &version, &file, &sha256)
            .map_err(|refused| {
                let reason = refused.to_string();
                if refused.outdated() {
                    ProofError::Outdated { reason }
                } else {
                    ProofError::Refused { reason }
                }
            })?;
        Ok(files
            .into_iter()
            .map(|file| ProvenFile {
                name: file.name,
                sha256: file.sha256,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARFA: &[u8] =
        include_bytes!("../../../marfa-proof/fixtures/marfa-0.0.121-checksums.txt.sigstore.json");
    const MARFA_SUMS: &str = "a00d495f0b3b64c637f5f7c908c2d979fa4e1909dfc4bf6013919bb671b509a0";
    const MARFA_ARCHIVE: &str = "2b19bb2e7b353be49ea4037611781e27738449336ce78ed2a011a279aee9cd8d";
    const PLUGINS: &[u8] =
        include_bytes!("../../../marfa-proof/fixtures/plugins-0.0.42-attestation.sigstore.json");
    const PLUGINS_SUMS: &str = "df40d20310fd23b94be9fd4a0dfec11f44bef380277809a89d9388b518c98611";

    fn proof(
        source: ReleaseSource,
        bundle: &[u8],
        version: &str,
        file: &str,
        sha256: &str,
    ) -> Result<Vec<ProvenFile>, ProofError> {
        release_proof(
            source,
            version.to_string(),
            bundle.to_vec(),
            file.to_string(),
            sha256.to_string(),
        )
    }

    fn file(name: &str, sha256: &str) -> ProvenFile {
        ProvenFile {
            name: name.to_string(),
            sha256: sha256.to_string(),
        }
    }

    #[test]
    fn a_release_proof_answers_every_file_it_names() {
        let sums = "marfa-0.0.121-checksums.txt";
        let files = proof(ReleaseSource::Marfa, MARFA, "0.0.121", sums, MARFA_SUMS).unwrap();
        assert!(files.contains(&file(sums, MARFA_SUMS)), "{files:?}");
        let archive = file("marfa-0.0.121-linux-x86_64.tar.gz", MARFA_ARCHIVE);
        assert!(files.contains(&archive), "{files:?}");

        let files = proof(
            ReleaseSource::Plugins,
            PLUGINS,
            "0.0.42",
            "checksums.txt",
            PLUGINS_SUMS,
        )
        .unwrap();
        let tickets = file(
            "tickets.plugin.json",
            "96ae9c45878a34db67b191aa887a0cf60f6fd43c803b74436417d7d6fc12936d",
        );
        assert!(files.contains(&tickets), "{files:?}");
    }

    #[test]
    fn a_proof_that_does_not_name_the_file_at_its_digest_is_refused_with_a_reason() {
        let sums = "marfa-0.0.121-checksums.txt";
        let error = proof(ReleaseSource::Marfa, MARFA, "0.0.121", sums, MARFA_ARCHIVE).unwrap_err();
        let ProofError::Refused { reason } = &error else {
            panic!("{error:?}");
        };
        assert_eq!(
            reason,
            "GitHub's proof of release 0.0.121's origin does not hold: it does not name this marfa-0.0.121-checksums.txt."
        );
        assert_eq!(error.to_string(), *reason);
        let error = proof(ReleaseSource::Plugins, MARFA, "0.0.121", sums, MARFA_SUMS).unwrap_err();
        assert!(matches!(error, ProofError::Refused { .. }), "{error:?}");
    }

    #[test]
    fn a_proof_naming_a_log_this_version_does_not_know_is_outdated_with_a_reason() {
        let unlisted = String::from_utf8(MARFA.to_vec()).unwrap();
        let unlisted = unlisted.replace("wNI9atQGlz", "AAAAAAAAAA").into_bytes();
        let sums = "marfa-0.0.121-checksums.txt";
        let error = proof(
            ReleaseSource::Marfa,
            &unlisted,
            "0.0.121",
            sums,
            MARFA_SUMS,
        )
        .unwrap_err();
        let reason = "This version cannot tell whether the proof of release 0.0.121's origin holds: it names a transparency log this version does not know. A newer version may be able to check it.".to_string();
        assert_eq!(error.to_string(), reason);
        assert_eq!(error, ProofError::Outdated { reason });
    }
}
