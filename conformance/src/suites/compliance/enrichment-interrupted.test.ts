// The server is held at `hold:blob-read` after the sweep recorded its attempt, and killed; a second item with the same bytes is the witness.
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { QUIET_SCHEDULE } from "../../utils/moved-clock.js";
import {
  DOCX_MIME,
  docx,
  longParagraph,
} from "../../utils/office-documents.js";

let server: FreshServer;
let client: MarfaClient;
let operator: MarfaClient;

function clients(): void {
  client = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
  operator = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.managementKey,
  });
}

beforeAll(async () => {
  server = await bootFreshServer("interrupted-extraction", {
    ...QUIET_SCHEDULE,
    MARFA_ENRICHMENT_ENABLED: "true",
    MARFA_ENRICHMENT_OCR_ENABLED: "false",
    MARFA_ENRICHMENT_MAX_ATTEMPTS: "1",
  });
  clients();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

async function documentItem(hash: string, title: string): Promise<string> {
  const created = await client.createItem({
    type: "core.file",
    properties: { blob_ref: hash, mime_type: DOCX_MIME, title },
  });
  expect(created.status, JSON.stringify(created.error)).toBe(201);
  return created.data.item.id;
}

async function text(id: string): Promise<unknown> {
  const read = await client.getItem(id);
  expect(read.status).toBe(200);
  return read.data.item.properties.extracted_text;
}

describe("an item the server was stopped while reading", () => {
  it("is not offered to the next sweep once its attempts are used, beside an item that reads", async ({
    signal,
  }) => {
    const upload = await client.uploadBlob(
      docx(longParagraph(64 * 1024)),
      DOCX_MIME,
    );
    expect(upload.status).toBe(201);
    const interrupted = await documentItem(upload.data.hash, "interrupted");

    await server.setFault("hold:blob-read");
    const sweeping = operator
      .runHousekeeping("enrichment-sweep")
      .catch(() => undefined);
    await server.waitForHold("hold:blob-read", signal);
    await server.restart({ signal: "SIGKILL" });
    await sweeping;
    clients();

    const witness = await documentItem(upload.data.hash, "not interrupted");
    const run = await operator.runHousekeeping("enrichment-sweep");
    expect(run.status).toBe(200);
    expect(run.data.result).toEqual({ extracted: 1, skipped: 0, failed: 0 });

    expect(String(await text(witness))).toMatch(/^aaaa/);
    expect(await text(interrupted)).toBeUndefined();
  }, 120_000);
});
