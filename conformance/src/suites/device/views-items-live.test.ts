import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { afterAll, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Item, Outcome } from "../../device/protocol.js";
import {
  cleanup,
  createTestContext,
  trackEdge,
  trackItem,
  trackView,
} from "../../utils/setup.js";
import { requireBinary } from "./harness.js";

let client: MarfaClient;
let ctx: TestContext;
let device: CliDevice;
let root: string;

interface Case {
  name: string;
  settings: Record<string, unknown>;
  /** The least a listing holds, so a pair of empty answers cannot agree. */
  atLeast: number;
  /** When set, the listing holds this many, so a wider answer cannot pass. */
  exact?: number;
  /** What the device's group keys must be, for a view that groups. */
  groupKeys?: (keys: unknown[]) => void;
}

const cases: Case[] = [];
const views = new Map<string, string>();

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

async function made(input: Parameters<MarfaClient["createItem"]>[0]) {
  const created = await client.createItem({
    source: ctx.source,
    ...input,
  });
  expect(created.ok, JSON.stringify(created.error)).toBe(true);
  trackItem(ctx, created.data.item.id);
  return created.data.item.id;
}

beforeAll(async () => {
  const context = await createTestContext("device", "views-items");
  ({ client, ctx } = context);
  const mark = ctx.source;
  const probes = [
    -2,
    0.5,
    10,
    0,
    1,
    2 ** 53,
    2 ** 53 + 2,
    1e300,
    true,
    false,
    "10",
    "2",
    "",
    "Z",
    "a",
    "é",
    "�",
    "\u{1F600}",
    null,
    undefined,
    {},
    [],
  ];
  const ids: string[] = [];
  for (const [i, probe] of probes.entries()) {
    const type = ["core.note", "core.entity", "core.media.book"][i % 3]!;
    ids.push(
      await made({
        type,
        tags: [mark, i % 3 === 0 ? "0-first" : "z-last"],
        tier: i % 4 === 0 ? "feed" : "library",
        occurred_at:
          i % 2 === 0
            ? "2026-03-29T01:30:00Z"
            : `2026-0${String(1 + (i % 6))}-10T00:00:00Z`,
        properties: {
          ...(type === "core.entity"
            ? { name: i % 2 === 0 ? `Name ${String(i)}` : "Name tie" }
            : {
                title: i % 2 === 0 ? `Title ${String(i)}` : "Title tie",
                body: "",
              }),
          ...(probe === undefined ? {} : { probe }),
          ...(type === "core.media.book"
            ? { progress: i % 2 === 0 ? "planned" : "finished" }
            : {}),
        },
      }),
    );
  }
  await made({
    type: "core.note",
    tags: [mark],
    properties: { body: "untitled" },
  });
  for (const tags of [
    ["é", "f"],
    ["�"],
    ["\u{1F600}"],
    [],
    ["a", "z"],
    ["b", "a"],
    ["B", "y"],
  ]) {
    await made({
      type: "core.note",
      tags,
      properties: { title: "Outside the mark", body: "" },
    });
  }
  for (const occurred_at of [
    "2026-03-29T01:30:00.500Z",
    "2026-03-29T03:30:00+02:00",
  ]) {
    await made({
      type: "core.note",
      tags: [mark],
      occurred_at,
      properties: { title: "Another spelling of a time", body: "" },
    });
  }
  for (const words of [
    ["kitchen"],
    ["a", "kit,"],
    "kitchen",
    ["Kitchen", "pantry"],
    [3, "kitchen", null],
    [{ word: "kitchen" }],
    [],
  ]) {
    await made({
      type: "core.note",
      tags: [mark],
      properties: { title: "A list of words", body: "", words },
    });
  }
  for (const marks of [
    [15],
    [5],
    [1, 5],
    ["5"],
    [true],
    [1],
    [[5]],
    [{ n: 5 }],
    [],
    [null],
    [5.5],
    [false],
    5,
    15,
    5.5,
    true,
    "15",
    "true",
  ]) {
    await made({
      type: "core.note",
      tags: [mark],
      properties: { title: "A list of marks", body: "", marks },
    });
  }
  const archived = ids[1]!;
  expect((await client.transitionItem(archived, "archived")).ok).toBe(true);

  const parent = await made({
    type: "core.note",
    tags: [mark],
    properties: { title: "Tree root", body: "" },
  });
  root = parent;
  const child = await made({
    type: "core.note",
    tags: [mark],
    properties: { title: "Tree child", body: "" },
  });
  const sibling = await made({
    type: "core.entity",
    tags: [mark],
    properties: { name: "Tree sibling" },
  });
  const grandchild = await made({
    type: "core.note",
    tags: [mark],
    properties: { title: "Tree grandchild", body: "" },
  });
  const trashedChild = await made({
    type: "core.note",
    tags: [mark],
    properties: { title: "Tree trashed", body: "" },
  });
  for (const [from, to] of [
    [parent, child],
    [parent, sibling],
    [child, grandchild],
    [parent, trashedChild],
  ] as const) {
    const edge = await client.createEdge({
      from_id: from,
      to_id: to,
      edge_type: "parent-of",
    });
    expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
    trackEdge(ctx, edge.data.edge.id);
  }
  expect((await client.deleteItem(trashedChild)).ok).toBe(true);

  // A part restored on its own while its host stays in the bin is no part.
  const parts = `${mark}-parts`;
  for (const tag of ["restored", "kept"]) {
    const host = await made({
      type: "core.entity",
      tags: [parts],
      properties: { name: `A ${tag} comment's host` },
    });
    const part = await made({
      type: "core.note",
      tags: [parts],
      properties: { title: `A ${tag} comment`, body: "" },
    });
    const edge = await client.createEdge({
      from_id: part,
      to_id: host,
      edge_type: "comments-on",
    });
    expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
    trackEdge(ctx, edge.data.edge.id);
    if (tag === "restored") {
      expect((await client.deleteItem(host)).ok).toBe(true);
      expect((await client.restoreItem(part)).ok).toBe(true);
    }
  }

  const filter = `tags contains "${mark}"`;
  const asc = (by: string) => ({ by, direction: "asc" });
  const desc = (by: string) => ({ by, direction: "desc" });
  const add = (
    name: string,
    settings: Record<string, unknown>,
    atLeast = 10,
    exact?: number,
    groupKeys?: Case["groupKeys"],
  ) => {
    const query = {
      types: ["core.note", "core.entity", "core.media.book"],
      filter,
      ...((settings.query as Record<string, unknown> | undefined) ?? {}),
    };
    cases.push({
      name,
      settings: { ...settings, query },
      atLeast,
      exact,
      groupKeys,
    });
  };
  add("no sort", {});
  add("title ascending", { sort: [asc("title")] });
  add("title descending", { sort: [desc("title")] });
  add("type ascending", { sort: [asc("type")] });
  add("state then title", { sort: [asc("state"), asc("title")] });
  add("tier descending", { sort: [desc("tier")] });
  add("tags ascending", { sort: [asc("tags")] });
  add("tags descending", { sort: [desc("tags")] });
  const everyTagging = { filter: `source eq "${ctx.source}"` };
  add("untagged items, tags ascending", {
    query: everyTagging,
    sort: [asc("tags")],
  });
  add("untagged items, tags descending", {
    query: everyTagging,
    sort: [desc("tags")],
  });
  add("probe ascending", { sort: [asc("properties.probe")] });
  add("probe descending", { sort: [desc("properties.probe")] });
  add("a property no item holds", { sort: [asc("properties.absent")] });
  add("occurred_at ascending", { sort: [asc("occurred_at")] });
  add("occurred_at descending", { sort: [desc("occurred_at")] });
  add("created_at descending", { sort: [desc("created_at")] });
  add("several keys", {
    sort: [asc("tier"), desc("properties.probe"), asc("title"), asc("type")],
  });
  add("ten keys", {
    sort: [
      asc("type"),
      desc("tier"),
      asc("state"),
      asc("tags"),
      desc("title"),
      asc("properties.probe"),
      desc("properties.absent"),
      asc("occurred_at"),
      desc("updated_at"),
      asc("created_at"),
    ],
  });
  add("archived only", { query: { state: ["archived"] } }, 1);
  add("feed only", { query: { tier: "feed" }, sort: [asc("title")] }, 2);
  add(
    "two types with subtypes",
    {
      query: { types: ["core.entity", "core.media.book"] },
      sort: [asc("title"), desc("type")],
    },
    4,
  );
  add(
    "beneath a parent",
    { query: { beneath: root }, sort: [asc("title")] },
    4,
  );
  add("beneath a leaf", { query: { beneath: grandchild } }, 1);
  add(
    "parts, with a host in the bin the copy holds",
    { query: { filter: `tags contains "${parts}" AND part eq true` } },
    1,
    1,
  );
  const words = (condition: string) => ({
    filter: `${filter} AND properties.words ${condition}`,
  });
  add("a member equal", { query: words('eq "kitchen"') }, 3);
  add("no member equal", { query: words('neq "kitchen"') }, 4);
  add("a member holding text", { query: words('contains "kit"') }, 5);
  add("a member beginning with text", { query: words('starts_with "kit"') }, 5);
  const marks = (condition: string) => ({
    filter: `${filter} AND properties.marks ${condition}`,
  });
  add("a member equal to a number", { query: marks("eq 5") }, 3, 3);
  add("a member equal to a boolean", { query: marks("eq true") }, 4, 4);
  add("no member equal to a number", { query: marks("neq 5") }, 15, 15);
  add("no member equal to a boolean", { query: marks("neq 1") }, 14, 14);
  add("contains a number", { query: marks("contains 5") }, 6, 6);
  add("contains a boolean", { query: marks("contains true") }, 4, 4);

  const grouped = (
    name: string,
    settings: Record<string, unknown>,
    groupKeys: Case["groupKeys"],
  ) => add(name, settings, 10, undefined, groupKeys);
  const presence = (by: string) => ({ group: { by, bucket: "presence" } });
  const bothPresences = (keys: unknown[]) =>
    expect(keys).toEqual([false, true]);
  grouped(
    "presence of a property",
    presence("properties.probe"),
    bothPresences,
  );
  grouped("presence of tags", presence("tags"), (keys) =>
    expect(keys).toEqual([true]),
  );
  grouped("presence of an edge", presence("edge[parent-of]"), bothPresences);
  grouped(
    "presence of a backref",
    presence("backref[parent-of]"),
    bothPresences,
  );
  grouped(
    "presence with a hidden group",
    {
      group: { by: "properties.probe", bucket: "presence", hidden: [false] },
    },
    (keys) => expect(keys).toEqual([true]),
  );
  grouped("source", { group: { by: "source" } }, (keys) =>
    expect(keys).toEqual([ctx.source]),
  );
  grouped(
    "status group, with an order and a hidden null group",
    {
      group: {
        by: "status_group",
        order: ["completed", "not_started"],
        hidden: [null],
      },
    },
    (keys) => expect(keys).toEqual(["completed", "not_started"]),
  );
  grouped("status group", { group: { by: "status_group" } }, (keys) =>
    expect(keys).toEqual(["not_started", "completed", null]),
  );

  for (const item of cases) {
    const saved = await client.createView({
      title: `Parity ${item.name}`,
      ...item.settings,
    });
    expect(saved.ok, `${item.name}: ${JSON.stringify(saved.error)}`).toBe(true);
    views.set(item.name, saved.data.item.id);
    trackView(ctx, saved.data.item.id);
  }
  device = new CliDevice({
    binary: requireBinary(),
    store: newStore("views-items-parity"),
    url: context.apiUrl,
    key: context.apiKey,
  });
  value(
    await device.hydrate(
      ["core.note", "core.entity", "core.media.book", "system.view"],
      "all",
      { edgeTypes: ["parent-of", "comments-on"] },
    ),
  );
});

