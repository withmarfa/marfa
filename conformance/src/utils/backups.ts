import {
  DeleteObjectCommand,
  GetObjectCommand,
  ListMultipartUploadsCommand,
  ListObjectsV2Command,
  PutObjectCommand,
  S3Client,
} from "@aws-sdk/client-s3";
import { createHash } from "node:crypto";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { gunzipSync } from "node:zlib";
import { expect } from "vitest";
import { MarfaClient } from "../client/api.js";
import { tar } from "./archive.js";
import { controlRequest } from "./control-request.js";
import type { FreshServer } from "./fresh-server.js";
import { clientsFor } from "./own-blob-server.js";
import { pollUntil } from "./wait.js";

export interface Bucket {
  prefix: string;
  keys(): Promise<string[]>;
  backupKeys(): Promise<string[]>;
  partKeys(instance: string): Promise<string[]>;
  get(key: string): Promise<Uint8Array>;
  put(key: string, body: Uint8Array | string): Promise<void>;
  delete(key: string): Promise<void>;
  unfinishedUploads(): Promise<string[]>;
}

export function bucketAt(prefix: string): Bucket {
  const bucket = process.env.MARFA_OBJECT_STORE_BUCKET!;
  const client = new S3Client({
    region: process.env.MARFA_OBJECT_STORE_REGION!,
    endpoint: process.env.MARFA_OBJECT_STORE_ENDPOINT!,
    forcePathStyle: true,
    credentials: {
      accessKeyId: process.env.MARFA_OBJECT_STORE_ACCESS_KEY_ID!,
      secretAccessKey: process.env.MARFA_OBJECT_STORE_SECRET_ACCESS_KEY!,
    },
  });
  const listed = async (under: string) => {
    const keys: string[] = [];
    let token: string | undefined;
    do {
      const page = await client.send(
        new ListObjectsV2Command({
          Bucket: bucket,
          Prefix: under,
          ContinuationToken: token,
        }),
      );
      keys.push(...(page.Contents ?? []).map((object) => object.Key!));
      token = page.NextContinuationToken;
    } while (token);
    return keys.sort();
  };
  return {
    prefix,
    keys: () => listed(`${prefix}/`),
    backupKeys: () => listed(`${prefix}/backups/`),
    partKeys: (instance) => listed(`${prefix}/backup-parts/${instance}/`),
    async get(key) {
      const found = await client.send(
        new GetObjectCommand({ Bucket: bucket, Key: key }),
      );
      return await found.Body!.transformToByteArray();
    },
    async put(key, body) {
      await client.send(
        new PutObjectCommand({ Bucket: bucket, Key: key, Body: body }),
      );
    },
    async delete(key) {
      await client.send(new DeleteObjectCommand({ Bucket: bucket, Key: key }));
    },
    async unfinishedUploads() {
      const found = await client.send(
        new ListMultipartUploadsCommand({
          Bucket: bucket,
          Prefix: `${prefix}/`,
        }),
      );
      return (found.Uploads ?? []).map((upload) => upload.Key!).sort();
    },
  };
}

export function ownerOf(server: FreshServer): MarfaClient {
  return new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
}

export function backupName(at: Date): string {
  return `${at.toISOString().replace(/[-:]/g, "")}.json`;
}

export interface BackupPart {
  entry: string;
  sha256: string;
  size_bytes: number;
  lines: number;
}

export interface BackupManifest {
  format: string;
  version: number;
  archive: Record<string, unknown>;
  parts: BackupPart[];
}

export function partName(part: { sha256: string }): string {
  return `${part.sha256}.ndjson.gz`;
}

export function sha256Of(bytes: Uint8Array): string {
  return createHash("sha256").update(bytes).digest("hex");
}

export async function assembled(
  manifest: BackupManifest,
  read: (name: string) => Promise<Uint8Array>,
): Promise<Uint8Array> {
  const entries = new Map<string, Buffer[]>();
  for (const part of manifest.parts) {
    const bytes = await read(partName(part));
    if (bytes.length !== part.size_bytes || sha256Of(bytes) !== part.sha256) {
      throw new Error(`the part ${partName(part)} does not hold its bytes`);
    }
    const joined = entries.get(part.entry) ?? [];
    joined.push(Buffer.from(bytes));
    entries.set(part.entry, joined);
  }
  return tar([
    { name: "manifest.json", body: JSON.stringify(manifest.archive) },
    ...[...entries].map(([name, parts]) => ({
      name,
      body: new Uint8Array(Buffer.concat(parts)),
    })),
  ]);
}

