import { expect } from "vitest";
import type { MarfaClient } from "../client/api.js";
import type { FreshServer } from "./fresh-server.js";
import { runJob } from "./moved-clock.js";

let sequence = 0;

export async function register(
  client: MarfaClient,
  version_policy?: object,
): Promise<string> {
  sequence += 1;
  const id = `user.thinning-${String(Date.now())}-${String(sequence)}`;
  const registered = await client.registerType({
    id,
    fields: { title: { type: "string" } },
    ...(version_policy !== undefined && { version_policy }),
  } as Parameters<MarfaClient["registerType"]>[0]);
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
  return id;
}

export async function item(client: MarfaClient, type: string): Promise<string> {
  const created = await client.createItem({
    type,
    properties: { title: "v1" },
  });
  expect(created.status, JSON.stringify(created.error)).toBe(201);
  return created.data.item.id;
}

export async function update(
  client: MarfaClient,
  id: string,
  count: number,
): Promise<void> {
  for (let n = 0; n < count; n += 1) {
    const current = await client.getItem(id);
    const updated = await client.updateItem(id, {
      properties: { title: `v${String(current.data.item.version + 1)}` },
      version: current.data.item.version,
    });
    expect(updated.status, JSON.stringify(updated.error)).toBe(200);
  }
}

export async function history(
  client: MarfaClient,
  id: string,
): Promise<number[]> {
  const versions = await client.getVersions(id);
  expect(versions.status, JSON.stringify(versions.error)).toBe(200);
  return versions.data.data.map((v) => v.version);
}

export async function thin(
  server: FreshServer,
  signal: AbortSignal,
): Promise<void> {
  const run = await runJob(server, "version-thinning", signal);
  expect(run.outcome, String(run.error)).toBe("succeeded");
}
