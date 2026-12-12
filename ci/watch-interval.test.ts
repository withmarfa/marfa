import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const ROOT = resolve(import.meta.dirname, "..");

const tracked = execFileSync("git", ["ls-files", "-z"], {
  cwd: ROOT,
  encoding: "utf8",
})
  .split("\0")
  .filter((path) => /^\.agents\/|(^|\/)AGENTS\.md$/.test(path));

describe("a wait on CI in the agent instructions", () => {
  it("passes an interval that stays within GitHub's API limit", () => {
    const waits = tracked.flatMap((path) =>
      readFileSync(resolve(ROOT, path), "utf8")
        .split("\n")
        .map((line, index) => ({ at: `${path}:${String(index + 1)}`, line }))
        .filter(({ line }) => /gh run watch|--watch/.test(line)),
    );
    expect(waits.length).toBeGreaterThan(0);
    expect(
      waits.filter(({ line }) => !line.includes("--interval 120")),
    ).toEqual([]);
  });
});
