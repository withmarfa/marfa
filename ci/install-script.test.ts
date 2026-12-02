/**
 * `scripts/install.sh` installs the `marfa` command line, `marfa-server` and the
 * tunnel connector from a release. It installs nothing it has not checked: the
 * archive must match its line in the release's checksum file, GitHub's proof
 * that Marfa's release workflow made the release must hold where a tool can
 * check it, `marfa` and `marfa-server` in it must run and report the release
 * asked for, and a connector must run.
 */
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createHash } from "node:crypto";
import { tmpdir } from "node:os";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { dirname, join, resolve } from "node:path";
import { afterEach, describe, expect, it } from "vitest";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SCRIPT = join(ROOT, "scripts", "install.sh");

const NAMES = ["darwin-arm64", "linux-x86_64", "linux-aarch64"];
const PROGRAMS = ["marfa", "marfa-server"];
const CONNECTOR = "cloudflared";

const cleanup: string[] = [];
afterEach(() => {
  tools = undefined;
  for (const directory of cleanup.splice(0)) {
    rmSync(directory, { recursive: true, force: true });
  }
});

/**
 * The programs the script needs, linked into one folder, so a test's PATH holds
 * neither the GitHub CLI nor cosign unless the test puts a stand-in there.
 */
let tools: string | undefined;
function systemTools(): string {
  if (tools === undefined) {
    tools = folder();
    for (const name of [
      "sh",
      "curl",
      "tar",
      "awk",
      "mktemp",
      "rm",
      "mkdir",
      "cp",
      "mv",
      "chmod",
      "cut",
      "tr",
      "wc",
      "uname",
      "sysctl",
      "sha256sum",
      "shasum",
      "grep",
      "tail",
      "jq",
      "gzip",
    ]) {
      let found: string;
      try {
        found = execFileSync("sh", ["-c", `command -v ${name}`], {
          encoding: "utf8",
        }).trim();
      } catch {
        continue;
      }
      if (found.startsWith("/")) symlinkSync(found, join(tools, name));
    }
  }
  return tools;
}

function folder(): string {
  const directory = mkdtempSync(join(tmpdir(), "marfa-install-script-"));
  cleanup.push(directory);
  return directory;
}

/**
 * A release folder with all three archives, each holding `marfa`, `marfa-server`
 * and the connector. Each program says `<program> <version>`, unless `says` gives another
 * answer for one, or `programs` leaves one out. The connector says what
 * Cloudflare's does unless `connector` is "broken" (it does not run) or "none"
 * (the release is from before it shipped).
 */
function release(
  version: string,
  options: {
    says?: Record<string, string>;
    programs?: string[];
    connector?: "broken" | "none";
  } = {},
) {
  const programs = [
    ...(options.programs ?? PROGRAMS),
    ...(options.connector === "none" ? [] : [CONNECTOR]),
  ];
  const base = folder();
  const lines: string[] = [];
  for (const name of NAMES) {
    const work = folder();
    for (const program of programs) {
      const says =
        program === CONNECTOR
          ? "cloudflared version 2026.11.1 (built 2026-11-17-15:04 UTC)"
          : (options.says?.[program] ?? `${program} ${version}`);
      writeFileSync(
        join(work, program),
        program === CONNECTOR && options.connector === "broken"
          ? "#!/bin/sh\nexit 7\n"
          : `#!/bin/sh\necho "${says}"\n`,
      );
      chmodSync(join(work, program), 0o755);
    }
    writeFileSync(join(work, "NOTICES.txt"), "licences\n");
    const archive = `marfa-${version}-${name}.tar.gz`;
    const made = spawnSync("tar", [
      "-czf",
      join(base, archive),
      "-C",
      work,
      ...programs,
      "NOTICES.txt",
    ]);
    expect(made.status).toBe(0);
    const hash = createHash("sha256")
      .update(readFileSync(join(base, archive)))
      .digest("hex");
    lines.push(`${hash}  ${archive}`);
  }
  writeFileSync(
    join(base, `marfa-${version}-checksums.txt`),
    `${lines.join("\n")}\n`,
  );
  return base;
}

