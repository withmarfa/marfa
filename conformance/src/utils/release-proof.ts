import { createHash } from "node:crypto";

/**
 * GitHub's answer about a made-up release's proof of origin, in the form a
 * server with the `release-proof=stand-in` fault reads: the claims a signing
 * certificate would carry and the statement it would sign, with no signature.
 */

export const sha256 = (bytes: Buffer | string): string =>
  createHash("sha256").update(bytes).digest("hex");

/** The claims of a run of Marfa's release workflow on the tag of `version`. */
export function releaseClaims(version: string): Record<string, string> {
  const repository = "https://github.com/withmarfa/marfa";
  const run = `${repository}/.github/workflows/release.yml@refs/tags/v${version}`;
  return {
    identity: run,
    issuer: "https://token.actions.githubusercontent.com",
    repository,
    repository_id: "1196506282",
    owner_id: "271266828",
    build_signer: run,
    build_config: run,
    source_ref: `refs/tags/v${version}`,
    trigger: "push",
    runner: "github-hosted",
  };
}

/** A proof that names each file of `files` with the digest of its bytes. */
export function standInProof(
  version: string,
  files: Record<string, Buffer | string>,
  claims: Record<string, string> = releaseClaims(version),
): string {
  return JSON.stringify({
    attestations: [
      {
        bundle: {
          claims,
          statement: {
            _type: "https://in-toto.io/Statement/v1",
            predicateType: "https://slsa.dev/provenance/v1",
            subject: Object.entries(files).map(([name, bytes]) => ({
              name,
              digest: { sha256: sha256(bytes) },
            })),
          },
        },
      },
    ],
  });
}

/** The path a server asks for the proof of a file with these bytes. */
export function proofPath(bytes: Buffer | string): string {
  return `/repos/withmarfa/marfa/attestations/sha256:${sha256(bytes)}?per_page=100`;
}
