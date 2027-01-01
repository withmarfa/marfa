import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { afterAll, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { ApiResponse, TestContext } from "../../client/types.js";
import { CliDevice, CliFolder, newStore } from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import {
  cleanup,
  createTestContext,
  trackFolder,
  trackItem,
} from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { requireBinary } from "./harness.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ client, ctx, apiUrl, apiKey } = await createTestContext(
    "device",
    "restored-archived",
  ));
});

afterAll(async () => {
  if (ctx) await cleanup(ctx);
});

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

function answered<T>(answer: ApiResponse<T>): T {
  expect(answer.ok, JSON.stringify(answer.error)).toBe(true);
  return answer.data;
}

async function note(title: string, tag: string): Promise<string> {
  const { item } = answered(
    await client.createItem({
      type: "core.note",
      source: ctx.source,
      tier: "library",
      properties: { title, body: title },
      tags: [tag],
    }),
  );
  trackItem(ctx, item.id);
  return item.id;
}

async function heldStates(copy: CliDevice, ids: string[]) {
  const held = value(await copy.list({ type: "core.note", allStates: true }));
  return Object.fromEntries(
    held
      .filter((item) => ids.includes(item.id))
      .map((item) => [item.id, item.state]),
  );
}

it("holds an archived child as archived once another writer restores its parent, and leaves it out of a copy of active items alone", async () => {
  const tag = `restored-archived-${ctx.runId}`;
  const parent = await note("parent", tag);
  const kept = await note("archived child", tag);
  const plain = await note("active child", tag);
  for (const to_id of [kept, plain]) {
    answered(
      await client.createEdge({
        from_id: parent,
        to_id,
        edge_type: "parent-of",
      }),
    );
  }
  answered(await client.transitionItem(kept, "archived"));

  const whole = new CliDevice({
    binary: requireBinary(),
    store: newStore("restored-archived"),
    url: apiUrl,
    key: apiKey,
  });
  value(await whole.hydrate(["core.note"], "library"));
  const { item } = answered(
    await client.createFolder({
      title: tag,
      query: {
        types: ["core.note"],
        filter: `tags contains "${tag}"`,
        state: ["active"],
      },
    }),
  );
  trackFolder(ctx, item.id);
  const base = tempFolder("marfa-restored-archived-");
  const folder = new CliFolder(join(base, "folder"), {
    binary: requireBinary(),
    url: apiUrl,
    key: apiKey,
    registry: join(base, "folders.json"),
  });
  mkdirSync(folder.dir);
  value(await folder.add(item.id));
  value(await folder.hydrate());
  const active = folder.device();
  const ids = [parent, kept, plain];
  const before = { [parent]: "active", [kept]: "archived", [plain]: "active" };
  const activeAlone = { [parent]: "active", [plain]: "active" };
  expect(await heldStates(whole, ids)).toEqual(before);
  expect(await heldStates(active, ids)).toEqual(activeAlone);

  answered(await client.deleteItem(parent));
  for (const copy of [whole, active]) value(await copy.catchUp());
  expect(await heldStates(whole, ids)).toEqual({
    [parent]: "trashed",
    [kept]: "trashed",
    [plain]: "trashed",
  });

  answered(await client.restoreItem(parent));
  for (const copy of [whole, active]) value(await copy.catchUp());
  expect(await heldStates(whole, ids)).toEqual(before);
  expect(await heldStates(active, ids)).toEqual(activeAlone);
});
