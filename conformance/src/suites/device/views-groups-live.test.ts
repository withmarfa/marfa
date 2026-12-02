import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { afterAll, beforeAll, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import {
  cleanup,
  createTestContext,
  trackEdge,
  trackItem,
  trackKey,
  trackView,
} from "../../utils/setup.js";
import { requireBinary } from "./harness.js";

type Group = { key: unknown; count: number };

interface Case {
  name: string;
  settings: Record<string, unknown>;
  /** Whether the key that reads less is asked too: its copy holds notes alone. */
  reader: boolean;
  zones: string[];
}

let client: MarfaClient;
let reader: MarfaClient;
let ctx: TestContext;
let owner: CliDevice;
let narrow: CliDevice;
const cases: Case[] = [];
const views = new Map<string, string>();
/** Items the key that reads less cannot read, which some notes point to. */
let unread: string[] = [];

const ALL = ["core.note", "core.entity", "core.media.book"];
/** Cases with one group by construction: one source writes, all in one month. */
const SINGLE = new Set(["no group", "source", "created_at by month"]);

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

beforeAll(async () => {
  const context = await createTestContext("device", "views-groups");
  ({ client, ctx } = context);
  const mark = ctx.source;
  const made = async (input: Parameters<MarfaClient["createItem"]>[0]) => {
    const created = await client.createItem({ source: ctx.source, ...input });
    expect(created.ok, JSON.stringify(created.error)).toBe(true);
    trackItem(ctx, created.data.item.id);
    return created.data.item.id;
  };
  const times = [
    "2026-03-28T22:30:00Z",
    "2026-03-29T00:30:00Z",
    "2026-03-29T22:30:00Z",
    "2026-03-31T23:30:00Z",
    "2026-11-01T05:30:00Z",
    "2026-12-31T23:30:00Z",
    "2025-12-31T23:30:00Z",
  ];
  const probes = [
    1,
    1.0,
    2,
    true,
    false,
    "a",
    "B",
    "",
    null,
    {},
    [],
    undefined,
  ];
  const notes: string[] = [];
  for (const [i, probe] of probes.entries()) {
    notes.push(
      await made({
        type: "core.note",
        tags: i % 3 === 0 ? [mark] : [mark, i % 2 === 0 ? "even" : "odd"],
        tier: i % 4 === 0 ? "feed" : "library",
        occurred_at: times[i % times.length],
        properties: {
          title: i % 5 === 0 ? "Tie" : `Note ${String(i)}`,
          ...(probe === undefined ? {} : { probe }),
          ...(i % 4 === 1 ? { due: "2026-03-29" } : {}),
          ...(i % 4 === 2 ? { due: "not a date" } : {}),
        },
      }),
    );
  }
  const entities: string[] = [];
  for (const [i, name] of ["Ada", "Ben", "Cy"].entries()) {
    entities.push(
      await made({
        type: "core.entity",
        tags: [mark],
        occurred_at: times[i + 1],
        properties: { name, probe: i },
      }),
    );
  }
  unread = entities;
  const books: string[] = [];
  for (const progress of ["planned", "started", "finished", "abandoned"]) {
    books.push(
      await made({
        type: "core.media.book",
        tags: [mark, "book"],
        occurred_at: times[3],
        properties: { title: `A ${progress} book`, progress },
      }),
    );
  }
  for (const [from, to] of [
    [notes[0], notes[1]],
    [notes[0], notes[2]],
    [notes[1], notes[2]],
    [notes[0], entities[0]],
    [notes[3], entities[0]],
    [notes[3], entities[1]],
    [entities[0], notes[4]],
    [entities[2], notes[4]],
    [entities[2], notes[5]],
    [books[0], notes[5]],
    [notes[6], books[1]],
  ] as const) {
    const edge = await client.createEdge({
      from_id: from!,
      to_id: to!,
      edge_type: "references",
    });
    expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
    trackEdge(ctx, edge.data.edge.id);
  }

  // A part restored on its own while its host stays in the bin is no part.
  const parts = `${mark}-parts`;
  const hosts: string[] = [];
  for (const name of ["Binned host", "Kept host"]) {
    hosts.push(
      await made({ type: "core.entity", tags: [parts], properties: { name } }),
    );
  }
  for (const [host, tag] of [
    [hosts[0], "restored"],
    [hosts[1], "part"],
  ] as const) {
    const part = await made({
      type: "core.note",
      tags: [parts, tag],
      properties: { title: `A ${tag} comment` },
    });
    const edge = await client.createEdge({
      from_id: part,
      to_id: host!,
      edge_type: "comments-on",
    });
    expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
    trackEdge(ctx, edge.data.edge.id);
    if (tag === "restored") {
      expect((await client.deleteItem(host!)).ok).toBe(true);
      expect((await client.restoreItem(part)).ok).toBe(true);
    }
  }

  const zones = ["UTC", "Europe/Paris", "America/New_York"];
  const add = (
    name: string,
    group: Record<string, unknown>,
    options: {
      reader?: boolean;
      types?: string[];
      zones?: string[];
      filter?: string;
    } = {},
  ) =>
    cases.push({
      name,
      settings: {
        query: {
          types: options.types ?? ALL,
          filter: options.filter ?? `tags contains "${mark}"`,
        },
        ...(Object.keys(group).length > 0 ? { group } : {}),
      },
      reader: options.reader ?? false,
      zones: options.zones ?? ["UTC"],
    });
  const notesOnly = { types: ["core.note"], reader: true };
  add("tags", { by: "tags" });
  add("source", { by: "source" });
  add("type", { by: "type" });
  add("tier", { by: "tier" });
  add("title", { by: "title" });
  add("a property", { by: "properties.probe" });
  add("a property with an order and hidden groups", {
    by: "properties.probe",
    order: ["a", null, 2],
    hidden: [false, "B"],
  });
  add("status group", { by: "status_group" });
  add("status group with an order", {
    by: "status_group",
    order: ["canceled"],
    hidden: ["in_progress"],
  });
  add("presence of a property", { by: "properties.probe", bucket: "presence" });
  for (const bucket of ["day", "week", "month", "year"]) {
    add(`occurred_at by ${bucket}`, { by: "occurred_at", bucket }, { zones });
    add(
      `a date property by ${bucket}`,
      { by: "properties.due", bucket },
      { zones },
    );
  }
  add("created_at by month", { by: "created_at", bucket: "month" });
  add("an edge", { by: "edge[references]" });
  add("a backref", { by: "backref[references]" });
  add("presence of an edge", { by: "edge[references]", bucket: "presence" });
  add("no group", {});
  add(
    "parts, with a host in the bin the copy holds",
    { by: "tags" },
    { filter: `tags contains "${parts}" AND part eq true` },
  );
  add("notes by tags", { by: "tags" }, notesOnly);
  add("notes by a property", { by: "properties.probe" }, notesOnly);
  add(
    "notes by month",
    { by: "occurred_at", bucket: "month" },
    { ...notesOnly, zones },
  );
  add("notes by an edge", { by: "edge[references]" }, notesOnly);
  add("notes by a backref", { by: "backref[references]" }, notesOnly);
  add(
    "notes by presence of an edge",
    { by: "edge[references]", bucket: "presence" },
    notesOnly,
  );
  add(
    "notes by presence of a backref",
    { by: "backref[references]", bucket: "presence" },
    notesOnly,
  );

  for (const item of cases) {
    const saved = await client.createView({
      title: `Groups ${item.name}`,
      ...item.settings,
    });
    expect(saved.ok, `${item.name}: ${JSON.stringify(saved.error)}`).toBe(true);
    views.set(item.name, saved.data.item.id);
    trackView(ctx, saved.data.item.id);
  }

  const minted = await client.createKey({
    label: "notes-only",
    source: `${ctx.source}-notes-only`,
    type_permissions: { "core.note": "read", "system.view": "read" },
    edge_permissions: { references: "read" },
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  trackKey(ctx, minted.data.id);
  reader = new MarfaClient({
    baseUrl: context.apiUrl,
    apiKey: minted.data.key,
  });

  owner = new CliDevice({
    binary: requireBinary(),
    store: newStore("views-groups-owner"),
    url: context.apiUrl,
    key: context.apiKey,
  });
  value(
    await owner.hydrate([...ALL, "system.view"], "all", {
      edgeTypes: ["references", "comments-on"],
    }),
  );
  narrow = new CliDevice({
    binary: requireBinary(),
    store: newStore("views-groups-reader"),
    url: context.apiUrl,
    key: minted.data.key,
  });
  value(
    await narrow.hydrate(["core.note", "system.view"], "all", {
      edgeTypes: ["references"],
    }),
  );
});

afterAll(async () => {
  for (const device of [owner, narrow]) {
    if (device) rmSync(dirname(device.store), { recursive: true, force: true });
  }
  if (ctx) await cleanup(ctx);
});

it("answers a view's groups as a copy does, for the owner and for a key that reads less", async () => {
  const unequal: string[] = [];
  const reachedUnread = new Set<unknown>();
  for (const item of cases) {
    const id = views.get(item.name)!;
    const askers: [string, MarfaClient, CliDevice][] = [
      ["owner", client, owner],
    ];
    if (item.reader) askers.push(["reader", reader, narrow]);
    for (const [who, by, device] of askers) {
      for (const zone of item.zones) {
        const served = await by.listViewGroups(id, zone);
        expect(
          served.status,
          `${item.name}: ${JSON.stringify(served.error)}`,
        ).toBe(200);
        const remote = served.data.groups;
        // A pair of empty or single-group answers could agree by accident.
        if (!SINGLE.has(item.name)) {
          expect(remote.length, `${item.name} for the ${who}`).toBeGreaterThan(
            1,
          );
        }
        const local = (
          value(
            await device.attempt(["views", "groups", id, "--time-zone", zone]),
          ) as { data: Group[] }
        ).data;
        if (JSON.stringify(local) !== JSON.stringify(remote)) {
          unequal.push(
            `${item.name} for the ${who} in ${zone}: the server answered ${JSON.stringify(remote)} and the copy ${JSON.stringify(local)}`,
          );
        }
        if (who === "reader") {
          for (const group of remote) reachedUnread.add(group.key);
        }
      }
    }
  }
  expect(unequal).toEqual([]);
  // The copy that reads less holds edges to items it cannot read, and counts them.
  expect(unread.filter((id) => reachedUnread.has(id))).toEqual([
    unread[0],
    unread[1],
  ]);
});
