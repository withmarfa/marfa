import { randomUUID } from "node:crypto";
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  approvedAppToken,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { connectorOn } from "../../utils/registered-connector.js";
import { HOUR_MS, movedClock } from "../../utils/moved-clock.js";

// A server of its own, whose clock the fixture moves past the expiry through the target interface rather than waiting for it.
let server: FreshServer;
let management: MarfaClient;
let owner: MarfaClient;
let moving: FreshServer;
let mover: MarfaClient;
let clock: ReturnType<typeof movedClock>;

const SOON = "2999-01-01T00:00:00.000Z";
const LATER = "2999-06-01T00:00:00.000Z";
const LATEST = "2999-12-01T00:00:00.000Z";
const PAST = "2001-01-01T00:00:00.000Z";

beforeAll(async () => {
  [server, moving] = await Promise.all([
    bootFreshServer("key-expiry"),
    bootFreshServer("key-expiry-clock"),
  ]);
  mover = new MarfaClient({
    baseUrl: moving.apiUrl,
    apiKey: moving.managementKey,
  });
  clock = movedClock(moving);
  management = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.managementKey,
  });
  owner = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await Promise.all([server.stop(), moving.stop()]);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

let sequence = 0;
function unique(label: string): string {
  sequence += 1;
  return `${label}-${String(sequence)}`;
}

async function mint(
  label: string,
  expiresAt?: string,
  client: MarfaClient = management,
): Promise<{ id: string; key: string; expires_at?: string | null }> {
  const name = unique(label);
  const minted = await client.createKey({
    label: name,
    source: name,
    permissions: ["audit.read"],
    ...(expiresAt === undefined ? {} : { expires_at: expiresAt }),
  });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  return minted.data;
}

async function mintingKey(expiresAt: string): Promise<MarfaClient> {
  const name = unique("minter");
  const minted = await management.createKey({
    label: name,
    source: name,
    permissions: ["keys.mint", "audit.read"],
    expires_at: expiresAt,
  });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  return new MarfaClient({ baseUrl: server.apiUrl, apiKey: minted.data.key });
}

async function expiryOf(id: string): Promise<string | null | undefined> {
  const listed = await management.listKeys();
  return listed.data.data.find((key) => key.id === id)?.expires_at;
}

const inAnHour = (): string => new Date(clock.now() + HOUR_MS).toISOString();

async function keyActions(id: string): Promise<string[]> {
  const listed = await mover.listAudit({ resource_id: id });
  expect(listed.status).toBe(200);
  return listed.data.data.map((entry) => entry.action);
}

