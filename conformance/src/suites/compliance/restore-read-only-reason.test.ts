import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import { archiveLines, itemsArchive } from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { connectorOn } from "../../utils/registered-connector.js";

const REASON = "The list is shared with you to view only.";

let origin: FreshServer;
let destination: FreshServer;
let restoring: MarfaClient;
let reader: MarfaClient;

beforeAll(async () => {
  [origin, destination] = await Promise.all([
    bootFreshServer("read-only-reason-origin"),
    bootFreshServer("read-only-reason-destination"),
  ]);
  restoring = new MarfaClient({
    baseUrl: destination.apiUrl,
    controlSocket: destination.controlSocket,
  });
  reader = new MarfaClient({
    baseUrl: destination.apiUrl,
    apiKey: destination.workingKey,
  });
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await Promise.all([origin?.stop(), destination?.stop()]);
}, FRESH_SERVER_TIMEOUT_MS);

describe("read_only_reason in an archive", () => {
  it("refuses an item line whose read_only_reason is empty text, naming the line and the field, and writes nothing", async () => {
    const id = uuidv7();
    const line = (read_only_reason: string) =>
      itemsArchive([
        {
          id,
          type: "core.note",
          source: "read-only-reason",
          properties: { body: "marked" },
          read_only_reason,
        },
      ]);
    const refused = await restoring.restoreArchive(line(" "));
    expect(refused.status, JSON.stringify(refused.error)).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect(refused.error?.error.details).toMatchObject({
      line: 1,
      field: "read_only_reason",
    });
    expect((await reader.getItem(id)).status).toBe(404);

    // The witness: the same line holding a reason restores.
    const restored = await restoring.restoreArchive(line(REASON));
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data.imported).toBe(1);
    expect((await reader.getItem(id)).data.item.read_only_reason).toBe(REASON);
  });

  it("restores an item's read_only_reason from its own export", async () => {
    const connector = await connectorOn(origin, "read-only-reason", {
      register: false,
      keyChanges: { type_permissions: { "core.note": "write" } },
    });
    const created = await connector.client.createItem({
      type: "core.note",
      properties: { body: "marked before the export" },
      read_only_reason: REASON,
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    const id = created.data.item.id;

    const owner = new MarfaClient({
      baseUrl: origin.apiUrl,
      apiKey: origin.workingKey,
    });
    const exported = await owner.exportArchive({ state: "any" });
    expect(exported.status, JSON.stringify(exported.error)).toBe(200);
    const line = archiveLines<{ item: { id: string } }>(
      exported.data,
      "items",
    ).find((held) => held.item.id === id);
    expect(line?.item).toMatchObject({ read_only_reason: REASON });

    const restored = await restoring.restoreArchive(exported.data);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    const read = await reader.getItem(id);
    expect(read.status).toBe(200);
    expect(read.data.item.read_only_reason).toBe(REASON);
  });
});
