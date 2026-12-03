import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext, MarfaItem } from "../../client/types.js";
import { createTestContext, trackItem, cleanup } from "../../utils/setup.js";
import { createNote } from "../../generators/items.js";

// Every case asserts on which ids come back, not a count: a door that lost its state predicate and one that matched nothing both give a plausible number.

let client: MarfaClient;
let ctx: TestContext;

let active: MarfaItem;
let archived: MarfaItem;
let trashed: MarfaItem;

let mine: Set<string>;

beforeAll(async () => {
  ({ ctx, client } = await createTestContext("compliance", "state-default"));

  const seed = async (label: string): Promise<MarfaItem> => {
    const res = await client.createItem(
      createNote({
        source: ctx.source,
        source_id: `state-default-${label}`,
        properties: {
          title: `state-default ${label}`,
          body: `zqstatedefault ${label}`,
        },
      }),
    );
    expect(
      res.ok,
      "the fixture cannot seed an item, so nothing below means anything",
    ).toBe(true);
    trackItem(ctx, res.data.item.id);
    return res.data.item;
  };

  active = await seed("active");
  archived = await seed("archived");
  trashed = await seed("trashed");

  const toArchived = await client.transitionItem(archived.id, "archived");
  expect(
    toArchived.ok && toArchived.data.item.state === "archived",
    "the fixture cannot put an item in the archive, so every case below is about two items rather than three",
  ).toBe(true);

  const toTrashed = await client.deleteItem(trashed.id);
  expect(
    toTrashed.ok,
    "the fixture cannot put an item in the bin, so nothing below distinguishes the bin from the archive",
  ).toBe(true);

  mine = new Set([active.id, archived.id, trashed.id]);
});

afterAll(async () => {
  await cleanup(ctx);
});

async function listed(
  filters: Parameters<MarfaClient["listItems"]>[0] = {},
): Promise<string[]> {
  const res = await client.listItems({
    source: ctx.source,
    limit: 100,
    ...filters,
  });
  expect(
    res.ok,
    `the listing door refused this read, so the case that called it is about a refusal rather than a selection: ${JSON.stringify(res)}`,
  ).toBe(true);
  return res.data.data.map((item) => item.id).filter((id) => mine.has(id));
}

async function searched(filters: { state?: string } = {}): Promise<string[]> {
  const res = await client.search("zqstatedefault", { limit: 100, ...filters });
  expect(
    res.ok,
    `the search door refused this read, so the case that called it is about a refusal rather than a selection: ${JSON.stringify(res)}`,
  ).toBe(true);
  return res.data.data.map((hit) => hit.item.id).filter((id) => mine.has(id));
}

async function exported(filters: { state?: string } = {}): Promise<string[]> {
  const res = await client.exportItems({ source: ctx.source, ...filters });
  expect(
    res.ok,
    `the export door refused this read, so the case that called it is about a refusal rather than a selection: ${JSON.stringify(res)}`,
  ).toBe(true);
  return res.data
    .split("\n")
    .filter((line) => line.trim() !== "")
    .map((line) => JSON.parse(line) as { item?: MarfaItem })
    .flatMap((parsed) =>
      parsed.item && mine.has(parsed.item.id) ? [parsed.item.id] : [],
    );
}