describe("a key past its expires_at", () => {
  it("is refused 401, left out of the listing, and answered 404 key_not_found to an update or a revoke", async () => {
    const expiring = await mint("expiring", inAnHour(), mover);
    const lasting = await mint("lasting", undefined, mover);
    const bearer = new MarfaClient({
      baseUrl: moving.apiUrl,
      apiKey: expiring.key,
    });
    // The witness: before its expiry the key works and is listed.
    expect((await bearer.getCurrentKey()).status).toBe(200);
    expect((await mover.listKeys()).data.data.map((k) => k.id)).toContain(
      expiring.id,
    );

    await clock.advance(2 * HOUR_MS);

    const refused = await bearer.getCurrentKey();
    expect(refused.status).toBe(401);
    expect(refused.error?.error.code).toBe("unauthorized");
    const listed = (await mover.listKeys()).data.data.map((k) => k.id);
    expect(listed).not.toContain(expiring.id);
    expect(listed).toContain(lasting.id);

    const updated = await mover.updateKey(expiring.id, { label: "x" });
    expect(updated.status).toBe(404);
    expect(updated.error?.error.code).toBe("key_not_found");
    const revoked = await mover.revokeKey(expiring.id);
    expect(revoked.status).toBe(404);
    expect(revoked.error?.error.code).toBe("key_not_found");
    // No door lists an expired key, so the audit log is the witness that the
    // refused update and revoke changed nothing.
    expect(await keyActions(expiring.id)).toEqual(["key.create"]);

    // The witness that the refusals are the expiry's: the other key changes.
    expect(
      (await mover.updateKey(lasting.id, { label: "lasting-renamed" })).status,
    ).toBe(200);
  });

  it("is refused 401 once the expiry it was minted with comes", async () => {
    const minted = await mint("brief", inAnHour(), mover);
    const bearer = new MarfaClient({
      baseUrl: moving.apiUrl,
      apiKey: minted.key,
    });
    // The witness: the key works until its expiry.
    expect((await bearer.getCurrentKey()).status).toBe(200);

    await clock.advance(2 * HOUR_MS);
    expect((await bearer.getCurrentKey()).status).toBe(401);
  });

  it("names when it expired to a request bearing its own secret, and nothing to a secret no key holds", async () => {
    const minted = await mint("named", inAnHour(), mover);
    const bearer = new MarfaClient({
      baseUrl: moving.apiUrl,
      apiKey: minted.key,
    });
    await clock.advance(2 * HOUR_MS);

    const refused = await bearer.getCurrentKey();
    expect(refused.status).toBe(401);
    expect(refused.error?.error.code).toBe("unauthorized");
    expect(refused.error?.error.details).toEqual({
      expired_at: minted.expires_at,
    });
    expect(refused.error?.error.message).toContain(String(minted.expires_at));

    const last = minted.key.slice(-1) === "0" ? "1" : "0";
    const guessed = await new MarfaClient({
      baseUrl: moving.apiUrl,
      apiKey: `${minted.key.slice(0, -1)}${last}`,
    }).getCurrentKey();
    expect(guessed.status).toBe(401);
    expect(guessed.error?.error.code).toBe("unauthorized");
    expect(guessed.error?.error.details).toBeUndefined();
  });

  it("names no expiry once the key is revoked", async () => {
    const minted = await mint("revoked-after", inAnHour(), mover);
    const bearer = new MarfaClient({
      baseUrl: moving.apiUrl,
      apiKey: minted.key,
    });
    expect((await mover.revokeKey(minted.id)).status).toBe(200);
    await clock.advance(2 * HOUR_MS);
    const refused = await bearer.getCurrentKey();
    expect(refused.status).toBe(401);
    expect(refused.error?.error.details).toBeUndefined();
  });

  it("gives up its own source to the next mint, and holds it until then", async () => {
    const source = unique("lapsing-source");
    const lapsing = await mover.createKey({
      label: source,
      source,
      permissions: ["audit.read"],
      expires_at: inAnHour(),
    });
    expect(lapsing.status).toBe(201);
    const next = () =>
      mover.createKey({
        label: `${source}-next`,
        source,
        permissions: ["audit.read"],
      });

    // The witness: while the key stands, the source is its own.
    const held = await next();
    expect(held.status).toBe(409);
    expect(held.error?.error.code).toBe("conflict");

    await clock.advance(2 * HOUR_MS);
    // The witness: the lapse alone revokes nothing.
    const before = await mover.listAudit({
      action: "key.revoke",
      resource_id: lapsing.data.id,
    });
    expect(before.data.data).toHaveLength(0);
    const taken = await next();
    expect(taken.status).toBe(201);
    expect(taken.data.source).toBe(source);
    expect((await next()).status).toBe(409);

    const revoked = await mover.listAudit({
      action: "key.revoke",
      resource_id: lapsing.data.id,
    });
    expect(revoked.status).toBe(200);
    expect(revoked.data.data).toHaveLength(1);
    expect(revoked.data.data[0]?.resource_id).toBe(lapsing.data.id);
  });

  it("leaves a source a connector holds to keys.manage, and a source never used to keys.mint", async () => {
    const keepState = async (source: string, expiresAt?: string) => {
      const connector = await connectorOn(
        { apiUrl: moving.apiUrl, controlSocket: moving.controlSocket },
        source,
        {
          source,
          ...(expiresAt === undefined
            ? {}
            : { keyChanges: { expires_at: expiresAt } }),
        },
      );
      const process = randomUUID();
      const hold = await connector.client.takeConnectorHold(
        connector.id,
        process,
      );
      expect(hold.status, JSON.stringify(hold.error)).toBe(200);
      const written = await connector.client.replaceConnectorState(
        connector.id,
        { process, state: { cursor: "kept" } },
      );
      expect(written.status, JSON.stringify(written.error)).toBe(200);
      return connector;
    };
    // Nothing else of the source is left once its one agreed item is purged.
    const keepPurgedLink = async (source: string) => {
      const connector = await connectorOn(moving, source, {
        source,
        keyChanges: { type_permissions: { "core.note": "read" } },
      });
      const working = new MarfaClient({
        baseUrl: moving.apiUrl,
        apiKey: moving.workingKey,
      });
      const made = await working.createItem({
        type: "core.note",
        properties: { title: "agreed" },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      const { id } = made.data.item;
      const process = randomUUID();
      await connector.client.takeConnectorHold(connector.id, process);
      const agreed = await connector.client.writeConnectorAgreements(
        connector.id,
        {
          process,
          set: [{ item_id: id, waiting: false, record: {}, link: "record-1" }],
        },
      );
      expect(agreed.data?.written, JSON.stringify(agreed.error)).toBe(1);
      expect((await working.deleteItem(id)).status).toBe(200);
      expect((await working.purgeItem(id)).status).toBe(200);
      return connector;
    };
    const lapsed = unique("held-lapsed");
    const ended = unique("held-revoked");
    const linked = unique("held-purged-link");
    const lapsing = await keepState(lapsed, inAnHour());
    const revoking = await keepState(ended);
    expect((await mover.revokeKey(revoking.keyId)).status).toBe(200);
    const name = unique("mint-only");
    const minted = await mover.createKey({
      label: name,
      source: name,
      permissions: ["keys.mint"],
    });
    expect(minted.status).toBe(201);
    const minter = new MarfaClient({
      baseUrl: moving.apiUrl,
      apiKey: minted.data.key,
    });
    await clock.advance(2 * HOUR_MS);
    await lapsing.remove();
    await revoking.remove();
    await (await keepPurgedLink(linked)).remove();
    const named = (client: MarfaClient, source: string) =>
      client.createKey({ label: `${source}-next`, source, permissions: [] });

    for (const source of [lapsed, ended, linked]) {
      const refused = await named(minter, source);
      expect(refused.status).toBe(403);
      expect(refused.error?.error.code).toBe("forbidden");
      expect(refused.error?.error.details?.required_scope).toBe("keys.manage");
      expect(refused.error?.error.details?.source).toBe(source);
    }
    const unused = await named(minter, unique("never-used"));
    expect(unused.status, JSON.stringify(unused.error)).toBe(201);
    for (const source of [lapsed, ended, linked]) {
      const allowed = await named(mover, source);
      expect(allowed.status, JSON.stringify(allowed.error)).toBe(201);
      expect(allowed.data.source).toBe(source);
    }
  });

  it("answers 404 key_not_found to an update that would clear its expiry, and stays past it", async () => {
    const expiring = await mint("expired-clear", inAnHour(), mover);
    await clock.advance(2 * HOUR_MS);
    const cleared = await mover.updateKey(expiring.id, {
      expires_at: null,
    });
    expect(cleared.status).toBe(404);
    expect(cleared.error?.error.code).toBe("key_not_found");
    // No door lists an expired key, so the audit log is the witness that the
    // refused update changed nothing.
    expect(await keyActions(expiring.id)).toEqual(["key.create"]);
  });
});

describe("a key minted with an expiry", () => {
  it("is minted with the expiry named, and answers it in UTC on the mint, the listing and its own read", async () => {
    const minted = await mint("named", "2999-01-01T02:00:00+02:00");
    expect(minted.expires_at).toBe(SOON);

    const bearer = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: minted.key,
    });
    const current = await bearer.getCurrentKey();
    expect(current.status).toBe(200);
    expect(current.data.expires_at).toBe(SOON);
    expect(await expiryOf(minted.id)).toBe(SOON);
  });

  it("takes an expiry written with a lowercase t or z, as RFC 3339 allows, on a mint and on an update", async () => {
    const minted = await mint("lowercase", "2999-01-01t00:00:00z");
    expect(minted.expires_at).toBe(SOON);
    const updated = await management.updateKey(minted.id, {
      expires_at: "2998-12-01t02:00:00+02:00",
    });
    expect(updated.status, JSON.stringify(updated.error)).toBe(200);
    expect(await expiryOf(minted.id)).toBe("2998-12-01T00:00:00.000Z");
  });

  it("is minted with a null expiry where the caller has none and the body names none", async () => {
    const minted = await mint("unnamed");
    expect(minted.expires_at).toBeNull();
    const bearer = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: minted.key,
    });
    expect((await bearer.getCurrentKey()).data.expires_at).toBeNull();
    expect(await expiryOf(minted.id)).toBeNull();
  });

  it.each([
    ["is not a timestamp", "tomorrow"],
    ["is a date with no time", "2999-01-01"],
    ["has a time and no zone", "2999-01-01T00:00:00"],
    ["has no seconds", "2999-01-01T00:00Z"],
    ["has hour 24", "2999-01-01T24:00:00Z"],
    ["has an offset with no colon", "2999-01-01T00:00:00+0100"],
    ["has a UTC year of 10000", "9999-12-31T23:59:59-01:00"],
    ["is not ahead of now", PAST],
  ])(
    "refuses an expires_at that %s, naming the field, on a mint and on an update",
    async (_name, bad) => {
      const name = unique("refused");
      const refused = await management.createKey({
        label: name,
        source: name,
        permissions: ["audit.read"],
        expires_at: bad,
      });
      expect(refused.status).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
      expect(refused.error?.error.details?.field).toBe("expires_at");
      // The witness: the same mint without the expiry is taken, so the
      // refusal was the expiry's and nothing was minted behind it.
      const taken = await management.createKey({
        label: name,
        source: name,
        permissions: ["audit.read"],
      });
      expect(taken.status).toBe(201);

      const kept = await mint("refused-update", SOON);
      const update = await management.updateKey(kept.id, { expires_at: bad });
      expect(update.status).toBe(400);
      expect(update.error?.error.code).toBe("validation_error");
      expect(update.error?.error.details?.field).toBe("expires_at");
      expect(await expiryOf(kept.id)).toBe(SOON);
    },
  );
});

