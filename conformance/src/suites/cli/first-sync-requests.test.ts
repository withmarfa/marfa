import { afterAll, beforeAll, expect, it } from "vitest";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { randomBytes, randomUUID } from "node:crypto";
import { join } from "node:path";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { Cli, requireBinary } from "./harness.js";
import { tempFolder } from "../../utils/temp-folder.js";

let server: FreshServer | undefined;
let cli: Cli;
const dir = tempFolder("marfa-first-sync-requests-");

// A server of its own, whose log holds only these pushes' requests.
beforeAll(async () => {
  server = await bootFreshServer("cli-first-sync-requests");
  cli = new Cli(requireBinary(), server.apiUrl, server.workingKey).withEnv({
    MARFA_FOLDER_REGISTRY: join(dir, "folders.json"),
  });
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
  rmSync(dir, { recursive: true, force: true });
}, FRESH_SERVER_TIMEOUT_MS);

/** Each request the server has logged, as `POST /items 201`, in order. */
async function logged(): Promise<string[]> {
  const requests: string[] = [];
  for (const line of (await server!.output()).split("\n")) {
    if (!line.startsWith("{")) continue;
    const entry = JSON.parse(line) as {
      method?: string;
      route?: string;
      status?: number;
    };
    if (entry.method === undefined) continue;
    requests.push(
      `${entry.method} ${entry.route ?? ""} ${String(entry.status)}`,
    );
  }
  return requests;
}

/** A directory on a folder of these types, so that a pull brings it no other test's files. */
async function follow(name: string, ...types: string[]): Promise<string> {
  const { item } = await cli.json<{ item: { id: string } }>([
    "folders",
    "create",
    "--title",
    name,
    "--query",
    JSON.stringify({ types }),
    "--defaults",
    JSON.stringify({ type: types[0] }),
  ]);
  const files = join(dir, `${name}-${randomUUID()}`);
  mkdirSync(files);
  await cli.json(["folders", "add", "--folder", item.id, "--yes", files]);
  return files;
}

/** Pushes the folder, and gives the requests the push sent, in order. */
async function push(files: string): Promise<string[]> {
  const before = (await logged()).length;
  const pushed = await cli.run(["--json", "folders", "push", files]);
  expect(pushed.code, pushed.stderr).toBe(0);
  const { drain } = JSON.parse(pushed.stdout) as {
    drain: { undelivered: number; verdicts: { verdict: string | null }[] };
  };
  expect(drain.undelivered).toBe(0);
  expect(drain.verdicts.filter((one) => one.verdict !== "accepted")).toEqual(
    [],
  );
  return (await logged()).slice(before);
}

const counted = (requests: string[]) => (named: string) =>
  requests.filter((request) => request === named).length;

it(
  "sends one request for each attachment of a first sync, and its creates and placements in pages",
  async () => {
    const files = await follow("attachments", "core.note", "core.file.image");
    mkdirSync(join(files, "Pictures"));
    for (let at = 0; at < 200; at += 1) {
      const name = `picture-${String(at)}.png`;
      const within = at % 3 === 1 ? join(files, "Pictures") : files;
      writeFileSync(join(within, name), randomBytes(64));
      if (at % 3 === 2)
        writeFileSync(
          join(files, `Note ${String(at)}.md`),
          `---\ntitle: Note ${String(at)}\n---\n![[${name}]]\n`,
        );
    }

    const sent = counted(await push(files));

    expect(sent("POST /blobs 201")).toBe(200);
    expect(sent("POST /items 201")).toBe(0);
    expect(sent("POST /edges 201")).toBe(0);
    expect(sent("GET /items/{id} 200")).toBeLessThan(10);
    // The notes, then the files; their placements and embeds.
    expect(sent("POST /items/bulk 200")).toBe(2);
    expect(sent("POST /edges/bulk 200")).toBeGreaterThan(0);

    const again = counted(await push(files));

    for (const write of [
      "POST /blobs 201",
      "POST /items 201",
      "POST /items/bulk 200",
      "POST /edges 201",
      "POST /edges/bulk 200",
    ])
      expect(again(write), write).toBe(0);
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "has the items and placements of a first sync's first five hundred attachments on the server before it uploads the rest",
  async () => {
    const files = await follow("rounds", "core.file");
    for (let at = 0; at < 560; at += 1)
      writeFileSync(join(files, `file-${String(at)}.bin`), randomBytes(64));

    const requests = await push(files);

    const upload = "POST /blobs 201";
    const uploading = requests.slice(0, requests.lastIndexOf(upload));
    const uploadsBefore = (named: string) =>
      uploading.flatMap((request, at) =>
        request === named ? [counted(requests.slice(0, at))(upload)] : [],
      );
    expect(counted(requests)(upload)).toBe(560);
    expect(uploadsBefore("POST /items/bulk 200")).toEqual([500]);
    expect(uploadsBefore("POST /edges/bulk 200")).toEqual([500]);
    expect(counted(requests)("POST /items 201")).toBe(0);
    expect(counted(requests)("POST /edges 201")).toBe(0);
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "pages a first sync past a file whose frontmatter nests as deep as only a request of its own may",
  async () => {
    const files = await follow("nested", "core.note");
    for (let at = 0; at < 300; at += 1)
      writeFileSync(
        join(files, `Note ${String(at)}.md`),
        `---\ntitle: Note ${String(at)}\n---\nBody ${String(at)}.\n`,
      );
    writeFileSync(
      join(files, "Nested.md"),
      `---\ntitle: Nested\ndeep: ${"[".repeat(61)}1${"]".repeat(61)}\n---\nBody.\n`,
    );

    const sent = counted(await push(files));

    // The witness: the server refused the page that held the nested file.
    expect(sent("POST /items/bulk 400")).toBeGreaterThan(0);
    expect(sent("POST /items/bulk 400")).toBeLessThanOrEqual(9);
    expect(sent("POST /items 201")).toBeLessThanOrEqual(2);
    expect(sent("POST /edges 201")).toBeLessThanOrEqual(2);
  },
  FRESH_SERVER_TIMEOUT_MS,
);
