import { randomUUID } from "node:crypto";
import { request as httpRequest } from "node:http";
import { v7 as uuidv7 } from "uuid";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { cleanup, createTestContext, trackItem } from "../../utils/setup.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  connect,
  issuerOrigin,
  registerApp,
  signIn,
} from "../../utils/signed-in.js";
import { connectorFor } from "../../utils/registered-connector.js";
import { publishedOperations } from "../../utils/openapi.js";

const HEADER = "X-Marfa-Instance-Id";
const OTHER = "019537a0-7b80-7000-8000-0000000000ff";

let ctx: TestContext;
let client: MarfaClient;
let apiUrl: string;
let apiKey: string;
let own: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "instance-header",
  ));
  const root = await fetch(`${apiUrl}/`, {
    headers: { Accept: "application/json" },
  });
  own = ((await root.json()) as { instance_id: string }).instance_id;
  expect(own).not.toBe(OTHER);
});

afterAll(async () => {
  await cleanup(ctx);
});

function send(
  path: string,
  init: {
    method?: string;
    body?: unknown;
    headers?: Record<string, string>;
    credential?: boolean;
  } = {},
): Promise<Response> {
  return fetch(`${apiUrl}${path}`, {
    method: init.method ?? "POST",
    headers: {
      "Content-Type": "application/json",
      ...(init.credential === false
        ? {}
        : { Authorization: `Bearer ${apiKey}` }),
      ...init.headers,
    },
    body: init.body === undefined ? undefined : JSON.stringify(init.body),
  });
}

async function codeOf(res: Response): Promise<string | undefined> {
  return ((await res.clone().json()) as { error?: { code?: string } }).error
    ?.code;
}

function note(body: string) {
  return { type: "core.note", source: ctx.source, properties: { body } };
}

async function held(body: string): Promise<number> {
  const listed = await client.listItems({
    type: "core.note",
    source: ctx.source,
    limit: 200,
  });
  expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
  return listed.data.data.filter(
    (row) => (row.properties as { body?: string }).body === body,
  ).length;
}

async function created(res: Response): Promise<string> {
  expect(res.status).toBe(201);
  const id = ((await res.clone().json()) as { item: { id: string } }).item.id;
  trackItem(ctx, id);
  return id;
}

