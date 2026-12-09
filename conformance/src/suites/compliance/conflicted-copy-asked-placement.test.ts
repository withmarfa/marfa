import { v7 as uuidv7 } from "uuid";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { MarfaEdge } from "../../client/types.js";
import { fresh, mint } from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { writeSentinel, collectToSentinel } from "../../utils/sentinel.js";
import type { SseEvent } from "../../utils/sse.js";
import { withStreamAtCursor } from "../../utils/stream.js";

// `versions/copy-asked-placement*`. A server of its own: the write that fails
// part way sets a fault that reaches every writer on an instance.
let server: FreshServer;
let owner: MarfaClient;
let ownerKey: string;

beforeAll(async () => {
  server = await bootFreshServer("conflicted-copy-asked-placement");
  const minted = await mint(server, `owner-${fresh()}`, ["schema.write"], {
    "*": "write",
  });
  owner = minted.client;
  ownerKey = minted.key;
}, FRESH_SERVER_TIMEOUT_MS);

afterEach(async () => {
  await server.clearFault();
});

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

interface Answer {
  status: number;
  body: Record<string, any>;
}

interface Placement {
  folder: string;
  path: string;
  displacing?: { edge_id: string; version: number }[];
}

async function ask(
  original: string,
  placement: unknown,
  id = uuidv7(),
): Promise<Answer & { id: string }> {
  const answer = await owner.rawRequest<Record<string, any>>("/items", {
    method: "POST",
    body: {
      type: "core.note",
      id,
      conflicted_copy_of: original,
      properties: { title: "kept", body: "the person's text" },
      ...(placement === undefined ? {} : { placement }),
    },
  });
  return {
    id,
    status: answer.status,
    body: (answer.ok ? answer.data : answer.error) as Record<string, any>,
  };
}

