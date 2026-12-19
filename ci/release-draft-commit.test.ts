import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { dirname, join, resolve } from "node:path";
import { parse } from "yaml";
import { describe, expect, it } from "vitest";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

interface Step {
  name?: string;
  run?: string;
  uses?: string;
}

const workflow = parse(
  readFileSync(join(ROOT, ".github", "workflows", "release.yml"), "utf8"),
) as { jobs: Record<string, { steps: Step[] }> };

const publishSteps = workflow.jobs.publish?.steps ?? [];
const stepNamed = (name: string) =>
  publishSteps.find((step) => step.name === name)?.run;

const draftStep = stepNamed("Draft the GitHub release");
const holdStep = stepNamed("Hold the draft to this run's files");
const publishedStep = stepNamed(
  "Hold the published release to this run's files",
);
const imageStep = stepNamed("Tag the server image");

const COMMIT = "c".repeat(40);
const OTHER = "d".repeat(40);

interface Release {
  isDraft: boolean;
  targetCommitish: string;
  assets: string[];
}

interface Outcome {
  status: number | null;
  said: string;
  writes: string[];
  output: string;
}

function inFolder(
  script: string | undefined,
  stubs: Record<string, string>,
  files: Record<string, string>,
): Outcome {
  expect(script).toBeTypeOf("string");
  const directory = mkdtempSync(join(tmpdir(), "marfa-release-draft-"));
  try {
    const bin = join(directory, "bin");
    const work = join(directory, "work");
    mkdirSync(bin);
    mkdirSync(work);
    const log = join(directory, "writes");
    writeFileSync(log, "");
    const output = join(directory, "output");
    writeFileSync(output, "");
    for (const [name, body] of Object.entries(stubs)) {
      writeFileSync(join(bin, name), `#!/bin/sh\nLOG="${log}"\n${body}`);
      chmodSync(join(bin, name), 0o755);
    }
    for (const [name, body] of Object.entries(files)) {
      mkdirSync(dirname(join(work, name)), { recursive: true });
      writeFileSync(join(work, name), body);
    }
    const ran = spawnSync(
      "bash",
      ["-e", "-c", `PATH="${bin}:$PATH"\n${script ?? "exit 1"}`],
      {
        cwd: work,
        encoding: "utf8",
        env: {
          PATH: `${bin}:${process.env.PATH ?? ""}`,
          RUNNER_TEMP: directory,
          VERSION: "0.1.0",
          IMAGE: "ghcr.io/withmarfa/marfa-server",
          GITHUB_SHA: COMMIT,
          GITHUB_RUN_ID: "42",
          GITHUB_WORKSPACE: ROOT,
          GITHUB_OUTPUT: output,
          GH_TOKEN: "unused",
        },
      },
    );
    return {
      status: ran.status,
      said: `${ran.stdout}${ran.stderr}`,
      writes: readFileSync(log, "utf8").split("\n").filter(Boolean),
      output: readFileSync(output, "utf8"),
    };
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

const ARCHIVES = {
  "artifacts/marfa-0.1.0-checksums.txt": "x",
  "artifacts/marfa-0.1.0-linux-x86_64.tar.gz": "x",
  "artifacts/marfa-0.1.0-darwin-arm64.tar.gz": "x",
};

function draft(release: Release | "none"): Outcome {
  const answer =
    release === "none"
      ? `echo "release not found" >&2; exit 1`
      : `case "$*" in
  *isDraft*) echo ${String(release.isDraft)} ;;
  *targetCommitish*) echo ${release.targetCommitish} ;;
  *assets*) printf '%s\\n' ${release.assets.map((name) => `"${name}"`).join(" ")} ;;
esac`;
  return inFolder(
    draftStep,
    {
      gh: `case "$1 $2" in
  "release view") ${answer} ;;
  *) echo "$*" >> "$LOG" ;;
esac
`,
    },
    ARCHIVES,
  );
}

describe("the draft of a release", () => {
  it("finds the step rather than passing over none", () => {
    expect(draftStep).toContain("gh release create");
  });

  it("is created for the commit the run builds", () => {
    const result = draft("none");
    expect(result.status, result.said).toBe(0);
    expect(result.writes).toHaveLength(1);
    expect(result.writes[0]).toContain("release create v0.1.0");
    expect(result.writes[0]).toContain(`--target ${COMMIT}`);
  });

  it("is given only the files it lacks when it was made for this commit", () => {
    const result = draft({
      isDraft: true,
      targetCommitish: COMMIT,
      assets: ["marfa-0.1.0-checksums.txt"],
    });
    expect(result.status, result.said).toBe(0);
    expect(result.writes).toEqual([
      "release upload v0.1.0 artifacts/marfa-0.1.0-darwin-arm64.tar.gz",
      "release upload v0.1.0 artifacts/marfa-0.1.0-linux-x86_64.tar.gz",
    ]);
  });

  it.each([
    ["another commit", OTHER],
    [
      "a branch name, as a draft made before the commit was recorded holds",
      "main",
    ],
  ])(
    "is refused, with nothing uploaded, when it was made for %s",
    (_, made) => {
      const result = draft({
        isDraft: true,
        targetCommitish: made,
        assets: [],
      });
      expect(result.status).toBe(1);
      expect(result.writes).toEqual([]);
      expect(result.said).toContain(`was made for ${made}`);
      expect(result.said).toContain(`this run builds ${COMMIT}`);
      expect(result.said).toContain("gh release delete v0.1.0");
    },
  );
});

const PROOF = "marfa-0.1.0-checksums.txt.sigstore.json";
const sha256 = (body: string) =>
  createHash("sha256").update(body).digest("hex");

function builtFiles(): Record<string, string> {
  const files: Record<string, string> = {
    "marfa-0.1.0-darwin-arm64.tar.gz": "darwin build",
    "marfa-0.1.0-linux-aarch64.tar.gz": "aarch64 build",
    "marfa-0.1.0-linux-x86_64.tar.gz": "x86_64 build",
    "marfa-0.1.0-install.sh": "#!/bin/sh\n",
    "withmarfa-client-0.1.0.tgz": "client package",
  };
  files["marfa-0.1.0-checksums.txt"] = Object.entries(files)
    .filter(([name]) => name.startsWith("marfa-"))
    .map(([name, body]) => `${sha256(body)}  ${name}\n`)
    .join("");
  return files;
}

function hold(
  draftFiles: Record<string, string>,
  run: Record<string, string> = builtFiles(),
  step: string | undefined = holdStep,
  gh = `case "$1 $2" in
  "release download") cp draft/* "$5/" ;;
  *) echo "$*" >> "$LOG" ;;
esac
`,
  verifiedProof?: string,
): Outcome {
  const files: Record<string, string> = {};
  if (verifiedProof !== undefined) files[`../proof/${PROOF}`] = verifiedProof;
  for (const [name, body] of Object.entries(run)) {
    files[`artifacts/${name}`] = body;
  }
  for (const [name, body] of Object.entries(draftFiles)) {
    files[`draft/${name}`] = body;
  }
  return inFolder(step, { gh }, files);
}

const UNREACHABLE = `echo "HTTP 502: Bad Gateway" >&2; exit 1`;

describe("a draft is held to this run's files before anything is attested or published", () => {
  it("finds the step rather than passing over none", () => {
    expect(holdStep).toContain("scripts/release/hold-release.sh");
  });

  it("comes after the draft is filled and before the first irreversible step", () => {
    const hold = publishSteps.findIndex(
      (step) => step.name === "Hold the draft to this run's files",
    );
    const draft = publishSteps.findIndex(
      (step) => step.name === "Draft the GitHub release",
    );
    const irreversible = publishSteps.findIndex(
      (step) =>
        (step.uses ?? "").startsWith("actions/attest-build-provenance@") ||
        /imagetools create|npm publish|--draft=false/.test(step.run ?? ""),
    );
    expect(draft).toBeGreaterThanOrEqual(0);
    expect(hold).toBeGreaterThan(draft);
    expect(hold).toBeLessThan(irreversible);
  });

  it("passes a draft that holds exactly this run's files, byte for byte", () => {
    const result = hold(builtFiles());
    expect(result.status, result.said).toBe(0);
    expect(result.writes).toEqual([]);
  });

  it("passes a draft that also holds the proof a re-run of this job added", () => {
    const result = hold({ ...builtFiles(), [PROOF]: "an earlier proof" });
    expect(result.status, result.said).toBe(0);
  });

  it.each([
    [
      "a file this run did not build",
      { ...builtFiles(), "marfa-0.1.0-linux-riscv64.tar.gz": "other" },
      "marfa-0.1.0-linux-riscv64.tar.gz",
    ],
    [
      "a file of the run's name with other bytes",
      { ...builtFiles(), "marfa-0.1.0-linux-x86_64.tar.gz": "another build" },
      "marfa-0.1.0-linux-x86_64.tar.gz",
    ],
    [
      "a checksum file of other bytes",
      { ...builtFiles(), "marfa-0.1.0-checksums.txt": "rewritten\n" },
      "marfa-0.1.0-checksums.txt",
    ],
    [
      "a client package of other bytes",
      { ...builtFiles(), "withmarfa-client-0.1.0.tgz": "another package" },
      "withmarfa-client-0.1.0.tgz",
    ],
  ])("is refused when it holds %s, and names the file", (_, draft, named) => {
    const result = hold(draft);
    expect(result.status).toBe(1);
    expect(result.said).toContain(named);
    expect(result.said).toContain("gh release delete v0.1.0");
    expect(result.said).toContain("re-run");
    expect(result.writes).toEqual([]);
  });

  it("is refused when it lacks a file this run built", () => {
    const draft = builtFiles();
    delete draft["marfa-0.1.0-install.sh"];
    const result = hold(draft);
    expect(result.status).toBe(1);
    expect(result.said).toContain("marfa-0.1.0-install.sh");
  });

  it("is refused when the archives do not match the checksum file, even when the draft and the run agree", () => {
    const run = {
      ...builtFiles(),
      "marfa-0.1.0-checksums.txt": `${sha256("not the archive")}  marfa-0.1.0-darwin-arm64.tar.gz\n`,
    };
    expect(hold(run, run).status).not.toBe(0);
  });

  it("says only what failed when the draft cannot be read, with no advice to delete it", () => {
    const result = hold(builtFiles(), builtFiles(), holdStep, UNREACHABLE);
    expect(result.status).not.toBe(0);
    expect(result.said).toContain("Bad Gateway");
    expect(result.said).not.toContain("gh release delete");
  });
});

describe("the published release is held to this run's files before the tap moves", () => {
  const published = (
    files: Record<string, string>,
    gh?: string,
    verifiedProof = "the proof",
  ): Outcome => hold(files, builtFiles(), publishedStep, gh, verifiedProof);

  it("comes right after the release is made public, and compares as the draft's hold does", () => {
    const open = publishSteps.findIndex((step) =>
      (step.run ?? "").includes("--draft=false"),
    );
    expect(open).toBeGreaterThanOrEqual(0);
    expect(publishSteps[open + 1]?.name).toBe(
      "Hold the published release to this run's files",
    );
    expect(publishSteps).toHaveLength(open + 2);
    for (const step of [holdStep, publishedStep]) {
      expect(step).toContain("scripts/release/hold-release.sh");
    }
  });

  it("passes a release that holds exactly this run's files and the proof", () => {
    const result = published({ ...builtFiles(), [PROOF]: "the proof" });
    expect(result.status, result.said).toBe(0);
    expect(result.writes).toEqual([]);
  });

  it.each([
    [
      "holds a file this run did not build",
      { ...builtFiles(), "marfa-0.1.0-linux-riscv64.tar.gz": "other" },
      "marfa-0.1.0-linux-riscv64.tar.gz",
    ],
    [
      "holds a file of the run's name with other bytes",
      { ...builtFiles(), "marfa-0.1.0-install.sh": "#!/bin/sh\nexit 0\n" },
      "marfa-0.1.0-install.sh",
    ],
    [
      "lacks a file this run built",
      (() => {
        const files = builtFiles();
        delete files["marfa-0.1.0-linux-aarch64.tar.gz"];
        return files;
      })(),
      "marfa-0.1.0-linux-aarch64.tar.gz",
    ],
  ])(
    "fails when it %s, names the file and says the version must be abandoned",
    (_, files, named) => {
      const result = published(files);
      expect(result.status).toBe(1);
      expect(result.said).toContain(named);
      expect(result.said).toContain("scripts/release/abandoned-versions");
      expect(result.said).toContain("gh release delete v0.1.0");
      expect(result.said).not.toContain("gh run rerun");
    },
  );

  it.each([
    ["holds another proof", { ...builtFiles(), [PROOF]: "another proof" }],
    ["holds no proof", builtFiles()],
  ])("fails when it %s than every file was verified against", (_, files) => {
    const result = published(files);
    expect(result.status).toBe(1);
    expect(result.said).toContain(`does not hold ${PROOF}`);
    expect(result.said).toContain("scripts/release/abandoned-versions");
  });

  it("says only what failed when the release cannot be read, with no advice to abandon it", () => {
    const result = published(builtFiles(), UNREACHABLE);
    expect(result.status).not.toBe(0);
    expect(result.said).toContain("Bad Gateway");
    expect(result.said).not.toContain("abandoned-versions");
  });
});

const IMAGE = "ghcr.io/withmarfa/marfa-server";
const AMD64 = `sha256:${"a".repeat(64)}`;
const ARM64 = `sha256:${"b".repeat(64)}`;
const FOREIGN = `sha256:${"f".repeat(64)}`;
const INDEX = `sha256:${"e".repeat(64)}`;

const architectureOf = (digest: string) =>
  digest === ARM64 ? "arm64" : "amd64";
const indexNaming = (
  digests: string[],
  architecture: (digest: string) => string = architectureOf,
) =>
  JSON.stringify({
    schemaVersion: 2,
    mediaType: "application/vnd.oci.image.index.v1+json",
    manifests: digests.map((digest) => ({
      mediaType: "application/vnd.oci.image.manifest.v1+json",
      digest,
      size: 1,
      platform: { architecture: architecture(digest), os: "linux" },
    })),
  });
const UNREADABLE = "unreadable";
const ONE_IMAGE = JSON.stringify({
  schemaVersion: 2,
  mediaType: "application/vnd.oci.image.manifest.v1+json",
  config: { digest: FOREIGN },
  layers: [],
});

function image(
  tag: { raw: string; untagged?: true } | "docker-error",
  options: { index?: string; amd64?: string; laterLookups?: string } = {},
): Outcome {
  const index = options.index ?? INDEX;
  // A tag read again after the first answer names laterLookups, so output taken from a second read shows.
  const answer = options.laterLookups
    ? `if [ -f "$LOG.looked" ]; then echo '${options.laterLookups}'; else touch "$LOG.looked"; echo '${index}'; fi`
    : `echo '${index}'`;
  const lookup =
    tag === "docker-error"
      ? `echo "dial tcp: i/o timeout" >&2; exit 1`
      : `if [ -n "${tag.untagged ? "untagged" : ""}" ] && [ ! -f "$LOG.tagged" ]; then
      echo "${IMAGE}:0.1.0: not found" >&2; exit 1
    fi
    ${answer}`;
  const raw =
    tag === "docker-error"
      ? "exit 1"
      : tag.raw === UNREADABLE
        ? `echo "unexpected status: 503 Service Unavailable" >&2; exit 1`
        : `echo '${tag.raw}'`;
  return inFolder(
    imageStep,
    {
      docker: `case "$*" in
  "buildx imagetools inspect ${IMAGE}:0.1.0 --format {{.Manifest.Digest}}") ${lookup} ;;
  "buildx imagetools inspect ${IMAGE}@${index} --raw") ${raw} ;;
  "buildx imagetools create -t ${IMAGE}:0.1.0 "*) echo "$*" >> "$LOG"; touch "$LOG.tagged" ;;
  "buildx imagetools create"*) echo "$*" >> "$LOG" ;;
  *) echo "docker was asked what no answer was written for: $*" >&2; exit 64 ;;
esac
`,
    },
    { "digests/amd64": options.amd64 ?? AMD64, "digests/arm64": ARM64 },
  );
}

const TAGGED_OUTPUT = `index=${INDEX}\namd64=${AMD64}\narm64=${ARM64}\n`;

describe("the server image tag of a release", () => {
  it("finds the step rather than passing over none", () => {
    expect(imageStep).toContain("imagetools create");
  });

  it("is made from this run's digests when it does not exist, and latest follows the index it holds", () => {
    const result = image({ raw: indexNaming([AMD64, ARM64]), untagged: true });
    expect(result.status, result.said).toBe(0);
    expect(result.writes).toEqual([
      `buildx imagetools create -t ${IMAGE}:0.1.0 ${IMAGE}@${AMD64} ${IMAGE}@${ARM64}`,
      `buildx imagetools create -t ${IMAGE}:latest ${IMAGE}@${INDEX}`,
    ]);
    expect(result.output).toBe(TAGGED_OUTPUT);
  });

  it("is kept, and latest follows it, when its index names exactly this run's two digests", () => {
    const result = image(
      { raw: indexNaming([ARM64, AMD64]) },
      { laterLookups: FOREIGN },
    );
    expect(result.status, result.said).toBe(0);
    expect(result.said).toContain("is already tagged");
    expect(result.writes).toEqual([
      `buildx imagetools create -t ${IMAGE}:latest ${IMAGE}@${INDEX}`,
    ]);
    expect(result.output).toBe(TAGGED_OUTPUT);
  });

  it.each([
    ["two other digests", indexNaming([FOREIGN, `sha256:${"9".repeat(64)}`])],
    ["one of this run's digests and another", indexNaming([AMD64, FOREIGN])],
    ["only one of this run's digests", indexNaming([AMD64])],
    ["this run's digests and one more", indexNaming([AMD64, ARM64, FOREIGN])],
    ["one image, not an index", ONE_IMAGE],
    [
      "this run's digests under each other's platforms",
      indexNaming([AMD64, ARM64], (digest) =>
        digest === AMD64 ? "arm64" : "amd64",
      ),
    ],
  ])("is refused, and latest not moved, when its index names %s", (_, raw) => {
    const result = image({ raw });
    expect(result.status).toBe(1);
    expect(result.writes).toEqual([]);
    expect(result.output).toBe("");
    expect(result.said).toContain(
      `this run pushed linux/amd64@${AMD64} linux/arm64@${ARM64}`,
    );
    expect(result.said).toContain("Delete the 0.1.0 version");
    expect(result.said).not.toContain("jq:");
  });

  it("names the platforms and digests the refused index holds", () => {
    const result = image({ raw: indexNaming([AMD64, FOREIGN]) });
    expect(result.said).toContain(
      `names linux/amd64@${AMD64} linux/amd64@${FOREIGN},`,
    );
  });

  it("fails when its index cannot be read, with no advice to delete the image", () => {
    const result = image({ raw: UNREADABLE });
    expect(result.status).toBe(1);
    expect(result.writes).toEqual([]);
    expect(result.output).toBe("");
    expect(result.said).toContain(`Could not read the index ${INDEX}`);
    expect(result.said).toContain("503 Service Unavailable");
    expect(result.said).not.toContain("Delete the");
  });

  it("is refused when the index it made names other digests than this run pushed", () => {
    const result = image({
      raw: indexNaming([FOREIGN, ARM64]),
      untagged: true,
    });
    expect(result.status).toBe(1);
    expect(result.writes).toHaveLength(1);
    expect(result.writes[0]).toContain(`-t ${IMAGE}:0.1.0`);
    expect(result.output).toBe("");
  });

  it("is refused before anything is tagged when a pushed digest is missing or malformed", () => {
    const result = image(
      { raw: indexNaming([AMD64, ARM64]), untagged: true },
      { amd64: "sha256:abc" },
    );
    expect(result.status).toBe(1);
    expect(result.said).toContain("No digest was pushed for amd64");
    expect(result.writes).toEqual([]);
  });

  it("refuses an index answer that is not a digest, so no attestation is for nothing", () => {
    const result = image(
      { raw: indexNaming([AMD64, ARM64]) },
      { index: "latest" },
    );
    expect(result.status).toBe(1);
    expect(result.said).toContain("Not an image digest");
    expect(result.writes).toEqual([]);
    expect(result.output).toBe("");
  });

  it("fails on a docker error, with no advice to delete the image and nothing tagged", () => {
    const result = image("docker-error");
    expect(result.status).toBe(1);
    expect(result.writes).toEqual([]);
    expect(result.said).toContain("Could not ask whether");
    expect(result.said).toContain("i/o timeout");
    expect(result.said).not.toContain("this run pushed");
    expect(result.said).not.toContain("Delete the");
  });
});