describe("a write that names an instance", () => {
  it("takes a write naming this instance, and refuses one naming another 409 instance_changed without writing it", async () => {
    const body = `named ${ctx.runId}`;
    await created(
      await send("/items", { body: note(body), headers: { [HEADER]: own } }),
    );
    expect(await held(body)).toBe(1);

    const elsewhere = `elsewhere ${ctx.runId}`;
    const refused = await send("/items", {
      body: note(elsewhere),
      headers: { [HEADER]: OTHER },
    });
    expect(refused.status).toBe(409);
    expect(await codeOf(refused)).toBe("instance_changed");
    expect(refused.headers.get("X-Error-Code")).toBe("instance_changed");
    expect(await held(elsewhere), "a refused write was written").toBe(0);

    // The witness: the same write naming no instance is taken.
    await created(await send("/items", { body: note(elsewhere) }));
    expect(await held(elsewhere)).toBe(1);
  });

  it("refuses an empty, repeated, uppercase or malformed instance id 400 validation_error", async () => {
    for (const value of [
      "",
      "not-an-instance",
      own.toUpperCase(),
      randomUUID(),
      `${own}, ${own}`,
    ]) {
      const res = await send("/items", {
        body: note(`malformed ${ctx.runId}`),
        headers: { [HEADER]: value },
      });
      expect(res.status, JSON.stringify(value)).toBe(400);
      expect(await codeOf(res), value).toBe("validation_error");
    }
    expect(await held(`malformed ${ctx.runId}`)).toBe(0);
  });

  it("answers 401 before it judges the header, and judges it before the body's depth and text and the write's own refusals", async () => {
    for (const value of [OTHER, "not-an-instance"]) {
      const res = await send("/items", {
        body: note("no credential"),
        headers: { [HEADER]: value },
        credential: false,
      });
      expect(res.status, value).toBe(401);
      expect(await codeOf(res), value).toBe("unauthorized");
    }

    const shapeless = await send("/items", {
      body: { properties: { body: "no type" } },
      headers: { [HEADER]: OTHER },
    });
    expect(await codeOf(shapeless)).toBe("instance_changed");
    const missing = await send(`/items/${uuidv7()}`, {
      method: "PATCH",
      body: { properties: { body: "nowhere" }, version: 1 },
      headers: { [HEADER]: OTHER },
    });
    expect(await codeOf(missing)).toBe("instance_changed");
    const malformed = await send("/items", {
      body: { properties: { body: "no type" } },
      headers: { [HEADER]: "not-an-instance" },
    });
    expect(malformed.status).toBe(400);
    expect(await codeOf(malformed)).toBe("validation_error");

    // A body nested past 64 levels: another instance first, a missing
    // credential before the depth.
    let deep: unknown = "x";
    for (let level = 0; level < 70; level++) deep = [deep];
    const nested = { type: "core.note", properties: { body: "deep", deep } };
    const deepElsewhere = await send("/items", {
      body: nested,
      headers: { [HEADER]: OTHER },
    });
    expect(deepElsewhere.status).toBe(409);
    expect(await codeOf(deepElsewhere)).toBe("instance_changed");
    for (const [headers, credential] of [
      [{ [HEADER]: own }, true],
      [{ [HEADER]: OTHER }, false],
    ] as const) {
      const res = await send("/items", { body: nested, headers, credential });
      expect(res.status, JSON.stringify({ credential })).toBe(
        credential ? 400 : 401,
      );
      expect(await codeOf(res)).toBe(
        credential ? "validation_error" : "unauthorized",
      );
    }

    const lone = { type: "core.note", properties: { body: "lone \ud83d" } };
    const loneElsewhere = await send("/items", {
      body: lone,
      headers: { [HEADER]: OTHER },
    });
    expect(loneElsewhere.status).toBe(409);
    expect(await codeOf(loneElsewhere)).toBe("instance_changed");
    for (const [headers, credential] of [
      [{ [HEADER]: own }, true],
      [{ [HEADER]: OTHER }, false],
    ] as const) {
      const res = await send("/items", { body: lone, headers, credential });
      expect(res.status, JSON.stringify({ credential })).toBe(
        credential ? 400 : 401,
      );
      expect(await codeOf(res)).toBe(
        credential ? "validation_error" : "unauthorized",
      );
    }

    // The witnesses: without the header each is refused for itself.
    expect(
      (await send("/items", { body: { properties: { body: "no type" } } }))
        .status,
    ).toBe(400);
    const plainMissing = await send(`/items/${uuidv7()}`, {
      method: "PATCH",
      body: { properties: { body: "nowhere" }, version: 1 },
    });
    expect(plainMissing.status).toBe(404);
  });

  it("keeps no refusal under an Idempotency-Key, and replays the first answer whatever instance the repeat names", async () => {
    const key = `instance-header-${randomUUID()}`;
    const body = note(`keyed ${key}`);
    const refused = await send("/items", {
      body,
      headers: { "Idempotency-Key": key, [HEADER]: OTHER },
    });
    expect(refused.status).toBe(409);
    expect(await codeOf(refused)).toBe("instance_changed");

    const first = await send("/items", {
      body,
      headers: { "Idempotency-Key": key, [HEADER]: own },
    });
    await created(first);
    expect(
      first.headers.get("Idempotency-Replayed"),
      "the refusal was kept under the key",
    ).toBeNull();
    const written = await first.json();

    const again = await send("/items", {
      body,
      headers: { "Idempotency-Key": key },
    });
    expect(again.status).toBe(201);
    expect(again.headers.get("Idempotency-Replayed")).toBe("true");
    expect(await again.json()).toEqual(written);

    const elsewhere = await send("/items", {
      body,
      headers: { "Idempotency-Key": key, [HEADER]: OTHER },
    });
    expect(elsewhere.status, "the recorded answer was replayed").toBe(409);
    expect(await codeOf(elsewhere)).toBe("instance_changed");
    expect(elsewhere.headers.get("Idempotency-Replayed")).toBeNull();
    expect(await held(`keyed ${key}`)).toBe(1);
  });

  it("refuses another instance on POST /items/bulk-get and POST /items/lookup", async () => {
    const bulkGet = await send("/items/bulk-get", {
      body: { ids: [uuidv7()] },
      headers: { [HEADER]: OTHER },
    });
    expect(bulkGet.status).toBe(409);
    expect(await codeOf(bulkGet)).toBe("instance_changed");
    const lookup = await send("/items/lookup", {
      body: { type: "core.note", ids: [uuidv7()] },
      headers: { [HEADER]: OTHER },
    });
    expect(lookup.status).toBe(409);
    expect(await codeOf(lookup)).toBe("instance_changed");

    // The witnesses: the same reads naming this instance are answered.
    for (const [path, read] of [
      ["/items/bulk-get", { ids: [uuidv7()] }],
      ["/items/lookup", { type: "core.note", ids: [uuidv7()] }],
    ] as const) {
      const res = await send(path, { body: read, headers: { [HEADER]: own } });
      expect(res.status, path).toBe(200);
    }
  });

  it("refuses a count naming another instance 409 instance_changed, answering no count", async () => {
    const counted = { ids: [uuidv7()], backref: "parent-of" };
    const refused = await send("/items/counts", {
      body: counted,
      headers: { [HEADER]: OTHER },
    });
    expect(refused.status).toBe(409);
    const body = (await refused.json()) as {
      error?: { code?: string };
      counts?: unknown;
    };
    expect(body.error?.code).toBe("instance_changed");
    expect(body).not.toHaveProperty("counts");

    // The witness: the same count naming this instance is answered.
    const answered = await send("/items/counts", {
      body: counted,
      headers: { [HEADER]: own },
    });
    expect(answered.status).toBe(200);
    expect(await answered.json()).toHaveProperty("counts");
  });

  it("refuses another instance on a conditional read before it judges the read's reach", async () => {
    const read = { ids: [uuidv7()] };
    for (const reach of ["not-a-reach", "0".repeat(64)]) {
      const res = await send("/items/bulk-get", {
        body: read,
        headers: { [HEADER]: OTHER, "X-Marfa-Reach": reach },
      });
      expect(res.status, reach).toBe(409);
      expect(await codeOf(res), reach).toBe("instance_changed");
    }
    // The witness: naming this instance, the malformed reach is the refusal.
    const own400 = await send("/items/bulk-get", {
      body: read,
      headers: { [HEADER]: own, "X-Marfa-Reach": "not-a-reach" },
    });
    expect(own400.status).toBe(400);
    expect(await codeOf(own400)).toBe("validation_error");
  });

  it("refuses another instance on every write operation the document publishes outside /auth and /oauth", async () => {
    const writes = (await publishedOperations()).filter(
      (op) =>
        op.method !== "GET" &&
        op.method !== "HEAD" &&
        !/^\/(auth|oauth)(\/|$)/.test(op.path),
    );
    // The positive control: an empty walk would pass the loop below.
    expect(writes.length).toBeGreaterThan(50);
    const missed: string[] = [];
    for (const op of writes) {
      const path = op.path.replace(/\{[^}]+\}/g, uuidv7());
      const res = await send(path, {
        method: op.method,
        body: {},
        headers: { [HEADER]: OTHER },
      });
      if (res.status !== 409 || (await codeOf(res)) !== "instance_changed")
        missed.push(`${op.method} ${op.path} answered ${String(res.status)}`);
    }
    expect(missed).toEqual([]);
  });

  it("answers a GET, a request under /auth or /oauth and an inbound delivery as it answers one without the header", async () => {
    for (const value of [OTHER, "not-an-instance"]) {
      const read = await fetch(
        `${apiUrl}/items?type=core.note&source=${encodeURIComponent(ctx.source)}`,
        { headers: { Authorization: `Bearer ${apiKey}`, [HEADER]: value } },
      );
      expect(read.status, value).toBe(200);
    }

    const register = (headers: Record<string, string>) =>
      fetch(`${apiUrl}/oauth/register`, {
        method: "POST",
        headers: { "Content-Type": "application/json", ...headers },
        body: JSON.stringify({ redirect_uris: ["not a uri"] }),
      });
    const plain = await register({});
    const named = await register({ [HEADER]: OTHER });
    expect(named.status).toBe(plain.status);
    expect(named.headers.get("X-Error-Code")).not.toBe("instance_changed");

    const listed = (headers: Record<string, string>) =>
      fetch(`${apiUrl}/grants`, {
        headers: { Authorization: `Bearer ${apiKey}`, ...headers },
      });
    const plainList = await listed({});
    const namedList = await listed({ [HEADER]: OTHER });
    expect(namedList.status).toBe(plainList.status);
    expect(namedList.headers.get("X-Error-Code")).not.toBe("instance_changed");

    const sender = await connectorFor(ctx, "inbound");
    const endpoint = await sender.client.createInboundEndpoint(sender.id, {});
    expect(endpoint.status).toBe(201);
    const delivered = await deliver(endpoint.data.path, [HEADER, OTHER]);
    expect(delivered, "an inbound delivery naming another instance").toBe(202);
    // The witness: the same address takes a delivery naming nothing.
    expect(await deliver(endpoint.data.path, [])).toBe(202);
  });
});

