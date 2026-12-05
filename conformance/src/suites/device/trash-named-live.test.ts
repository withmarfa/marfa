import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { randomUUID } from "node:crypto";
import { Readable } from "node:stream";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome, QueuedWrite } from "../../device/protocol.js";
import {
  cleanup,
  createTestContext,
  trackEdge,
  trackEdgeType,
  trackItem,
  trackKey,
} from "../../utils/setup.js";
import { itemFingerprint } from "../../utils/fingerprint.js";
import { requireBinary } from "./harness.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let blocks: string;
const proxies: Server[] = [];

beforeAll(async () => {
  ({ client, ctx, apiUrl } = await createTestContext(
    "device",
    "trash-named-live",
  ));
  blocks = `mock.device-block.${ctx.runId}`;
  const registered = await client.registerEdgeType({
    id: blocks,
    label: "Device block",
    cardinality: "many-to-many",
    cascade_on_delete: "block",
  });
  expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
  trackEdgeType(ctx, blocks);
});

afterAll(async () => {
  for (const proxy of proxies) {
    proxy.closeAllConnections();
    proxy.close();
  }
  if (ctx) await cleanup(ctx);
});

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

interface Sent {
  door: string;
  body: string;
  authorization: string | undefined;
  replayed: string | null;
}

/** A way to the server that records every write and can lose one. `after` loses the answer of a write the server took, `before` the write itself. */
async function way() {
  const writes: Sent[] = [];
  const state: { losing: "after" | "before" | null } = { losing: null };
  const proxy = createServer((request, response) => {
    void (async () => {
      const chunks: Buffer[] = [];
      for await (const chunk of request) chunks.push(Buffer.from(chunk));
      const body = Buffer.concat(chunks);
      const headers = new Headers();
      for (const [name, held] of Object.entries(request.headers))
        if (
          held !== undefined &&
          ![
            "host",
            "connection",
            "content-length",
            "transfer-encoding",
          ].includes(name)
        )
          headers.set(name, Array.isArray(held) ? held.join(", ") : held);
      const writing = request.method !== "GET";
      const record = (replayed: string | null) => {
        if (writing)
          writes.push({
            door: `${request.method} ${(request.url ?? "").split("?")[0]}`,
            body: body.toString(),
            authorization: headers.get("authorization") ?? undefined,
            replayed,
          });
      };
      if (writing && state.losing === "before") {
        record(null);
        request.socket.destroy();
        return;
      }
      const upstream = await fetch(
        `${apiUrl.replace(/\/$/, "")}${request.url ?? ""}`,
        {
          method: request.method,
          headers,
          ...(body.length === 0 ? {} : { body }),
        },
      );
      record(upstream.headers.get("idempotency-replayed"));
      if (writing && state.losing === "after") {
        await upstream.arrayBuffer();
        request.socket.destroy();
        return;
      }
      const returned = Object.fromEntries(upstream.headers);
      delete returned["content-length"];
      delete returned["content-encoding"];
      response.writeHead(upstream.status, returned);
      if (!upstream.body) response.end();
      else {
        const stream = Readable.fromWeb(upstream.body as never);
        stream.on("error", () => response.destroy());
        response.on("close", () => stream.destroy());
        stream.pipe(response);
      }
    })().catch(() => response.destroy());
  });
  await new Promise<void>((resolve) => proxy.listen(0, "127.0.0.1", resolve));
  proxies.push(proxy);
  const { port } = proxy.address() as AddressInfo;
  return { url: `http://127.0.0.1:${String(port)}`, writes, state };
}

