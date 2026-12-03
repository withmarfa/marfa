import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";

interface Result {
  ok: boolean;
  status: number;
}

const okResult: Result = { ok: true, status: 200 };
const refusedResult: Result = { ok: false, status: 403 };

const goneResult: Result = { ok: false, status: 404 };

let calls: string[] = [];
let typeDeleteResult: Result = okResult;
let typeDeleteById = new Map<string, Result>();
let itemDeleteResult: Result = okResult;
let itemPurgeResult: Result = okResult;
let folderRevokeResult: Result = okResult;
let webhookDeleteResult: Result = okResult;
let itemDeleteById = new Map<string, Result[]>();
let itemPurgeById = new Map<string, Result[]>();

function nextResult(
  queued: Map<string, Result[]>,
  id: string,
  fallback: Result,
): Result {
  return queued.get(id)?.shift() ?? fallback;
}

const provisioningStub = {
  deleteEdgeType: (id: string) => {
    calls.push(`edge-type:${id}`);
    return Promise.resolve(okResult);
  },
  deleteType: async (id: string) => {
    calls.push(`type:${id}`);
    // Resolves on a later turn, so a phase that issues two deletes together is distinguishable from one that awaits the first.
    await new Promise((resolve) => setTimeout(resolve, 0));
    calls.push(`type-done:${id}`);
    return typeDeleteById.get(id) ?? typeDeleteResult;
  },
  revokeKey: (id: string) => {
    calls.push(`key:${id}`);
    return Promise.resolve(okResult);
  },
  deleteWebhook: (id: string) => {
    calls.push(`provisioning-webhook:${id}`);
    return Promise.resolve(webhookDeleteResult);
  },
};

const scopedStub = {
  deleteEdge: (id: string) => {
    calls.push(`edge:${id}`);
    return Promise.resolve(okResult);
  },
  deleteType: async (id: string) => {
    calls.push(`scoped-type:${id}`);
    await new Promise((resolve) => setTimeout(resolve, 0));
    calls.push(`scoped-type-done:${id}`);
    return typeDeleteById.get(id) ?? typeDeleteResult;
  },
  deleteItem: (id: string) => {
    calls.push(`item-delete:${id}`);
    return Promise.resolve(nextResult(itemDeleteById, id, itemDeleteResult));
  },
  revokeFolder: (id: string) => {
    calls.push(`folder-revoke:${id}`);
    return Promise.resolve(folderRevokeResult);
  },
  deleteView: (id: string) => {
    calls.push(`view-delete:${id}`);
    return Promise.resolve(okResult);
  },
  purgeItem: (id: string) => {
    calls.push(`item-purge:${id}`);
    return Promise.resolve(nextResult(itemPurgeById, id, itemPurgeResult));
  },
  deleteWebhook: (id: string) => {
    calls.push(`webhook:${id}`);
    return Promise.resolve(webhookDeleteResult);
  },
  deleteEdgeType: (id: string) => {
    calls.push(`scoped-edge-type:${id}`);
    return Promise.resolve(okResult);
  },
};

function contextWithFixtures(): unknown {
  return {
    client: scopedStub,
    trackedEdges: ["e1"],
    trackedItems: ["i1"],
    trackedEdgeTypes: ["et1"],
    trackedFolders: ["f1"],
    trackedViews: ["v1"],
    trackedWebhooks: [{ id: "w1" }],
    trackedTypes: [{ id: "t1" }],
    trackedKeys: ["k1"],
    provisioningClient: provisioningStub,
  };
}

