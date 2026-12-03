// `core`, `system` and `marfa` cannot be registered over HTTP at all, so registration and archive restore agree on what a dataset may contain.

import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackKey,
  trackType,
  cleanup,
} from "../../utils/setup.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "namespace",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

async function narrowClient(label: string): Promise<MarfaClient> {
  // `metadata.types:write` is needed as well as content reach: the metadata gate runs first, and a key without it never reaches the reserved-namespace check.
  const resp = await client.createKey({
    label,
    source: `${ctx.source}-${label}`,
    type_permissions: { "*": "write" },
    metadata_permissions: { "*": "write" },
  });
  expect(resp.ok).toBe(true);
  trackKey(ctx, resp.data.id);
  return new MarfaClient({ baseUrl: apiUrl, apiKey: resp.data.key });
}

describe("namespace grammar", () => {
  it("accepts user.<type>", async () => {
    const r = await client.createItem({
      type: "user.namespace-accept-user",
      properties: {},
    });
    // Two create-time gates run in order, grammar then registration, and no `user.*` schema is pre-registered, so stopping at the registration gate proves the grammar accepted the namespace.
    expect(r.status).toBe(400);
    expect(r.error?.error.code).toBe("unknown_type");
  });

  it("accepts common.<type> as a well-formed identifier", async () => {
    for (const type of [
      "common.namespace-accept-common",
      "common.namespace-accept-common.spike",
    ]) {
      const r = await client.createItem({ type, properties: {} });
      expect(r.status, type).toBe(400);
      expect(r.error?.error.code, type).toBe("unknown_type");
    }
  });

  it("rejects app.<X> with only one segment after app.", async () => {
    const r = await client.createItem({
      type: "app.foo",
      properties: {},
    });
    expect(r.ok).toBe(false);
    expect(r.status).toBe(400);
    expect(r.error?.error.code).toBe("validation_error");
    // The field is the witness: `validation_error` is the code every shape failure answers, so the code alone would pass if the grammar gate went.
    const errors = r.error?.error.details?.errors as
      { path: string }[] | undefined;
    expect(errors?.[0]?.path).toBe("type");
  });

  // A type under a root that heads a scope family, such as `keys.thing`, would be an item no grant can reach; `space` heads nothing and is reserved so nobody may claim it.
  const REFUSED_ROOTS = [
    "schema",
    "keys",
    "items",
    "webhooks",
    "config",
    "audit",
    "grants",
    "instance",
    "connectors",
    "blobs",
    "backups",
    "sign_ins",
    "content",
    "metadata",
    "edge",
    "profile",
    "space",
  ];

  it("refuses a two-segment type under every root the grammar reserves", async () => {
    for (const root of REFUSED_ROOTS) {
      const r = await client.createItem({
        type: `${root}.namespace-refused`,
        properties: {},
      });
      expect(r.status, root).toBe(400);
      // `validation_error`, not `unknown_type`: an unregistered publisher type answers `unknown_type` and could be registered, and these never can.
      expect(r.error?.error.code, root).toBe("validation_error");
      const errors = r.error?.error.details?.errors as
        { path: string }[] | undefined;
      expect(errors?.[0]?.path, root).toBe("type");
    }
  });

  it("refuses an app type with more than one segment after app.", async () => {
    // The witness: three segments is the one form `app.` takes, and it clears
    // the grammar to stop at the registration gate.
    const witness = await client.createItem({
      type: "app.a.b",
      properties: {},
    });
    expect(witness.status).toBe(400);
    expect(witness.error?.error.code).toBe("unknown_type");

    const r = await client.createItem({
      type: "app.a.b.c",
      properties: {},
    });
    expect(r.status).toBe(400);
    expect(r.error?.error.code).toBe("validation_error");
    const errors = r.error?.error.details?.errors as
      { path: string }[] | undefined;
    expect(errors?.[0]?.path).toBe("type");
  });

  it("refuses to register a type under a root the grammar reserves", async () => {
    const fields = { name: { type: "string" as const } };
    for (const root of REFUSED_ROOTS) {
      const r = await client.registerType({ id: `${root}.thing`, fields });
      expect(r.status, root).toBe(400);
      expect(r.error?.error.code, root).toBe("validation_error");
      const errors = r.error?.error.details?.errors as
        { path: string }[] | undefined;
      expect(errors?.[0]?.path, root).toBe("id");
    }

    // The witness: the same body under a root the grammar does not reserve
    // registers, so what was refused is the root.
    const accepted = await client.registerType({
      id: `user.thing-${ctx.runId}`,
      fields,
    });
    expect(accepted.status).toBe(201);
  });

  it("still answers unknown_type for a publisher root that merely looks reserved", async () => {
    // The control for the case above. The refusal is on the root segment
    // and not on a prefix, so a root that begins with a refused one is an
    // ordinary publisher namespace and reaches the registration gate.
    const r = await client.createItem({
      type: "keys-pub.namespace-accept",
      properties: {},
    });
    expect(r.status).toBe(400);
    expect(r.error?.error.code).toBe("unknown_type");
  });

  it("rejects forward-slash type identifiers", async () => {
    const r = await client.createItem({
      type: "acme/deal",
      properties: {},
    });
    expect(r.ok).toBe(false);
    expect(r.status).toBe(400);
    expect(r.error?.error.code).toBe("validation_error");
    const errors = r.error?.error.details?.errors as
      { path: string }[] | undefined;
    expect(errors?.[0]?.path).toBe("type");
  });

  // Asserted with the broadest credential: a narrower caller is refused by the permission check too, so the rule could regress to credential-gated unnoticed.
  it.each(["core", "system", "marfa"] as const)(
    "refuses %s.* registration from the broadest credential the suite holds",
    async (tier) => {
      const r = await client.registerType({
        id: `${tier}.reserved-registration-probe-${ctx.runId}`,
        label: "Reserved namespace attempt",
        version: 1,
        fields: { body: { type: "string", required: true } },
      });

      expect(r.ok).toBe(false);
      expect(r.status).toBe(403);
      expect(r.error?.error.code).toBe("forbidden");
      expect(r.error?.error.details?.namespace).toBe(tier);
    },
  );

  it("refuses common.* registration from the broadest credential and a narrower one, naming the way in, where the same body under user.* registers", async () => {
    const fields = { body: { type: "string" as const, required: true } };
    const narrow = await narrowClient("np-common");
    for (const [who, caller] of [
      ["the broadest credential", client],
      ["a narrower credential", narrow],
    ] as const) {
      for (const id of [
        `common.shared-registration-probe-${ctx.runId}`,
        `common.shared-registration-probe.spike-${ctx.runId}`,
      ]) {
        const r = await caller.registerType({ id, version: 1, fields });
        expect(r.status, `${who}: ${id}`).toBe(403);
        expect(r.error?.error.code).toBe("forbidden");
        expect(r.error?.error.details?.namespace).toBe("common");
        expect(r.error?.error.message).toContain("marfa plugins install");
      }
    }
    // The witness: the same body under `user.*` registers, so what was
    // refused is the root, not the credential or the body.
    const accepted = await client.registerType({
      id: `user.shared-registration-witness-${ctx.runId}`,
      version: 1,
      fields,
    });
    expect(accepted.status).toBe(201);
    trackType(ctx, `user.shared-registration-witness-${ctx.runId}`, client);
    const publisher = await client.registerType({
      id: `common-pub.shared-registration-witness-${ctx.runId}`,
      version: 1,
      fields,
    });
    expect(publisher.status).toBe(201);
    trackType(
      ctx,
      `common-pub.shared-registration-witness-${ctx.runId}`,
      client,
    );
  });

  it("refuses a common.* registration from a key that holds read only on type metadata, naming the permission and not the namespace", async () => {
    const resp = await client.createKey({
      label: "np-common-read",
      source: `${ctx.source}-np-common-read`,
      type_permissions: { "*": "write" },
      metadata_permissions: { "*": "read" },
    });
    expect(resp.ok).toBe(true);
    trackKey(ctx, resp.data.id);
    const readOnly = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: resp.data.key,
    });
    const r = await readOnly.registerType({
      id: `common.shared-registration-readonly-${ctx.runId}`,
      version: 1,
      fields: { body: { type: "string", required: true } },
    });
    expect(r.status).toBe(403);
    expect(r.error?.error.code).toBe("forbidden");
    expect(r.error?.error.details?.metadata_subresource).toBe("types");
    expect(r.error?.error.details?.required).toBe("write");
    expect(r.error?.error.details?.namespace).toBeUndefined();
  });

  it("refuses a reserved-namespace registration from a narrower credential too", async () => {
    const np = await narrowClient("np-core");
    const r = await np.registerType({
      id: `core.reserved-registration-probe-np-${ctx.runId}`,
      label: "Narrow attempt",
      version: 1,
      fields: { body: { type: "string", required: true } },
    });
    expect(r.status).toBe(403);
    expect(r.error?.error.code).toBe("forbidden");
    expect(r.error?.error.details?.namespace).toBe("core");
  });
});