describe("changing a key's expiry", () => {
  it("replaces it, clears it with null, and leaves it as it was where the update names none", async () => {
    const key = await mint("changing");
    expect(key.expires_at).toBeNull();

    const given = await owner.updateKey(key.id, { expires_at: SOON });
    expect(given.status).toBe(200);
    expect(given.data.expires_at).toBe(SOON);

    const renamed = await owner.updateKey(key.id, { label: "renamed" });
    expect(renamed.data.expires_at).toBe(SOON);
    expect(await expiryOf(key.id)).toBe(SOON);

    const replaced = await owner.updateKey(key.id, { expires_at: LATER });
    expect(replaced.data.expires_at).toBe(LATER);

    const cleared = await owner.updateKey(key.id, { expires_at: null });
    expect(cleared.status).toBe(200);
    expect(cleared.data.expires_at).toBeNull();
    expect(await expiryOf(key.id)).toBeNull();
  });
});

describe("a key that expires", () => {
  it("mints a key that expires when its own does where the body names none, and no later where it names one", async () => {
    const minter = await mintingKey(LATER);
    const inherited = await mint("inherited", undefined, minter);
    expect(inherited.expires_at).toBe(LATER);

    const earlier = await mint("earlier", SOON, minter);
    expect(earlier.expires_at).toBe(SOON);
    const same = await mint("same", LATER, minter);
    expect(same.expires_at).toBe(LATER);

    const name = unique("later");
    const refused = await minter.createKey({
      label: name,
      source: name,
      permissions: ["audit.read"],
      expires_at: LATEST,
    });
    expect(refused.status).toBe(403);
    expect(refused.error?.error.code).toBe("forbidden");
  });

  it("neither lengthens nor clears the expiry of a key, its own included, and leaves the key as it was", async () => {
    const minter = await mintingKey(LATER);
    const made = await mint("held-short", SOON, minter);

    // The witness: it shortens another key, and its own.
    const shorter = await minter.updateKey(made.id, {
      expires_at: "2999-03-01T00:00:00.000Z",
    });
    expect(shorter.status).toBe(200);

    for (const bad of [LATEST, null]) {
      const refused = await minter.updateKey(made.id, { expires_at: bad });
      expect(refused.status, String(bad)).toBe(403);
      expect(refused.error?.error.code).toBe("forbidden");
    }
    expect(await expiryOf(made.id)).toBe("2999-03-01T00:00:00.000Z");

    const itself = (await minter.getCurrentKey()).data.id;
    for (const bad of [LATEST, null]) {
      const refused = await minter.updateKey(itself, { expires_at: bad });
      expect(refused.status, `its own ${String(bad)}`).toBe(403);
    }
    expect(await expiryOf(itself)).toBe(LATER);
  });

  it("gives a key that outlives it nothing more, unless the update names an expires_at no later than its own, and still narrows or relabels it", async () => {
    const minter = await mintingKey(LATER);
    const standing = await mint("outlives");
    const bearer = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: standing.key,
    });
    const wider = { permissions: ["keys.mint", "audit.read"] };
    const refusedForLife = (refused: {
      status: number;
      error?: { error: { code: string; details?: Record<string, unknown> } };
    }) => {
      expect(refused.status).toBe(403);
      expect(refused.error?.error.code).toBe("forbidden");
      expect(refused.error?.error.details?.expires_at).toBe(LATER);
    };

    // The witnesses: each way of naming a life longer than its own is refused.
    const name = unique("never");
    refusedForLife(
      await minter.createKey({
        label: name,
        source: name,
        permissions: ["audit.read"],
        expires_at: null,
      }),
    );
    refusedForLife(
      await minter.updateKey(standing.id, { ...wider, expires_at: null }),
    );
    const itself = (await minter.getCurrentKey()).data.id;
    refusedForLife(await minter.updateKey(itself, { expires_at: null }));

    refusedForLife(await minter.updateKey(standing.id, wider));
    const unchanged = await bearer.getCurrentKey();
    expect(unchanged.data.permissions).toEqual(["audit.read"]);
    expect(unchanged.data.expires_at).toBeNull();

    const relabeled = await minter.updateKey(standing.id, {
      label: "renamed",
      default_tier: "feed",
    });
    expect(relabeled.status, JSON.stringify(relabeled.error)).toBe(200);
    const narrowed = await minter.updateKey(standing.id, { permissions: [] });
    expect(narrowed.status, JSON.stringify(narrowed.error)).toBe(200);
    expect(narrowed.data.permissions).toEqual([]);
    expect(narrowed.data.expires_at).toBeNull();

    const bounded = await minter.updateKey(standing.id, {
      ...wider,
      expires_at: SOON,
    });
    expect(bounded.status, JSON.stringify(bounded.error)).toBe(200);
    expect(bounded.data.expires_at).toBe(SOON);
    expect(new Set(bounded.data.permissions)).toEqual(
      new Set(wider.permissions),
    );
  });

  it("widens a key that expires no later than it, and a key that never expires widens any key it reaches", async () => {
    const minter = await mintingKey(LATER);
    const shorter = await mint("shorter-lived", SOON);
    const widened = await minter.updateKey(shorter.id, {
      permissions: ["keys.mint", "audit.read"],
    });
    expect(widened.status, JSON.stringify(widened.error)).toBe(200);
    expect(widened.data.expires_at).toBe(SOON);

    const name = unique("lasting-minter");
    const lasting = await management.createKey({
      label: name,
      source: name,
      permissions: ["keys.mint", "audit.read"],
    });
    expect(lasting.status).toBe(201);
    const open = await mint("open");
    const opened = await new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: lasting.data.key,
    }).updateKey(open.id, { permissions: ["keys.mint", "audit.read"] });
    expect(opened.status, JSON.stringify(opened.error)).toBe(200);
    expect(opened.data.expires_at).toBeNull();
  });
});

