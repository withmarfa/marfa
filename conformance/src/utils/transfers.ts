import { expect } from "vitest";
import { MarfaClient } from "../client/api.js";
import type { Transfer, TransferImport } from "../client/types.js";
import type { FreshServer } from "./fresh-server.js";

export const ENDED: Transfer["phase"][] = [
  "completed",
  "failed",
  "canceled",
  "expired",
];

export const HOLD = {
  claimed: "hold:transfer:claimed",
  betweenWrites: "hold:transfer:between-writes",
} as const;

export function clientOf(server: FreshServer): MarfaClient {
  return new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.workingKey });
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
  const note = await client.createItem({
    type: "core.note",
    source: "import:core.note/holder",
    properties: { body: `![file](${stored.data.hash})` },
  });
  expect(note.ok, JSON.stringify(note.error)).toBe(true);
  lenders.set(stored.data.hash, note.data.item.id);
  return stored.data.hash;
}

const lenders = new Map<string, string>();

export function lenderOf(hash: string): string {
  const id = lenders.get(hash);
  if (id === undefined) throw new Error(`no lender for ${hash}`);
  return id;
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

export const sourceOf = (type: string, name: string): string =>
  `import:${type}/${name}`;

export const BOOKS = [
  "ID,Title,Author,Year",
  "1,Dune,Frank Herbert,1965",
  "2,Emma,Jane Austen,1815",
  "",
].join("\n");
