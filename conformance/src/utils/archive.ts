import { createHash } from "node:crypto";
import { gunzipSync, gzipSync } from "node:zlib";

const BLOCK = 512;

export interface ArchiveFile {
  name: string;
  body: string | Uint8Array;
}

export type LineFile =
  "files" | "instance" | "items" | "versions" | "edges" | "rows";

export const LINE_FILES: LineFile[] = [
  "files",
  "instance",
  "items",
  "versions",
  "edges",
  "rows",
];

export const ARCHIVE_VERSION = 1;

export const WRITTEN_ARCHIVE_VERSION = 6;

export const ARCHIVE_FORMAT = "marfa-archive";

export interface ArchiveFileLine {
  hash: string;
  mime_type: string | null;
  size_bytes: number | null;
  state: "carried" | "not_carried" | "lost";
}

export function emptyManifest(
  fields: Record<string, unknown> = {},
): Record<string, unknown> {
  return {
    version: ARCHIVE_VERSION,
    format: ARCHIVE_FORMAT,
    written_by: "marfa-server 0.0.0",
    created_at: new Date().toISOString(),
    file_count: 0,
    item_count: 0,
    version_count: 0,
    edge_count: 0,
    row_count: 0,
    blob_count: 0,
    type_count: 0,
    edge_type_count: 0,
    type_icon_count: 0,
    source_count: 0,
    setting_count: 0,
    enforcement_count: 0,
    connector_state_count: 0,
    connector_agreement_count: 0,
    ...(typeof fields.version === "number" && fields.version >= 2
      ? { plugin_count: 0, app_vendor_count: 0 }
      : {}),
    ...(typeof fields.version === "number" && fields.version >= 3
      ? { connector_setting_count: 0, connector_mapping_count: 0 }
      : {}),
    ...fields,
  };
}

const COUNTED: Partial<Record<LineFile, string>> = {
  files: "file_count",
  items: "item_count",
  versions: "version_count",
  edges: "edge_count",
  rows: "row_count",
};

const INSTANCE_KINDS: Record<string, string> = {
  type: "type_count",
  edge_type: "edge_type_count",
  type_icon: "type_icon_count",
  source: "source_count",
  setting: "setting_count",
  enforcement: "enforcement_count",
  connector_state: "connector_state_count",
  connector_agreement: "connector_agreement_count",
  plugin: "plugin_count",
  app_vendor: "app_vendor_count",
  connector_setting: "connector_setting_count",
  connector_mapping: "connector_mapping_count",
  connector_purged_link: "connector_purged_link_count",
};

function instanceCounts(text: string): Record<string, number> {
  const counts = Object.fromEntries(
    Object.values(INSTANCE_KINDS).map((field) => [field, 0]),
  ) as Record<string, number>;
  for (const line of text.split("\n")) {
    if (line === "") continue;
    const held = JSON.parse(line) as Record<string, unknown>;
    for (const [kind, field] of Object.entries(INSTANCE_KINDS)) {
      if (kind in held) counts[field]! += 1;
    }
  }
  return counts;
}

function lineCount(text: string): number {
  return text.split("\n").filter((line) => line !== "").length;
}

function octal(value: number, width: number): string {
  return value.toString(8).padStart(width - 1, "0") + "\0";
}

function header(file: ArchiveFile, size: number): Buffer {
  const block = Buffer.alloc(BLOCK, 0);
  block.write(file.name, 0, 100, "utf8");
  block.write(octal(0o644, 8), 100, 8, "ascii");
  block.write(octal(0, 8), 108, 8, "ascii");
  block.write(octal(0, 8), 116, 8, "ascii");
  block.write(octal(size, 12), 124, 12, "ascii");
  block.write(octal(Math.floor(Date.now() / 1000), 12), 136, 12, "ascii");
  block.write("        ", 148, 8, "ascii");
  block.write("0", 156, 1, "ascii");
  block.write("ustar\0", 257, 6, "ascii");
  block.write("00", 263, 2, "ascii");
  let sum = 0;
  for (const byte of block) sum += byte;
  block.write(sum.toString(8).padStart(6, "0") + "\0 ", 148, 8, "ascii");
  return block;
}

