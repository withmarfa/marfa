import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  editLineFile,
  itemsArchive,
  readLineFile,
  type ArchiveItem,
  type LineFile,
} from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  edgeFingerprint,
  ExactNumber,
  fetchExact,
  FINGERPRINT_FORM,
  itemFingerprint,
  parseExact,
  rowFingerprint,
  type Exact,
} from "../../utils/fingerprint.js";

// Each server is its own: the vectors name fixed item IDs, and the copy is restored into a server that holds none of the source's items.

const BOOT_HOOK_MS = 3 * FRESH_SERVER_TIMEOUT_MS;
const FIRST = "0190a5b0-0000-7000-8000-000000000001";
const SECOND = "0190a5b0-0000-7000-8000-000000000002";
const AT = "2026-01-02T03:04:05.006Z";
const BOGUS = `1:${"0".repeat(64)}`;

// Rows of the table of `versions/fingerprint-vectors` an item gives, as the JSON the server stores.
const ITEM_VECTORS: [string, string, string?][] = [
  [
    `{"title":"Hello","body":""}`,
    "1:58cb06534ed2f0fee3f796191606d9513db90c27024542e775cd19a94d5d5124",
  ],
  [
    `{"title":"Hello","body":"","due":null}`,
    "1:899aa9be176f1efb6f499a0bb4bb65e66caaec24efcbbc8b28ca70cb0ece1057",
  ],
  [
    `{"count":9007199254740993}`,
    "1:42b002934b6df48b5467ce4fd44b5aae168411fb64a088f1af6b1e68f1319eef",
  ],
  [
    `{"count":-42,"ratio":-0.5}`,
    "1:f97c12834d7345020a72f1b6b0e4a218469e91d86c91f83bc579a0383b24e128",
  ],
  [
    `{"meta":{"list":[[1,"x"],{"k":null}],"flag":false}}`,
    "1:7e6b13e996bf57d05568d56de097c3912025f1408d4f85da1b8cb14a4496a731",
  ],
  [
    `{"title":"Cafe\u0301","tags":["b","a"]}`,
    "1:f745c958d90ff16f427c0b92036af999503ae03ba2943df8987a1fae64465d0d",
    "ext-1",
  ],
];
// Items holding an integer past 2^53, which only a restore stores (`versions/fingerprint-number`).
const KEPT = "0190a5b0-0000-7000-8000-000000000201";
const ROUNDED = "0190a5b0-0000-7000-8000-000000000202";
const RESTORED_ONLY: [string, string][] = [
  [
    KEPT,
    `{"title":"Kept","a":1,"b":20,"ratio":2.5,"big":9007199254740993,"nested":{"z":3,"y":[4,5]}}`,
  ],
  [ROUNDED, `{"title":"Rounded","big":9007199254740993}`],
];
const EDGE_VECTOR =
  "1:b0fb33a9b05c20b738473318f5ea20040feef5a4dfcbcb36f20f96786d0d97a9";

let source: FreshServer;
let copy: FreshServer;
let sourceKey: string;
let copyKey: string;

async function keyOn(server: FreshServer): Promise<string> {
  const local = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
  const minted = await local.createKey({
    label: "reads everything",
    source: `fingerprint-${randomUUID()}`,
  });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  return minted.data.key;
}

function owner(server: FreshServer): MarfaClient {
  return new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
}

async function send(
  server: FreshServer,
  key: string,
  method: string,
  path: string,
  body: string,
): Promise<Record<string, any>> {
  const answer = await fetch(`${server.apiUrl}${path}`, {
    method,
    headers: {
      authorization: `Bearer ${key}`,
      "content-type": "application/json",
    },
    body,
  });
  const text = await answer.text();
  expect(answer.status, text).toBeLessThan(300);
  return parseExact<Record<string, any>>(text);
}

async function read<T = Record<string, any>>(
  server: FreshServer,
  key: string,
  path: string,
): Promise<T> {
  const answer = await fetchExact<T>(`${server.apiUrl}${path}`, key);
  expect(answer.status, JSON.stringify(answer.body)).toBe(200);
  return answer.body;
}

// Writes JSON with every object's members in reverse order, a bogus `fingerprint` on each line, and each whole number under `properties` or `values` spelled another way that parses to the same stored value.
function respelled(
  value: Exact,
  inContent = false,
  spelling = { next: 0 },
): string {
  if (value instanceof ExactNumber) {
    const text = value.source;
    if (!inContent || !/^-?\d+$/.test(text)) return text;
    const whole = BigInt(text);
    if (whole > 2n ** 53n || whole < -(2n ** 53n)) return text;
    const forms = [`${text}.0`, `${text}e0`, `${(whole * 10n).toString()}E-1`];
    spelling.next += 1;
    return forms[spelling.next % forms.length]!;
  }
  if (Array.isArray(value)) {
    return `[${value.map((one) => respelled(one, inContent, spelling)).join(", ")}]`;
  }
  if (value !== null && typeof value === "object") {
    const members = Object.keys(value)
      .reverse()
      .map(
        (key) =>
          `${JSON.stringify(key)} : ${respelled(
            value[key] as Exact,
            inContent || key === "properties" || key === "values",
            spelling,
          )}`,
      );
    return `{ ${members.join(", ")} }`;
  }
  return JSON.stringify(value);
}

