import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { randomUUID } from "node:crypto";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { Readable } from "node:stream";
import { v7 as uuidv7 } from "uuid";
import { afterAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type {
  DrainReport,
  Outcome,
  QueuedWrite,
} from "../../device/protocol.js";
import { ownerOf } from "../../utils/backups.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { parseEnvFile } from "../../utils/target.js";
import { connectorOn } from "../../utils/registered-connector.js";
import { tempFolder } from "../../utils/temp-folder.js";
import {
  advanceClock,
  bootServer,
  stopServer,
} from "../../../scripts/marfa-server.js";
import { DAY_MS } from "../../utils/moved-clock.js";
import { collectUntil, withStream } from "../../utils/stream.js";
import {
  asStoreBeforeFingerprints,
  asStoreBeforeRestoredAt,
  requireBinary,
} from "./harness.js";

const TIMEOUT = FRESH_SERVER_TIMEOUT_MS * 2;
const proxies: Server[] = [];
const servers: FreshServer[] = [];
const restoredStates: string[] = [];

afterAll(async () => {
  for (const proxy of proxies) {
    proxy.closeAllConnections();
    await new Promise<void>((resolve) => proxy.close(() => resolve()));
  }
  for (const state of restoredStates.splice(0)) {
    await stopServer({ state });
    rmSync(state, { recursive: true, force: true });
  }
  for (const server of servers) await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

interface World {
  original: FreshServer;
  device: CliDevice;
  client(): MarfaClient;
  operator(): MarfaClient;
  socket(): string;
  upstream(): string;
  sent: string[];
  /** Each row write sent, as `POST <path>`, its body and its key. */
  rowWrites: { line: string; body: unknown; key: string | undefined }[];
  /** Each request other than a read, as `<method> <path>`, with its query, body and key. */
  writes: {
    line: string;
    query: URLSearchParams;
    body: Record<string, unknown>;
    key: string | undefined;
  }[];
  /** A device of its own on this world's proxy, under `key`. */
  deviceWith(key: string, label: string): CliDevice;
  /** A key that may only `write` each type named. */
  keyFor(types: Record<string, string>): Promise<string>;
  restore(image: string): Promise<void>;
  answerInstead(answer: Instead): void;
  loseAnswers(lose: (method: string, path: string) => boolean): void;
}

type Instead = (
  method: string,
  path: string,
) => { status: number; body: unknown } | undefined;

function asJson(body: Buffer): Record<string, unknown> {
  try {
    return JSON.parse(body.toString("utf8")) as Record<string, unknown>;
  } catch {
    return {};
  }
}

async function world(
  label: string,
  env: Record<string, string> = {},
  types: string[] = ["core.note"],
): Promise<World> {
  const original = await bootFreshServer(label, env);
  servers.push(original);
  let upstream = original.apiUrl;
  let state = original.stateDir;
  let instead: Instead = () => undefined;
  let lose = (_method: string, _path: string) => false;
  let contract: string | null = null;
  const sent: string[] = [];
  const rowWrites: World["rowWrites"] = [];
  const writes: World["writes"] = [];
  const listener = createServer((request, response) => {
    void (async () => {
      const method = request.method ?? "";
      const path = (request.url ?? "").split("?")[0] ?? "";
      sent.push(`${method} ${path}`);
      const chunks: Buffer[] = [];
      for await (const chunk of request) chunks.push(Buffer.from(chunk));
      const body = Buffer.concat(chunks);
      if (method !== "GET")
        writes.push({
          line: `${method} ${path}`,
          query: new URLSearchParams((request.url ?? "").split("?")[1] ?? ""),
          body: asJson(body),
          key: request.headers["idempotency-key"] as string | undefined,
        });
      if (method === "POST" && path.endsWith("/rows"))
        rowWrites.push({
          line: `${method} ${path}`,
          body: JSON.parse(body.toString("utf8")) as unknown,
          key: request.headers["idempotency-key"] as string | undefined,
        });
      const given = instead(method, path);
      if (given !== undefined) {
        response.writeHead(given.status, {
          "content-type": "application/json",
          ...(contract === null ? {} : { "x-marfa-contract": contract }),
        });
        response.end(JSON.stringify(given.body));
        return;
      }
      const headers = new Headers();
      for (const [name, held] of Object.entries(request.headers)) {
        if (
          held !== undefined &&
          ![
            "host",
            "connection",
            "content-length",
            "transfer-encoding",
            "expect",
          ].includes(name)
        )
          headers.set(name, Array.isArray(held) ? held.join(", ") : held);
      }
      const answer = await fetch(
        `${upstream.replace(/\/$/, "")}${request.url ?? ""}`,
        {
          method: request.method,
          headers,
          ...(body.length === 0 ? {} : { body }),
          redirect: "manual",
        },
      );
      contract = answer.headers.get("x-marfa-contract") ?? contract;
      if (lose(method, path)) {
        await answer.arrayBuffer();
        response.destroy();
        return;
      }
      const returned: Record<string, string> = {};
      answer.headers.forEach((kept, name) => {
        if (
          !["content-length", "content-encoding", "transfer-encoding"].includes(
            name,
          )
        )
          returned[name] = kept;
      });
      response.writeHead(answer.status, returned);
      if (answer.body === null) {
        response.end();
        return;
      }
      const stream = Readable.fromWeb(answer.body as never);
      stream.on("error", () => response.destroy());
      response.on("close", () => stream.destroy());
      stream.pipe(response);
    })().catch(() => response.destroy());
  });
  await new Promise<void>((resolve) =>
    listener.listen(0, "127.0.0.1", resolve),
  );
  proxies.push(listener);
  const { port } = listener.address() as AddressInfo;
  const url = `http://127.0.0.1:${String(port)}`;
  const device = new CliDevice({
    binary: requireBinary(),
    store: newStore(label),
    url,
    key: original.workingKey,
  });
  value(await device.hydrate(types, "library"));
  return {
    original,
    device,
    sent,
    rowWrites,
    writes,
    deviceWith: (key, named) =>
      new CliDevice({
        binary: requireBinary(),
        store: newStore(named),
        url,
        key,
      }),
    async keyFor(typePermissions) {
      const minted = await new MarfaClient({
        baseUrl: upstream,
        controlSocket: original.controlSocket,
      }).createKey({
        label: `${label} narrow`,
        source: `${label}-narrow-${randomUUID()}`,
        type_permissions: typePermissions,
      });
      expect(minted.status, JSON.stringify(minted.error)).toBe(201);
      return minted.data.key;
    },
    client: () =>
      new MarfaClient({ baseUrl: upstream, apiKey: original.workingKey }),
    operator: () =>
      new MarfaClient({ baseUrl: upstream, apiKey: original.managementKey }),
    socket: () =>
      parseEnvFile(readFileSync(join(state, "env"), "utf8"))
        .MARFA_CONTROL_SOCKET ?? "",
    upstream: () => upstream,
    async restore(image) {
      await original.stop();
      restoredStates.push(image);
      await bootServer({ state: image });
      const restored = parseEnvFile(
        readFileSync(join(image, "env"), "utf8"),
      ).MARFA_API_URL;
      if (!restored) throw new Error("the restored boot wrote no address");
      upstream = restored;
      state = image;
    },
    answerInstead(answer) {
      instead = answer;
    },
    loseAnswers(losing) {
      lose = losing;
    },
  };
}

async function note(
  client: MarfaClient,
  title: string,
): Promise<{ id: string; version: number }> {
  const made = await client.createItem({
    type: "core.note",
    tier: "library",
    properties: { title },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  return { id: made.data.item.id, version: made.data.item.version };
}

async function parentOf(
  client: MarfaClient,
  from_id: string,
  to_id: string,
): Promise<void> {
  const linked = await client.createEdge({
    from_id,
    to_id,
    edge_type: "parent-of",
  });
  expect(linked.ok, JSON.stringify(linked.error)).toBe(true);
}

async function sent(device: CliDevice): Promise<DrainReport> {
  const report = value(await device.drain());
  value(await device.forget());
  return report;
}

async function made(device: CliDevice, title: string): Promise<string> {
  const queued = value(
    await device.create({ type: "core.note", properties: { title } }),
  );
  return queued.item_id ?? "";
}

async function queue(device: CliDevice): Promise<QueuedWrite[]> {
  return value(await device.queue());
}

async function keptBlocked(
  device: CliDevice,
): Promise<Array<[string, string]>> {
  const queued = await queue(device);
  for (const write of queued)
    expect(
      [write.verdict, write.reason],
      `${write.kind} of ${String(write.edge_id ?? write.item_id)} was not held for the person`,
    ).toEqual(["blocked", "server_restored"]);
  return queued
    .map((write): [string, string] => [
      write.kind,
      write.edge_id ?? write.item_id ?? "",
    ])
    .sort((left, right) => left.join(" ").localeCompare(right.join(" ")));
}

function expired(answer: Outcome<unknown>): string {
  return answer.ok ? "caught up" : answer.refusal.code;
}

async function title(client: MarfaClient, id: string): Promise<unknown> {
  const read = await client.getItem(id);
  expect(read.ok, `${id}: ${JSON.stringify(read.error)}`).toBe(true);
  return read.data.item.properties.title;
}

/** A client whose items every key reads as read only: a connector holding `core.note` so. */
async function readOnlyWriter(w: World): Promise<MarfaClient> {
  const connector = await connectorOn(w.original, "read only notes", {
    keyChanges: { type_permissions: { "core.note": "write" } },
    register: { read_only_types: ["core.note"] },
  });
  // Installing the connector's plugin changes the catalog, so the copy is built again.
  value(await w.device.hydrate(["core.note"], "library"));
  return connector.client;
}

async function readOnlyNote(
  writer: MarfaClient,
  title: string,
): Promise<string> {
  const made = await writer.createItem({
    type: "core.note",
    tier: "library",
    properties: { title },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  expect(made.data.item.read_only).toBe(true);
  return made.data.item.id;
}

describe("a server restored behind work this device sent it", () => {
  it(
    "keeps an item made since the backup, blocked until released, where the copy had not caught up past it",
    async () => {
      const w = await world("restored-level");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "made since the backup");
      expect((await sent(w.device)).answered).toBe(1);
      expect(await title(w.client(), id)).toBe("made since the backup");

      await w.restore(image);
      expect(
        (await w.client().getItem(id)).status,
        "the restored server holds the item, so it lost nothing",
      ).toBe(404);
      expect(
        expired(await w.device.catchUp()),
        "a copy level with the restored server's log took it as holding the item",
      ).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);
      const kept = value(await w.device.get(id));
      expect(kept.properties.title).toBe("made since the backup");

      // An edit made to the kept item waits on its create.
      const edit = value(
        await w.device.update(id, {
          properties: { title: "edited once kept" },
          version: kept.version,
        }),
      );
      const create = (await queue(w.device)).find(
        (write) => write.kind === "create_item",
      );
      expect(edit.depends_on).toContain(create?.id);
      const before = w.sent.length;
      value(await w.device.drain());
      expect(
        w.sent
          .slice(before)
          .filter((line) => /^(POST|PATCH) \/items/.test(line)),
        "a blocked write, or one waiting on it, was sent",
      ).toEqual([]);
      expect((await w.client().getItem(id)).status).toBe(404);

      expect(value(await w.device.release({ reason: "server_restored" }))).toBe(
        1,
      );
      value(await w.device.drain());
      expect(await title(w.client(), id)).toBe("edited once kept");
      expect(
        (await queue(w.device)).filter((write) => write.verdict === "blocked"),
      ).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup where the server's log ends behind the copy's cursor",
    async () => {
      const w = await world("restored-ahead");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "taken back by the stream");
      await sent(w.device);
      // The stream carries the item's own event, which shows the server holds
      // it, and moves the cursor past the head the restored log ends at.
      value(await w.device.catchUp());

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await title(w.client(), id)).toBe("taken back by the stream");
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup where the restored server has written past the copy's cursor",
    async () => {
      const w = await world("restored-anchor");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const elsewhere = await note(w.client(), "made elsewhere");
      expect(value(await w.device.catchUp()).applied).toBe(1);

      await w.restore(image);
      // The restored log numbers these as the event the copy took and the one
      // after it, so its head is past the copy's cursor.
      const first = await note(w.client(), "written after the restore");
      const second = await note(w.client(), "and again");
      expect(
        expired(await w.device.catchUp()),
        "a log that numbers other events as the one the copy took was read as the same log",
      ).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([
        ["create_item", elsewhere.id],
      ]);
      const held = value(await w.device.list())
        .map((item) => item.id)
        .sort();
      expect(held).toEqual([elsewhere.id, first.id, second.id].sort());

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await title(w.client(), elsewhere.id)).toBe("made elsewhere");
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup where the restored server has written past the cursor of a copy an upgrade keeps to refill",
    async () => {
      const w = await world("restored-anchor-upgrade");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const elsewhere = await note(w.client(), "made elsewhere");
      expect(value(await w.device.catchUp()).applied).toBe(1);

      await w.restore(image);
      const first = await note(w.client(), "written after the restore");
      const second = await note(w.client(), "and again");
      asStoreBeforeRestoredAt(w.device.store);
      expect(value(await w.device.status()).hydration).toBe("stale");
      const refill = value(await w.device.hydrate(["core.note"], "library"));
      expect(
        refill.in_place,
        "the refill the upgrade owes filled over a copy whose last event the restored log numbers as another",
      ).toBe(false);

      expect(await keptBlocked(w.device)).toEqual([
        ["create_item", elsewhere.id],
      ]);
      const held = value(await w.device.list())
        .map((item) => item.id)
        .sort();
      expect(held).toEqual([elsewhere.id, first.id, second.id].sort());

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await title(w.client(), elsewhere.id)).toBe("made elsewhere");
    },
    TIMEOUT,
  );

  it(
    "puts back an edit the restored server lost to an item it still holds",
    async () => {
      const w = await world("restored-edit");
      const held = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.update(held.id, {
          properties: { title: "after the backup" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);

      await w.restore(image);
      expect(await title(w.client(), held.id)).toBe("before the backup");
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([["update_item", held.id]]);
      expect(value(await w.device.get(held.id)).properties.title).toBe(
        "after the backup",
      );

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await title(w.client(), held.id)).toBe("after the backup");
    },
    TIMEOUT,
  );

  // The restored server's clock moves on and its log loses events, which a
  // second run against the same image could not undo.
  it(
    "puts back an edit the stream showed where the restored server's log has aged past the copy's cursor",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("restored-aged");
      const held = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.update(held.id, {
          properties: { title: "after the backup" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      const cursor = value(await w.device.catchUp()).cursor;

      await w.restore(image);
      expect(await title(w.client(), held.id)).toBe("before the backup");
      await ageLogPast(w, image, cursor, signal);

      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(
        filled.in_place,
        "the copy took the log as aged out, not as a server restored to an earlier point",
      ).toBe(true);

      expect(await keptBlocked(w.device)).toEqual([["update_item", held.id]]);
      expect(value(await w.device.get(held.id)).properties.title).toBe(
        "after the backup",
      );

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await title(w.client(), held.id)).toBe("after the backup");
    },
  );

  it(
    "removes again an edge the restored server holds after this device deleted it",
    async () => {
      const w = await world("restored-edge");
      const from = await note(w.client(), "from");
      const to = await note(w.client(), "to");
      const edge = await w.client().createEdge({
        from_id: from.id,
        to_id: to.id,
        edge_type: "references",
      });
      expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
      const edgeId = edge.data.edge.id;
      value(await w.device.catchUp());
      expect(
        value(await w.device.edgesFrom(from.id)).map((held) => held.id),
      ).toEqual([edgeId]);
      const image = await w.original.image();
      value(await w.device.deleteEdge(edgeId));
      expect((await sent(w.device)).answered).toBe(1);

      await w.restore(image);
      expect((await w.client().getEdge(edgeId)).status).toBe(200);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([["delete_edge", edgeId]]);
      expect(value(await w.device.edgesFrom(from.id))).toEqual([]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect((await w.client().getEdge(edgeId)).status).toBe(404);
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup, with an edit the restored server refused before the copy expired waiting on its create",
    async () => {
      const w = await world("restored-refused-edit");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "made since the backup");
      await sent(w.device);

      await w.restore(image);
      const version = value(await w.device.get(id)).version;
      value(
        await w.device.update(id, {
          properties: { title: "edited after the restore" },
          version,
        }),
      );
      const refused = value(await w.device.drain());
      expect(refused.verdicts.map((verdict) => verdict.verdict)).toEqual([
        "refused",
      ]);
      expect(
        value(await w.device.get(id)).properties.title,
        "the read after the refusal let go of an item the server gave the copy",
      ).toBe("made since the backup");

      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([
        ["create_item", id],
        ["update_item", id],
      ]);
      const queued = await queue(w.device);
      const create = queued.find((write) => write.kind === "create_item");
      const edit = queued.find((write) => write.kind === "update_item");
      expect(
        edit?.depends_on,
        "the refused edit was not made to wait on the create that puts its item back",
      ).toContain(create?.id);

      expect(value(await w.device.release({ reason: "server_restored" }))).toBe(
        2,
      );
      // The edit was queued before its create, so it waits a drain for it.
      value(await w.device.drain());
      value(await w.device.drain());
      expect(await title(w.client(), id)).toBe("edited after the restore");
    },
    TIMEOUT,
  );

  it(
    "sends a tag replace the restored server refused, once its item is made again, naming no tags it read",
    async () => {
      const w = await world("restored-refused-tags");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "tagged since the backup");
      value(await w.device.replaceTags(id, ["before"]));
      await sent(w.device);

      await w.restore(image);
      value(await w.device.replaceTags(id, ["after"]));
      const refused = value(await w.device.drain());
      expect(refused.verdicts.map((verdict) => verdict.verdict)).toEqual([
        "refused",
      ]);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      const replace = (await queue(w.device)).find(
        (write) =>
          write.kind === "replace_tags" &&
          (write.body as { tags?: string[] }).tags?.[0] === "after",
      );
      expect(replace, "the refused replace was not kept").toBeDefined();
      expect(
        replace?.body,
        "a replace sent over an item its create puts back still names tags the server never held",
      ).toEqual({ tags: ["after"] });

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      value(await w.device.drain());
      const verdict = (await queue(w.device)).find(
        (write) => write.id === replace?.id,
      );
      expect(
        verdict?.verdict ?? "accepted",
        "the replace was refused for tags the item put back never had",
      ).not.toBe("blocked");
      const read = await w.client().getItem(id);
      expect(read.ok && read.data.metadata.tags).toContain("after");
    },
    TIMEOUT,
  );

  it(
    "sends an extension write the restored server refused, once its item is made again, naming no revision it read",
    async () => {
      const w = await world("restored-refused-extension");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "extended since the backup");
      value(await w.device.writeExtension(id, "app.notes", { pinned: false }));
      await sent(w.device);
      const read = await w.client().getItemExtension(id, "app.notes");
      expect(read.status, JSON.stringify(read.error)).toBe(200);
      const revision = read.data.revision;

      await w.restore(image);
      const queued = value(
        await w.device.writeExtension(
          id,
          "app.notes",
          { pinned: true },
          revision,
        ),
      );
      const refused = value(await w.device.drain());
      expect(refused.verdicts.map((verdict) => verdict.verdict)).toEqual([
        "refused",
      ]);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      const kept = await queue(w.device);
      const create = kept.find((write) => write.kind === "create_item");
      expect(
        kept.find((write) => write.id === queued.id)?.depends_on,
        "the refused extension write was not made to wait on the create that puts its item back",
      ).toContain(create?.id);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      value(await w.device.drain());
      const settled = (await queue(w.device)).find(
        (write) => write.id === queued.id,
      );
      expect(
        settled?.verdict ?? "accepted",
        "the write was refused for a revision the item put back never had",
      ).not.toBe("blocked");
      const after = await w.client().getItemExtension(id, "app.notes");
      expect(after.data.document).toEqual({ pinned: true });
    },
    TIMEOUT,
  );

  it(
    "puts back the tags the restored server lost from an item it still holds",
    async () => {
      const w = await world("restored-tags");
      const held = await note(w.client(), "tagged after the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.replaceTags(held.id, ["kept"]));
      await sent(w.device);
      // A tag write keeps no receipt, so only the log shows what it lost.
      value(await w.device.catchUp());

      await w.restore(image);
      const before = await w.client().getItem(held.id);
      expect(before.ok && before.data.metadata.tags).toEqual([]);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([["add_tag", held.id]]);
      expect(value(await w.device.get(held.id)).tags).toEqual(["kept"]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const after = await w.client().getItem(held.id);
      expect(after.ok && after.data.metadata.tags).toEqual(["kept"]);
    },
    TIMEOUT,
  );

  it(
    "puts back each tag of an item made since the backup as an add of that tag, waiting on the create",
    async () => {
      const w = await world("restored-create-tags");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const queued = value(
        await w.device.create({
          type: "core.note",
          properties: { title: "made with tags" },
          tags: ["born-a", "born-b"],
        }),
      );
      const id = queued.item_id ?? "";
      await sent(w.device);
      expect((await w.client().getItem(id)).status).toBe(200);

      await w.restore(image);
      expect((await w.client().getItem(id)).status).toBe(404);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([
        ["add_tag", id],
        ["add_tag", id],
        ["create_item", id],
      ]);
      const kept = await queue(w.device);
      const create = kept.find((write) => write.kind === "create_item");
      const adds = kept.filter((write) => write.kind === "add_tag");
      expect(adds.map((write) => write.body).sort()).toEqual([
        { tags: ["born-a"] },
        { tags: ["born-b"] },
      ]);
      for (const add of adds) expect(add.depends_on).toContain(create?.id);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const after = await w.client().getItem(id);
      expect(after.ok && [...after.data.metadata.tags].sort()).toEqual([
        "born-a",
        "born-b",
      ]);
    },
    TIMEOUT,
  );

  it(
    "puts back an edit and the tags this device held, and removes no tag the restored server holds or another writer adds since",
    async () => {
      const w = await world("restored-edit-and-tags");
      const held = await note(w.client(), "before the backup");
      const tagged = await w.client().addTags(held.id, ["before"]);
      expect(tagged.status, JSON.stringify(tagged.error)).toBe(200);
      const other = await note(w.client(), "another item, before the backup");
      await w.client().addTags(other.id, ["before"]);
      value(await w.device.catchUp());
      const image = await w.original.image();
      for (const item of [held, other]) {
        value(
          await w.device.update(item.id, {
            properties: { title: "edited after the backup" },
            version: item.version,
          }),
        );
        value(await w.device.replaceTags(item.id, ["after"]));
      }
      await sent(w.device);
      value(await w.device.catchUp());

      await w.restore(image);
      expect(await title(w.client(), held.id)).toBe("before the backup");
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      const kept = await queue(w.device);
      // The witness: a replace would have removed `before`; recovery queues only adds.
      expect(kept.map((write) => write.kind).sort()).toEqual([
        "add_tag",
        "add_tag",
        "update_item",
        "update_item",
      ]);
      expect(
        kept
          .filter((write) => write.kind === "add_tag")
          .map((write) => write.body),
      ).toEqual([{ tags: ["after"] }, { tags: ["after"] }]);

      const changed = await w.client().addTags(other.id, ["added-since"]);
      expect(changed.status, JSON.stringify(changed.error)).toBe(200);
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());

      expect(await title(w.client(), held.id)).toBe("edited after the backup");
      expect(await title(w.client(), other.id)).toBe("edited after the backup");
      const tags = async (id: string) => {
        const read = await w.client().getItem(id);
        return read.ok ? [...read.data.metadata.tags].sort() : undefined;
      };
      expect(await tags(held.id)).toEqual(["after", "before"]);
      expect(await tags(other.id)).toEqual(["added-since", "after", "before"]);
    },
    TIMEOUT,
  );

  it(
    "puts back in the bin an item the restored server holds out of it after this device trashed it",
    async () => {
      const w = await world("restored-bin");
      const held = await note(w.client(), "trashed after the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.deleteItem(held.id));
      expect((await sent(w.device)).answered).toBe(1);

      await w.restore(image);
      expect((await w.client().getItem(held.id)).status).toBe(200);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([
        ["transition_item", held.id],
      ]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect((await w.client().getItem(held.id)).status).toBe(404);
      const binned = await w.client().getItem(held.id, "trashed");
      expect(binned.ok && binned.data.item.state).toBe("trashed");
    },
    TIMEOUT,
  );

  it(
    "puts back a trash that named an item alone as one, from what the copy held of it",
    async () => {
      const w = await world("restored-named-held");
      const held = await note(w.client(), "settings");
      const child = await note(w.client(), "kept child");
      await parentOf(w.client(), held.id, child.id);
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.trashNamedItem(held.id));
      // `sent` forgets the answered write, so the queue no longer says how
      // the item was trashed.
      expect((await sent(w.device)).answered).toBe(1);
      value(await w.device.catchUp());
      expect(
        value(await w.device.list({ state: "trashed" })).map((item) => item.id),
      ).toEqual([held.id]);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([
        ["trash_named_item", held.id],
      ]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(w.sent).not.toContain(`DELETE /items/${held.id}`);
      expect((await w.client().getItem(held.id)).status).toBe(404);
      expect(await title(w.client(), child.id)).toBe("kept child");
    },
    TIMEOUT,
  );

  it(
    "puts back a trash that named an item alone as one, where only the answer to it remembers the trash",
    async () => {
      const w = await world("restored-named-receipt");
      const held = await note(w.client(), "settings");
      const child = await note(w.client(), "kept child");
      await parentOf(w.client(), held.id, child.id);
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.trashNamedItem(held.id));
      expect((await sent(w.device)).answered).toBe(1);
      value(await w.device.catchUp());
      // A wider slice fills the copy again, which brings no row in the bin.
      value(await w.device.hydrate(["core.note", "core.task"], "library"));
      expect((await w.device.get(held.id)).ok).toBe(false);

      await w.restore(image);
      expect((await w.client().getItem(held.id)).status).toBe(200);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note", "core.task"], "library"));
      expect(await keptBlocked(w.device)).toEqual([
        ["trash_named_item", held.id],
      ]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(w.sent).not.toContain(`DELETE /items/${held.id}`);
      expect((await w.client().getItem(held.id)).status).toBe(404);
      expect(await title(w.client(), child.id)).toBe("kept child");
    },
    TIMEOUT,
  );

  it(
    "puts back no trash another client made of an item alone, and leaves the children and parts it left in place",
    async () => {
      const w = await world("restored-their-named");
      const theirs = await note(w.client(), "trashed alone elsewhere");
      const child = await note(w.client(), "a child their trash left");
      await parentOf(w.client(), theirs.id, child.id);
      const part = await w.client().createItem({
        type: "core.task",
        tier: "library",
        properties: { title: "a part outside the slice" },
      });
      expect(part.ok, JSON.stringify(part.error)).toBe(true);
      const commented = await w.client().createEdge({
        from_id: part.data.item.id,
        to_id: theirs.id,
        edge_type: "comments-on",
      });
      expect(commented.ok, JSON.stringify(commented.error)).toBe(true);
      const mine = await note(w.client(), "trashed by this device");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const named = await w.client().trashNamedItems([{ id: theirs.id }]);
      expect(named.ok, JSON.stringify(named.error)).toBe(true);
      value(await w.device.deleteItem(mine.id));
      expect((await sent(w.device)).answered).toBe(1);
      value(await w.device.catchUp());
      expect(
        value(await w.device.list({ state: "trashed" }))
          .map((item) => item.id)
          .sort(),
      ).toEqual([theirs.id, mine.id].sort());

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      // The witness: the comparison ran and put back this device's own trash.
      expect(await keptBlocked(w.device)).toEqual([
        ["transition_item", mine.id],
      ]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect((await w.client().getItem(mine.id)).status).toBe(404);
      expect(
        w.writes.filter((write) => write.line.includes(theirs.id)),
        "the device sent a trash another client made",
      ).toEqual([]);
      expect(await title(w.client(), theirs.id)).toBe(
        "trashed alone elsewhere",
      );
      expect(await title(w.client(), child.id)).toBe(
        "a child their trash left",
      );
      expect(await title(w.client(), part.data.item.id)).toBe(
        "a part outside the slice",
      );
    },
    TIMEOUT,
  );

  it(
    "puts back this device's delete as a trash of what it took that nobody took out of the bin since",
    async () => {
      const w = await world("restored-own-delete-kept-child");
      const connector = await readOnlyWriter(w);
      const parent = await note(w.client(), "deleted here");
      const kept = await note(w.client(), "restored elsewhere");
      const held = await readOnlyNote(
        connector,
        "read only, restored elsewhere",
      );
      const taken = await note(w.client(), "taken by the delete");
      for (const id of [kept.id, held, taken.id])
        await parentOf(w.client(), parent.id, id);
      value(await w.device.catchUp());
      expect(value(await w.device.get(held)).read_only).toBe(true);
      const image = await w.original.image();
      value(await w.device.deleteItem(parent.id));
      expect((await sent(w.device)).answered).toBe(1);
      for (const id of [kept.id, held]) {
        const restored = await w.client().restoreItem(id);
        expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
      }
      value(await w.device.catchUp());
      expect(
        value(await w.device.list({ state: "trashed" }))
          .map((item) => item.id)
          .sort(),
      ).toEqual([parent.id, taken.id].sort());

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual(
        [
          ["trash_named_item", parent.id],
          ["trash_named_item", taken.id],
        ].sort((left, right) => left.join(" ").localeCompare(right.join(" "))),
      );

      const before = w.sent.length;
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(w.sent.slice(before)).not.toContain(`DELETE /items/${parent.id}`);
      for (const id of [parent.id, taken.id])
        expect((await w.client().getItem(id)).status, id).toBe(404);
      expect(await title(w.client(), kept.id)).toBe("restored elsewhere");
      expect(await title(w.client(), held)).toBe(
        "read only, restored elsewhere",
      );
    },
    TIMEOUT,
  );

  it(
    "puts back this device's delete of a read-only item another client restored and trashed alone since as a trash of it alone",
    async () => {
      const w = await world("restored-own-delete-retrashed");
      const connector = await readOnlyWriter(w);
      const root = await readOnlyNote(connector, "read only root");
      const child = await note(w.client(), "brought back with the root");
      await parentOf(w.client(), root, child.id);
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.deleteItem(root));
      expect((await sent(w.device)).answered).toBe(1);
      const restored = await w.client().restoreItem(root);
      expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
      const named = await w.client().trashNamedItems([{ id: root }]);
      expect(named.ok, JSON.stringify(named.error)).toBe(true);
      value(await w.device.catchUp());
      expect(
        value(await w.device.list({ state: "trashed" })).map((item) => item.id),
      ).toEqual([root]);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["trash_named_item", root]]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect((await w.client().getItem(root)).status).toBe(404);
      expect(await title(w.client(), child.id)).toBe(
        "brought back with the root",
      );
    },
    TIMEOUT,
  );

  it(
    "puts back nothing of this device's delete of an item another client restored since",
    async () => {
      const w = await world("restored-own-delete-undone");
      const root = await note(w.client(), "restored elsewhere");
      const child = await note(w.client(), "brought back with it");
      await parentOf(w.client(), root.id, child.id);
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.deleteItem(root.id));
      expect((await sent(w.device)).answered).toBe(1);
      const restored = await w.client().restoreItem(root.id);
      expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
      // The witness: an edit since the backup is put back, so the comparison ran.
      const edited = value(
        await w.device.update(child.id, {
          properties: { title: "edited here" },
          version: value(await w.device.get(child.id)).version,
        }),
      );
      expect(edited.kind).toBe("update_item");
      expect((await sent(w.device)).answered).toBe(1);
      value(await w.device.catchUp());

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["update_item", child.id]]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await title(w.client(), root.id)).toBe("restored elsewhere");
      expect(await title(w.client(), child.id)).toBe("edited here");
    },
    TIMEOUT,
  );

  it(
    "keeps a file attached since the backup, with an upload of the bytes the restored server lacks",
    async () => {
      const w = await world("restored-upload", {}, ["core.note", "core.file"]);
      const host = await note(w.client(), "holds the attachment");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const folder = tempFolder("marfa-restored-upload-");
      const path = join(folder, "attached.bin");
      writeFileSync(path, `attached ${randomUUID()}`);
      const attached = value(await w.device.attach(host.id, path));
      const fileId = attached.item.item_id ?? "";
      const edgeId = attached.edge.edge_id ?? "";
      const report = await sent(w.device);
      expect(report.answered, JSON.stringify(report)).toBe(3);
      const hash = String(
        value(await w.device.get(fileId)).properties.blob_ref,
      );
      expect((await w.client().downloadBlob(hash)).status).toBe(200);

      await w.restore(image);
      expect(
        (await w.client().downloadBlob(hash)).status,
        "the restored server still holds the bytes, so it lost nothing",
      ).toBe(404);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note", "core.file"], "library"));

      expect(await keptBlocked(w.device)).toEqual([
        ["create_edge", edgeId],
        ["create_item", fileId],
        ["upload_blob", ""],
      ]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect((await w.client().downloadBlob(hash)).status).toBe(200);
      expect(await title(w.client(), fileId)).toBe("attached.bin");
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup through a hydration of another slice before any catch-up",
    async () => {
      const w = await world("restored-other-slice");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "made since the backup");
      await sent(w.device);

      await w.restore(image);
      value(await w.device.hydrate(["core.note", "core.task"], "library"));

      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await title(w.client(), id)).toBe("made since the backup");
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of a change another client made at the version the copy held",
    async () => {
      const w = await world("restored-moved-on");
      const held = await note(w.client(), "tagged elsewhere");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "made since the backup");
      await sent(w.device);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      // After the copy expired, so it holds the item as it was before.
      const tagged = await w.client().addTags(held.id, ["elsewhere"]);
      expect(tagged.ok, JSON.stringify(tagged.error)).toBe(true);
      const now = await w.client().getItem(held.id);
      expect(
        now.ok && now.data.item.version,
        "the tags moved the item to another version",
      ).toBe(held.version);
      value(await w.device.hydrate(["core.note"], "library"));

      expect(
        await keptBlocked(w.device),
        "a change the restored server made after the copy held the item was put back over",
      ).toEqual([["create_item", id]]);
      expect(value(await w.device.get(held.id)).tags).toEqual(["elsewhere"]);
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup under a source its key claims, under that source",
    async () => {
      const w = await world("restored-claimed");
      const own = await claim(w, "restored-claimed-folder");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const sourceId = `${randomUUID()}.md`;
      const id = await keyed(
        w,
        "made under the claim",
        "restored-claimed-folder",
        sourceId,
      );

      await w.restore(image);
      expect((await w.client().getItem(id)).status).toBe(404);
      const clash = await w.client().createItem({
        type: "core.note",
        tier: "library",
        properties: { title: "under the key's own source" },
        source_id: sourceId,
      });
      expect(clash.ok, JSON.stringify(clash.error)).toBe(true);
      expect(clash.data.item.source).toBe(own);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);

      value(await w.device.release({ reason: "server_restored" }));
      const report = value(await w.device.drain());
      expect(
        report.verdicts.map((entry) => [entry.verdict, entry.reason ?? null]),
        JSON.stringify(report),
      ).toEqual([["accepted", null]]);
      const back = await w.client().getItem(id);
      expect(back.ok, JSON.stringify(back.error)).toBe(true);
      expect(
        [back.data.item.source, back.data.item.source_id],
        "the kept create came back under the key's own source",
      ).toEqual(["restored-claimed-folder", sourceId]);
      expect(back.data.item.properties.title).toBe("made under the claim");
      const left = await w.client().getItem(clash.data.item.id);
      expect(left.ok && left.data.item.properties.title).toBe(
        "under the key's own source",
      );
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup under a source the restored key does not claim, blocked until it does",
    async () => {
      const w = await world("restored-unclaimed");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await claim(w, "restored-unclaimed-folder");
      const id = await keyed(
        w,
        "made under a later claim",
        "restored-unclaimed-folder",
        `${randomUUID()}.md`,
      );

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);

      value(await w.device.release({ reason: "server_restored" }));
      const refused = value(await w.device.drain());
      expect(
        refused.verdicts.map((entry) => [entry.verdict, entry.reason]),
        "a create the restored key may not send under its source was dropped or sent under another",
      ).toEqual([["blocked", "credential_refused"]]);
      expect(refused.unclaimed_sources).toEqual(["restored-unclaimed-folder"]);
      expect((await w.client().getItem(id)).status).toBe(404);
      expect(value(await w.device.get(id)).properties.title).toBe(
        "made under a later claim",
      );

      await claim(w, "restored-unclaimed-folder");
      value(await w.device.drain());
      const back = await w.client().getItem(id);
      expect(back.ok, JSON.stringify(back.error)).toBe(true);
      expect(back.data.item.source).toBe("restored-unclaimed-folder");
    },
    TIMEOUT,
  );

  it(
    "keeps another client's edit to a kept item whose create's answer was lost, draining again under a key of another source that claims the item's",
    async () => {
      const w = await world("restored-lost-answer");
      await claim(w, "restored-lost-folder");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await keyed(
        w,
        "made under the claim",
        "restored-lost-folder",
        `${randomUUID()}.md`,
      );

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);
      const kept = value(await w.device.get(id));
      value(
        await w.device.update(id, {
          properties: { body: "edited on the device" },
          version: kept.version,
        }),
      );
      value(await w.device.release({ reason: "server_restored" }));
      w.loseAnswers((method, path) => method === "POST" && path === "/items");
      value(await w.device.drain());
      w.loseAnswers(() => false);
      const landed = await w.client().getItem(id);
      expect(landed.ok, "the kept create never reached the server").toBe(true);
      expect(landed.data.item.properties.title).toBe("made under the claim");

      const edited = await w.client().updateItem(id, {
        properties: { title: "edited elsewhere" },
        version: landed.data.item.version,
      });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);

      const minted = await controlRequest(w.socket(), "/keys", {
        method: "POST",
        body: {
          label: "restored-lost-answer-other",
          source: `restored-lost-other-${randomUUID().slice(0, 8)}`,
          type_permissions: { "core.note": "write" },
          sources: ["restored-lost-folder"],
        },
      });
      expect(minted.status, JSON.stringify(minted.body)).toBe(201);
      const other = w.device.reopen({ key: minted.body.key as string });
      value(await other.hydrate(["core.note"], "library"));
      const before = w.sent.length;
      const report = value(await other.drain());

      expect(
        w.sent.slice(before).filter((line) => line === "POST /items"),
        "the kept create went again under the other key",
      ).toEqual([]);
      expect(
        report.verdicts.find((entry) => entry.kind === "create_item")?.verdict,
        JSON.stringify(report),
      ).toBe("accepted");
      const read = await w.client().getItem(id);
      expect(read.ok, JSON.stringify(read.error)).toBe(true);
      expect(
        [read.data.item.properties.title, read.data.item.properties.body],
        "the other client's edit or the device's later edit was lost",
      ).toEqual(["edited elsewhere", "edited on the device"]);
      expect(value(await other.get(id)).properties).toMatchObject({
        title: "edited elsewhere",
        body: "edited on the device",
      });
    },
    TIMEOUT,
  );
});

/** Moves the server's clock and sweeps its log until a replay from `cursor` says it aged out. */
async function ageLogPast(
  w: World,
  state: string,
  cursor: string,
  signal: AbortSignal,
): Promise<void> {
  const config = (await w.operator().getConfig()).data as Record<
    string,
    unknown
  >;
  const set = await w.operator().updateConfig({
    ...config,
    event_log_retention_days: 1,
  });
  expect(set.status, JSON.stringify(set.error)).toBe(200);
  for (const n of [1, 2, 3]) {
    await note(w.client(), `written before the log ages ${String(n)}`);
  }
  await advanceClock(state, 2 * DAY_MS);
  await note(w.client(), "written a day past the retention");
  await note(w.client(), "and again");
  // Until the sweep retires the events after the copy's cursor, and with
  // them the event the copy took last.
  for (;;) {
    const run = await w.operator().runHousekeeping("event-log-cleanup");
    expect(
      [200, 409],
      `event-log-cleanup: ${JSON.stringify(run.error)}`,
    ).toContain(run.status);
    const ending = await withStream(
      w.upstream(),
      w.original.workingKey,
      { lastEventId: cursor },
      async (stream) => {
        const { events } = await collectUntil(
          stream,
          (seen) =>
            seen.some((e) =>
              ["catchup_too_old", "stream_live", "cursor_ahead"].includes(
                e.event,
              ),
            ),
          `the end of a replay from ${cursor}`,
          signal,
        );
        return events.find((e) => e.event !== "stream_cursor")?.event;
      },
    );
    expect(ending, "the log ends behind the copy's cursor").not.toBe(
      "cursor_ahead",
    );
    if (ending === "catchup_too_old") break;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
}

async function edgeKeptAfterRestore(label: string): Promise<{
  w: World;
  from: { id: string; version: number };
  to: { id: string; version: number };
  edgeId: string;
}> {
  const w = await world(label);
  const from = await note(w.client(), "from");
  const to = await note(w.client(), "to");
  const made = await w.client().createEdge({
    from_id: from.id,
    to_id: to.id,
    edge_type: "references",
    properties: { weight: 1 },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const edgeId = made.data.edge.id;
  value(await w.device.catchUp());
  const image = await w.original.image();
  value(
    await w.device.updateEdge(edgeId, {
      properties: { weight: 2 },
      version: made.data.edge.version,
    }),
  );
  expect((await sent(w.device)).answered).toBe(1);

  await w.restore(image);
  expect(expired(await w.device.catchUp())).toBe("copy_expired");
  value(await w.device.hydrate(["core.note"], "library"));
  expect(await keptBlocked(w.device)).toEqual([["update_edge", edgeId]]);
  // Only what the release sends counts below, not the update the backup lacks.
  w.writes.splice(0);
  return { w, from, to, edgeId };
}

function writesTo(w: World, line: string): World["writes"] {
  return w.writes.filter((write) => write.line === line);
}

describe("a write a restored server lost, released after another writer changed what it names", () => {
  it(
    "keeps an edge update blocked where another writer removed the edge, and makes the edge again on the next release",
    async () => {
      const { w, edgeId } = await edgeKeptAfterRestore("restored-edge-gone");
      const removed = await w.client().deleteEdge(edgeId);
      expect(removed.ok, JSON.stringify(removed.error)).toBe(true);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(
        writesTo(w, `PATCH /edges/${edgeId}`),
        "the kept update was never sent, so nothing below is about its answer",
      ).toHaveLength(1);
      expect(
        await keptBlocked(w.device),
        "the update the server answered 404 was dropped with the person's edge",
      ).toEqual([["update_edge", edgeId]]);
      expect((await w.client().getEdge(edgeId)).status).toBe(404);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const created = writesTo(w, "POST /edges");
      expect(created).toHaveLength(1);
      expect(created[0]?.body).toMatchObject({
        id: edgeId,
        edge_type: "references",
        properties: { weight: 2 },
      });
      expect(
        created[0]?.key,
        "the create went under the key the server keeps its refusal under",
      ).not.toBe(writesTo(w, `PATCH /edges/${edgeId}`)[0]?.key);
      const back = await w.client().getEdge(edgeId);
      expect(back.ok, JSON.stringify(back.error)).toBe(true);
      expect(back.data.edge.properties).toMatchObject({ weight: 2 });
      expect(await queue(w.device)).toEqual(
        expect.not.arrayContaining([
          expect.objectContaining({ verdict: "blocked" }),
        ]),
      );
    },
    TIMEOUT,
  );

  it(
    "keeps an edge made again blocked where another writer's edge now joins the same items",
    async () => {
      const { w, from, to, edgeId } = await edgeKeptAfterRestore(
        "restored-edge-gone-occupied",
      );
      const removed = await w.client().deleteEdge(edgeId);
      expect(removed.ok, JSON.stringify(removed.error)).toBe(true);
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const theirs = await w.client().createEdge({
        from_id: from.id,
        to_id: to.id,
        edge_type: "references",
        properties: { weight: 7 },
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(
        writesTo(w, "POST /edges"),
        "the edge was not sent again, so nothing below is about its answer",
      ).toHaveLength(1);
      expect(await keptBlocked(w.device)).toEqual([["update_edge", edgeId]]);
      const held = await w.client().getEdge(theirs.data.edge.id);
      expect(held.ok && held.data.edge.properties).toMatchObject({
        weight: 7,
      });
    },
    TIMEOUT,
  );

  it(
    "keeps an edge update blocked on the edge another writer changed since, leaves it out of a release of every blocked write, and sends it on that edge when released alone",
    async () => {
      const { w, edgeId } = await edgeKeptAfterRestore("restored-edge-changed");
      const read = await w.client().getEdge(edgeId);
      expect(read.ok, JSON.stringify(read.error)).toBe(true);
      const changed = await w.client().updateEdge(edgeId, {
        properties: { weight: 5 },
        version: read.data.edge.version,
      });
      expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
      const theirs = changed.data.edge;

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(writesTo(w, `PATCH /edges/${edgeId}`)).toHaveLength(1);
      expect(await keptBlocked(w.device)).toEqual([["update_edge", edgeId]]);

      expect(
        value(await w.device.release({ reason: "server_restored" })),
        "a release of every blocked write sent the person's edge over another writer's change",
      ).toBe(0);
      value(await w.device.drain());
      expect(writesTo(w, `PATCH /edges/${edgeId}`)).toHaveLength(1);

      const [kept] = await queue(w.device);
      value(await w.device.release({ id: kept?.id ?? "" }));
      value(await w.device.drain());
      const sentAgain = writesTo(w, `PATCH /edges/${edgeId}`);
      expect(sentAgain).toHaveLength(2);
      expect(sentAgain[1]?.body).toMatchObject({
        version: theirs.version,
        fingerprint: theirs.fingerprint,
      });
      const after = await w.client().getEdge(edgeId);
      expect(after.ok && after.data.edge.properties).toMatchObject({
        weight: 2,
      });
    },
    TIMEOUT,
  );

  it(
    "keeps a removal blocked on the item another writer changed since, leaves it out of a release of every blocked write, and sends it on that item when released alone",
    async () => {
      const w = await world("restored-lifecycle-changed");
      const held = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.deleteItem(held.id));
      expect((await sent(w.device)).answered).toBe(1);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      const [removal] = await queue(w.device);
      expect(
        [removal?.verdict, removal?.reason],
        "the removal the restored server lost was not kept",
      ).toEqual(["blocked", "server_restored"]);
      const edited = await w.client().updateItem(held.id, {
        properties: { title: "edited since" },
        version: held.version,
      });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
      const theirs = edited.data.item;

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const tried = w.writes.length;
      expect((await queue(w.device))[0]?.verdict).toBe("blocked");
      expect(await title(w.client(), held.id)).toBe("edited since");

      expect(
        value(await w.device.release({ reason: "server_restored" })),
        "a release of every blocked write binned an item another writer changed since",
      ).toBe(0);
      value(await w.device.drain());
      expect(w.writes.length).toBe(tried);

      value(await w.device.release({ id: removal?.id ?? "" }));
      value(await w.device.drain());
      const last = w.writes.at(-1);
      expect(
        [last?.query.get("version"), last?.query.get("fingerprint")],
        `the release named a base the person was never shown: ${JSON.stringify(last)}`,
      ).toEqual([String(theirs.version), theirs.fingerprint]);
      const binned = await w.client().getItem(held.id, "any");
      expect(binned.ok, JSON.stringify(binned.error)).toBe(true);
      expect(binned.data.item.state).toBe("trashed");
    },
    TIMEOUT,
  );

  it(
    "keeps blocked an item made again where another writer made an item at its ID, and keeps a copy beside it once released again",
    async () => {
      const w = await world("restored-original-occupied");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "made since the backup");
      await sent(w.device);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);
      const theirs = await w.client().createItem({
        id,
        type: "core.note",
        tier: "library",
        properties: { title: "made elsewhere at that id" },
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const creates = writesTo(w, "POST /items");
      expect(creates.at(-1)?.body).toMatchObject({ id, mode: "create_only" });
      expect(
        await keptBlocked(w.device),
        "the create was taken as the item another writer made",
      ).toEqual([["create_item", id]]);
      expect(await title(w.client(), id)).toBe("made elsewhere at that id");

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const copy = writesTo(w, "POST /items").at(-1);
      expect(copy?.body).toMatchObject({
        conflicted_copy_of: id,
        properties: { title: "made since the backup" },
      });
      const copyId = String(copy?.body.id);
      expect(await title(w.client(), copyId)).toBe("made since the backup");
      expect(await title(w.client(), id)).toBe("made elsewhere at that id");
    },
    TIMEOUT,
  );

  // The server's clock moves on and its log loses events, which a second
  // run against the same image could not undo.
  it(
    "puts back an edit the stream showed where another writer moved the item on after the restore and the log aged past the copy's cursor",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("restored-aged-moved-on");
      const held = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.update(held.id, {
          properties: { title: "after the backup" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      const cursor = value(await w.device.catchUp()).cursor;

      await w.restore(image);
      let version = held.version;
      for (const title of ["theirs once", "theirs twice"]) {
        const edited = await w.client().updateItem(held.id, {
          properties: { title },
          version,
        });
        expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
        version = edited.data.item.version;
      }
      await ageLogPast(w, image, cursor, signal);

      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(filled.in_place).toBe(true);
      expect(
        await keptBlocked(w.device),
        "the fill took the later version over the person's edit and kept nothing",
      ).toEqual([["update_item", held.id]]);
      expect(value(await w.device.get(held.id)).properties.title).toBe(
        "after the backup",
      );
    },
  );

  // The server's clock moves on and its log loses events, which a second
  // run against the same server could not undo.
  it(
    "takes an item whose history holds this device's edit when the log aged past the copy's cursor, and keeps nothing",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("aged-history-holds");
      const held = await note(w.client(), "before");
      value(await w.device.catchUp());
      const mine = value(
        await w.device.update(held.id, {
          properties: { title: "this device's edit" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      const cursor = value(await w.device.catchUp()).cursor;
      const read = await w.client().getItem(held.id);
      expect(read.ok && read.data.item.version).toBeGreaterThan(held.version);
      const edited = await w.client().updateItem(held.id, {
        properties: { title: "another writer's since" },
        version: read.data.item.version,
      });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
      await ageLogPast(w, w.original.stateDir, cursor, signal);

      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      const asked = w.sent.length;
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(filled.in_place).toBe(true);
      expect(
        w.sent.slice(asked),
        "the fill took the item without checking its history for the person's edit",
      ).toContain(`GET /items/${held.id}/versions`);
      expect(
        (await queue(w.device)).filter((write) => write.id !== mine.id),
      ).toEqual([]);
      expect(value(await w.device.get(held.id)).properties.title).toBe(
        "another writer's since",
      );
    },
  );

  it(
    "sends a merge of an edit the restored server lost without asking the server to resolve",
    async () => {
      const w = await world("restored-merge");
      const held = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.update(held.id, {
          properties: { body: "mine after the backup" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);

      await w.restore(image);
      const edited = await w.client().updateItem(held.id, {
        properties: { title: "theirs after the restore" },
        version: held.version,
      });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["update_item", held.id]]);
      w.writes.splice(0);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const [merge] = writesTo(w, `PATCH /items/${held.id}`);
      expect(
        merge?.query.get("conflict"),
        "the merge asked the server to resolve a field both sides changed",
      ).toBeNull();
      expect(merge?.body).toMatchObject({ version: held.version });
      expect(merge?.body.version_match).toBeUndefined();
      const read = await w.client().getItem(held.id);
      expect(read.ok && read.data.item.properties).toMatchObject({
        title: "theirs after the restore",
        body: "mine after the backup",
      });
    },
    TIMEOUT,
  );
});

async function keyed(
  w: World,
  title: string,
  source: string,
  sourceId: string,
): Promise<string> {
  value(
    await w.device.create({
      type: "core.note",
      properties: { title },
      source,
      sourceId,
    }),
  );
  expect((await sent(w.device)).answered).toBe(1);
  const held = value(await w.device.list()).find(
    (item) => item.source === source && item.source_id === sourceId,
  );
  expect(
    held,
    "the copy holds no item under the key it was made with",
  ).toBeDefined();
  const id = held?.id ?? "";
  expect((await w.client().getItem(id)).status).toBe(200);
  return id;
}

async function claim(w: World, source: string): Promise<string> {
  const current = await w.client().getCurrentKey();
  expect(current.ok, JSON.stringify(current.error)).toBe(true);
  const granted = await controlRequest(w.socket(), `/keys/${current.data.id}`, {
    method: "PATCH",
    body: { sources: [source] },
  });
  expect(granted.status, JSON.stringify(granted.body)).toBe(200);
  expect(granted.body.sources).toEqual([source]);
  return current.data.source ?? "";
}

type Operation = Record<string, unknown>;

async function steps(
  client: MarfaClient,
  label: string,
  items: Operation[][],
  more: Record<string, { type: string }> = {},
): Promise<{ type: string; items: string[] }> {
  const type = `user.${label}`;
  const registered = await client.registerType({
    id: type,
    fields: { title: { type: "string" } },
    tables: {
      steps: {
        columns: {
          count: { type: "integer" },
          note: { type: "string" },
          ...more,
        },
      },
    },
  } as never);
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
  const made: string[] = [];
  for (const operations of items) {
    const item = await client.createItem({
      type,
      tier: "library",
      properties: { title: "Steps" },
    } as never);
    expect(item.ok, JSON.stringify(item.error)).toBe(true);
    const written = await client.writeRows(item.data.item.id, "steps", {
      operations,
    });
    expect(written.status, JSON.stringify(written.error)).toBe(200);
    made.push(item.data.item.id);
  }
  return { type, items: made };
}

async function serverSteps(
  client: MarfaClient,
  item: string,
): Promise<Record<string, unknown>> {
  const read = await client.rawRequest<{
    data: { id: string; values: Record<string, unknown> }[];
  }>(`/items/${item}/tables/steps/rows?limit=1000`);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return Object.fromEntries(
    read.data.data.map((row) => [row.id, row.values.count]),
  );
}

async function copySteps(
  device: CliDevice,
  item: string,
): Promise<Record<string, unknown>> {
  const page = value(
    await device.tableRead<{
      data: { id: string; values: Record<string, unknown> }[];
    }>(["list", item, "steps", "--limit", "1000"]),
  );
  expect(page.held, "the copy does not hold the table whole").toBe(true);
  return Object.fromEntries(page.data.map((row) => [row.id, row.values.count]));
}

function put(id: string, count: number): Operation {
  return { op: "put", id, values: { count } };
}

interface ServerRow {
  values: Record<string, unknown>;
  version: number;
  fingerprint: string | null;
}

async function serverRows(
  client: MarfaClient,
  item: string,
): Promise<Record<string, ServerRow>> {
  const read = await client.rawRequest<{
    data: ({ id: string } & ServerRow)[];
  }>(`/items/${item}/tables/steps/rows?limit=1000`);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return Object.fromEntries(
    read.data.data.map(({ id, values, version, fingerprint }) => [
      id,
      { values, version, fingerprint },
    ]),
  );
}

/** The operations of each row write to `item` sent from `from` on, in order. */
function rowWritesTo(w: World, item: string, from = 0): Operation[][] {
  return w.rowWrites
    .slice(from)
    .filter(({ line }) => line === `POST /items/${item}/tables/steps/rows`)
    .map(({ body }) => (body as { operations: Operation[] }).operations);
}

function byId(operations: Operation[]): Operation[] {
  return [...operations].sort((left, right) =>
    String(left.id).localeCompare(String(right.id)),
  );
}

/** The base a released kept operation names, from the row the restored server held. */
function named(row: ServerRow | undefined): Operation {
  return row === undefined
    ? { version: 0 }
    : { version: row.version, fingerprint: row.fingerprint };
}

async function batchOf(device: CliDevice, id: string): Promise<string> {
  const write = (await queue(device)).find((one) => one.id === id);
  const answer = JSON.parse(write?.answer ?? "{}") as { batch?: string };
  expect(answer.batch, `${id} was answered with no batch`).toBeDefined();
  return answer.batch ?? "";
}

/** The earlier rows-only event forces this drain to re-read the rows. */
async function drainAfterRowsEvent(label: string, failRead: boolean) {
  const w = await world(label);
  const row = uuidv7();
  const { type, items } = await steps(w.client(), label, [[put(row, 1)]]);
  const item = items[0] ?? "";
  value(await w.device.hydrate([type], "library"));
  value(await w.device.holdTable(type, "steps"));
  value(await w.device.catchUp());
  // Past what an event carries of values, so its event names the rows alone.
  const note = "x".repeat(1024);
  value(
    await w.device.writeRows(
      item,
      "steps",
      Array.from({ length: 80 }, () => ({
        op: "put",
        id: uuidv7(),
        values: { count: 1, note },
      })),
    ),
  );
  expect(value(await w.device.drain()).answered).toBe(1);
  const later = value(
    await w.device.writeRows(item, "steps", [
      { op: "patch", id: row, values: { note: "later" } },
    ]),
  );
  const read = `GET /items/${item}/tables/steps/rows`;
  const rows = `POST /items/${item}/tables/steps/rows`;
  if (failRead)
    w.answerInstead((method, path) =>
      `${method} ${path}` === read
        ? {
            status: 400,
            body: {
              error: {
                code: "validation_failed",
                message: "the request does not read",
              },
            },
          }
        : undefined,
    );
  const before = w.sent.length;
  const report = value(await w.device.drain());
  const during = w.sent.slice(before);
  expect(during, "the drain's catch-up did not re-read the rows").toContain(
    read,
  );
  return {
    w,
    item,
    row,
    later,
    report,
    sentRows: during.filter((line) => line === rows),
  };
}

describe("table rows a server restored behind lost", () => {
  it(
    "keeps the rows this device wrote and removed since the backup, blocked until released, where the copy had not caught up past them",
    async () => {
      const w = await world("restored-rows-level");
      const [kept, changed, removed] = [uuidv7(), uuidv7(), uuidv7()];
      const { type, items } = await steps(w.client(), "restored-rows-level", [
        [put(kept, 1), put(changed, 2), put(removed, 3)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      const added = uuidv7();
      value(
        await w.device.writeRows(item, "steps", [
          put(changed, 20),
          put(added, 4),
          { op: "delete", id: removed },
        ]),
      );
      expect((await sent(w.device)).answered).toBe(1);

      await w.restore(image);
      expect(await serverSteps(w.client(), item)).toEqual({
        [kept]: 1,
        [changed]: 2,
        [removed]: 3,
      });
      expect(
        expired(await w.device.catchUp()),
        "a copy level with the restored server's log took it as holding the rows",
      ).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());

      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      const written = { [kept]: 1, [changed]: 20, [added]: 4 };
      expect(await copySteps(w.device, item)).toEqual(written);
      const before = w.sent.length;
      value(await w.device.drain());
      expect(
        w.sent.slice(before).filter((line) => line.startsWith("POST /items")),
        "a blocked row write was sent",
      ).toEqual([]);

      const held = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      expect(value(await w.device.release({ reason: "server_restored" }))).toBe(
        1,
      );
      value(await w.device.drain());
      expect(await serverSteps(w.client(), item)).toEqual(written);
      expect(
        (await queue(w.device)).filter((write) => write.verdict === "blocked"),
      ).toEqual([]);
      expect(
        byId(rowWritesTo(w, item, from).flat()),
        "a kept row write did not name the row the restored server held",
      ).toEqual(
        byId([
          { ...put(changed, 20), ...named(held[changed]) },
          { ...put(added, 4), ...named(held[added]) },
          { op: "delete", id: removed, ...named(held[removed]) },
        ]),
      );
    },
    TIMEOUT,
  );

  it(
    "keeps the rows this device wrote since the backup where the restored server has written past the copy's cursor, and nothing of a table it holds as the copy did",
    async () => {
      const w = await world("restored-rows-anchor");
      const [lost, untouched] = [uuidv7(), uuidv7()];
      const { type, items } = await steps(w.client(), "restored-rows-anchor", [
        [put(lost, 1)],
        [put(untouched, 1)],
      ]);
      const [written, whole] = [items[0] ?? "", items[1] ?? ""];
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(written, "steps", [put(lost, 10)]));
      await sent(w.device);
      value(await w.device.catchUp());

      await w.restore(image);
      await note(w.client(), "written after the restore");
      await note(w.client(), "and again");
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());

      expect(
        await keptBlocked(w.device),
        "the rows the restored server lost were not kept, or a table it holds as the copy did kept a write",
      ).toEqual([["write_rows", written]]);
      expect(await copySteps(w.device, written)).toEqual({ [lost]: 10 });
      expect(await copySteps(w.device, whole)).toEqual({ [untouched]: 1 });

      const held = await serverRows(w.client(), written);
      const from = w.rowWrites.length;
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await serverSteps(w.client(), written)).toEqual({ [lost]: 10 });
      expect(rowWritesTo(w, written, from)).toEqual([
        [{ ...put(lost, 10), ...named(held[lost]) }],
      ]);
    },
    TIMEOUT,
  );

  it(
    "sends a row write queued before the restore once the kept rows are withdrawn, refusing none of it",
    async () => {
      const w = await world("restored-rows-withdrawn");
      const row = uuidv7();
      const { type, items } = await steps(
        w.client(),
        "restored-rows-withdrawn",
        [[put(row, 1)]],
      );
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(item, "steps", [put(row, 2)]));
      await sent(w.device);
      const later = value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: row, values: { note: "later" } },
        ]),
      );

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      const [kept] = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      expect(kept, "no row write was kept").toBeDefined();
      expect(
        (await queue(w.device)).find((write) => write.id === later.id),
      ).toMatchObject({ follows: kept?.id, verdict: null });
      const held = w.sent.length;
      value(await w.device.drain());
      expect(
        w.sent
          .slice(held)
          .filter((line) => line === `POST /items/${item}/tables/steps/rows`),
        "the later write went ahead of the kept one",
      ).toEqual([]);

      value(await w.device.withdraw(kept?.id));
      value(await w.device.drain());
      expect(
        (await queue(w.device)).find((write) => write.id === later.id),
      ).toMatchObject({ verdict: "accepted" });
      const read = await w.client().rawRequest<{
        data: { id: string; values: Record<string, unknown> }[];
      }>(`/items/${item}/tables/steps/rows?limit=1000`);
      expect(read.data.data.find((one) => one.id === row)?.values).toEqual({
        count: 1,
        note: "later",
      });
    },
    TIMEOUT,
  );

  it(
    "holds a row write queued before the restore until the rows set aside are compared, so the values the restored server lost in the row's other columns are kept",
    async () => {
      const w = await world("restored-rows-held-back");
      const row = uuidv7();
      const { type, items } = await steps(
        w.client(),
        "restored-rows-held-back",
        [[put(row, 1)]],
      );
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(item, "steps", [put(row, 2)]));
      await sent(w.device);
      const later = value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: row, values: { note: "later" } },
        ]),
      );

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      const before = w.sent.length;
      value(await w.device.drain());
      expect(
        w.sent
          .slice(before)
          .filter((line) => line === `POST /items/${item}/tables/steps/rows`),
        "a row write was sent before the rows set aside were compared",
      ).toEqual([]);
      value(await w.device.fillTables());

      const [kept] = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      expect(kept, "no row write was kept").toBeDefined();
      expect(
        (await queue(w.device)).find((write) => write.id === later.id)?.follows,
      ).toBe(kept?.id);
      const held = w.sent.length;
      value(await w.device.drain());
      expect(
        w.sent
          .slice(held)
          .filter((line) => line === `POST /items/${item}/tables/steps/rows`),
        "the later write went ahead of the kept one",
      ).toEqual([]);

      const restored = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      expect(value(await w.device.release({ reason: "server_restored" }))).toBe(
        1,
      );
      value(await w.device.drain());
      const read = await w.client().rawRequest<{
        data: { id: string; values: Record<string, unknown> }[];
      }>(`/items/${item}/tables/steps/rows?limit=1000`);
      expect(read.data.data.find((one) => one.id === row)?.values).toEqual({
        count: 2,
        note: "later",
      });
      expect(
        rowWritesTo(w, item, from),
        "the kept write did not name the row inspected, or the later one named a base",
      ).toEqual([
        [{ ...put(row, 2), ...named(restored[row]) }],
        [{ op: "patch", id: row, values: { note: "later" } }],
      ]);
      expect(
        (await queue(w.device)).find((write) => write.id === later.id),
      ).toMatchObject({ verdict: "accepted" });
    },
    TIMEOUT,
  );

  it(
    "keeps the queue number of a row write queued before the restore when the kept rows go ahead of it, and numbers the kept write above it",
    async () => {
      const w = await world("restored-rows-numbered");
      const row = uuidv7();
      const { type, items } = await steps(
        w.client(),
        "restored-rows-numbered",
        [[put(row, 1)]],
      );
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(item, "steps", [put(row, 2)]));
      await sent(w.device);
      const later = value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: row, values: { note: "later" } },
        ]),
      );

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.drain());
      value(await w.device.fillTables());

      const queued = await queue(w.device);
      const kept = queued.find((write) => write.reason === "server_restored");
      const waiting = queued.find((write) => write.id === later.id);
      expect(kept, "no row write was kept").toBeDefined();
      expect(
        queued.indexOf(kept as QueuedWrite),
        "the kept write is not listed ahead of the write queued before it",
      ).toBeLessThan(queued.indexOf(waiting as QueuedWrite));
      expect(
        waiting?.seq,
        "the write queued before the restore lost the number it was given",
      ).toBe(later.seq);
      expect(kept?.seq).toBeGreaterThan(later.seq);
      expect(kept?.answered_after_seq ?? 0).toBeGreaterThanOrEqual(
        kept?.seq ?? Infinity,
      );

      const next = value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: row, values: { note: "next" } },
        ]),
      );
      expect(next.seq).toBeGreaterThan(kept?.seq ?? Infinity);
    },
    TIMEOUT,
  );

  it(
    "sends no row write a drain judged ready before its own catch-up set the table's rows aside",
    async () => {
      // The witness: with the re-read answered, the same drain sends the write.
      const sent = await drainAfterRowsEvent("rows-sent-mid-drain", false);
      expect(
        sent.sentRows,
        "the drain did not send the row write",
      ).toHaveLength(1);
      expect(
        (await queue(sent.w.device)).find(
          (write) => write.id === sent.later.id,
        ),
      ).toMatchObject({ verdict: "accepted" });

      const { w, item, row, later, report, sentRows } =
        await drainAfterRowsEvent("rows-held-mid-drain", true);
      expect(
        sentRows,
        "a row write went out after the drain's catch-up set its table's rows aside",
      ).toEqual([]);
      expect(report).toMatchObject({
        held: 1,
        stopped: null,
        unavailable: null,
      });
      expect(
        (await queue(w.device)).find((write) => write.id === later.id),
      ).toMatchObject({
        verdict: "blocked",
        reason: "awaiting_dependency",
        batched_with: null,
      });
      expect(value(await w.device.unsent()).map((write) => write.id)).toContain(
        later.id,
      );

      w.answerInstead(() => undefined);
      value(await w.device.fillTables());
      value(await w.device.drain());
      expect(
        (await queue(w.device)).find((write) => write.id === later.id),
      ).toMatchObject({ verdict: "accepted" });
      const held = await w.client().rawRequest<{
        data: { id: string; values: Record<string, unknown> }[];
      }>(`/items/${item}/tables/steps/rows?limit=1000`);
      expect(held.data.data.find((one) => one.id === row)?.values).toEqual({
        count: 1,
        note: "later",
      });
    },
    // Two servers of its own: the witness's and the held case's.
    TIMEOUT * 2,
  );

  it(
    "sets aside a row write whose rows the restored server answers 400 validation_failed, and reads them no more",
    async () => {
      const w = await world("restored-rows-unreadable");
      const row = uuidv7();
      const { type, items } = await steps(
        w.client(),
        "restored-rows-unreadable",
        [[put(row, 1)]],
      );
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(item, "steps", [put(row, 2)]));
      await sent(w.device);

      await w.restore(image);
      const read = `GET /items/${item}/tables/steps/rows`;
      const reads = (): number => w.sent.filter((line) => line === read).length;
      w.answerInstead((method, path) =>
        `${method} ${path}` === read
          ? {
              status: 400,
              body: {
                error: {
                  code: "validation_failed",
                  message: "the request does not read",
                },
              },
            }
          : undefined,
      );
      const before = reads();
      expect(
        expired(await w.device.catchUp()),
        "an answer about one table's rows ended the catch-up",
      ).toBe("caught up");
      // The witness: the check read the rows the write changed.
      expect(reads()).toBeGreaterThan(before);
      const checked = reads();
      expect(expired(await w.device.catchUp())).toBe("caught up");
      expect(reads(), "the device read again rows it had set aside").toBe(
        checked,
      );
    },
    TIMEOUT,
  );

  it(
    "releases the final outcome of each row this device wrote since the backup, an undo among its writes, on the row the restored server holds",
    async () => {
      const w = await world("restored-rows-final");
      const [a, b, e, f, g] = [
        uuidv7(),
        uuidv7(),
        uuidv7(),
        uuidv7(),
        uuidv7(),
      ];
      const { type, items } = await steps(w.client(), "restored-rows-final", [
        [put(a, 1), put(b, 2), put(e, 3), put(g, 1)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      // Drained one by one, so each undo names a batch of its own write alone.
      const wrote = async (operations: Operation[]): Promise<string> => {
        const queued = value(
          await w.device.writeRows(item, "steps", operations),
        );
        expect(value(await w.device.drain()).answered).toBe(1);
        return queued.id;
      };
      const backedUp = await wrote([
        { op: "patch", id: g, values: { count: 70 } },
      ]);
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.undoRows(
          item,
          "steps",
          await batchOf(w.device, backedUp),
        ),
      );
      expect(value(await w.device.drain()).answered).toBe(1);
      await wrote([
        { op: "patch", id: a, values: { note: "one" } },
        { op: "patch", id: b, values: { note: "gone" } },
      ]);
      await wrote([put(a, 10)]);
      await wrote([
        { op: "patch", id: a, values: { note: "two" } },
        { op: "delete", id: b },
      ]);
      const patched = await wrote([
        { op: "patch", id: e, values: { count: 30 } },
      ]);
      value(
        await w.device.undoRows(
          item,
          "steps",
          await batchOf(w.device, patched),
        ),
      );
      expect(value(await w.device.drain()).answered).toBe(1);
      const made = await wrote([put(f, 6)]);
      value(
        await w.device.undoRows(item, "steps", await batchOf(w.device, made)),
      );
      expect(value(await w.device.drain()).answered).toBe(1);
      value(await w.device.forget());

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());

      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      expect(await copySteps(w.device, item)).toEqual({
        [a]: 10,
        [e]: 3,
        [g]: 1,
      });
      const held = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      expect(value(await w.device.release({ reason: "server_restored" }))).toBe(
        1,
      );
      value(await w.device.drain());
      // The rows the undos put back as the backup held them keep nothing; the same comparison keeps a, b and the undo the backup lacks.
      expect(rowWritesTo(w, item, from)).toEqual([
        byId([
          {
            op: "put",
            id: a,
            values: { count: 10, note: "two" },
            ...named(held[a]),
          },
          { op: "delete", id: b, ...named(held[b]) },
          { op: "put", id: g, values: { count: 1 }, ...named(held[g]) },
        ]),
      ]);
      const now = await serverRows(w.client(), item);
      expect(
        Object.fromEntries(
          Object.entries(now).map(([id, row]) => [id, row.values]),
        ),
      ).toEqual({
        [a]: { count: 10, note: "two" },
        [e]: { count: 3 },
        [g]: { count: 1 },
      });
    },
    TIMEOUT,
  );

  it(
    "keeps a released patch blocked where another writer deleted the row since, then puts the whole row back naming it absent",
    async () => {
      const w = await world("restored-rows-gone");
      const row = uuidv7();
      const { type, items } = await steps(w.client(), "restored-rows-gone", [
        [put(row, 1)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: row, values: { note: "mine" } },
        ]),
      );
      await sent(w.device);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      const held = await serverRows(w.client(), item);
      const removed = await w.client().writeRows(item, "steps", {
        operations: [{ op: "delete", id: row }],
      });
      expect(removed.status, JSON.stringify(removed.error)).toBe(200);

      const from = w.rowWrites.length;
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(rowWritesTo(w, item, from)).toEqual([
        [
          {
            op: "patch",
            id: row,
            values: { note: "mine" },
            ...named(held[row]),
          },
        ],
      ]);
      expect(
        await keptBlocked(w.device),
        "a patch of a row gone since was not kept for the person",
      ).toEqual([["write_rows", item]]);

      const again = w.rowWrites.length;
      expect(
        value(await w.device.release({ reason: "server_restored" })),
        "a row recorded absent was taken as another writer's change",
      ).toBe(1);
      value(await w.device.drain());
      expect(rowWritesTo(w, item, again)).toEqual([
        [
          {
            op: "put",
            id: row,
            values: { count: 1, note: "mine" },
            version: 0,
          },
        ],
      ]);
      expect((await serverRows(w.client(), item))[row]?.values).toEqual({
        count: 1,
        note: "mine",
      });
    },
    TIMEOUT,
  );

  it(
    "keeps a released row write blocked on the row another writer changed since, and sends it again on that row only when released alone",
    async () => {
      const w = await world("restored-rows-changed");
      const row = uuidv7();
      const { type, items } = await steps(w.client(), "restored-rows-changed", [
        [put(row, 1)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(item, "steps", [put(row, 2)]));
      await sent(w.device);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      const [kept] = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      expect(kept, "no row write was kept").toBeDefined();
      const restored = await serverRows(w.client(), item);
      const theirs = await w.client().writeRows(item, "steps", {
        operations: [{ op: "patch", id: row, values: { count: 5 } }],
      });
      expect(theirs.status, JSON.stringify(theirs.error)).toBe(200);
      const changed = await serverRows(w.client(), item);

      const from = w.rowWrites.length;
      expect(value(await w.device.release({ reason: "server_restored" }))).toBe(
        1,
      );
      value(await w.device.drain());
      expect(rowWritesTo(w, item, from)).toEqual([
        [{ ...put(row, 2), ...named(restored[row]) }],
      ]);
      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);

      const between = w.rowWrites.length;
      expect(
        value(await w.device.release({ reason: "server_restored" })),
        "a release of every blocked write took a write over another writer's change",
      ).toBe(0);
      value(await w.device.drain());
      expect(rowWritesTo(w, item, between)).toEqual([]);

      expect(value(await w.device.release({ id: kept?.id ?? "" }))).toBe(1);
      value(await w.device.drain());
      const sends = w.rowWrites.slice(from);
      expect(rowWritesTo(w, item, between)).toEqual([
        [{ ...put(row, 2), ...named(changed[row]) }],
      ]);
      expect(
        sends[1]?.key,
        "a write the server refused under its key went again under it",
      ).not.toBe(sends[0]?.key);
      expect((await serverRows(w.client(), item))[row]?.values).toEqual({
        count: 2,
      });
    },
    TIMEOUT,
  );

  it(
    "keeps the column an earlier write set that the restored server lacks after it answers a later write to the row sent before the restore",
    async () => {
      const w = await world("restored-rows-later-answer");
      const row = uuidv7();
      const { type, items } = await steps(
        w.client(),
        "restored-rows-later-answer",
        [[put(row, 1)]],
      );
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: row, values: { count: 10 } },
        ]),
      );
      await sent(w.device);
      value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: row, values: { note: "x" } },
        ]),
      );
      const rows = `/items/${item}/tables/steps/rows`;
      w.loseAnswers((method, path) => method === "POST" && path === rows);
      value(await w.device.drain());
      w.loseAnswers(() => false);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      // The patch whose answer was lost goes again, and the restored server takes it onto the backup's row.
      await sent(w.device);
      expect((await serverRows(w.client(), item))[row]?.values).toEqual({
        count: 1,
        note: "x",
      });
      value(await w.device.fillTables());

      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      const held = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(rowWritesTo(w, item, from)).toEqual([
        [
          {
            op: "patch",
            id: row,
            values: { count: 10, note: "x" },
            ...named(held[row]),
          },
        ],
      ]);
      expect((await serverRows(w.client(), item))[row]?.values).toEqual({
        count: 10,
        note: "x",
      });
    },
    TIMEOUT,
  );

  it(
    "puts back a sent row edit the backup lacks before the unsent one queued after it, naming a base only for the first",
    async () => {
      const w = await world("restored-rows-unsent");
      const [row, added] = [uuidv7(), uuidv7()];
      const { type, items } = await steps(w.client(), "restored-rows-unsent", [
        [put(row, 1)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(item, "steps", [put(row, 2)]));
      await sent(w.device);
      value(await w.device.writeRows(item, "steps", [put(added, 7)]));

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      const restored = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(rowWritesTo(w, item, from)).toEqual([
        [{ ...put(row, 2), ...named(restored[row]) }],
        [put(added, 7)],
      ]);
      expect(await serverSteps(w.client(), item)).toEqual({
        [row]: 2,
        [added]: 7,
      });
    },
    TIMEOUT,
  );

  it(
    "puts back a patch and a delete of rows holding a value withheld from the device's key, naming their version and the values it may read, and keeps blocked a row it cannot put back whole",
    async () => {
      const w = await world("restored-rows-withheld");
      const [patched, removed, partial] = [uuidv7(), uuidv7(), uuidv7()];
      const linked = await note(w.client(), "Named");
      const { type, items } = await steps(
        w.client(),
        "restored-rows-withheld",
        [
          [
            { op: "put", id: patched, values: { count: 1, ref: linked.id } },
            { op: "put", id: removed, values: { count: 2, ref: linked.id } },
          ],
        ],
        { ref: { type: "item" } },
      );
      const item = items[0] ?? "";
      const narrow = w.deviceWith(
        await w.keyFor({ [type]: "write" }),
        "restored-rows-withheld-narrow",
      );
      value(await narrow.hydrate([type], "library"));
      value(await narrow.holdTable(type, "steps"));
      value(await narrow.catchUp());
      const image = await w.original.image();
      const later = await w.client().writeRows(item, "steps", {
        operations: [
          { op: "put", id: partial, values: { count: 3, ref: linked.id } },
        ],
      });
      expect(later.status, JSON.stringify(later.error)).toBe(200);
      value(await narrow.catchUp());
      value(
        await narrow.writeRows(item, "steps", [
          { op: "patch", id: patched, values: { count: 10 } },
          { op: "delete", id: removed },
          { op: "patch", id: partial, values: { count: 30 } },
        ]),
      );
      value(await narrow.drain());
      value(await narrow.forget());

      await w.restore(image);
      expect(expired(await narrow.catchUp())).toBe("copy_expired");
      value(await narrow.hydrate([type], "library"));
      value(await narrow.fillTables());
      expect(await keptBlocked(narrow)).toEqual([
        ["write_rows", item],
        ["write_rows", item],
      ]);
      const held = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      value(await narrow.release({ reason: "server_restored" }));
      value(await narrow.drain());
      expect(rowWritesTo(w, item, from)).toEqual([
        byId([
          {
            op: "patch",
            id: patched,
            values: { count: 10 },
            version: held[patched]?.version,
            expect: { count: 1 },
          },
          {
            op: "delete",
            id: removed,
            version: held[removed]?.version,
            expect: { count: 2 },
          },
        ]),
      ]);
      const now = await serverRows(w.client(), item);
      expect(Object.keys(now)).toEqual([patched]);
      expect(now[patched]?.values).toEqual({ count: 10, ref: linked.id });
      // The row the restored server lacks holds a value the key never read, so it is kept, unsent.
      value(await narrow.forget());
      expect(await keptBlocked(narrow)).toEqual([["write_rows", item]]);
      expect(await copySteps(narrow, item)).toEqual({
        [patched]: 10,
        [partial]: 30,
      });
    },
    TIMEOUT,
  );

  it(
    "sends the other rows of a kept write once a partly readable row in it is found gone, keeping that row blocked in a write of its own",
    async () => {
      const w = await world("restored-rows-partial-gone");
      const [partly, whole] = [uuidv7(), uuidv7()];
      const linked = await note(w.client(), "Named");
      const { type, items } = await steps(
        w.client(),
        "restored-rows-partial-gone",
        [
          [
            { op: "put", id: partly, values: { count: 1, ref: linked.id } },
            put(whole, 2),
          ],
        ],
        { ref: { type: "item" } },
      );
      const item = items[0] ?? "";
      const narrow = w.deviceWith(
        await w.keyFor({ [type]: "write" }),
        "restored-rows-partial-gone-narrow",
      );
      value(await narrow.hydrate([type], "library"));
      value(await narrow.holdTable(type, "steps"));
      value(await narrow.catchUp());
      const image = await w.original.image();
      value(
        await narrow.writeRows(item, "steps", [
          { op: "patch", id: partly, values: { count: 10 } },
          { op: "patch", id: whole, values: { count: 20 } },
        ]),
      );
      value(await narrow.drain());
      value(await narrow.forget());

      await w.restore(image);
      expect(expired(await narrow.catchUp())).toBe("copy_expired");
      value(await narrow.hydrate([type], "library"));
      value(await narrow.fillTables());
      expect(await keptBlocked(narrow)).toEqual([["write_rows", item]]);
      const gone = await w.client().writeRows(item, "steps", {
        operations: [{ op: "delete", id: partly }],
      });
      expect(gone.status, JSON.stringify(gone.error)).toBe(200);

      value(await narrow.release({ reason: "server_restored" }));
      value(await narrow.drain());
      expect(await keptBlocked(narrow)).toEqual([
        ["write_rows", item],
        ["write_rows", item],
      ]);
      const held = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      expect(value(await narrow.release({ reason: "server_restored" }))).toBe(
        2,
      );
      value(await narrow.drain());
      expect(rowWritesTo(w, item, from)).toEqual([
        [
          {
            op: "patch",
            id: whole,
            values: { count: 20 },
            ...named(held[whole]),
          },
        ],
      ]);
      expect(await serverSteps(w.client(), item)).toEqual({ [whole]: 20 });
      value(await narrow.forget());
      expect(await keptBlocked(narrow)).toEqual([["write_rows", item]]);
      expect(await copySteps(narrow, item)).toEqual({
        [partly]: 10,
        [whole]: 20,
      });
    },
    TIMEOUT,
  );
});