export interface StoredBackup {
  manifest: BackupManifest;
  manifestBytes: number;
  archive: Uint8Array;
}

export async function backupInBucket(
  bucket: Bucket,
  instance: string,
  name: string,
): Promise<StoredBackup> {
  const bytes = await bucket.get(
    `${bucket.prefix}/backups/${instance}/${name}`,
  );
  const manifest = JSON.parse(
    Buffer.from(bytes).toString("utf8"),
  ) as BackupManifest;
  const archive = await assembled(manifest, (part) =>
    bucket.get(`${bucket.prefix}/backup-parts/${instance}/${part}`),
  );
  return { manifest, manifestBytes: bytes.length, archive };
}

export async function backupInFolder(
  root: string,
  instance: string,
  name: string,
): Promise<StoredBackup> {
  const bytes = readFileSync(join(root, "backups", instance, name));
  const manifest = JSON.parse(bytes.toString("utf8")) as BackupManifest;
  const archive = await assembled(manifest, (part) =>
    Promise.resolve(
      new Uint8Array(readFileSync(join(root, "backup-parts", instance, part))),
    ),
  );
  return { manifest, manifestBytes: bytes.length, archive };
}

export function storedSize(backup: StoredBackup): number {
  return backup.manifest.parts.reduce(
    (sum, part) => sum + part.size_bytes,
    backup.manifestBytes,
  );
}

export async function instanceIdOf(server: FreshServer): Promise<string> {
  const root = await fetch(`${server.apiUrl}/`);
  return ((await root.json()) as { instance_id: string }).instance_id;
}

/** Waits for the first scheduled backup run to end, so with a long interval no scheduled run comes during the test that follows. */
export async function afterFirstScheduledBackup(
  server: FreshServer,
  signal: AbortSignal,
): Promise<void> {
  const { operator } = clientsFor(server);
  await pollUntil(
    "the first scheduled backup",
    async () => {
      const jobs = await operator.listHousekeeping();
      const backup = jobs.data.data.find((job) => job.name === "backup");
      return backup?.last_finished_at ? true : undefined;
    },
    signal,
  );
}

export interface Concern {
  kind: string;
  reference: string;
  title: string;
  description: string;
  settings?: string[];
}

const FOR_A_PROGRAM =
  /`|\b(?:GET|POST|PUT|PATCH|DELETE) \/|\/(?:config|plugins|webhooks)\b|\bmarfa(?:-connector-host)? [a-z]|\b(?:backup_(?:path|interval_seconds)|object_store_[a-z_]+|disk_reserve_bytes|heartbeat_url|posthog_[a-z_]+|otel_[a-z_]+)\b/;

/** Holds a description to `instance/attention-plain-words`. */
export function expectPlainWords(concern: Concern): void {
  // The witness: the pattern sees each thing it is there to refuse.
  for (const wrong of [
    "send PATCH /config",
    "run marfa backups run",
    "set backup_path",
  ]) {
    expect(wrong).toMatch(FOR_A_PROGRAM);
  }
  expect(concern.description, concern.reference).not.toMatch(FOR_A_PROGRAM);
}

export async function attentionOf(server: FreshServer): Promise<Concern[]> {
  const answer = await controlRequest(server.controlSocket, "/attention");
  if (answer.status !== 200) {
    throw new Error(`/attention answered ${String(answer.status)}`);
  }
  return (answer.body as { data: Concern[] }).data;
}

export async function backupConcerns(server: FreshServer): Promise<Concern[]> {
  return (await attentionOf(server)).filter(
    (concern) => concern.kind === "backup",
  );
}

export async function healthDetail(server: FreshServer): Promise<{
  status: string;
  backups: Record<string, unknown>;
  housekeeping: { failed: { name: string }[] | null };
}> {
  const answer = await clientsFor(server).operator.rawRequest<{
    status: string;
    backups: Record<string, unknown>;
    housekeeping: { failed: { name: string }[] | null };
  }>("/health");
  if (answer.status !== 200) {
    throw new Error(`/health answered ${String(answer.status)}`);
  }
  return answer.data;
}

export function textUnder(root: string): string {
  const texts: string[] = [];
  const walk = (dir: string) => {
    for (const name of readdirSync(dir)) {
      const path = join(dir, name);
      if (statSync(path).isDirectory()) {
        walk(path);
        continue;
      }
      const bytes = readFileSync(path);
      const gzip = bytes[0] === 0x1f && bytes[1] === 0x8b;
      texts.push((gzip ? gunzipSync(bytes) : bytes).toString("utf8"));
    }
  };
  walk(root);
  return texts.join("\n");
}