function withBogus(line: { [key: string]: Exact }): { [key: string]: Exact } {
  const marked: { [key: string]: Exact } = { ...line, fingerprint: BOGUS };
  for (const inner of ["item", "edge", "row"]) {
    const held = line[inner];
    if (held !== null && typeof held === "object" && !Array.isArray(held)) {
      marked[inner] = { ...held, fingerprint: BOGUS } as Exact;
    }
  }
  return marked;
}

function rewritten(
  archive: Uint8Array,
  edit: (name: LineFile, line: string) => string = (_name, line) => line,
): Uint8Array {
  let edited = archive;
  for (const name of ["items", "versions", "edges", "rows"] as LineFile[]) {
    edited = editLineFile(edited, name, (text) =>
      text
        .split("\n")
        .filter((line) => line !== "")
        .map(
          (line) =>
            `${edit(name, respelled(withBogus(parseExact<{ [key: string]: Exact }>(line))))}\n`,
        )
        .join(""),
    );
  }
  return edited;
}

let kept: string;
let edited: string;
let rounded: string;
let edge: string;
let host: string;
let row: string;
let vectorEdge: string;

beforeAll(async () => {
  [source, copy] = await Promise.all([
    bootFreshServer("version-fingerprints-restore-source"),
    bootFreshServer("version-fingerprints-restore-copy"),
  ]);
  [sourceKey, copyKey] = await Promise.all([keyOn(source), keyOn(copy)]);

  const vectors: ArchiveItem[] = [
    ...ITEM_VECTORS.map(([, , sourceId], index) => ({
      id: `0190a5b0-0000-7000-8000-0000000001${String(index).padStart(2, "0")}`,
      type: "core.note",
      tier: "library",
      source: `fingerprint-vector-${String(index)}`,
      ...(sourceId === undefined ? {} : { source_id: sourceId }),
      ...{ occurred_at: AT, created_at: AT },
      properties: { placeholder: index },
    })),
    ...[FIRST, SECOND].map((id) => ({
      id,
      type: "core.note",
      source: "fingerprint-vector-edge",
      properties: { title: id },
    })),
    ...RESTORED_ONLY.map(([id]) => ({
      id,
      type: "core.note",
      source: "fingerprint-restored-only",
      properties: { placeholder: id },
    })),
  ];
  const archive = editLineFile(itemsArchive(vectors), "items", (text) =>
    RESTORED_ONLY.reduce(
      (lines, [id, content]) =>
        lines.replace(`{"placeholder":"${id}"}`, content),
      ITEM_VECTORS.reduce(
        (lines, [content], index) =>
          lines.replace(`{"placeholder":${String(index)}}`, content),
        text,
      ),
    ),
  );
  const restored = await owner(source).restoreArchive(archive);
  expect(restored.status, JSON.stringify(restored.error)).toBe(200);
  vectorEdge = (
    await send(
      source,
      sourceKey,
      "POST",
      "/edges",
      JSON.stringify({ from_id: FIRST, to_id: SECOND, edge_type: "parent-of" }),
    )
  ).edge.fingerprint;

  kept = KEPT;
  await send(
    source,
    sourceKey,
    "PATCH",
    `/items/${kept}`,
    `{"properties":{"title":"Kept, edited"},"version":1}`,
  );
  edited = (
    await send(
      source,
      sourceKey,
      "POST",
      "/items",
      `{"type":"core.note","properties":{"title":"To be edited in the archive"}}`,
    )
  ).item.id;
  rounded = ROUNDED;
  edge = (
    await send(
      source,
      sourceKey,
      "POST",
      "/edges",
      JSON.stringify({ from_id: kept, to_id: edited, edge_type: "references" }),
    )
  ).edge.id;
  await send(
    source,
    sourceKey,
    "POST",
    "/types",
    JSON.stringify({
      id: "user.fingerprint-ledger",
      fields: { title: { type: "string" } },
      tables: {
        lines: {
          columns: {
            name: { type: "string" },
            score: { type: "number" },
            count: { type: "number" },
            ok: { type: "boolean" },
          },
        },
      },
    }),
  );
  host = (
    await send(
      source,
      sourceKey,
      "POST",
      "/items",
      `{"type":"user.fingerprint-ledger","properties":{"title":"Ledger"}}`,
    )
  ).item.id;
  row = (
    await send(
      source,
      sourceKey,
      "POST",
      `/items/${host}/tables/lines/rows`,
      `{"operations":[{"op":"put","values":{"name":"Ada","score":1e21,"count":7,"ok":true}}]}`,
    )
  ).results[0].id;
}, BOOT_HOOK_MS);

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

