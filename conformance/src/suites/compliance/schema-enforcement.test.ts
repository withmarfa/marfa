import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import type {
  ApiKeyRequest,
  BulkActionInput,
  BulkActionJob,
  BulkActionResponse,
  TestContext,
} from "../../client/types.js";
import {
  createTestContext,
  getManagementClient,
  getOwnerClient,
  trackKey,
  trackItem,
  cleanup,
} from "../../utils/setup.js";
import { itemsArchive } from "../../utils/archive.js";
import {
  approvedAppToken,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
} from "../../utils/fresh-server.js";
import { expectMatchesSchema } from "../../utils/openapi.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let originalConfig: Record<string, unknown> = {};

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "schema-enforcement",
  ));

  const current = await client.getConfig();
  expect(current.ok).toBe(true);
  await expectMatchesSchema("GET", "/config", 200, current.data);
  originalConfig = current.data as Record<string, unknown>;
});

/** Replace the configuration and require the door to have accepted it. */
async function setConfig(
  config: Record<string, unknown>,
): Promise<Record<string, unknown>> {
  const r = await client.updateConfig(config);
  expect(r.status, JSON.stringify(r.error)).toBe(200);
  return r.data as Record<string, unknown>;
}

afterAll(async () => {
  // Put back whatever the configuration held before this file ran. The levers
  // are instance-wide, so leaving one on would change how every other file's
  // writes validate — and `PUT` replaces the configuration wholesale, so
  // clearing it instead of restoring it would discard settings this file never
  // set.
  await setConfig(originalConfig);
  await cleanup(ctx);
});

/**
 * A writer identified by a specific `source`: a write naming none is stamped
 * with its credential's own, so a distinct source is a distinct credential.
 */
async function clientWithSource(
  label: string,
  source: string,
): Promise<MarfaClient> {
  const keyResp = await client.createKey({
    label,
    source,
    permissions: [],
    type_permissions: { "*": "write" },
  });
  expect(keyResp.ok).toBe(true);
  trackKey(ctx, keyResp.data.id);
  return new MarfaClient({ baseUrl: apiUrl, apiKey: keyResp.data.key });
}

/** Queue a bulk action, poll its job until terminal, and return the result. */
async function runBulkAction(
  input: BulkActionInput,
): Promise<BulkActionResponse> {
  const res = await client.bulkAction(input);
  expect(res.status, JSON.stringify(res.error)).toBe(202);
  const final = await client.pollBulkActionToTerminal(
    (res.data as BulkActionJob).id,
  );
  expect(final.status).toBe("completed");
  expect(final.result).toBeDefined();
  return final.result!;
}

describe("the configuration door", () => {
  it("PUT replaces the configuration wholesale and GET reads it back", async () => {
    // The identity rides on both doors and is not configuration: a `PUT`
    // that omits it still gets it back, and the clear below does not remove
    // it. Everything else the body carries is replaced outright.
    const instanceId = (originalConfig as { instance_id: string }).instance_id;
    const lever = {
      enforcement: { strict_mode: { types: ["core.bookmark"] } },
    };
    const written = await setConfig(lever);
    await expectMatchesSchema("PUT", "/config", 200, written);
    expect(written).toEqual({ instance_id: instanceId, ...lever });
    const read = await client.getConfig();
    expect(read.ok).toBe(true);
    expect(read.data).toEqual({ instance_id: instanceId, ...lever });

    const cleared = await setConfig({});
    expect(cleared).toEqual({ instance_id: instanceId });
    const readAgain = await client.getConfig();
    expect(readAgain.data).toEqual({ instance_id: instanceId });

    const patched = await client.patchConfig(lever);
    expect(patched.status, JSON.stringify(patched.error)).toBe(200);
    await expectMatchesSchema("PATCH", "/config", 200, patched.data);
    expect(patched.data).toEqual({ instance_id: instanceId, ...lever });
    await setConfig({});
  });

  it("takes a body back as read, and refuses one addressed elsewhere", async () => {
    // What a full-replacement door is actually used for: read it, change one
    // lever, send it back. The identity is in every read, so a write that
    // carried it would be refused by the strict shape if the field were
    // merely unknown — and the refusal would read as a typo.
    //
    // Both halves, because either alone leaves the door wrong. Accepting any
    // identity means a backup script pointed at the wrong host answers 200.
    //
    // The precondition is set here rather than inherited from the test
    // above: the "changed nothing" check at the end only witnesses anything
    // while the refused body would have changed something, and a refusal
    // against a configuration that already matched it proves nothing.
    await setConfig({});
    const read = await client.getConfig();
    expect(read.ok).toBe(true);
    const body = read.data as Record<string, unknown>;
    expect(typeof body.instance_id).toBe("string");

    const echoed = await setConfig({ ...body, audit_retention_days: 31 });
    expect(echoed.instance_id).toBe(body.instance_id);
    expect(echoed.audit_retention_days).toBe(31);

    const elsewhere = await client.updateConfig({
      ...body,
      instance_id: "019537a0-7b80-7000-8000-000000000000",
    });
    expect(elsewhere.status).toBe(400);
    expect(elsewhere.error?.error.code).toBe("validation_error");
    // The field named, not just the code: a caller sending a whole
    // configuration object needs to be told which of its keys was the
    // problem, and every other refusal on this door says so too.
    const errors = elsewhere.error?.error.details?.errors as
      { path: string }[] | undefined;
    expect(errors?.[0]?.path).toBe("instance_id");

    // And it changed nothing, which the status code cannot state.
    const after = await client.getConfig();
    expect(after.data).toEqual(echoed);
  });

  it("refuses a lever of the wrong shape", async () => {
    const r = await client.updateConfig({
      enforcement: { strict_mode: "yes" },
    });
    expect(r.status).toBe(400);
    expect(r.error?.error.code).toBe("validation_error");
  });

  it("refuses a configuration key it does not know, and keeps the configuration", async () => {
    const lever = {
      enforcement: { strict_mode: { types: ["core.bookmark"] } },
    };
    const held = await setConfig(lever);
    const before = await client.getConfig();
    expect(before.data).toEqual(held);

    const bodies: Record<string, unknown>[] = [
      { not_a_setting: 1 },
      { ...lever, not_a_setting: 1 },
      { enforcement: { ...lever.enforcement, not_a_lever: true } },
    ];
    for (const body of bodies) {
      const r = await client.updateConfig(body);
      expect(r.status, JSON.stringify(body)).toBe(400);
      expect(r.error?.error.code, JSON.stringify(body)).toBe(
        "validation_error",
      );
      const after = await client.getConfig();
      expect(after.data, JSON.stringify(body)).toEqual(held);
    }

    // The witness: the same body without the unknown key replaces the
    // configuration, so what was refused is the key.
    const accepted = await client.updateConfig({
      ...lever,
      audit_retention_days: 31,
    });
    expect(accepted.status, JSON.stringify(accepted.error)).toBe(200);
  });

  it("refuses all three doors to a key without config.manage", async () => {
    const narrowed = await clientWithSource(
      "config-no-settings",
      `${ctx.source}-config-no-settings`,
    );
    const read = await narrowed.getConfig();
    expect(read.status).toBe(403);
    expect(read.error?.error.code).toBe("forbidden");
    expect(read.error?.error.details?.required_scope).toBe("config.manage");
    const write = await narrowed.updateConfig({});
    expect(write.status).toBe(403);
    expect(write.error?.error.code).toBe("forbidden");
    expect(write.error?.error.details?.required_scope).toBe("config.manage");
    const patch = await narrowed.patchConfig({});
    expect(patch.status).toBe(403);
    expect(patch.error?.error.code).toBe("forbidden");
    expect(patch.error?.error.details?.required_scope).toBe("config.manage");
  });
});