describe("a write queued before the device kept fingerprints", () => {
  it(
    "sends a write queued before the upgrade naming the fingerprint the copy holds, and keeps blocked one whose base the copy has moved past until a release decides it from a read",
    async () => {
      const w = await world("unproven-upgrade");
      const [proven, moved] = [
        await note(w.client(), "proven base"),
        await note(w.client(), "moved base"),
      ];
      value(await w.device.hydrate(["core.note"], "library"));
      value(await w.device.catchUp());
      for (const { id, version } of [proven, moved])
        value(
          await w.device.update(id, {
            properties: { title: `mine on ${id}` },
            version,
          }),
        );
      const theirs = await w.client().updateItem(moved.id, {
        properties: { title: "theirs" },
        version: moved.version,
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      value(await w.device.catchUp());
      asStoreBeforeFingerprints(w.device.store);

      const queued = await queue(w.device);
      const of = (id: string) => queued.find((write) => write.item_id === id);
      expect(
        [of(moved.id)?.verdict, of(moved.id)?.reason],
        "an edit whose base the copy no longer holds was left to go with no fingerprint",
      ).toEqual(["blocked", "server_restored"]);
      // The witness: an edit whose base the copy holds drains, naming its fingerprint.
      expect(of(proven.id)?.verdict).toBeNull();
      const from = w.writes.length;
      value(await w.device.drain());
      const patches = w.writes
        .slice(from)
        .filter((write) => write.line.startsWith("PATCH /items/"));
      expect(patches.map((write) => write.line)).toEqual([
        `PATCH /items/${proven.id}`,
      ]);
      expect(await title(w.client(), proven.id)).toBe(`mine on ${proven.id}`);
      expect(patches[0]?.body.fingerprint).toBeTypeOf("string");
      expect(await title(w.client(), moved.id)).toBe("theirs");

      value(await w.device.release({ id: of(moved.id)?.id ?? "" }));
      value(await w.device.drain());
      expect(
        w.writes
          .slice(from)
          .filter((write) => write.line === `PATCH /items/${moved.id}`),
        "an edit whose base no read proves was laid on another writer's text",
      ).toEqual([]);
      const copy = w.writes
        .slice(from)
        .find((write) => write.line === "POST /items");
      expect(copy?.body.conflicted_copy_of).toBe(moved.id);
      expect(await title(w.client(), moved.id)).toBe("theirs");
      expect(
        await title(w.client(), String(copy?.body.id)),
        "the conflicted copy does not carry the edit",
      ).toBe(`mine on ${moved.id}`);
    },
    TIMEOUT,
  );
});

describe("a server that was not restored", () => {
  it(
    "reads no item again after this device trashed it and another client took it out of the bin",
    async () => {
      const w = await world("not-restored-trash");
      const held = await note(w.client(), "trashed here, restored there");
      value(await w.device.catchUp());
      value(await w.device.deleteItem(held.id));
      await sent(w.device);
      const restored = await w.client().restoreItem(held.id);
      expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
      // The witness: the log of requests holds the device's reads of the item.
      expect(w.sent).toContain(`GET /items/${held.id}`);

      const before = w.sent.length;
      expect(
        expired(await w.device.catchUp()),
        "a trash undone elsewhere was taken as a removal the server lost",
      ).toBe("caught up");
      expect(value(await w.device.get(held.id)).state).toBe("active");
      expect(
        w.sent.slice(before).filter((line) => line.startsWith("GET /items/")),
        "the stream showed the trash, yet the device read the item again",
      ).toEqual([]);
    },
    TIMEOUT,
  );
});

describe("a server restored behind nothing this device holds", () => {
  it(
    "clears and fills as before where the copy holds nothing the restored server lacks",
    async () => {
      const w = await world("restored-nothing-lost");
      const kept = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      // Made and purged after the copy was taken: the device takes both, so
      // its cursor is past the restored log's head and it holds nothing the
      // restored server lacks.
      const gone = await note(w.client(), "made and purged");
      expect((await w.client().deleteItem(gone.id)).ok).toBe(true);
      expect((await w.client().purgeItem(gone.id)).ok).toBe(true);
      value(await w.device.catchUp());

      await w.restore(image);
      expect(
        expired(await w.device.catchUp()),
        "the restore was not seen, so nothing was compared",
      ).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await queue(w.device)).toEqual([]);
      expect(value(await w.device.list()).map((item) => item.id)).toEqual([
        kept.id,
      ]);
    },
    TIMEOUT,
  );
});

describe("an archive restore and a backup restore", () => {
  it(
    "keeps newer work through an archive restore and a backup restore, expiring nothing",
    async () => {
      const folder = tempFolder("marfa-restored-backups-");
      const w = await world("restored-additive", {
        MARFA_OBJECT_STORE_BUCKET: "",
        MARFA_BACKUP_PATH: folder,
        MARFA_BACKUP_INTERVAL_SECONDS: "0",
      });
      const owner = ownerOf(w.original);
      value(await w.device.catchUp());
      const archive = await w.client().exportArchive();
      expect(archive.ok, JSON.stringify(archive.error)).toBe(true);
      const backup = await owner.runBackup();
      expect(backup.ok, JSON.stringify(backup.error)).toBe(true);

      const first = await made(w.device, "made after the archive");
      value(await w.device.drain());
      value(await w.device.catchUp());
      const restored = await owner.restoreArchive(archive.data);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(expired(await w.device.catchUp())).toBe("caught up");

      const second = await made(w.device, "made after the backup");
      value(await w.device.drain());
      const fromBackup = await owner.restoreBackup(
        backup.data.backup.instance_id,
        backup.data.backup.name,
      );
      expect(fromBackup.status, JSON.stringify(fromBackup.error)).toBe(200);
      expect(expired(await w.device.catchUp())).toBe("caught up");

      expect(
        (await queue(w.device)).filter(
          (write) => write.reason === "server_restored",
        ),
      ).toEqual([]);
      expect(await title(w.client(), first)).toBe("made after the archive");
      expect(await title(w.client(), second)).toBe("made after the backup");
    },
    TIMEOUT,
  );
});
