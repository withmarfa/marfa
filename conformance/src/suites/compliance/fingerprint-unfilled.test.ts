import { join } from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { MarfaItem } from "../../client/types.js";
import {
  FRESH_SERVER_TIMEOUT_MS,
  keepStatusLog,
} from "../../utils/fresh-server.js";
import { itemFingerprint } from "../../utils/fingerprint.js";
import {
  callTool,
  connectMcp,
  toolResult,
  type McpConnection,
} from "../../utils/mcp.js";
import { stopServerAtCleanup } from "../../utils/refused-boot.js";
import {
  ITEM_IDS,
  KEY_SALT,
  loadDump,
  WORKING_KEY,
} from "../../utils/release-dump.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { QUIET_TUNING } from "../../utils/tuning.js";
import { pollUntil } from "../../utils/wait.js";
import {
  bootUnclaimedServer,
  stopServer,
} from "../../../scripts/marfa-server.js";

// No operation makes a version the fill has not reached, so the v0.0.90 dump is loaded, and a pause between the fill's pages keeps its items unfilled for the first requests.

const [DELETED, PURGED, WITNESS] = ITEM_IDS;
const SLOW = [
  ...QUIET_TUNING,
  "fingerprint_fill_batch=5",
  "fingerprint_fill_pause_ms=20000",
];

const states: string[] = [];
const connections: McpConnection[] = [];

afterAll(async () => {
  for (const connection of connections.splice(0)) await connection.close();
  for (const state of states.splice(0)) {
    keepStatusLog(state);
    await stopServer({ state });
  }
}, FRESH_SERVER_TIMEOUT_MS);

async function booted(): Promise<{ client: MarfaClient; url: string }> {
  const state = tempFolder("marfa-fingerprint-unfilled-");
  loadDump(join(state, "marfa.db"));
  states.push(state);
  const { url } = await bootUnclaimedServer({
    state,
    env: { MARFA_KEY_SALT: KEY_SALT, MARFA_TEST_TUNING: SLOW.join(",") },
  });
  stopServerAtCleanup(state);
  return {
    client: new MarfaClient({ baseUrl: url, apiKey: WORKING_KEY }),
    url,
  };
}

async function item(client: MarfaClient, id: string): Promise<MarfaItem> {
  let found = await client.rawRequest<{ item: MarfaItem }>(`/items/${id}`);
  if (found.status === 404) {
    found = await client.rawRequest<{ item: MarfaItem }>(
      `/items/${id}?state=trashed`,
    );
  }
  expect(found.status, JSON.stringify(found.error)).toBe(200);
  return found.data.item;
}

async function digest(client: MarfaClient, id: string): Promise<string> {
  const shown = await client.rawRequest<{ digest: string }>(
    "/items/trash-preview",
    { method: "POST", body: { ids: [id] } },
  );
  expect(shown.status, JSON.stringify(shown.error)).toBe(200);
  return shown.data.digest;
}

describe("a version the fill has not reached", () => {
  it(
    "judges a write naming a fingerprint for a version not yet filled as one naming another, binds a preview's digest and each confirmation to the fingerprint its content gives, and judges the same write as one naming that version once filled",
    async ({ signal }) => {
      const { client, url } = await booted();
      const witness = await item(client, WITNESS);
      expect(witness.fingerprint).toBeNull();
      const computed = itemFingerprint(witness);
      const patch = () =>
        client.rawRequest<Record<string, any>>(`/items/${WITNESS}`, {
          method: "PATCH",
          body: {
            version: witness.version,
            fingerprint: computed,
            properties: { body: "after the fill" },
          },
        });
      const unproven = await patch();
      expect(unproven.status).toBe(409);
      expect(unproven.error?.error.code).toBe("ancestor_unavailable");
      const query = new URLSearchParams({
        version: String(witness.version),
        fingerprint: computed,
      });
      const moved = await client.rawRequest<unknown>(
        `/items/${WITNESS}/transition?${query.toString()}`,
        { method: "POST", body: { state: "archived" } },
      );
      expect(moved.status).toBe(409);
      expect(moved.error?.error.code).toBe("version_conflict");

      const binned = await client.deleteItem(PURGED);
      expect(binned.status, JSON.stringify(binned.error)).toBe(200);
      const before = await digest(client, DELETED);
      const mcp = await connectMcp(url, WORKING_KEY);
      connections.push(mcp);
      const admin = await connectMcp(
        url,
        WORKING_KEY,
        "2026-07-28",
        "/mcp/admin",
      );
      connections.push(admin);
      const deleting = toolResult(
        await callTool(mcp, "marfa_delete", { ids: [DELETED] }),
      );
      const purging = toolResult(
        await callTool(admin, "marfa_purge", { ids: [PURGED] }),
      );
      // The witness: every preview above was made while the items were still unfilled.
      for (const id of ITEM_IDS) {
        expect((await item(client, id)).fingerprint, id).toBeNull();
      }

      for (const id of ITEM_IDS) {
        const filled = await pollUntil(
          `the fill to reach ${id}`,
          async () => (await item(client, id)).fingerprint ?? undefined,
          signal,
        );
        expect(filled).toBe(itemFingerprint(await item(client, id)));
      }
      expect(await digest(client, DELETED)).toBe(before);
      const trashed = toolResult(
        await callTool(mcp, "marfa_delete", {
          ids: [DELETED],
          confirm: deleting.confirm,
        }),
      );
      expect(trashed.total).toBe(1);
      const purged = toolResult(
        await callTool(admin, "marfa_purge", {
          ids: [PURGED],
          confirm: purging.confirm,
        }),
      );
      expect(purged.purged).toBe(1);
      const written = await patch();
      expect(written.status, JSON.stringify(written.error)).toBe(200);
    },
    4 * FRESH_SERVER_TIMEOUT_MS,
  );
});
