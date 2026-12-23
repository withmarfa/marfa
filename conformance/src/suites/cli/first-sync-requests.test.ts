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

/** Each request the server has logged, as `POST /items 201`, with how often it came. */
async function requests(): Promise<Map<string, number>> {
  const counted = new Map<string, number>();
  for (const line of (await server!.output()).split("\n")) {
    if (!line.startsWith("{")) continue;
    const entry = JSON.parse(line) as {
      method?: string;
      route?: string;
      status?: number;
    };
    if (entry.method === undefined) continue;
    const named = `${entry.method} ${entry.route ?? ""} ${String(entry.status)}`;
    counted.set(named, (counted.get(named) ?? 0) + 1);
  }
  return counted;
}

async function follow(name: string): Promise<string> {
  const { item } = await cli.json<{ item: { id: string } }>([
    "folders",
    "create",
    "--title",
    name,
    "--query",
    JSON.stringify({ types: ["core.note", "core.file", "core.file.image"] }),
    "--defaults",
    JSON.stringify({ type: "core.note" }),
  ]);
  const files = join(dir, `${name}-${randomUUID()}`);
  mkdirSync(files);
  await cli.json(["folders", "add", "--folder", item.id, "--yes", files]);
  return files;
}

async function push(files: string): Promise<(named: string) => number> {
  const before = await requests();
  const pushed = await cli.run(["--json", "folders", "push", files]);
  expect(pushed.code, pushed.stderr).toBe(0);
  const { drain } = JSON.parse(pushed.stdout) as {
    drain: { undelivered: number; verdicts: { verdict: string | null }[] };
  };
  expect(drain.undelivered).toBe(0);
  expect(drain.verdicts.filter((one) => one.verdict !== "accepted")).toEqual(
    [],
  );
  const after = await requests();
  return (named) => (after.get(named) ?? 0) - (before.get(named) ?? 0);
}

it(
  "sends one request for each attachment of a first sync, and its creates and placements in pages",
  async () => {
    const files = await follow("attachments");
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

    const sent = await push(files);

    expect(sent("POST /blobs 201")).toBe(200);
    expect(sent("POST /items 201")).toBe(0);
    expect(sent("POST /edges 201")).toBe(0);
    expect(sent("GET /items/{id} 200")).toBeLessThan(10);
    // The notes, then the files; their placements and embeds.
    expect(sent("POST /items/bulk 200")).toBe(2);
    expect(sent("POST /edges/bulk 200")).toBeGreaterThan(0);

    const again = await push(files);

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
  "pages a first sync past a file whose frontmatter nests as deep as only a request of its own may",
  async () => {
    const files = await follow("nested");
    for (let at = 0; at < 300; at += 1)
      writeFileSync(
        join(files, `Note ${String(at)}.md`),
        `---\ntitle: Note ${String(at)}\n---\nBody ${String(at)}.\n`,
      );
    writeFileSync(
      join(files, "Nested.md"),
      `---\ntitle: Nested\ndeep: ${"[".repeat(61)}1${"]".repeat(61)}\n---\nBody.\n`,
    );

    const sent = await push(files);

    // The witness: the server refused the page that held the nested file.
    expect(sent("POST /items/bulk 400")).toBeGreaterThan(0);
    expect(sent("POST /items/bulk 400")).toBeLessThanOrEqual(9);
    expect(sent("POST /items 201")).toBeLessThanOrEqual(2);
    expect(sent("POST /edges 201")).toBeLessThanOrEqual(2);
  },
  FRESH_SERVER_TIMEOUT_MS,
);
