import { afterAll, afterEach, beforeAll, expect, it } from "vitest";
import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome, QueuedWrite } from "../../device/protocol.js";
import {
  cleanup,
  createTestContext,
  newRunId,
  trackEdgeType,
  trackItem,
} from "../../utils/setup.js";
import { fileOf, requireBinary } from "./harness.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
const stores: string[] = [];

beforeAll(async () => {
  ({ client, ctx, apiUrl, apiKey } = await createTestContext(
    "device",
    "pages",
  ));
});
afterEach(() => {
  for (const store of stores.splice(0))
    rmSync(dirname(store), { recursive: true, force: true });
});
afterAll(async () => {
  if (ctx) await cleanup(ctx);
});

function value<T>(outcome: Outcome<T>): T {
  expect(outcome.ok, JSON.stringify(outcome)).toBe(true);
  if (!outcome.ok) throw new Error(outcome.refusal.raw);
  return outcome.value;
}

/** An edge type whose edges lead to notes alone. */
async function toNotes(): Promise<string> {
  const id = `mock.cites.${newRunId()}`;
  const made = await client.registerEdgeType({
    id,
    label: "cites",
    cardinality: "many-to-many",
    from_type_constraints: [],
    to_type_constraints: ["core.note"],
    cascade_on_delete: "orphan",
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackEdgeType(ctx, id);
  return id;
}

function itemOf(write: QueuedWrite | undefined): string {
  const id = write?.item_id ?? "";
  expect(id, JSON.stringify(write)).not.toBe("");
  trackItem(ctx, id);
  return id;
}

const behind = [
  async (device: CliDevice, id: string) => {
    value(await device.deleteItem(id));
  },
  async (device: CliDevice, id: string) => {
    value(await device.transitionItem(id, "trashed"));
  },
  // A device refuses the new type while an edge it does not allow is held.
  async (device: CliDevice, id: string) => {
    const [link] = value(await device.edgesTo(id));
    value(await device.deleteEdge(link?.id ?? ""));
    const { version } = value(await device.get(id));
    value(
      await device.update(id, {
        type: "core.bookmark",
        version,
        properties: { title: "Cited", url: "https://example.com/" },
      }),
    );
  },
];

/** Makes fifty files, then an item with links to the first and to a note, which the copy holds or was made offline too, then the later write. */
async function landsAheadOf(
  then: (device: CliDevice, id: string) => Promise<void>,
  held: boolean,
): Promise<void> {
  const cites = await toNotes();
  let end = "";
  if (held) {
    const made = await client.createItem({
      type: "core.note",
      source: ctx.source,
      tier: "library",
      properties: { title: "Cited", body: "cited" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    end = made.data.item.id;
    trackItem(ctx, end);
  }
  const store = newStore("pages-live");
  stores.push(store);
  const device = new CliDevice({
    binary: requireBinary(),
    store,
    url: apiUrl,
    key: apiKey,
  });
  value(
    await device.hydrate(
      ["core.note", "core.file", "core.bookmark"],
      "library",
    ),
  );
  const run = newRunId();
  const files: string[] = [];
  for (let at = 0; at < 50; at += 1) {
    const queued = value(
      await device.addFile(
        fileOf(`file-${String(at)}.txt`, `file ${String(at)} of ${run}`),
        { type: "core.file" },
      ),
    );
    files.push(itemOf(queued.find((write) => write.kind === "create_item")));
  }
  const note = (title: string, edges: Record<string, string[]> = {}) =>
    device.create({
      type: "core.note",
      properties: { title, body: title },
      edges,
    });
  if (!held) end = itemOf(value(await note("Cited")));
  const report = itemOf(
    value(await note("Report", { references: [files[0]!], [cites]: [end] })),
  );
  await then(device, end);

  const drained = value(await device.drain());

  expect(
    drained.verdicts.filter(
      (entry) => entry.kind === "create_item" && entry.verdict !== "accepted",
    ),
  ).toEqual([]);
  expect(drained.undelivered + drained.held).toBe(0);
  const landed = await client.getItem(report);
  expect(landed.status, JSON.stringify(landed.error)).toBe(200);
}

it("lands an item made with links to a file waiting on its upload and to an older note, ahead of a delete, a move to the bin or a retype of the note", async () => {
  for (const then of behind) await landsAheadOf(then, true);
});

it("lands an item made with links to a file waiting on its upload and to a note made offline too, ahead of a delete, a move to the bin or a retype of the note", async () => {
  for (const then of behind) await landsAheadOf(then, false);
});
