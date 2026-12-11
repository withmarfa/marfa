import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import {
  bindingFolderHarness,
  folderTick,
  folderTold,
  type BindingFolderHarness,
} from "./binding-folders.shared.js";
import {
  EdgeDoor,
  scriptFolderWrites,
  sentTitles,
  settingsFile,
} from "./folders.shared.js";

const made: BindingFolderHarness[] = [];
afterEach(async () => {
  for (const harness of made.splice(0).reverse()) await harness.stop();
});

const SECOND = 1_000;

async function watched(label: string) {
  const edges = new EdgeDoor();
  const harness = await bindingFolderHarness(label, {
    settings: { query: { types: ["core.note"] } },
    events: [edges.stream()],
  });
  made.push(harness);
  scriptFolderWrites(harness, { edges });
  const synced = await harness.bound.sync();
  expect(synced.ok, JSON.stringify(synced)).toBe(true);
  return harness;
}

/** Moves the clock a second at a time, letting the watch take each step. */
async function seconds(
  harness: BindingFolderHarness,
  count: number,
): Promise<void> {
  for (let second = 0; second < count; second += 1) {
    await harness.device.clock.advance(SECOND);
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}

function passes(harness: BindingFolderHarness): Promise<number> {
  return harness.device.hooks.reached("folder-pass-start");
}

/**
 * Returns when a pass begun after the watch heard a rewrite of the settings file
 * has ended. FSEvents can report the folder's own making after the watch starts,
 * but in order, so by then the watch has heard it and run its first pass.
 */
async function settled(harness: BindingFolderHarness): Promise<void> {
  const { hooks } = harness.device;
  const heard = await hooks.reached("folder-file-changed");
  const settings = settingsFile(harness);
  writeFileSync(settings, readFileSync(settings));
  await vi.waitFor(
    async () => {
      expect(await hooks.reached("folder-file-changed")).toBeGreaterThan(heard);
    },
    { timeout: 10_000, interval: 10 },
  );
  const before = await passes(harness);
  await vi.waitFor(
    async () => {
      if ((await passes(harness)) === before) await folderTick(harness.device);
      expect(await passes(harness)).toBeGreaterThan(before);
      expect(await hooks.reached("folder-pass-ended")).toBe(
        await passes(harness),
      );
    },
    { timeout: 10_000, interval: 10 },
  );
}

it("spaces passes that keep failing by a wait that doubles to five minutes, and runs one soon after a change on disk", async () => {
  const harness = await watched("binding-folder-backoff");
  await harness.server.offline();
  writeFileSync(
    join(harness.dir, "Waiting.md"),
    "---\ntitle: Waiting\n---\nfor a server that cannot be reached\n",
  );
  const watch = await harness.bound.watch();
  await folderTold(watch, "watching");
  await settled(harness);
  const from = await passes(harness);
  await seconds(harness, 590);
  const failing = (await passes(harness)) - from;
  // The witness: the passes ran, and found the server cannot be reached.
  expect(failing).toBeGreaterThanOrEqual(2);
  // One second doubling to five minutes allows ten passes in 590 seconds.
  expect(failing).toBeLessThanOrEqual(12);
  writeFileSync(join(harness.dir, "Changed.md"), "a change on disk\n");
  await vi.waitFor(
    async () => {
      await seconds(harness, 1);
      expect(await passes(harness)).toBeGreaterThan(from + failing);
    },
    { timeout: 10_000, interval: 10 },
  );
  expect(watch.isOver).toBe(false);
});

it("leaves a folder at rest with no pass but its full pass, and sends a change on disk within seconds", async () => {
  const harness = await watched("binding-folder-at-rest");
  const watch = await harness.bound.watch();
  await folderTold(watch, "watching");
  await settled(harness);
  const from = await passes(harness);
  await seconds(harness, 590);
  expect((await passes(harness)) - from).toBe(0);
  writeFileSync(
    join(harness.dir, "Sent.md"),
    "---\ntitle: Sent\n---\nwritten while watched\n",
  );
  await vi.waitFor(
    async () => {
      await seconds(harness, 1);
      expect(sentTitles(harness)).toEqual(["Sent"]);
    },
    { timeout: 10_000, interval: 10 },
  );
  expect(watch.isOver).toBe(false);
});
