import { expect } from "vitest";
import { MarfaClient } from "../client/api.js";
import type {
  ExportedTransfer,
  Transfer,
  TransferExport,
  TransferImport,
} from "../client/types.js";
import type { FreshServer } from "./fresh-server.js";
import { pollUntil } from "./wait.js";

export const ENDED: Transfer["phase"][] = [
  "completed",
  "failed",
  "canceled",
  "expired",
];

export const HOLD = {
  claimed: "hold:transfer:claimed",
  betweenWrites: "hold:transfer:between-writes",
  betweenPages: "hold:transfer:between-pages",
} as const;

export function clientOf(server: FreshServer): MarfaClient {
  return new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.workingKey });
}

/** A client of a new key that writes every type, so each holds open transfers of its own. */
export async function writerOf(
  server: FreshServer,
  client: MarfaClient,
  label: string,
  access: "write" | "read" = "write",
): Promise<{ id: string; client: MarfaClient }> {
  const made = await client.createKey({
    label,
    source: label,
    permissions: [],
    type_permissions: { "*": access },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  return {
    id: made.data.id,
    client: new MarfaClient({ baseUrl: server.apiUrl, apiKey: made.data.key }),
  };
}

/** Registers a type of books with the three fields the transfer fixtures write and returns its id. */
export async function bookType(
  client: MarfaClient,
  label: string,
): Promise<string> {
  const id = `user.${label}`;
  const made = await client.registerType({
    id,
    fields: {
      title: { type: "string" },
      author: { type: "string" },
      year: { type: "integer" },
    },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  return id;
}

export async function upload(
  client: MarfaClient,
  bytes: Buffer | Uint8Array | string,
  mime = "text/csv",
): Promise<string> {
  const body = typeof bytes === "string" ? Buffer.from(bytes) : bytes;
  const stored = await client.uploadBlob(body, mime);
  expect(stored.status, JSON.stringify(stored.error)).toBe(201);
  return stored.data.hash;
}

export async function start(
  client: MarfaClient,
  input: TransferImport,
): Promise<Transfer> {
  const made = await client.createTransfer(input);
  expect(made.status, JSON.stringify(made.error)).toBe(202);
  return made.data;
}

export async function settled(
  client: MarfaClient,
  id: string,
  phases: Transfer["phase"][],
  signal: AbortSignal,
): Promise<Transfer> {
  return client.pollTransferUntil(id, phases, signal);
}

export async function itemsOf(
  client: MarfaClient,
  type: string,
  source: string,
): Promise<
  { id: string; source_id?: string; properties: Record<string, unknown> }[]
> {
  const found = await client.listItems({ type, source, limit: 200 });
  expect(found.status).toBe(200);
  return found.data.data as never;
}

/** How many items a source holds, counted over every page. */
export async function countItems(
  client: MarfaClient,
  type: string,
  source: string,
): Promise<number> {
  let count = 0;
  let cursor: string | undefined;
  do {
    const page = await client.listItems({ type, source, limit: 200, cursor });
    expect(page.status).toBe(200);
    count += page.data.data.length;
    cursor = page.data.next_cursor ?? undefined;
  } while (cursor !== undefined);
  return count;
}

export const sourceOf = (type: string, name: string): string =>
  `import:${type}/${name}`;

export const BOOKS = [
  "ID,Title,Author,Year",
  "1,Dune,Frank Herbert,1965",
  "2,Emma,Jane Austen,1815",
  "",
].join("\n");

const EXPORT_ENDED: ExportedTransfer["phase"][] = [
  "completed",
  "failed",
  "canceled",
  "expired",
];

export async function startExport(
  client: MarfaClient,
  input: TransferExport,
): Promise<ExportedTransfer> {
  const made = await client.createExport(input);
  expect(made.status, JSON.stringify(made.error)).toBe(202);
  return made.data;
}

export async function endedExport(
  client: MarfaClient,
  id: string,
  signal: AbortSignal,
): Promise<ExportedTransfer> {
  return pollUntil(
    `export ${id} to end`,
    async () => {
      const res = await client.getExport(id);
      if (res.status === 429) return undefined;
      expect(res.status, JSON.stringify(res.error)).toBe(200);
      return EXPORT_ENDED.includes(res.data.phase) ? res.data : undefined;
    },
    signal,
  );
}

/** Starts an export, waits for it to end and returns the transfer with the text of its file, when it has one. */
export async function exported(
  client: MarfaClient,
  input: TransferExport,
  signal: AbortSignal,
): Promise<{ transfer: ExportedTransfer; text: string | undefined }> {
  const transfer = await endedExport(
    client,
    (await startExport(client, input)).id,
    signal,
  );
  if (transfer.phase !== "completed") return { transfer, text: undefined };
  const file = await client.getTransferFile(transfer.id);
  expect(file.status).toBe(200);
  return { transfer, text: new TextDecoder().decode(file.data) };
}