function install(
  base: string,
  options: {
    version?: string;
    env?: Record<string, string>;
    dir?: string;
  } = {},
) {
  const dir = options.dir ?? join(folder(), "bin");
  const ran = spawnSync("sh", [SCRIPT], {
    encoding: "utf8",
    env: {
      PATH: systemTools(),
      HOME: folder(),
      MARFA_DOWNLOAD_BASE: `file://${base}`,
      MARFA_VERSION: options.version ?? "0.0.23",
      MARFA_INSTALL_DIR: dir,
      ...options.env,
    },
  });
  return { dir, status: ran.status, out: ran.stdout, err: ran.stderr };
}

describe("a release is installed after it is checked", () => {
  it("puts the programs and the connector in the folder, runnable, and says what to do next", () => {
    const done = install(release("0.0.23"));
    expect(done.status, done.err).toBe(0);
    expect(
      spawnSync(join(done.dir, CONNECTOR), ["--version"], {
        encoding: "utf8",
      }).stdout,
    ).toContain("cloudflared version 2026.11.1");
    expect(statSync(join(done.dir, CONNECTOR)).mode & 0o111).not.toBe(0);
    expect(done.out).toContain("Installed cloudflared beside them.");
    expect(done.out).not.toContain("replacing");
    for (const program of PROGRAMS) {
      const installed = join(done.dir, program);
      expect(statSync(installed).mode & 0o111).not.toBe(0);
      expect(
        spawnSync(installed, ["--version"], { encoding: "utf8" }).stdout.trim(),
      ).toBe(`${program} 0.0.23`);
    }
    expect(done.out).toContain(
      "Installed marfa 0.0.23 and marfa-server 0.0.23",
    );
    expect(done.out).toContain("marfa server install");
    expect(done.out).toContain("is not on your PATH");
  });

  it("is quiet about the PATH when the folder is on it", () => {
    const dir = join(folder(), "bin");
    mkdirSync(dir);
    const done = install(release("0.0.23"), {
      dir,
      env: { PATH: `${dir}:${process.env.PATH ?? ""}` },
    });
    expect(done.status, done.err).toBe(0);
    expect(done.out).not.toContain("is not on your PATH");
  });

  it("replaces an earlier install and leaves no temporary file", () => {
    const dir = join(folder(), "bin");
    expect(install(release("0.0.22"), { version: "0.0.22", dir }).status).toBe(
      0,
    );
    const done = install(release("0.0.23"), { dir });
    expect(done.status, done.err).toBe(0);
    expect(done.out).toContain(`replacing the cloudflared that was in ${dir}`);
    for (const program of PROGRAMS) {
      expect(
        spawnSync(join(dir, program), ["--version"], {
          encoding: "utf8",
        }).stdout.trim(),
      ).toBe(`${program} 0.0.23`);
    }
    expect(
      spawnSync("ls", ["-A", dir], { encoding: "utf8" }).stdout.trim(),
    ).toBe("cloudflared\nmarfa\nmarfa-server");
  });

  it("says it replaced a cloudflared the person already kept in the folder, and replaces it", () => {
    const dir = join(folder(), "bin");
    mkdirSync(dir);
    writeFileSync(join(dir, CONNECTOR), "#!/bin/sh\necho 'my own'\n");
    chmodSync(join(dir, CONNECTOR), 0o755);
    const done = install(release("0.0.23"), { dir });
    expect(done.status, done.err).toBe(0);
    expect(done.out).toContain(
      `Installed cloudflared beside them, replacing the cloudflared that was in ${dir}.`,
    );
    expect(
      spawnSync(join(dir, CONNECTOR), ["--version"], { encoding: "utf8" })
        .stdout,
    ).toContain("cloudflared version 2026.11.1");
  });

  it("does not claim a replacement when a release without the connector leaves the person's own alone", () => {
    const dir = join(folder(), "bin");
    mkdirSync(dir);
    writeFileSync(join(dir, CONNECTOR), "#!/bin/sh\necho 'my own'\n");
    chmodSync(join(dir, CONNECTOR), 0o755);
    const done = install(release("0.0.22", { connector: "none" }), {
      version: "0.0.22",
      dir,
    });
    expect(done.status, done.err).toBe(0);
    expect(done.out).not.toContain("replacing");
    expect(readFileSync(join(dir, CONNECTOR), "utf8")).toContain("my own");
  });

  it("installs a release from before the connector shipped, so an earlier release can still be chosen", () => {
    const done = install(release("0.0.22", { connector: "none" }), {
      version: "0.0.22",
    });
    expect(done.status, done.err).toBe(0);
    expect(existsSync(join(done.dir, CONNECTOR))).toBe(false);
    expect(done.out).toContain(
      "Installed marfa 0.0.22 and marfa-server 0.0.22",
    );
    expect(done.out).not.toContain("cloudflared");
  });
});