describe("strict_mode lever", () => {
  it("default-off accepts unknown property on core.note write", async () => {
    await setConfig({});
    const r = await client.createItem({
      type: "core.note",
      properties: { body: "with extras", not_a_real_field: "x" },
    });
    expect(r.ok).toBe(true);
    trackItem(ctx, r.data.item.id);
  });

  it("strict-on rejects unknown property with invalid_properties", async () => {
    await setConfig({
      enforcement: {
        strict_mode: { types: ["core.note"] },
      },
    });
    const r = await client.createItem({
      type: "core.note",
      properties: { body: "with extras", not_a_real_field: "x" },
    });
    expect(r.ok).toBe(false);
    expect(r.status).toBe(400);
    expect(r.error?.error.code).toBe("invalid_properties");
  });

  it("strict-on rejects the same unknown property arriving through the restore door", async () => {
    // The lever is a property of the type, not of the door. The restore
    // writes through the store directly, where validation runs loose, so
    // an archive was the way around a lever the create door enforces —
    // and a read afterwards serves the property back, undeclared and
    // unmarked, under the type's current version.
    await setConfig({
      enforcement: {
        strict_mode: { types: ["core.note"] },
      },
    });
    const planted = uuidv7();
    const owner = getOwnerClient();
    const refused = await owner.restoreArchive(
      itemsArchive([
        {
          id: planted,
          type: "core.note",
          source: ctx.source,
          properties: { body: "with extras", not_a_real_field: "x" },
        },
      ]),
    );
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_properties");
    expect(
      refused.error?.error.details?.code,
      "the restore refused for some reason of its own rather than the one the create door gives",
    ).toBe("unknown_property");
    expect(
      (await client.getItem(planted)).status,
      "the refused archive wrote its item anyway",
    ).toBe(404);

    // The witness. The same archive without the property restores, so what
    // was refused is the property and not the archive, the type or the door.
    const fine = uuidv7();
    const restored = await owner.restoreArchive(
      itemsArchive([
        {
          id: fine,
          type: "core.note",
          source: ctx.source,
          properties: { body: "with extras" },
        },
      ]),
    );
    expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
    trackItem(ctx, fine);
    expect((await client.getItem(fine)).status).toBe(200);
  });

  it("strict-on counts a restored item the instance already holds as a duplicate", async () => {
    await setConfig({});
    const held = uuidv7();
    const archive = itemsArchive([
      {
        id: held,
        type: "core.note",
        source: ctx.source,
        properties: { body: "written before the lever", not_a_real_field: "x" },
      },
    ]);
    const owner = getOwnerClient();
    const first = await owner.restoreArchive(archive);
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    expect(first.data.imported).toBe(1);
    trackItem(ctx, held);

    await setConfig({
      enforcement: { strict_mode: { types: ["core.note"] } },
    });
    const again = await owner.restoreArchive(archive);
    expect(again.status, JSON.stringify(again.error)).toBe(200);
    expect(again.data.imported).toBe(0);
    expect(again.data.duplicates).toBe(1);
  });

  it("strict-on rejects the same unknown property through the bulk door, on both halves of an upsert", async () => {
    // The door built for volume, reachable by any working key, writes
    // through a store whose validation runs loose whatever the lever says,
    // so the control `POST /items` enforces is one this door has to ask
    // for itself, on both the items a page creates and the items it updates.
    await setConfig({
      enforcement: { strict_mode: { types: ["core.note"] } },
    });

    const created = uuidv7();
    const refusedCreate = await client.bulkItems({
      items: [
        {
          id: created,
          type: "core.note",
          properties: { body: "bulk create", not_a_real_field: "x" },
        },
      ],
      atomic: false,
    });
    expect(refusedCreate.ok, JSON.stringify(refusedCreate.error)).toBe(true);
    expect(refusedCreate.data.counts.errored).toBe(1);
    expect(refusedCreate.data.results[0]?.error?.code).toBe(
      "invalid_properties",
    );
    expect(
      (await client.getItem(created)).status,
      "the refused entry wrote its item anyway",
    ).toBe(404);

    // The witness for the create half: the same body without the
    // property lands, so what was refused is the property and not the
    // door, the type or the id.
    const acceptedCreate = await client.bulkItems({
      items: [
        { id: created, type: "core.note", properties: { body: "bulk create" } },
      ],
      atomic: false,
    });
    expect(acceptedCreate.ok, JSON.stringify(acceptedCreate.error)).toBe(true);
    expect(acceptedCreate.data.counts.created).toBe(1);
    trackItem(ctx, created);

    // And the update half of the same door, against the item just
    // written. A door that refused an undeclared property on the items it
    // creates and took it on the items it updates would be the defect
    // restated rather than closed.
    const refusedUpdate = await client.bulkItems({
      items: [
        {
          id: created,
          type: "core.note",
          properties: { body: "bulk update", not_a_real_field: "x" },
        },
      ],
      atomic: false,
    });
    expect(refusedUpdate.ok, JSON.stringify(refusedUpdate.error)).toBe(true);
    expect(refusedUpdate.data.counts.errored).toBe(1);
    expect(refusedUpdate.data.results[0]?.error?.code).toBe(
      "invalid_properties",
    );
    expect(
      (await client.getItem(created)).data.item.properties.body,
      "the refused entry wrote its properties anyway",
    ).toBe("bulk create");

    const acceptedUpdate = await client.bulkItems({
      items: [
        { id: created, type: "core.note", properties: { body: "bulk update" } },
      ],
      atomic: false,
    });
    expect(acceptedUpdate.ok, JSON.stringify(acceptedUpdate.error)).toBe(true);
    expect(acceptedUpdate.data.counts.updated).toBe(1);
    expect((await client.getItem(created)).data.item.properties.body).toBe(
      "bulk update",
    );
  });

  it("strict-on rejects the same unknown property through the update door", async () => {
    // An update door that validated loosely would let an item created under
    // the lever be given the property it was refused at creation, one
    // request later.
    await setConfig({
      enforcement: { strict_mode: { types: ["core.note"] } },
    });
    const made = await client.createItem({
      type: "core.note",
      properties: { body: "patch base" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    trackItem(ctx, made.data.item.id);

    const refused = await client.updateItem(made.data.item.id, {
      version: made.data.item.version,
      properties: { body: "patched", not_a_real_field: "x" },
    });
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_properties");
    expect(refused.error?.error.details?.code).toBe("unknown_property");
    const afterRefusal = await client.getItem(made.data.item.id);
    expect(
      afterRefusal.data.item.properties.body,
      "the refused update wrote its properties anyway",
    ).toBe("patch base");

    // The witness: the same body minus the property is taken.
    const accepted = await client.updateItem(made.data.item.id, {
      version: made.data.item.version,
      properties: { body: "patched" },
    });
    expect(accepted.ok, JSON.stringify(accepted.error)).toBe(true);
    expect(
      (await client.getItem(made.data.item.id)).data.item.properties.body,
    ).toBe("patched");
  });

  it("takes a patch naming only declared properties, whatever else the type requires", async () => {
    // The lever refuses an undeclared key and nothing else. A strict
    // parse answers two questions at once — it also refuses a property
    // set missing a field the type requires — and the doors that hand it
    // a complete set never meet the second. A patch is not a complete
    // set: `core.message` requires `from`, so a patch setting only `body`
    // reads as a missing required field to a strict parse, and the update
    // doors would refuse an ordinary request under a message naming a
    // cause that is not the cause. The store still asks for the required
    // fields, against the merged item, and answers in its own words.
    await setConfig({
      enforcement: { strict_mode: { types: ["core.message"] } },
    });
    const made = await client.createItem({
      type: "core.message",
      properties: { from: "the sender the type requires", body: "first" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    trackItem(ctx, made.data.item.id);

    const patched = await client.updateItem(made.data.item.id, {
      version: made.data.item.version,
      properties: { body: "second" },
    });
    expect(
      patched.ok,
      `a patch naming only declared properties was refused: ${JSON.stringify(patched.error)}`,
    ).toBe(true);
    const read = await client.getItem(made.data.item.id);
    expect(read.data.item.properties.body).toBe("second");
    expect(
      read.data.item.properties.from,
      "the patch was taken but the store did not keep the property it did not name",
    ).toBe("the sender the type requires");

    // The same shape through the bulk door, which reaches this branch by
    // resolving an item rather than by naming one.
    const viaBulk = await client.bulkItems({
      items: [
        {
          id: made.data.item.id,
          type: "core.message",
          properties: { body: "third" },
        },
      ],
      atomic: false,
    });
    expect(viaBulk.ok, JSON.stringify(viaBulk.error)).toBe(true);
    expect(
      viaBulk.data.counts.updated,
      `a bulk patch naming only declared properties was refused: ${JSON.stringify(viaBulk.data.results[0]?.error)}`,
    ).toBe(1);

    // The control: the same doors still refuse an undeclared key, so
    // this case is not passing because the lever came off.
    const stillRefused = await client.updateItem(made.data.item.id, {
      version: (await client.getItem(made.data.item.id)).data.item.version,
      properties: { not_a_real_field: "x" },
    });
    expect(stillRefused.status).toBe(400);
    expect(stillRefused.error?.error.details?.code).toBe("unknown_property");
  });

  it("strict-on refuses the same unknown property per item of a bulk update_properties job", async () => {
    // The filter-in door reaches every item a filter matches with one patch,
    // so it asks the lever per item, of the patch rather than of the merge,
    // and refuses only the items of a type the lever names.
    await setConfig({
      enforcement: { strict_mode: { types: ["core.note"] } },
    });
    const tag = `strict-bulk-action-${ctx.runId}`;
    const note = await client.createItem({
      type: "core.note",
      properties: { body: "before" },
      tags: [tag],
    });
    expect(note.ok, JSON.stringify(note.error)).toBe(true);
    trackItem(ctx, note.data.item.id);
    // The witness: an item of a type the lever does not name, matched by the
    // same filter, takes the same patch, so what refuses the note is the
    // lever and not the job, the filter or the patch.
    const bookmark = await client.createItem({
      type: "core.bookmark",
      properties: { url: "https://example.com/strict-bulk-action" },
      tags: [tag],
    });
    expect(bookmark.ok, JSON.stringify(bookmark.error)).toBe(true);
    trackItem(ctx, bookmark.data.item.id);

    const refused = await runBulkAction({
      action: "update_properties",
      patch: { not_a_real_field: "x" },
      filter: { tags: [tag] },
    });
    expect(refused.succeeded).toBe(1);
    expect(refused.errors).toHaveLength(1);
    expect(refused.errors?.[0]?.id).toBe(note.data.item.id);
    expect(refused.errors?.[0]?.code).toBe("invalid_properties");
    expect(
      refused.errors?.[0]?.details?.code,
      "the job refused the item for some reason of its own rather than the one the create door gives",
    ).toBe("unknown_property");
    expect(
      (await client.getItem(note.data.item.id)).data.item.properties,
      "the refused item was written anyway",
    ).toEqual({ body: "before" });
    expect(
      (await client.getItem(bookmark.data.item.id)).data.item.properties
        .not_a_real_field,
    ).toBe("x");

    // A patch naming only declared properties applies to every item.
    const accepted = await runBulkAction({
      action: "update_properties",
      patch: { title: "declared" },
      filter: { tags: [tag], type: "core.note" },
    });
    expect(accepted.errors ?? []).toEqual([]);
    expect(accepted.succeeded).toBe(1);
    expect(
      (await client.getItem(note.data.item.id)).data.item.properties.title,
    ).toBe("declared");
  });

  it("default-off accepts through the bulk and update doors as it does through the create door", async () => {
    // The other half of the lever, and the reason the two cases above are
    // about the lever rather than about those doors: with nothing
    // configured, both take the property and serve it back. A door that
    // refused it regardless would be a second rule wearing the first
    // one's name.
    await setConfig({});
    const id = uuidv7();
    const bulk = await client.bulkItems({
      items: [
        {
          id,
          type: "core.note",
          properties: { body: "off", not_a_real_field: "x" },
        },
      ],
      atomic: false,
    });
    expect(bulk.ok, JSON.stringify(bulk.error)).toBe(true);
    expect(bulk.data.counts.created).toBe(1);
    trackItem(ctx, id);
    expect(
      (await client.getItem(id)).data.item.properties.not_a_real_field,
      "the bulk door took the item and dropped the property, so the case above refuses something it never writes",
    ).toBe("x");

    const written = await client.getItem(id);
    const patched = await client.updateItem(id, {
      version: written.data.item.version,
      properties: { another_unreal_field: "y" },
    });
    expect(patched.ok, JSON.stringify(patched.error)).toBe(true);
    expect(
      (await client.getItem(id)).data.item.properties.another_unreal_field,
      "the update door took the item and dropped the property",
    ).toBe("y");
  });

  it("default-off accepts through the restore door as it does through the create door", async () => {
    // The other half of the lever, and the reason the case above is about
    // the lever rather than about archives: with nothing configured, both
    // doors take the property. A restore that refused it regardless would
    // be a second rule wearing the first one's name.
    await setConfig({});
    const id = uuidv7();
    const restored = await getOwnerClient().restoreArchive(
      itemsArchive([
        {
          id,
          type: "core.note",
          source: ctx.source,
          properties: { body: "with extras", not_a_real_field: "x" },
        },
      ]),
    );
    expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
    trackItem(ctx, id);
    const read = await client.getItem(id);
    expect(read.status).toBe(200);
    expect(
      read.data.item.properties.not_a_real_field,
      "the restore took the item and dropped the property, so the case above refuses something this door never writes",
    ).toBe("x");
  });
});

describe("the levers that name a type", () => {
  it("holds strict mode and the source allow-list to the type named, not its subtypes", async () => {
    const parentId = `user.lever-parent-${ctx.runId}`;
    const childId = `${parentId}.child`;
    expect(
      (
        await client.registerType({
          id: parentId,
          fields: { name: { type: "string" } },
        })
      ).status,
    ).toBe(201);
    expect(
      (
        await client.registerType({
          id: childId,
          parent: parentId,
          fields: { extra: { type: "string" } },
        })
      ).status,
    ).toBe(201);
    const undeclared = { name: "kept", not_a_real_field: "x" };

    try {
      await setConfig({
        enforcement: { strict_mode: { types: [parentId] } },
      });
      // The witness: the lever bites on the type it names.
      const named = await client.createItem({
        type: parentId,
        properties: undeclared,
      });
      expect(named.status).toBe(400);
      expect(named.error?.error.code).toBe("invalid_properties");
      const sub = await client.createItem({
        type: childId,
        properties: undeclared,
      });
      expect(sub.status, JSON.stringify(sub.error)).toBe(201);
      trackItem(ctx, sub.data.item.id);
      expect(sub.data.item.properties.not_a_real_field).toBe("x");

      const allowed = `${ctx.source}-lever-allowed`;
      await setConfig({
        enforcement: {
          source_allowlist: { types: [parentId], sources: [allowed] },
        },
      });
      const outsider = await client.createItem({
        type: parentId,
        properties: { name: "kept" },
      });
      expect(outsider.status).toBe(403);
      expect(outsider.error?.error.code).toBe("forbidden");
      const insider = await (
        await clientWithSource("lever-allowed", allowed)
      ).createItem({ type: parentId, properties: { name: "kept" } });
      expect(insider.status, JSON.stringify(insider.error)).toBe(201);
      trackItem(ctx, insider.data.item.id);
      const subOutsider = await client.createItem({
        type: childId,
        properties: { name: "kept" },
      });
      expect(subOutsider.status, JSON.stringify(subOutsider.error)).toBe(201);
      trackItem(ctx, subOutsider.data.item.id);
    } finally {
      await setConfig(originalConfig);
    }
  });
});

describe("source_allowlist lever", () => {
  it("rejects writes from non-listed source", async () => {
    await setConfig({
      enforcement: {
        source_allowlist: {
          types: ["core.note"],
          sources: [`${ctx.source}-allowed`],
        },
      },
    });

    const blocked = await clientWithSource(
      "allowlist-blocked",
      `${ctx.source}-blocked`,
    );
    const r = await blocked.createItem({
      type: "core.note",
      properties: { body: "should reject" },
    });
    expect(r.ok).toBe(false);
    expect(r.status).toBe(403);
    expect(r.error?.error.code).toBe("forbidden");
    expect(r.error?.error.details?.type).toBe("core.note");
    expect(r.error?.error.details?.source).toBe(`${ctx.source}-blocked`);
    expect(r.error?.error.details?.allowed).toEqual([`${ctx.source}-allowed`]);
  });

  it("accepts writes from listed source", async () => {
    await setConfig({
      enforcement: {
        source_allowlist: {
          types: ["core.note"],
          sources: [`${ctx.source}-allowed`],
        },
      },
    });

    const allowed = await clientWithSource(
      "allowlist-allowed",
      `${ctx.source}-allowed`,
    );
    const r = await allowed.createItem({
      type: "core.note",
      properties: { body: "should accept" },
    });
    expect(r.ok).toBe(true);
    trackItem(ctx, r.data.item.id);
  });

  it("asks it of every bulk entry, under the source the entry resolves to", async () => {
    // A key whose own source is listed and which claims one that is not.
    // The lever reads the source a write resolves to, so a claim is no way
    // past it on either create door.
    const own = `${ctx.source}-bulk-own`;
    const claimed = `${ctx.source}-bulk-claimed`;
    await setConfig({
      enforcement: {
        source_allowlist: { types: ["core.note"], sources: [own] },
      },
    });
    const minted = await getOwnerClient().createKey({
      label: "allowlist-bulk",
      source: own,
      sources: [claimed],
      permissions: [],
      type_permissions: { "*": "write" },
    });
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    trackKey(ctx, minted.data.id);
    const writer = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: minted.data.key,
    });
    const entry = (source: string, sourceId: string) => ({
      type: "core.note",
      properties: { body: `under ${source}` },
      source,
      source_id: sourceId,
    });

    // The single create refuses the claimed source the list does not name.
    const single = await writer.createItem(entry(claimed, `${claimed}-single`));
    expect(single.status).toBe(403);
    expect(single.error?.error.details).toMatchObject({
      type: "core.note",
      source: claimed,
      allowed: [own],
    });

    const refused = await writer.bulkItems({
      items: [entry(claimed, `${claimed}-bulk`)],
      atomic: false,
    });
    expect(refused.ok, JSON.stringify(refused.error)).toBe(true);
    expect(
      refused.data.results[0]?.outcome,
      "a bulk entry wrote under a source the allow-list excludes, which the single create beside it refuses",
    ).toBe("errored");
    expect(refused.data.results[0]?.error?.code).toBe("forbidden");
    expect(refused.data.results[0]?.error?.details).toMatchObject({
      type: "core.note",
      source: claimed,
      allowed: [own],
    });
    for (const result of refused.data.results) {
      if (result.id !== undefined) trackItem(ctx, result.id);
    }

    // Atomic, the page rolls back with the permission's status, and the
    // entry before the refused one is gone with it.
    const rolled = await writer.bulkItems({
      items: [entry(own, `${own}-atomic`), entry(claimed, `${claimed}-atomic`)],
    });
    expect(rolled.status).toBe(403);
    expect(rolled.error?.error.code).toBe("bulk_atomic_rollback");
    expect(rolled.error?.error.details?.code).toBe("forbidden");
    const ownRows = async () => {
      const listed = await writer.listItems({ source: own, limit: 100 });
      expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
      return listed.data.data.map((item) => item.source_id);
    };
    expect(
      await ownRows(),
      "the rolled-back page left an item behind",
    ).not.toContain(`${own}-atomic`);

    // The witness: the same entry under the key's own source, which the
    // list names, lands, and the listing that found no rolled-back item
    // finds it.
    const landed = await writer.bulkItems({
      items: [entry(own, `${own}-bulk`)],
      atomic: false,
    });
    expect(landed.ok, JSON.stringify(landed.error)).toBe(true);
    expect(landed.data.results[0]?.outcome).toBe("created");
    trackItem(ctx, landed.data.results[0]!.id!);
    const relisted = await ownRows();
    expect(
      relisted,
      "the listing does not surface an item the key wrote under its own source, so the absence above proves nothing",
    ).toContain(`${own}-bulk`);
    expect(relisted).not.toContain(`${own}-atomic`);
  });

  it("refuses an import source the allow-list does not name, and takes one it names", async () => {
    const own = `${ctx.source}-import-own`;
    const listed = `import:core.note/${ctx.runId.toLowerCase()}.listed`;
    const unlisted = `import:core.note/${ctx.runId.toLowerCase()}.unlisted`;
    await setConfig({
      enforcement: {
        source_allowlist: { types: ["core.note"], sources: [own, listed] },
      },
    });
    const minted = await getOwnerClient().createKey({
      label: "allowlist-import",
      source: own,
      permissions: [],
      type_permissions: { "core.note": "write" },
    });
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    trackKey(ctx, minted.data.id);
    const writer = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: minted.data.key,
    });
    const note = (source: string) => ({
      type: "core.note",
      properties: { body: `under ${source}` },
      source,
      source_id: uuidv7(),
    });

    const refused = await writer.createItem(note(unlisted));
    expect(refused.status).toBe(403);
    expect(refused.error?.error.details).toMatchObject({
      type: "core.note",
      source: unlisted,
      allowed: [own, listed],
    });
    const bulk = await writer.bulkItems({
      items: [note(unlisted)],
      atomic: false,
    });
    expect(bulk.ok, JSON.stringify(bulk.error)).toBe(true);
    expect(bulk.data.results[0]?.outcome).toBe("errored");
    expect(bulk.data.results[0]?.error?.details).toMatchObject({
      source: unlisted,
    });

    // The witness: the import source the list names lands for the same key.
    const landed = await writer.createItem(note(listed));
    expect(landed.status, JSON.stringify(landed.error)).toBe(201);
    trackItem(ctx, landed.data.item.id);
    expect(landed.data.item.source).toBe(listed);
  });

  it("asks it of the source an item holds when a bulk entry updates the item by its id", async () => {
    const own = `${ctx.source}-held-own`;
    await setConfig(originalConfig);
    const elsewhere = await client.createItem({
      type: "core.note",
      properties: { body: "under the file's source" },
    });
    expect(elsewhere.status, JSON.stringify(elsewhere.error)).toBe(201);
    trackItem(ctx, elsewhere.data.item.id);
    const writer = await clientWithSource("allowlist-held", own);
    const mine = await writer.createItem({
      type: "core.note",
      properties: { body: "under the writer's source" },
    });
    expect(mine.status, JSON.stringify(mine.error)).toBe(201);
    trackItem(ctx, mine.data.item.id);
    await setConfig({
      enforcement: {
        source_allowlist: { types: ["core.note"], sources: [own] },
      },
    });

    const refused = await writer.bulkItems({
      items: [
        {
          id: elsewhere.data.item.id,
          type: "core.note",
          properties: { body: "updated past the list" },
        },
      ],
      atomic: false,
    });
    expect(refused.status, JSON.stringify(refused.error)).toBe(200);
    expect(refused.data.results[0]?.outcome).toBe("errored");
    expect(refused.data.results[0]?.error?.code).toBe("forbidden");
    expect(refused.data.results[0]?.error?.details).toMatchObject({
      type: "core.note",
      source: ctx.source,
      allowed: [own],
    });
    const rolled = await writer.bulkItems({
      items: [
        {
          id: elsewhere.data.item.id,
          type: "core.note",
          properties: { body: "updated past the list" },
        },
      ],
    });
    expect(rolled.status).toBe(403);
    expect(rolled.error?.error.details?.code).toBe("forbidden");
    const kept = await writer.getItem(elsewhere.data.item.id);
    expect(kept.data.item.properties.body).toBe("under the file's source");

    // The witness: the same entry for an item under the listed source lands.
    const landed = await writer.bulkItems({
      items: [
        {
          id: mine.data.item.id,
          type: "core.note",
          properties: { body: "updated under the list" },
        },
      ],
    });
    expect(landed.status, JSON.stringify(landed.error)).toBe(200);
    expect(landed.data.results[0]?.outcome).toBe("updated");
  });

  it("asks it of the source an item holds when PATCH, a bulk entry by its id and a bulk action update it", async () => {
    const own = `${ctx.source}-upd-held-${uuidv7().slice(-8)}`;
    await setConfig(originalConfig);
    const writer = await clientWithSource("allowlist-upd-held", own);
    const note = async (who: MarfaClient, body: string) => {
      const tag = `upd-held-${uuidv7()}`;
      const made = await who.createItem({
        type: "core.note",
        properties: { body },
        tags: [tag],
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      trackItem(ctx, made.data.item.id);
      return { id: made.data.item.id, tag };
    };
    const patch = async (id: string) => {
      const held = await writer.getItem(id);
      return writer.updateItem(id, {
        properties: { body: `patched ${uuidv7()}` },
        version: held.data.item.version,
      });
    };
    const bulk = (id: string, atomic: boolean) =>
      writer.bulkItems({
        items: [
          { id, type: "core.note", properties: { body: `bulk ${uuidv7()}` } },
        ],
        atomic,
      });
    const action = async (tag: string) => {
      const queued = await writer.bulkAction({
        action: "update_properties",
        patch: { body: `action ${uuidv7()}` },
        filter: { tags: [tag] },
      });
      expect(queued.status, JSON.stringify(queued.error)).toBe(202);
      const job = await writer.pollBulkActionToTerminal(
        (queued.data as BulkActionJob).id,
      );
      expect(job.status).toBe("completed");
      return job.result!;
    };
    const mine = await note(writer, "under the writer's source");
    const elsewhere = await note(client, "under the file's source");

    // The list names the file's source and not the writer's own: an item
    // under the writer's source is refused through every door, and one under
    // the file's source is not.
    await setConfig({
      enforcement: {
        source_allowlist: { types: ["core.note"], sources: [ctx.source] },
      },
    });
    const refusal = { type: "core.note", source: own, allowed: [ctx.source] };

    const patched = await patch(mine.id);
    expect(patched.status, JSON.stringify(patched.error)).toBe(403);
    expect(patched.error?.error.code).toBe("forbidden");
    expect(patched.error?.error.details).toMatchObject(refusal);

    const bulked = await bulk(mine.id, false);
    expect(bulked.status, JSON.stringify(bulked.error)).toBe(200);
    expect(bulked.data.results[0]?.outcome).toBe("errored");
    expect(bulked.data.results[0]?.error?.code).toBe("forbidden");
    expect(bulked.data.results[0]?.error?.details).toMatchObject(refusal);

    const rolled = await bulk(mine.id, true);
    expect(rolled.status).toBe(403);
    expect(rolled.error?.error.details?.code).toBe("forbidden");

    const acted = await action(mine.tag);
    expect(acted.succeeded).toBe(0);
    expect(acted.errors?.[0]?.id).toBe(mine.id);
    expect(acted.errors?.[0]?.code).toBe("forbidden");
    expect(acted.errors?.[0]?.details).toMatchObject(refusal);

    // A write that would leave the item as it stands is refused too.
    const held = await writer.getItem(mine.id);
    const same = { body: "under the writer's source" };
    const unchangedPatch = await writer.updateItem(mine.id, {
      properties: same,
      version: held.data.item.version,
    });
    expect(unchangedPatch.status, JSON.stringify(unchangedPatch.error)).toBe(
      403,
    );
    const unchangedBulk = await writer.bulkItems({
      items: [{ id: mine.id, type: "core.note", properties: same }],
      atomic: false,
    });
    expect(unchangedBulk.data.results[0]?.outcome).toBe("errored");
    expect(unchangedBulk.data.results[0]?.error?.code).toBe("forbidden");

    expect(
      (await writer.getItem(mine.id)).data.item.properties.body,
      "an update the list refuses was written",
    ).toBe("under the writer's source");

    // The witness for the other direction: the item under the listed source
    // takes the same updates from the same writer, whose own source the list
    // does not name.
    expect((await patch(elsewhere.id)).status).toBe(200);
    const landed = await bulk(elsewhere.id, false);
    expect(landed.status, JSON.stringify(landed.error)).toBe(200);
    expect(landed.data.results[0]?.outcome).toBe("updated");
    const landedAtomic = await bulk(elsewhere.id, true);
    expect(landedAtomic.status, JSON.stringify(landedAtomic.error)).toBe(200);
    expect(landedAtomic.data.results[0]?.outcome).toBe("updated");
    const done = await action(elsewhere.tag);
    expect(done.errors ?? []).toEqual([]);
    expect(done.succeeded).toBe(1);

    // The witness for the refusals: once the list names the writer's own
    // source, the item that was refused takes every update.
    await setConfig({
      enforcement: {
        source_allowlist: {
          types: ["core.note"],
          sources: [ctx.source, own],
        },
      },
    });
    expect((await patch(mine.id)).status).toBe(200);
    expect((await bulk(mine.id, false)).data.results[0]?.outcome).toBe(
      "updated",
    );
    expect((await action(mine.tag)).succeeded).toBe(1);
    const current = await writer.getItem(mine.id);
    const acknowledged = await writer.updateItem(mine.id, {
      properties: current.data.item.properties,
      version: current.data.item.version,
    });
    expect(
      acknowledged.status,
      "the unchanged write the list refused is not acknowledged once the list names the source",
    ).toBe(200);
    expect(acknowledged.data.acknowledged).toBe(true);
  });

  it("answers a trashed item the same on POST /items and on a bulk entry, whatever the list names", async () => {
    const own = `${ctx.source}-upd-bin-${uuidv7().slice(-8)}`;
    await setConfig(originalConfig);
    const writer = await clientWithSource("allowlist-upd-bin", own);
    const sourceId = uuidv7();
    const entry = {
      type: "core.note",
      properties: { body: "a re-sync" },
      source_id: sourceId,
    };
    const made = await writer.createItem(entry);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);
    expect((await writer.deleteItem(made.data.item.id)).ok).toBe(true);
    await setConfig({
      enforcement: {
        source_allowlist: { types: ["core.note"], sources: [ctx.source] },
      },
    });

    const single = await writer.createItem(entry);
    expect(single.status, JSON.stringify(single.error)).toBe(200);
    expect(single.data.acknowledged).toBe(true);
    expect(single.data.item.id).toBe(made.data.item.id);
    const bulk = await writer.bulkItems({ items: [entry] });
    expect(bulk.status, JSON.stringify(bulk.error)).toBe(200);
    expect(bulk.data.results[0]).toMatchObject({
      outcome: "skipped",
      id: made.data.item.id,
      reason: "trashed",
    });

    // The witness: the list does refuse the key's own source, on a create
    // through either door.
    const fresh = { ...entry, source_id: uuidv7() };
    const refused = await writer.createItem(fresh);
    expect(refused.status, JSON.stringify(refused.error)).toBe(403);
    const refusedBulk = await writer.bulkItems({
      items: [fresh],
      atomic: false,
    });
    expect(refusedBulk.data.results[0]?.outcome).toBe("errored");
  });

  it("asks it of the source an item holds when a bulk entry updates it by its natural key, as PATCH does", async () => {
    const own = `${ctx.source}-upd-key-${uuidv7().slice(-8)}`;
    const claimed = `${own}-claimed`;
    await setConfig(originalConfig);
    const minted = await getOwnerClient().createKey({
      label: "allowlist-upd-key",
      source: own,
      sources: [claimed],
      permissions: [],
      type_permissions: { "*": "write" },
    });
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    trackKey(ctx, minted.data.id);
    const writer = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: minted.data.key,
    });
    const sourceId = uuidv7();
    const made = await writer.createItem({
      type: "core.note",
      properties: { body: "under a claimed source" },
      source: claimed,
      source_id: sourceId,
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);
    const byKey = (atomic: boolean) =>
      writer.bulkItems({
        items: [
          {
            type: "core.note",
            properties: { body: `by key ${uuidv7()}` },
            source: claimed,
            source_id: sourceId,
          },
        ],
        atomic,
      });
    const patch = async () => {
      const held = await writer.getItem(made.data.item.id);
      return writer.updateItem(made.data.item.id, {
        properties: { body: `patched ${uuidv7()}` },
        version: held.data.item.version,
      });
    };

    await setConfig({
      enforcement: {
        source_allowlist: { types: ["core.note"], sources: [own] },
      },
    });
    const refusal = { type: "core.note", source: claimed, allowed: [own] };
    const patched = await patch();
    expect(patched.status, JSON.stringify(patched.error)).toBe(403);
    expect(patched.error?.error.details).toMatchObject(refusal);
    const bulked = await byKey(false);
    expect(bulked.status, JSON.stringify(bulked.error)).toBe(200);
    expect(bulked.data.results[0]?.outcome).toBe("errored");
    expect(bulked.data.results[0]?.error?.code).toBe("forbidden");
    expect(bulked.data.results[0]?.error?.details).toMatchObject(refusal);
    const rolled = await byKey(true);
    expect(rolled.status).toBe(403);
    expect(rolled.error?.error.details?.code).toBe("forbidden");

    // The witness: with the claimed source on the list, both doors update
    // the same item.
    await setConfig({
      enforcement: {
        source_allowlist: { types: ["core.note"], sources: [own, claimed] },
      },
    });
    expect((await patch()).status).toBe(200);
    const landed = await byKey(false);
    expect(landed.status, JSON.stringify(landed.error)).toBe(200);
    expect(landed.data.results[0]?.outcome).toBe("updated");
    expect(landed.data.results[0]?.id).toBe(made.data.item.id);
  });

  it("asks it of the type a PATCH, a bulk entry and a type move leave the item with", async () => {
    const own = `${ctx.source}-upd-move-${uuidv7().slice(-8)}`;
    await setConfig(originalConfig);
    const writer = await clientWithSource("allowlist-upd-move", own);
    const ns = `allowmove${uuidv7().replace(/-/g, "").slice(-8)}`;
    for (const id of [`${ns}.deal`, `${ns}.contract`]) {
      const registered = await client.registerType({
        id,
        fields: { name: { type: "string" } },
      } as never);
      expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
    }
    const note = async (type: string, properties: Record<string, unknown>) => {
      const made = await writer.createItem({ type, properties });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      trackItem(ctx, made.data.item.id);
      return made.data.item;
    };
    const url = (id: string) => `https://example.com/${id}`;
    const patched = await note("core.note", { body: "to patch" });
    const bulked = await note("core.note", { body: "to bulk" });
    const moved = await note(`${ns}.deal`, { name: "to move" });
    const list = (sources: string[]) =>
      setConfig({
        enforcement: {
          source_allowlist: {
            types: ["core.bookmark", `${ns}.contract`],
            sources,
          },
        },
      });
    const retype = (id: string) =>
      writer.bulkItems({
        retype: true,
        atomic: false,
        items: [{ id, type: "core.bookmark", properties: { url: url(id) } }],
      });
    const patch = async (item: { id: string; version: number }) =>
      writer.updateItem(item.id, {
        version: item.version,
        type: "core.bookmark",
        retype: true,
        properties: { url: url(item.id) },
      });
    const typeMove = async () => {
      const queued = await writer.moveType(`${ns}.deal`, {
        to: `${ns}.contract`,
      });
      expect(queued.status, JSON.stringify(queued.error)).toBe(202);
      const job = await writer.pollBulkActionToTerminal(
        (queued.data as BulkActionJob).id,
      );
      expect(job.status).toBe("completed");
      return job.result!;
    };

    await list([ctx.source]);
    const refused = (type: string) => ({
      type,
      source: own,
      allowed: [ctx.source],
    });
    const byPatch = await patch(patched);
    expect(byPatch.status, JSON.stringify(byPatch.error)).toBe(403);
    expect(byPatch.error?.error.details).toMatchObject(
      refused("core.bookmark"),
    );
    const byBulk = await retype(bulked.id);
    expect(byBulk.status, JSON.stringify(byBulk.error)).toBe(200);
    expect(byBulk.data.results[0]?.outcome).toBe("errored");
    expect(byBulk.data.results[0]?.error?.details).toMatchObject(
      refused("core.bookmark"),
    );
    const byMove = await typeMove();
    expect(byMove.succeeded).toBe(0);
    expect(byMove.errors?.[0]?.id).toBe(moved.id);
    expect(byMove.errors?.[0]?.code).toBe("forbidden");
    expect(byMove.errors?.[0]?.details).toMatchObject(
      refused(`${ns}.contract`),
    );
    for (const item of [patched, bulked, moved]) {
      expect(
        (await writer.getItem(item.id)).data.item.type,
        "a move the list refuses was written",
      ).not.toMatch(/bookmark|contract/);
    }

    // The witness: with the writer's source on the list, each door moves the
    // item it refused.
    await list([ctx.source, own]);
    expect((await patch(patched)).status).toBe(200);
    expect((await retype(bulked.id)).data.results[0]?.outcome).toBe("updated");
    const done = await typeMove();
    expect(done.errors ?? []).toEqual([]);
    expect(done.succeeded).toBe(1);
  });
});

describe("source_filter lever", () => {
  it("narrows reads to listed sources", async () => {
    await setConfig({});
    const a = await clientWithSource(
      "filter-source-a",
      `${ctx.source}-source-a`,
    );
    const b = await clientWithSource(
      "filter-source-b",
      `${ctx.source}-source-b`,
    );

    const ra = await a.createItem({
      type: "core.note",
      properties: { body: "from-a" },
      tags: [`filter-${ctx.runId}`],
    });
    expect(ra.ok).toBe(true);
    trackItem(ctx, ra.data.item.id);
    const rb = await b.createItem({
      type: "core.note",
      properties: { body: "from-b" },
      tags: [`filter-${ctx.runId}`],
    });
    expect(rb.ok).toBe(true);
    trackItem(ctx, rb.data.item.id);

    await setConfig({
      enforcement: {
        source_filter: {
          types: ["core.note"],
          sources: [`${ctx.source}-source-a`],
        },
      },
    });

    const list = await client.listItems({
      type: "core.note",
      tags: [`filter-${ctx.runId}`],
    });
    expect(list.ok).toBe(true);
    const ids = list.data.data.map((i) => i.id);
    expect(ids).toContain(ra.data.item.id);
    expect(ids).not.toContain(rb.data.item.id);
  });

  /**
   * The lever applies per item, on every read that returns a set, so covering
   * `/items` alone proves nothing. Each surface below reaches items by a
   * different path: a different index, a stream, an aggregate. A filter
   * applied in the list handler rather than in the query layer passes
   * `/items` and fails these.
   */
  it("narrows every read that returns a set, not just the list route", async () => {
    await setConfig({});

    const marker = `surfaces-${ctx.runId}`;
    const visible = await clientWithSource(
      "surfaces-visible",
      `${ctx.source}-surfaces-visible`,
    );
    const hidden = await clientWithSource(
      "surfaces-hidden",
      `${ctx.source}-surfaces-hidden`,
    );

    const shown = await visible.createItem({
      type: "core.note",
      properties: { body: `visible ${marker}` },
      tags: [marker],
    });
    expect(shown.ok).toBe(true);
    trackItem(ctx, shown.data.item.id);

    const concealed = await hidden.createItem({
      type: "core.note",
      properties: { body: `concealed ${marker}` },
      tags: [marker, `${marker}-hidden-only`],
    });
    expect(concealed.ok).toBe(true);
    trackItem(ctx, concealed.data.item.id);

    // The tag listing, a facet of the listing: before the lever it counts both
    // notes and names the tag only the concealed one carries.
    const tagCounts = async (): Promise<Record<string, number>> => {
      const tags = await client.listTags();
      expect(tags.ok).toBe(true);
      return Object.fromEntries(tags.data.data.map((t) => [t.tag, t.count]));
    };
    const tagsBefore = await tagCounts();
    expect(tagsBefore[marker]).toBe(2);
    expect(tagsBefore[`${marker}-hidden-only`]).toBe(1);

    const statsBefore = await client.itemStats();
    expect(statsBefore.ok).toBe(true);
    await expectMatchesSchema("GET", "/items/stats", 200, statsBefore.data);
    const activeBefore = statsBefore.data["active"] ?? 0;

    await setConfig({
      enforcement: {
        source_filter: {
          types: ["core.note"],
          sources: [`${ctx.source}-surfaces-visible`],
        },
      },
    });

    // Full-text search: a separate index from the list query.
    const found = await client.search(marker, { limit: 50 });
    expect(found.ok).toBe(true);
    const searchIds = found.data.data.map((r) => r.item.id);
    // Both directions. Asserting only the absence passes vacuously against a
    // search that returned nothing at all, which is a plausible outcome — the
    // write happened milliseconds earlier and indexing need not be synchronous
    // — and would report the filter working when the index is simply empty.
    expect(searchIds).toContain(shown.data.item.id);
    expect(searchIds).not.toContain(concealed.data.item.id);

    // Export: a stream, built by a different reader from the paged list.
    const exported = await client.exportItems({ type: "core.note" });
    expect(exported.ok).toBe(true);
    expect(exported.data).not.toContain(concealed.data.item.id);
    expect(exported.data).toContain(shown.data.item.id);

    // Stats: an aggregate, keyed by lifecycle state. It returns counts
    // rather than items, so a filter applied while shaping a response instead
    // of inside the query leaves this number unchanged while every other read
    // narrows. The filter admits one source, so at minimum the note written
    // by the other one stops counting.
    const statsAfter = await client.itemStats();
    expect(statsAfter.ok).toBe(true);
    expect(statsAfter.data["active"] ?? 0).toBeLessThan(activeBefore);

    // Tags: a tag counted over hidden items would open to an empty listing, so
    // the shared tag counts the one visible item and the other is not named.
    const tagsAfter = await tagCounts();
    expect(tagsAfter[marker]).toBe(1);
    expect(tagsAfter[`${marker}-hidden-only`]).toBeUndefined();
  });

  it("narrows only the types the source filter names, and their subtypes", async () => {
    const parentId = `user.filter-parent-${ctx.runId}`;
    const childId = `${parentId}.child`;
    expect(
      (
        await client.registerType({
          id: parentId,
          fields: { name: { type: "string" } },
        })
      ).status,
    ).toBe(201);
    expect(
      (
        await client.registerType({
          id: childId,
          parent: parentId,
          fields: { extra: { type: "string" } },
        })
      ).status,
    ).toBe(201);
    const shown = await clientWithSource(
      "filter-types-shown",
      `${ctx.source}-types-shown`,
    );
    const other = await clientWithSource(
      "filter-types-other",
      `${ctx.source}-types-other`,
    );
    const tag = `filter-types-${ctx.runId}`;
    const write = async (
      writer: MarfaClient,
      type: string,
      properties: Record<string, unknown>,
    ): Promise<string> => {
      const r = await writer.createItem({ type, properties, tags: [tag] });
      expect(r.status, JSON.stringify(r.error)).toBe(201);
      trackItem(ctx, r.data.item.id);
      return r.data.item.id;
    };

    try {
      await setConfig({});
      const named = await write(shown, parentId, { name: "named, shown" });
      const sub = await write(shown, childId, { name: "subtype, shown" });
      const namedHidden = await write(other, parentId, {
        name: "named, other",
      });
      const subHidden = await write(other, childId, { name: "subtype, other" });
      const unnamed = await write(other, "core.note", { body: "unnamed" });
      const listed = async (): Promise<string[]> => {
        const r = await client.listItems({ tags: [tag], limit: 100 });
        expect(r.status, JSON.stringify(r.error)).toBe(200);
        return r.data.data.map((i) => i.id).sort();
      };
      // The witness: nothing narrows until the lever is set.
      expect(await listed()).toEqual(
        [named, sub, namedHidden, subHidden, unnamed].sort(),
      );

      await setConfig({
        enforcement: {
          source_filter: {
            types: [parentId],
            sources: [`${ctx.source}-types-shown`],
          },
        },
      });
      expect(await listed()).toEqual([named, sub, unnamed].sort());
    } finally {
      await setConfig(originalConfig);
    }
  });

  /**
   * `GET /items/{id}` is deliberately exempt, and that is worth pinning.
   *
   * The lever narrows a result set; it is not an access-control gate, and the
   * id read is already fenced by the caller's type permissions. Quietly adding it
   * here would turn a filtered-out item into a 404 for a caller holding its id,
   * which reads as data loss rather than as a filter. Without a test the
   * exemption looks like an oversight and gets "fixed".
   */
  it("does not narrow a read by id", async () => {
    await setConfig({});

    const hidden = await clientWithSource(
      "byid-hidden",
      `${ctx.source}-byid-hidden`,
    );
    const created = await hidden.createItem({
      type: "core.note",
      properties: { body: `by-id ${ctx.runId}` },
    });
    expect(created.ok).toBe(true);
    trackItem(ctx, created.data.item.id);

    await setConfig({
      enforcement: {
        source_filter: {
          types: ["core.note"],
          sources: [`${ctx.source}-nothing-matches-this`],
        },
      },
    });

    const byId = await client.getItem(created.data.item.id);
    expect(byId.ok).toBe(true);
    expect(byId.data.item.id).toBe(created.data.item.id);
  });

  it("leaves out of a window the events the instance's source filter does not admit", async () => {
    const listed = `${ctx.source}-occ-listed`;
    const unlisted = `${ctx.source}-occ-unlisted`;
    const inFilter = await clientWithSource("occ-listed", listed);
    const outOfFilter = await clientWithSource("occ-unlisted", unlisted);
    const write = async (
      writer: MarfaClient,
      title: string,
      properties: Record<string, unknown>,
    ): Promise<string> => {
      const r = await writer.createItem({
        type: "core.event",
        properties: { title: `${title} ${ctx.runId}`, ...properties },
      });
      expect(r.status, JSON.stringify(r.error)).toBe(201);
      trackItem(ctx, r.data.item.id);
      return r.data.item.id;
    };
    const window = {
      from: "2057-05-10T00:00:00.000Z",
      to: "2057-05-11T00:00:00.000Z",
    };
    const occurring = async (): Promise<string[]> => {
      const r = await client.listOccurrences(window);
      expect(r.status, JSON.stringify(r.error)).toBe(200);
      return [...new Set(r.data.data.map((o) => o.item.id))].sort();
    };

    try {
      await setConfig({});
      const shown = await write(inFilter, "listed", {
        starts_at: "2057-05-10T09:00:00.000Z",
        ends_at: "2057-05-10T10:00:00.000Z",
      });
      const hidden = await write(outOfFilter, "unlisted", {
        starts_at: "2057-05-10T09:00:00.000Z",
        ends_at: "2057-05-10T10:00:00.000Z",
      });
      const shownSeries = await write(inFilter, "listed series", {
        starts_at: "2057-05-09T12:00:00.000Z",
        recurrence: ["RRULE:FREQ=DAILY;COUNT=3"],
      });
      const hiddenSeries = await write(outOfFilter, "unlisted series", {
        starts_at: "2057-05-09T12:00:00.000Z",
        recurrence: ["RRULE:FREQ=DAILY;COUNT=3"],
      });

      // The witness: before the filter the window holds both sources'
      // events, standalone and recurring.
      expect(await occurring()).toEqual(
        [shown, hidden, shownSeries, hiddenSeries].sort(),
      );

      await setConfig({
        enforcement: {
          source_filter: { types: ["core.event"], sources: [listed] },
        },
      });
      expect(await occurring()).toEqual([shown, shownSeries].sort());
    } finally {
      await setConfig(originalConfig);
    }
  });

  it("answers an item the instance's source filter leaves out of listings, as a read by key", async () => {
    const hiddenSource = `${ctx.source}-lookup-hidden`;
    const hidden = await clientWithSource("lookup-hidden", hiddenSource);
    const sourceId = `lookup-filtered-${ctx.runId}`;
    const tag = `lookup-filtered-${ctx.runId}`;
    const created = await hidden.createItem({
      type: "core.note",
      source_id: sourceId,
      properties: { body: `by key ${ctx.runId}` },
      tags: [tag],
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    trackItem(ctx, created.data.item.id);
    const id = created.data.item.id;
    const found = async (input: Record<string, unknown>): Promise<string[]> => {
      const r = await client.lookupItems({
        type: "core.note",
        ...input,
      });
      expect(r.status, JSON.stringify(r.error)).toBe(200);
      return r.data.data.map((i) => i.id);
    };
    const listed = async (): Promise<string[]> => {
      const r = await client.listItems({ type: "core.note", tags: [tag] });
      expect(r.status, JSON.stringify(r.error)).toBe(200);
      return r.data.data.map((i) => i.id);
    };

    try {
      await setConfig({});
      // The witness: the item is listed before the filter, so its absence
      // from the listing below is the filter's doing.
      expect(await listed()).toEqual([id]);

      await setConfig({
        enforcement: {
          source_filter: {
            types: ["core.note"],
            sources: [`${ctx.source}-nothing-matches-this`],
          },
        },
      });
      expect(await listed()).toEqual([]);
      expect(await found({ ids: [id] })).toEqual([id]);
      expect(
        await found({ source: hiddenSource, source_ids: [sourceId] }),
      ).toEqual([id]);
    } finally {
      await setConfig(originalConfig);
    }
  });
});

describe("a key's own levers", () => {
  /** A note carrying a property `core.note` does not declare. */
  const undeclared = {
    type: "core.note",
    properties: { body: "with extras", not_a_real_field: "x" },
  };

  /** A key the working key mints, writing notes, with the levers named. */
  async function keyWith(
    label: string,
    extra: Partial<ApiKeyRequest> = {},
  ): Promise<{ client: MarfaClient; id: string }> {
    const minted = await client.createKey({
      label,
      source: `${ctx.source}-${label}`,
      type_permissions: { "core.note": "write" },
      ...extra,
    });
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    trackKey(ctx, minted.data.id);
    return {
      client: new MarfaClient({ baseUrl: apiUrl, apiKey: minted.data.key }),
      id: minted.data.id,
    };
  }

  async function write(writer: MarfaClient): Promise<number> {
    const r = await writer.createItem(undeclared);
    if (r.ok) trackItem(ctx, r.data.item.id);
    return r.status;
  }

  it("replaces the instance's lever for the key, loosening as well as tightening", async () => {
    await setConfig({ enforcement: { strict_mode: { types: ["core.note"] } } });
    const loose = await keyWith("levers-loose", {
      enforcement_override: { strict_mode: { types: [] } },
    });
    // The witness: the instance's lever refuses a key with none of its own.
    const inheriting = await keyWith("levers-inheriting");
    expect(
      await write(inheriting.client),
      "the instance's strict mode admitted an undeclared property, so the key below loosens nothing",
    ).toBe(400);
    expect(
      await write(loose.client),
      "a key's own strict mode did not loosen the instance's for it",
    ).toBe(201);

    await setConfig({});
    const tight = await keyWith("levers-tight", {
      enforcement_override: { strict_mode: { types: ["core.note"] } },
    });
    expect(
      await write(inheriting.client),
      "with no lever on the instance an undeclared property was refused, so the refusal below may be every write",
    ).toBe(201);
    expect(
      await write(tight.client),
      "a key's own strict mode did not tighten the instance's for it",
    ).toBe(400);
  });

  it("leaves a lever it does not set to the instance", async () => {
    await setConfig({
      enforcement: {
        strict_mode: { types: ["core.note"] },
        source_allowlist: { types: ["core.note"], sources: [ctx.source] },
      },
    });
    const loose = await keyWith("levers-one", {
      enforcement_override: { strict_mode: { types: [] } },
    });
    // The witness: a listed source writes the same note.
    const listed = await client.createItem({
      type: "core.note",
      properties: { body: "listed" },
    });
    expect(listed.status).toBe(201);
    trackItem(ctx, listed.data.item.id);
    const refused = await loose.client.createItem({
      type: "core.note",
      properties: { body: "unlisted" },
    });
    if (refused.ok) trackItem(ctx, refused.data.item.id);
    expect(
      refused.status,
      "a key setting only strict mode escaped the instance's source allowlist too",
    ).toBe(403);
    expect(refused.error?.error.code).toBe("forbidden");
  });

  it("reads back on the mint, the listing, the key itself and the update, is replaced whole and cleared by null", async () => {
    await setConfig({});
    const first = { strict_mode: { types: ["core.note"] } };
    const second = {
      source_filter: { types: ["core.note"], sources: [ctx.source] },
    };
    const minted = await client.createKey({
      label: "levers-read",
      source: `${ctx.source}-levers-read`,
      type_permissions: { "core.note": "write" },
      enforcement_override: first,
    });
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    trackKey(ctx, minted.data.id);
    await expectMatchesSchema("POST", "/keys", 201, minted.data);
    expect(minted.data.enforcement_override).toEqual(first);
    const own = new MarfaClient({ baseUrl: apiUrl, apiKey: minted.data.key });

    const listed = await client.listKeys();
    expect(listed.ok, "the key listing failed").toBe(true);
    expect(
      listed.data.data.find((k) => k.id === minted.data.id)
        ?.enforcement_override,
    ).toEqual(first);
    const current = await own.getCurrentKey();
    expect(current.status).toBe(200);
    await expectMatchesSchema("GET", "/keys/current", 200, current.data);
    expect(
      current.data.enforcement_override,
      "a key reading itself does not see its own levers",
    ).toEqual(first);

    const replaced = await client.updateKey(minted.data.id, {
      enforcement_override: second,
    });
    expect(replaced.status, JSON.stringify(replaced.error)).toBe(200);
    expect(
      replaced.data.enforcement_override,
      "an update merged the levers rather than replacing them",
    ).toEqual(second);
    expect((await own.getCurrentKey()).data.enforcement_override).toEqual(
      second,
    );

    const cleared = await client.updateKey(minted.data.id, {
      enforcement_override: null,
    });
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    expect("enforcement_override" in cleared.data).toBe(false);
    expect("enforcement_override" in (await own.getCurrentKey()).data).toBe(
      false,
    );
  });

  it("names the field a lever lacks, on the mint and on the update", async () => {
    const lever = { source_filter: { sources: [ctx.source] } };
    const field = "enforcement_override.source_filter.types";
    // One fault, one answer: the update is held to the mint's refusal.
    const minted = await client.createKey({
      label: "levers-lacking",
      source: `${ctx.source}-levers-lacking`,
      enforcement_override: lever as never,
    });
    expect(minted.status).toBe(400);
    expect(minted.error?.error.code).toBe("missing_required_field");
    expect(minted.error?.error.details?.field).toBe(field);
    expect(minted.error?.error.message).toBe(`${field} is required`);

    const holder = await keyWith("levers-lacking-held");
    const refused = await client.updateKey(holder.id, {
      enforcement_override: lever as never,
    });
    expect(refused.status).toBe(400);
    expect(refused.error).toEqual(minted.error);

    const after = await client.listKeys();
    expect(
      after.data.data.find((k) => k.id === holder.id)?.enforcement_override,
      "a refused update stored a lever",
    ).toBeUndefined();
    expect(
      after.data.data.some((k) => k.label === "levers-lacking"),
      "a refused mint stored a key",
    ).toBe(false);
  });

  it("refuses a mint or an update naming levers to a caller without config.manage", async () => {
    const lever = { strict_mode: { types: [] } };
    const minter = await keyWith("levers-minter", {
      permissions: ["keys.mint"],
    });
    // The witness: the same caller mints and changes a key when the body
    // names no levers, so the refusals below are the levers'.
    const plain = await minter.client.createKey({
      label: "levers-plain",
      source: `${ctx.source}-levers-plain`,
      type_permissions: { "core.note": "write" },
    });
    expect(plain.status, JSON.stringify(plain.error)).toBe(201);
    trackKey(ctx, plain.data.id);
    const relabeled = await minter.client.updateKey(plain.data.id, {
      label: "levers-plain-relabeled",
    });
    expect(relabeled.status, JSON.stringify(relabeled.error)).toBe(200);

    const refusals = [
      await minter.client.createKey({
        label: "levers-refused",
        source: `${ctx.source}-levers-refused`,
        type_permissions: { "core.note": "write" },
        enforcement_override: lever,
      }),
      await minter.client.updateKey(plain.data.id, {
        enforcement_override: lever,
      }),
      await minter.client.updateKey(plain.data.id, {
        enforcement_override: null,
      }),
    ];
    // A caller holding `keys.manage` is held to the same permission.
    const managing = await getManagementClient().createKey({
      label: "levers-manager",
      source: `${ctx.source}-levers-manager`,
      permissions: ["keys.manage"],
    });
    expect(managing.status, JSON.stringify(managing.error)).toBe(201);
    trackKey(ctx, managing.data.id);
    const manager = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: managing.data.key,
    });
    refusals.push(
      await manager.updateKey(plain.data.id, {
        enforcement_override: lever,
      }),
    );
    for (const refused of refusals) {
      expect(refused.status, JSON.stringify(refused.error)).toBe(403);
      expect(refused.error?.error.code).toBe("forbidden");
      expect(refused.error?.error.details?.required_scope).toBe(
        "config.manage",
      );
    }
    const listed = await client.listKeys();
    expect(
      listed.data.data.find((k) => k.id === plain.data.id)
        ?.enforcement_override,
      "a refused update stored a lever",
    ).toBeUndefined();
    expect(
      listed.data.data.some((k) => k.label === "levers-refused"),
      "a refused mint stored a key",
    ).toBe(false);
  });

  it("is not taken from the creator by a mint naming none", async () => {
    const creator = await keyWith("levers-creator", {
      permissions: ["keys.mint"],
      enforcement_override: { strict_mode: { types: ["core.note"] } },
    });
    expect(
      (await creator.client.getCurrentKey()).data.enforcement_override,
      "the creator holds no levers, so the child below inherits nothing either way",
    ).toBeDefined();
    const child = await creator.client.createKey({
      label: "levers-child",
      source: `${ctx.source}-levers-child`,
    });
    expect(child.status, JSON.stringify(child.error)).toBe(201);
    trackKey(ctx, child.data.id);
    expect("enforcement_override" in child.data).toBe(false);
  });

  it(
    "an app holding config.manage sets a key's levers looser than the instance's, and one without it is refused",
    async () => {
      const server = await bootFreshServer("key-levers-app");
      try {
        const working = new MarfaClient({
          baseUrl: server.apiUrl,
          apiKey: server.workingKey,
        });
        const configured = await working.updateConfig({
          enforcement: { strict_mode: { types: ["core.note"] } },
        });
        expect(configured.status, JSON.stringify(configured.error)).toBe(200);
        const app = new MarfaClient({
          baseUrl: server.apiUrl,
          apiKey: await approvedAppToken(server),
        });

        const mint = async (
          label: string,
          extra: Partial<ApiKeyRequest> = {},
        ): Promise<MarfaClient> => {
          const minted = await app.createKey({
            label,
            source: label,
            type_permissions: { "core.note": "write" },
            ...extra,
          });
          expect(minted.status, JSON.stringify(minted.error)).toBe(201);
          expect(minted.data.oauth_client_id).toBeDefined();
          return new MarfaClient({
            baseUrl: server.apiUrl,
            apiKey: minted.data.key,
          });
        };
        // The witness: an app's key with no levers of its own is held to
        // the instance's.
        const plain = await mint("app-plain");
        expect((await plain.createItem(undeclared)).status).toBe(400);

        const loose = await mint("app-loose", {
          enforcement_override: { strict_mode: { types: [] } },
        });
        expect(
          (await loose.createItem(undeclared)).status,
          "an app could not set a key's levers looser than the instance's",
        ).toBe(201);

        const unconfigured = new MarfaClient({
          baseUrl: server.apiUrl,
          apiKey: await approvedAppToken(server, [
            "core.note:write",
            "keys.mint",
          ]),
        });
        // The witness: the same app mints the key when it names no levers.
        const allowed = await unconfigured.createKey({
          label: "app-unconfigured-plain",
          source: "app-unconfigured-plain",
          type_permissions: { "core.note": "write" },
        });
        expect(allowed.status, JSON.stringify(allowed.error)).toBe(201);
        const refused = await unconfigured.createKey({
          label: "app-unconfigured",
          source: "app-unconfigured",
          type_permissions: { "core.note": "write" },
          enforcement_override: { strict_mode: { types: [] } },
        });
        expect(refused.status, JSON.stringify(refused.error)).toBe(403);
        expect(refused.error?.error.code).toBe("forbidden");
        expect(refused.error?.error.details?.required_scope).toBe(
          "config.manage",
        );
      } finally {
        await server.stop();
      }
    },
    2 * FRESH_SERVER_TIMEOUT_MS + 120_000,
  );
});
