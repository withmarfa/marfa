import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { randomUUID } from "node:crypto";
import { controlRequest } from "../../utils/control-request.js";
import { sessionCookieOf } from "../../client/owner-session.js";
import { TEST_OWNER } from "../../utils/target.js";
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
  type App,
} from "../../utils/signed-in.js";
import {
  callTool,
  connectMcp,
  toolError,
  toolNames,
  toolResult,
} from "../../utils/mcp.js";
import { instanceIdOf, itemLinks } from "../../utils/item-links.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import { withStreamAtCursor } from "../../utils/stream.js";
import { collectToSentinel, writeSentinel } from "../../utils/sentinel.js";
import { announces } from "../../utils/stream-tap.js";

// Boots a server of its own: the owner's view is the whole instance.
let server: FreshServer;
let origin: string;
let cookie: string;
let owner: string;

const REGISTERS = "content:write metadata.types:write";
const MANAGES = "grants.manage sign_ins.manage items.purge schema.write";
const BIG = 1_050;

beforeAll(async () => {
  server = await bootFreshServer("app-data");
  origin = await issuerOrigin(server);
  cookie = await signIn(server, origin);
  owner = await mint(
    ["grants.manage", "items.purge", "sign_ins.manage", "schema.write"],
    { "app.*": "write" },
  );
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

interface Signed {
  app: App;
  token: string;
}

interface Answer {
  status: number;
  body: Record<string, unknown>;
}

interface Listed {
  vendor: string;
  client_id: string | null;
  types: Array<{
    type: string;
    active: number;
    archived: number;
    trashed: number;
  }>;
  data: Array<{
    id: string;
    type: string;
    state: string;
    web_url: string;
    app_url: string;
  }>;
  next_cursor: string | null;
}

interface Removed {
  vendor: string;
  removed_items: number;
  removed_types: number;
  remaining_items: number;
}

async function mint(
  permissions: string[],
  types: Record<string, string> = {},
  edges: Record<string, string> = {},
  metadata: Record<string, string> = {},
): Promise<string> {
  const minted = await controlRequest(server.controlSocket, "/keys", {
    method: "POST",
    body: {
      label: "app-data",
      source: `app-data-${randomUUID().slice(0, 8)}`,
      type_permissions: types,
      edge_permissions: edges,
      metadata_permissions: metadata,
      permissions,
    },
  });
  expect(minted.status, JSON.stringify(minted.body)).toBe(201);
  return minted.body.key as string;
}

async function signedIn(scope: string): Promise<Signed> {
  const app = await registerApp(server, scope);
  const answer = await connect(server, origin, cookie, app, scope);
  return { app, token: answer.access_token! };
}

async function answer(
  credential: string,
  path: string,
  init: { method?: string; body?: unknown } = {},
): Promise<Answer> {
  const response = await fetch(`${server.apiUrl}${path}`, {
    method: init.method ?? "GET",
    headers: {
      authorization: `Bearer ${credential}`,
      ...(init.body === undefined
        ? {}
        : { "content-type": "application/json" }),
    },
    ...(init.body === undefined ? {} : { body: JSON.stringify(init.body) }),
  });
  const text = await response.text();
  return {
    status: response.status,
    body: text === "" ? {} : (JSON.parse(text) as Record<string, unknown>),
  };
}

function ok(got: Answer, status = 200): Record<string, unknown> {
  expect(got.status, JSON.stringify(got.body)).toBe(status);
  return got.body;
}

function refused(got: Answer, status: number) {
  expect(got.status, JSON.stringify(got.body)).toBe(status);
  return got.body.error as {
    code: string;
    message: string;
    details?: Record<string, unknown>;
  };
}

/** The whole message is compared, so none of the vendor's types can be in it. */
function refusedReach(
  got: Answer,
  vendor: string,
  level: "read" | "write",
  way: "sign in again asking for it" | "use a key that holds it",
): void {
  const error = refused(got, 403);
  expect(error.code).toBe("type_not_permitted");
  expect(error.message).toBe(
    `This reaches "${level === "read" ? "Read" : "Read and edit"} ${vendor.slice("app.".length)}’s own data" (${vendor}.*:${level}), which you do not hold. To do this, ${way}.`,
  );
  expect(error.details).toEqual({
    grant: { kind: "type", name: `${vendor}.*`, level },
  });
}

/** A vendor no earlier attempt of a test used, so a retry starts from no holder. */
function freshVendor(): string {
  const tag = Array.from({ length: 8 }, () =>
    String.fromCharCode(97 + Math.floor(Math.random() * 26)),
  ).join("");
  return `app.data${tag}`;
}

async function registerType(
  credential: string,
  id: string,
  parent?: string,
): Promise<void> {
  ok(
    await answer(credential, "/types", {
      method: "POST",
      body: {
        id,
        version: 1,
        ...(parent === undefined ? {} : { parent }),
        fields: { title: { type: "string" } },
      },
    }),
    201,
  );
}

async function createItem(
  credential: string,
  type: string,
  title: string,
): Promise<string> {
  const made = ok(
    await answer(credential, "/items", {
      method: "POST",
      body: { type, properties: { title } },
    }),
    201,
  );
  return (made.item as { id: string }).id;
}

async function manyItems(
  credential: string,
  type: string,
  count: number,
): Promise<void> {
  const run = randomUUID().slice(0, 8);
  const made = ok(
    await answer(credential, "/items/bulk", {
      method: "POST",
      body: {
        mode: "create_only",
        items: Array.from({ length: count }, (_, i) => ({
          type,
          source_id: `${run}-${i}`,
          properties: { title: `setting ${i}` },
        })),
      },
    }),
  );
  expect((made.counts as { created: number }).created).toBe(count);
}

async function dataOf(credential: string, vendor: string): Promise<Listed> {
  const got = await answer(credential, `/app-vendors/${vendor}/data?limit=200`);
  const body = ok(got);
  await expectMatchesSchema("GET", "/app-vendors/{vendor}/data", 200, body);
  return body as unknown as Listed;
}

async function removeData(credential: string, vendor: string): Promise<Answer> {
  return answer(credential, `/app-vendors/${vendor}/data`, {
    method: "DELETE",
  });
}

async function removed(credential: string, vendor: string): Promise<Removed> {
  const body = ok(await removeData(credential, vendor));
  await expectMatchesSchema("DELETE", "/app-vendors/{vendor}/data", 200, body);
  return body as unknown as Removed;
}

async function typeExists(id: string): Promise<boolean> {
  const got = await answer(server.managementKey, `/types/${id}`);
  if (got.status === 404) return false;
  expect(got.status, JSON.stringify(got.body)).toBe(200);
  return true;
}

async function typeListed(id: string): Promise<boolean> {
  const got = ok(await answer(server.managementKey, "/types"));
  return (got.data as Array<{ id: string }>).some((type) => type.id === id);
}

async function grantOf(
  app: App,
): Promise<{ id: string; vendors: string[]; scopes: string[] }> {
  const grants = ok(await answer(server.managementKey, "/grants"));
  const grant = (
    grants.data as Array<{
      id: string;
      client_id: string;
      vendors: string[];
      scopes: string[];
    }>
  ).find((one) => one.client_id === app.clientId);
  expect(grant, app.clientId).toBeDefined();
  return grant!;
}

async function grantListed(app: App): Promise<boolean> {
  const grants = ok(await answer(server.managementKey, "/grants"));
  return (grants.data as Array<{ client_id: string }>).some(
    (one) => one.client_id === app.clientId,
  );
}

async function holder(vendor: string): Promise<string | null | undefined> {
  const page = ok(await answer(server.managementKey, "/app-vendors"));
  await expectMatchesSchema("GET", "/app-vendors", 200, page);
  return (
    page.data as Array<{ vendor: string; client_id: string | null }>
  ).find((one) => one.vendor === vendor)?.client_id;
}

function ids(listed: Listed): string[] {
  return listed.data.map((item) => item.id).sort();
}

async function appWithData(scope = REGISTERS): Promise<{
  vendor: string;
  signed: Signed;
  items: string[];
  types: string[];
}> {
  const vendor = freshVendor();
  const signed = await signedIn(scope);
  const setting = `${vendor}.setting`;
  const child = `${vendor}.child`;
  const cache = `${vendor}.cache`;
  await registerType(signed.token, setting);
  await registerType(signed.token, child, setting);
  await registerType(signed.token, cache);
  const active = await createItem(signed.token, setting, "active");
  const archived = await createItem(signed.token, cache, "archived");
  ok(
    await answer(signed.token, `/items/${archived}/transition`, {
      method: "POST",
      body: { state: "archived" },
    }),
  );
  const trashed = await createItem(signed.token, setting, "trashed copy");
  ok(await answer(signed.token, `/items/${trashed}`, { method: "DELETE" }));
  const inherited = await createItem(signed.token, child, "child");
  return {
    vendor,
    signed,
    items: [active, archived, trashed, inherited].sort(),
    types: [cache, child, setting],
  };
}

describe("listing an app's hidden data", () => {
  it("lists the named vendor's types with counts by state and its items in every state, and nothing of another vendor", async () => {
    const first = await appWithData();
    const second = await appWithData();

    const listed = await dataOf(owner, first.vendor);
    expect(listed.vendor).toBe(first.vendor);
    expect(listed.client_id).toBe(first.signed.app.clientId);
    expect(listed.next_cursor).toBeNull();
    expect(listed.types.map((entry) => entry.type)).toEqual(first.types);
    const counted = Object.fromEntries(
      listed.types.map((entry) => [
        entry.type,
        [entry.active, entry.archived, entry.trashed],
      ]),
    );
    expect(counted[`${first.vendor}.setting`]).toEqual([1, 0, 1]);
    expect(counted[`${first.vendor}.cache`]).toEqual([0, 1, 0]);
    expect(counted[`${first.vendor}.child`]).toEqual([1, 0, 0]);
    expect(ids(listed)).toEqual(first.items);
    expect(new Set(listed.data.map((item) => item.state))).toEqual(
      new Set(["active", "archived", "trashed"]),
    );
    const instance = await instanceIdOf(server.apiUrl, owner);
    for (const item of listed.data) {
      expect({ web_url: item.web_url, app_url: item.app_url }).toEqual(
        itemLinks(origin, instance, item.id),
      );
    }
    for (const item of second.items) expect(ids(listed)).not.toContain(item);
    // The witness: the other vendor's own listing holds its items.
    expect(ids(await dataOf(owner, second.vendor))).toEqual(second.items);
  });

  it("names a part after its host for the owner's browser session and a key that reads the host's type, and never for a key that does not", async () => {
    const vendor = freshVendor();
    const signed = await signedIn(REGISTERS);
    const type = `${vendor}.setting`;
    await registerType(signed.token, type);
    const writer = await mint(
      [],
      { "app.*": "write", "core.note": "write" },
      { "*": "write" },
    );
    const made = async (body: Record<string, unknown>) =>
      (
        ok(await answer(writer, "/items", { method: "POST", body }), 201)
          .item as { id: string }
      ).id;
    const host = await made({
      type: "core.note",
      properties: { title: "Offer letter" },
    });
    const part = await made({ type, properties: {} });
    const edge = { from_id: part, to_id: host, edge_type: "attached-to" };
    ok(await answer(writer, "/edges", { method: "POST", body: edge }), 201);

    const named = (listed: unknown) =>
      (listed as { data: { name: string }[] }).data.map((item) => item.name);
    const page = await fetch(`${server.apiUrl}/app-vendors/${vendor}/data`, {
      headers: { cookie },
    });
    expect(page.status).toBe(200);
    expect(named(await page.json())).toEqual(["Attached To Offer letter"]);
    const reader = await mint(["grants.manage"], {
      "app.*": "read",
      "core.note": "read",
    });
    expect(named(await dataOf(reader, vendor))).toEqual([
      "Attached To Offer letter",
    ]);
    const narrow = await mint(["grants.manage"], { "app.*": "read" });
    expect(named(await dataOf(narrow, vendor))).toEqual(["Untitled"]);
  });

  it("pages a vendor's items with next_cursor", async () => {
    const { vendor, items } = await appWithData();
    const seen: string[] = [];
    let cursor: string | null = null;
    do {
      const query: string = cursor === null ? "" : `&cursor=${cursor}`;
      const page = ok(
        await answer(owner, `/app-vendors/${vendor}/data?limit=1${query}`),
      ) as unknown as Listed;
      expect(page.data.length).toBeLessThanOrEqual(1);
      seen.push(...page.data.map((item) => item.id));
      cursor = page.next_cursor;
    } while (cursor !== null);
    expect(seen.sort()).toEqual(items);
  });

  it("names each app's vendors in GET /grants and each holder's name in GET /app-vendors", async () => {
    const { vendor, signed } = await appWithData();
    expect((await grantOf(signed.app)).vendors).toEqual([vendor]);
    const page = ok(await answer(server.managementKey, "/app-vendors"));
    const binding = (
      page.data as Array<{ vendor: string; client_name: string | null }>
    ).find((one) => one.vendor === vendor);
    expect(binding).toBeDefined();
    expect(binding!.client_name).toBe("signed-in fixture");
  });

  it("answers 404 not_found for a vendor nobody holds and 400 for a name that is no vendor", async () => {
    const error = refused(
      await answer(owner, `/app-vendors/${freshVendor()}/data`),
      404,
    );
    expect(error.code).toBe("not_found");
    expect(refused(await removeData(owner, freshVendor()), 404).code).toBe(
      "not_found",
    );
    expect(
      refused(await answer(owner, "/app-vendors/core.note/data"), 400).code,
    ).toBe("validation_error");
  });

  it("refuses a credential without grants.manage with 403 naming it, and a removal without items.purge with 403 naming that", async () => {
    const { vendor, items } = await appWithData();
    const noGrants = await mint(["items.purge"], { "app.*": "write" });
    const listing = refused(
      await answer(noGrants, `/app-vendors/${vendor}/data`),
      403,
    );
    expect(listing.details?.required_scope).toBe("grants.manage");
    expect(
      refused(await removeData(noGrants, vendor), 403).details?.required_scope,
    ).toBe("grants.manage");

    const noPurge = await mint(["grants.manage"], { "app.*": "write" });
    // The witness: grants.manage alone lists the data.
    expect(ids(await dataOf(noPurge, vendor))).toEqual(items);
    const removal = refused(await removeData(noPurge, vendor), 403);
    expect(removal.details?.required_scope).toBe("items.purge");
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
  });
});

describe("an app's sign-in and the data of apps", () => {
  it("lists and removes the data of its own vendors", async () => {
    const own = await appWithData(`${REGISTERS} ${MANAGES}`);
    expect(ids(await dataOf(own.signed.token, own.vendor))).toEqual(own.items);
    const taken = await removed(own.signed.token, own.vendor);
    expect(taken.removed_items).toBe(own.items.length);
    expect(await removed(own.signed.token, own.vendor)).toMatchObject({
      removed_items: 0,
      removed_types: 0,
    });
  });

  it("lists another app's data with app.*:read, and removes it with app.*:write", async () => {
    const { vendor, items, types } = await appWithData();
    const reader = await signedIn(`${MANAGES} app.*:read`);
    expect(ids(await dataOf(reader.token, vendor))).toEqual(items);
    refusedReach(
      await removeData(reader.token, vendor),
      vendor,
      "write",
      "sign in again asking for it",
    );
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
    for (const type of types) expect(await typeExists(type)).toBe(true);

    const writer = await signedIn(`${MANAGES} app.*:write`);
    expect(ids(await dataOf(writer.token, vendor))).toEqual(items);
    expect(await removed(writer.token, vendor)).toEqual({
      vendor,
      removed_items: items.length,
      removed_types: types.length,
      remaining_items: 0,
    });
    expect((await dataOf(owner, vendor)).data).toEqual([]);
    for (const type of types) expect(await typeExists(type)).toBe(false);

    const ownerHeld = freshVendor();
    const maker = await mint(
      ["schema.write"],
      { "app.*": "write" },
      {},
      { types: "write" },
    );
    await registerType(maker, `${ownerHeld}.note`);
    const note = await createItem(maker, `${ownerHeld}.note`, "no app's");
    expect(await holder(ownerHeld)).toBeNull();
    expect(ids(await dataOf(writer.token, ownerHeld))).toEqual([note]);
    expect((await removed(writer.token, ownerHeld)).removed_items).toBe(1);
  });

  it("reaches the one app's data its approval names, and no other app's", async () => {
    const named = await appWithData();
    const other = await appWithData();
    const signed = await signedIn(`${MANAGES} ${named.vendor}.*:write`);
    expect(ids(await dataOf(signed.token, named.vendor))).toEqual(named.items);
    refusedReach(
      await answer(signed.token, `/app-vendors/${other.vendor}/data`),
      other.vendor,
      "read",
      "sign in again asking for it",
    );
    refusedReach(
      await removeData(signed.token, other.vendor),
      other.vendor,
      "write",
      "sign in again asking for it",
    );
    expect(ids(await dataOf(owner, other.vendor))).toEqual(other.items);
    const taken = await removed(signed.token, named.vendor);
    expect(taken.removed_items).toBe(named.items.length);
  });

  it("refuses a sign-in with *:write or content:write and no app.*, while the vendor holds data and once it holds none", async () => {
    const { vendor, items, types } = await appWithData();
    const everyApp = await signedIn(`${MANAGES} app.*:write`);
    const tokens: string[] = [];
    for (const scope of ["*:write", "content:write"]) {
      tokens.push((await signedIn(`${MANAGES} ${scope}`)).token);
    }
    const refuseBoth = async () => {
      for (const token of tokens) {
        refusedReach(
          await answer(token, `/app-vendors/${vendor}/data`),
          vendor,
          "read",
          "sign in again asking for it",
        );
        refusedReach(
          await removeData(token, vendor),
          vendor,
          "write",
          "sign in again asking for it",
        );
      }
    };
    await refuseBoth();
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
    for (const type of types) expect(await typeExists(type)).toBe(true);

    // The witness: a sign-in that names app.* removes it, and then reads that nothing is left.
    expect((await removed(everyApp.token, vendor)).removed_items).toBe(
      items.length,
    );
    expect(await dataOf(everyApp.token, vendor)).toMatchObject({
      types: [],
      data: [],
    });
    expect((await removed(everyApp.token, vendor)).removed_items).toBe(0);
    await refuseBoth();
  });

  it("takes another app's data from a key an app made once the app's grant is narrowed or ended", async () => {
    for (const lose of ["narrow", "end"] as const) {
      const { vendor, items } = await appWithData();
      const maker = await signedIn(`${MANAGES} keys.mint app.*:write`);
      const key = ok(
        await answer(maker.token, "/keys", {
          method: "POST",
          body: {
            label: "app-made",
            source: `app-made-${randomUUID().slice(0, 8)}`,
            type_permissions: { "app.*": "write" },
            permissions: ["grants.manage", "items.purge", "schema.write"],
          },
        }),
        201,
      ).key as string;
      // The witness: while the grant names app.*, the key lists the data.
      expect(ids(await dataOf(key, vendor))).toEqual(items);

      const grant = await grantOf(maker.app);
      ok(
        lose === "end"
          ? await answer(owner, `/grants/${grant.id}`, { method: "DELETE" })
          : await answer(server.managementKey, `/grants/${grant.id}`, {
              method: "PATCH",
              body: {
                expected_scopes: grant.scopes,
                scopes: grant.scopes.filter(
                  (scope) => !scope.startsWith("app.*:"),
                ),
              },
            }),
      );
      expect((await answer(key, "/keys/current")).status).toBe(200);
      refusedReach(
        await answer(key, `/app-vendors/${vendor}/data`),
        vendor,
        "read",
        "use a key that holds it",
      );
      refusedReach(
        await removeData(key, vendor),
        vendor,
        "write",
        "use a key that holds it",
      );
      expect(ids(await dataOf(owner, vendor))).toEqual(items);
    }
  });
});

describe("removing an app's hidden data", () => {
  it("removes every item of the vendor in every state, then its types children first, and leaves the vendor with its app", async () => {
    const first = await appWithData();
    const second = await appWithData();
    for (const type of first.types) expect(await typeListed(type)).toBe(true);

    const taken = await removed(owner, first.vendor);
    expect(taken).toEqual({
      vendor: first.vendor,
      removed_items: first.items.length,
      removed_types: first.types.length,
      remaining_items: 0,
    });
    const after = await dataOf(owner, first.vendor);
    expect(after.data).toEqual([]);
    expect(after.types).toEqual([]);
    for (const type of first.types) {
      expect(await typeExists(type)).toBe(false);
      expect(await typeListed(type)).toBe(false);
    }
    expect(await holder(first.vendor)).toBe(first.signed.app.clientId);
    await registerType(first.signed.token, `${first.vendor}.setting`);

    expect(ids(await dataOf(owner, second.vendor))).toEqual(second.items);
    for (const type of second.types) expect(await typeExists(type)).toBe(true);
  });

  it("answers zero counts for a second removal", async () => {
    const { vendor } = await appWithData();
    await removed(owner, vendor);
    expect(await removed(owner, vendor)).toEqual({
      vendor,
      removed_items: 0,
      removed_types: 0,
      remaining_items: 0,
    });
  });

  it("removes what another app wrote under the vendor through a grant that names it, and leaves that app's own vendor", async () => {
    const holderApp = await appWithData();
    const third = await appWithData(`${REGISTERS} ${holderApp.vendor}.*:write`);
    const written = await createItem(
      third.signed.token,
      `${holderApp.vendor}.setting`,
      "written by another app",
    );
    expect(ids(await dataOf(owner, holderApp.vendor))).toContain(written);

    const taken = await removed(owner, holderApp.vendor);
    expect(taken.removed_items).toBe(holderApp.items.length + 1);
    expect(ids(await dataOf(owner, third.vendor))).toEqual(third.items);

    await registerType(holderApp.signed.token, `${holderApp.vendor}.again`);
    const kept = await createItem(
      holderApp.signed.token,
      `${holderApp.vendor}.again`,
      "kept",
    );
    await removed(owner, third.vendor);
    expect(ids(await dataOf(owner, holderApp.vendor))).toEqual([kept]);
  });

  it("keeps a person's item that links to an app item, and drops only the edge", async () => {
    const { vendor, items } = await appWithData();
    const person = await mint(
      [],
      { "core.note": "write", "app.*": "write" },
      { about: "write" },
    );
    const note = await createItem(person, "core.note", "about a setting");
    const toApp = ok(
      await answer(person, "/edges", {
        method: "POST",
        body: { from_id: note, to_id: items[0], edge_type: "about" },
      }),
      201,
    );
    const fromApp = ok(
      await answer(person, "/edges", {
        method: "POST",
        body: { from_id: items[0], to_id: note, edge_type: "about" },
      }),
      201,
    );
    const edgeIds = [toApp, fromApp].map(
      (made) => (made.edge as { id: string }).id,
    );
    for (const edge of edgeIds) {
      expect((await answer(person, `/edges/${edge}`)).status).toBe(200);
    }

    await removed(owner, vendor);
    expect((await answer(person, `/items/${note}`)).status).toBe(200);
    for (const edge of edgeIds) {
      expect((await answer(person, `/edges/${edge}`)).status).toBe(404);
    }
  });

  it("refuses with 409 type_in_use and removes nothing while another credential's webhook names one of its types", async () => {
    const { vendor, items, types } = await appWithData();
    const person = await mint(["webhooks.manage"], { "app.*": "read" });
    const hook = ok(
      await answer(person, "/webhooks", {
        method: "POST",
        body: {
          url: "http://receiver.invalid/app-data",
          events: ["item.created"],
          type_filter: `${vendor}.cache`,
        },
      }),
      201,
    );
    const byHook = refused(await removeData(owner, vendor), 409);
    expect(byHook.code).toBe("type_in_use");
    expect(byHook.details?.settings).toEqual([
      expect.objectContaining({ kind: "webhook", field: "type_filter" }),
    ]);
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
    for (const type of types) expect(await typeExists(type)).toBe(true);

    // The witness: with the webhook gone, the same removal goes through.
    ok(
      await answer(person, `/webhooks/${hook.id as string}`, {
        method: "DELETE",
      }),
    );
    expect((await removed(owner, vendor)).removed_items).toBe(items.length);
  });

  it("drops a webhook the app made naming one of its types with its data", async () => {
    const { vendor, signed } = await appWithData(
      `${REGISTERS} webhooks.manage`,
    );
    const hook = ok(
      await answer(signed.token, "/webhooks", {
        method: "POST",
        body: {
          url: "http://receiver.invalid/app-own",
          events: ["item.created"],
          type_filter: `${vendor}.setting`,
        },
      }),
      201,
    );
    const listedHooks = async () =>
      (
        ok(await answer(signed.token, "/webhooks")).data as Array<{
          id: string;
        }>
      ).map((one) => one.id);
    expect(await listedHooks()).toContain(hook.id);

    await removed(owner, vendor);
    expect(await listedHooks()).not.toContain(hook.id);
  });

  it("removes more than 1,000 items over several calls, its types going in the call that empties it", async () => {
    const vendor = freshVendor();
    const signed = await signedIn(REGISTERS);
    const type = `${vendor}.setting`;
    await registerType(signed.token, type);
    await manyItems(signed.token, type, BIG);

    const first = await removed(owner, vendor);
    expect(first).toEqual({
      vendor,
      removed_items: 1_000,
      removed_types: 0,
      remaining_items: BIG - 1_000,
    });
    expect(await typeExists(type)).toBe(true);

    const last = await removed(owner, vendor);
    expect(last).toEqual({
      vendor,
      removed_items: BIG - 1_000,
      removed_types: 1,
      remaining_items: 0,
    });
    expect(await typeExists(type)).toBe(false);
  });
});

describe("removing an app's data when it is disconnected", () => {
  it("keeps the app's data and types when its grant is revoked without remove_data", async () => {
    const { vendor, signed, items, types } = await appWithData();
    const grant = await grantOf(signed.app);
    ok(await answer(owner, `/grants/${grant.id}`, { method: "DELETE" }));
    expect(await grantListed(signed.app)).toBe(false);
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
    for (const type of types) expect(await typeExists(type)).toBe(true);
    expect(await holder(vendor)).toBe(signed.app.clientId);
  });

  it("removes the app's data in the write that ends its grant with remove_data, and leaves another app's and the owner's vendors", async () => {
    const leaving = await appWithData(`${REGISTERS} keys.mint`);
    const staying = await appWithData();
    const ownerVendor = freshVendor();
    const ownerKey = await mint(
      ["schema.write"],
      { "app.*": "write" },
      {},
      { types: "write" },
    );
    ok(
      await answer(ownerKey, "/types", {
        method: "POST",
        body: {
          id: `${ownerVendor}.setting`,
          version: 1,
          fields: { title: { type: "string" } },
        },
      }),
      201,
    );
    const ownerItem = await createItem(
      ownerKey,
      `${ownerVendor}.setting`,
      "the owner's",
    );
    expect(await holder(ownerVendor)).toBeNull();
    const appMade = ok(
      await answer(leaving.signed.token, "/keys", {
        method: "POST",
        body: {
          label: "app-made",
          source: `app-made-${randomUUID().slice(0, 8)}`,
          type_permissions: {},
          permissions: [],
        },
      }),
      201,
    ).key as string;

    const grant = await grantOf(leaving.signed.app);
    ok(
      await answer(owner, `/grants/${grant.id}?remove_data=true`, {
        method: "DELETE",
      }),
    );
    expect(await grantListed(leaving.signed.app)).toBe(false);
    expect((await answer(leaving.signed.token, "/types")).status).toBe(401);
    expect((await answer(appMade, "/keys/current")).status).toBe(200);
    const after = await dataOf(owner, leaving.vendor);
    expect(after.data).toEqual([]);
    for (const type of leaving.types) {
      expect(await typeExists(type)).toBe(false);
      expect(await typeListed(type)).toBe(false);
    }
    expect(ids(await dataOf(owner, staying.vendor))).toEqual(staying.items);
    expect(ids(await dataOf(owner, ownerVendor))).toEqual([ownerItem]);
  });

  it("ends the app's keys and removes its data with remove_data and revoke_keys together", async () => {
    const { vendor, signed } = await appWithData(`${REGISTERS} keys.mint`);
    const appMade = ok(
      await answer(signed.token, "/keys", {
        method: "POST",
        body: {
          label: "app-made",
          source: `app-made-${randomUUID().slice(0, 8)}`,
          type_permissions: {},
          permissions: [],
        },
      }),
      201,
    ).key as string;
    const grant = await grantOf(signed.app);
    ok(
      await answer(
        owner,
        `/grants/${grant.id}?revoke_keys=true&remove_data=true`,
        { method: "DELETE" },
      ),
    );
    expect((await answer(appMade, "/keys/current")).status).toBe(401);
    expect((await dataOf(owner, vendor)).data).toEqual([]);
  });

  it("refuses a remove_data that is neither true nor false, or is named twice, 400, and ends nothing", async () => {
    const { vendor, signed, items } = await appWithData();
    const grant = await grantOf(signed.app);
    for (const query of [
      "remove_data=yes",
      "remove_data=1",
      "remove_data=true&remove_data=true",
    ]) {
      const error = refused(
        await answer(owner, `/grants/${grant.id}?${query}`, {
          method: "DELETE",
        }),
        400,
      );
      expect(error.code).toBe("validation_error");
      const signIns = refused(
        await answer(owner, `/owner/sign-ins/${grant.id}?${query}`, {
          method: "DELETE",
        }),
        400,
      );
      expect(signIns.code).toBe("validation_error");
    }
    expect(await grantListed(signed.app)).toBe(true);
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
  });

  it("refuses remove_data to a credential without items.purge with 403 naming it, and ends nothing", async () => {
    const { vendor, signed, items } = await appWithData();
    const grant = await grantOf(signed.app);
    const noPurge = await mint(["grants.manage", "sign_ins.manage"], {
      "app.*": "write",
    });
    const error = refused(
      await answer(noPurge, `/grants/${grant.id}?remove_data=true`, {
        method: "DELETE",
      }),
      403,
    );
    expect(error.details?.required_scope).toBe("items.purge");
    const signIns = refused(
      await answer(noPurge, `/owner/sign-ins/${grant.id}?remove_data=true`, {
        method: "DELETE",
      }),
      403,
    );
    expect(signIns.details?.required_scope).toBe("items.purge");
    expect(await grantListed(signed.app)).toBe(true);
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
  });

  it("ends another app with its data for a sign-in with app.*:write at both doors, and ends nothing for one without it", async () => {
    const everyApp = await signedIn(`${MANAGES} app.*:write`);
    const without = await signedIn(`${MANAGES} *:write app.*:read`);
    for (const door of DOORS) {
      const other = await appWithData();
      const grant = await grantOf(other.signed.app);
      const real = `${door}/${grant.id}?remove_data=true`;
      for (const path of [`${real}&dry_run=true`, real]) {
        refusedReach(
          await answer(without.token, path, { method: "DELETE" }),
          other.vendor,
          "write",
          "sign in again asking for it",
        );
      }
      expect(await grantListed(other.signed.app)).toBe(true);
      expect(ids(await dataOf(owner, other.vendor))).toEqual(other.items);

      const preview = ok(
        await answer(everyApp.token, `${real}&dry_run=true`, {
          method: "DELETE",
        }),
      ) as unknown as Preview;
      expect(preview.data).toEqual([
        expect.objectContaining({
          vendor: other.vendor,
          items: other.items.length,
        }),
      ]);
      expect(await grantListed(other.signed.app)).toBe(true);
      ok(await answer(everyApp.token, real, { method: "DELETE" }));
      expect(await grantListed(other.signed.app)).toBe(false);
      expect((await dataOf(owner, other.vendor)).data).toEqual([]);
    }
  });

  it("refuses remove_data to a sign-in without app.* for an app whose vendor holds nothing, and ends that app without it", async () => {
    const vendor = freshVendor();
    const signed = await signedIn(REGISTERS);
    await registerType(signed.token, `${vendor}.setting`);
    await removed(owner, vendor);
    const grant = await grantOf(signed.app);
    const without = await signedIn(`${MANAGES} *:write`);
    for (const door of DOORS) {
      refusedReach(
        await answer(without.token, `${door}/${grant.id}?remove_data=true`, {
          method: "DELETE",
        }),
        vendor,
        "write",
        "sign in again asking for it",
      );
    }
    expect(await grantListed(signed.app)).toBe(true);
    // The witness: the same sign-in ends the app when it asks for no removal.
    ok(
      await answer(without.token, `/grants/${grant.id}`, { method: "DELETE" }),
    );
    expect(await grantListed(signed.app)).toBe(false);
  });

  it("refuses a disconnect with remove_data while the app holds more than 1,000 items, and leaves the grant standing", async () => {
    const vendor = freshVendor();
    const signed = await signedIn(REGISTERS);
    await registerType(signed.token, `${vendor}.setting`);
    await manyItems(signed.token, `${vendor}.setting`, BIG);
    const grant = await grantOf(signed.app);
    const error = refused(
      await answer(owner, `/grants/${grant.id}?remove_data=true`, {
        method: "DELETE",
      }),
      400,
    );
    expect(error.code).toBe("bulk_cap_exceeded");
    expect(error.details?.cap).toBe(1_000);
    expect(await grantListed(signed.app)).toBe(true);
    expect((await answer(signed.token, "/types")).status).toBe(200);
    const listed = ok(
      await answer(owner, `/app-vendors/${vendor}/data?limit=1`),
    ) as unknown as Listed;
    expect(listed.types[0]!.active).toBe(BIG);
  });

  it("ends an app with its data at DELETE /owner/sign-ins/{id} with remove_data, and refuses remove_data for a sign-in that is no app", async () => {
    const { vendor, signed, items } = await appWithData();
    const grant = await grantOf(signed.app);
    const keyId = (ok(await answer(owner, "/keys/current")) as { id: string })
      .id;
    const notApp = refused(
      await answer(owner, `/owner/sign-ins/${keyId}?remove_data=true`, {
        method: "DELETE",
      }),
      400,
    );
    expect(notApp.code).toBe("validation_error");
    expect((await answer(owner, "/keys/current")).status).toBe(200);
    expect(ids(await dataOf(owner, vendor))).toEqual(items);

    ok(
      await answer(owner, `/owner/sign-ins/${grant.id}?remove_data=true`, {
        method: "DELETE",
      }),
    );
    expect(await grantListed(signed.app)).toBe(false);
    expect((await dataOf(owner, vendor)).data).toEqual([]);
  });
});

describe("an app's hidden data over MCP", () => {
  it("lists marfa_app_data to a credential holding grants.manage", async () => {
    const mcp = await connectMcp(
      server.apiUrl,
      owner,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      expect(await toolNames(mcp)).toContain("marfa_app_data");
    } finally {
      await mcp.close();
    }
  });

  it("previews a vendor's data with marfa_app_data, deletes nothing on a stale confirmation, and deletes it on a fresh one", async () => {
    const { vendor, signed, items } = await appWithData();
    const mcp = await connectMcp(
      server.apiUrl,
      owner,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const preview = toolResult(
        await callTool(mcp, "marfa_app_data", { vendor }),
      );
      expect(preview.items).toBe(items.length);
      expect(preview.client_id).toBe(signed.app.clientId);
      const confirm = preview.confirm as string;
      expect(typeof confirm).toBe("string");

      await createItem(signed.token, `${vendor}.setting`, "written since");
      const stale = toolError(
        await callTool(mcp, "marfa_app_data", { vendor, confirm }),
      );
      expect(stale.code).toBe("confirmation_stale");
      expect((await dataOf(owner, vendor)).data.length).toBe(items.length + 1);

      const again = toolResult(
        await callTool(mcp, "marfa_app_data", { vendor }),
      );
      const done = toolResult(
        await callTool(mcp, "marfa_app_data", {
          vendor,
          confirm: again.confirm as string,
        }),
      );
      expect(done.removed_items).toBe(items.length + 1);
      expect(done.remaining_items).toBe(0);
      expect((await dataOf(owner, vendor)).data).toEqual([]);
      expect(await typeExists(`${vendor}.setting`)).toBe(false);
    } finally {
      await mcp.close();
    }
  });

  it("previews ending an app with remove_data naming its data, ends nothing on a stale confirmation, and ends it with its data on a fresh one", async () => {
    const { vendor, signed, items } = await appWithData();
    const grant = await grantOf(signed.app);
    const mcp = await connectMcp(
      server.apiUrl,
      owner,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const kept = toolResult(
        await callTool(mcp, "marfa_end_sign_in", { id: grant.id }),
      );
      expect(kept.data).toBeUndefined();
      const preview = toolResult(
        await callTool(mcp, "marfa_end_sign_in", {
          id: grant.id,
          remove_data: true,
        }),
      );
      const data = preview.data as Array<{ vendor: string; items: number }>;
      expect(data).toEqual([
        expect.objectContaining({ vendor, items: items.length }),
      ]);

      const without = toolError(
        await callTool(mcp, "marfa_end_sign_in", {
          id: grant.id,
          remove_data: true,
          confirm: kept.confirm as string,
        }),
      );
      expect(without.code).toBe("confirmation_stale");

      await createItem(signed.token, `${vendor}.setting`, "written since");
      const stale = toolError(
        await callTool(mcp, "marfa_end_sign_in", {
          id: grant.id,
          remove_data: true,
          confirm: preview.confirm as string,
        }),
      );
      expect(stale.code).toBe("confirmation_stale");
      expect(await grantListed(signed.app)).toBe(true);
      expect((await dataOf(owner, vendor)).data.length).toBe(items.length + 1);

      const confirm = stale.confirm as string;
      expect(typeof confirm).toBe("string");
      const ended = toolResult(
        await callTool(mcp, "marfa_end_sign_in", {
          id: grant.id,
          remove_data: true,
          confirm,
        }),
      );
      expect(ended.ended).toBe(true);
      expect(await grantListed(signed.app)).toBe(false);
      expect((await dataOf(owner, vendor)).data).toEqual([]);
    } finally {
      await mcp.close();
    }
  });

  it("gives no confirmation in a marfa_app_data preview to a credential without items.purge", async () => {
    const { vendor, items } = await appWithData();
    const noPurge = await mint(["grants.manage"], { "app.*": "write" });
    const mcp = await connectMcp(
      server.apiUrl,
      noPurge,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const preview = toolResult(
        await callTool(mcp, "marfa_app_data", { vendor }),
      );
      expect(preview.items).toBe(items.length);
      expect(preview.confirm).toBeUndefined();
    } finally {
      await mcp.close();
    }
  });

  it("refuses remove_data in marfa_end_sign_in to a credential without items.purge", async () => {
    const { vendor, signed, items } = await appWithData();
    const grant = await grantOf(signed.app);
    const noPurge = await mint(["grants.manage"], { "app.*": "write" });
    const mcp = await connectMcp(
      server.apiUrl,
      noPurge,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const error = toolError(
        await callTool(mcp, "marfa_end_sign_in", {
          id: grant.id,
          remove_data: true,
        }),
      );
      expect(error.code).toBe("forbidden");
    } finally {
      await mcp.close();
    }
    expect(await grantListed(signed.app)).toBe(true);
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
  });

  it("refuses a marfa_end_sign_in preview with remove_data at once, as the confirmed call would be refused, and gives a confirmation without it", async () => {
    const { vendor, signed, items } = await appWithData();
    const grant = await grantOf(signed.app);
    const noSchema = await mint(
      ["grants.manage", "sign_ins.manage", "items.purge"],
      { [`${vendor}.*`]: "write" },
    );
    const person = await mint(["webhooks.manage"], { "app.*": "read" });
    const mcp = await connectMcp(
      server.apiUrl,
      owner,
      "2026-07-28",
      "/mcp/admin",
    );
    const lacking = await connectMcp(
      server.apiUrl,
      noSchema,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const withHook = async () => {
        const hook = ok(
          await answer(person, "/webhooks", {
            method: "POST",
            body: {
              url: "http://receiver.invalid/mcp-preview",
              events: ["item.created"],
              type_filter: `${vendor}.cache`,
            },
          }),
          201,
        );
        return hook.id as string;
      };
      const hook = await withHook();
      const asked = { id: grant.id, remove_data: true };
      const byHook = toolError(await callTool(mcp, "marfa_end_sign_in", asked));
      expect(byHook.code).toBe("type_in_use");
      expect(byHook.confirm).toBeUndefined();
      const byScope = toolError(
        await callTool(lacking, "marfa_end_sign_in", asked),
      );
      expect(byScope.code).toBe("forbidden");
      expect(byScope.confirm).toBeUndefined();

      // The witnesses: without remove_data the preview gives a confirmation,
      // and with the webhook gone, the one with the key lacking schema.write
      // is the refusal left.
      const kept = toolResult(
        await callTool(mcp, "marfa_end_sign_in", { id: grant.id }),
      );
      expect(typeof kept.confirm).toBe("string");
      ok(await answer(person, `/webhooks/${hook}`, { method: "DELETE" }));
      const free = toolResult(await callTool(mcp, "marfa_end_sign_in", asked));
      expect(typeof free.confirm).toBe("string");
      expect(
        toolError(await callTool(lacking, "marfa_end_sign_in", asked)).code,
      ).toBe("forbidden");
    } finally {
      await lacking.close();
      await mcp.close();
    }
    expect(await grantListed(signed.app)).toBe(true);
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
  });

  it("names a webhook one of the app's keys made on its types in a marfa_end_sign_in preview, and refuses a confirmation given before it", async () => {
    const { vendor, signed, items } = await appWithData(
      `${REGISTERS} keys.mint webhooks.manage`,
    );
    const grant = await grantOf(signed.app);
    const key = ok(
      await answer(signed.token, "/keys", {
        method: "POST",
        body: {
          label: "hooks",
          source: `hooks-${randomUUID().slice(0, 8)}`,
          type_permissions: { [`${vendor}.*`]: "read" },
          permissions: ["webhooks.manage"],
        },
      }),
      201,
    ).key as string;
    const mcp = await connectMcp(
      server.apiUrl,
      owner,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const asked = { id: grant.id, remove_data: true };
      const before = toolResult(
        await callTool(mcp, "marfa_end_sign_in", asked),
      );
      expect(before.webhooks_dropped).toEqual([]);
      const hook = ok(
        await answer(key, "/webhooks", {
          method: "POST",
          body: {
            url: "http://receiver.invalid/app-key-mcp",
            events: ["item.created"],
            type_filter: `${vendor}.setting`,
          },
        }),
        201,
      );
      const shown = toolResult(await callTool(mcp, "marfa_end_sign_in", asked));
      expect(shown.webhooks).toEqual([]);
      expect(shown.webhooks_dropped).toEqual([
        expect.objectContaining({ id: hook.id }),
      ]);
      const stale = toolError(
        await callTool(mcp, "marfa_end_sign_in", {
          ...asked,
          confirm: before.confirm as string,
        }),
      );
      expect(stale.code).toBe("confirmation_stale");
      expect(await grantListed(signed.app)).toBe(true);
      expect(ids(await dataOf(owner, vendor))).toEqual(items);

      // The witness: the confirmation that names the webhook ends the app.
      const ended = toolResult(
        await callTool(mcp, "marfa_end_sign_in", {
          ...asked,
          confirm: shown.confirm as string,
        }),
      );
      expect(ended.ended).toBe(true);
    } finally {
      await mcp.close();
    }
  });
});

async function appWithOwnTable(): Promise<{
  vendor: string;
  contact: string;
  sheet: string;
}> {
  const vendor = freshVendor();
  const signed = await signedIn(REGISTERS);
  const contact = `${vendor}.contact`;
  const sheet = `${vendor}.sheet`;
  await registerType(signed.token, contact);
  ok(
    await answer(signed.token, "/types", {
      method: "POST",
      body: {
        id: sheet,
        version: 1,
        parent: "core.table",
        fields: { owner: { type: "string" } },
      },
    }),
    201,
  );
  ok(
    await answer(signed.token, "/items", {
      method: "POST",
      body: {
        type: sheet,
        properties: {
          title: "people",
          columns: { who: { type: "item", type_constraints: [contact] } },
        },
      },
    }),
    201,
  );
  await createItem(signed.token, contact, "someone");
  return { vendor, contact, sheet };
}

function browserDelete(vendor: string, headers: Record<string, string>) {
  return fetch(`${server.apiUrl}/app-vendors/${vendor}/data`, {
    method: "DELETE",
    headers: { cookie, ...headers },
  });
}

describe("what a vendor's removal judges", () => {
  it("removes a vendor whose own table item has a column naming one of its types, for the local command, a key and the browser session", async () => {
    const byLocal = await appWithOwnTable();
    const local = await controlRequest(
      server.controlSocket,
      `/app-vendors/${byLocal.vendor}/data`,
      { method: "DELETE" },
    );
    expect(local.status, JSON.stringify(local.body)).toBe(200);
    expect(local.body.removed_items).toBe(2);
    expect(await typeExists(byLocal.sheet)).toBe(false);

    const byKey = await appWithOwnTable();
    const taken = await removed(owner, byKey.vendor);
    expect(taken.removed_items).toBe(2);
    expect(taken.removed_types).toBe(2);

    const byBrowser = await appWithOwnTable();
    const answered = await browserDelete(byBrowser.vendor, { origin });
    expect(answered.status, await answered.clone().text()).toBe(200);
    expect(((await answered.json()) as Removed).removed_types).toBe(2);
    expect(await typeExists(byBrowser.contact)).toBe(false);
  });

  it("refuses with 409 type_in_use while a table item outside the vendor has a column naming one of its types", async () => {
    const { vendor, contact } = await appWithOwnTable();
    const person = await mint(["items.purge"], {
      "core.table": "write",
      "app.*": "read",
    });
    const outside = ok(
      await answer(person, "/items", {
        method: "POST",
        body: {
          type: "core.table",
          properties: {
            title: "outside",
            columns: { who: { type: "item", type_constraints: [contact] } },
          },
        },
      }),
      201,
    ).item as { id: string };
    const error = refused(await removeData(owner, vendor), 409);
    expect(error.code).toBe("type_in_use");
    expect(error.details?.columns).toEqual(["core.table.table.who"]);
    expect(await typeExists(contact)).toBe(true);
    expect((await dataOf(owner, vendor)).data.length).toBe(2);

    // The witness: with the outside table gone, the same removal goes through.
    ok(await answer(person, `/items/${outside.id}`, { method: "DELETE" }));
    ok(
      await answer(person, `/items/${outside.id}/purge`, {
        method: "POST",
      }),
    );
    expect((await removed(owner, vendor)).removed_types).toBe(2);
  });

  it("lists and removes the items of a type deleted with force=true under the vendor", async () => {
    const { vendor, items } = await appWithData();
    const gone = `${vendor}.cache`;
    const held = ok(await answer(server.managementKey, `/types/${gone}`));
    ok(
      await answer(
        owner,
        `/types/${gone}?force=true&revision=${String(held.revision)}`,
        { method: "DELETE" },
      ),
    );
    expect(await typeExists(gone)).toBe(false);
    const listed = await dataOf(owner, vendor);
    expect(ids(listed)).toEqual(items);
    expect(listed.types).toContainEqual(
      expect.objectContaining({ type: gone, archived: 1 }),
    );

    const taken = await removed(owner, vendor);
    expect(taken.removed_items).toBe(items.length);
    expect(taken.remaining_items).toBe(0);
    expect((await dataOf(owner, vendor)).data).toEqual([]);
  });
});

describe("a vendor's data and the caller's type map", () => {
  it("refuses a key whose map does not reach the vendor's types its list, its removal and remove_data, and changes nothing", async () => {
    const { vendor, signed, items, types } = await appWithData();
    const blind = await mint(["grants.manage", "items.purge", "schema.write"]);
    refusedReach(
      await answer(blind, `/app-vendors/${vendor}/data`),
      vendor,
      "read",
      "use a key that holds it",
    );
    refusedReach(
      await removeData(blind, vendor),
      vendor,
      "write",
      "use a key that holds it",
    );
    const grant = await grantOf(signed.app);
    expect(
      refused(
        await answer(blind, `/grants/${grant.id}?remove_data=true`, {
          method: "DELETE",
        }),
        403,
      ).code,
    ).toBe("type_not_permitted");
    expect(await grantListed(signed.app)).toBe(true);
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
    for (const type of types) expect(await typeExists(type)).toBe(true);

    // The witness: the same key with read on the vendor's types lists them.
    const reader = await mint(["grants.manage"], { [`${vendor}.*`]: "read" });
    expect(ids(await dataOf(reader, vendor))).toEqual(items);
  });

  it("refuses a removal that would delete types to a key without schema.write before it removes anything", async () => {
    const { vendor, items, types } = await appWithData();
    const noSchema = await mint(
      ["grants.manage", "sign_ins.manage", "items.purge"],
      {
        [`${vendor}.*`]: "write",
      },
    );
    const error = refused(await removeData(noSchema, vendor), 403);
    expect(error.details?.required_scope).toBe("schema.write");
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
    for (const type of types) expect(await typeExists(type)).toBe(true);

    // The witness: with schema.write the same map removes it.
    const withSchema = await mint(
      ["grants.manage", "items.purge", "schema.write"],
      { [`${vendor}.*`]: "write" },
    );
    expect((await removed(withSchema, vendor)).removed_types).toBe(
      types.length,
    );
  });

  it("refuses a key whose map reads but cannot write the vendor's types its removal and remove_data, and changes nothing", async () => {
    const { vendor, signed, items, types } = await appWithData();
    const reader = await mint(
      ["grants.manage", "items.purge", "schema.write"],
      {
        [`${vendor}.*`]: "read",
      },
    );
    // The witness: the key reads every type under the vendor.
    expect(ids(await dataOf(reader, vendor))).toEqual(items);

    refusedReach(
      await removeData(reader, vendor),
      vendor,
      "write",
      "use a key that holds it",
    );
    const grant = await grantOf(signed.app);
    expect(
      refused(
        await answer(reader, `/grants/${grant.id}?remove_data=true`, {
          method: "DELETE",
        }),
        403,
      ).code,
    ).toBe("type_not_permitted");
    expect(await grantListed(signed.app)).toBe(true);
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
    for (const type of types) expect(await typeExists(type)).toBe(true);
  });

  it("judges a key by its level on every type under a vendor once no type is registered or held there", async () => {
    const vendor = freshVendor();
    const signed = await signedIn(REGISTERS);
    const setting = `${vendor}.setting`;
    await registerType(signed.token, setting);
    await createItem(signed.token, setting, "one");
    const purging = ["grants.manage", "items.purge", "schema.write"];
    const byType = await mint(purging, { [setting]: "write" });
    const reader = await mint(purging, { [`${vendor}.*`]: "read" });
    // The witness: while the vendor has the one type, a key that names it removes it.
    expect((await removed(byType, vendor)).removed_types).toBe(1);

    expect((await dataOf(reader, vendor)).types).toEqual([]);
    for (const key of [byType, reader]) {
      refusedReach(
        await removeData(key, vendor),
        vendor,
        "write",
        "use a key that holds it",
      );
    }
    refusedReach(
      await answer(byType, `/app-vendors/${vendor}/data`),
      vendor,
      "read",
      "use a key that holds it",
    );
    const wider = await mint(purging, { "*": "write" });
    expect((await removed(wider, vendor)).removed_items).toBe(0);
    const session = await fetch(`${server.apiUrl}/app-vendors/${vendor}/data`, {
      headers: { cookie },
    });
    expect(session.status).toBe(200);
  });

  it("refuses remove_data at DELETE /grants/{id} to a key without schema.write, and ends nothing", async () => {
    const { vendor, signed, items, types } = await appWithData();
    const grant = await grantOf(signed.app);
    const noSchema = await mint(["grants.manage", "items.purge"], {
      [`${vendor}.*`]: "write",
    });
    const error = refused(
      await answer(noSchema, `/grants/${grant.id}?remove_data=true`, {
        method: "DELETE",
      }),
      403,
    );
    expect(error.details?.required_scope).toBe("schema.write");
    expect(await grantListed(signed.app)).toBe(true);
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
    for (const type of types) expect(await typeExists(type)).toBe(true);

    // The witness: with schema.write the same map ends the app with its data.
    const withSchema = await mint(
      ["grants.manage", "items.purge", "schema.write"],
      { [`${vendor}.*`]: "write" },
    );
    ok(
      await answer(withSchema, `/grants/${grant.id}?remove_data=true`, {
        method: "DELETE",
      }),
    );
    expect(await grantListed(signed.app)).toBe(false);
    expect((await dataOf(owner, vendor)).data).toEqual([]);
  });
});

describe("an app's hidden data over MCP and the caller's type map", () => {
  it("refuses marfa_app_data and remove_data in marfa_end_sign_in to a key whose map does not reach the vendor's types", async () => {
    const { vendor, signed, items } = await appWithData();
    const grant = await grantOf(signed.app);
    const blind = await mint([
      "grants.manage",
      "items.purge",
      "schema.write",
      "sign_ins.manage",
    ]);
    const mcp = await connectMcp(
      server.apiUrl,
      blind,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const listing = toolError(
        await callTool(mcp, "marfa_app_data", { vendor }),
      );
      expect(listing.code).toBe("type_not_permitted");
      const ending = toolError(
        await callTool(mcp, "marfa_end_sign_in", {
          id: grant.id,
          remove_data: true,
        }),
      );
      expect(ending.code).toBe("type_not_permitted");
      // The witness: the same key previews ending the app without its data.
      const kept = toolResult(
        await callTool(mcp, "marfa_end_sign_in", { id: grant.id }),
      );
      expect(typeof kept.confirm).toBe("string");
    } finally {
      await mcp.close();
    }
    expect(await grantListed(signed.app)).toBe(true);
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
  });

  it("gives no confirmation in a marfa_app_data preview to a key that reads but cannot write the vendor's types, or lacks schema.write, and refuses the first remove_data in marfa_end_sign_in", async () => {
    const { vendor, signed, items } = await appWithData();
    const grant = await grantOf(signed.app);
    const purging = [
      "grants.manage",
      "items.purge",
      "schema.write",
      "sign_ins.manage",
    ];
    const preview = async (key: string) => {
      const mcp = await connectMcp(
        server.apiUrl,
        key,
        "2026-07-28",
        "/mcp/admin",
      );
      try {
        return toolResult(await callTool(mcp, "marfa_app_data", { vendor }));
      } finally {
        await mcp.close();
      }
    };

    // The witness: write on the vendor's types and schema.write give a confirmation.
    const writer = await mint(purging, { [`${vendor}.*`]: "write" });
    expect(typeof (await preview(writer)).confirm).toBe("string");

    const reader = await mint(purging, { [`${vendor}.*`]: "read" });
    const read = await preview(reader);
    expect(read.items).toBe(items.length);
    expect(read.confirm).toBeUndefined();
    expect(read.next).toContain("write");

    const noSchema = await mint(
      purging.filter((permission) => permission !== "schema.write"),
      { [`${vendor}.*`]: "write" },
    );
    const unschema = await preview(noSchema);
    expect(unschema.items).toBe(items.length);
    expect(unschema.confirm).toBeUndefined();
    expect(unschema.next).toContain("schema.write");

    const mcp = await connectMcp(
      server.apiUrl,
      reader,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const ending = toolError(
        await callTool(mcp, "marfa_end_sign_in", {
          id: grant.id,
          remove_data: true,
        }),
      );
      expect(ending.code).toBe("type_not_permitted");
    } finally {
      await mcp.close();
    }
    expect(await grantListed(signed.app)).toBe(true);
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
  });
});

describe("another app's hidden data over MCP from a sign-in", () => {
  it("deletes it with marfa_app_data and marfa_end_sign_in for a sign-in with app.*:write, and asks one without app.* for the scope it lacks", async () => {
    const first = await appWithData();
    const second = await appWithData();
    const grant = await grantOf(second.signed.app);
    const deletes = { vendor: first.vendor };
    const ends = { id: grant.id, remove_data: true };

    const without = await signedIn(`${MANAGES} *:write`);
    for (const [name, args, scope] of [
      ["marfa_app_data", deletes, `${first.vendor}.*:read`],
      ["marfa_end_sign_in", ends, `${second.vendor}.*:write`],
    ] as const) {
      const challenged = await fetch(`${origin}/mcp/admin`, {
        method: "POST",
        headers: {
          authorization: `Bearer ${without.token}`,
          "content-type": "application/json",
          accept: "application/json, text/event-stream",
        },
        body: JSON.stringify({
          jsonrpc: "2.0",
          id: 1,
          method: "tools/call",
          params: { name, arguments: args },
        }),
      });
      expect(challenged.status, name).toBe(403);
      const header = challenged.headers.get("www-authenticate");
      expect(header, name).toContain('error="insufficient_scope"');
      expect(header, name).toContain(`scope="${scope}"`);
      await challenged.body?.cancel();
    }
    expect(ids(await dataOf(owner, first.vendor))).toEqual(first.items);
    expect(await grantListed(second.signed.app)).toBe(true);

    const everyApp = await signedIn(`${MANAGES} app.*:write`);
    const mcp = await connectMcp(
      server.apiUrl,
      everyApp.token,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const preview = toolResult(
        await callTool(mcp, "marfa_app_data", deletes),
      );
      const done = toolResult(
        await callTool(mcp, "marfa_app_data", {
          ...deletes,
          confirm: preview.confirm as string,
        }),
      );
      expect(done.removed_items).toBe(first.items.length);
      expect(done.remaining_items).toBe(0);

      const ending = toolResult(await callTool(mcp, "marfa_end_sign_in", ends));
      toolResult(
        await callTool(mcp, "marfa_end_sign_in", {
          ...ends,
          confirm: ending.confirm as string,
        }),
      );
    } finally {
      await mcp.close();
    }
    expect((await dataOf(owner, first.vendor)).data).toEqual([]);
    expect((await dataOf(owner, second.vendor)).data).toEqual([]);
    expect(await grantListed(second.signed.app)).toBe(false);
  });
});

describe("repeating a marfa_app_data confirmation", () => {
  it("answers a repeated confirmation with what it removed, and no remaining_items once a type the key cannot read is registered under the vendor", async () => {
    const vendor = freshVendor();
    const signed = await signedIn(REGISTERS);
    const setting = `${vendor}.setting`;
    await registerType(signed.token, setting);
    await createItem(signed.token, setting, "one");
    const narrow = await mint(
      ["grants.manage", "items.purge", "schema.write"],
      { [`${vendor}.*`]: "write", [`${vendor}.later`]: "none" },
    );
    const mcp = await connectMcp(
      server.apiUrl,
      narrow,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const preview = toolResult(
        await callTool(mcp, "marfa_app_data", { vendor }),
      );
      const confirm = preview.confirm as string;
      const done = toolResult(
        await callTool(mcp, "marfa_app_data", { vendor, confirm }),
      );
      expect(done.removed_items).toBe(1);
      expect(done.remaining_items).toBe(0);

      // The witness: a repeat while the key still reads the vendor counts what is left.
      const again = toolResult(
        await callTool(mcp, "marfa_app_data", { vendor, confirm }),
      );
      expect(again.already_done).toBe(true);
      expect(again.removed_items).toBe(1);
      expect(again.remaining_items).toBe(0);

      await registerType(signed.token, `${vendor}.later`);
      await createItem(signed.token, `${vendor}.later`, "later");
      const repeated = toolResult(
        await callTool(mcp, "marfa_app_data", { vendor, confirm }),
      );
      expect(repeated.already_done).toBe(true);
      expect(repeated.removed_items).toBe(1);
      expect(repeated.remaining_items).toBeUndefined();
    } finally {
      await mcp.close();
    }
    expect((await dataOf(owner, vendor)).data.length).toBe(1);
  });
});

async function appWithTwoVendors(): Promise<{
  signed: Signed;
  first: string;
  second: string;
  types: string[];
}> {
  const base = freshVendor();
  const [first, second] = [`${base}a`, `${base}b`];
  const signed = await signedIn(REGISTERS);
  const contact = `${first}.contact`;
  const sheet = `${second}.sheet`;
  await registerType(signed.token, contact);
  ok(
    await answer(signed.token, "/types", {
      method: "POST",
      body: {
        id: sheet,
        version: 1,
        parent: "core.table",
        fields: { owner: { type: "string" } },
      },
    }),
    201,
  );
  ok(
    await answer(signed.token, "/items", {
      method: "POST",
      body: {
        type: sheet,
        properties: {
          title: "people",
          columns: { who: { type: "item", type_constraints: [contact] } },
        },
      },
    }),
    201,
  );
  await createItem(signed.token, contact, "someone");
  return { signed, first, second, types: [contact, sheet] };
}

describe("removing the data of an app holding two vendors", () => {
  it("ends an app with remove_data while a table column under one of its vendors names a type under another", async () => {
    const { signed, first, second, types } = await appWithTwoVendors();
    const grant = await grantOf(signed.app);
    expect([...grant.vendors].sort()).toEqual([first, second]);
    ok(
      await answer(owner, `/grants/${grant.id}?remove_data=true`, {
        method: "DELETE",
      }),
    );
    expect(await grantListed(signed.app)).toBe(false);
    expect((await dataOf(owner, first)).data).toEqual([]);
    expect((await dataOf(owner, second)).data).toEqual([]);
    for (const type of types) expect(await typeExists(type)).toBe(false);
  });
});

describe("an app's hidden data from the owner's browser", () => {
  it("lists and deletes a vendor's data for the owner's browser session, and refuses a delete without this instance's origin", async () => {
    const { vendor, items, types } = await appWithData();
    const listedByCookie = await fetch(
      `${server.apiUrl}/app-vendors/${vendor}/data`,
      { headers: { cookie } },
    );
    const page = (await listedByCookie.json()) as Listed;
    expect(listedByCookie.status, JSON.stringify(page)).toBe(200);
    expect(ids(page)).toEqual(items);

    for (const headers of [
      {},
      { origin: "http://elsewhere.invalid" },
    ] as Record<string, string>[]) {
      const refusedDelete = await browserDelete(vendor, headers);
      expect(refusedDelete.status, await refusedDelete.text()).toBe(403);
    }
    const otherInstance = await browserDelete(vendor, {
      origin,
      "x-marfa-instance-id": "01900000-0000-7000-8000-000000000000",
    });
    const changed = (await otherInstance.json()) as {
      error: { code: string };
    };
    expect(otherInstance.status, JSON.stringify(changed)).toBe(409);
    expect(changed.error.code).toBe("instance_changed");
    expect(ids(await dataOf(owner, vendor))).toEqual(items);

    const deleted = await browserDelete(vendor, { origin });
    expect(deleted.status, await deleted.clone().text()).toBe(200);
    expect((await deleted.json()) as Removed).toEqual({
      vendor,
      removed_items: items.length,
      removed_types: types.length,
      remaining_items: 0,
    });
  });

  // Moves the clock past fifteen minutes, so it signs the shared session in again for the cases after it.
  it("lists and deletes a vendor's data for a browser session only once it signed in within fifteen minutes", async () => {
    const { vendor, items, types } = await appWithData();
    const older = await signIn(server, origin);
    await server.advanceClock(16 * 60 * 1000);
    cookie = await signIn(server, origin);
    const asOlder = (session: string, method: "GET" | "DELETE") =>
      fetch(`${server.apiUrl}/app-vendors/${vendor}/data`, {
        method,
        headers: { cookie: session, origin },
      });

    for (const method of ["GET", "DELETE"] as const) {
      const refused = await asOlder(older, method);
      const body = (await refused.json()) as {
        error: { code: string; details?: { needs?: string } };
      };
      expect(refused.status, method).toBe(403);
      expect(body.error.code, method).toBe("forbidden");
      expect(body.error.details?.needs, method).toBe("recent_sign_in");
    }
    expect(ids(await dataOf(owner, vendor))).toEqual(items);

    const confirmed = await fetch(`${server.apiUrl}/auth/confirm`, {
      method: "POST",
      headers: { cookie: older, origin, "content-type": "application/json" },
      body: JSON.stringify({ password: TEST_OWNER.password }),
    });
    expect(confirmed.status, await confirmed.clone().text()).toBe(200);
    const renewed = sessionCookieOf(confirmed)!;
    expect(renewed).toBeTruthy();
    // The witness: the same request from the confirmed session lists and deletes.
    const listed = await asOlder(renewed, "GET");
    expect(listed.status).toBe(200);
    expect(ids((await listed.json()) as Listed)).toEqual(items);
    const deleted = await asOlder(renewed, "DELETE");
    expect(deleted.status, await deleted.clone().text()).toBe(200);
    expect(((await deleted.json()) as Removed).removed_types).toBe(
      types.length,
    );
  });
});

describe("an app's hidden data over MCP above one removal", () => {
  it("refuses a marfa_app_data confirmation once an item was added under a vendor holding more than 1,000 items", async () => {
    const vendor = freshVendor();
    const signed = await signedIn(REGISTERS);
    await registerType(signed.token, `${vendor}.setting`);
    await manyItems(signed.token, `${vendor}.setting`, BIG);
    const mcp = await connectMcp(
      server.apiUrl,
      owner,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const preview = toolResult(
        await callTool(mcp, "marfa_app_data", { vendor }),
      );
      expect(preview.items).toBe(BIG);
      await createItem(signed.token, `${vendor}.setting`, "the newest");
      const stale = toolError(
        await callTool(mcp, "marfa_app_data", {
          vendor,
          confirm: preview.confirm as string,
        }),
      );
      expect(stale.code).toBe("confirmation_stale");
      expect(
        (
          ok(
            await answer(owner, `/app-vendors/${vendor}/data?limit=1`),
          ) as unknown as Listed
        ).types[0]!.active,
      ).toBe(BIG + 1);

      // The witness: a fresh preview's confirmation removes the first page.
      const again = toolResult(
        await callTool(mcp, "marfa_app_data", { vendor }),
      );
      const done = toolResult(
        await callTool(mcp, "marfa_app_data", {
          vendor,
          confirm: again.confirm as string,
        }),
      );
      expect(done.removed_items).toBe(1_000);
    } finally {
      await mcp.close();
    }
  });

  it("refuses a marfa_end_sign_in preview with remove_data while the app holds more than 1,000 items, naming marfa_app_data", async () => {
    const vendor = freshVendor();
    const signed = await signedIn(REGISTERS);
    await registerType(signed.token, `${vendor}.setting`);
    await manyItems(signed.token, `${vendor}.setting`, BIG);
    const grant = await grantOf(signed.app);
    const mcp = await connectMcp(
      server.apiUrl,
      owner,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      // The witness: without remove_data the same preview gives a confirmation.
      const kept = toolResult(
        await callTool(mcp, "marfa_end_sign_in", { id: grant.id }),
      );
      expect(typeof kept.confirm).toBe("string");
      const error = toolError(
        await callTool(mcp, "marfa_end_sign_in", {
          id: grant.id,
          remove_data: true,
        }),
      );
      expect(error.code).toBe("bulk_cap_exceeded");
      expect(error.use_tool).toBe("marfa_app_data");
      expect(error.confirm).toBeUndefined();
    } finally {
      await mcp.close();
    }
    expect(await grantListed(signed.app)).toBe(true);
  });
});

const DOORS = ["/grants", "/owner/sign-ins"] as const;

interface Preview {
  kind: string;
  sign_in: { id: string };
  scopes: string[];
  webhooks: unknown[];
  webhooks_dropped?: Array<{ id: string; type_filter: string | null }>;
  keys?: Array<{ id: string }>;
  keys_kept?: number;
  data?: Array<{
    vendor: string;
    items: number;
    links: number;
    types: Array<{ type: string }>;
    still_used_by: unknown[];
  }>;
  token_chains: number;
  ends_this_connection: boolean;
  confirm: string;
}

const dry = (id: string, query = "") =>
  `/${id}?dry_run=true${query === "" ? "" : `&${query}`}`;

async function auditCount(action: string, resource: string): Promise<number> {
  const auditor = await mint(["audit.read"]);
  const page = ok(await answer(auditor, `/audit?action=${action}&limit=200`));
  return (page.data as Array<{ resource_id: string }>).filter(
    (row) => row.resource_id === resource,
  ).length;
}

describe("previewing the end of an app over HTTP", () => {
  it("answers what ending the app with remove_data would delete at both doors and changes nothing, where the same call without dry_run deletes it", async ({
    signal,
  }) => {
    // Every event after the stream's cursor is the sentinel's, or the real end's.
    const watcher = await mint([], { "app.*": "read", "core.*": "write" });
    const eventsAround = async (call: () => Promise<Answer>) =>
      withStreamAtCursor(server.apiUrl, watcher, { signal }, async (stream) => {
        const got = await call();
        const sentinel = await writeSentinel(server.apiUrl, watcher);
        const { events } = await collectToSentinel(stream, sentinel, signal);
        return {
          got,
          others: events.filter(
            (event) =>
              event.event !== "stream_live" && !announces(sentinel)(event),
          ),
        };
      });
    for (const door of DOORS) {
      const { vendor, signed, items, types } = await appWithData();
      const grant = await grantOf(signed.app);
      const url = `${door}${dry(grant.id, "remove_data=true")}`;
      const previewed = await eventsAround(() =>
        answer(owner, url, { method: "DELETE" }),
      );
      expect(previewed.others).toEqual([]);
      const body = ok(previewed.got);
      await expectMatchesSchema("DELETE", `${door}/{id}`, 200, body);
      const preview = body as unknown as Preview;
      expect(preview.kind).toBe("app");
      expect(preview.sign_in.id).toBe(grant.id);
      expect(preview.data).toEqual([
        {
          vendor,
          client_id: signed.app.clientId,
          items: items.length,
          links: 0,
          types: types.map((type) => ({
            type,
            active: expect.any(Number),
            archived: expect.any(Number),
            trashed: expect.any(Number),
          })),
          still_used_by: [],
        },
      ]);
      expect(preview.keys_kept).toBe(0);
      expect(typeof preview.confirm).toBe("string");
      expect(body.ok).toBeUndefined();

      expect(await grantListed(signed.app)).toBe(true);
      expect(ids(await dataOf(owner, vendor))).toEqual(items);
      for (const type of types) expect(await typeExists(type)).toBe(true);
      expect(await auditCount("auth.grant.revoked", signed.app.clientId)).toBe(
        0,
      );

      // The witness: the same call without dry_run puts events on the stream.
      const real = await eventsAround(() =>
        answer(owner, `${door}/${grant.id}?remove_data=true`, {
          method: "DELETE",
        }),
      );
      expect(ok(real.got).ok).toBe(true);
      expect(real.others.map((event) => event.event)).toContain("item.purged");
      expect(await grantListed(signed.app)).toBe(false);
      expect((await dataOf(owner, vendor)).data).toEqual([]);
      expect(await auditCount("auth.grant.revoked", signed.app.clientId)).toBe(
        1,
      );
    }
  });

  it("answers what marfa_end_sign_in previews for the same app, with and without revoke_keys, and names an app with no data", async () => {
    const base = freshVendor();
    const signed = await signedIn(`${REGISTERS} keys.mint`);
    for (const vendor of [`${base}a`, `${base}b`]) {
      await registerType(signed.token, `${vendor}.setting`);
      await createItem(signed.token, `${vendor}.setting`, vendor);
    }
    ok(
      await answer(signed.token, "/keys", {
        method: "POST",
        body: {
          label: "app-made",
          source: `app-made-${randomUUID().slice(0, 8)}`,
          type_permissions: {},
          permissions: [],
        },
      }),
      201,
    );
    const bare = await signedIn(REGISTERS);
    const mcp = await connectMcp(
      server.apiUrl,
      owner,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      for (const app of [signed.app, bare.app]) {
        const grant = await grantOf(app);
        for (const query of [
          "",
          "revoke_keys=true",
          "remove_data=true",
          "revoke_keys=true&remove_data=true",
        ]) {
          const asked = {
            id: grant.id,
            revoke_keys: query.includes("revoke_keys"),
            remove_data: query.includes("remove_data"),
          };
          const seen = toolResult(
            await callTool(mcp, "marfa_end_sign_in", asked),
          );
          for (const door of DOORS) {
            const over = ok(
              await answer(owner, `${door}${dry(grant.id, query)}`, {
                method: "DELETE",
              }),
            );
            const pick = (from: Record<string, unknown>) =>
              Object.fromEntries(
                [
                  "kind",
                  "sign_in",
                  "scopes",
                  "webhooks",
                  "keys",
                  "keys_kept",
                  "data",
                  "token_chains",
                  "ends_this_connection",
                ].map((name) => [name, from[name]]),
              );
            expect(pick(over), `${door} ${query}`).toEqual(pick(seen));
          }
        }
      }
    } finally {
      await mcp.close();
    }
  });

  it("ends the app and removes its data with the confirm its dry run gave, and ends nothing once an item was added or the call asks for more", async () => {
    for (const door of DOORS) {
      const { vendor, signed, items } = await appWithData();
      const grant = await grantOf(signed.app);
      const url = `${door}/${grant.id}`;
      const keptOnly = ok(
        await answer(owner, `${door}${dry(grant.id)}`, { method: "DELETE" }),
      ) as unknown as Preview;
      const shown = ok(
        await answer(owner, `${door}${dry(grant.id, "remove_data=true")}`, {
          method: "DELETE",
        }),
      ) as unknown as Preview;

      for (const [query, confirm] of [
        ["remove_data=true", keptOnly.confirm],
        ["", shown.confirm],
        ["revoke_keys=true&remove_data=true", shown.confirm],
        ["remove_data=true", "not-a-digest"],
      ] as const) {
        const stale = refused(
          await answer(
            owner,
            `${url}?${query === "" ? "" : `${query}&`}confirm=${confirm}`,
            { method: "DELETE" },
          ),
          409,
        );
        expect(stale.code).toBe("confirmation_stale");
      }
      await createItem(signed.token, `${vendor}.setting`, "written since");
      const changed = refused(
        await answer(
          owner,
          `${url}?remove_data=true&confirm=${shown.confirm}`,
          {
            method: "DELETE",
          },
        ),
        409,
      );
      expect(changed.code).toBe("confirmation_stale");
      expect(await grantListed(signed.app)).toBe(true);
      expect((await dataOf(owner, vendor)).data.length).toBe(items.length + 1);

      const again = ok(
        await answer(owner, `${door}${dry(grant.id, "remove_data=true")}`, {
          method: "DELETE",
        }),
      ) as unknown as Preview;
      const ended = ok(
        await answer(
          owner,
          `${url}?remove_data=true&confirm=${again.confirm}`,
          {
            method: "DELETE",
          },
        ),
      );
      expect(ended.ok).toBe(true);
      expect(await grantListed(signed.app)).toBe(false);
      expect((await dataOf(owner, vendor)).data).toEqual([]);
    }
  });

  it("refuses a dry run with a confirm or a dry_run that is neither true nor false or is named twice, 400, and ends nothing", async () => {
    const { vendor, signed, items } = await appWithData();
    const grant = await grantOf(signed.app);
    for (const door of DOORS) {
      for (const query of [
        "dry_run=true&confirm=x",
        "dry_run=yes",
        "dry_run=1",
        "dry_run=true&dry_run=true",
        "dry_run=false&dry_run=true",
        "confirm=a&confirm=b",
        "confirm=",
      ]) {
        const error = refused(
          await answer(owner, `${door}/${grant.id}?${query}`, {
            method: "DELETE",
          }),
          400,
        );
        expect(error.code, query).toBe("validation_error");
      }
    }
    expect(await grantListed(signed.app)).toBe(true);
    expect(ids(await dataOf(owner, vendor))).toEqual(items);
  });

  it("refuses a dry run as the call itself is refused, and previews a browser and a key at the door that ends them", async () => {
    const { vendor, signed, items } = await appWithData();
    const grant = await grantOf(signed.app);
    const noPurge = await mint(["grants.manage", "sign_ins.manage"], {
      "app.*": "write",
    });
    const noSchema = await mint(["grants.manage", "items.purge"], {
      [`${vendor}.*`]: "write",
    });
    const blind = await mint([
      "grants.manage",
      "sign_ins.manage",
      "items.purge",
      "schema.write",
    ]);
    const manager = await signedIn(MANAGES);
    const asks = `remove_data=true&dry_run=true`;
    for (const door of DOORS) {
      const at = `${door}/${grant.id}?${asks}`;
      const real = at.replace("&dry_run=true", "");
      for (const [credential, status, code] of [
        [noPurge, 403, "forbidden"],
        [blind, 403, "type_not_permitted"],
        [manager.token, 403, "type_not_permitted"],
      ] as const) {
        const error = refused(
          await answer(credential, at, { method: "DELETE" }),
          status,
        );
        expect(error.code).toBe(code);
        expect(
          refused(await answer(credential, real, { method: "DELETE" }), status)
            .code,
        ).toBe(code);
      }
    }
    expect(
      refused(
        await answer(noSchema, `/grants/${grant.id}?${asks}`, {
          method: "DELETE",
        }),
        403,
      ).details?.required_scope,
    ).toBe("schema.write");
    expect(
      refused(
        await answer(owner, `/grants/missing?${asks}`, { method: "DELETE" }),
        404,
      ).code,
    ).toBe("grant_not_found");
    expect(
      refused(
        await answer(owner, `/owner/sign-ins/missing?${asks}`, {
          method: "DELETE",
        }),
        404,
      ).code,
    ).toBe("sign_in_not_found");
    expect(await grantListed(signed.app)).toBe(true);
    expect(ids(await dataOf(owner, vendor))).toEqual(items);

    const listing = ok(await answer(owner, "/owner/sign-ins")) as {
      data: Array<{ id: string; kind: string }>;
    };
    const browser = listing.data.find((row) => row.kind === "browser")!;
    const minted = await controlRequest(server.controlSocket, "/keys", {
      method: "POST",
      body: {
        label: "to end",
        source: `to-end-${randomUUID().slice(0, 8)}`,
        permissions: [],
        type_permissions: {},
      },
    });
    const keyId = (minted.body as { id: string }).id;
    for (const [id, kind] of [
      [browser.id, "browser"],
      [keyId, "key"],
    ] as const) {
      const shown = ok(
        await answer(owner, `/owner/sign-ins${dry(id)}`, { method: "DELETE" }),
      ) as unknown as Preview;
      expect(shown.kind).toBe(kind);
      expect(shown.sign_in.id).toBe(id);
      expect(typeof shown.confirm).toBe("string");
      for (const query of ["remove_data=true", "revoke_keys=true"]) {
        const preview = refused(
          await answer(owner, `/owner/sign-ins${dry(id, query)}`, {
            method: "DELETE",
          }),
          400,
        );
        expect(preview.code).toBe("validation_error");
        const call = refused(
          await answer(owner, `/owner/sign-ins/${id}?${query}`, {
            method: "DELETE",
          }),
          400,
        );
        expect(preview).toEqual(call);
      }
      expect(
        refused(
          await answer(owner, `/grants${dry(id)}`, { method: "DELETE" }),
          404,
        ).code,
      ).toBe("grant_not_found");
    }
    expect(
      (await answer(minted.body.key as string, "/keys/current")).status,
    ).toBe(200);
    expect(
      (await answer(owner, `/owner/sign-ins/${keyId}`, { method: "DELETE" }))
        .status,
    ).toBe(200);
  });

  it("names a webhook one of the app's keys made on the app's types, and refuses a confirm given before it", async () => {
    for (const door of DOORS) {
      const { vendor, signed, items } = await appWithData(
        `${REGISTERS} keys.mint webhooks.manage`,
      );
      const grant = await grantOf(signed.app);
      const key = ok(
        await answer(signed.token, "/keys", {
          method: "POST",
          body: {
            label: "hooks",
            source: `hooks-${randomUUID().slice(0, 8)}`,
            type_permissions: { [`${vendor}.*`]: "read" },
            permissions: ["webhooks.manage"],
          },
        }),
        201,
      ).key as string;
      const previewed = async () => {
        const body = ok(
          await answer(owner, `${door}${dry(grant.id, "remove_data=true")}`, {
            method: "DELETE",
          }),
        );
        await expectMatchesSchema("DELETE", `${door}/{id}`, 200, body);
        return body as unknown as Preview;
      };
      const before = await previewed();
      expect(before.webhooks_dropped).toEqual([]);
      const without = ok(
        await answer(owner, `${door}${dry(grant.id)}`, { method: "DELETE" }),
      ) as unknown as Preview;
      expect(without.webhooks_dropped).toBeUndefined();

      const hook = ok(
        await answer(key, "/webhooks", {
          method: "POST",
          body: {
            url: "http://receiver.invalid/app-key",
            events: ["item.created"],
            type_filter: `${vendor}.setting`,
          },
        }),
        201,
      );
      const hooked = async () =>
        (ok(await answer(key, "/webhooks")).data as Array<{ id: string }>).some(
          (one) => one.id === hook.id,
        );

      const shown = await previewed();
      expect(shown.webhooks).toEqual([]);
      expect(shown.webhooks_dropped).toEqual([
        expect.objectContaining({
          id: hook.id,
          type_filter: `${vendor}.setting`,
        }),
      ]);
      expect(shown.confirm).not.toBe(before.confirm);

      const stale = refused(
        await answer(
          owner,
          `${door}/${grant.id}?remove_data=true&confirm=${before.confirm}`,
          { method: "DELETE" },
        ),
        409,
      );
      expect(stale.code).toBe("confirmation_stale");
      expect(await hooked()).toBe(true);
      expect(await grantListed(signed.app)).toBe(true);
      expect(ids(await dataOf(owner, vendor))).toEqual(items);

      // The witness: the confirm that names the webhook ends the app and drops it.
      ok(
        await answer(
          owner,
          `${door}/${grant.id}?remove_data=true&confirm=${shown.confirm}`,
          { method: "DELETE" },
        ),
      );
      expect(await hooked()).toBe(false);
      expect(await grantListed(signed.app)).toBe(false);
    }
  });

  it("refuses at one point whatever the door: the cap first, then the type another credential's webhook names", async () => {
    const vendor = freshVendor();
    const signed = await signedIn(REGISTERS);
    await registerType(signed.token, `${vendor}.setting`);
    await manyItems(signed.token, `${vendor}.setting`, BIG);
    const person = await mint(["webhooks.manage"], { "app.*": "read" });
    ok(
      await answer(person, "/webhooks", {
        method: "POST",
        body: {
          url: "http://receiver.invalid/order",
          events: ["item.created"],
          type_filter: `${vendor}.setting`,
        },
      }),
      201,
    );
    const grant = await grantOf(signed.app);
    const mcp = await connectMcp(
      server.apiUrl,
      owner,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      for (const door of DOORS) {
        for (const query of [
          `${dry(grant.id, "remove_data=true")}`,
          `/${grant.id}?remove_data=true`,
          `/${grant.id}?remove_data=true&confirm=anything`,
        ]) {
          const error = refused(
            await answer(owner, `${door}${query}`, { method: "DELETE" }),
            400,
          );
          expect(error.code, `${door}${query}`).toBe("bulk_cap_exceeded");
        }
      }
      const over = toolError(
        await callTool(mcp, "marfa_end_sign_in", {
          id: grant.id,
          remove_data: true,
        }),
      );
      expect(over.code).toBe("bulk_cap_exceeded");
    } finally {
      await mcp.close();
    }
    expect(await grantListed(signed.app)).toBe(true);

    // The witness: below the cap the same webhook is what refuses, at every door.
    const small = await appWithData();
    ok(
      await answer(person, "/webhooks", {
        method: "POST",
        body: {
          url: "http://receiver.invalid/order-small",
          events: ["item.created"],
          type_filter: `${small.vendor}.setting`,
        },
      }),
      201,
    );
    const smallGrant = await grantOf(small.signed.app);
    for (const door of DOORS) {
      for (const query of [
        dry(smallGrant.id, "remove_data=true"),
        `/${smallGrant.id}?remove_data=true`,
      ]) {
        const error = refused(
          await answer(owner, `${door}${query}`, { method: "DELETE" }),
          409,
        );
        expect(error.code, `${door}${query}`).toBe("type_in_use");
      }
    }
  });

  it("refuses a dry run with remove_data while the app holds more than 1,000 items, and ends nothing", async () => {
    const vendor = freshVendor();
    const signed = await signedIn(REGISTERS);
    await registerType(signed.token, `${vendor}.setting`);
    await manyItems(signed.token, `${vendor}.setting`, BIG);
    const grant = await grantOf(signed.app);
    for (const door of DOORS) {
      // The witness: without remove_data the same dry run answers.
      ok(await answer(owner, `${door}${dry(grant.id)}`, { method: "DELETE" }));
      const error = refused(
        await answer(owner, `${door}${dry(grant.id, "remove_data=true")}`, {
          method: "DELETE",
        }),
        400,
      );
      expect(error.code).toBe("bulk_cap_exceeded");
      expect(error.details?.cap).toBe(1_000);
    }
    expect(await grantListed(signed.app)).toBe(true);
  });
});

async function hookKey(signed: Signed, vendor: string): Promise<string> {
  return ok(
    await answer(signed.token, "/keys", {
      method: "POST",
      body: {
        label: "hooks",
        source: `hooks-${randomUUID().slice(0, 8)}`,
        type_permissions: { [`${vendor}.*`]: "read" },
        permissions: ["webhooks.manage"],
      },
    }),
    201,
  ).key as string;
}

async function personWithNote(): Promise<{ person: string; note: string }> {
  const person = await mint(
    [],
    { "core.note": "write", "app.*": "write" },
    { about: "write" },
  );
  return { person, note: await createItem(person, "core.note", "about it") };
}

async function link(person: string, from: string, to: string): Promise<string> {
  const made = ok(
    await answer(person, "/edges", {
      method: "POST",
      body: { from_id: from, to_id: to, edge_type: "about" },
    }),
    201,
  );
  return (made.edge as { id: string }).id;
}

async function linked(person: string, edge: string): Promise<boolean> {
  return (await answer(person, `/edges/${edge}`)).status === 200;
}

describe("the links and webhooks an app's data removal deletes", () => {
  it("counts the links between the app's items and other items in the dry run, and refuses a confirm given before one was made or removed", async () => {
    for (const door of DOORS) {
      const { vendor, signed, items } = await appWithData();
      const grant = await grantOf(signed.app);
      const { person, note } = await personWithNote();
      const previewed = async () => {
        const body = ok(
          await answer(owner, `${door}${dry(grant.id, "remove_data=true")}`, {
            method: "DELETE",
          }),
        );
        await expectMatchesSchema("DELETE", `${door}/{id}`, 200, body);
        return body as unknown as Preview;
      };
      const confirmed = (confirm: string) =>
        answer(
          owner,
          `${door}/${grant.id}?remove_data=true&confirm=${confirm}`,
          { method: "DELETE" },
        );
      const before = await previewed();
      expect(before.data![0]!.links).toBe(0);

      // A link between two of the app's own items goes with them and is not counted.
      await link(person, items[0]!, items[1]!);
      expect((await previewed()).data![0]!.links).toBe(0);

      const edge = await link(person, note, items[0]!);
      const shown = await previewed();
      expect(shown.data![0]!.links).toBe(1);
      expect(shown.confirm).not.toBe(before.confirm);

      const stale = refused(await confirmed(before.confirm), 409);
      expect(stale.code).toBe("confirmation_stale");
      expect(await linked(person, edge)).toBe(true);
      expect(await grantListed(signed.app)).toBe(true);
      expect(ids(await dataOf(owner, vendor))).toEqual(items);

      ok(await answer(person, `/edges/${edge}`, { method: "DELETE" }));
      const gone = refused(await confirmed(shown.confirm), 409);
      expect(gone.code).toBe("confirmation_stale");
      expect(await grantListed(signed.app)).toBe(true);

      // The witness: a confirm that names the link ends the app, drops the link and keeps the note.
      const again = await link(person, note, items[0]!);
      const named = await previewed();
      expect(named.data![0]!.links).toBe(1);
      ok(await confirmed(named.confirm));
      expect(await linked(person, again)).toBe(false);
      expect((await answer(person, `/items/${note}`)).status).toBe(200);
      expect(await grantListed(signed.app)).toBe(false);
    }
  });

  it("counts the links in a marfa_end_sign_in preview and refuses a confirmation given before one was made", async () => {
    const { signed, items } = await appWithData();
    const grant = await grantOf(signed.app);
    const { person, note } = await personWithNote();
    const mcp = await connectMcp(
      server.apiUrl,
      owner,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const asked = { id: grant.id, remove_data: true };
      const before = toolResult(
        await callTool(mcp, "marfa_end_sign_in", asked),
      );
      expect((before.data as Array<{ links: number }>)[0]!.links).toBe(0);
      const edge = await link(person, note, items[0]!);
      const shown = toolResult(await callTool(mcp, "marfa_end_sign_in", asked));
      expect((shown.data as Array<{ links: number }>)[0]!.links).toBe(1);
      const stale = toolError(
        await callTool(mcp, "marfa_end_sign_in", {
          ...asked,
          confirm: before.confirm as string,
        }),
      );
      expect(stale.code).toBe("confirmation_stale");
      expect(await linked(person, edge)).toBe(true);

      // The witness: the confirmation that counts the link ends the app.
      const ended = toolResult(
        await callTool(mcp, "marfa_end_sign_in", {
          ...asked,
          confirm: shown.confirm as string,
        }),
      );
      expect(ended.ended).toBe(true);
      expect(await linked(person, edge)).toBe(false);
    } finally {
      await mcp.close();
    }
  });

  it("previews the webhooks and links a marfa_app_data removal deletes, and refuses a confirmation given before either was made", async () => {
    const { vendor, signed, items } = await appWithData(
      `${REGISTERS} keys.mint webhooks.manage`,
    );
    const key = await hookKey(signed, vendor);
    const { person, note } = await personWithNote();
    const mcp = await connectMcp(
      server.apiUrl,
      owner,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const preview = async () =>
        toolResult(await callTool(mcp, "marfa_app_data", { vendor }));
      const before = await preview();
      expect(before.webhooks_dropped).toEqual([]);
      expect(before.links).toBe(0);

      const hook = ok(
        await answer(key, "/webhooks", {
          method: "POST",
          body: {
            url: "http://receiver.invalid/app-data-hook",
            events: ["item.created"],
            type_filter: `${vendor}.setting`,
          },
        }),
        201,
      );
      const hooked = await preview();
      expect(hooked.webhooks_dropped).toEqual([
        expect.objectContaining({ id: hook.id }),
      ]);
      expect(hooked.confirm).not.toBe(before.confirm);
      const noHook = toolError(
        await callTool(mcp, "marfa_app_data", {
          vendor,
          confirm: before.confirm as string,
        }),
      );
      expect(noHook.code).toBe("confirmation_stale");
      expect(ids(await dataOf(owner, vendor))).toEqual(items);

      const edge = await link(person, note, items[0]!);
      const shown = await preview();
      expect(shown.links).toBe(1);
      expect(shown.confirm).not.toBe(hooked.confirm);
      const noLink = toolError(
        await callTool(mcp, "marfa_app_data", {
          vendor,
          confirm: hooked.confirm as string,
        }),
      );
      expect(noLink.code).toBe("confirmation_stale");
      expect(await linked(person, edge)).toBe(true);
      expect(ids(await dataOf(owner, vendor))).toEqual(items);

      // The witness: the confirmation that names both removes the data, the webhook and the link.
      const done = toolResult(
        await callTool(mcp, "marfa_app_data", {
          vendor,
          confirm: shown.confirm as string,
        }),
      );
      expect(done.removed_items).toBe(items.length);
      expect(await linked(person, edge)).toBe(false);
      expect(
        (ok(await answer(key, "/webhooks")).data as Array<{ id: string }>).some(
          (one) => one.id === hook.id,
        ),
      ).toBe(false);
      expect((await answer(person, `/items/${note}`)).status).toBe(200);
    } finally {
      await mcp.close();
    }
  });

  it("gives the webhooks a marfa_end_sign_in removal drops a share of the answer of their own, counting those that do not fit", async () => {
    const { vendor, signed } = await appWithData(
      `${REGISTERS} keys.mint webhooks.manage`,
    );
    const grant = await grantOf(signed.app);
    const long = "a".repeat(17_000);
    ok(
      await answer(signed.token, "/webhooks", {
        method: "POST",
        body: {
          url: `https://hooks.example.com/${long}`,
          events: ["item.created"],
        },
      }),
      201,
    );
    ok(
      await answer(signed.token, "/keys", {
        method: "POST",
        body: {
          label: long,
          source: `long-${randomUUID().slice(0, 8)}`,
          permissions: [],
        },
      }),
      201,
    );
    const key = await hookKey(signed, vendor);
    const named = ok(
      await answer(key, "/webhooks", {
        method: "POST",
        body: {
          url: `http://receiver.invalid/${"b".repeat(3_000)}`,
          events: ["item.created"],
          type_filter: `${vendor}.setting`,
        },
      }),
      201,
    );
    const mcp = await connectMcp(
      server.apiUrl,
      owner,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const shown = toolResult(
        await callTool(mcp, "marfa_end_sign_in", {
          id: grant.id,
          revoke_keys: true,
          remove_data: true,
        }),
      );
      expect(shown.webhooks_dropped).toEqual([
        expect.objectContaining({ id: named.id }),
      ]);
      expect(shown.webhooks_dropped_left_out).toBeUndefined();
      expect(shown.webhooks_left_out).toBe(1);
      expect(shown.keys_left_out).toBe(2);
      expect(JSON.stringify(shown).length).toBeLessThan(40_000);
    } finally {
      await mcp.close();
    }
  });

  it("fits the webhooks a marfa_app_data removal drops to the answer, counting those that do not fit", async () => {
    const { vendor, signed } = await appWithData(
      `${REGISTERS} keys.mint webhooks.manage`,
    );
    const key = await hookKey(signed, vendor);
    const made: string[] = [];
    // Three URLs this long can't all fit the 40,000-character answer.
    for (const letter of ["a", "b", "c"]) {
      const hook = ok(
        await answer(key, "/webhooks", {
          method: "POST",
          body: {
            url: `http://receiver.invalid/${letter.repeat(17_000)}`,
            events: ["item.created"],
            type_filter: `${vendor}.setting`,
          },
        }),
        201,
      );
      made.push(hook.id as string);
    }
    const mcp = await connectMcp(
      server.apiUrl,
      owner,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const shown = toolResult(
        await callTool(mcp, "marfa_app_data", { vendor }),
      );
      const listed = shown.webhooks_dropped as Array<{ id: string }>;
      expect(listed.length).toBeGreaterThan(0);
      expect(listed.length + (shown.webhooks_dropped_left_out as number)).toBe(
        made.length,
      );
      expect(listed.every((one) => made.includes(one.id))).toBe(true);
      expect(JSON.stringify(shown).length).toBeLessThan(40_000);
    } finally {
      await mcp.close();
    }
  });
});
