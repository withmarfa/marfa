import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";

export const sha256 = (bytes: Buffer | string): string =>
  createHash("sha256").update(bytes).digest("hex");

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

export function standInProof(
  version: string,
  files: Record<string, Buffer | string>,
  claims: Record<string, string> = releaseClaims(version),
): string {
  return JSON.stringify({
    claims,
    statement: {
      _type: "https://in-toto.io/Statement/v1",
      predicateType: "https://slsa.dev/provenance/v1",
      subject: Object.entries(files).map(([name, bytes]) => ({
        name,
        digest: { sha256: sha256(bytes) },
      })),
    },
  });
}

export function proofPath(version: string): string {
  return `/withmarfa/marfa/releases/download/v${version}/marfa-${version}-checksums.txt.sigstore.json`;
}

/** A proof GitHub recorded, by its name among the core's fixtures. */
export const recordedProof = (name: string): Buffer =>
  readFileSync(
    join(import.meta.dirname, "../../../core/marfa-proof/fixtures", name),
  );

function renamed(base64: string, id: string): string {
  const hex = Buffer.from(base64, "base64").toString("hex");
  if (!hex.includes(id)) throw new Error(`the proof does not name ${id}`);
  const other = hex.replaceAll(id, "11".repeat(id.length / 2));
  return Buffer.from(other, "hex").toString("base64");
}

/** `proof` changed, in turn, to name a key of each kind that no trust root holds, and to be of a newer format, each with why it cannot be checked. */
export function proofsTooNewToCheck(proof: Buffer): [string, string, Buffer][] {
  interface Material {
    tlogEntries: {
      logId: { keyId: string };
      kindVersion: { kind: string; version: string };
    }[];
    certificate: { rawBytes: string };
    timestampVerificationData: unknown;
  }
  interface Bundle {
    mediaType: string;
    verificationMaterial: Material;
  }
  const changed = (change: (bundle: Bundle) => void): Buffer => {
    const bundle = JSON.parse(proof.toString()) as Bundle;
    change(bundle);
    return Buffer.from(JSON.stringify(bundle));
  };
  const naming = (change: (material: Material) => void): Buffer =>
    changed(({ verificationMaterial }) => change(verificationMaterial));
  const certified = (id: string) =>
    naming(({ certificate }) => {
      certificate.rawBytes = renamed(certificate.rawBytes, id);
    });
  // The key identifiers Sigstore's certificate authority and certificate transparency log have, and the serial number of its timestamp authority's certificate.
  const authority = "dfd3e9cf56241196f9a8d8e92855a2c62e18643f";
  const certificateLog =
    "dd3d306ac6c7113263191e1c99673702a24a5eb8de3cadff878a72802f29ee8e";
  const timestamps = "3a13542f0c9061eebcc1432fcb8a8e8b2a238b0c";
  const token = recordedProof("sigstore-timestamp.base64").toString().trim();
  const unknown = (key: string, served: Buffer): [string, string, Buffer] => [
    key,
    `it names ${key} this version does not know`,
    served,
  ];
  const newer = (what: string, served: Buffer): [string, string, Buffer] => [
    what,
    "it is of a kind this version cannot read",
    served,
  ];
  return [
    unknown(
      "a transparency log",
      naming(({ tlogEntries: [entry] }) => {
        entry!.logId.keyId = Buffer.alloc(32, 0x11).toString("base64");
      }),
    ),
    unknown("a certificate authority", certified(authority)),
    unknown("a certificate transparency log", certified(certificateLog)),
    unknown(
      "a timestamp authority",
      naming((material) => {
        material.timestampVerificationData = {
          rfc3161Timestamps: [{ signedTimestamp: renamed(token, timestamps) }],
        };
      }),
    ),
    newer(
      "a newer bundle format",
      changed((bundle) => {
        bundle.mediaType = "application/vnd.dev.sigstore.bundle.v0.4+json";
      }),
    ),
    newer(
      "a newer log entry format",
      naming(({ tlogEntries: [entry] }) => {
        entry!.kindVersion = { kind: "dsse", version: "0.0.2" };
      }),
    ),
  ];
}
