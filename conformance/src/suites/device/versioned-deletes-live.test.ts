import { afterAll, beforeAll, expect, it } from "vitest";
import { createServer } from "node:http";
import { Readable } from "node:stream";
import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import { createTestContext, cleanup, trackItem } from "../../utils/setup.js";
import { requireBinary } from "./harness.js";
let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
beforeAll(async () => {
  ({ client, ctx, apiUrl, apiKey } = await createTestContext(
    "device",
    "versioned-deletes",
  ));
});
afterAll(async () => {
  if (ctx) await cleanup(ctx);
});
function value<T>(result: Outcome<T>): T {
  expect(result.ok, JSON.stringify(result)).toBe(true);
  if (!result.ok) throw new Error(result.refusal.raw);
  return result.value;
}

interface Passed {
  line: string;
  url: string;
  query: URLSearchParams;
  body: string;
  key: string | undefined;
  status: number;
  answer: string;
}

// `cut` drops the connection after the server answered, so the device never reads the answer.
async function proxied(cut: (write: Passed) => boolean = () => false): Promise<{
  url: string;
  writes: Passed[];
  close: () => void;
}> {
  const writes: Passed[] = [];
  const proxy = createServer(async (request, response) => {
    try {
      const bytes: Buffer[] = [];
      for await (const chunk of request) bytes.push(Buffer.from(chunk));
      const body = Buffer.concat(bytes);
      const headers = new Headers();
      for (const [name, value] of Object.entries(request.headers)) {
        if (
          value !== undefined &&
          ![
            "host",
            "connection",
            "transfer-encoding",
            "content-length",
          ].includes(name)
        )
          headers.set(name, Array.isArray(value) ? value.join(", ") : value);
      }
      const upstream = await fetch(
        `${apiUrl.replace(/\/$/, "")}${request.url}`,
        {
          method: request.method,
          headers,
          ...(body.length === 0 ? {} : { body }),
        },
      );
      const returned = Object.fromEntries(upstream.headers);
      delete returned["content-length"];
      delete returned["content-encoding"];
      if (request.method !== "GET") {
        const answer = await upstream.text();
        const [path, query] = (request.url ?? "").split("?");
        const write: Passed = {
          line: `${request.method} ${path}`,
          url: request.url ?? "",
          query: new URLSearchParams(query ?? ""),
          body: body.toString(),
          key: headers.get("idempotency-key") ?? undefined,
          status: upstream.status,
          answer,
        };
        writes.push(write);
        if (cut(write)) {
          request.socket.destroy();
          return;
        }
        response.writeHead(upstream.status, returned);
        response.end(answer);
        return;
      }
      response.writeHead(upstream.status, returned);
      if (!upstream.body) response.end();
      else {
        const stream = Readable.fromWeb(
          upstream.body as import("node:stream/web").ReadableStream,
        );
        stream.on("error", () => response.destroy());
        response.on("close", () => stream.destroy());
        stream.pipe(response);
      }
    } catch {
      response.destroy();
    }
  });
  await new Promise<void>((resolve) => proxy.listen(0, "127.0.0.1", resolve));
  const address = proxy.address();
  if (!address || typeof address === "string") throw new Error("no proxy port");
  return {
    url: `http://127.0.0.1:${address.port}`,
    writes,
    close: () => {
      proxy.closeAllConnections();
      proxy.close();
    },
  };
}