async function note(title: string): Promise<string> {
  const made = await owner.createItem({
    type: "core.note",
    properties: { title, body: "the backup's text" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item.id;
}

async function folder(): Promise<string> {
  const made = await owner.createFolder({ title: `folder ${fresh()}` });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  return made.data.item.id;
}

async function place(
  item: string,
  into: string,
  path: string,
): Promise<MarfaEdge> {
  const made = await owner.createEdge({
    from_id: item,
    to_id: into,
    edge_type: "in-folder",
    properties: { path },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  return made.data.edge;
}

async function edge(id: string): Promise<MarfaEdge> {
  const got = await owner.getEdge(id);
  expect(got.ok, JSON.stringify(got.error)).toBe(true);
  return got.data.edge;
}

/** The path of each `in-folder` edge of `item`, by the folder it points to. */
async function placements(item: string): Promise<Record<string, string>> {
  const listed = await owner.listItemEdges(item, { edge_type: "in-folder" });
  expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
  const held = listed.data.data;
  return Object.fromEntries(
    held
      .filter((each) => each.from_id === item)
      .map((each) => [each.to_id, each.properties?.path as string]),
  );
}

const listing = (...edges: MarfaEdge[]) =>
  edges.map((each) => ({ edge_id: each.id, version: each.version }));

describe("a conflicted copy a client asks to place", () => {
  it("places the copy at the path asked in place of a copy of the original's placement in that folder, and copies its placement in another folder", async () => {
    const original = await note("Lost");
    const [asked, other] = [await folder(), await folder()];
    await place(original, asked, "Lost.md");
    await place(original, other, "Elsewhere/Lost.md");

    // The witness: a copy asked for with no placement takes the original's.
    const plain = await ask(original, undefined);
    expect(plain.status, JSON.stringify(plain.body)).toBe(201);
    expect(await placements(plain.id)).toEqual({
      [asked]: "Lost.md",
      [other]: "Elsewhere/Lost.md",
    });

    const placed = await ask(original, { folder: asked, path: "Mine.md" });
    expect(placed.status, JSON.stringify(placed.body)).toBe(201);
    expect(placed.body.displaced).toEqual([]);
    expect(await placements(placed.id)).toEqual({
      [asked]: "Mine.md",
      [other]: "Elsewhere/Lost.md",
    });
    expect(await placements(original)).toEqual({
      [asked]: "Lost.md",
      [other]: "Elsewhere/Lost.md",
    });
  });

  it("moves each placement listed at the path to the first free numbered path in the same write, and places the copy at the path", async ({
    signal,
  }) => {
    const into = await folder();
    const original = await note("Lost");
    await place(original, into, "Lost.md");
    const restored = await note("Other");
    const held = await place(restored, into, "Notes/Other.md");
    await place(await note("Other two"), into, "Notes/Other (2).md");

    const { answer, events } = await withStreamAtCursor(
      server.apiUrl,
      ownerKey,
      { signal },
      async (stream) => {
        const answer = await ask(original, {
          folder: into,
          path: "Notes/Other.md",
          displacing: listing(held),
        });
        const sentinel = await writeSentinel(server.apiUrl, ownerKey);
        const { events } = await collectToSentinel(stream, sentinel, signal);
        return { answer, events };
      },
    );
    expect(answer.status, JSON.stringify(answer.body)).toBe(201);
    const moved = await edge(held.id);
    expect(moved.properties?.path).toBe("Notes/Other (3).md");
    expect(moved.version).toBe(held.version + 1);
    expect(answer.body.displaced).toEqual([moved]);
    expect(await placements(answer.id)).toEqual({ [into]: "Notes/Other.md" });
    expect(await placements(original)).toEqual({ [into]: "Lost.md" });

    const at = (match: (event: SseEvent) => boolean) => events.findIndex(match);
    const movedAt = at(
      (event) =>
        event.event === "edge.updated" &&
        (event.data as { edge?: { id?: string } }).edge?.id === held.id,
    );
    const createdAt = at(
      (event) =>
        event.event === "item.created" &&
        (event.data as { item?: { id?: string } }).item?.id === answer.id,
    );
    expect(movedAt, "the stream carried no move of the placement").not.toBe(-1);
    expect(createdAt, "the stream carried no copy").not.toBe(-1);
    expect(movedAt).toBeLessThan(createdAt);
  });

  it("takes a placement whose path differs only in case or Unicode form as at the path", async () => {
    const into = await folder();
    const original = await note("Lost");
    const composed = await place(await note("Café"), into, "Café.md");
    const listed = await ask(original, {
      folder: into,
      path: "CAFÉ.md",
      displacing: listing(composed),
    });
    expect(listed.status, JSON.stringify(listed.body)).toBe(201);
    expect((await edge(composed.id)).properties?.path).toBe("Café (2).md");
    expect(await placements(listed.id)).toEqual({ [into]: "CAFÉ.md" });

    const unlisted = await place(await note("Plan"), into, "plan.md");
    const kept = await ask(original, { folder: into, path: "Plan.md" });
    expect(kept.status, JSON.stringify(kept.body)).toBe(201);
    expect(await placements(kept.id)).toEqual({ [into]: "Plan (2).md" });
    expect(await edge(unlisted.id)).toEqual(unlisted);
  });

  it("places the copy at the first free numbered path and moves nothing where a placement at the path is not listed, or is listed at another version", async () => {
    const into = await folder();
    const original = await note("Lost");
    const own = await place(original, into, "Lost.md");
    // The original's own placement at the path is a claim the copy does not displace.
    const besideOwn = await ask(original, { folder: into, path: "Lost.md" });
    expect(besideOwn.status, JSON.stringify(besideOwn.body)).toBe(201);
    expect(await placements(besideOwn.id)).toEqual({ [into]: "Lost (2).md" });
    expect(await edge(own.id)).toEqual(own);

    const other = await place(await note("Other"), into, "Other.md");
    const moved = await owner.updateEdge(other.id, {
      properties: { path: "Other.md", form: {} },
      version: other.version,
    });
    expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
    const now = await edge(other.id);
    const stale = await ask(original, {
      folder: into,
      path: "Other.md",
      displacing: listing(other),
    });
    expect(stale.status, JSON.stringify(stale.body)).toBe(201);
    expect(await placements(stale.id)).toEqual({ [into]: "Other (2).md" });
    expect(await edge(other.id)).toEqual(now);
    expect(stale.body.displaced).toEqual([now]);

    const second = await place(await note("Second"), into, "Shared.md");
    const third = await place(await note("Third"), into, "shared.md");
    const partly = await ask(original, {
      folder: into,
      path: "Shared.md",
      displacing: listing(second),
    });
    expect(partly.status, JSON.stringify(partly.body)).toBe(201);
    expect(await placements(partly.id)).toEqual({ [into]: "Shared (2).md" });
    expect(await edge(second.id)).toEqual(second);
    expect(await edge(third.id)).toEqual(third);

    // The witness: the same request listing both at their versions moves them.
    const whole = await ask(original, {
      folder: into,
      path: "Shared.md",
      displacing: listing(second, third),
    });
    expect(whole.status, JSON.stringify(whole.body)).toBe(201);
    expect(await placements(whole.id)).toEqual({ [into]: "Shared.md" });
    expect((await edge(second.id)).properties?.path).not.toBe("Shared.md");
  });

  it("refuses a malformed placement 400 naming the field, and one sent without conflicted_copy_of, and writes nothing", async () => {
    const into = await folder();
    const original = await note("Lost");
    const cases: [unknown, string, string?][] = [
      ["Mine.md", "placement"],
      [{ path: "Mine.md" }, "placement.folder"],
      [
        { folder: "not an id", path: "Mine.md" },
        "placement.folder",
        "invalid_id",
      ],
      [{ folder: into }, "placement.path"],
      [{ folder: into, path: "../Mine.md" }, "placement.path"],
      [{ folder: into, path: "" }, "placement.path"],
      [{ folder: into, path: "x".repeat(1025) }, "placement.path"],
      [{ folder: into, path: "Mine.md", edges: [] }, "placement.edges"],
      [
        { folder: into, path: "Mine.md", displacing: {} },
        "placement.displacing",
      ],
      [
        {
          folder: into,
          path: "Mine.md",
          displacing: Array.from({ length: 101 }, () => ({
            edge_id: uuidv7(),
            version: 1,
          })),
        },
        "placement.displacing",
      ],
      [
        { folder: into, path: "Mine.md", displacing: [{ edge_id: uuidv7() }] },
        "placement.displacing[0]",
      ],
      [
        {
          folder: into,
          path: "Mine.md",
          displacing: [{ edge_id: "not an id", version: 1 }],
        },
        "placement.displacing[0].edge_id",
        "invalid_id",
      ],
      [
        {
          folder: into,
          path: "Mine.md",
          displacing: [{ edge_id: uuidv7(), version: 0 }],
        },
        "placement.displacing[0]",
      ],
      [
        {
          folder: into,
          path: "Mine.md",
          displacing: [{ edge_id: uuidv7(), version: 1, path: "x" }],
        },
        "placement.displacing[0]",
      ],
    ];
    for (const [placement, field, code = "validation_error"] of cases) {
      const refused = await ask(original, placement);
      expect(refused.status, JSON.stringify(placement)).toBe(400);
      expect(refused.body.error.code, JSON.stringify(placement)).toBe(code);
      expect(refused.body.error.details?.field, JSON.stringify(placement)).toBe(
        field,
      );
      expect((await owner.getItem(refused.id, "any")).status).toBe(404);
    }
    // The witness: the same request with a well-formed placement writes the copy.
    const written = await ask(original, {
      folder: into,
      path: "Mine.md",
      displacing: [],
    });
    expect(written.status, JSON.stringify(written.body)).toBe(201);

    const id = uuidv7();
    const alone = await owner.rawRequest<Record<string, any>>("/items", {
      method: "POST",
      body: {
        type: "core.note",
        id,
        properties: { title: "alone" },
        placement: { folder: into, path: "Alone.md" },
      },
    });
    expect(alone.status).toBe(400);
    const aloneError = (alone.error as Record<string, any>).error;
    expect(aloneError.code).toBe("validation_error");
    expect(aloneError.details?.field).toBe("placement");
    expect((await owner.getItem(id, "any")).status).toBe(404);
  });

  it("answers a repeat with the copy and the listed placements as they stand, and moves nothing again", async () => {
    const into = await folder();
    const original = await note("Lost");
    const held = await place(await note("Other"), into, "Other.md");
    const placement: Placement = {
      folder: into,
      path: "Other.md",
      displacing: listing(held),
    };
    const first = await ask(original, placement);
    expect(first.status, JSON.stringify(first.body)).toBe(201);
    const moved = await edge(held.id);
    expect(moved.properties?.path).toBe("Other (2).md");

    const renamed = await owner.updateEdge(held.id, {
      properties: { path: "Renamed.md" },
      version: moved.version,
    });
    expect(renamed.ok, JSON.stringify(renamed.error)).toBe(true);
    const now = await edge(held.id);

    const again = await ask(original, placement, first.id);
    expect(again.status, JSON.stringify(again.body)).toBe(200);
    expect(again.body.acknowledged).toBe(true);
    expect(again.body.displaced).toEqual([now]);
    expect(await edge(held.id)).toEqual(now);
    expect(await placements(first.id)).toEqual({ [into]: "Other.md" });
  });

  it("refuses a placement in a folder no item holds as POST /edges refuses it, and writes nothing", async () => {
    const into = await folder();
    const original = await note("Lost");
    const held = await place(await note("Other"), into, "Other.md");
    const missing = uuidv7();
    const direct = await owner.createEdge({
      from_id: original,
      to_id: missing,
      edge_type: "in-folder",
      properties: { path: "Mine.md" },
    });
    expect(direct.ok).toBe(false);

    const refused = await ask(original, {
      folder: missing,
      path: "Mine.md",
      displacing: listing(held),
    });
    expect(refused.status).toBe(direct.status);
    expect(refused.body.error.code).toBe(
      (direct.error as unknown as { error: { code: string } }).error.code,
    );
    expect((await owner.getItem(refused.id, "any")).status).toBe(404);
    expect(await edge(held.id)).toEqual(held);
  });

  it("writes none of the copy or the moves of the placements it displaces when the write fails, and all of them when the same request does not", async () => {
    const into = await folder();
    const original = await note("Lost");
    const held = await place(await note("Other"), into, "Other.md");
    const placement: Placement = {
      folder: into,
      path: "Other.md",
      displacing: listing(held),
    };
    const id = uuidv7();
    await server.setFault("fail:commit=item.create");
    const failed = await ask(original, placement, id);
    expect(failed.status).toBeGreaterThanOrEqual(500);
    await server.clearFault();
    expect((await owner.getItem(id, "any")).status).toBe(404);
    expect(await edge(held.id)).toEqual(held);

    const written = await ask(original, placement, id);
    expect(written.status, JSON.stringify(written.body)).toBe(201);
    expect((await edge(held.id)).properties?.path).toBe("Other (2).md");
    expect(await placements(id)).toEqual({ [into]: "Other.md" });
  });
});
