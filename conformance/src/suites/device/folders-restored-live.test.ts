import { afterAll, afterEach, beforeAll, expect, it } from "vitest";
import {
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { MarfaClient } from "../../client/api.js";
import type { ApiResponse, TestContext } from "../../client/types.js";
import { CliFolder } from "../../device/cli-adapter.js";
import { pastTheGrace } from "../../utils/core-waits.js";
import {
  cleanup,
  createTestContext,
  trackFolder,
  trackItem,
  trackKey,
} from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { requireBinary } from "./harness.js";
import { value } from "./server-restored.shared.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
const folders: string[] = [];
const bases: string[] = [];

beforeAll(async () => {
  ({ client, ctx, apiUrl, apiKey } = await createTestContext(
    "device",
    "folders-restored",
  ));
});
afterEach(() => {
  for (const base of bases.splice(0))
    rmSync(base, { recursive: true, force: true });
});
afterAll(async () => {
  // The directories made these items, so the context tracked none of them.
  for (const folder of folders)
    for (const edge of await placements(folder)) trackItem(ctx, edge.from_id);
  if (ctx) await cleanup(ctx);
});

function answered<T>(answer: ApiResponse<T>): T {
  expect(answer.ok, JSON.stringify(answer.error)).toBe(true);
  return answer.data;
}

// A tag of its own keeps each test's folder to its own notes.
const tagOf = (at: number) => `restored-${ctx.runId}-${at}`;
async function serverFolder(state?: ("active" | "archived")[]) {
  const tag = tagOf(folders.length);
  const { item } = answered(
    await client.createFolder({
      title: tag,
      query: {
        types: ["core.note"],
        filter: `tags contains "${tag}"`,
        ...(state === undefined ? {} : { state }),
      },
      defaults: { type: "core.note", tags: [tag] },
    }),
  );
  trackFolder(ctx, item.id);
  folders.push(item.id);
  return item.id;
}

function write(folder: CliFolder, path: string, text: string): void {
  mkdirSync(dirname(join(folder.dir, path)), { recursive: true });
  writeFileSync(join(folder.dir, path), text);
}

async function directory(
  id: string,
  files: Record<string, string> = {},
  key = apiKey,
): Promise<CliFolder> {
  const base = tempFolder("marfa-restored-");
  bases.push(base);
  const folder = new CliFolder(join(base, "folder"), {
    binary: requireBinary(),
    url: apiUrl,
    key,
    registry: join(base, "folders.json"),
  });
  mkdirSync(folder.dir);
  for (const [path, text] of Object.entries(files)) write(folder, path, text);
  value(await folder.add(id));
  value(await folder.push());
  return folder;
}

function filesOf({ dir }: CliFolder): Record<string, string> {
  return Object.fromEntries(
    readdirSync(dir, { recursive: true, encoding: "utf8" })
      .filter((path) => path.endsWith(".md"))
      .sort()
      .map((path) => [path, readFileSync(join(dir, path), "utf8")]),
  );
}

async function placements(folder: string) {
  return answered(
    await client.listItemBackrefs(folder, {
      edge_type: "in-folder",
      limit: 200,
    }),
  ).data;
}

async function placed(folder: string, path: string) {
  const edge = (await placements(folder)).find(
    (held) => held.properties?.path === path,
  );
  if (!edge) throw new Error(`${folder} places nothing at ${path}`);
  return edge;
}

const PATH = "Projects/Alpha/plan-v2.md";
const PLAN = "---\ntitle: Quarterly plan\n---\nThe plan.\n";

it("writes the file of a restored item at its earlier path on each directory", async () => {
  const folder = await serverFolder();
  const first = await directory(folder, { [PATH]: PLAN });
  const both = [first, await directory(folder)];
  const { id, from_id } = await placed(folder, PATH);

  answered(await client.deleteItem(from_id));
  for (const at of both) {
    value(await at.push());
    expect(filesOf(at)).toEqual({});
  }
  answered(await client.restoreItem(from_id));
  for (const at of both) {
    value(await at.push());
    expect(Object.keys(filesOf(at))).toEqual([PATH]);
  }
  expect((await placed(folder, PATH)).id).toBe(id);
});

it("writes a file the person deleted at its earlier path once its item is restored", async () => {
  const folder = await serverFolder();
  const first = await directory(folder, { [PATH]: PLAN });
  const second = await directory(folder);
  const id = (await placed(folder, PATH)).from_id;

  rmSync(join(first.dir, PATH));
  value(await first.push());
  await pastTheGrace();
  expect(value(await first.push()).scan.deleted).toBe(1);
  value(await second.push());
  expect(filesOf(second)).toEqual({});

  answered(await client.restoreItem(id));
  for (const at of [first, second]) {
    value(await at.push());
    expect(Object.keys(filesOf(at))).toEqual([PATH]);
  }
});

it("brings back a deleted file whose item changed elsewhere before the deletion reached the server, and says so", async () => {
  const folder = await serverFolder();
  const first = await directory(folder, { [PATH]: PLAN, "Gone.md": "Gone.\n" });
  const id = (await placed(folder, PATH)).from_id;
  const gone = (await placed(folder, "Gone.md")).from_id;
  rmSync(join(first.dir, PATH));
  rmSync(join(first.dir, "Gone.md"));
  value(await first.push());
  await pastTheGrace();
  const { item } = answered(await client.getItem(id));
  answered(
    await client.updateItem(id, {
      version: item.version,
      properties: { body: "Changed elsewhere.\n" },
    }),
  );

  const pushed = value(await first.push());
  // The witness: the other file's deletion stood.
  expect(pushed.scan).toMatchObject({ deleted: 1, trashed: ["Gone.md"] });
  expect(pushed.drain.flagged).toEqual([
    {
      path: PATH,
      flag: "not_trashed",
      item: id,
      reason:
        "its item changed elsewhere before the deletion reached the server, so the item was not trashed, and a pull writes the file again",
    },
  ]);
  const files = filesOf(first);
  expect(Object.keys(files)).toEqual([PATH]);
  expect(files[PATH]).toContain("Changed elsewhere.");
  expect(answered(await client.getItem(id)).item.state).toBe("active");
  expect((await client.getItem(gone)).status).toBe(404);

  // Nothing is left that would delete the item later.
  const again = value(await first.push());
  expect([again.scan.deleted, again.drain.answered]).toEqual([0, 0]);
  expect(value(await first.device().queue())).toEqual([]);
  expect(filesOf(first)).toEqual(files);
});

it("calls no item trashed whose deletion waits for a working credential, and trashes it once there is one", async () => {
  const minted = answered(
    await client.createKey({
      label: `${ctx.source}-revoked`,
      source: `${ctx.source}-revoked`,
      type_permissions: { "*": "write" },
      edge_permissions: { "*": "write" },
      metadata_permissions: { "*": "read" },
    }),
  );
  trackKey(ctx, minted.id);
  const folder = await serverFolder();
  const first = await directory(folder, { [PATH]: PLAN }, minted.key);
  const id = (await placed(folder, PATH)).from_id;
  rmSync(join(first.dir, PATH));
  value(await first.push());
  await pastTheGrace();
  expect((await client.revokeKey(minted.id)).ok).toBe(true);

  const pushed = value(await first.push());
  expect(pushed.exit).toBe(3);
  expect(pushed.scan).toMatchObject({ missing: 1, deleted: 0, trashed: [] });
  expect(pushed.drain.flagged).toEqual([
    {
      path: PATH,
      flag: "not_trashed",
      item: id,
      reason:
        "the deletion of its item waits until a working credential is kept, so the item was not trashed",
    },
  ]);
  expect(answered(await client.getItem(id)).item.state).toBe("active");

  const again = new CliFolder(first.dir, {
    binary: requireBinary(),
    url: apiUrl,
    key: apiKey,
    registry: join(dirname(first.dir), "folders.json"),
  });
  value(await again.push());
  expect((await client.getItem(id)).status).toBe(404);
});

it("writes the file of an item restored and then archived at its earlier path once the folder holds it again", async () => {
  const folder = await serverFolder(["active"]);
  const first = await directory(folder, { [PATH]: PLAN });
  const id = (await placed(folder, PATH)).from_id;

  answered(await client.deleteItem(id));
  value(await first.push());
  answered(await client.restoreItem(id));
  answered(await client.transitionItem(id, "archived"));
  value(await first.push());
  expect(filesOf(first)).toEqual({});

  answered(await client.transitionItem(id, "active"));
  value(await first.push());
  expect(Object.keys(filesOf(first))).toEqual([PATH]);
});

it("numbers a restored item's file beside the one that took its path, on each directory, whatever it heard", async () => {
  const folder = await serverFolder();
  const first = await directory(folder, { [PATH]: PLAN });
  const second = await directory(folder);
  const id = (await placed(folder, PATH)).from_id;

  answered(await client.deleteItem(id));
  value(await first.push());
  write(first, PATH, "Another plan.\n");
  value(await first.push());
  answered(await client.restoreItem(id));

  // The second heard none of it, still has the first file at the path, and is the first to see that both items want it.
  for (const at of [second, first, second]) value(await at.push());
  const files = filesOf(second);
  expect(Object.keys(files)).toEqual(["Projects/Alpha/plan-v2 (2).md", PATH]);
  expect(files[PATH]).toContain("Another plan.");
  expect(filesOf(first)).toEqual(files);
});

async function saveNote(
  at: CliFolder,
  folder: string,
  path: string,
  picture: string,
) {
  write(at, path, "![](image.png)\n");
  write(at, join(dirname(path), "image.png"), picture);
  value(await at.push());
  return placed(folder, path);
}

function picturesOf({ dir }: CliFolder, under: string): Record<string, string> {
  return Object.fromEntries(
    readdirSync(join(dir, under))
      .filter((name) => name.endsWith(".png"))
      .sort()
      .map((name) => [name, readFileSync(join(dir, under, name), "utf8")]),
  );
}

it("keeps a picture that took the path of one in the bin", async () => {
  const folder = await serverFolder();
  const first = await directory(folder);
  const lisbon = await saveNote(first, folder, "Trips/Lisbon.md", "the bridge");
  answered(await client.deleteItem(lisbon.from_id));
  value(await first.push());
  expect(picturesOf(first, "Trips")).toEqual({});
  await saveNote(first, folder, "Trips/Porto.md", "the river");

  answered(await client.restoreItem(lisbon.from_id));
  for (let push = 0; push < 2; push += 1) value(await first.push());
  expect(picturesOf(first, "Trips")).toEqual({
    "image (2).png": "the bridge",
    "image.png": "the river",
  });
});

it("gives a retitled note the plain name of an item in the bin", async () => {
  const folder = await serverFolder();
  const first = await directory(folder, {
    "Plan.md": "The plan.\n",
    "Draft.md": "The draft.\n",
  });
  const plan = (await placed(folder, "Plan.md")).from_id;
  const draft = (await placed(folder, "Draft.md")).from_id;
  const retitle = async (title: string) => {
    const { item } = answered(await client.getItem(draft));
    answered(
      await client.updateItem(draft, {
        version: item.version,
        properties: { title },
      }),
    );
    value(await first.push());
    return Object.keys(filesOf(first));
  };
  // The witness: the name is the other note's while its file is there.
  expect(await retitle("Plan")).toEqual(["Plan (2).md", "Plan.md"]);
  expect(await retitle("Draft")).toEqual(["Draft.md", "Plan.md"]);

  answered(await client.deleteItem(plan));
  value(await first.push());
  expect(await retitle("Plan")).toEqual(["Plan.md"]);
});

it("keeps each picture's name when the note of the one at the plain name is deleted and restored before a directory hears", async () => {
  const folder = await serverFolder();
  const first = await directory(folder);
  const lisbon = await saveNote(first, folder, "Trips/Lisbon.md", "the bridge");
  answered(await client.deleteItem(lisbon.from_id));
  value(await first.push());
  const porto = await saveNote(first, folder, "Trips/Porto.md", "the river");
  answered(await client.restoreItem(lisbon.from_id));
  for (let push = 0; push < 2; push += 1) value(await first.push());
  const pictures = { "image (2).png": "the bridge", "image.png": "the river" };
  expect(picturesOf(first, "Trips")).toEqual(pictures);

  answered(await client.deleteItem(porto.from_id));
  answered(await client.restoreItem(porto.from_id));
  for (let push = 0; push < 2; push += 1) value(await first.push());
  expect(picturesOf(first, "Trips")).toEqual(pictures);
});

it("follows the placement of a picture numbered beside the path its note names", async () => {
  const folder = await serverFolder();
  const first = await directory(folder);
  const lisbon = await saveNote(first, folder, "Trips/Lisbon.md", "the bridge");
  answered(await client.deleteItem(lisbon.from_id));
  value(await first.push());
  await saveNote(first, folder, "Trips/Porto.md", "the river");
  answered(await client.restoreItem(lisbon.from_id));
  for (let push = 0; push < 2; push += 1) value(await first.push());
  const { id, version } = await placed(folder, "Trips/image (2).png");
  answered(
    await client.updateEdge(id, {
      version,
      properties: { path: "Trips/image (3).png" },
    }),
  );
  value(await first.push());
  expect(picturesOf(first, "Trips")).toEqual({
    "image (3).png": "the bridge",
    "image.png": "the river",
  });
  expect((await placed(folder, "Trips/image (3).png")).id).toBe(id);
});

it("gives two pictures one pair of names on a directory that slept while the note of one was deleted and restored", async () => {
  const folder = await serverFolder();
  const first = await directory(folder);
  const lisbon = await saveNote(first, folder, "Trips/Lisbon.md", "the bridge");
  answered(await client.deleteItem(lisbon.from_id));
  value(await first.push());
  const porto = await saveNote(first, folder, "Trips/Porto.md", "the river");
  answered(await client.restoreItem(lisbon.from_id));
  for (let push = 0; push < 2; push += 1) value(await first.push());
  const second = await directory(folder);

  answered(await client.deleteItem(porto.from_id));
  for (let push = 0; push < 2; push += 1) value(await first.push());
  answered(await client.restoreItem(porto.from_id));
  for (let push = 0; push < 3; push += 1)
    for (const at of [first, second]) value(await at.push());
  const pictures = { "image (2).png": "the bridge", "image.png": "the river" };
  expect(picturesOf(first, "Trips")).toEqual(pictures);
  expect(picturesOf(second, "Trips")).toEqual(pictures);
});

it("keeps a note's reference on its own picture when the note is edited after another took the picture's name", async () => {
  const folder = await serverFolder();
  const first = await directory(folder);
  const lisbon = await saveNote(first, folder, "Trips/Lisbon.md", "the bridge");
  const bridge = await placed(folder, "Trips/image.png");
  answered(await client.deleteItem(lisbon.from_id));
  value(await first.push());
  const porto = await saveNote(first, folder, "Trips/Porto.md", "the river");
  const river = await placed(folder, "Trips/image.png");
  answered(await client.restoreItem(lisbon.from_id));
  for (let push = 0; push < 2; push += 1) value(await first.push());
  expect((await placed(folder, "Trips/image (2).png")).id).toBe(bridge.id);

  for (const path of ["Trips/Lisbon.md", "Trips/Porto.md"]) {
    const at = join(first.dir, path);
    writeFileSync(at, `${readFileSync(at, "utf8")}More words.\n`);
  }
  for (let push = 0; push < 2; push += 1) value(await first.push());
  for (const [note, picture] of [
    [lisbon, bridge],
    [porto, river],
  ] as const) {
    const { item } = answered(await client.getItem(note.from_id));
    expect(item.properties.body).toContain("![](image.png)\nMore words.");
    const { data } = answered(
      await client.listItemEdges(note.from_id, { edge_type: "references" }),
    );
    expect(data.map((edge) => edge.to_id)).toEqual([picture.from_id]);
  }
});

it("references a picture saved in place of one renamed with a number, and writes it on the other directory", async () => {
  const folder = await serverFolder();
  const first = await directory(folder);
  const second = await directory(folder);
  const note = await saveNote(first, folder, "Trips/Lisbon.md", "the bridge");
  const old = await placed(folder, "Trips/image.png");
  value(await second.push());

  const at = (path: string) => join(first.dir, path);
  renameSync(at("Trips/image.png"), at("Trips/image (2).png"));
  writeFileSync(at("Trips/image.png"), "the river");
  writeFileSync(
    at("Trips/Lisbon.md"),
    `${readFileSync(at("Trips/Lisbon.md"), "utf8")}More words.\n`,
  );
  for (const each of [first, second, first, second]) value(await each.push());

  const river = await placed(folder, "Trips/image.png");
  expect(river.from_id).not.toBe(old.from_id);
  const { data } = answered(
    await client.listItemEdges(note.from_id, { edge_type: "references" }),
  );
  expect(data.map((edge) => edge.to_id)).toContain(river.from_id);
  for (const { dir } of [first, second]) {
    expect(readFileSync(join(dir, "Trips/image.png"), "utf8")).toBe(
      "the river",
    );
  }
});