describe("the fingerprint a restore gives", () => {
  it("gives each restored item and an edge between restored items the fingerprint of the contract's table", async () => {
    for (const [index, [, expected]] of ITEM_VECTORS.entries()) {
      const id = `0190a5b0-0000-7000-8000-0000000001${String(index).padStart(2, "0")}`;
      const { item } = await read(source, sourceKey, `/items/${id}`);
      expect(item.fingerprint, id).toBe(expected);
    }
    expect(vectorEdge).toBe(EDGE_VECTOR);
  });

  it("writes no fingerprint on a line of an archive, for content the server answers fingerprints for", async () => {
    // The witness: the source answers a fingerprint for the item, its snapshot, the edge and the row the archive carries.
    const { item } = await read(source, sourceKey, `/items/${kept}`);
    expect(item.fingerprint).toMatch(FINGERPRINT_FORM);
    const history = await read(source, sourceKey, `/items/${kept}/versions`);
    expect(history.data[0].fingerprint).toMatch(FINGERPRINT_FORM);
    const held = await read(source, sourceKey, `/edges/${edge}`);
    expect(held.edge.fingerprint).toMatch(FINGERPRINT_FORM);
    const line = await read(
      source,
      sourceKey,
      `/items/${host}/tables/lines/rows/${row}`,
    );
    expect(line.fingerprint).toMatch(FINGERPRINT_FORM);

    const exported = await new MarfaClient({
      baseUrl: source.apiUrl,
      apiKey: sourceKey,
    }).exportArchive();
    expect(exported.status, JSON.stringify(exported.error)).toBe(200);
    for (const name of ["items", "versions", "edges", "rows"] as LineFile[]) {
      const text = readLineFile(exported.data, name) ?? "";
      expect(text, name).not.toBe("");
      expect(text, name).not.toContain('"fingerprint"');
      expect(text, name).not.toContain(item.fingerprint.slice(2));
    }
  });

  it("gives a restored copy the source's fingerprints whatever order and spelling the lines use, never one a line names, and another for content the copy stores otherwise", async () => {
    const exported = await new MarfaClient({
      baseUrl: source.apiUrl,
      apiKey: sourceKey,
    }).exportArchive();
    expect(exported.status, JSON.stringify(exported.error)).toBe(200);
    const archive = rewritten(exported.data, (name, line) => {
      if (name !== "items") return line;
      if (line.includes(`"${edited}"`)) {
        return line.replace(
          `"To be edited in the archive"`,
          `"Edited in the archive"`,
        );
      }
      if (line.includes(`"${rounded}"`)) {
        return line.replace("9007199254740993", "9007199254740993.0");
      }
      return line;
    });
    const items = readLineFile(archive, "items") ?? "";
    expect(items).toContain(BOGUS);
    expect(items).toMatch(/\d(\.0|e0|0E-1)\b/);
    const restored = await owner(copy).restoreArchive(archive);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);

    const pair = async (path: string) => [
      await read(source, sourceKey, path),
      await read(copy, copyKey, path),
    ];
    const [was, is] = await pair(`/items/${kept}`);
    expect(is!.item.properties.big).toEqual(
      new ExactNumber("9007199254740993"),
    );
    expect(is!.item.fingerprint).toMatch(FINGERPRINT_FORM);
    expect(is!.item.fingerprint).toBe(was!.item.fingerprint);
    expect(is!.item.fingerprint).toBe(itemFingerprint(is!.item));

    const [history, restoredHistory] = await pair(`/items/${kept}/versions`);
    expect(restoredHistory!.data.map((v: any) => v.fingerprint)).toEqual(
      history!.data.map((v: any) => v.fingerprint),
    );
    const [held, restoredEdge] = await pair(`/edges/${edge}`);
    expect(restoredEdge!.edge.fingerprint).toBe(held!.edge.fingerprint);
    expect(restoredEdge!.edge.fingerprint).toBe(
      edgeFingerprint(restoredEdge!.edge),
    );
    const [line, restoredLine] = await pair(
      `/items/${host}/tables/lines/rows/${row}`,
    );
    expect(restoredLine!.fingerprint).toBe(line!.fingerprint);
    expect(restoredLine!.fingerprint).toBe(
      rowFingerprint(restoredLine!.values),
    );
    for (const answer of [is, restoredHistory, restoredEdge, restoredLine]) {
      expect(JSON.stringify(answer)).not.toContain(BOGUS);
    }

    // The witnesses: a value changed in the line, and an integer past 2^53 written with a fraction, give the fingerprint of what the copy stores.
    const [before, after] = await pair(`/items/${edited}`);
    expect(after!.item.properties.title).toBe("Edited in the archive");
    expect(after!.item.fingerprint).not.toBe(before!.item.fingerprint);
    expect(after!.item.fingerprint).toBe(itemFingerprint(after!.item));
    const [exact, double] = await pair(`/items/${rounded}`);
    expect(double!.item.fingerprint).not.toBe(exact!.item.fingerprint);
    expect(double!.item.fingerprint).toBe(
      itemFingerprint({
        ...double!.item,
        properties: { title: "Rounded", big: 9007199254740992 },
      }),
    );
  });
});