describe("it installs nothing it cannot vouch for", () => {
  const refused = (done: ReturnType<typeof install>, said: string) => {
    expect(done.status, done.out).not.toBe(0);
    expect(done.err).toContain(said);
    for (const program of [...PROGRAMS, CONNECTOR]) {
      expect(existsSync(join(done.dir, program))).toBe(false);
    }
  };

  it("refuses an archive that does not match its checksum", () => {
    const base = release("0.0.23");
    const sums = join(base, "marfa-0.0.23-checksums.txt");
    writeFileSync(
      sums,
      readFileSync(sums, "utf8").replace(/^[0-9a-f]{64}/gm, "0".repeat(64)),
    );
    refused(install(base), "does not match");
  });

  it("refuses a release without its checksum file", () => {
    const base = release("0.0.23");
    rmSync(join(base, "marfa-0.0.23-checksums.txt"));
    refused(install(base), "cannot be checked");
  });

  it("refuses a checksum file that lacks the archive or names it twice", () => {
    const base = release("0.0.23");
    const sums = join(base, "marfa-0.0.23-checksums.txt");
    const text = readFileSync(sums, "utf8");
    writeFileSync(sums, "");
    refused(install(base), "has no line for");
    writeFileSync(sums, text + text);
    refused(install(base), "more than once");
  });

  it("refuses a binary that reports another release", () => {
    refused(
      install(release("0.0.23", { says: { marfa: "marfa 0.0.99" } })),
      "reports 'marfa 0.0.99'",
    );
  });

  it("refuses an archive that lacks marfa-server", () => {
    refused(
      install(release("0.0.23", { programs: ["marfa"] })),
      "holds no marfa-server",
    );
  });

  it("refuses a marfa-server that reports another release", () => {
    refused(
      install(
        release("0.0.23", { says: { "marfa-server": "marfa-server 0.0.99" } }),
      ),
      "reports 'marfa-server 0.0.99'",
    );
  });

  it("refuses a connector that does not run, installing none of the programs", () => {
    refused(
      install(release("0.0.23", { connector: "broken" })),
      "the downloaded cloudflared does not run on this machine",
    );
  });

  it("refuses a release that does not exist", () => {
    refused(
      install(release("0.0.23"), { version: "0.0.24" }),
      "could not download",
    );
  });

  it("refuses what is not a release number", () => {
    for (const version of ["latest", "v0.0.23", "0.0.23/../x", "../0.0.23"]) {
      refused(install(release("0.0.23"), { version }), "is not a release");
    }
  });

  it("refuses a system it has no archive for", () => {
    const fake = folder();
    writeFileSync(join(fake, "uname"), '#!/bin/sh\necho "FreeBSD"\n');
    chmodSync(join(fake, "uname"), 0o755);
    refused(
      install(release("0.0.23"), {
        env: { PATH: `${fake}:${systemTools()}` },
      }),
      "FreeBSD is not supported",
    );
  });

  /** A machine that answers `uname -s` and `uname -m` as given, and `sysctl` as an Intel or Apple silicon Mac does. */
  function machine(kernel: string, cpu: string, appleSilicon = false) {
    const fake = folder();
    writeFileSync(
      join(fake, "uname"),
      `#!/bin/sh\ncase "$1" in -s) echo ${kernel} ;; -m) echo ${cpu} ;; esac\n`,
    );
    writeFileSync(
      join(fake, "sysctl"),
      `#!/bin/sh\necho ${appleSilicon ? "1" : "0"}\n`,
    );
    chmodSync(join(fake, "uname"), 0o755);
    chmodSync(join(fake, "sysctl"), 0o755);
    return { PATH: `${fake}:${systemTools()}` };
  }

  it("refuses an Intel Mac before it downloads anything, and says why", () => {
    const done = install(release("0.0.23"), {
      env: machine("Darwin", "x86_64"),
      version: "0.0.99",
    });
    expect(done.status).not.toBe(0);
    expect(done.err).toContain("Intel Mac");
    expect(done.out).not.toContain("Downloading");
  });

  it("picks the Apple silicon archive in a Rosetta shell on an Apple silicon Mac", () => {
    const done = install(release("0.0.23"), {
      env: machine("Darwin", "x86_64", true),
    });
    expect(done.out).toContain("for darwin arm64");
  });

  it("names the folder to change when it cannot write to the one chosen", () => {
    const locked = folder();
    chmodSync(locked, 0o500);
    const done = install(release("0.0.23"), { dir: join(locked, "bin") });
    expect(done.status).not.toBe(0);
    expect(done.err).toContain("MARFA_INSTALL_DIR");
    chmodSync(locked, 0o700);
  });
});

