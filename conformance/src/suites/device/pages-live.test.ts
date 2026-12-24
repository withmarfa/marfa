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

/** An edge type that gives a note one edge to it, and leads to notes alone. */
async function toNotes(): Promise<string> {
  const id = `mock.cites.${newRunId()}`;
  const made = await client.registerEdgeType({
    id,
    label: "cites",
    cardinality: "one-to-many",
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

async function inTheBin(id: string): Promise<void> {
  const read = await client.getItem(id);
  expect(read.error?.error.details, JSON.stringify(read)).toMatchObject({
    trashed: true,
  });
}

async function linksOf(id: string, type: string): Promise<string[]> {
  const read = await client.listItemEdges(id, { edge_type: type });
  expect(read.ok, JSON.stringify(read.error)).toBe(true);
  return read.data.data
    .filter((edge) => edge.from_id === id)
    .map((edge) => edge.to_id);
}

/** The queue behind an item made with a link of the type `cites` to `end`. */
interface Made {
  device: CliDevice;
  cites: string;
  end: string;
  /** A note the server and the copy hold, with no link. */
  other: string;
  /** Files waiting on their uploads. */
  files: string[];
}

interface Later {
  name: string;
  /** Whether the item is made under the source key of `other`. */
  keyed?: boolean;
  /** Whether the drain that lands the write ends as an expired copy (`queue-and-verdicts/edge-from-move-one-expiry`). */
  expires?: boolean;
  /** Queued before the item. */
  ahead?: (made: Made) => Promise<void>;
  /** Queued after it. */
  queue?: (made: Made) => Promise<void>;
  landed: (made: Made) => Promise<void>;
}

async function unlink({ device, end }: Made): Promise<void> {
  const [link] = value(await device.edgesTo(end));
  value(await device.deleteEdge(link?.id ?? ""));
}

const behind: Later[] = [
  {
    name: "a delete of the note",
    queue: async ({ device, end }) => {
      value(await device.deleteItem(end));
    },
    landed: async ({ end }) => {
      await inTheBin(end);
    },
  },
  {
    name: "a move of the note to the bin",
    queue: async ({ device, end }) => {
      value(await device.transitionItem(end, "trashed"));
    },
    landed: async ({ end }) => {
      await inTheBin(end);
    },
  },
  {
    name: "a retype of the note",
    expires: true,
    queue: async (made) => {
      // A device refuses the new type while an edge it does not allow is held.
      await unlink(made);
      const { device, end } = made;
      const { version } = value(await device.get(end));
      value(
        await device.update(end, {
          type: "core.bookmark",
          version,
          properties: { title: "Cited", url: "https://example.com/" },
        }),
      );
    },
    landed: async ({ end }) => {
      const read = await client.getItem(end);
      expect(read.data.item.type).toBe("core.bookmark");
    },
  },
  {
    name: "another item's link to the note, in place of the one the item was made with",
    queue: async (made) => {
      await unlink(made);
      const { device, cites, end, other } = made;
      value(
        await device.createEdge({ source: other, target: end, type: cites }),
      );
    },
    landed: async ({ cites, end, other }) => {
      expect(await linksOf(other, cites)).toEqual([end]);
    },
  },
  {
    name: "a link from the row the item lands on",
    keyed: true,
    queue: async ({ device, end, other }) => {
      value(
        await device.createEdge({
          source: other,
          target: end,
          type: "references",
        }),
      );
    },
    landed: async ({ end, other }) => {
      expect(await linksOf(other, "references")).toContain(end);
    },
  },
  {
    name: "the item itself, whose links replace one the row it lands on had to another file",
    keyed: true,
    ahead: async ({ device, files, other }) => {
      value(
        await device.createEdge({
          source: other,
          target: files[1]!,
          type: "references",
        }),
      );
    },
    landed: async ({ files, other }) => {
      expect(await linksOf(other, "references")).toEqual([files[0]]);
    },
  },
];

/** Makes sixty files, enough to be held for a page without the one that keeps its place, then an item with links to the first and to a note, which the copy holds or was made offline too, then the later write. */
async function landsAheadOf(later: Later, held: boolean): Promise<void> {
  const cites = await toNotes();
  const run = newRunId();
  const onServer = async (title: string): Promise<string> => {
    const made = await client.createItem({
      type: "core.note",
      source: ctx.source,
      source_id: `${title}-${run}`,
      tier: "library",
      properties: { title, body: title },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    trackItem(ctx, made.data.item.id);
    return made.data.item.id;
  };
  const other = await onServer("Other");
  let end = held ? await onServer("Cited") : "";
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
  const files: string[] = [];
  for (let at = 0; at < 60; at += 1) {
    const queued = value(
      await device.addFile(
        fileOf(`file-${String(at)}.txt`, `file ${String(at)} of ${run}`),
        { type: "core.file" },
      ),
    );
    files.push(itemOf(queued.find((write) => write.kind === "create_item")));
  }
  if (!held)
    end = itemOf(
      value(
        await device.create({
          type: "core.note",
          properties: { title: "Cited", body: "Cited" },
        }),
      ),
    );
  const made = { device, cites, end, other, files };
  await later.ahead?.(made);
  const report = itemOf(
    value(
      await device.create({
        type: "core.note",
        properties: { title: "Report", body: "Report" },
        edges: { references: [files[0]!], [cites]: [end] },
        ...(later.keyed
          ? { source: ctx.source, sourceId: `Other-${run}` }
          : {}),
      }),
    ),
  );
  await later.queue?.(made);

  const drained = await device.drain();

  if (later.expires)
    expect(drained.ok ? "" : drained.refusal.code).toBe("copy_expired");
  else {
    const { undelivered, held } = value(drained);
    expect(undelivered + held).toBe(0);
  }
  expect(
    value(await device.queue()).filter((write) => write.verdict !== "accepted"),
    later.name,
  ).toEqual([]);
  const landed = await client.getItem(later.keyed ? other : report);
  expect(landed.status, JSON.stringify(landed.error)).toBe(200);
  expect(landed.data.item.properties.title).toBe("Report");
  expect(await linksOf(landed.data.item.id, "references")).toContain(files[0]);
  await later.landed(made);
}

it("lands an item made with links to a file waiting on its upload and to an older note, and each kind of write queued behind it", async () => {
  for (const later of behind) await landsAheadOf(later, true);
});

it("lands an item made with links to a file waiting on its upload and to a note made offline too, and each kind of write queued behind it", async () => {
  for (const later of behind) await landsAheadOf(later, false);
});

it("keeps a link queued behind a create under its item's source key that names links of its type, with sixty other links in the queue", async () => {
  const run = newRunId();
  const note = async (title: string): Promise<string> => {
    const made = await client.createItem({
      type: "core.note",
      source: ctx.source,
      source_id: `${title}-${run}`,
      tier: "library",
      properties: { title },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    trackItem(ctx, made.data.item.id);
    return made.data.item.id;
  };
  const [linked, relinked, hub] = [
    await note("Linked"),
    await note("Relinked"),
    await note("Hub"),
  ];
  const ends: string[] = [];
  for (let at = 0; at < 60; at += 1) ends.push(await note(`End ${String(at)}`));
  const [first, second] = ends as [string, string];
  const drawn = await client.createEdge({
    from_id: relinked,
    to_id: second,
    edge_type: "references",
  });
  expect(drawn.ok, JSON.stringify(drawn.error)).toBe(true);
  const store = newStore("pages-behind-keyed");
  stores.push(store);
  const device = new CliDevice({
    binary: requireBinary(),
    store,
    url: apiUrl,
    key: apiKey,
  });
  value(await device.hydrate(["core.note"], "library"));
  const link = async (source: string, target: string): Promise<void> => {
    value(await device.createEdge({ source, target, type: "references" }));
  };
  value(await device.deleteEdge(drawn.data.edge.id));
  for (const [title, item] of [
    ["Linked", linked],
    ["Relinked", relinked],
  ] as const) {
    value(
      await device.create({
        type: "core.note",
        source: ctx.source,
        sourceId: `${title}-${run}`,
        properties: { title: "Saved" },
        edges: { references: [first] },
      }),
    );
    await link(item, second);
  }
  for (const end of ends) await link(hub, end);
  // Removed elsewhere too, so nothing on the server keeps the new link out of a page.
  const removed = await client.deleteEdge(drawn.data.edge.id);
  expect(removed.ok, JSON.stringify(removed.error)).toBe(true);

  value(await device.drain());

  const creates = value(await device.queue()).filter(
    (write) => write.kind !== "delete_edge",
  );
  expect(creates.filter((write) => write.verdict !== "accepted")).toEqual([]);
  for (const item of [linked, relinked])
    expect((await linksOf(item, "references")).sort()).toEqual(
      [first, second].sort(),
    );
});