beforeEach(() => {
  calls = [];
  typeDeleteResult = okResult;
  typeDeleteById = new Map();
  itemDeleteResult = okResult;
  itemPurgeResult = okResult;
  folderRevokeResult = okResult;
  webhookDeleteResult = okResult;
  itemDeleteById = new Map();
  itemPurgeById = new Map();
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("cleanup", () => {
  it("resolves when every phase deletes cleanly", async () => {
    const { cleanup } = await import("./setup.js");
    await expect(
      cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]),
    ).resolves.toBeUndefined();
  });

  it("rejects when a phase could not delete, naming the phase and the count", async () => {
    typeDeleteResult = refusedResult;
    const { cleanup } = await import("./setup.js");
    await expect(
      cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]),
    ).rejects.toThrow(/Cleanup left fixtures on the target.*Type 1\/1/s);
  });

  it("still runs every later phase when an earlier one fails", async () => {
    typeDeleteResult = refusedResult;
    const { cleanup } = await import("./setup.js");
    await cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]).catch(
      () => undefined,
    );

    // Keys are revoked last on purpose, because the suite is still cleaning up with that credential: failing fast on the type phase would skip the revoke and leak more than it reported.
    expect(calls).toContain("key:k1");
    expect(calls.indexOf("scoped-type:t1")).toBeLessThan(
      calls.indexOf("key:k1"),
    );
  });

  it("deletes a tracked view through the view door", async () => {
    const { cleanup } = await import("./setup.js");
    await cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]);
    expect(calls).toContain("view-delete:v1");
  });

  it("revokes a tracked folder and leaves it revoked, since no item door purges a system item", async () => {
    const { cleanup } = await import("./setup.js");
    await cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]);
    expect(calls).toContain("folder-revoke:f1");
    expect(calls).not.toContain("item-purge:f1");
  });

  it("fails the run when a folder could not be revoked, and not when it was revoked already", async () => {
    const { cleanup } = await import("./setup.js");
    folderRevokeResult = { ok: false, status: 400 };
    await cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]);

    folderRevokeResult = refusedResult;
    await expect(
      cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]),
    ).rejects.toThrow(/Cleanup left fixtures on the target.*Folder 1\/1/s);
  });

  it("fails the run when an item could not be purged", async () => {
    itemPurgeResult = refusedResult;
    const { cleanup } = await import("./setup.js");

    await expect(
      cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]),
    ).rejects.toThrow(/Cleanup left fixtures on the target.*Item 1\/1/s);

    expect(calls).toContain("item-purge:i1");
  });

  it("reports a refused soft delete rather than the 404 behind it", async () => {
    // The delete is refused, the item stays live and the purge answers 404: reporting the last response instead of the first refusal would call this a clean teardown.
    itemDeleteResult = refusedResult;
    itemPurgeResult = goneResult;
    const { cleanup } = await import("./setup.js");

    await expect(
      cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]),
    ).rejects.toThrow(/Cleanup left fixtures on the target.*Item 1\/1/s);
  });

  it("reports a refused purge behind an already-gone soft delete", async () => {
    // A 404 on the delete is already-gone and must not shadow the purge's answer.
    itemDeleteResult = goneResult;
    itemPurgeResult = refusedResult;
    const { cleanup } = await import("./setup.js");

    await expect(
      cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]),
    ).rejects.toThrow(/Cleanup left fixtures on the target.*Item 1\/1/s);
  });

  it("tries a delete again when the server answers 503 write_contention", async () => {
    const contention: Result = { ok: false, status: 503 };
    itemDeleteById.set("i1", [contention, contention, okResult]);
    const { cleanup } = await import("./setup.js");

    await expect(
      cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]),
    ).resolves.toBeUndefined();
    expect(calls.filter((call) => call === "item-delete:i1")).toHaveLength(3);
  });

  it("counts a delete that stays contended as a leak", async () => {
    itemDeleteResult = { ok: false, status: 503 };
    const { cleanup } = await import("./setup.js");

    await expect(
      cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]),
    ).rejects.toThrow(/Cleanup left fixtures on the target.*Item/s);
  });

  it("treats an already-gone item as done rather than as a leak", async () => {
    itemDeleteResult = goneResult;
    itemPurgeResult = goneResult;
    const { cleanup } = await import("./setup.js");

    await expect(
      cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]),
    ).resolves.toBeUndefined();
  });

  it("removes a webhook subscription before revoking the credential that made it", async () => {
    const { cleanup } = await import("./setup.js");
    await cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]);

    // The delete has to go out while the registering credential is still live.
    expect(calls).toContain("webhook:w1");
    expect(calls.indexOf("webhook:w1")).toBeLessThan(calls.indexOf("key:k1"));
  });

  it("fails the run when a webhook subscription is left behind", async () => {
    webhookDeleteResult = refusedResult;
    const { cleanup } = await import("./setup.js");

    await expect(
      cleanup(contextWithFixtures() as Parameters<typeof cleanup>[0]),
    ).rejects.toThrow(/Cleanup left fixtures on the target.*Webhook 1\/1/s);
  });

  it("deletes a webhook with the credential that registered it", async () => {
    const { cleanup } = await import("./setup.js");
    const ctx = contextWithFixtures() as { trackedWebhooks: unknown[] };
    ctx.trackedWebhooks = [{ id: "w1", createdBy: provisioningStub }];

    await cleanup(ctx as Parameters<typeof cleanup>[0]);

    expect(calls).toContain("provisioning-webhook:w1");
    expect(calls).not.toContain("webhook:w1");
  });

  it("deletes a type with the credential that registered it", async () => {
    const { cleanup } = await import("./setup.js");
    const ctx = contextWithFixtures() as { trackedTypes: unknown[] };
    ctx.trackedTypes = [{ id: "t1", createdBy: provisioningStub }];

    await cleanup(ctx as Parameters<typeof cleanup>[0]);

    expect(calls).toContain("type:t1");
    expect(calls).not.toContain("scoped-type:t1");
  });
});