describe("it checks who made the release before it installs anything", () => {
  const SIGNER =
    "https://github.com/withmarfa/marfa/.github/workflows/release.yml@refs/tags/v0.0.23";

  interface Stand {
    /** An older gh has no `attestation` command; an older cosign cannot read GitHub's bundles. */
    old?: boolean;
    /** gh answers `gh auth token` with an error when it is not signed in. */
    signedIn?: boolean;
  }

  /** A program that logs its arguments and exits as asked. */
  function standIn(
    path: string,
    name: string,
    log: string,
    exit: number,
    options: Stand = {},
  ) {
    const body =
      name === "gh"
        ? `if [ "$1" = auth ]; then exit ${options.signedIn === false ? "1" : "0"}; fi
case "$*" in *--help*) ${
            options.old
              ? 'echo "unknown command attestation" >&2; exit 1'
              : 'echo "--repo --cert-identity --cert-oidc-issuer --source-ref --deny-self-hosted-runners"; exit 0'
          } ;; esac\n`
        : `case "$*" in *--help*) ${
            options.old
              ? 'echo "--certificate-github-workflow-trigger"'
              : 'echo "--new-bundle-format --certificate-github-workflow-trigger"'
          }; exit 0 ;; esac
case "$1" in version) echo "GitVersion: v2.2.0"; exit 0 ;; esac\n`;
    writeFileSync(
      join(path, name),
      `#!/bin/sh\n${body}echo "$*" >> "${log}"\nexit ${String(exit)}\n`,
    );
    chmodSync(join(path, name), 0o755);
  }

  /** The real curl, except that GitHub's attestation API answers with one bundle, or with `status`. */
  function curlStandIn(path: string, log: string, status = 200) {
    const real = execFileSync("sh", ["-c", "command -v curl"], {
      encoding: "utf8",
    }).trim();
    writeFileSync(
      join(path, "curl"),
      `#!/bin/sh
case "$*" in
  *api.github.com*)
    echo "$*" >> "${log}.curl"
    while [ $# -gt 0 ]; do [ "$1" = -o ] && out=$2; shift; done
    printf '{"attestations":[{"bundle":{"mediaType":"bundle"}}]}' > "$out"
    printf '%s' ${String(status)}
    exit 0 ;;
esac
exec "${real}" "$@"
`,
    );
    chmodSync(join(path, "curl"), 0o755);
  }

  function withTools(
    names: ("gh" | "cosign")[],
    exit: number,
    options: Stand & { api?: number } = {},
  ) {
    const path = folder();
    const log = join(folder(), "calls");
    for (const name of names) standIn(path, name, log, exit, options);
    if (names.includes("cosign")) curlStandIn(path, log, options.api);
    return { env: { PATH: `${path}:${systemTools()}` }, log };
  }

  const calls = (log: string) =>
    existsSync(log) ? readFileSync(log, "utf8").trim().split("\n") : [];
  const installed = (dir: string) => existsSync(join(dir, "marfa"));

  it("passes a release the GitHub CLI vouches for, holding the checksum file and the archive to the release workflow on its tag", () => {
    const { env, log } = withTools(["gh"], 0);
    const done = install(release("0.0.23"), { env });
    expect(done.status, done.err).toBe(0);
    expect(installed(done.dir)).toBe(true);
    const lines = calls(log);
    expect(lines).toHaveLength(2);
    expect(lines[0]).toContain("marfa-0.0.23-checksums.txt");
    expect(lines[1]).toMatch(
      /marfa-0\.0\.23-(darwin-arm64|linux-x86_64|linux-aarch64)\.tar\.gz/,
    );
    for (const line of lines) {
      expect(line).toContain("attestation verify");
      expect(line).toContain("--repo withmarfa/marfa");
      expect(line).toContain(`--cert-identity ${SIGNER}`);
      expect(line).toContain("--source-ref refs/tags/v0.0.23");
      expect(line).toContain(
        "--cert-oidc-issuer https://token.actions.githubusercontent.com",
      );
      expect(line).toContain("--deny-self-hosted-runners");
    }
  });

  it("refuses a release the GitHub CLI does not vouch for, and installs nothing", () => {
    const { env } = withTools(["gh"], 1);
    const done = install(release("0.0.23"), { env });
    expect(done.status).not.toBe(0);
    expect(done.err).toContain("did not hold");
    expect(done.err).toContain("Nothing was installed");
    expect(installed(done.dir)).toBe(false);
  });

  it("uses cosign when there is no GitHub CLI, holding the bundle to the same workflow and tag", () => {
    const { env, log } = withTools(["cosign"], 0);
    const base = release("0.0.23");
    const done = install(base, { env });
    expect(done.status, done.err).toBe(0);
    expect(installed(done.dir)).toBe(true);
    const digest = createHash("sha256")
      .update(readFileSync(join(base, "marfa-0.0.23-checksums.txt")))
      .digest("hex");
    expect(readFileSync(`${log}.curl`, "utf8")).toContain(
      `https://api.github.com/repos/withmarfa/marfa/attestations/sha256:${digest}?per_page=100`,
    );
    const verifies = calls(log).filter((line) =>
      line.startsWith("verify-blob-attestation"),
    );
    expect(verifies).toHaveLength(2);
    for (const line of verifies) {
      expect(line).toContain("--new-bundle-format");
      expect(line).toContain("--type slsaprovenance1");
      expect(line).toContain(
        "--certificate-oidc-issuer https://token.actions.githubusercontent.com",
      );
      expect(line).toContain(`--certificate-identity ${SIGNER}`);
      expect(line).toContain(
        "--certificate-github-workflow-repository withmarfa/marfa",
      );
      expect(line).toContain("--certificate-github-workflow-trigger push");
    }
  });

  it("refuses a release cosign does not vouch for, and installs nothing", () => {
    const { env } = withTools(["cosign"], 1);
    const done = install(release("0.0.23"), { env });
    expect(done.status).not.toBe(0);
    expect(done.err).toContain("Nothing was installed");
    expect(installed(done.dir)).toBe(false);
  });

  it("prefers the GitHub CLI, and does not fall back to cosign when it refuses", () => {
    const path = folder();
    const log = join(folder(), "calls");
    standIn(path, "gh", log, 1);
    standIn(path, "cosign", log, 0);
    curlStandIn(path, log);
    const done = install(release("0.0.23"), {
      env: { PATH: `${path}:${systemTools()}` },
    });
    expect(done.status).not.toBe(0);
    expect(installed(done.dir)).toBe(false);
    expect(calls(log).some((line) => line.startsWith("verify-blob"))).toBe(
      false,
    );
  });

  it("says plainly that it could not check, prints the command to run, and installs on the checksum when no tool is present", () => {
    const done = install(release("0.0.23"));
    expect(done.status, done.err).toBe(0);
    expect(installed(done.dir)).toBe(true);
    expect(done.out).toContain("could not check who made this release");
    expect(done.out).toContain(
      `gh attestation verify marfa-0.0.23-checksums.txt --repo withmarfa/marfa --cert-identity ${SIGNER} --cert-oidc-issuer https://token.actions.githubusercontent.com --source-ref refs/tags/v0.0.23 --deny-self-hosted-runners`,
    );
  });

  it("refuses when no tool is present and MARFA_REQUIRE_PROOF is set", () => {
    const done = install(release("0.0.23"), {
      env: { MARFA_REQUIRE_PROOF: "1" },
    });
    expect(done.status).not.toBe(0);
    expect(done.err).toContain("MARFA_REQUIRE_PROOF");
    expect(installed(done.dir)).toBe(false);
  });

  it("checks nothing with MARFA_SKIP_PROOF, for the release's own proof of the script", () => {
    const { env, log } = withTools(["gh"], 1);
    const done = install(release("0.0.23"), {
      env: { ...env, MARFA_SKIP_PROOF: "1" },
    });
    expect(done.status, done.err).toBe(0);
    expect(calls(log)).toEqual([]);
  });

  it("ignores MARFA_SKIP_PROOF for a download from GitHub itself", () => {
    const path = folder();
    const log = join(folder(), "calls");
    standIn(path, "gh", log, 1);
    const base = release("0.0.23");
    const real = execFileSync("sh", ["-c", "command -v curl"], {
      encoding: "utf8",
    }).trim();
    // GitHub's address answers from the local release, as the script's own tests do not.
    writeFileSync(
      join(path, "curl"),
      `#!/bin/sh
for last; do :; done
case "$last" in
  https://github.com/withmarfa/marfa/releases/download/v0.0.23/*)
    file=\${last##*/}
    while [ $# -gt 0 ]; do [ "$1" = -o ] && out=$2; shift; done
    exec "${real}" -fsSL -o "$out" "file://${base}/$file" ;;
esac
exec "${real}" "$@"
`,
    );
    chmodSync(join(path, "curl"), 0o755);
    const done = install(base, {
      env: {
        PATH: `${path}:${systemTools()}`,
        MARFA_SKIP_PROOF: "1",
        MARFA_DOWNLOAD_BASE: "",
      },
    });
    expect(done.out).not.toContain("Skipping");
    expect(calls(log).some((line) => line.includes("attestation"))).toBe(true);
    expect(done.status).not.toBe(0);
    expect(installed(done.dir)).toBe(false);
  });

  it("falls through from a gh too old to check proofs to cosign", () => {
    const path = folder();
    const log = join(folder(), "calls");
    standIn(path, "gh", log, 1, { old: true });
    standIn(path, "cosign", log, 0);
    curlStandIn(path, log);
    const done = install(release("0.0.23"), {
      env: { PATH: `${path}:${systemTools()}` },
    });
    expect(done.status, done.err).toBe(0);
    expect(done.out).toContain("with cosign");
    expect(calls(log).some((line) => line.startsWith("attestation"))).toBe(
      false,
    );
  });

  it("falls through from a gh that is not signed in to cosign", () => {
    const path = folder();
    const log = join(folder(), "calls");
    standIn(path, "gh", log, 1, { signedIn: false });
    standIn(path, "cosign", log, 0);
    curlStandIn(path, log);
    const done = install(release("0.0.23"), {
      env: { PATH: `${path}:${systemTools()}` },
    });
    expect(done.status, done.err).toBe(0);
    expect(done.out).toContain("with cosign");
  });

  it("warns and installs when gh is too old and there is no cosign", () => {
    const { env } = withTools(["gh"], 1, { old: true });
    const done = install(release("0.0.23"), { env });
    expect(done.status, done.err).toBe(0);
    expect(done.out).toContain("could not check who made this release");
  });

  it("treats a cosign that cannot read GitHub's bundles as absent", () => {
    const { env } = withTools(["cosign"], 0, { old: true });
    const done = install(release("0.0.23"), { env });
    expect(done.status, done.err).toBe(0);
    expect(done.out).toContain("could not check who made this release");
  });

  it.each([
    [403, "asked it too often"],
    [429, "asked it too often"],
    [404, "has no proof"],
    [500, "answered 500"],
  ])(
    "refuses with a true reason when GitHub answers %i for the proof",
    (api, said) => {
      const { env } = withTools(["cosign"], 0, { api });
      const done = install(release("0.0.23"), { env });
      expect(done.status).not.toBe(0);
      expect(done.err).toContain(said);
      expect(done.err).toContain("Nothing was installed");
      expect(installed(done.dir)).toBe(false);
    },
  );
});