export function tar(files: ArchiveFile[]): Uint8Array {
  const parts: Buffer[] = [];
  for (const file of files) {
    const body =
      typeof file.body === "string"
        ? Buffer.from(file.body, "utf8")
        : Buffer.from(file.body);
    parts.push(header(file, body.length));
    parts.push(body);
    const remainder = body.length % BLOCK;
    if (remainder !== 0) parts.push(Buffer.alloc(BLOCK - remainder, 0));
  }
  parts.push(Buffer.alloc(BLOCK * 2, 0));
  return new Uint8Array(Buffer.concat(parts));
}

export function cutAfter(
  archive: Uint8Array,
  entries: number,
  into = 0,
): Uint8Array {
  const bytes = Buffer.from(archive);
  let offset = 0;
  for (let at = 0; at < entries; at += 1) {
    const size = sizeOf("entry", bytes.subarray(offset + 124, offset + 136));
    offset += BLOCK + Math.ceil(size / BLOCK) * BLOCK;
  }
  return new Uint8Array(bytes.subarray(0, offset + into));
}

export function lineFile(
  name: LineFile,
  body: string | Uint8Array,
): ArchiveFile {
  const bytes = typeof body === "string" ? Buffer.from(body, "utf8") : body;
  return { name: `${name}.ndjson.gz`, body: new Uint8Array(gzipSync(bytes)) };
}

export function ndjson(values: unknown[]): string {
  return values.map((value) => `${JSON.stringify(value)}\n`).join("");
}

function sizeOf(name: string, field: Buffer): number {
  const first = field[0] ?? 0;
  if (first & 0x80) {
    let size = 0;
    for (const byte of field.subarray(1)) size = size * 256 + byte;
    return size;
  }
  const text = field.toString("ascii");
  const size = parseInt(text.replace(/\0.*$/, "").trim(), 8);
  if (!Number.isInteger(size) || size < 0) {
    throw new Error(
      `tar entry ${name} has an unreadable size field: ${JSON.stringify(text)}`,
    );
  }
  return size;
}

export function listEntries(
  archive: Uint8Array,
): { name: string; body: Buffer }[] {
  const bytes = Buffer.from(archive);
  const entries: { name: string; body: Buffer }[] = [];
  let offset = 0;
  while (offset + BLOCK <= bytes.length) {
    const block = bytes.subarray(offset, offset + BLOCK);
    const name = block.subarray(0, 100).toString("utf8").replace(/\0.*$/, "");
    if (name === "") break;
    const size = sizeOf(name, block.subarray(124, 136));
    const body = offset + BLOCK;
    entries.push({ name, body: bytes.subarray(body, body + size) });
    offset = body + Math.ceil(size / BLOCK) * BLOCK;
  }
  return entries;
}

export function readEntry(archive: Uint8Array, name: string): string | null {
  const found = listEntries(archive).find((entry) => entry.name === name);
  return found ? found.body.toString("utf8") : null;
}

export function readLineFile(
  archive: Uint8Array,
  name: LineFile,
): string | null {
  const found = listEntries(archive).find(
    (entry) => entry.name === `${name}.ndjson.gz`,
  );
  return found ? gunzipSync(found.body).toString("utf8") : null;
}

export function editLineFile(
  archive: Uint8Array,
  name: LineFile,
  edit: (text: string) => string,
): Uint8Array {
  const entries = listEntries(archive);
  const found = entries.find((entry) => entry.name === `${name}.ndjson.gz`);
  const text = edit(found ? gunzipSync(found.body).toString("utf8") : "");
  const counted = COUNTED[name];
  return tar(
    entries.map((entry) => {
      if (entry.name === `${name}.ndjson.gz`) return lineFile(name, text);
      if (
        entry.name === "manifest.json" &&
        (counted !== undefined || name === "instance")
      ) {
        const manifest = JSON.parse(entry.body.toString("utf8")) as Record<
          string,
          unknown
        >;
        if (counted !== undefined && counted in manifest) {
          manifest[counted] = lineCount(text);
        }
        if (name === "instance") {
          for (const [field, count] of Object.entries(instanceCounts(text))) {
            if (field in manifest) manifest[field] = count;
          }
        }
        return { name: entry.name, body: JSON.stringify(manifest) };
      }
      return { name: entry.name, body: entry.body };
    }),
  );
}

export function archiveLines<T = Record<string, unknown>>(
  archive: Uint8Array,
  name: LineFile,
): T[] {
  return (readLineFile(archive, name) ?? "")
    .split("\n")
    .filter((line) => line !== "")
    .map((line) => JSON.parse(line) as T);
}

