import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const root = fileURLToPath(new URL("..", import.meta.url));

function ignored(path: string): boolean {
  const checked = spawnSync("git", ["check-ignore", "-q", "--no-index", path], {
    cwd: root,
  });
  if (checked.status !== 0 && checked.status !== 1) {
    throw new Error(`git check-ignore failed: ${String(checked.stderr)}`);
  }
  return checked.status === 0;
}

describe("a local server's state folder", () => {
  it("is ignored under any name with the prefix, at any depth", () => {
    for (const path of [
      ".marfa-state/env",
      "conformance/.marfa-state/env",
      "conformance/.marfa-state-s7r/env",
      "conformance/.marfa-state-s7r/blobs/ab/cd",
      "core/marfa-server/.marfa-state.second/server.log",
    ]) {
      expect(ignored(path), `${path} is committable`).toBe(true);
    }
  });

  it("leaves a path without the prefix alone", () => {
    for (const path of [
      "conformance/marfa-state-s7r/env",
      "conformance/src/marfa-state.ts",
    ]) {
      expect(ignored(path), `${path} is ignored`).toBe(false);
    }
  });
});
