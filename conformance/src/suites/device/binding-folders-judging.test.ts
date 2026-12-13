import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import { answers } from "../../device/marfa-answers.js";
import type { DoorItem } from "../../device/folder-door.js";
import {
  bindingFolderHarness,
  folderTold,
  passes,
  quiet,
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

/** A held file, a server whose history `reads` says whether it answers, and a watch that has settled. */
async function heldFile(label: string) {
  const harness = await bindingFolderHarness(label, {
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
  const history = { reads: false, asked: 0 };
  const rows = scriptFolderWrites(harness, {
    historying: () => {
      history.asked += 1;
      return history.reads ? undefined : answers.dropped();
    },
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
      expect(history.asked, "the history was asked for").toBeGreaterThan(0);
    },
    { timeout: 10_000, interval: 10 },
  );
  return { harness, watch, history };
}

it("judges a file held to be judged in a pass of its own once the server's history reads, with no other change in the directory, and then runs no pass", async () => {
  const { harness, watch, history } = await heldFile("binding-folder-judging");
  // The history is out until it reads, so only a pass the watch schedules for itself can judge the file, well before its full pass at ten minutes.
  history.reads = true;
  for (let second = 0; second < 300 && copies(harness).length === 0; second++) {
    await seconds(harness, 1);
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  expect(copies(harness), "the file was judged").toHaveLength(1);

  // The witness: the pass count moves while a file is held, and stays flat once none is.
  await settled(harness);
  await quiet(harness);
  const from = await passes(harness);
  await seconds(harness, 290);
  expect((await passes(harness)) - from).toBe(0);
  expect(watch.isOver).toBe(false);
});

it("waits between the passes that judge a file held to be judged while the server's history stays out of reach, by a wait that doubles to five minutes", async () => {
  const { harness, watch, history } = await heldFile(
    "binding-folder-judging-out",
  );
  await settled(harness);
  await quiet(harness);
  const from = await passes(harness);
  const asked = history.asked;
  await seconds(harness, 590);
  const failing = (await passes(harness)) - from;
  // The witness: the passes ran, and asked for the history that could not be read.
  expect(failing).toBeGreaterThanOrEqual(2);
  expect(history.asked).toBeGreaterThan(asked);
  expect(copies(harness)).toHaveLength(0);
  // One second doubling to five minutes allows ten passes in 590 seconds.
  expect(failing).toBeLessThanOrEqual(12);

  history.reads = true;
  for (let second = 0; second < 330 && copies(harness).length === 0; second++) {
    await seconds(harness, 1);
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  expect(
    copies(harness),
    "the file was judged once the history read",
  ).toHaveLength(1);
  expect(watch.isOver).toBe(false);
});