/** `DELETE /types/{id}` answers 409 `type_has_subtypes`, which teardown must not start tolerating: an ignored status is how a leak reports green. */
describe("cleanup, type phase ordering", () => {
  function withPair(): {
    trackedTypes: unknown[];
  } {
    const ctx = contextWithFixtures() as { trackedTypes: unknown[] };
    ctx.trackedTypes = [{ id: "parent" }, { id: "child", parent: "parent" }];
    return ctx as { trackedTypes: unknown[] };
  }

  it("does not issue the parent's delete until the child's has come back", async () => {
    const { cleanup } = await import("./setup.js");
    const ctx = withPair();

    await cleanup(ctx as Parameters<typeof cleanup>[0]);

    expect(calls).toContain("scoped-type:child");
    expect(calls).toContain("scoped-type:parent");

    // Stated against the child's completion, not the parent's position: sorting alone leaves both in one concurrent batch.
    expect(calls.indexOf("type-done:child")).toBeLessThan(
      calls.indexOf("scoped-type:parent"),
    );
  });

  it("orders a grandchild ahead of the child that holds its parent", async () => {
    const { cleanup } = await import("./setup.js");
    const ctx = contextWithFixtures() as { trackedTypes: unknown[] };
    ctx.trackedTypes = [
      { id: "parent" },
      { id: "child", parent: "parent" },
      { id: "grandchild", parent: "child" },
    ];

    await cleanup(ctx as Parameters<typeof cleanup>[0]);

    expect(calls.indexOf("type-done:grandchild")).toBeLessThan(
      calls.indexOf("scoped-type:child"),
    );
    expect(calls.indexOf("type-done:child")).toBeLessThan(
      calls.indexOf("scoped-type:parent"),
    );
  });

  it("still issues unrelated types together rather than one at a time", async () => {
    const { cleanup } = await import("./setup.js");
    const ctx = contextWithFixtures() as { trackedTypes: unknown[] };
    ctx.trackedTypes = [{ id: "a" }, { id: "b" }, { id: "c" }];

    await cleanup(ctx as Parameters<typeof cleanup>[0]);

    expect(calls.indexOf("scoped-type:c")).toBeLessThan(
      calls.indexOf("scoped-type-done:a"),
    );
  });

  it("keeps a type whose parent nobody tracked in the first batch", async () => {
    const { cleanup } = await import("./setup.js");
    const ctx = contextWithFixtures() as { trackedTypes: unknown[] };
    ctx.trackedTypes = [{ id: "a" }, { id: "mine", parent: "core.note" }];

    await cleanup(ctx as Parameters<typeof cleanup>[0]);

    expect(calls.indexOf("scoped-type:mine")).toBeLessThan(
      calls.indexOf("scoped-type-done:a"),
    );
  });

  it("reports the phase's own count rather than one level's", async () => {
    typeDeleteById.set("parent", refusedResult);
    const { cleanup } = await import("./setup.js");
    const ctx = contextWithFixtures() as { trackedTypes: unknown[] };
    ctx.trackedTypes = [
      { id: "parent" },
      { id: "child", parent: "parent" },
      { id: "other" },
    ];

    await expect(cleanup(ctx as Parameters<typeof cleanup>[0])).rejects.toThrow(
      /Type 1\/3/s,
    );
  });
});