async function managingKey(expiresAt?: string): Promise<MarfaClient> {
  const name = unique("manager");
  const made = await management.createKey({
    label: name,
    source: name,
    permissions: ["keys.manage"],
    ...(expiresAt === undefined ? {} : { expires_at: expiresAt }),
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return new MarfaClient({ baseUrl: server.apiUrl, apiKey: made.data.key });
}

describe("a key changed through keys.manage", () => {
  it("lengthens and clears the expiry of a key a key made, refuses either under narrow_only, and the key's secret still works", async () => {
    const manager = await managingKey();
    const target = await mint("managed", SOON);
    const bearer = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: target.key,
    });

    for (const bad of [LATER, null]) {
      const refused = await manager.updateKey(target.id, {
        expires_at: bad,
        narrow_only: true,
      });
      expect(refused.status, `narrow_only ${String(bad)}`).toBe(403);
      expect(refused.error?.error.code).toBe("forbidden");
    }
    expect(await expiryOf(target.id)).toBe(SOON);

    const lengthened = await manager.updateKey(target.id, {
      expires_at: LATER,
    });
    expect(lengthened.status, JSON.stringify(lengthened.error)).toBe(200);
    expect(lengthened.data.expires_at).toBe(LATER);
    const after = await bearer.getCurrentKey();
    expect(after.status, "the same secret after a later expiry").toBe(200);
    expect(after.data.expires_at).toBe(LATER);

    const cleared = await manager.updateKey(target.id, { expires_at: null });
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    expect(cleared.data.expires_at).toBeNull();
    const open = await bearer.getCurrentKey();
    expect(open.status, "the same secret after the expiry is cleared").toBe(
      200,
    );
    expect(open.data.expires_at).toBeNull();
  });

  it("lengthens a key up to its own expiry, and is refused one past it or none", async () => {
    const manager = await managingKey(LATER);
    const target = await mint("managed-held", SOON);

    for (const bad of [LATEST, null]) {
      const refused = await manager.updateKey(target.id, { expires_at: bad });
      expect(refused.status, String(bad)).toBe(403);
      expect(refused.error?.error.code).toBe("forbidden");
      expect(refused.error?.error.details?.expires_at).toBe(LATER);
    }
    expect(await expiryOf(target.id)).toBe(SOON);

    const upTo = await manager.updateKey(target.id, { expires_at: LATER });
    expect(upTo.status, JSON.stringify(upTo.error)).toBe(200);
    expect(upTo.data.expires_at).toBe(LATER);

    const open = await mint("outlives-manager");
    const shortened = await manager.updateKey(open.id, { expires_at: LATEST });
    expect(shortened.status, JSON.stringify(shortened.error)).toBe(200);
    expect(shortened.data.expires_at).toBe(LATEST);
  });
});

