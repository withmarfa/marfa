import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TypeSchema } from "../../client/types.js";
import { editLineFile } from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";

let source: FreshServer;
let archive: Uint8Array;
const shape = {
  label: "Restored",
  description: "A restored type.",
  fields: { title: { type: "string" as const, required: true } },
};
const parent = "user.inherited_parent";
const child = "user.inherited_child";
const allTypes = [parent, child];
const ids: string[] = [];

beforeAll(async () => {
  source = await bootFreshServer("restore-order-source");
  const client = new MarfaClient({
    baseUrl: source.apiUrl,
    apiKey: source.workingKey,
  });
  for (const schema of [
    { id: parent, ...shape },
    {
      id: child,
      parent,
      fields: {},
      display_hints: { title_field: "title", body_field: "title" },
      link_field: "title",
      merge_policy: { fields: { title: "last_writer_wins" as const } },
    },
  ]) {
    const registered = await client.registerType(schema);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
  }
  for (const type of allTypes) {
    const created = await client.createItem({
      type,
      properties: { title: type },
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    ids.push(created.data.item.id);
  }
  const exported = await fetch(`${source.apiUrl}/export?format=archive`, {
    headers: { Authorization: `Bearer ${source.workingKey}` },
  });
  expect(exported.status).toBe(200);
  archive = new Uint8Array(await exported.arrayBuffer());
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await source?.stop();
});

describe("type archives", () => {
  it.each(["missing parent", "parent cycle"])(
    "refuses an archive with a %s without leaving registrations behind",
    async (fault) => {
      const destination = await bootFreshServer("restore-order-refusal");
      try {
        const owner = new MarfaClient({
          baseUrl: destination.apiUrl,
          controlSocket: destination.controlSocket,
        });
        const worker = new MarfaClient({
          baseUrl: destination.apiUrl,
          apiKey: destination.workingKey,
        });
        const broken = editLineFile(archive, "instance", (text) => {
          const lines = text
            .trim()
            .split("\n")
            .map((line) => {
              const row = JSON.parse(line) as {
                type?: { id: string; parent?: string };
              };
              if (row.type === undefined) return line;
              if (fault === "missing parent" && row.type.id === child)
                row.type.parent = "user.absent_parent";
              if (fault === "parent cycle" && row.type.id === parent)
                row.type.parent = child;
              return JSON.stringify(row);
            });
          return lines.join("\n") + "\n";
        });
        const refused = await owner.restoreArchive(broken);
        expect(refused.status, JSON.stringify(refused.error)).toBe(400);
        expect(refused.error?.error.code).toBe("validation_error");
        for (const type of allTypes)
          expect((await worker.getType(type)).status).toBe(404);
        for (const id of ids)
          expect((await worker.getItem(id)).status).toBe(404);
        const restored = await owner.restoreArchive(archive);
        expect(restored.status, JSON.stringify(restored.error)).toBe(200);
        expect(restored.data).toMatchObject({
          types_registered: 2,
          imported: 2,
        });
      } finally {
        await destination.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it.each([
    ["display hint", { display_hints: { title_field: "absent" } }],
    ["link field", { link_field: "absent" }],
    [
      "merge policy",
      { merge_policy: { fields: { absent: "last_writer_wins" } } },
    ],
    [
      "field's inherited shape",
      { fields: { title: { type: "integer", required: true } } },
    ],
    [
      "second thumbnail",
      { fields: { a: { type: "thumbnail" }, b: { type: "thumbnail" } } },
    ],
  ])(
    "restores an archive whose type a registration would refuse for its %s",
    async (_, change) => {
      const destination = await bootFreshServer("restore-order-earlier");
      try {
        const owner = new MarfaClient({
          baseUrl: destination.apiUrl,
          controlSocket: destination.controlSocket,
        });
        const worker = new MarfaClient({
          baseUrl: destination.apiUrl,
          apiKey: destination.workingKey,
        });
        const refusing = await worker.registerType({ id: parent, ...shape });
        expect(refusing.status, JSON.stringify(refusing.error)).toBe(201);
        const refused = await worker.registerType({
          id: child,
          parent,
          fields: {},
          ...change,
        } as TypeSchema);
        expect(refused.status, JSON.stringify(refused.data)).toBe(400);

        const earlier = editLineFile(archive, "instance", (text) =>
          text
            .trim()
            .split("\n")
            .map((line) => {
              const row = JSON.parse(line) as { type?: { id: string } };
              if (row.type?.id === child) Object.assign(row.type, change);
              return `${JSON.stringify(row)}\n`;
            })
            .join(""),
        );
        const restored = await owner.restoreArchive(earlier);
        expect(restored.status, JSON.stringify(restored.error)).toBe(200);
        expect(restored.data).toMatchObject({
          types_registered: 1,
          types_skipped: 1,
          imported: 2,
        });
        const listed = await worker.listTypes();
        expect(
          listed.data.data.find((type) => type.id === child),
        ).toMatchObject(change);
        expect((await worker.getType(child)).status).toBe(200);
        expect((await worker.getItem(ids[1]!)).data.item.properties).toEqual({
          title: child,
        });
      } finally {
        await destination.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it.each([false, true])(
    "merges registrations into a non-empty store (conflict: %s)",
    async (conflict) => {
      const destination = await bootFreshServer("restore-order-merge");
      try {
        const worker = new MarfaClient({
          baseUrl: destination.apiUrl,
          apiKey: destination.workingKey,
        });
        const owner = new MarfaClient({
          baseUrl: destination.apiUrl,
          controlSocket: destination.controlSocket,
        });
        const existing = {
          id: parent,
          ...shape,
          ...(conflict
            ? {
                fields: { title: { type: "integer" as const, required: true } },
              }
            : {}),
        };
        expect((await worker.registerType(existing)).status).toBe(201);
        const restored = await owner.restoreArchive(archive);
        expect(restored.status, JSON.stringify(restored.error)).toBe(
          conflict ? 409 : 200,
        );
        if (conflict) {
          expect(restored.error?.error).toMatchObject({
            code: "conflict",
            details: { conflicting_ids: [parent] },
          });
          expect((await worker.getType(child)).status).toBe(404);
        } else {
          expect(restored.data).toMatchObject({
            types_registered: 1,
            types_skipped: 1,
            imported: 2,
          });
        }
        expect((await worker.getType(parent)).data).toMatchObject({
          fields: existing.fields,
        });
      } finally {
        await destination.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it.each([false, true])(
    "round-trips accepted registrations into an empty store (reversed: %s)",
    async (reversed) => {
      const destination = await bootFreshServer("restore-order-destination");
      try {
        const owner = new MarfaClient({
          baseUrl: destination.apiUrl,
          controlSocket: destination.controlSocket,
        });
        const worker = new MarfaClient({
          baseUrl: destination.apiUrl,
          apiKey: destination.workingKey,
        });
        const bytes = reversed
          ? editLineFile(
              archive,
              "instance",
              (text) => text.trim().split("\n").reverse().join("\n") + "\n",
            )
          : archive;
        const restored = await owner.restoreArchive(bytes);
        expect(restored.status, JSON.stringify(restored.error)).toBe(200);
        expect(restored.data).toMatchObject({
          types_registered: 2,
          imported: 2,
        });
        const inherited = await worker.getType(child);
        expect(inherited.status).toBe(200);
        expect(inherited.data).toMatchObject({
          parent,
          display_hints: { title_field: "title", body_field: "title" },
          link_field: "title",
          merge_policy: { fields: { title: "last_writer_wins" } },
        });
        for (const [index, type] of allTypes.entries()) {
          const read = await worker.getItem(ids[index]!);
          expect(read.status).toBe(200);
          expect(read.data.item).toMatchObject({
            type,
            properties: { title: type },
          });
          const created = await worker.createItem({
            type,
            properties: { title: "After restore" },
          });
          expect(created.status, JSON.stringify(created.error)).toBe(201);
        }
        const again = await owner.restoreArchive(bytes);
        expect(again.status, JSON.stringify(again.error)).toBe(200);
        expect(again.data).toMatchObject({
          types_registered: 0,
          types_skipped: 2,
          duplicates: 2,
        });
      } finally {
        await destination.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});
