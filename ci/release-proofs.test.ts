import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parse } from "yaml";
import { afterAll, describe, expect, it } from "vitest";

const ROOT = resolve(import.meta.dirname, "..");
const SCRIPT = join(ROOT, "scripts", "check-release-proofs.sh");

describe("the release-proofs workflow", () => {
  const { on, permissions, jobs } = parse(
    readFileSync(
      join(ROOT, ".github", "workflows", "release-proofs.yml"),
      "utf8",
    ),
  ) as {
    on: Record<string, unknown>;
    permissions: Record<string, string>;
    jobs: Record<
      string,
      {
        permissions?: unknown;
        outputs?: unknown;
        steps: { id?: string; run?: string; env?: unknown }[];
      }
    >;
  };

  it("runs each day and by hand, and nothing else starts it", () => {
    expect(Object.keys(on).sort()).toEqual(["schedule", "workflow_dispatch"]);
  });

  it("checks with no token and read access only, and hands on what failed", () => {
    expect(permissions).toEqual({ contents: "read" });
    const check = jobs.check;
    expect(check?.permissions).toBeUndefined();
    expect(check?.outputs).toEqual({
      failures: "${{ steps.check.outputs.failures }}",
    });
    const step = check?.steps.at(-1);
    expect(step).toEqual({
      name: "Check the proofs",
      id: "check",
      run: "scripts/check-release-proofs.sh",
    });
  });
});