describe("the owner and an expiry", () => {
  it("lengthens or clears the expiry of a key that no app made", async () => {
    const key = await mint("owner-lengthened", SOON);
    const later = await owner.updateKey(key.id, { expires_at: LATER });
    expect(later.status).toBe(200);
    expect(later.data.expires_at).toBe(LATER);
    const cleared = await owner.updateKey(key.id, { expires_at: null });
    expect(cleared.status).toBe(200);
    expect(cleared.data.expires_at).toBeNull();
  });
});

describe("the owner and an expiry with narrow_only", () => {
  it("is shortened or given when the key has none, and refused a later expiry or none", async () => {
    const key = await mint("owner-narrow-only", SOON);

    // The witness: without narrow_only the owner may lengthen the same key.
    const lengthened = await owner.updateKey(key.id, { expires_at: LATER });
    expect(lengthened.status, JSON.stringify(lengthened.error)).toBe(200);

    for (const bad of [LATEST, null]) {
      const refused = await owner.updateKey(key.id, {
        expires_at: bad,
        narrow_only: true,
      });
      expect(refused.status, String(bad)).toBe(403);
      expect(refused.error?.error.code).toBe("forbidden");
    }
    expect(await expiryOf(key.id), "a refused update changed the end").toBe(
      LATER,
    );

    const shorter = await owner.updateKey(key.id, {
      expires_at: SOON,
      narrow_only: true,
    });
    expect(shorter.status, JSON.stringify(shorter.error)).toBe(200);
    expect(shorter.data.expires_at).toBe(SOON);

    const unchanged = await owner.updateKey(key.id, {
      expires_at: SOON,
      narrow_only: true,
    });
    expect(unchanged.status, JSON.stringify(unchanged.error)).toBe(200);

    const open = await mint("owner-narrow-only-open");
    const given = await owner.updateKey(open.id, {
      expires_at: LATER,
      narrow_only: true,
    });
    expect(given.status, JSON.stringify(given.error)).toBe(200);
    expect(given.data.expires_at).toBe(LATER);
  });
});