describe("the state a door answers when none is named", () => {
  it("a listing that names no state answers the active state", async () => {
    const ids = await listed();
    expect(
      ids,
      "a listing naming no state stopped answering live items, so an unnarrowed read reports an empty instance",
    ).toContain(active.id);
    expect(
      ids,
      "a listing naming no state answers archived items, so a reader is handed items they deliberately put away",
    ).not.toContain(archived.id);
    expect(
      ids,
      "a listing naming no state answers the bin, so a deleted item still reads as present",
    ).not.toContain(trashed.id);
  });

  it("a named state and the sentinel still reach every item", async () => {
    expect(
      await listed({ state: "archived" }),
      "naming a state no longer reaches it, so the items the default hides are unreachable",
    ).toEqual([archived.id]);
    expect(
      await listed({ state: "trashed" }),
      "naming the bin no longer reaches it, so a deleted item cannot be found in order to be restored",
    ).toEqual([trashed.id]);
    // By identity, not length: a sentinel read as a plain state value matches nothing and fails a length assertion for a reason nobody can see.
    expect(
      (await listed({ state: "any" })).slice().sort(),
      "the sentinel stopped widening, so nothing reads across states in one pass",
    ).toEqual([active.id, archived.id, trashed.id].sort());
  });

  it("a search that names no state answers the active state", async () => {
    const ids = await searched();
    expect(
      ids,
      "a search naming no state stopped matching live items, so the index answers nothing",
    ).toContain(active.id);
    expect(
      ids,
      "a search answers an item a listing hides, which is two answers to one question",
    ).not.toContain(archived.id);
    expect(
      ids,
      "a search answers the bin, so a deleted item is still findable and reads as present",
    ).not.toContain(trashed.id);
    expect(
      await searched({ state: "archived" }),
      "naming a state no longer reaches it on the search door, so its items are unreachable by any read",
    ).toEqual([archived.id]);
  });

  it("a read by id answers an archived item and refuses one in the bin", async () => {
    const filed = await client.getItem(archived.id);
    expect(
      filed.ok,
      "an archived item is not readable by id, so putting an item in the archive makes it unreachable rather than quiet",
    ).toBe(true);

    const live = await client.getItem(active.id);
    expect(
      live.ok,
      "an ordinary read by id was refused, so the refusal below is about a broken door rather than the bin",
    ).toBe(true);

    const binned = await client.getItem(trashed.id);
    expect(
      binned.ok,
      "an item in the bin is readable by id, so a delete hides an item from listings and leaves it addressable",
    ).toBe(false);
  });

  it("a read by id that names states answers an item in one of them, the bin included, and refuses the rest", async () => {
    for (const state of ["trashed", "any", "active,trashed"]) {
      const binned = await client.getItem(trashed.id, state);
      expect(binned.status, state).toBe(200);
      expect(binned.data.item.id, state).toBe(trashed.id);
      expect(binned.data.item.state, state).toBe("trashed");
    }
    const filed = await client.getItem(archived.id, "archived");
    expect(filed.status).toBe(200);
    expect(filed.data.item.state).toBe("archived");

    for (const [id, state] of [
      [archived.id, "active"],
      [active.id, "archived"],
      [trashed.id, "active,archived"],
      [active.id, "trashed"],
    ] as const) {
      const refused = await client.getItem(id, state);
      expect(refused.status, `${id} ${state}`).toBe(404);
      expect(refused.error?.error.code).toBe("item_not_found");
    }
  });

  it("a search reads across states under the sentinel, except the bin", async () => {
    const ids = await searched({ state: "any" });
    expect(
      ids,
      "the sentinel stopped widening on the search door, so nothing reads across states through the index",
    ).toContain(archived.id);
    expect(
      ids,
      "the sentinel narrowed rather than widened, so it answers less than naming no state at all",
    ).toContain(active.id);
    // The index, not the query, is what the sentinel cannot reach here: a trashed item is removed from the index on the write that trashes it.
    expect(
      ids,
      "an item in the bin is matched by a search, so a deleted item is findable by text and the index holds items the listing grammar cannot explain",
    ).not.toContain(trashed.id);
    expect(
      await searched({ state: "trashed" }),
      "naming the bin on the search door matches an item, so the index and the listing disagree about what a delete removes",
    ).toEqual([]);
  });

  it("a search does not reach an item born in the bin either", async () => {
    // An item created with its state named never passes through the delete door that takes an item out of the index, so the sentinel could answer it.
    const born = await client.createItem(
      createNote({
        source: ctx.source,
        source_id: "state-default-born-binned",
        properties: {
          title: "state-default born binned",
          body: "zqstatedefault born",
        },
        state: "trashed",
      }),
    );
    expect(
      born.ok && born.data.item.state === "trashed",
      "the fixture cannot create an item already in the bin, so this case says nothing about the door it exists for",
    ).toBe(true);
    if (!born.ok) return;
    trackItem(ctx, born.data.item.id);
    // Every read narrows to `mine`, so an item absent from it cannot appear whatever the server does: the assertion below alone would hold against a server that indexed the bin.
    mine.add(born.data.item.id);

    const widened = await searched({ state: "any" });
    // The control: the same read reaches an ordinary item, so the absence
    // below is the bin rather than a search that matches nothing.
    expect(
      widened,
      "the sentinel matches nothing at all on this text, so the absence below would hold against a broken search",
    ).toContain(active.id);
    expect(
      widened,
      "an item created straight into the bin is matched by a search, so whether a deleted item is findable depends on which door put it there",
    ).not.toContain(born.data.item.id);
  });

  it("refuses a state that is not a state, on every door that reads items", async () => {
    // Driven per door: a door that validated the value itself before the shared rule would answer the same code for a different reason.
    for (const [door, res] of [
      ["listing", await client.listItems({ state: "nonsense" })],
      ["search", await client.search("zqstatedefault", { state: "nonsense" })],
      ["export", await client.exportItems({ state: "nonsense" })],
      ["read by id", await client.getItem(active.id, "nonsense")],
      [
        "read by id, any beside a state",
        await client.getItem(active.id, "any,active"),
      ],
      ["read by id, empty", await client.getItem(active.id, "")],
    ] as const) {
      expect(
        res.ok,
        `the ${door} door answered a state that is not a state, so a typo in a filter is served as a successful selection`,
      ).toBe(false);
      expect(
        res.error?.error.code,
        `the ${door} door refused an off-enum state with the wrong code, so one door's refusal cannot be handled like another's`,
      ).toBe("validation_error");
    }
  });

  it("an export that names no state carries archived items", async () => {
    const ids = await exported();
    expect(
      ids,
      "an export naming no state stopped carrying live items, so a backup is empty",
    ).toContain(active.id);
    expect(
      ids,
      "an export took the listing default, so a backup and the restore that reads it lose every archived item",
    ).toContain(archived.id);
    expect(
      ids,
      "an export carries the bin by default, so a restore resurrects deleted items",
    ).not.toContain(trashed.id);
  });
});