describe("type tracking records accepted dependencies", () => {
  function clientStub(): Record<string, unknown> {
    return {
      registerType: (schema: { id: string }) =>
        Promise.resolve({ ok: true, status: 201, data: schema }),
      replaceType: (id: string, schema: object) =>
        Promise.resolve({
          ok: true,
          status: 200,
          data: { id, ...schema },
        }),
    };
  }

  it("records what the registration declared, not what the name suggests", async () => {
    const { trackRegisteredTypes } = await import("./setup.js");
    const ctx = { trackedTypes: [] as { id: string; parent?: string }[] };
    const client = clientStub();
    trackRegisteredTypes(
      ctx as Parameters<typeof trackRegisteredTypes>[0],
      client as unknown as Parameters<typeof trackRegisteredTypes>[1],
    );

    const register = client.registerType as (s: unknown) => Promise<unknown>;
    await register({ id: "user.a" });
    await register({ id: "user.a.child" });
    await register({ id: "user.b", parent: "user.a" });

    expect(ctx.trackedTypes).toEqual([
      { id: "user.a", createdBy: client, parent: undefined },
      { id: "user.a.child", createdBy: client, parent: undefined },
      { id: "user.b", createdBy: client, parent: "user.a" },
    ]);
  });

  it("does not record anything for a registration the server refused", async () => {
    const { trackRegisteredTypes } = await import("./setup.js");
    const ctx = { trackedTypes: [] as { id: string }[] };
    const client = clientStub();
    client.registerType = () =>
      Promise.resolve({ ok: false, status: 400, data: undefined });
    trackRegisteredTypes(
      ctx as Parameters<typeof trackRegisteredTypes>[0],
      client as unknown as Parameters<typeof trackRegisteredTypes>[1],
    );

    await (client.registerType as (s: unknown) => Promise<unknown>)({
      id: "user.c",
      parent: "user.a",
    });
    expect(ctx.trackedTypes).toEqual([]);
  });

  it("follows a type moved under a different parent", async () => {
    const { trackRegisteredTypes } = await import("./setup.js");
    const ctx = { trackedTypes: [] as { id: string; parent?: string }[] };
    const client = clientStub();
    trackRegisteredTypes(
      ctx as Parameters<typeof trackRegisteredTypes>[0],
      client as unknown as Parameters<typeof trackRegisteredTypes>[1],
    );

    await (client.registerType as (s: unknown) => Promise<unknown>)({
      id: "user.b",
      parent: "user.a",
    });
    await (client.replaceType as (i: string, s: object) => Promise<unknown>)(
      "user.b",
      { parent: "user.z" },
    );

    expect(ctx.trackedTypes[0]?.parent).toBe("user.z");
  });

  it("removes the recorded parent when the replacement omits it", async () => {
    const { trackRegisteredTypes } = await import("./setup.js");
    const ctx = { trackedTypes: [] as { id: string; parent?: string }[] };
    const client = clientStub();
    trackRegisteredTypes(
      ctx as Parameters<typeof trackRegisteredTypes>[0],
      client as unknown as Parameters<typeof trackRegisteredTypes>[1],
    );

    await (client.registerType as (s: unknown) => Promise<unknown>)({
      id: "user.b",
      parent: "user.a",
    });
    await (client.replaceType as (i: string, s: object) => Promise<unknown>)(
      "user.b",
      { fields: { url: { type: "string" } } },
    );

    expect(ctx.trackedTypes[0]?.parent).toBeUndefined();
  });

  it("keeps automatic dependencies when a fixture also tracks the same type", async () => {
    const { trackRegisteredTypes, trackType } = await import("./setup.js");
    const ctx = { trackedTypes: [] } as unknown as Parameters<
      typeof trackType
    >[0];
    const client = clientStub();
    trackRegisteredTypes(
      ctx,
      client as unknown as Parameters<typeof trackRegisteredTypes>[1],
    );
    await (client.registerType as (s: unknown) => Promise<unknown>)({
      id: "reader",
      parent: "parent",
    });
    trackType(ctx, "reader", client);
    expect(ctx.trackedTypes).toEqual([
      { id: "reader", createdBy: client, parent: "parent" },
    ]);
  });

  it("updates dependencies when a deleted identifier is registered again", async () => {
    const { trackRegisteredTypes } = await import("./setup.js");
    const ctx = { trackedTypes: [] } as unknown as Parameters<
      typeof trackRegisteredTypes
    >[0];
    const client = clientStub();
    trackRegisteredTypes(
      ctx,
      client as unknown as Parameters<typeof trackRegisteredTypes>[1],
    );
    const register = client.registerType as (s: unknown) => Promise<unknown>;
    await register({ id: "reader", parent: "parent" });
    await register({ id: "reader" });
    expect(ctx.trackedTypes).toEqual([
      { id: "reader", createdBy: client, parent: undefined },
    ]);
  });
});

