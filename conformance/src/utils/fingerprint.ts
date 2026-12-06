import { createHash, type Hash } from "node:crypto";

/** A number as the text it was answered in, so a whole number past 2^53 keeps its digits. */
export class ExactNumber {
  constructor(readonly source: string) {}
}

export type Exact =
  | null
  | boolean
  | string
  | number
  | ExactNumber
  | Exact[]
  | { [key: string]: Exact };

export const FINGERPRINT_FORM = /^1:[0-9a-f]{64}$/;

type Reviver = (
  this: unknown,
  key: string,
  value: unknown,
  context: { source?: string },
) => unknown;

/** Parses JSON keeping each number's text, which `fingerprintOf` encodes as the server stores it. */
export function parseExact<T = Exact>(text: string): T {
  const parse = JSON.parse as (text: string, reviver: Reviver) => unknown;
  return parse(text, (_key, value, context) =>
    typeof value === "number" && context.source !== undefined
      ? new ExactNumber(context.source)
      : value,
  ) as T;
}

const I64_MIN = -(2n ** 63n);
const U64_MAX = 2n ** 64n - 1n;

// A whole number in the 64-bit range is stored as an integer and keeps its digits; any other number is a double, written as JavaScript writes it.
function numberText(value: number | ExactNumber): string {
  if (typeof value === "number") return String(value);
  const text = value.source;
  if (/^-?\d+$/.test(text)) {
    const whole = BigInt(text);
    if (whole >= I64_MIN && whole <= U64_MAX) return whole.toString();
  }
  return String(Number(text));
}

function counted(hash: Hash, tag: string, count: number): void {
  const head = Buffer.alloc(9);
  head.write(tag, 0, "ascii");
  head.writeBigUInt64BE(BigInt(count), 1);
  hash.update(head);
}

function text(hash: Hash, value: string): void {
  const bytes = Buffer.from(value, "utf8");
  counted(hash, "s", bytes.length);
  hash.update(bytes);
}

// Content is fingerprinted as JSON carries it: a key whose value is `undefined` is absent, an element `null`.
function encode(hash: Hash, value: Exact | undefined): void {
  if (value === null || value === undefined) hash.update("n");
  else if (value === true) hash.update("t");
  else if (value === false) hash.update("f");
  else if (typeof value === "number" || value instanceof ExactNumber) {
    const digits = Buffer.from(numberText(value), "ascii");
    counted(hash, "d", digits.length);
    hash.update(digits);
  } else if (typeof value === "string") text(hash, value);
  else if (Array.isArray(value)) {
    counted(hash, "a", value.length);
    for (const element of value) encode(hash, element);
  } else {
    const keys = Object.keys(value)
      .filter((key) => value[key] !== undefined)
      .sort((a, b) =>
        Buffer.compare(Buffer.from(a, "utf8"), Buffer.from(b, "utf8")),
      );
    counted(hash, "o", keys.length);
    for (const key of keys) {
      text(hash, key);
      encode(hash, value[key] as Exact);
    }
  }
}

/** The fingerprint scheme 1 gives a content of the kind named. */
export function fingerprintOf(
  kind: "item" | "edge" | "row",
  content: { [key: string]: Exact },
): string {
  const hash = createHash("sha256");
  text(hash, kind);
  encode(hash, content);
  return `1:${hash.digest("hex")}`;
}

export interface ItemContent {
  type: string;
  tier?: string;
  occurred_at?: string | null;
  source_id?: string | null;
  properties: unknown;
}

/** The fingerprint of an item or a snapshot, from the fields it answers. */
export function itemFingerprint(item: ItemContent): string {
  return fingerprintOf("item", {
    type: item.type,
    tier: item.tier ?? null,
    occurred_at: item.occurred_at ?? null,
    source_id: item.source_id ?? null,
    properties: item.properties as Exact,
  });
}

export interface EdgeContent {
  edge_type: string;
  from_id: string;
  to_id: string;
  properties?: unknown;
}

export function edgeFingerprint(edge: EdgeContent): string {
  return fingerprintOf("edge", {
    edge_type: edge.edge_type,
    from_id: edge.from_id,
    to_id: edge.to_id,
    properties: (edge.properties ?? {}) as Exact,
  });
}

export function rowFingerprint(values: unknown): string {
  return fingerprintOf("row", values as { [key: string]: Exact });
}

/** Reads a JSON answer keeping each number's text. */
export async function fetchExact<T>(
  url: string,
  key: string,
): Promise<{ status: number; body: T }> {
  const answer = await fetch(url, {
    headers: { authorization: `Bearer ${key}` },
  });
  return { status: answer.status, body: parseExact<T>(await answer.text()) };
}
