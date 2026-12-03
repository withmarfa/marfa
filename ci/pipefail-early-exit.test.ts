// `grep -q` exiting early closes the pipe and `pipefail` then fails the pipeline even though grep matched.
// GitHub runs a `run:` step under `bash -e` without pipefail, so only blocks that set it are checked.
import { execFileSync } from "node:child_process";
import { describe, it, expect } from "vitest";
import { readFileSync, readdirSync } from "node:fs";
import { resolve, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const WORKFLOWS = join(ROOT, ".github", "workflows");

const EARLY_EXIT_CONSUMER =
  /(?<!\|)\|(?!\|)\s*(grep\s+(?:-\S*\s+)*-\S*q|grep\s+(?:-\S*\s+)*-m\s*\d|head\b)/;
const SETS_PIPEFAIL = /^\s*set\s[^#\n]*\bpipefail\b/m;

export function runBlocks(text: string): string[] {
  const lines = text.split("\n");
  const blocks: string[] = [];
  for (let i = 0; i < lines.length; i++) {
    const m = /^(\s*)-?\s*run:\s*\|/.exec(lines[i] ?? "");
    if (!m) continue;
    const indent = (m[1] ?? "").length;
    const body: string[] = [];
    for (let j = i + 1; j < lines.length; j++) {
      const line = lines[j] ?? "";
      if (line.trim() !== "" && line.length - line.trimStart().length <= indent)
        break;
      body.push(line);
    }
    blocks.push(body.join("\n"));
  }
  return blocks;
}

export function offendingLines(text: string): string[] {
  return runBlocks(text)
    .filter((block) => SETS_PIPEFAIL.test(block))
    .flatMap((block) => block.split("\n").map((l) => l.trim()))
    .filter(
      (line) =>
        !line.startsWith("#") &&
        EARLY_EXIT_CONSUMER.test(line) &&
        !line.includes("|| true"),
    );
}

export function scriptOffendingLines(text: string): string[] {
  if (!SETS_PIPEFAIL.test(text)) return [];
  return text
    .split("\n")
    .map((l) => l.trim())
    .filter(
      (line) =>
        !line.startsWith("#") &&
        EARLY_EXIT_CONSUMER.test(line) &&
        !line.includes("|| true"),
    );
}

describe("a decision taken from a pipeline that can exit early", () => {
  const files = readdirSync(WORKFLOWS).filter((f) => f.endsWith(".yml"));

  it("finds the workflows, so an empty pass cannot be a missing directory", () => {
    expect(files.length).toBeGreaterThan(0);
  });

  it.each(files)("does not appear in %s", (file) => {
    expect(offendingLines(readFileSync(join(WORKFLOWS, file), "utf8"))).toEqual(
      [],
    );
  });

  it("recognizes the shape, and only where pipefail is set", () => {
    const withPipefail = [
      "      - run: |",
      "          set -euo pipefail",
      "          if echo \"$changed\" | grep -qE '^packages/' ; then",
      "            echo yes",
      "          fi",
    ].join("\n");
    expect(offendingLines(withPipefail)).toHaveLength(1);

    const withoutPipefail = withPipefail.replace(
      "          set -euo pipefail\n",
      "",
    );
    expect(offendingLines(withoutPipefail)).toEqual([]);

    const hereString = withPipefail.replace(
      "if echo \"$changed\" | grep -qE '^packages/' ; then",
      "if grep -qE '^packages/' <<< \"$changed\"; then",
    );
    expect(offendingLines(hereString)).toEqual([]);

    const orExit = withPipefail.replace(
      "if echo \"$changed\" | grep -qE '^packages/' ; then",
      "echo \"$changed\" | grep -qE '^packages/' || exit 1",
    );
    expect(offendingLines(orExit)).toHaveLength(1);
  });
});

describe("an early-exit pipeline in a script that sets pipefail", () => {
  const scripts = execFileSync("git", ["ls-files", "*.sh"], {
    cwd: ROOT,
    encoding: "utf8",
  })
    .split("\n")
    .filter(Boolean);

  it("finds the scripts, so an empty pass cannot be a missing listing", () => {
    expect(scripts.length).toBeGreaterThan(0);
  });

  it.each(scripts)("does not appear in %s", (file) => {
    expect(
      scriptOffendingLines(readFileSync(join(ROOT, file), "utf8")),
    ).toEqual([]);
  });

  it("recognizes the shape, and only where pipefail is set", () => {
    const withPipefail = [
      "set -euo pipefail",
      'docker logs "$c" 2>&1 | grep -q "ready" || fail "not ready"',
      'logged() { docker logs "$c" 2>&1 | grep -q "ready"; }',
    ].join("\n");
    expect(scriptOffendingLines(withPipefail)).toHaveLength(2);

    expect(
      scriptOffendingLines(withPipefail.replace("set -euo pipefail\n", "")),
    ).toEqual([]);

    const hereString = [
      "set -euo pipefail",
      'grep -q "ready" <<<"$(docker logs "$c" 2>&1)" || fail "not ready"',
    ].join("\n");
    expect(scriptOffendingLines(hereString)).toEqual([]);
  });

  it("reads every way of setting pipefail and of stopping early, and no list", () => {
    for (const set of ["set -eu -o pipefail", "set -o errexit -o pipefail"]) {
      expect(
        scriptOffendingLines(`${set}\nlog | grep -q x || fail`),
        set,
      ).toHaveLength(1);
    }
    expect(
      scriptOffendingLines("set -euo pipefail\nlog | grep -m1 x"),
    ).toHaveLength(1);
    expect(
      scriptOffendingLines(
        "set -euo pipefail\ngrep -q a f || grep -q b f\n[ -f f ] || head -n1 g",
      ),
    ).toEqual([]);
  });
});
