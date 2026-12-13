import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import { refusal } from "../../device/marfa-answers.js";
import type { DoorItem } from "../../device/folder-door.js";
import {
  bindingFolderHarness,
  folderTold,
  passes,
  seconds,
  settled,
  type BindingFolderHarness,
} from "./binding-folders.shared.js";
import { scriptFolderWrites, sentCreates } from "./folders.shared.js";

const made: BindingFolderHarness[] = [];
afterEach(async () => {
  for (const harness of made.splice(0).reverse()) await harness.stop();
});

const ID = "01a00000-0000-7000-8000-0000000c0002";

function note(version: number, body: string): DoorItem {
  return {
    properties: { title: "Note", body },
    type: "core.note",
    source: "device-fixtures",
    source_id: null,
    version,
    tier: "library",
    tags: [],
  };
}

function copies(harness: BindingFolderHarness) {
  return sentCreates(harness).filter(
    (sent) => sent.conflicted_copy_of !== undefined,
  );
}

it("judges a file held to be judged in a pass of its own once the server's history reads, with no other change in the directory, and then runs no pass", async () => {
  const harness = await bindingFolderHarness("binding-folder-judging", {
    items: {
      "core.note": [
        {
          item: {
            id: ID,
            version: 1,
            properties: { title: "Note", body: "one\n" },
          },
        },
      ],
    },
  });
  made.push(harness);
  // The pass that holds the file asks for the history, and so do the passes after it that no other change calls for: all find it down.
  let asked = 0;
  const rows = scriptFolderWrites(harness, {
    historying: () =>
      ++asked <= 4
        ? refusal(503, "unavailable", "The fixture's history is down")
        : undefined,
  });
  const synced = await harness.bound.sync();
  expect(synced.ok, JSON.stringify(synced)).toBe(true);
  const watch = await harness.bound.watch();
  await folderTold(watch, "watching");
  await settled(harness);

  rows.set(ID, note(2, "two, elsewhere\n"));
  const path = join(harness.dir, "Note.md");
  writeFileSync(path, readFileSync(path, "utf8").replace("one", "mine"));
  await vi.waitFor(
    async () => {
      await seconds(harness, 1);
      expect(asked, "the history was asked for").toBeGreaterThan(0);
    },
    { timeout: 10_000, interval: 10 },
  );
  // The history is down for its first four asks, so only a pass the watch schedules for itself can judge the file, well before its full pass at ten minutes.
  for (let second = 0; second < 120 && copies(harness).length === 0; second++) {
    await seconds(harness, 1);
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  expect(copies(harness), "the file was judged").toHaveLength(1);

  // The witness: the pass count moves while a file is held, and stays flat once none is.
  await settled(harness);
  const from = await passes(harness);
  await seconds(harness, 290);
  expect((await passes(harness)) - from).toBe(0);
  expect(watch.isOver).toBe(false);
});