describe("scripts/check-release-proofs.sh", () => {
  const scratch = mkdtempSync(join(tmpdir(), "release-proofs-"));
  afterAll(() => {
    rmSync(scratch, { recursive: true, force: true });
  });

  const FILES = "https://release-assets.githubusercontent.com/";
  const MARFA = "https://github.com/withmarfa/marfa/releases";
  const PLUGINS = "https://github.com/withmarfa/plugins/releases";
  const MARFA_SUMS = "marfa-9.9.9-checksums.txt";
  const REFUSED =
    "This version cannot tell whether the proof of release 9.9.9's origin holds: it names a transparency log this version does not know.";

  // `curl` answers as GitHub does, but for the first `times` requests of an address that holds `address`.
  interface Setup {
    answers?: { address: string; times?: number; answer: string }[];
    marfa?: { code: number; said: string };
  }

  function run(name: string, setup: Setup = {}) {
    const dir = join(scratch, name);
    const bin = join(dir, "bin");
    mkdirSync(bin, { recursive: true });
    const program = (file: string, lines: string[]) => {
      writeFileSync(join(bin, file), ["#!/bin/bash", ...lines, ""].join("\n"));
      chmodSync(join(bin, file), 0o755);
    };
    const overrides = (setup.answers ?? []).map(
      ({ address, times = 99, answer }) =>
        `case "$url" in *'${address}'*) if [ "$asked" -le ${String(times)} ]; then ${answer}; fi ;; esac`,
    );
    program("curl", [
      'echo "$*" >> "$FAKE_DIR/curl"',
      'url=${!#}; echo "$url" >> "$FAKE_DIR/asked"',
      'asked=$(grep -cxF -- "$url" "$FAKE_DIR/asked")',
      ...overrides,
      'case "$url" in',
      `  ${MARFA}/latest) printf '302 ${MARFA}/tag/v9.9.9' ;;`,
      `  ${PLUGINS}/latest) printf '302 ${PLUGINS}/tag/v9.9.8' ;;`,
      `  https://github.com/*) printf '302 ${FILES}%s?signed' "\${url##*/}" ;;`,
      `  ${FILES}*) while [ "$1" != --output ]; do shift; done; echo "$url" > "$2"; printf '200 ' ;;`,
      "  *) exit 97 ;;",
      "esac",
    ]);
    program("cargo", [
      '[ "$1" != build ] || exit 0',
      'while [ "$1" != -- ]; do shift; done; shift',
      'echo "$1 $2 $(basename "$3")=$(cat "$3") $(basename "$4")=$(cat "$4")" >> "$FAKE_DIR/checked"',
      '[ "$1" != marfa ] || { printf "%s\\n" "$MARFA_SAID"; exit "$MARFA_CODE"; }',
      'echo "The proof holds."',
    ]);
    program("sleep", ['echo "$1" >> "$FAKE_DIR/slept"']);
    const { status, stdout, stderr } = spawnSync("bash", [SCRIPT], {
      env: {
        PATH: `${bin}:${process.env.PATH ?? ""}`,
        TMPDIR: dir,
        FAKE_DIR: dir,
        GH_TOKEN: "test-token",
        GITHUB_OUTPUT: join(dir, "output"),
        MARFA_CODE: String(setup.marfa?.code ?? 0),
        MARFA_SAID: setup.marfa?.said ?? "The proof holds.",
      },
      encoding: "utf8",
    });
    const lines = (file: string): string[] =>
      existsSync(join(dir, file))
        ? readFileSync(join(dir, file), "utf8").split("\n").filter(Boolean)
        : [];
    return {
      status,
      stdout,
      stderr,
      asked: lines("asked"),
      curl: lines("curl"),
      checked: lines("checked"),
      slept: lines("slept"),
      failures: lines("output"),
    };
  }

  const checkedPlugins = `plugins 9.9.8 attestation.sigstore.json=${FILES}attestation.sigstore.json?signed checksums.txt=${FILES}checksums.txt?signed`;

  it("checks the newest release of each repository, and asks GitHub alone, with no token", () => {
    const result = run("held");
    expect(result.status, result.stderr).toBe(0);
    expect(result.asked).toEqual([
      `${MARFA}/latest`,
      `${MARFA}/download/v9.9.9/${MARFA_SUMS}.sigstore.json`,
      `${FILES}${MARFA_SUMS}.sigstore.json?signed`,
      `${MARFA}/download/v9.9.9/${MARFA_SUMS}`,
      `${FILES}${MARFA_SUMS}?signed`,
      `${PLUGINS}/latest`,
      `${PLUGINS}/download/v9.9.8/attestation.sigstore.json`,
      `${FILES}attestation.sigstore.json?signed`,
      `${PLUGINS}/download/v9.9.8/checksums.txt`,
      `${FILES}checksums.txt?signed`,
    ]);
    expect(result.curl.join("\n")).not.toMatch(
      /test-token|--header|-H |--location|-L /,
    );
    // Without `-q` first, curl reads the account's own settings.
    expect(result.curl.every((call) => call.startsWith("-q "))).toBe(true);
    expect(result.checked).toEqual([
      `marfa 9.9.9 ${MARFA_SUMS}.sigstore.json=${FILES}${MARFA_SUMS}.sigstore.json?signed ${MARFA_SUMS}=${FILES}${MARFA_SUMS}?signed`,
      checkedPlugins,
    ]);
    expect(result.failures).toEqual([]);
  });

  it("names the repository, the release and the refusal, and still checks the other", () => {
    const result = run("refused", { marfa: { code: 1, said: REFUSED } });
    expect(result.status).toBe(1);
    expect(result.checked).toContain(checkedPlugins);
    const failure = `- withmarfa/marfa v9.9.9: ${MARFA_SUMS}.sigstore.json was refused: ${REFUSED}`;
    expect(result.failures).toEqual(["failures<<END", failure, "END"]);
    expect(result.stdout).toContain(failure);
  });

  it("keeps a refusal that quotes what was downloaded to one line of printable text", () => {
    const result = run("hostile", {
      marfa: { code: 1, said: "made in\nEND\nother=1\n\u001b[31m$(id)" },
    });
    expect(result.failures).toEqual([
      "failures<<END",
      `- withmarfa/marfa v9.9.9: ${MARFA_SUMS}.sigstore.json was refused: made in END other=1  [31m$(id)`,
      "END",
    ]);
  });

  it("breaks a runner command that the older form reads from anywhere in a line", () => {
    const result = run("command", {
      marfa: { code: 1, said: "made in ##[error]one ###[group]two" },
    });
    const failure = `- withmarfa/marfa v9.9.9: ${MARFA_SUMS}.sigstore.json was refused: made in # # [error]one ## # [group]two`;
    expect(result.failures).toEqual(["failures<<END", failure, "END"]);
    expect(result.stdout).toContain(failure);
    expect(result.stdout).not.toContain("##[");
  });

  it("tries a download again, and passes when a later try answers", () => {
    const result = run("recovers", {
      answers: [
        { address: FILES, times: 1, answer: "printf '503 '; exit" },
        {
          address: "/latest",
          times: 2,
          answer: "echo 'curl: (28) timed out' >&2; exit 28",
        },
      ],
    });
    expect(result.status, result.stderr).toBe(0);
    expect(result.checked).toHaveLength(2);
    expect(result.slept.length).toBeGreaterThan(0);
  });

  it.each([
    [
      "that never connects",
      `${MARFA}/download`,
      "echo 'curl: (7) could not connect' >&2; exit 7",
      "curl: (7) could not connect",
      4,
    ],
    [
      "GitHub answers with an error",
      `${MARFA}/download`,
      "printf '404 '; exit",
      "the host answered 404",
      4,
    ],
    [
      "GitHub sends elsewhere",
      `${MARFA}/download`,
      "printf '302 https://files.example.com/x?secret'; exit",
      "github.com redirected it to a host that is not release-assets.githubusercontent.com",
      1,
    ],
  ])(
    "says that a file %s could not be downloaded, not that it was refused",
    (_, address, answer, why, tries) => {
      const result = run(`unfetched-${why.replace(/\W/g, "")}`, {
        answers: [{ address, answer }],
      });
      expect(result.status).toBe(1);
      expect(result.failures).toEqual([
        "failures<<END",
        `- withmarfa/marfa v9.9.9: ${MARFA_SUMS}.sigstore.json could not be downloaded: ${why}`,
        "END",
      ]);
      expect(
        result.asked.filter((url) => url.startsWith(address)),
      ).toHaveLength(tries);
      expect(result.asked.join()).not.toContain("files.example.com");
      expect(result.checked).toEqual([checkedPlugins]);
    },
  );

  it("says that a newest release could not be found when the address leads to none", () => {
    const result = run("no-release", {
      answers: [
        {
          address: `${PLUGINS}/latest`,
          answer: `printf '302 ${PLUGINS}'; exit`,
        },
      ],
    });
    expect(result.status).toBe(1);
    expect(result.failures[1]).toBe(
      `- withmarfa/plugins: the newest release could not be found: ${PLUGINS}/latest does not lead to a release`,
    );
  });

  it("does not call a proof refused when the check itself could not run", () => {
    const result = run("unjudged", { marfa: { code: 101, said: "panicked" } });
    expect(result.status).toBe(1);
    expect(result.failures[1]).toContain("could not be checked: panicked");
  });
});
