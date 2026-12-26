import { randomUUID } from "node:crypto";
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { ApiKeyResponse } from "../../client/types.js";
import {
  approvedApp,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";

// A server of its own: an app's key needs a person's approval, and an instance has one owner, which the shared server does not have.
let server: FreshServer | undefined;
let operator: MarfaClient;
let appClientId: string;
let appMade: ApiKeyResponse;

function asKey(key: ApiKeyResponse): MarfaClient {
  return new MarfaClient({ baseUrl: server!.apiUrl, apiKey: key.key });
}

async function answers(key: ApiKeyResponse) {
  const listed = await operator.listKeys();
  expect(listed.status).toBe(200);
  const current = await asKey(key).getCurrentKey();
  expect(current.status).toBe(200);
  const updated = await operator.updateKey(key.id, { label: `${key.label}-2` });
  expect(updated.status).toBe(200);
  return {
    mint: key,
    listing: listed.data.data.find((k) => k.id === key.id)!,
    current: current.data,
    update: updated.data,
  };
}

beforeAll(async () => {
  server = await bootFreshServer("key-oauth-client");
  operator = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
  const app = await approvedApp(server);
  appClientId = app.clientId;
  const minted = await new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: app.token,
  }).createKey({ label: "app-made", source: "app-made" });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  appMade = minted.data;
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

describe("oauth_client_id on a key answer", () => {
  it("names the client an app minted the key through, on every door that answers a key", async () => {
    const seen = await answers(appMade);
    expect(appClientId).toBeTruthy();
    for (const [door, key] of Object.entries(seen)) {
      expect(key.oauth_client_id, `the ${door} answer`).toBe(appClientId);
    }
  });

  it("is absent from a key no app minted, on every door that answers a key", async () => {
    // The witness: the same server gave an app's key the field above, so its
    // absence here is the server leaving it out and not a server that never
    // sends it.
    expect(appMade.oauth_client_id).toBe(appClientId);

    const byOperator = await operator.createKey({
      label: "by-operator",
      source: "by-operator",
    });
    expect(byOperator.status, JSON.stringify(byOperator.error)).toBe(201);
    const byAppKey = await asKey(appMade).createKey({
      label: "by-app-key",
      source: "by-app-key",
      type_permissions: { "core.note": "read" },
    });
    expect(byAppKey.status, JSON.stringify(byAppKey.error)).toBe(201);

    expect(byAppKey.data.oauth_client_id).toBe(appClientId);
    for (const answered of Object.values(await answers(byAppKey.data))) {
      expect(answered.oauth_client_id).toBe(appClientId);
    }
    for (const key of [byOperator.data]) {
      const seen = await answers(key);
      for (const [door, answered] of Object.entries(seen)) {
        expect(
          answered,
          `the ${door} answer for ${key.label}`,
        ).not.toHaveProperty("oauth_client_id");
      }
    }
  });
});

describe("a key an app made whose source names something else", () => {
  let app: MarfaClient;

  beforeAll(async () => {
    const approved = await approvedApp(server!, [
      "core.note:write",
      "keys.mint",
    ]);
    app = new MarfaClient({ baseUrl: server!.apiUrl, apiKey: approved.token });
  }, FRESH_SERVER_TIMEOUT_MS);

  async function keyFrom(
    maker: MarfaClient,
    source: string,
  ): Promise<ApiKeyResponse> {
    const minted = await maker.createKey({
      label: source,
      source,
      type_permissions: { "core.note": "write" },
    });
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    return minted.data;
  }

  async function sentBy(as: MarfaClient): Promise<string> {
    const sent = await as.uploadBlob(
      new TextEncoder().encode(randomUUID()),
      "text/plain",
    );
    expect(sent.status, JSON.stringify(sent.error)).toBe(201);
    return sent.data.hash;
  }

  async function readsOnceNamed(
    as: MarfaClient,
    hash: string,
  ): Promise<number> {
    const named = await as.createItem({
      type: "core.note",
      properties: { body: `![it](${hash})` },
    });
    expect(named.status, JSON.stringify(named.error)).toBe(201);
    return (await as.downloadBlob(hash)).status;
  }

  it("holds the uploads it sent and none of what its source names", async () => {
    const owners = await keyFrom(operator, `owners-${randomUUID()}`);
    const reused = `reused-${randomUUID()}`;
    const earlier = await keyFrom(app, reused);
    // The witness: a key an app made reads the bytes it sent.
    const own = await sentBy(asKey(earlier));
    expect(await readsOnceNamed(asKey(earlier), own)).toBe(200);
    const uploads = [
      [owners.id, await sentBy(asKey(owners))],
      ["local", await sentBy(operator)],
      [reused, await sentBy(asKey(earlier))],
    ] as const;
    expect((await operator.revokeKey(earlier.id)).status).toBe(200);
    for (const [source, hash] of uploads) {
      const named = await keyFrom(app, source);
      expect(await readsOnceNamed(asKey(named), hash), source).toBe(404);
      expect((await operator.revokeKey(named.id)).status).toBe(200);
    }
  });

  it("keeps its Idempotency-Key records apart from those of the key its source names", async () => {
    const owners = await keyFrom(operator, `owners-${randomUUID()}`);
    const named = await keyFrom(app, owners.id);
    const key = randomUUID();
    const written: string[] = [];
    for (const from of [named, owners, named]) {
      const answer = await asKey(from).rawRequest<{ item: { id: string } }>(
        "/items",
        {
          method: "POST",
          headers: { "Idempotency-Key": key },
          body: { type: "core.note", properties: { body: from.id } },
        },
      );
      expect(answer.status, JSON.stringify(answer.error)).toBe(201);
      written.push(answer.data.item.id);
    }
    expect(written[1]).not.toBe(written[0]);
    // The witness: the same key sent again is answered from its own record.
    expect(written[2]).toBe(written[0]);
  });
});
