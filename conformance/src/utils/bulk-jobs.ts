import { expect } from "vitest";
import type { MarfaClient } from "../client/api.js";
import type {
  BulkActionInput,
  BulkActionJob,
  BulkItemInput,
} from "../client/types.js";

export const HOLD = {
  selected: "hold:bulk-job:selected",
  claimed: "hold:bulk-job:claimed",
  inChunk: "hold:bulk-job:in-chunk",
  betweenChunks: "hold:bulk-job:between-chunks",
  finishing: "hold:bulk-job:finishing",
} as const;

export async function seed(
  client: MarfaClient,
  tag: string,
  rows: number,
  options: {
    type?: string | ((index: number) => string);
  } = {},
): Promise<void> {
  for (let done = 0; done < rows; done += 500) {
    const items: BulkItemInput[] = Array.from(
      { length: Math.min(500, rows - done) },
      (_, index) => {
        const at = done + index;
        const type =
          typeof options.type === "function"
            ? options.type(at)
            : (options.type ?? "core.note");
        return {
          type,
          properties:
            type === "core.bookmark"
              ? { url: `https://example.com/${tag}/${String(at)}` }
              : { body: `${tag}-${String(at)}` },
          tags: [tag],
        };
      },
    );
    const page = await client.bulkItems({ atomic: false, items });
    expect(page.ok, JSON.stringify(page.error)).toBe(true);
    expect(page.data.counts.created).toBe(items.length);
  }
}

export async function idsWith(
  client: MarfaClient,
  tag: string,
): Promise<string[]> {
  const ids: string[] = [];
  let cursor: string | undefined;
  do {
    const page = await client.listItems({ tags: [tag], limit: 200, cursor });
    expect(page.status).toBe(200);
    ids.push(...page.data.data.map((item) => item.id));
    cursor = page.data.next_cursor ?? undefined;
  } while (cursor !== undefined);
  return ids;
}

export async function queue(
  client: MarfaClient,
  input: BulkActionInput,
): Promise<string> {
  const queued = await client.bulkAction(input);
  expect(queued.status, JSON.stringify(queued.error)).toBe(202);
  return (queued.data as BulkActionJob).id;
}

export function mark(
  client: MarfaClient,
  tag: string,
  marker: string,
): Promise<string> {
  return queue(client, {
    action: "update_tags",
    add: [marker],
    filter: { tags: [tag] },
  });
}

export async function jobOf(
  client: MarfaClient,
  id: string,
): Promise<BulkActionJob> {
  const read = await client.bulkActionStatus(id);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return read.data;
}

export async function firstChunkRows(
  client: MarfaClient,
  jobId: string,
): Promise<number> {
  const entries = await client.listAudit({
    action: "items.bulk_action.chunk",
    limit: 200,
  });
  const first = entries.data.data.find(
    (entry) => entry.resource_id === jobId && entry.details.from_offset === 0,
  );
  return first?.details.to_offset as number;
}

export async function rowsAndChunk(
  client: MarfaClient,
  signal: AbortSignal,
): Promise<{ rows: number; chunk: number }> {
  for (let rows = 250; rows <= 4000; rows *= 2) {
    const tag = `chunk-learn-${String(rows)}`;
    await seed(client, tag, rows);
    const queued = await mark(client, tag, `${tag}-done`);
    const job = await client.pollBulkActionToTerminal(queued, signal);
    expect(job.status).toBe("completed");
    const chunk = await firstChunkRows(client, job.id);
    if (chunk < rows) return { rows, chunk };
  }
  throw new Error("a job took one chunk for every number of items tried");
}
