import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { ApiKeyRequest, BulkActionJob } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { collectToSentinel, writeSentinel } from "../../utils/sentinel.js";
import {
  connectorKey,
  installed,
  onTickets,
} from "../../utils/connector-plugin.js";
import type { OpenEventStreamOptions, SseEvent } from "../../utils/sse.js";
import { collectUntil, withStream } from "../../utils/stream.js";
import { announces } from "../../utils/stream-tap.js";

const COPY: OpenEventStreamOptions = {
  query: [
    ["edges", "all"],
    ["copy", "true"],
  ],
};
const DEAL = "acme.deal";
const CONTRACT = "acme.contract";

let server: FreshServer;
let client: MarfaClient;
let owner: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("reach-retype");
  client = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
  owner = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
  for (const id of [DEAL, CONTRACT]) {
    const made = await client.registerType({
      id,
      fields: { name: { type: "string" } },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
  }
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

interface Reader {
  id: string;
  key: string;
}

async function reader(
  types: string[],
  body: Partial<ApiKeyRequest> = {},
): Promise<Reader> {
  const minted = await owner.createKey({
    label: `reads ${types.join()}`,
    source: `reader-${randomUUID()}`,
    permissions: [],
    type_permissions: reads(types),
    ...body,
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  return { id: minted.data.id, key: minted.data.key };
}

function reads(types: string[]): Record<string, "read"> {
  return Object.fromEntries(types.map((type) => [type, "read"]));
}

function live(events: SseEvent[]): boolean {
  return events.some((event) => event.event === "stream_live");
}

async function reachOf({ key }: Reader, signal: AbortSignal): Promise<string> {
  return withStream(server.apiUrl, key, COPY, async (stream) => {
    const opened = await collectUntil(stream, live, "stream_live", signal);
    const marker = opened.events.find((event) => event.event === "stream_live");
    return (marker!.data as { reach: string }).reach;
  });
}

/** Whether the reader's reach is refused once `work` is done. */
async function refused(
  reader: Reader,
  signal: AbortSignal,
  work: () => Promise<void>,
): Promise<boolean> {
  const reach = await reachOf(reader, signal);
  const read = () =>
    fetch(`${server.apiUrl}/items?include=metadata`, {
      headers: {
        Authorization: `Bearer ${reader.key}`,
        "X-Marfa-Reach": reach,
      },
    });
  expect((await read()).status).toBe(200);
  await work();
  const answer = await read();
  const body = (await answer.json()) as { error?: { code: string } };
  if (answer.status === 409) expect(body.error?.code).toBe("reach_changed");
  else expect(answer.status, JSON.stringify(body)).toBe(200);
  return answer.status === 409;
}

async function deal(): Promise<{ id: string; version: number }> {
  const made = await client.createItem({
    type: DEAL,
    properties: { name: "a deal" },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  return made.data.item;
}

/** A plugin's connector key, with its first kind mapped onto the owner's own type. */
async function mapped() {
  const plugin = await installed(owner, (bundle) => {
    bundle.connector.kinds[0].direction = "both";
  });
  let version = 0;
  const map = async (kind: Record<string, unknown> = {}) => {
    const saved = await owner.saveConnectorMapping(
      plugin.name,
      onTickets(plugin, version, kind),
    );
    expect(saved.status, JSON.stringify(saved.error)).toBe(200);
    version += 1;
  };
  await map();
  return { plugin, map, key: await connectorKey(server, plugin) };
}

async function ticket(by: MarfaClient, type: string) {
  const made = await by.createItem({
    type,
    properties: { title: "a ticket", reporter: "someone" },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  return made.data.item;
}

async function patched(): Promise<void> {
  const { id, version } = await deal();
  const moved = await client.updateItem(id, {
    version,
    type: CONTRACT,
    retype: true,
  });
  expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
}

/** Every way an item changes type. */
const DOORS: Array<[string, (signal: AbortSignal) => Promise<void>]> = [
  ["PATCH", patched],
  [
    "a bulk write",
    async () => {
      const { id } = await deal();
      const moved = await client.bulkItems({
        retype: true,
        items: [{ id, type: CONTRACT, properties: {} }],
      });
      expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
      expect(moved.data.counts.updated).toBe(1);
    },
  ],
  [
    "a type move",
    async (signal) => {
      const { id } = await deal();
      const asked = await client.moveType(DEAL, { to: CONTRACT });
      expect(asked.status, JSON.stringify(asked.error)).toBe(202);
      const job = await client.pollBulkActionToTerminal(
        (asked.data as BulkActionJob).id,
        signal,
      );
      expect(job.status, job.error).toBe("completed");
      expect((await client.getItem(id)).data.item.type).toBe(CONTRACT);
    },
  ],
];

describe("a move of an item to another type", () => {
  it("changes the reach of a key that reads only the type an item leaves, and of one that reads only the type it enters", async ({
    signal,
  }) => {
    for (const types of [[DEAL], [CONTRACT]]) {
      const key = await reader(types);
      for (const [door, move] of DOORS)
        expect(
          await refused(key, signal, () => move(signal)),
          `${door}, for a key that reads ${types.join()}`,
        ).toBe(true);
    }
  });

  it("keeps the reach of a key that reads both types and of one that reads neither, by PATCH, by a bulk write and by a type move", async ({
    signal,
  }) => {
    // The witness is the test above: the same moves, by the same doors.
    for (const types of [[DEAL, CONTRACT], ["core.note"]]) {
      const key = await reader(types);
      for (const [door, move] of DOORS)
        expect(
          await refused(key, signal, () => move(signal)),
          `${door}, for a key that reads ${types.join()}`,
        ).toBe(false);
    }
  });

  it("changes the reach of a key under a source filter when an item moves between two types it reads", async ({
    signal,
  }) => {
    // The test above is the witness: the same key without the filter keeps its reach.
    const key = await reader([DEAL, CONTRACT], {
      enforcement_override: {
        source_filter: { types: [DEAL], sources: ["elsewhere"] },
      },
    });
    for (const [door, move] of DOORS)
      expect(await refused(key, signal, () => move(signal)), door).toBe(true);
  });

  it("changes the reach of a plugin's connector key at every move, its own item's out of the type its mapping reads included", async ({
    signal,
  }) => {
    const { plugin, key } = await mapped();
    const own = await ticket(key.client, plugin.ticket);
    expect(
      await refused(
        key,
        signal,
        async () => void (await ticket(key.client, plugin.ticket)),
      ),
      "a write that moves nothing",
    ).toBe(false);
    expect(
      await refused(key, signal, async () => {
        const moved = await client.updateItem(own.id, {
          version: own.version,
          type: "core.task",
          retype: true,
        });
        expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
        expect((await key.client.getItem(own.id)).status).toBe(404);
      }),
      "its own item leaves the type",
    ).toBe(true);
    for (const [door, move] of DOORS)
      expect(await refused(key, signal, () => move(signal)), door).toBe(true);
  });

  it("changes the reach of a plugin's connector key when what its mapping reads changes, and keeps it at a save that changes only a tier", async ({
    signal,
  }) => {
    const { plugin, key, map } = await mapped();
    const theirs = await ticket(client, plugin.ticket);
    const reads = async () => (await key.client.getItem(theirs.id)).ok;

    expect(await refused(key, signal, () => map({ tier: "library" }))).toBe(
      false,
    );
    const shared = { tier: "library", owner_items: true };
    expect(await refused(key, signal, () => map(shared)), "shared").toBe(true);
    expect(await reads()).toBe(true);
    const other = await mapped();
    expect(
      await refused(key, signal, async () => {
        const claimed = await owner.updateKey(other.key.id, {
          sources: [theirs.source!],
        });
        expect(claimed.ok, JSON.stringify(claimed.error)).toBe(true);
      }),
      "another connector claims the source",
    ).toBe(true);
    expect(await reads()).toBe(false);
    expect(
      await refused(key, signal, () => map({ enabled: false })),
      "the kind is turned off",
    ).toBe(true);
  });

  it("changes the reach of a key narrowed before a move and widened again after it", async ({
    signal,
  }) => {
    const key = await reader([DEAL]);
    const given = async (types: string[]) => {
      const set = await owner.updateKey(key.id, {
        type_permissions: reads(types),
      });
      expect(set.ok, JSON.stringify(set.error)).toBe(true);
    };
    const around = (types: string[], move: () => Promise<void>) =>
      refused(key, signal, async () => {
        await given(types);
        await move();
        await given([DEAL]);
      });
    for (const elsewhere of [["core.note"], [DEAL, CONTRACT]]) {
      expect(
        await around(elsewhere, async () => void (await deal())),
        "a write that moves nothing",
      ).toBe(false);
      expect(await around(elsewhere, patched)).toBe(true);
    }
  });

  it("sends a key that reads both types the move on its open copy stream", async ({
    signal,
  }) => {
    const { id, version } = await deal();
    const move = async () => {
      const moved = await client.updateItem(id, {
        version,
        type: CONTRACT,
        retype: true,
      });
      expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
    };
    const [both, one] = [
      await reader([DEAL, CONTRACT, "core.note"]),
      await reader([DEAL, "core.note"]),
    ];
    await withStream(server.apiUrl, both.key, COPY, (reading) =>
      withStream(server.apiUrl, one.key, COPY, async (losing) => {
        for (const stream of [reading, losing])
          await collectUntil(stream, live, "stream_live", signal);
        await move();
        const sentinel = await writeSentinel(server.apiUrl, server.workingKey);
        const { events } = await collectToSentinel(reading, sentinel, signal);
        expect(
          events.filter(announces(id)).map((event) => ({
            event: event.event,
            ...(event.data as { item: { type: string }; listed: boolean }),
          })),
        ).toMatchObject([
          { event: "item.updated", item: { type: CONTRACT }, listed: true },
        ]);
        expect(events.map((event) => event.event)).not.toContain(
          "reach_changed",
        );
        const ended = await collectUntil(
          losing,
          (seen) => seen.some((event) => event.event === "reach_changed"),
          "reach_changed",
          signal,
        );
        expect(ended.events).toHaveLength(1);
      }),
    );
  });
});

/** An edge from an item of the type, and its move to another from item. */
async function drawn(type: string) {
  const item = async (of: string) => {
    const made = await client.createItem({
      type: of,
      properties: { name: "an end" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    return made.data.item.id;
  };
  const made = await client.createEdge({
    from_id: await item(type),
    to_id: await item(DEAL),
    edge_type: "supersedes",
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const { id } = made.data.edge;
  let { version } = made.data.edge;
  const move = async (end: "from_id" | "to_id", of: string) => {
    const moved = await client.updateEdge(id, {
      version,
      [end]: await item(of),
    });
    expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
    version = moved.data.edge.version;
  };
  return { id, move };
}

describe("a move of an edge to another from item", () => {
  const edges = { edge_permissions: { "*": "read" } } as const;

  it("changes the reach of a key that reads the type of only one of the two from items, as the key loses the edge or gains it", async ({
    signal,
  }) => {
    for (const [reads, before, after] of [
      [DEAL, 200, 404],
      [CONTRACT, 404, 200],
    ] as const) {
      const key = await reader([reads], edges);
      const by = new MarfaClient({ baseUrl: server.apiUrl, apiKey: key.key });
      const { id, move } = await drawn(DEAL);
      expect((await by.getEdge(id)).status).toBe(before);
      expect(
        await refused(key, signal, () => move("from_id", CONTRACT)),
        `for a key that reads ${reads}`,
      ).toBe(true);
      expect((await by.getEdge(id)).status).toBe(after);
    }
  });

  it("keeps the reach of a key that reads both from items and of one that reads neither, between two types and within one", async ({
    signal,
  }) => {
    // The witness is the test above.
    for (const types of [[DEAL, CONTRACT], ["core.note"]]) {
      const key = await reader(types, edges);
      const { move } = await drawn(DEAL);
      for (const to of [DEAL, CONTRACT])
        expect(
          await refused(key, signal, () => move("from_id", to)),
          `to a ${to}, for a key that reads ${types.join()}`,
        ).toBe(false);
    }
  });

  it("changes the reach of a key under a source filter and of a plugin's connector key, though both from items have one type", async ({
    signal,
  }) => {
    const filtered = await reader([DEAL], {
      ...edges,
      enforcement_override: {
        source_filter: { types: [CONTRACT], sources: ["elsewhere"] },
      },
    });
    const { key: connector } = await mapped();
    const { move } = await drawn(DEAL);
    for (const [key, whose] of [
      [filtered, "under a source filter"],
      [connector, "a connector's"],
    ] as const) {
      expect(
        await refused(key, signal, () => move("to_id", DEAL)),
        `${whose}, a move of the to item`,
      ).toBe(false);
      expect(
        await refused(key, signal, () => move("from_id", DEAL)),
        whose,
      ).toBe(true);
    }
  });

  it("sends a key that reads both from items the move on its open copy stream", async ({
    signal,
  }) => {
    const { id, move } = await drawn(DEAL);
    const both = await reader([DEAL, CONTRACT, "core.note"], edges);
    await withStream(server.apiUrl, both.key, COPY, async (stream) => {
      await collectUntil(stream, live, "stream_live", signal);
      await move("from_id", CONTRACT);
      const sentinel = await writeSentinel(server.apiUrl, server.workingKey);
      const { events } = await collectToSentinel(stream, sentinel, signal);
      expect(
        events
          .filter(({ event }) => event.startsWith("edge."))
          .map(({ event, data }) => ({ event, ...(data as object) })),
      ).toMatchObject([
        { event: "edge.updated", edge: { id }, from_type: CONTRACT },
      ]);
      expect(events.map(({ event }) => event)).not.toContain("reach_changed");
    });
  });
});
