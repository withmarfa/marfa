import { afterAll, afterEach, describe, expect, it } from "vitest";
import {
  closeSync,
  openSync,
  readdirSync,
  readFileSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import { join } from "node:path";
import { MarfaClient } from "../../client/api.js";
import { CliFolder } from "../../device/cli-adapter.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { DISK_ONLY } from "../../utils/own-blob-server.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { pollUntil } from "../../utils/wait.js";
import { requireBinary } from "./harness.js";
import { value } from "./server-restored.shared.js";

const servers: FreshServer[] = [];
let program: number | undefined;

afterEach(() => {
  if (program !== undefined) closeSync(program);
  program = undefined;
});
afterAll(async () => {
  for (const server of servers) await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

interface Held {
  id: string;
  body: string;
  version: number;
  copy: boolean;
}

/** Every text note the server holds, whether in the bin or not. */
async function notes(client: MarfaClient): Promise<Held[]> {
  const page = await client.listItems({ type: "core.note", limit: 100 });
  expect(page.ok, JSON.stringify(page.error)).toBe(true);
  const held: Held[] = [];
  for (const { id } of page.data.data) {
    const got = await client.getItem(id);
    expect(got.ok, JSON.stringify(got.error)).toBe(true);
    held.push({
      id,
      body: String((got.data.item.properties as { body?: unknown }).body),
      version: got.data.item.version,
      copy: got.data.metadata.tags.includes("conflicted-copy"),
    });
  }
  return held;
}

const keptNames = (dir: string): string[] =>
  readdirSync(dir).filter((name) => /^\.marfa-kept-.*\.tmp$/.test(name));

/**
 * A `.txt` note sent by a running watch, held open by a program, replaced by a pull of another writer's edit if `theirs` is set, and saved by the program once the pull has moved it aside.
 */
async function programSaves(
  name: string,
  theirs: string | undefined,
  signal: AbortSignal,
): Promise<{ client: MarfaClient; held: Held[]; id: string; dir: string }> {
  const binary = requireBinary();
  const root = tempFolder(`marfa-put-back-live-${name}-`);
  const dir = join(root, "Home");
  const server = await bootFreshServer(`put-back-live-${name}`, DISK_ONLY);
  servers.push(server);
  const client = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
  const made = await client.createFolder({
    title: "Home",
    query: { types: ["core.note"] },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const folder = new CliFolder(dir, {
    binary,
    url: server.apiUrl,
    key: server.workingKey,
    registry: join(root, "folders.json"),
  });
  // The directory exists before the folder is added, as `marfa folders add` expects.
  value(await folder.add(made.data.item.id));
  const path = join(dir, "Note.txt");
  writeFileSync(path, "as read\n");
  // Where a program holds the file open, a pull waits for it to close; where the device cannot tell whether one does, the pull moves the file aside, which is the path under test.
  const watch = folder.hold(["folders", "watch", dir], {
    MARFA_TEST_FAULT: "writers-unknown",
  });
  try {
    const sent = await pollUntil(
      "the watch to send the text note",
      async () => {
        const [first] = await notes(client);
        return first?.body === "as read\n" ? first : undefined;
      },
      signal,
    );
    // The watch has bound the file to the item and read its version before the program opens it.
    await pollUntil(
      "the watch to rest on the sent note",
      () => (readFileSync(path, "utf8") === "as read\n" ? true : undefined),
      signal,
    );
    program = openSync(path, "a");
    if (theirs !== undefined) {
      const edited = await client.updateItem(sent.id, {
        properties: { body: theirs },
        version: sent.version,
      });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
      await pollUntil(
        "the pull to move the file out for the program",
        () => (keptNames(dir).length === 1 ? true : undefined),
        signal,
      );
      expect(readFileSync(path, "utf8")).toBe(theirs);
    }
    writeSync(program, "the program's line\n");
    closeSync(program);
    program = undefined;
    const wanted = (held: Held[]): boolean =>
      held.some((item) => item.body.includes("the program's line"));
    const held = await pollUntil(
      "the watch to send what the program wrote",
      async () => {
        const listed = await notes(client);
        return wanted(listed) ? listed : undefined;
      },
      signal,
    );
    return { client, held, id: sent.id, dir };
  } finally {
    await watch.stop();
  }
}

describe("a .txt note a program writes to while a running folder watch pulls another writer's edit, against a real server", () => {
  it(
    "keeps the other writer's edit and the program's text, as a conflicted copy where both changed the note",
    async (context) => {
      const { held, id, dir } = await programSaves(
        "theirs",
        "their edit\n",
        context.signal,
      );
      const original = held.find((item) => item.id === id)!;
      // The put-back was an edit of the version the program read, not of the pulled one.
      expect(original.body, "the program's save replaced their edit").toBe(
        "their edit\n",
      );
      expect(original.copy).toBe(false);
      // The witness: the program's text reached the server, in the copy.
      const copies = held.filter((item) => item.copy);
      expect(copies.map((item) => item.body)).toEqual([
        "as read\nthe program's line\n",
      ]);
      // The device cannot tell here whether the program still writes, so it keeps the moved file, which still holds the program's text.
      const kept = keptNames(dir);
      expect(kept).toHaveLength(1);
      expect(readFileSync(join(dir, kept[0]!), "utf8")).toBe(
        "as read\nthe program's line\n",
      );
    },
    FRESH_SERVER_TIMEOUT_MS * 2,
  );

  it(
    "sends the program's save as a plain edit where no other writer changed the note",
    async (context) => {
      const { held, id, dir } = await programSaves(
        "alone",
        undefined,
        context.signal,
      );
      expect(held).toHaveLength(1);
      expect(held[0]).toMatchObject({
        id,
        body: "as read\nthe program's line\n",
        copy: false,
      });
      expect(held[0]!.version).toBe(2);
      expect(keptNames(dir)).toEqual([]);
    },
    FRESH_SERVER_TIMEOUT_MS * 2,
  );
});
