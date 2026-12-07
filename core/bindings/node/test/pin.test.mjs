// @ts-check
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { MarfaCore, SliceTier } from "../index.js";
import {
  CONTRACT,
  INSTANCE,
  marker,
  readProof,
  streamHead,
} from "./copy-fixture.mjs";

const AT = "2026-01-01T00:00:00Z";

/** @param {string} id @param {string} type */
function item(id, type) {
  return {
    id,
    type,
    properties: { title: id },
    state: "active",
    tier: "library",
    version: 1,
    schema_version: 1,
    source: "test",
    occurred_at: AT,
    created_at: AT,
    updated_at: AT,
    last_activity_at: AT,
  };
}

/** @param {string} id @param {string} source @param {string} target */
function parentOf(id, source, target) {
  return {
    id,
    from_id: source,
    to_id: target,
    edge_type: "parent-of",
    properties: {},
    version: 1,
    created_at: AT,
    updated_at: AT,
  };
}

async function scripted() {
  const server = createServer((req, res) => {
    const path = (req.url ?? "").split("?")[0];
    const json = (/** @type {unknown} */ body, status = 200) => {
      res.writeHead(status, {
        "content-type": "application/json",
        "x-marfa-contract": CONTRACT,
        ...readProof(req),
      });
      res.end(JSON.stringify(body));
    };
    if (path === "/") {
      json({ instance_id: INSTANCE });
    } else if (path === "/types") {
      json({
        data: [
          { id: "core.note", display_hints: { title_field: "title" } },
          { id: "core.bookmark", display_hints: { title_field: "title" } },
        ],
        next_cursor: null,
      });
    } else if (path === "/edge-types") {
      json({
        data: [
          {
            id: "parent-of",
            label: "Children",
            reverse_label: "Parent",
            cardinality: "one-to-many",
            from_type_constraints: ["*"],
            to_type_constraints: ["*"],
            cascade_on_delete: "orphan",
            property_schema: {},
            written_from: "to",
            shipped: true,
          },
        ],
        next_cursor: null,
      });
    } else if (path === "/keys/current") {
      json({ type_permissions: { "*": "write" } });
    } else if (path === "/items") {
      json({
        data: [
          {
            listed: true,
            item: item("note", "core.note"),
            metadata: { tags: [] },
          },
        ],
        next_cursor: null,
      });
    } else if (path === "/items/settings") {
      json({
        listed: true,
        item: item("settings", "core.bookmark"),
        metadata: { tags: [] },
      });
    } else if (path === "/edges") {
      json({
        data: [parentOf("beneath", "outer", "inner")],
        next_cursor: null,
      });
    } else if (path === "/events") {
      const cursor = streamHead(req, res);
      if (cursor !== null) res.write(marker("stream_live", cursor));
      res.end();
    } else {
      json({ error: { code: "not_found", message: "no such item" } }, 404);
    }
  });
  await new Promise((resolve) =>
    server.listen(0, "127.0.0.1", () => resolve(undefined)),
  );
  const address = server.address();
  if (address === null || typeof address === "string")
    throw new Error("no port");
  return {
    url: `http://127.0.0.1:${address.port}`,
    close: () => {
      server.closeAllConnections();
      server.close();
    },
  };
}

/** @param {import("node:test").TestContext} t */
async function opened(t) {
  const server = await scripted();
  t.after(server.close);
  const dir = mkdtempSync(join(tmpdir(), "marfa-node-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return MarfaCore.open(join(dir, "core.sqlite"), server.url, "k");
}

test("holds an edge type whole and reports it", async (t) => {
  const core = await opened(t);
  const report = await core.hydrateWith(["core.note"], SliceTier.Library, [
    "parent-of",
  ]);
  assert.deepEqual(report.edgeTypes, ["parent-of"]);
  assert.deepEqual(core.status().sliceEdgeTypes, ["parent-of"]);
  assert.deepEqual(
    core.edgesFrom("outer").map((edge) => edge.id),
    ["beneath"],
  );

  await core.hydrate(["core.note"], SliceTier.Library);
  assert.deepEqual(core.status().sliceEdgeTypes, []);
  assert.deepEqual(core.edgesFrom("outer"), []);
});

test("refuses a fill asked to happen only in place for a copy that is not stale", async (t) => {
  const core = await opened(t);
  await core.hydrateWith(["core.note"], SliceTier.Library, ["parent-of"]);
  await assert.rejects(
    core.hydrateWith(
      ["core.note"],
      SliceTier.Library,
      ["parent-of"],
      undefined,
      true,
    ),
    (error) => {
      assert.equal(
        /** @type {{ code?: string }} */ (error).code,
        "copy_expired",
      );
      assert.match(String(error), /not_stale/);
      return true;
    },
  );
  assert.deepEqual(
    core.edgesFrom("outer").map((edge) => edge.id),
    ["beneath"],
  );
  // The witness: asked for any fill, the same hydration goes ahead.
  const report = await core.hydrateWith(
    ["core.note"],
    SliceTier.Library,
    ["parent-of"],
    undefined,
    false,
  );
  assert.deepEqual(report.edgeTypes, ["parent-of"]);
});

test("reads every edge of one type the copy holds in one call", async (t) => {
  const core = await opened(t);
  await core.hydrateWith(["core.note"], SliceTier.Library, ["parent-of"]);
  core.createEdge({
    fromId: "note",
    toId: "outer",
    edgeType: "parent-of",
    properties: {},
  });
  assert.deepEqual(
    core
      .edgesOfType("parent-of")
      .map((edge) => [edge.id === "beneath", edge.fromId]),
    [
      [true, "outer"],
      [false, "note"],
    ],
  );
  assert.deepEqual(core.edgesOfType("references"), []);
});

test("pins and unpins a row outside the slice, saying whether it was pinned", async (t) => {
  const core = await opened(t);
  await core.hydrate(["core.note"], SliceTier.Library);
  assert.equal(core.get("settings"), null);

  assert.deepEqual(await core.pin("settings"), {
    pinned: true,
    wasPinned: false,
  });
  assert.equal(core.get("settings")?.type, "core.bookmark");
  assert.deepEqual(core.status().pinned, ["settings"]);
  assert.deepEqual(await core.pin("settings"), {
    pinned: true,
    wasPinned: true,
  });

  assert.deepEqual(core.unpin("settings"), { pinned: false, wasPinned: true });
  assert.equal(core.get("settings"), null);
  assert.deepEqual(core.status().pinned, []);
  assert.deepEqual(core.unpin("settings"), { pinned: false, wasPinned: false });
});

test("refuses a pin of a row neither the server nor the copy holds", async (t) => {
  const core = await opened(t);
  await core.hydrate(["core.note"], SliceTier.Library);
  await assert.rejects(core.pin("absent"), /no item absent/);
  // A refusal off the JavaScript thread carries its code and fields as a
  // thrown one does.
  await assert.rejects(core.pin("absent"), (/** @type {any} */ error) => {
    assert.ok(error instanceof Error);
    assert.equal(error.code, "not_found");
    assert.equal(error.server.status, 404);
    assert.equal(typeof error.server.code, "string");
    assert.match(error.message, /^not_found: /);
    return true;
  });
  assert.deepEqual(core.status().pinned, []);
});