describe("typeDeletionLevels", () => {
  it("awaits a child before its parent and the parent's own", async () => {
    const { cleanup } = await import("./setup.js");
    const ctx = contextWithFixtures() as { trackedTypes: unknown[] };
    ctx.trackedTypes = [
      { id: "root" },
      { id: "parent", parent: "root" },
      { id: "child", parent: "parent" },
    ];
    await cleanup(ctx as Parameters<typeof cleanup>[0]);
    for (const [dependent, target] of [
      ["child", "parent"],
      ["parent", "root"],
    ]) {
      expect(calls).toContain(`scoped-type-done:${dependent}`);
      expect(calls).toContain(`scoped-type:${target}`);
      expect(calls.indexOf(`scoped-type-done:${dependent}`)).toBeLessThan(
        calls.indexOf(`scoped-type:${target}`),
      );
    }
  });

  it("deletes a type whose column constrains to another before that other", async () => {
    const { typeDeletionLevels } = await import("./setup.js");
    const levels = typeDeletionLevels([
      { id: "receipt" },
      { id: "ledger", constrainedTo: ["receipt", "ledger"] },
    ] as Parameters<typeof typeDeletionLevels>[0]);
    expect(levels.map((level) => level.map((type) => type.id))).toEqual([
      ["ledger"],
      ["receipt"],
    ]);
  });

  it("puts a declared child in an earlier group than its parent's", async () => {
    const { typeDeletionLevels } = await import("./setup.js");
    const levels = typeDeletionLevels([
      { id: "parent" },
      { id: "child", parent: "parent" },
    ]);
    expect(levels.map((l) => l.map((t) => t.id))).toEqual([
      ["child"],
      ["parent"],
    ]);
  });

  it("groups independent dependents together", async () => {
    const { typeDeletionLevels } = await import("./setup.js");
    const levels = typeDeletionLevels([
      { id: "p1" },
      { id: "p2" },
      { id: "c1", parent: "p1" },
      { id: "c2", parent: "p2" },
    ]);
    expect(levels.map((l) => l.map((t) => t.id).sort())).toEqual([
      ["c1", "c2"],
      ["p1", "p2"],
    ]);
  });

  it("ignores a parent this teardown is not deleting", async () => {
    const { typeDeletionLevels } = await import("./setup.js");
    const levels = typeDeletionLevels([
      { id: "a" },
      { id: "b", parent: "core.note" },
    ]);
    expect(levels).toHaveLength(1);
  });

  it("terminates on a cycle instead of hanging the teardown", async () => {
    const { typeDeletionLevels } = await import("./setup.js");
    // The server refuses a cycle at registration, so this arises only in teardown, where a hang costs the run its whole report.
    const levels = typeDeletionLevels([
      { id: "x", parent: "y" },
      { id: "y", parent: "x" },
    ]);
    expect(
      levels
        .flat()
        .map((t) => t.id)
        .sort(),
    ).toEqual(["x", "y"]);
  });
});