afterAll(async () => {
  if (device) rmSync(dirname(device.store), { recursive: true, force: true });
  if (ctx) await cleanup(ctx);
});

it("lists a view's items in the order the server does, for each sort and query", async () => {
  const counts: string[] = [];
  for (const item of cases) {
    const id = views.get(item.name)!;
    const remote: string[] = [];
    let cursor: string | undefined;
    do {
      const page = await client.listViewItems(id, { limit: 3, cursor });
      expect(page.ok, `${item.name}: ${JSON.stringify(page.error)}`).toBe(true);
      remote.push(...page.data.data.map((row) => row.id));
      cursor = page.data.next_cursor ?? undefined;
    } while (cursor !== undefined);
    const counted =
      item.exact === undefined
        ? remote.length >= item.atLeast
        : remote.length === item.exact;
    if (!counted) {
      counts.push(
        item.exact === undefined
          ? `${item.name}: the server listed ${remote.length}, expected at least ${item.atLeast}`
          : `${item.name}: the server listed ${remote.length}, expected ${item.exact}`,
      );
    }
    expect(new Set(remote).size, `${item.name}: an item twice`).toBe(
      remote.length,
    );

    const local: string[] = [];
    for (let offset = 0; offset < remote.length + 4; offset += 4) {
      const page = value(
        await device.attempt([
          "items",
          "list",
          "--view",
          id,
          "--limit",
          "4",
          "--offset",
          String(offset),
        ]),
      ) as { data: Item[] };
      local.push(...page.data.map((row) => row.id));
    }
    expect(local, item.name).toEqual(remote);

    if (item.groupKeys) {
      const answer = value(await device.attempt(["views", "groups", id])) as {
        data: { key: unknown; count: number }[];
      };
      item.groupKeys(answer.data.map((group) => group.key));
    }
  }
  expect(counts).toEqual([]);
});