describe("a key an app made", () => {
  // App approval needs an owner, so these tests need their own server.
  let own: FreshServer;
  let person: MarfaClient;
  let minting: MarfaClient;
  let managing: MarfaClient;

  beforeAll(async () => {
    own = await bootFreshServer("key-expiry-app");
    person = new MarfaClient({
      baseUrl: own.apiUrl,
      controlSocket: own.controlSocket,
    });
    minting = new MarfaClient({
      baseUrl: own.apiUrl,
      apiKey: await approvedAppToken(own),
    });
    managing = new MarfaClient({
      baseUrl: own.apiUrl,
      apiKey: await approvedAppToken(own, ["core.note:read", "keys.manage"]),
    });
  }, FRESH_SERVER_TIMEOUT_MS + 120_000);

  afterAll(async () => {
    await own?.stop();
  }, FRESH_SERVER_TIMEOUT_MS);

  async function appKey(label: string): Promise<{ id: string; key: string }> {
    const made = await minting.createKey({
      label,
      source: unique(label),
      expires_at: SOON,
    });
    expect(
      made.status,
      "the app could not mint a key with an expiry, so there is no key an app made to hold to the rule",
    ).toBe(201);
    expect(made.data.oauth_client_id).toBeDefined();
    expect(made.data.expires_at).toBe(SOON);
    return made.data;
  }

  async function expiryOn(id: string): Promise<string | null | undefined> {
    const listed = await person.listKeys();
    return listed.data.data.find((key) => key.id === id)?.expires_at;
  }

  it("is refused a later expiry or none by a caller that does not hold keys.manage, and is shortened", async () => {
    const made = await appKey("app-made-held");

    const plain = await person.createKey({
      label: "plain",
      source: unique("plain"),
      permissions: [],
      expires_at: SOON,
    });
    expect(plain.status).toBe(201);
    const lengthened = await minting.updateKey(plain.data.id, {
      expires_at: LATER,
    });
    expect(lengthened.status, JSON.stringify(lengthened.error)).toBe(200);

    for (const bad of [LATER, null]) {
      const refused = await minting.updateKey(made.id, { expires_at: bad });
      expect(refused.status, String(bad)).toBe(403);
      expect(refused.error?.error.code).toBe("forbidden");
    }
    expect(await expiryOn(made.id)).toBe(SOON);

    const shorter = await minting.updateKey(made.id, {
      expires_at: "2998-01-01T00:00:00.000Z",
    });
    expect(shorter.status, JSON.stringify(shorter.error)).toBe(200);
    expect(shorter.data.expires_at).toBe("2998-01-01T00:00:00.000Z");
  });

  it("is lengthened and cleared by local authority and by a signed-in app that holds keys.manage, and its secret still works", async () => {
    for (const [who, caller] of [
      ["local authority", person],
      ["an app that holds keys.manage", managing],
    ] as const) {
      const made = await appKey("app-made-lengthened");
      const bearer = new MarfaClient({
        baseUrl: own.apiUrl,
        apiKey: made.key,
      });

      const lengthened = await caller.updateKey(made.id, {
        expires_at: LATER,
      });
      expect(
        lengthened.status,
        `${who}: ${JSON.stringify(lengthened.error)}`,
      ).toBe(200);
      expect(lengthened.data.expires_at, who).toBe(LATER);
      const after = await bearer.getCurrentKey();
      expect(after.status, `${who}: the same secret after a later expiry`).toBe(
        200,
      );
      expect(after.data.expires_at, who).toBe(LATER);

      const cleared = await caller.updateKey(made.id, { expires_at: null });
      expect(cleared.status, `${who}: ${JSON.stringify(cleared.error)}`).toBe(
        200,
      );
      expect(cleared.data.expires_at, who).toBeNull();
      const open = await bearer.getCurrentKey();
      expect(open.status, `${who}: the same secret with no expiry`).toBe(200);
      expect(open.data.expires_at, who).toBeNull();
      expect(open.data.oauth_client_id, who).toBeDefined();
    }
  });
});