export function archiveManifest<T = Record<string, unknown>>(
  archive: Uint8Array,
): T {
  return JSON.parse(readEntry(archive, "manifest.json") ?? "{}") as T;
}

export interface ArchiveItem {
  id: string;
  type: string;
  properties: Record<string, unknown>;
  source: string;
  source_id?: string;
  version?: number;
  state?: string;
  created_at?: string;
  updated_at?: string;
  last_activity_at?: string;
  occurred_at?: string;
  read_only_reason?: string | null;
}

export function itemFields(
  created_at = new Date().toISOString(),
): Required<
  Pick<
    ArchiveItem,
    | "version"
    | "state"
    | "created_at"
    | "updated_at"
    | "last_activity_at"
    | "occurred_at"
  >
> {
  return {
    version: 1,
    state: "active",
    created_at,
    updated_at: created_at,
    last_activity_at: created_at,
    occurred_at: created_at,
  };
}

function whole(item: ArchiveItem): ArchiveItem {
  return { ...itemFields(item.created_at), ...item };
}

export interface ArchiveBlob {
  data: Uint8Array;
  mime_type: string;
  named?: string;
}

export function blobHash(data: Uint8Array): string {
  return `sha256:${createHash("sha256").update(data).digest("hex")}`;
}

export function blobEntry(hash: string): string {
  return `blobs/${hash.replace(/^sha256:/, "")}`;
}

/** Each line file is written even when empty, so a restore can tell a damaged archive from an empty one. */
export function itemsArchive(
  items: ArchiveItem[],
  blobs: ArchiveBlob[] = [],
  types: Record<string, unknown>[] = [],
  reshape: (manifest: Record<string, unknown>) => unknown = (manifest) =>
    manifest,
  versions: Record<string, unknown>[] = [],
  listed: ArchiveFileLine[] = [],
): Uint8Array {
  const files: ArchiveFileLine[] = [
    ...blobs.map((blob) => ({
      hash: blob.named ?? blobHash(blob.data),
      mime_type: blob.mime_type,
      size_bytes: blob.data.length,
      state: "carried" as const,
    })),
    ...listed,
  ].sort((a, b) => (a.hash < b.hash ? -1 : a.hash > b.hash ? 1 : 0));
  const manifest = emptyManifest({
    file_count: files.length,
    item_count: items.length,
    version_count: versions.length,
    blob_count: blobs.length,
    type_count: types.length,
  });
  const carried = blobs.map((blob) => blob.named ?? blobHash(blob.data));
  return tar([
    {
      name: "manifest.json",
      body: JSON.stringify(reshape(manifest), null, 2),
    },
    lineFile("files", ndjson(files)),
    lineFile("instance", ndjson(types.map((type) => ({ type })))),
    lineFile(
      "items",
      ndjson(
        items.map((item) => ({
          item: whole(item),
          metadata: { tags: [], extensions: {} },
          lending_blobs: carried.filter((hash) =>
            JSON.stringify(item).includes(hash.slice("sha256:".length)),
          ),
        })),
      ),
    ),
    lineFile("versions", ndjson(versions)),
    lineFile("edges", ""),
    lineFile("rows", ""),
    ...blobs.map((blob) => ({
      name: blobEntry(blob.named ?? blobHash(blob.data)),
      body: blob.data,
    })),
  ]);
}

export function archiveFiles(archive: Uint8Array): ArchiveFileLine[] {
  return archiveLines<ArchiveFileLine>(archive, "files");
}

export interface ListedFile {
  mime_type: string | null;
  size_bytes: number | null;
}

function filesIn(
  archive: Uint8Array,
  keep: (file: ArchiveFileLine) => boolean,
): Record<string, ListedFile> {
  return Object.fromEntries(
    archiveFiles(archive)
      .filter(keep)
      .map((file) => [
        file.hash,
        { mime_type: file.mime_type, size_bytes: file.size_bytes },
      ]),
  );
}

export function carriedFiles(archive: Uint8Array): Record<string, ListedFile> {
  return filesIn(archive, (file) => file.state === "carried");
}

export function notCarried(archive: Uint8Array): Record<string, ListedFile> {
  return filesIn(archive, (file) => file.state !== "carried");
}

export function lostFiles(archive: Uint8Array): string[] {
  return archiveFiles(archive)
    .filter((file) => file.state === "lost")
    .map((file) => file.hash);
}