it.each([
  "newer-edit",
  "own-edit",
  "own-null-edit",
  "own-null-replace",
  "own-create",
  "merged-newer",
  "conflicted-newer",
] as const)("guards a queued delete through %s", async (scenario) => {
  const store = newStore("versioned-delete");
  const device = new CliDevice({
    binary: requireBinary(),
    store,
    url: apiUrl,
    key: apiKey,
  });
  let id = "";
  let version = 0;
  try {
    if (scenario !== "own-create") {
      const made = await client.createItem({
        type: "core.note",
        source: ctx.source,
        tier: "library",
        properties: { title: scenario, body: "held" },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      id = made.data.item.id;
      version = made.data.item.version;
      trackItem(ctx, id);
    }
    value(await device.hydrate(["core.note"], "library"));
    if (scenario === "own-create") {
      const made = value(
        await device.create({
          type: "core.note",
          properties: { title: scenario, body: "held" },
        }),
      );
      id = made.item_id!;
      trackItem(ctx, id);
    }
    if (scenario !== "newer-edit") {
      value(
        await device.update(id, {
          version,
          properties: {
            body: "first local edit",
            ...(scenario.startsWith("own-null") ? { title: null } : {}),
          },
          ...(scenario === "own-null-replace" ? { replace: true } : {}),
        }),
      );
      if (scenario === "own-edit" || scenario === "own-create")
        value(
          await device.update(id, {
            version,
            properties: { body: "second local edit" },
          }),
        );
    }
    if (scenario.startsWith("own-null")) {
      expect(
        value(await device.queue()).find((row) => row.kind === "update_item")
          ?.body,
      ).toMatchObject({ properties: { title: null } });
      const expected = scenario === "own-null-replace" ? undefined : scenario;
      expect(value(await device.get(id)).properties.title).toBe(expected);
      value(await device.catchUp());
      expect(value(await device.get(id)).properties.title).toBe(expected);
    }
    const queued = value(await device.deleteItem(id));
    if (["newer-edit", "merged-newer", "conflicted-newer"].includes(scenario)) {
      const changed = await client.updateItem(id, {
        version,
        properties:
          scenario === "merged-newer"
            ? { notes: "unseen notes" }
            : { body: "unseen body" },
      });
      expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
    }
    const report = value(await device.drain());
    const deletion = report.verdicts.find((row) => row.id === queued.id);
    const safe = scenario.startsWith("own-");
    expect(deletion, JSON.stringify(report)).toMatchObject(
      safe
        ? { verdict: "accepted" }
        : { verdict: "blocked", reason: "conflict_unresolved" },
    );
    expect(queued.base_version).toBe(version);
    const listed = await client.listItems({
      state: "any",
      filter: `id eq "${id}"`,
      limit: 100,
    });
    expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
    expect(listed.data.data).toHaveLength(1);
    expect(listed.data.data[0]?.state).toBe(safe ? "trashed" : "active");
    if (!safe)
      expect(
        listed.data.data[0]?.properties[
          scenario === "merged-newer" ? "notes" : "body"
        ],
      ).toBe(scenario === "merged-newer" ? "unseen notes" : "unseen body");
  } finally {
    rmSync(dirname(store), { recursive: true, force: true });
  }
});

it("keeps the text and binned-item reason of an edit refused after another delete", async () => {
  const made = await client.createItem({
    type: "core.note",
    source: ctx.source,
    tier: "library",
    properties: { title: "kept refusal", body: "held" },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const id = made.data.item.id;
  trackItem(ctx, id);
  const store = newStore("binned-edit");
  const device = new CliDevice({
    binary: requireBinary(),
    store,
    url: apiUrl,
    key: apiKey,
  });
  try {
    value(await device.hydrate(["core.note"], "library"));
    const edited = value(
      await device.update(id, {
        version: made.data.item.version,
        properties: { body: "kept offline text" },
      }),
    );
    expect((await client.deleteItem(id)).ok).toBe(true);
    expect(
      value(await device.drain()).verdicts.find((row) => row.id === edited.id),
    ).toMatchObject({ verdict: "refused", refusal: { trashed: true } });
    value(await device.forget());
    expect(
      value(await device.queue()).find((row) => row.id === edited.id),
    ).toMatchObject({
      body: { properties: { body: "kept offline text" } },
      refusal: { trashed: true },
    });
  } finally {
    rmSync(dirname(store), { recursive: true, force: true });
  }
});

it("replays a lost delete answer without deleting a restored newer item", async () => {
  const store = newStore("delete-replay-live");
  let id = "";
  let cuts = 0;
  const proxy = await proxied(
    (write) => write.line === `DELETE /items/${id}` && cuts++ === 0,
  );
  try {
    const made = await client.createItem({
      type: "core.note",
      source: ctx.source,
      tier: "library",
      properties: { title: "restored", body: "held" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    id = made.data.item.id;
    trackItem(ctx, id);
    const device = new CliDevice({
      binary: requireBinary(),
      store,
      url: proxy.url,
      key: apiKey,
    });
    value(await device.hydrate(["core.note"], "library"));
    const deletion = value(await device.deleteItem(id));
    expect(value(await device.drain()).answered).toBe(0);
    const binned = await client.listItems({
      state: "trashed",
      filter: `id eq "${id}"`,
    });
    expect(binned.ok, JSON.stringify(binned.error)).toBe(true);
    expect(binned.data.data.map((row) => row.id)).toEqual([id]);
    const restored = await client.restoreItem(id);
    expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
    const updated = await client.updateItem(id, {
      version: restored.data.item.version,
      properties: { body: "new content after restore" },
    });
    expect(updated.ok, JSON.stringify(updated.error)).toBe(true);
    value(await device.catchUp());
    expect(value(await device.drain()).verdicts).toMatchObject([
      { id: deletion.id, verdict: "accepted", replayed: true },
    ]);
    const final = await client.getItem(id);
    expect(final.ok, JSON.stringify(final.error)).toBe(true);
    expect(final.data.item.state).toBe("active");
    expect(final.data.item.properties.body).toBe("new content after restore");
    const sent = proxy.writes
      .filter((write) => write.line === `DELETE /items/${id}`)
      .map(({ body, url, key }) => ({ body, url, key }));
    expect(sent).toHaveLength(2);
    expect(sent[1]).toEqual(sent[0]);
    expect(sent[0]?.key).toBe(deletion.idempotency_key);
    expect(new URL(sent[0]!.url, apiUrl).searchParams.get("version")).toBe(
      String(made.data.item.version),
    );
  } finally {
    proxy.close();
    rmSync(dirname(store), { recursive: true, force: true });
  }
});

it.each(["trash", "trash-named", "edit", "archive"] as const)(
  "takes the %s another writer's edit raced, a trash once released on the version and fingerprint the refusal carried",
  async (write) => {
    const made = await client.createItem({
      type: "core.note",
      source: ctx.source,
      tier: "library",
      properties: { title: `released ${write}`, body: "held" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    const id = made.data.item.id;
    const version = made.data.item.version;
    trackItem(ctx, id);
    const store = newStore("released-lifecycle");
    const proxy = await proxied();
    const device = new CliDevice({
      binary: requireBinary(),
      store,
      url: proxy.url,
      key: apiKey,
    });
    try {
      value(await device.hydrate(["core.note"], "library"));
      const queued = value(
        write === "trash"
          ? await device.deleteItem(id)
          : write === "trash-named"
            ? await device.trashNamedItem(id)
            : write === "edit"
              ? await device.update(id, {
                  version,
                  properties: { body: "mine" },
                })
              : await device.transitionItem(id, "archived"),
      );
      const changed = await client.updateItem(id, {
        version,
        properties: { body: "theirs" },
      });
      expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
      const first = value(await device.drain()).verdicts.find(
        (row) => row.id === queued.id,
      );
      // The witnesses: the same race never stops an edit, which the server
      // keeps as a conflicted copy, or an archive, which names no version.
      if (write === "edit" || write === "archive") {
        expect(first, "the race stopped the write").toMatchObject({
          verdict: write === "edit" ? "conflicted" : "accepted",
        });
        return;
      }
      expect(first, "the race did not stop the write").toMatchObject({
        verdict: "blocked",
        reason: "conflict_unresolved",
      });

      expect(value(await device.release({ id: queued.id }))).toBe(1);
      const second = value(await device.drain()).verdicts.find(
        (row) => row.id === queued.id,
      );
      expect(
        second,
        "the released write named the version the race moved the item from again, so the server refuses it on every release",
      ).toMatchObject({ verdict: "accepted" });
      const read = await client.getItem(id, "any");
      expect(read.ok, JSON.stringify(read.error)).toBe(true);
      expect(read.data.item.state).toBe("trashed");
      const [refused, released] = sentTo(proxy.writes, write, id);
      expect(refused?.status).toBe(409);
      expect(
        guard(released!, write),
        "the released write did not name the version and fingerprint the refusal carried",
      ).toEqual(refusedOn(refused!, id));
    } finally {
      proxy.close();
      rmSync(dirname(store), { recursive: true, force: true });
    }
  },
);

it.each(["trash", "trash-named"] as const)(
  "keeps a %s another writer's edit raced on its own version and fingerprint when it is released by reason",
  async (write) => {
    const made = await client.createItem({
      type: "core.note",
      source: ctx.source,
      tier: "library",
      properties: { title: `released by reason ${write}`, body: "held" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    const id = made.data.item.id;
    const version = made.data.item.version;
    trackItem(ctx, id);
    const store = newStore("released-by-reason");
    const proxy = await proxied();
    const device = new CliDevice({
      binary: requireBinary(),
      store,
      url: proxy.url,
      key: apiKey,
    });
    try {
      value(await device.hydrate(["core.note"], "library"));
      const queued = value(
        write === "trash"
          ? await device.deleteItem(id)
          : await device.trashNamedItem(id),
      );
      const changed = await client.updateItem(id, {
        version,
        properties: { body: "theirs" },
      });
      expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
      const blocked = { verdict: "blocked", reason: "conflict_unresolved" };
      expect(
        value(await device.drain()).verdicts.find(
          (row) => row.id === queued.id,
        ),
      ).toMatchObject(blocked);

      expect(
        value(await device.release({ reason: "conflict_unresolved" })),
      ).toBe(1);
      expect(
        value(await device.drain()).verdicts.find(
          (row) => row.id === queued.id,
        ),
        "a release by reason moved the write onto the version the race left",
      ).toMatchObject(blocked);
      const [refused, again] = sentTo(proxy.writes, write, id);
      expect(again?.status).toBe(409);
      expect(guard(again!, write)).toEqual(guard(refused!, write));
      expect(guard(refused!, write).version).toBe(String(version));
      const read = await client.getItem(id, "any");
      expect(read.ok, JSON.stringify(read.error)).toBe(true);
      expect(read.data.item.state).toBe("active");
    } finally {
      proxy.close();
      rmSync(dirname(store), { recursive: true, force: true });
    }
  },
);

function sentTo(
  writes: Passed[],
  write: "trash" | "trash-named" | "edit" | "archive",
  id: string,
): Passed[] {
  return writes.filter((sent) =>
    write === "trash-named"
      ? sent.line === "POST /items/trash-named"
      : sent.line === `DELETE /items/${id}`,
  );
}

function guard(
  sent: Passed,
  write: "trash" | "trash-named" | "edit" | "archive",
): { version?: string; fingerprint?: string } {
  const named =
    write === "trash-named"
      ? (
          JSON.parse(sent.body) as {
            items: { version?: number; fingerprint?: string }[];
          }
        ).items[0]
      : {
          version: sent.query.get("version") ?? undefined,
          fingerprint: sent.query.get("fingerprint") ?? undefined,
        };
  return {
    ...(named?.version === undefined ? {} : { version: String(named.version) }),
    ...(named?.fingerprint === undefined
      ? {}
      : { fingerprint: named.fingerprint }),
  };
}

function refusedOn(
  sent: Passed,
  id: string,
): { version?: string; fingerprint?: string } {
  const find = (
    node: unknown,
  ): { version: number; fingerprint: string | null } | undefined => {
    if (!node || typeof node !== "object") return undefined;
    const current = (node as { current?: { id?: string } }).current;
    if (current?.id === id)
      return current as { version: number; fingerprint: string | null };
    for (const child of Object.values(node)) {
      const found = find(child);
      if (found) return found;
    }
    return undefined;
  };
  const current = find(JSON.parse(sent.answer));
  expect(
    current,
    `the refusal carried no current for ${id}: ${sent.answer}`,
  ).toBeDefined();
  return {
    version: String(current!.version),
    ...(current!.fingerprint === null
      ? {}
      : { fingerprint: current!.fingerprint }),
  };
}