function deliver(path: string, headers: string[]): Promise<number> {
  const url = new URL(path, apiUrl);
  const bytes = Buffer.from(JSON.stringify({ event: "ping" }));
  return new Promise((resolve, reject) => {
    const req = httpRequest(
      {
        method: "POST",
        hostname: url.hostname,
        port: url.port,
        path: url.pathname,
        headers: [
          "Host",
          url.host,
          "Content-Type",
          "application/json",
          ...headers,
          "Content-Length",
          String(bytes.length),
        ],
      },
      (res) => {
        res.resume();
        res.on("end", () => resolve(res.statusCode ?? 0));
      },
    );
    req.on("error", reject);
    req.end(bytes);
  });
}

describe("an owner's write on an app's grant that names an instance", () => {
  // Boots a server of its own: a grant needs a person's approval and an instance has one owner.
  let server: FreshServer;
  let origin: string;
  let cookie: string;
  let instance: string;
  let owner: string;

  const SCOPE = "content:write metadata.types:write keys.mint";

  beforeAll(async () => {
    server = await bootFreshServer("instance-header-grants");
    origin = await issuerOrigin(server);
    cookie = await signIn(server, origin);
    const root = await fetch(`${server.apiUrl}/`, {
      headers: { Accept: "application/json" },
    });
    instance = ((await root.json()) as { instance_id: string }).instance_id;
    const minted = await controlRequest(server.controlSocket, "/keys", {
      method: "POST",
      body: {
        label: "instance-header-grants",
        source: `instance-header-${randomUUID().slice(0, 8)}`,
        permissions: ["grants.manage", "items.purge", "schema.write"],
        type_permissions: { "app.*": "write" },
      },
    });
    expect(minted.status, JSON.stringify(minted.body)).toBe(201);
    owner = minted.body.key as string;
  }, 2 * FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    await server.stop();
  }, 2 * FRESH_SERVER_TIMEOUT_MS);

  function asOwner(
    path: string,
    init: {
      method?: string;
      body?: unknown;
      headers?: Record<string, string>;
    } = {},
  ): Promise<Response> {
    return fetch(`${server.apiUrl}${path}`, {
      method: init.method ?? "GET",
      headers: {
        Authorization: `Bearer ${owner}`,
        ...(init.body === undefined
          ? {}
          : { "Content-Type": "application/json" }),
        ...init.headers,
      },
      body: init.body === undefined ? undefined : JSON.stringify(init.body),
    });
  }

  async function status(credential: string, path: string): Promise<number> {
    const res = await fetch(`${server.apiUrl}${path}`, {
      headers: { Authorization: `Bearer ${credential}` },
    });
    await res.body?.cancel();
    return res.status;
  }

  async function standing(clientId: string) {
    const listed = (await (await asOwner("/grants")).json()) as {
      data: Array<{ id: string; client_id: string; scopes: string[] }>;
    };
    return listed.data.find((grant) => grant.client_id === clientId);
  }

  async function connected() {
    const app = await registerApp(server, SCOPE);
    const signed = await connect(server, origin, cookie, app, SCOPE);
    const token = signed.access_token!;
    const vendor = `app.grant${randomUUID().replaceAll("-", "").replace(/\d/g, "x").slice(0, 8)}`;
    const type = `${vendor}.setting`;
    const registered = await fetch(`${server.apiUrl}/types`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${token}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        id: type,
        version: 1,
        fields: { title: { type: "string" } },
      }),
    });
    expect(registered.status, await registered.clone().text()).toBe(201);
    const made = await fetch(`${server.apiUrl}/items`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${token}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({ type, properties: { title: "kept" } }),
    });
    expect(made.status).toBe(201);
    const keyed = await fetch(`${server.apiUrl}/keys`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${token}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        label: "app-made",
        source: `app-made-${randomUUID().slice(0, 8)}`,
        type_permissions: {},
        permissions: [],
      }),
    });
    expect(keyed.status).toBe(201);
    const key = ((await keyed.json()) as { key: string }).key;
    const grant = await standing(app.clientId);
    expect(grant, "the approved app is not listed").toBeDefined();
    const item = ((await made.json()) as { item: { id: string } }).item.id;
    return { app, token, key, grant: grant!, type, item };
  }

  it("refuses a narrow and a revoke naming another instance 409 instance_changed, leaving the grant, its keys and its data as they were", async () => {
    const { app, token, key, grant, item } = await connected();
    const unchanged = async () => {
      expect(await standing(app.clientId)).toEqual(grant);
      expect(await status(token, "/items?limit=1")).toBe(200);
      expect(await status(key, "/keys/current")).toBe(200);
      expect(await status(owner, `/items/${item}`), "the app's item").toBe(200);
    };

    const list = await asOwner("/grants", { headers: { [HEADER]: OTHER } });
    expect(list.status, "a list naming another instance").toBe(200);

    const narrowed = await asOwner(`/grants/${grant.id}`, {
      method: "PATCH",
      body: { scopes: [], expected_scopes: grant.scopes },
      headers: { [HEADER]: OTHER },
    });
    expect(narrowed.status).toBe(409);
    expect(await codeOf(narrowed)).toBe("instance_changed");
    await unchanged();

    for (const query of [
      "?revoke_keys=true&remove_data=true",
      "?dry_run=true",
      "",
    ]) {
      const revoked = await asOwner(`/grants/${grant.id}${query}`, {
        method: "DELETE",
        headers: { [HEADER]: OTHER },
      });
      expect(revoked.status, query).toBe(409);
      expect(await codeOf(revoked), query).toBe("instance_changed");
      await unchanged();
    }

    const malformed = await asOwner(`/grants/${grant.id}`, {
      method: "DELETE",
      headers: { [HEADER]: "not-an-instance" },
    });
    expect(malformed.status).toBe(400);
    expect(await codeOf(malformed)).toBe("validation_error");
    await unchanged();

    // The witnesses: the same narrow and revoke naming no instance take effect.
    const narrowedNaming = await asOwner(`/grants/${grant.id}`, {
      method: "PATCH",
      body: { scopes: [], expected_scopes: grant.scopes },
    });
    expect(narrowedNaming.status).toBe(200);
    expect((await standing(app.clientId))?.scopes).toEqual([]);
    expect(await status(token, "/items?limit=1")).toBe(401);
    const revokedNaming = await asOwner(
      `/grants/${grant.id}?revoke_keys=true&remove_data=true`,
      { method: "DELETE" },
    );
    expect(revokedNaming.status, await revokedNaming.clone().text()).toBe(200);
    expect(await standing(app.clientId)).toBeUndefined();
    expect(await status(key, "/keys/current")).toBe(401);
    expect(await status(owner, `/items/${item}`)).toBe(404);
  });

  it("takes a narrow and a revoke naming this instance", async () => {
    const { app, token, grant } = await connected();
    const narrowed = await asOwner(`/grants/${grant.id}`, {
      method: "PATCH",
      body: { scopes: [], expected_scopes: grant.scopes },
      headers: { [HEADER]: instance },
    });
    expect(narrowed.status, await narrowed.clone().text()).toBe(200);
    expect(await status(token, "/items?limit=1")).toBe(401);
    const revoked = await asOwner(`/grants/${grant.id}`, {
      method: "DELETE",
      headers: { [HEADER]: instance },
    });
    expect(revoked.status, await revoked.clone().text()).toBe(200);
    expect(await standing(app.clientId)).toBeUndefined();
  });
});
