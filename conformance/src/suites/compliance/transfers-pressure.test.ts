import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { Transfer } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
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
      expect(ended.report?.failed[0]?.key).toBe("2");
      expect(await itemsOf(own, type, sourceOf(type, as))).toHaveLength(1);
      const armed = await plain.faults();
      expect(armed.find((fault) => fault.name === "fail:audit")?.fired).toBe(1);
    } finally {
      await plain.stop();
    }
  });
});