async function keyOf(label: string): Promise<string> {
  const source = `${ctx.source}-${label}-${randomUUID().slice(0, 8)}`;
  const minted = await client.createKey({
    label: source,
    source,
    type_permissions: { "core.note": "write" },
    edge_permissions: { "*": "write" },
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  trackKey(ctx, minted.data.id);
  return minted.data.key;
}

async function note(
  title: string,
): Promise<{ id: string; version: number; fingerprint: string | null }> {
  const made = await client.createItem({
    type: "core.note",
    source: ctx.source,
    tier: "library",
    properties: { title },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackItem(ctx, made.data.item.id);
  return {
    id: made.data.item.id,
    version: made.data.item.version,
    fingerprint: made.data.item.fingerprint,
  };
}

/** The fingerprint the server gives the item once its title is the one named. */
async function fingerprintTitled(id: string, title: string): Promise<string> {
  const read = await client.getItem(id);
  expect(read.ok, JSON.stringify(read.error)).toBe(true);
  const item = read.data.item;
  expect(itemFingerprint(item)).toBe(item.fingerprint);
  return itemFingerprint({
    ...item,
    properties: { ...item.properties, title },
  });
}

async function link(from: string, to: string, edgeType: string) {
  const made = await client.createEdge({
    from_id: from,
    to_id: to,
    edge_type: edgeType,
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackEdge(ctx, made.data.edge.id);
}

async function stateOf(id: string): Promise<string> {
  const read = await client.getItem(id, "any");
  expect(read.ok, JSON.stringify(read.error)).toBe(true);
  return read.data.item.state;
}

/** An item with a child and a part, all three in a device's copy. */
async function hung() {
  const held = await note("settings");
  const child = await note("child");
  const part = await note("part");
  await link(held.id, child.id, "parent-of");
  await link(part.id, held.id, "attached-to");
  const path = await way();
  const key = await keyOf("first");
  const store = newStore("trash-named");
  const device = new CliDevice({
    binary: requireBinary(),
    store,
    url: path.url,
    key,
  });
  value(await device.hydrate(["core.note"], "library"));
  return { held, child, part, path, key, store, device };
}

/** The items the device's copy shows in the bin, which `get` does not answer. */
async function binned(device: CliDevice): Promise<string[]> {
  const listed = value(await device.list({ state: "trashed" }));
  return listed.map((item) => item.id);
}

async function row(
  device: CliDevice,
  queued: QueuedWrite,
): Promise<QueuedWrite | undefined> {
  return value(await device.queue()).find((write) => write.id === queued.id);
}

const NAMED = "POST /items/trash-named";

describe("a delete a device queues for one item alone", () => {
  it("queues offline, sends only the named item and leaves its children and parts", async () => {
    const { held, child, part, path, key, store, device } = await hung();
    // A way nothing listens on, so the write is queued with no server.
    const offline = new CliDevice({
      binary: requireBinary(),
      store,
      url: "http://127.0.0.1:9",
      key,
    });
    const queued = value(await offline.trashNamedItem(held.id));
    expect(queued.kind).toBe("trash_named_item");
    expect(queued.base_version).toBe(held.version);
    // The copy shares a server with other files, so only these three items are judged.
    const ours = new Set([held.id, child.id, part.id]);
    expect((await binned(offline)).filter((id) => ours.has(id))).toEqual([
      held.id,
    ]);
    for (const kept of [child.id, part.id])
      expect(value(await offline.get(kept)).state).toBe("active");

    value(await device.drain());
    expect((await row(device, queued))?.verdict).toBe("accepted");
    expect(path.writes.map((sent) => sent.door)).toEqual([NAMED]);
    expect(JSON.parse(path.writes[0]!.body)).toEqual({
      items: [
        { id: held.id, version: held.version, fingerprint: held.fingerprint },
      ],
    });
    expect(await stateOf(held.id)).toBe("trashed");
    expect(await stateOf(child.id)).toBe("active");
    expect(await stateOf(part.id)).toBe("active");
    for (const kept of [child.id, part.id])
      expect(value(await device.get(kept)).state).toBe("active");
  });

  it("refuses a held trash of an item alone whose version moved, and keeps the item", async () => {
    const { held, path, device } = await hung();
    const queued = value(await device.trashNamedItem(held.id));
    const edited = await client.updateItem(held.id, {
      version: held.version,
      properties: { title: "edited elsewhere" },
    });
    expect(edited.ok, JSON.stringify(edited.error)).toBe(true);

    value(await device.drain());
    const answered = await row(device, queued);
    expect(answered?.verdict).not.toBe("accepted");
    expect(answered?.kind).toBe("trash_named_item");
    expect(await stateOf(held.id)).toBe("active");
    expect(path.writes.map((sent) => sent.door)).toEqual([NAMED]);
  });

  it("reports a block edge that refuses it, and keeps the item", async () => {
    const { held, child, path, device } = await hung();
    await link(held.id, child.id, blocks);
    value(await device.catchUp());
    const queued = value(await device.trashNamedItem(held.id));

    value(await device.drain());
    const answered = await row(device, queued);
    expect(answered?.verdict).toBe("refused");
    expect(answered?.reason).toBe("edge_constraint_violation");
    expect(value(await device.get(held.id)).state).toBe("active");
    expect(await stateOf(held.id)).toBe("active");
    expect(path.writes.map((sent) => sent.door)).toEqual([NAMED]);
  });

  it("moves a waiting one onto the version this device's earlier edit was answered with", async () => {
    const { held, child, path, device } = await hung();
    value(
      await device.update(held.id, {
        version: held.version,
        properties: { title: "edited here" },
      }),
    );
    const queued = value(await device.trashNamedItem(held.id));
    const edited = await fingerprintTitled(held.id, "edited here");

    value(await device.drain());
    expect((await row(device, queued))?.verdict).toBe("accepted");
    const named = path.writes.filter((sent) => sent.door === NAMED);
    expect(named.map((sent) => JSON.parse(sent.body) as unknown)).toEqual([
      {
        items: [
          { id: held.id, version: held.version + 1, fingerprint: edited },
        ],
      },
    ]);
    expect(await stateOf(held.id)).toBe("trashed");
    expect(await stateOf(child.id)).toBe("active");
  });

  it("sends again only as a named delete after a lost reply and under a replaced key", async () => {
    for (const [losing, replaced] of [
      ["after", false],
      ["before", false],
      ["before", true],
      ["after", true],
    ] as const) {
      const run = `${losing}, ${replaced ? "replaced key" : "same key"}`;
      const { held, child, part, path, key, store, device } = await hung();
      const queued = value(await device.trashNamedItem(held.id));
      path.state.losing = losing;
      value(await device.drain());
      expect(
        path.writes.map((sent) => sent.door),
        run,
      ).toEqual([NAMED]);
      path.state.losing = null;

      const then = replaced ? await keyOf("then") : key;
      const again = new CliDevice({
        binary: requireBinary(),
        store,
        url: path.url,
        key: then,
      });
      if (replaced) value(await again.hydrate(["core.note"], "library"));
      value(await again.drain());

      expect((await row(again, queued))?.verdict, run).toBe("accepted");
      // Under a replaced key a delete the server took is found in the bin and
      // not sent again.
      const sends = losing === "after" && replaced ? 1 : 2;
      expect(
        path.writes.map((sent) => sent.door),
        run,
      ).toEqual(Array.from({ length: sends }, () => NAMED));
      if (losing === "after" && !replaced)
        expect(path.writes[1]!.replayed, run).toBe("true");
      expect(path.writes.at(-1)!.body, run).toBe(path.writes[0]!.body);
      expect(await stateOf(held.id), run).toBe("trashed");
      expect(await stateOf(child.id), run).toBe("active");
      expect(await stateOf(part.id), run).toBe("active");
    }
  });
});
