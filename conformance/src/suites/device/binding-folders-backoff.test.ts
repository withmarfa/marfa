import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import {
  bindingFolderHarness,
  changes,
  folderTold,
  passes,
  quiet,
  rested,
  seconds,
  settled,
  type BindingFolderHarness,
} from "./binding-folders.shared.js";
import { EdgeDoor, scriptFolderWrites, sentTitles } from "./folders.shared.js";

const made: BindingFolderHarness[] = [];
afterEach(async () => {
  for (const harness of made.splice(0).reverse()) await harness.stop();
});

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

it("starts no pass for a change in a directory its include list leaves out", async () => {
  const harness = await bindingFolderHarness("binding-folder-left-out", {
    settings: { query: { types: ["core.note"] }, include: ["/Notes/**"] },
    files: { "Notes/first.md": "first\n", "Other/first.md": "first\n" },
  });
  made.push(harness);
  scriptFolderWrites(harness);
  expect((await harness.bound.sync()).ok).toBe(true);
  const watch = await harness.bound.watch();
  await folderTold(watch, "watching");
  await settled(harness);
  await rested(harness);
  const heard = await changes(harness);
  const change = (directory: string) => {
    mkdirSync(join(harness.dir, directory, "deeper"));
    writeFileSync(join(harness.dir, directory, "deeper/later.md"), "later\n");
    rmSync(join(harness.dir, directory, "first.md"));
  };
  change("Other");
  await quiet(harness);
  expect(await changes(harness)).toBe(heard);
  // The witness: the same change in a directory the list takes is heard.
  change("Notes");
  await vi.waitFor(
    async () => expect(await changes(harness)).toBeGreaterThan(heard),
    { timeout: 10_000, interval: 10 },
  );
});
