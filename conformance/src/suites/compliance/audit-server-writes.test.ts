import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { QUIET_SCHEDULE, runJob } from "../../utils/moved-clock.js";

// Boots a server of its own: the orphan sweep's grace is zero, and no other file writes blobs under it.
let server: FreshServer | undefined;

beforeAll(async () => {
  server = await bootFreshServer("audit-server-writes", {
    ...QUIET_SCHEDULE,
    MARFA_BLOB_CLEANUP_GRACE_SECONDS: "0",
  });
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

async function run(name: string, signal: AbortSignal): Promise<void> {
  const ran = await runJob(server!, name, signal);
  expect(ran.outcome, ran.error ?? "").toBe("succeeded");
}

describe("the audit log's record of the server's own writes", () => {
  it("records the server's own writes with no key", async ({ signal }) => {
    const writer = new MarfaClient({
      baseUrl: server!.apiUrl,
      apiKey: server!.workingKey,
    });
    const key = await writer.getCurrentKey();
    expect(key.ok, JSON.stringify(key.error)).toBe(true);
    const upload = await writer.uploadBlob(
      new TextEncoder().encode("an upload nothing names, purged by the sweep"),
      "text/plain",
    );
    expect(upload.ok, JSON.stringify(upload.error)).toBe(true);
    const hash = upload.data.hash;

    // The first run reports the blob as an orphan and the second purges it.
    await run("blob-orphans", signal);
    await run("blob-orphans", signal);

    const entriesFor = async (action: string) => {
      const listed = await writer.listAudit({ action, resource_id: hash });
      expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
      return listed.data.data;
    };
    // The witness: a write a credential makes names that credential, so the
    // absence of one on the purge is the purge's.
    const uploaded = await entriesFor("blob.upload");
    expect(uploaded).toHaveLength(1);
    expect(uploaded[0]!.key_id).toBe(key.data.id);

    const purged = await entriesFor("blob.purge");
    expect(purged).toHaveLength(1);
    expect(purged[0]).toMatchObject({
      key_id: null,
      actor: { kind: "server", id: "server", name: "Marfa" },
      resource_type: "blob",
      resource_id: hash,
    });
  });
});
