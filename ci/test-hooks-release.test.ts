import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const root = fileURLToPath(new URL("..", import.meta.url));

function namingFiles(needle: string): string[] {
  const listed = execFileSync("git", ["ls-files", "-z"], {
    cwd: root,
    maxBuffer: 64 * 1024 * 1024,
  })
    .toString("utf8")
    .split("\0")
    .filter((path) => path !== "");
  const found: string[] = [];
  for (const path of listed) {
    if (
      path.endsWith(".png") ||
      path.endsWith(".ico") ||
      path.endsWith(".woff2")
    )
      continue;
    let text: string;
    try {
      text = readFileSync(`${root}${path}`, "utf8");
    } catch {
      continue;
    }
    if (text.includes(needle)) found.push(path);
  }
  return found;
}

describe("the test hooks and what is released", () => {
  it("sets none of the hooks in the image, so the released server runs with them off", () => {
    const dockerfile = readFileSync(`${root}deploy/Dockerfile`, "utf8");
    const set = [...dockerfile.matchAll(/^ENV\s+((?:.*\\\n)*.*)$/gm)]
      .flatMap((match) => match[1]?.replace(/\\\n/g, " ").split(/\s+/) ?? [])
      .map((pair) => pair.split("=")[0] ?? "")
      .filter((name) => name !== "");
    expect(set).toContain("MARFA_DATABASE_PATH");
    expect(set.filter((name) => name.startsWith("MARFA_TEST_"))).toEqual([]);
    expect(dockerfile).not.toContain("MARFA_TEST_HOOKS");

    for (const name of [
      "MARFA_TEST_HOOKS",
      "MARFA_TEST_CLOCK_OFFSET_MS",
      "MARFA_TEST_CONTRACT_VERSION",
      "MARFA_TEST_RELEASE",
      "MARFA_TEST_TUNING",
      "MARFA_TEST_NO_LOCKS",
      "MARFA_TEST_NETWORK_SHARE",
      "MARFA_TEST_MACOS_ACCESS",
    ]) {
      const naming = namingFiles(name);
      expect(naming.some((path) => path.startsWith("conformance/"))).toBe(true);
      for (const path of naming) {
        expect(
          path.startsWith("core/marfa-server/") ||
            path.startsWith("conformance/") ||
            path === ".env.example" ||
            path === "ci/test-hooks-release.test.ts",
          `${path} names ${name}, which only the server, the conformance harness and the example settings may`,
        ).toBe(true);
      }
    }
  });

  it("builds the server with the test-hooks feature for the contract runs and without it for a release", () => {
    const workflows = (name: string) =>
      readFileSync(`${root}.github/workflows/${name}`, "utf8");
    const live = workflows("core-live.yml")
      .split("\n")
      .filter((line) => /cargo build .*-p marfa-server/.test(line));
    expect(live.length).toBeGreaterThan(0);
    for (const line of live) expect(line).toContain("--features test-hooks");
    const ci = workflows("ci.yml");
    expect(ci).toMatch(
      /MARFA_SERVER_FEATURES: test-hooks\n\s+run: core\/marfa-enrichment\/native\/release\.sh "\$TARGET" --server/,
    );
    expect(workflows("release.yml")).not.toContain("test-hooks");
  });

  it("refuses a released marfa that names a test variable", () => {
    const check = `${root}scripts/release/no-test-hooks.sh`;
    const scratch = mkdtempSync(join(tmpdir(), "marfa-hooks-"));
    try {
      const run = (name: string, bytes?: string) => {
        const program = join(scratch, name);
        if (bytes !== undefined) writeFileSync(program, bytes);
        return spawnSync("bash", [check, program], { encoding: "utf8" });
      };
      expect(run("clean", "\x7fELF\0MARFA_API_URL\0").status).toBe(0);
      const hooked = run("hooked", "\x7fELF\0\x01MARFA_TEST_PANIC\0");
      expect(hooked.status).toBe(1);
      expect(hooked.stderr).toContain("MARFA_TEST_");
      expect(run("absent").status).toBe(2);
    } finally {
      rmSync(scratch, { recursive: true, force: true });
    }
    expect(
      readFileSync(`${root}scripts/release/build-programs.sh`, "utf8"),
    ).toContain('"$REPO/scripts/release/no-test-hooks.sh" "$OUT/marfa"');
  });
});
