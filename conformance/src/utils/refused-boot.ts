import { createHash } from "node:crypto";
import { expect } from "vitest";
import type { RefusedBoot } from "./fresh-server.js";
import { groupOf, signalGroup } from "./server-process.js";
import { isRunning, onCleanup } from "./temp-folder.js";

export function refusalText(refused: RefusedBoot): string {
  for (const line of refused.output.split("\n")) {
    try {
      const entry = JSON.parse(line) as { message?: string; error?: string };
      if (entry.message === "Failed to start server") {
        return String(entry.error);
      }
    } catch {}
  }
  throw new Error(`the server logged no refusal:\n${refused.output}`);
}

export function listened(refused: RefusedBoot): boolean {
  return refused.output.includes("Marfa server listening");
}

export function settingLines(refused: RefusedBoot): string[] {
  const [heading, ...lines] = refusalText(refused).split("\n");
  expect(heading).toBe("The server cannot start; fix these settings:");
  return lines.map((line) => line.trim());
}

export const EMPTY_FILE = createHash("sha256").update("").digest("hex");

/** Opening a database in write-ahead mode makes an empty log and an index of it even when the open is refused, and neither is a change to what the database holds. */
export function expectDatabaseUnchanged(refused: RefusedBoot): void {
  expect(refused.after.db).toBe(refused.before.db);
  expect(["absent", EMPTY_FILE]).toContain(refused.after.wal);
}

export function stopServerAtCleanup(state: string): void {
  onCleanup(() => {
    let group: number;
    try {
      group = groupOf(state);
    } catch {
      return;
    }
    if (!isRunning(group)) return;
    signalGroup(group, "SIGTERM");
    const deadline = Date.now() + 5_000;
    while (isRunning(group) && Date.now() < deadline) {
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 100);
    }
    if (isRunning(group)) signalGroup(group, "SIGKILL");
  });
}
