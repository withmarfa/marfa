import { afterEach, beforeEach, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { MarfaItem } from "../../client/types.js";
import { archiveLines } from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { DISK_ONLY } from "../../utils/own-blob-server.js";

let source: FreshServer;
let target: FreshServer;
beforeEach(async () => {
  source = await bootFreshServer("export-write-order", DISK_ONLY);
  target = await bootFreshServer("export-write-order-target", DISK_ONLY);
}, 2 * FRESH_SERVER_TIMEOUT_MS);
afterEach(async () => {
  await Promise.all([source?.stop(), target?.stop()]);
}, FRESH_SERVER_TIMEOUT_MS);

it("restores an archive as its selection stood when read, whatever lands while it is read", async ({
  signal,
}) => {
  const client = new MarfaClient({
    baseUrl: source.apiUrl,
    apiKey: source.workingKey,
  });
  const made = await client.bulkItems(
    Array.from({ length: 60 }, (_, at) => ({
      type: "core.note",
      properties: { body: `note ${String(at)}` },
    })),
  );
  expect(made.status).toBe(200);
  const listed = await client.listItems({ limit: 100 });
  expect(listed.status).toBe(200);
  const newest = listed.data.data[0]!;
  const oldest = listed.data.data.at(-1)!;
  const retained = listed.data.data[1]!;
  const witness = await client.createEdge({
    from_id: newest.id,
    to_id: retained.id,
    edge_type: "references",
  });
  expect(witness.status).toBe(201);
  await source.setFault("hold:export-page=1");
  const pending = client.exportArchive();
  try {
    await source.waitForHold("hold:export-page", signal);
    expect(
      (
        await client.updateItem(newest.id, {
          version: newest.version,
          properties: { body: "after page" },
        })
      ).status,
    ).toBe(200);
    expect((await client.deleteItem(oldest.id)).status).toBe(200);
    const added = await client.createItem({
      type: "core.note",
      properties: { body: "after cursor" },
    });
    expect(added.status).toBe(201);
    expect(
      (
        await client.createEdge({
          from_id: added.data.item.id,
          to_id: newest.id,
          edge_type: "references",
        })
      ).status,
    ).toBe(201);
    await source.clearFault();
    const exported = await pending;
    expect(exported.status).toBe(200);
    const items = archiveLines<{ item: MarfaItem }>(exported.data, "items").map(
      (line) => line.item,
    );
    expect(items).toHaveLength(60);
    expect(items.find((item) => item.id === newest.id)?.properties).toEqual(
      newest.properties,
    );
    expect(items.map((item) => item.id)).toContain(oldest.id);
    expect(items.map((item) => item.id)).not.toContain(added.data.item.id);
    expect(archiveLines(exported.data, "edges")).toHaveLength(1);
    const owner = new MarfaClient({
      baseUrl: target.apiUrl,
      controlSocket: target.controlSocket,
    });
    const restored = await owner.restoreArchive(exported.data);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data).toMatchObject({
      imported: 60,
      edges_imported: 1,
      edges_skipped: 0,
    });
    const reader = new MarfaClient({
      baseUrl: target.apiUrl,
      apiKey: target.workingKey,
    });
    expect((await reader.getItem(newest.id)).data.item.properties).toEqual(
      newest.properties,
    );
    expect((await reader.getEdge(witness.data.edge.id)).data.edge.to_id).toBe(
      retained.id,
    );
  } finally {
    await source.clearFault();
    await pending;
  }
});

it("restores a custom type retyped away and deleted between archive pages", async ({
  signal,
}) => {
  const client = new MarfaClient({
    baseUrl: source.apiUrl,
    apiKey: source.workingKey,
  });
  expect(
    (
      await client.registerType({
        id: "snapshot.custom",
        version: 1,
        fields: {},
      })
    ).status,
  ).toBe(201);
  expect(
    (
      await client.bulkItems(
        Array.from({ length: 59 }, (_, at) => ({
          type: "core.note",
          properties: { body: `note ${String(at)}` },
        })),
      )
    ).status,
  ).toBe(200);
  const made = await client.createItem({
    type: "snapshot.custom",
    properties: {},
  });
  expect(made.status).toBe(201);
  const before = await client.exportArchive();
  expect(before.status).toBe(200);
  await source.setFault("hold:export-page=1");
  const pending = client.exportArchive();
  try {
    await source.waitForHold("hold:export-page", signal);
    expect(
      (
        await client.updateItem(made.data.item.id, {
          version: made.data.item.version,
          retype: true,
          type: "core.note",
          properties: { body: "now a note" },
        })
      ).status,
    ).toBe(200);
    expect((await client.deleteType("snapshot.custom")).status).toBe(200);
    await source.clearFault();
    const during = await pending;
    expect(during.status).toBe(200);
    const after = await client.exportArchive();
    expect(after.status).toBe(200);
    for (const [label, archive] of [
      ["before", before],
      ["after", after],
      ["during", during],
    ] as const) {
      const destination =
        label === "during"
          ? target
          : await bootFreshServer(`export-type-${label}`, DISK_ONLY);
      try {
        const owner = new MarfaClient({
          baseUrl: destination.apiUrl,
          controlSocket: destination.controlSocket,
        });
        const restored = await owner.restoreArchive(archive.data);
        expect(
          restored.status,
          `${label}: ${JSON.stringify(restored.error)}`,
        ).toBe(200);
        expect(restored.data).toMatchObject({ imported: 60, edges_skipped: 0 });
        const reader = new MarfaClient({
          baseUrl: destination.apiUrl,
          apiKey: destination.workingKey,
        });
        expect((await reader.getItem(made.data.item.id)).data.item.type).toBe(
          label === "after" ? "core.note" : "snapshot.custom",
        );
      } finally {
        if (destination !== target) await destination.stop();
      }
    }
  } finally {
    await source.clearFault();
    await pending;
  }
});
