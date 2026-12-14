import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { Transfer, TransferStatus } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { controlRequest } from "../../utils/control-request.js";
import { pollUntil } from "../../utils/wait.js";
import {
  bookType,
  clientOf,
  itemsOf,
  settled,
  sourceOf,
  start as startOn,
} from "../../utils/transfers.js";

let server: FreshServer;
let client: MarfaClient;
let book: string;
let counter = 0;

const name = (label: string): string => `${label}-${String((counter += 1))}`;
const items = (as: string) => ({ type: book, name: as, match_key: "ID" });
const BOOKS = "ID,Title\n1,Dune\n2,Emma\n";

// A server of its own with the limiter on and a cap of three, which an import's four requests cannot all fit in one window.
beforeAll(async () => {
  server = await bootFreshServer("transfers-pressure", {
    MARFA_RATE_LIMIT_ENABLED: "true",
    MARFA_RATE_LIMIT_REQUESTS: "3",
    MARFA_RATE_LIMIT_WINDOW_SECONDS: "5",
  });
  client = clientOf(server);
  book = await pollUntil(
    "a type the limiter admits",
    async () => {
      try {
        return await bookType(client, "xfer-pressure");
      } catch {
        return undefined;
      }
    },
    AbortSignal.timeout(FRESH_SERVER_TIMEOUT_MS),
    1000,
  );
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

describe("a transfer under pressure", () => {
  it("waits out a 429 with Retry-After and saves what it was sent", async ({
    signal,
  }) => {
    const as = name("limited");
    const made = await pollUntil(
      "a start the limiter admits",
      async () => {
        const answer = await client.createTransfer({
          ...items(as),
          content: BOOKS,
          format: "csv",
          confirm: true,
        });
        if (answer.status === 429) return undefined;
        expect(answer.status, JSON.stringify(answer.error)).toBe(202);
        return answer.data;
      },
      signal,
      500,
    );
    const ended = await client.pollTransferUntil(
      made.id,
      ["completed", "failed"],
      signal,
    );
    expect(ended.phase).toBe("completed");
    expect(ended.report).toMatchObject({ created: 2, complete: true });
    const took =
      Date.parse(ended.finished_at ?? "") - Date.parse(ended.created_at);
    expect(took, "the import finished inside one window").toBeGreaterThan(900);
    const saved = await pollUntil(
      "a listing the limiter admits",
      async () => {
        const found = await client.listItems({
          type: book,
          source: sourceOf(book, as),
          limit: 200,
        });
        if (found.status === 429) return undefined;
        expect(found.status).toBe(200);
        return found.data.data;
      },
      signal,
      500,
    );
    expect(saved).toHaveLength(2);
  });

  it("waits out a 429 with Retry-After on a page of an export and writes every record", async ({
    signal,
  }) => {
    const made = await pollUntil(
      "an export start the limiter admits",
      async () => {
        const answer = await client.createExport({
          type: book,
          format: "csv",
        });
        if (answer.status === 429) return undefined;
        expect(answer.status, JSON.stringify(answer.error)).toBe(202);
        return answer.data;
      },
      signal,
      500,
    );
    const ended = await pollUntil(
      "the export to end",
      async () => {
        const seen = await client.getExport(made.id);
        if (seen.status === 429) return undefined;
        expect(seen.status).toBe(200);
        return ["completed", "failed"].includes(seen.data.phase)
          ? seen.data
          : undefined;
      },
      signal,
      500,
    );
    expect(ended.phase, JSON.stringify(ended.error)).toBe("completed");
    const file = await pollUntil(
      "the file the limiter admits",
      async () => {
        const got = await client.getTransferFile(made.id);
        return got.status === 429 ? undefined : got;
      },
      signal,
      500,
    );
    expect(file.status).toBe(200);
    const rows = new TextDecoder().decode(file.data).trim().split(/\r?\n/);
    expect(rows.length - 1).toBe(ended.report?.records);
  });
});

describe("a transfer waiting out a long 429", () => {
  it("ends a canceled export that is waiting out a 429 without waiting out the delay", async () => {
    const LIMIT = 40;
    const slow = await bootFreshServer("transfers-pressure-cancel", {
      MARFA_RATE_LIMIT_ENABLED: "true",
      MARFA_RATE_LIMIT_REQUESTS: String(LIMIT),
      MARFA_RATE_LIMIT_WINDOW_SECONDS: "60",
    });
    try {
      const working = clientOf(slow);
      const type = await bookType(working, "xfer-pressure-cancel");
      const minted = await controlRequest(slow.controlSocket, "/keys", {
        method: "POST",
        body: {
          label: "export-limited",
          source: "export-limited",
          type_permissions: { [type]: "read" },
          edge_permissions: {},
          metadata_permissions: {},
          permissions: [],
        },
      });
      expect(minted.status, JSON.stringify(minted.body)).toBe(201);
      const own = new MarfaClient({
        baseUrl: slow.apiUrl,
        apiKey: minted.body.key as string,
      });
      // The start and the type's definition take the last two requests of the window, so the first page is answered 429 with a Retry-After of about a minute.
      for (let used = 0; used < LIMIT - 2; used += 1) {
        expect((await own.getCurrentKey()).status).toBe(200);
      }
      const made = await own.createExport({ type, format: "csv" });
      expect(made.status, JSON.stringify(made.error)).toBe(202);
      const maintainer = new MarfaClient({
        baseUrl: slow.apiUrl,
        apiKey: slow.managementKey,
      });
      // The key is spent, so only the clock shows that the export is waiting: give it time to read the definition and meet the 429.
      await new Promise((resolve) => setTimeout(resolve, 2000));
      expect((await own.getExport(made.data.id)).status).toBe(429);
      const asked = Date.now();
      const canceled = await maintainer.cancelExport<TransferStatus>(
        made.data.id,
      );
      expect(canceled.status, JSON.stringify(canceled.error)).toBe(200);
      expect(canceled.data.phase).toBe("canceled");
      expect(Date.now() - asked, "the cancel ended the wait").toBeLessThan(
        10_000,
      );
      expect(canceled.data.progress.records, "no page was read").toBeNull();
    } finally {
      await slow.stop();
    }
  });
});

describe("a transfer meeting a failing write", () => {
  it("lists a record whose write failed on the server as failed and writes the rest", async ({
    signal,
  }) => {
    const plain = await bootFreshServer("transfers-failing");
    try {
      const own = clientOf(plain);
      const type = await bookType(own, "xfer-failing");
      const as = name("failing");
      const made: Transfer = await startOn(own, {
        type,
        name: as,
        match_key: "ID",
        content: BOOKS,
        format: "csv",
      });
      await settled(own, made.id, ["previewed"], signal);
      await plain.setFault("fail:audit=items.bulk@2");
      expect((await own.confirmTransfer(made.id)).status).toBe(202);
      const ended = await settled(
        own,
        made.id,
        ["completed", "failed"],
        signal,
      );
      expect(ended.report).toMatchObject({ created: 1, complete: false });
      expect(ended.report?.failed).toHaveLength(1);
      expect(ended.report?.failed![0]?.key).toBe("2");
      expect(await itemsOf(own, type, sourceOf(type, as))).toHaveLength(1);
      const armed = await plain.faults();
      expect(armed.find((fault) => fault.name === "fail:audit")?.fired).toBe(1);
    } finally {
      await plain.stop();
    }
  });
});
