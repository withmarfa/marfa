import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { MarfaItem, TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  getManagementClient,
  trackFolder,
  trackItem,
  trackKey,
  trackView,
} from "../../utils/setup.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let counter = 0;

const BOGUS = `1:${"0".repeat(64)}`;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "version-fingerprint-writes",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

interface Answer {
  status: number;
  body: Record<string, any>;
}

async function send(
  method: string,
  path: string,
  body?: unknown,
  headers: Record<string, string> = {},
  as: MarfaClient = client,
): Promise<Answer> {
  const answer = await as.rawRequest<Record<string, any>>(path, {
    method,
    ...(body === undefined ? {} : { body: body as Record<string, unknown> }),
    headers,
  });
  return {
    status: answer.status,
    body: (answer.ok ? answer.data : answer.error) as Record<string, any>,
  };
}

function code(answer: Answer): string | undefined {
  return answer.body?.error?.code;
}

async function note(
  properties: Record<string, unknown>,
  extra: Record<string, unknown> = {},
): Promise<MarfaItem> {
  const made = await client.createItem({
    type: "core.note",
    source: ctx.source,
    properties,
    ...extra,
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackItem(ctx, made.data.item.id);
  return made.data.item;
}

async function read(id: string): Promise<MarfaItem> {
  const found = await client.rawRequest<{ item: MarfaItem }>(`/items/${id}`);
  expect(found.status, JSON.stringify(found.error)).toBe(200);
  return found.data.item;
}

// A note at version 2 whose version 1 differs, so a snapshot exists to merge against.
async function twice(): Promise<{ first: MarfaItem; now: MarfaItem }> {
  const first = await note({ title: "First", body: "one" });
  const changed = await client.updateItem(first.id, {
    version: 1,
    properties: { body: "two" },
  });
  expect(changed.status, JSON.stringify(changed.error)).toBe(200);
  return { first, now: changed.data.item };
}

function fp(fingerprint: string | null | undefined): string {
  expect(fingerprint).toMatch(/^1:[0-9a-f]{64}$/);
  return fingerprint as string;
}

function q(version: number, fingerprint?: string): string {
  const query = new URLSearchParams({ version: String(version) });
  if (fingerprint !== undefined) query.set("fingerprint", fingerprint);
  return `?${query.toString()}`;
}

describe("a write that names a fingerprint", () => {
  it("refuses a fingerprint that is not scheme 1's form, or named without a version where the version is optional, with 400 validation_error naming it, and writes nothing", async () => {
    const item = await note({ title: "Formed" });
    const digits = fp(item.fingerprint).slice(2);
    for (const malformed of [
      digits,
      `2:${digits}`,
      `1:${digits.toUpperCase()}`,
      `1:${digits.slice(1)}`,
      7,
      null,
    ]) {
      const patched = await send("PATCH", `/items/${item.id}`, {
        version: 1,
        fingerprint: malformed,
        properties: { title: "Changed" },
      });
      expect(patched.status, JSON.stringify(malformed)).toBe(400);
      expect(code(patched)).toBe("validation_error");
      expect(patched.body.error.details.field).toBe("fingerprint");
    }
    const query = await send(
      "POST",
      `/items/${item.id}/transition${q(1, `2:${digits}`)}`,
      { state: "archived" },
    );
    expect(query.status).toBe(400);
    expect(query.body.error.details.field).toBe("fingerprint");

    const alone = await send(
      "POST",
      `/items/${item.id}/transition?fingerprint=${encodeURIComponent(fp(item.fingerprint))}`,
      { state: "archived" },
    );
    expect(alone.status).toBe(400);
    expect(code(alone)).toBe("validation_error");
    expect(alone.body.error.details.field).toBe("fingerprint");
    const created = await send("POST", "/items", {
      type: "core.note",
      source: ctx.source,
      source_id: `alone-${randomUUID()}`,
      fingerprint: fp(item.fingerprint),
      properties: { title: "Alone" },
    });
    expect(created.status).toBe(400);
    expect(created.body.error.details.field).toBe("fingerprint");
    const entry = await send("POST", "/items/bulk", {
      atomic: false,
      items: [
        {
          type: "core.note",
          source: ctx.source,
          fingerprint: fp(item.fingerprint),
          properties: { title: "Alone in a page" },
        },
      ],
    });
    expect(entry.status, JSON.stringify(entry.body)).toBe(200);
    expect(entry.body.results[0].error.code).toBe("validation_error");
    const beside = await send("POST", "/items", {
      type: "core.note",
      source: ctx.source,
      source_id: `beside-${randomUUID()}`,
      version: 0,
      fingerprint: fp(item.fingerprint),
      properties: { title: "Beside version 0" },
    });
    expect(beside.status, JSON.stringify(beside.body)).toBe(400);
    expect(code(beside)).toBe("validation_error");
    expect(beside.body.error.details.field).toBe("fingerprint");
    const besideEntry = await send("POST", "/items/bulk", {
      atomic: false,
      items: [
        {
          type: "core.note",
          source: ctx.source,
          source_id: `beside-${randomUUID()}`,
          version: 0,
          fingerprint: fp(item.fingerprint),
          properties: { title: "Beside version 0 in a page" },
        },
      ],
    });
    expect(besideEntry.status, JSON.stringify(besideEntry.body)).toBe(200);
    expect(besideEntry.body.results[0].error.code).toBe("validation_error");
    const bare = await send("POST", "/items", {
      type: "core.note",
      source: ctx.source,
      source_id: `beside-${randomUUID()}`,
      version: 0,
      properties: { title: "Version 0 alone" },
    });
    expect(bare.status, JSON.stringify(bare.body)).toBe(201);

    const after = await read(item.id);
    expect(after.version).toBe(1);
    expect(after.state).toBe("active");
    // The witness: the same change naming the item's own fingerprint is written.
    const written = await send("PATCH", `/items/${item.id}`, {
      version: 1,
      fingerprint: item.fingerprint,
      properties: { title: "Changed" },
    });
    expect(written.status, JSON.stringify(written.body)).toBe(200);
  });

  it("judges a write naming its version and no fingerprint on the version alone, and one naming the version's own fingerprint as that version alone", async () => {
    const { first, now } = await twice();
    const current = await send("PATCH", `/items/${first.id}`, {
      version: 2,
      fingerprint: now.fingerprint,
      properties: { title: "Current" },
    });
    expect(current.status, JSON.stringify(current.body)).toBe(200);
    expect(current.body.item.version).toBe(3);
    const merged = await send("PATCH", `/items/${first.id}`, {
      version: 1,
      fingerprint: first.fingerprint,
      properties: { extra: "merged over a snapshot" },
    });
    expect(merged.status, JSON.stringify(merged.body)).toBe(200);
    expect(merged.body.item.properties).toMatchObject({
      title: "Current",
      body: "two",
      extra: "merged over a snapshot",
    });
    const bare = await send("PATCH", `/items/${first.id}`, {
      version: 1,
      properties: { other: "merged on its version alone" },
    });
    expect(bare.status, JSON.stringify(bare.body)).toBe(200);
    expect(bare.body.item.version).toBe(5);
  });

  it("answers a merging update naming another fingerprint ancestor_unavailable, at the current version or an earlier one, and merges or resolves nothing whatever conflict asks", async () => {
    const { first, now } = await twice();
    for (const [version, query] of [
      [2, ""],
      [1, ""],
      [1, "?conflict=auto"],
      [2, "?conflict=auto"],
    ] as const) {
      const refused = await send("PATCH", `/items/${first.id}${query}`, {
        version,
        fingerprint: BOGUS,
        properties: { body: "mine" },
      });
      expect(refused.status, `${version}${query}`).toBe(409);
      expect(code(refused)).toBe("ancestor_unavailable");
      expect(refused.body.current.id).toBe(first.id);
      expect(refused.body.current.version).toBe(2);
      expect(refused.body.requested_version).toBe(version);
      expect(refused.body.ancestor).toBeUndefined();
      expect(refused.body.conflict_resolution).toBeUndefined();
    }
    const after = await read(first.id);
    expect(after.version).toBe(2);
    expect(after.fingerprint).toBe(now.fingerprint);
    const copies = await client.listItems({ source: ctx.source, limit: 500 });
    expect(copies.status, JSON.stringify(copies.error)).toBe(200);
    expect(
      copies.data.data.some(
        (item) => (item.properties as { body?: string }).body === "mine",
      ),
    ).toBe(false);
    // The witness: the same collision naming version 1's own fingerprint is resolved under auto.
    const resolved = await send("PATCH", `/items/${first.id}?conflict=auto`, {
      version: 1,
      fingerprint: first.fingerprint,
      properties: { body: "mine" },
    });
    expect(resolved.status, JSON.stringify(resolved.body)).toBe(200);
  });

  it("answers an exact write and a bare write naming the current version with another fingerprint version_conflict carrying current, before any merge", async () => {
    const { first, now } = await twice();
    for (const query of ["", "?conflict=auto"]) {
      const exact = await send("PATCH", `/items/${first.id}${query}`, {
        version: 2,
        version_match: "exact",
        fingerprint: BOGUS,
        properties: { title: "Exact" },
      });
      expect(exact.status, query).toBe(409);
      expect(code(exact)).toBe("version_conflict");
      expect(exact.body.current.version).toBe(2);
      expect(exact.body.current.properties).toEqual(now.properties);
      for (const absent of [
        "ancestor",
        "conflicting_fields",
        "merge_policy",
        "requested_version",
      ]) {
        expect(exact.body[absent], absent).toBeUndefined();
      }
    }
    const bare = await send("PATCH", `/items/${first.id}`, {
      version: 2,
      fingerprint: BOGUS,
      type: "core.note",
      retype: true,
    });
    expect(bare.status).toBe(409);
    expect(code(bare)).toBe("version_conflict");
    expect(bare.body.current.id).toBe(first.id);
    expect(bare.body.ancestor).toBeUndefined();
    expect(bare.body.requested_version).toBeUndefined();
    expect((await read(first.id)).version).toBe(2);
    // The witness: each names the item's own fingerprint and is written.
    const exact = await send("PATCH", `/items/${first.id}`, {
      version: 2,
      version_match: "exact",
      fingerprint: now.fingerprint,
      properties: { title: "Exact" },
    });
    expect(exact.status, JSON.stringify(exact.body)).toBe(200);
    const again = await send("PATCH", `/items/${first.id}`, {
      version: 3,
      fingerprint: exact.body.item.fingerprint,
      type: "core.note",
      retype: true,
    });
    expect(again.status, JSON.stringify(again.body)).toBe(200);
  });

  it("answers a merging write naming a thinned version ancestor_unavailable with or without a fingerprint, and an exact one naming it version_conflict", async () => {
    const type = `user.fingerprint-thinned-${ctx.runId}-${String(++counter)}`;
    const registered = await client.registerType({
      id: type,
      fields: { title: { type: "string" }, note: { type: "string" } },
      version_policy: { max_versions: 1 },
    } as never);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const made = await client.createItem({
      type,
      source: ctx.source,
      properties: { title: "v1" },
    } as never);
    expect(made.status).toBe(201);
    const id = made.data.item.id;
    trackItem(ctx, id);
    const prints: Record<number, string> = {
      1: fp(made.data.item.fingerprint),
    };
    for (let n = 1; n <= 3; n++) {
      const updated = await client.updateItem(id, {
        properties: { title: `v${String(n + 1)}` },
        version: n,
      });
      expect(updated.status).toBe(200);
      prints[n + 1] = fp(updated.data.item.fingerprint);
    }
    const thinned =
      await getManagementClient().runHousekeeping("version-thinning");
    expect(thinned.status, JSON.stringify(thinned.error)).toBe(200);
    const kept = (await client.getVersions(id)).data.data.map((v) => v.version);
    const removed = [1, 2, 3].find((version) => !kept.includes(version));
    if (removed === undefined) throw new Error("the thinner removed nothing");

    for (const fingerprint of [undefined, prints[removed], BOGUS]) {
      const merging = await send("PATCH", `/items/${id}?conflict=auto`, {
        version: removed,
        ...(fingerprint && { fingerprint }),
        properties: { note: "added" },
      });
      expect(merging.status, String(fingerprint)).toBe(409);
      expect(code(merging)).toBe("ancestor_unavailable");
      const exact = await send("PATCH", `/items/${id}`, {
        version: removed,
        version_match: "exact",
        ...(fingerprint && { fingerprint }),
        properties: { note: "added" },
      });
      expect(exact.status, String(fingerprint)).toBe(409);
      expect(code(exact)).toBe("version_conflict");
    }
    expect((await read(id)).version).toBe(4);
  });

  it("answers a conditional create and a bulk upsert naming another fingerprint ancestor_unavailable, whether the bulk entry finds its item by natural key or by id", async () => {
    const sourceId = `conditional-${randomUUID()}`;
    const item = await note({ title: "Keyed" }, { source_id: sourceId });
    const created = await send("POST", "/items", {
      type: "core.note",
      source: ctx.source,
      source_id: sourceId,
      version: 1,
      fingerprint: BOGUS,
      properties: { title: "Mine" },
    });
    expect(created.status).toBe(409);
    expect(code(created)).toBe("ancestor_unavailable");

    const byId = await note({ title: "Found by id" });
    const page = await send("POST", "/items/bulk", {
      atomic: false,
      items: [
        {
          type: "core.note",
          source: ctx.source,
          source_id: sourceId,
          version: 1,
          fingerprint: BOGUS,
          properties: { title: "Mine" },
        },
        {
          type: "core.note",
          source: ctx.source,
          id: byId.id,
          version: 1,
          fingerprint: BOGUS,
          properties: { title: "Mine" },
        },
        {
          type: "core.note",
          source: ctx.source,
          id: byId.id,
          version: 1,
          fingerprint: byId.fingerprint,
          properties: { body: "named by its own fingerprint" },
        },
      ],
    });
    expect(page.status, JSON.stringify(page.body)).toBe(200);
    expect(page.body.results[0].error.code).toBe("ancestor_unavailable");
    expect(page.body.results[1].error.code).toBe("ancestor_unavailable");
    // The witness: the entry naming the item's own fingerprint is written.
    expect(page.body.results[2].error).toBeUndefined();
    expect((await read(item.id)).properties.title).toBe("Keyed");
    const after = await read(byId.id);
    expect(after.properties).toMatchObject({
      title: "Found by id",
      body: "named by its own fingerprint",
    });
    const replaced = await send("POST", "/items", {
      type: "core.note",
      source: ctx.source,
      source_id: sourceId,
      version: 1,
      fingerprint: item.fingerprint,
      properties: { title: "Mine" },
    });
    expect(replaced.status, JSON.stringify(replaced.body)).toBe(200);
  });

  it("answers a folder and a view update naming another fingerprint ancestor_unavailable, and writes one naming its own", async () => {
    const folder = await client.createFolder({
      title: `Folder ${randomUUID()}`,
    });
    expect(folder.status, JSON.stringify(folder.error)).toBe(201);
    trackFolder(ctx, folder.data.item.id);
    const view = await client.createView({ title: `View ${randomUUID()}` });
    expect(view.status, JSON.stringify(view.error)).toBe(201);
    trackView(ctx, view.data.item.id);
    for (const [path, made] of [
      [`/folders/${folder.data.item.id}`, folder.data.item],
      [`/views/${view.data.item.id}`, view.data.item],
    ] as const) {
      const refused = await send("PATCH", path, {
        version: 1,
        fingerprint: BOGUS,
        title: "Renamed",
      });
      expect(refused.status, path).toBe(409);
      expect(code(refused)).toBe("ancestor_unavailable");
      const written = await send("PATCH", path, {
        version: 1,
        fingerprint: made.fingerprint,
        title: "Renamed",
      });
      expect(written.status, JSON.stringify(written.body)).toBe(200);
      expect(written.body.item.properties.title).toBe("Renamed");
    }
  });

  it("answers a change of state, a delete, a restore, a purge and a tag write naming the current version with another fingerprint as each answers a stale version, and moves nothing", async () => {
    const item = await note({ title: "Lifecycle" });
    const own = fp(item.fingerprint);
    for (const [method, path, body] of [
      [
        "POST",
        `/items/${item.id}/transition${q(1, BOGUS)}`,
        { state: "archived" },
      ],
      ["DELETE", `/items/${item.id}${q(1, BOGUS)}`, undefined],
      ["POST", `/items/${item.id}/tags${q(1, BOGUS)}`, { tags: ["added"] }],
      ["DELETE", `/items/${item.id}/tags/kept${q(1, BOGUS)}`, undefined],
    ] as const) {
      const refused = await send(method, path, body);
      expect(refused.status, path).toBe(409);
      expect(code(refused)).toBe("version_conflict");
      expect(refused.body.current.id).toBe(item.id);
    }
    const unmoved = await read(item.id);
    expect(unmoved.state).toBe("active");

    const tagged = await send("POST", `/items/${item.id}/tags${q(1, own)}`, {
      tags: ["kept"],
    });
    expect(tagged.status, JSON.stringify(tagged.body)).toBe(200);
    expect(tagged.body.tags).toEqual(["kept"]);
    const binned = await send("DELETE", `/items/${item.id}${q(1, own)}`);
    expect(binned.status, JSON.stringify(binned.body)).toBe(200);
    for (const path of [
      `/items/${item.id}/restore${q(1, BOGUS)}`,
      `/items/${item.id}/purge${q(1, BOGUS)}`,
    ]) {
      const refused = await send("POST", path);
      expect(refused.status, path).toBe(409);
      expect(code(refused)).toBe("version_conflict");
    }
    const restored = await send(
      "POST",
      `/items/${item.id}/restore${q(1, own)}`,
    );
    expect(restored.status, JSON.stringify(restored.body)).toBe(200);
    expect(restored.body.item.state).toBe("active");
  });

  it("answers a transition with another fingerprint and a wrong from version_conflict, not state_conflict, and state_conflict only where the fingerprint is the item's", async () => {
    const item = await note({ title: "From" });
    const wrong = await send(
      "POST",
      `/items/${item.id}/transition${q(1, BOGUS)}`,
      { state: "active", from: "archived" },
    );
    expect(wrong.status).toBe(409);
    expect(code(wrong)).toBe("version_conflict");
    expect(wrong.body.current.id).toBe(item.id);
    const moved = await send(
      "POST",
      `/items/${item.id}/transition${q(1, fp(item.fingerprint))}`,
      { state: "active", from: "archived" },
    );
    expect(moved.status).toBe(409);
    expect(code(moved)).toBe("state_conflict");
    expect((await read(item.id)).state).toBe("active");
  });

  it("answers a trash-named entry naming its item's version with another fingerprint version_conflict, and bins none of the named items", async () => {
    const one = await note({ title: "Named one" });
    const two = await note({ title: "Named two" });
    const refused = await send("POST", "/items/trash-named", {
      items: [
        { id: one.id, version: 1, fingerprint: one.fingerprint },
        { id: two.id, version: 1, fingerprint: BOGUS },
      ],
    });
    expect(refused.status).toBe(409);
    expect(code(refused)).toBe("version_conflict");
    expect((await read(one.id)).state).toBe("active");
    expect((await read(two.id)).state).toBe("active");
    const twice = await send("POST", "/items/trash-named", {
      items: [
        { id: one.id, version: 1, fingerprint: one.fingerprint },
        { id: one.id, version: 1, fingerprint: BOGUS },
      ],
    });
    expect(twice.status).toBe(400);
    expect(twice.body.error.details.field).toBe("items");
    // The witness: both named by their own fingerprints go to the bin.
    const binned = await send("POST", "/items/trash-named", {
      items: [
        { id: one.id, version: 1, fingerprint: one.fingerprint },
        { id: two.id, version: 1, fingerprint: two.fingerprint },
      ],
    });
    expect(binned.status, JSON.stringify(binned.body)).toBe(200);
    const gone = await send("GET", `/items/${two.id}`);
    expect(gone.status).toBe(404);
    expect(gone.body.error.details.trashed).toBe(true);
  });

  it("answers a merging write naming a snapshot the key may not read ancestor_unavailable whether or not its fingerprint is the snapshot's", async () => {
    const created = await client.createItem({
      type: "core.task",
      source: ctx.source,
      properties: { title: "A task first" },
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    const id = created.data.item.id;
    trackItem(ctx, id);
    const task = fp(created.data.item.fingerprint);
    const moved = await client.updateItem(id, {
      type: "core.note",
      retype: true,
      properties: { title: "Now a note" },
      version: 1,
    } as never);
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    counter += 1;
    const minted = await client.createKey({
      label: `${ctx.source}-notes-${counter}`,
      source: `${ctx.source}-notes-${counter}`,
      sources: [ctx.source],
      type_permissions: { "core.note": "write" },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    trackKey(ctx, minted.data.id);
    const notes = new MarfaClient({ baseUrl: apiUrl, apiKey: minted.data.key });
    const bodies: Record<string, string>[] = [];
    for (const fingerprint of [task, BOGUS]) {
      const refused = await send(
        "PATCH",
        `/items/${id}`,
        { version: 1, fingerprint, properties: { body: "mine" } },
        {},
        notes,
      );
      expect(refused.status).toBe(409);
      expect(code(refused)).toBe("ancestor_unavailable");
      bodies.push({
        message: refused.body.error.message,
        current: JSON.stringify(refused.body.current),
      });
    }
    expect(bodies[0]).toEqual(bodies[1]);
    // The witness: a key that reads the task snapshot merges over it when it names its fingerprint.
    const merged = await send("PATCH", `/items/${id}`, {
      version: 1,
      fingerprint: task,
      properties: { body: "mine" },
    });
    expect(merged.status, JSON.stringify(merged.body)).toBe(200);
  });

  it("asks a fingerprint's form where it asks the version's, and its match where it asks for the snapshot, after the type and before a collision", async () => {
    const { first } = await twice();
    const formFirst = await send("PATCH", `/items/${first.id}`, {
      version: 1,
      fingerprint: "1:short",
      unknown_member: true,
      properties: { body: "mine" },
    });
    expect(formFirst.status).toBe(400);
    expect(formFirst.body.error.details.field).toBe("fingerprint");
    const typeFirst = await send("PATCH", `/items/${first.id}`, {
      version: 1,
      fingerprint: BOGUS,
      type: "core.task",
      properties: { body: "mine" },
    });
    expect(typeFirst.status).toBe(409);
    expect(code(typeFirst)).toBe("type_mismatch");
    // A change to `body`, which version 2 changed since version 1, collides when the fingerprint is version 1's.
    const collides = await send("PATCH", `/items/${first.id}`, {
      version: 1,
      fingerprint: first.fingerprint,
      properties: { body: "mine" },
    });
    expect(collides.status).toBe(409);
    expect(code(collides)).toBe("version_conflict");
    const beforeCollision = await send("PATCH", `/items/${first.id}`, {
      version: 1,
      fingerprint: BOGUS,
      properties: { body: "mine" },
    });
    expect(beforeCollision.status).toBe(409);
    expect(code(beforeCollision)).toBe("ancestor_unavailable");
  });

  it("replays a write naming a fingerprint under its Idempotency-Key with the answer it kept, after the item moved on", async () => {
    const item = await note({ title: "Replayed" });
    const headers = { "Idempotency-Key": `replay-${randomUUID()}` };
    const body = {
      version: 1,
      fingerprint: item.fingerprint,
      properties: { title: "Once" },
    };
    const first = await send("PATCH", `/items/${item.id}`, body, headers);
    expect(first.status, JSON.stringify(first.body)).toBe(200);
    const moved = await send("PATCH", `/items/${item.id}`, {
      version: 2,
      properties: { title: "Moved on" },
    });
    expect(moved.status).toBe(200);
    const again = await send("PATCH", `/items/${item.id}`, body, headers);
    expect(again.status).toBe(200);
    expect(again.body.item.version).toBe(2);
    expect(again.body.item.fingerprint).toBe(first.body.item.fingerprint);
  });
  it("answers a restore naming a version the item no longer holds version_conflict with the item under current, before it asks whether the item is in the bin", async () => {
    const { now } = await twice();
    const active = await send("POST", `/items/${now.id}/restore${q(1)}`);
    expect(active.status, JSON.stringify(active.body)).toBe(409);
    expect(code(active)).toBe("version_conflict");
    expect(active.body.current.id).toBe(now.id);
    expect(active.body.current.version).toBe(2);
    // The witness: the version the item holds is asked whether it is in the bin.
    const held = await send("POST", `/items/${now.id}/restore${q(2)}`);
    expect(held.status).toBe(400);
    expect(code(held)).toBe("invalid_transition");

    const binned = await send("DELETE", `/items/${now.id}`);
    expect(binned.status, JSON.stringify(binned.body)).toBe(200);
    const stale = await send("POST", `/items/${now.id}/restore${q(1)}`);
    expect(stale.status).toBe(409);
    expect(code(stale)).toBe("version_conflict");
    expect(stale.body.current.id).toBe(now.id);
    const restored = await send("POST", `/items/${now.id}/restore${q(2)}`);
    expect(restored.status, JSON.stringify(restored.body)).toBe(200);
  });
});
