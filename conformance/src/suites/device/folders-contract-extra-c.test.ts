import { afterEach, describe, expect, it } from "vitest";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  linkSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { spawnSync } from "node:child_process";
import { dirname, join } from "node:path";
import {
  answers,
  copyItemEvent,
  copyReplay,
  edgeEvent,
  edgesPage,
  refusal,
  wireEdge,
  wireItem,
  writeAnswers,
  type WireEdgeOptions,
  type WireItemOptions,
} from "../../device/marfa-answers.js";
import type { SseFrame } from "../../device/scripted-server.js";
import type { FolderSettings } from "../../device/cli-adapter.js";
import { byteDifference } from "../../utils/bytes.js";
import {
  detachImage,
  detachImageAtCleanup,
  tempFolder,
} from "../../utils/temp-folder.js";
import { ON_MACOS } from "../../utils/platform.js";
import { onCaseSensitiveVolume } from "./folders.shared.js";
import {
  folderHarness,
  folderItem,
  hashOf,
  scriptBlob,
  type FolderHarness,
} from "./harness.js";

let folder: FolderHarness | undefined;
afterEach(async () => {
  delete process.env.MARFA_TEST_FAULT;
  await folder?.stop();
  folder = undefined;
});
const id = (n: number) =>
  `01a00000-0000-7000-8000-${String(n).padStart(12, "0")}`;
const note = (n: number, title: string, body = "body\n"): WireItemOptions => ({
  id: id(n),
  properties: { title, body },
});
const read = (name: string) => readFileSync(join(folder!.dir, name), "utf8");
const put = (name: string, text: string) => {
  mkdirSync(join(folder!.dir, name, ".."), { recursive: true });
  writeFileSync(join(folder!.dir, name), text);
};

async function seed(
  items: WireItemOptions[],
  edges: WireEdgeOptions[] = [],
  settings?: FolderSettings,
  paths: Record<string, string> = {},
) {
  const rows: Record<string, { item: WireItemOptions }[]> = {};
  for (const item of items)
    (rows[(item.type ?? "core.note").split(".").slice(0, 2).join(".")] ??=
      []).push({ item });
  const whole: Record<string, WireEdgeOptions[]> = {};
  for (const edge of edges)
    (whole[edge.edge_type ?? "references"] ??= []).push(edge);
  const frames: SseFrame[] = [];
  folder = await folderHarness("extra-c", {
    items: rows,
    edges: whole,
    settings,
    hydrate: false,
    events: [
      (request) =>
        copyReplay(
          String(frames.length + 1),
          frames.filter(
            (frame) =>
              Number(frame.id) > Number(request.headers["last-event-id"] ?? 0),
          ),
        ),
    ],
  });
  for (const [item, path] of Object.entries(paths))
    edges.push({
      id: id(800 + edges.length),
      from_id: item,
      to_id: folder.settings.id,
      edge_type: "in-folder",
      properties: { path },
    });
  const refresh = () => {
    for (const item of items) {
      const drawn: Record<string, { data: unknown[]; next_cursor: null }> = {};
      for (const edge of edges.filter((edge) => edge.from_id === item.id))
        (drawn[edge.edge_type ?? "references"] ??= {
          data: [],
          next_cursor: null,
        }).data.push(wireEdge(edge));
      item.edges = drawn;
    }
  };
  refresh();
  folder.server.copyAnswer("GET", /^\/items\/[^/]+$/, (request) => {
    const item = items.find((item) => request.pathname === `/items/${item.id}`);
    return item
      ? answers.updated(wireItem(item))
      : refusal(404, "item_not_found", "Item not found");
  });
  folder.server.copyAnswer("GET", /^\/items\/[^/]+\/edges$/, (request) =>
    edgesPage(
      edges
        .filter((edge) => edge.from_id === request.pathname.split("/")[2])
        .map(wireEdge),
    ),
  );
  folder.server.copyAnswer("GET", /^\/edges\/[^/]+$/, (request) => {
    const edge = edges.find((edge) => request.pathname === `/edges/${edge.id}`);
    return edge
      ? writeAnswers.edge(edge)
      : refusal(404, "edge_not_found", "Edge not found");
  });
  expect((await folder.folder.hydrate()).ok).toBe(true);
  return { frames, refresh };
}
async function queue() {
  const result = await folder!.folder.device().queue();
  expect(result.ok, JSON.stringify(result)).toBe(true);
  if (!result.ok) throw new Error(result.refusal.raw);
  return result.value;
}
async function scan() {
  const result = await folder!.folder.scan();
  expect(result.ok, JSON.stringify(result)).toBe(true);
  if (!result.ok) throw new Error(result.refusal.raw);
  return result.value;
}
async function pull() {
  const result = await folder!.folder.pull();
  expect(result.ok, JSON.stringify(result)).toBe(true);
  if (!result.ok) throw new Error(result.refusal.raw);
  return result.value;
}

describe("folder contract edge and identity boundaries", () => {
  it("keeps a shared edge's to item pinned until the last owning file releases it", async () => {
    const target = { ...note(3, "Target"), type: "core.bookmark" };
    await seed(
      [note(1, "One"), note(2, "Two"), target],
      [
        {
          id: id(101),
          from_id: id(1),
          to_id: id(3),
          edge_type: "references",
        },
        {
          id: id(102),
          from_id: id(2),
          to_id: id(3),
          edge_type: "references",
        },
      ],
    );
    await pull();
    const pinned = async () => {
      const status = await folder!.folder.device().status();
      return status.ok ? status.value.pinned : [];
    };
    expect(await pinned()).toContain(id(3));
    for (const name of ["One.md", "Two.md"]) {
      put(
        name,
        read(name).replace(/references:\n {2}- "\[\[Target\]\]"\n/, ""),
      );
      await scan();
      await pull();
      expect(await pinned()).toEqual(
        name === "One.md"
          ? expect.arrayContaining([id(3)])
          : expect.not.arrayContaining([id(3)]),
      );
    }
    expect(
      (await queue())
        .filter((write) => write.kind === "delete_edge")
        .map((write) => write.edge_id)
        .sort(),
    ).toEqual([id(101), id(102)]);
  });

  it("writes no line for a binary edge writer with no reverse name", async () => {
    const bytes = Buffer.from("image bytes\n");
    await seed(
      [
        note(1, "Host"),
        note(2, "Witness"),
        {
          id: id(3),
          type: "core.file",
          properties: { title: "photo.png", blob_ref: hashOf(bytes) },
        },
      ],
      [
        {
          id: id(101),
          from_id: id(3),
          to_id: id(1),
          edge_type: "references",
        },
        {
          id: id(102),
          from_id: id(2),
          to_id: id(1),
          edge_type: "references",
        },
      ],
      { query: { types: ["core.note", "core.file"] } },
    );
    scriptBlob(folder!.server, bytes);
    await pull();
    expect(read("Witness.md")).toContain('"[[Host]]"');
    expect(read("Host.md")).not.toContain("references:");
    expect(readFileSync(join(folder!.dir, "photo.png"))).toEqual(bytes);
  });

  it("resolves decorated IDs, frontmatter headings and equivalent names to one target", async () => {
    await seed([note(1, "Café")]);
    await pull();
    for (const [name, target] of [
      ["Alias", `${id(1)}|Shown`],
      ["Heading", `${id(1)}#Part`],
      ["Title", "Café#Part"],
    ])
      put(`${name}.md`, `---\nreferences: "[[${target}]]"\n---\nbody\n`);
    put(
      "Variants.md",
      `---\nreferences:\n  - "[[café]]"\n  - "[[CAFÉ]]"\n  - "[[${id(1)}]]"\n---\nbody\n`,
    );
    folder!.server.answer(
      "POST",
      "/items",
      refusal(503, "service_unavailable", "At rest"),
    );
    folder!.server.answer(
      "POST",
      "/edges",
      refusal(503, "service_unavailable", "At rest"),
    );
    const pushed = await folder!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.scan.flagged).toEqual([]);
    const references = (await queue()).filter(
      (write) => write.kind === "create_edge" && write.to_id === id(1),
    );
    expect(references).toHaveLength(4);
    expect(read("Title.md")).toContain('"[[Café#Part]]"');
    expect(read("Alias.md")).toContain(`"[[${id(1)}|Shown]]"`);
  });

  it("leaves an invalid bare edge line untouched while a valid link queues its edge", async () => {
    await seed([note(1, "Target")]);
    await pull();
    put("Bare.md", "---\nreferences: Target\n---\nbody\n");
    put("Valid.md", `---\nreferences: "[[${id(1)}]]"\n---\nbody\n`);
    const before = read("Bare.md");
    const report = await scan();
    expect(report.flagged.map((entry) => [entry.path, entry.flag])).toEqual([
      ["Bare.md", "edges"],
    ]);
    expect(read("Bare.md")).toBe(before);
    expect(
      (await queue()).filter(
        (write) => write.kind === "create_edge" && write.to_id === id(1),
      ),
    ).toHaveLength(1);
  });

  it("resolves a held line when its trashed to item is restored", async () => {
    const target = { ...note(1, "Target"), state: "trashed" };
    const { frames } = await seed([target]);
    put("Host.md", `---\nreferences: "[[${id(1)}]]"\n---\nbody\n`);
    const before = read("Host.md");
    expect((await scan()).flagged.map((entry) => entry.flag)).toContain(
      "edges",
    );
    expect(
      (await queue()).filter(
        (write) => write.kind === "create_edge" && write.to_id === id(1),
      ),
    ).toEqual([]);
    target.state = "active";
    target.version = 2;
    frames.push(copyItemEvent("2", "item.restored", wireItem(target)));
    expect((await folder!.folder.device().catchUp()).ok).toBe(true);
    expect((await scan()).flagged).toEqual([]);
    expect(
      (await queue()).filter(
        (write) => write.kind === "create_edge" && write.to_id === id(1),
      ),
    ).toHaveLength(1);
    expect(read("Host.md")).toBe(before);
  });

  it("ignores a body link to its own item while linking another item", async () => {
    await seed([note(1, "Self"), note(2, "Other")]);
    await pull();
    put(
      "Self.md",
      read("Self.md").replace("body\n", `[[${id(1)}]] [[${id(2)}]]\n`),
    );
    const report = await scan();
    expect(report.flagged).toEqual([]);
    const links = (await queue()).filter(
      (write) => write.kind === "create_edge" && write.item_id === id(1),
    );
    expect(links.map((write) => write.to_id)).toEqual([
      folder!.settings.id,
      id(2),
    ]);
  });

  it("uses path order when copied IDs have the same birth time and no binding", async () => {
    await seed([note(1, "Original")]);
    const body = `---\nmarfa_id: ${id(1)}\n---\nbody\n`;
    put("z.md", body);
    linkSync(join(folder!.dir, "z.md"), join(folder!.dir, "a.md"));
    expect(statSync(join(folder!.dir, "z.md")).birthtimeMs).toBe(
      statSync(join(folder!.dir, "a.md")).birthtimeMs,
    );
    const report = await scan();
    expect(report.created).toBe(1);
    const status = await folder!.folder.status();
    expect(
      status.ok &&
        status.value.files.find((file) => file.path === "a.md")?.item_id,
    ).toBe(id(1));
    expect(
      status.ok &&
        status.value.files.find((file) => file.path === "z.md")?.item_id,
    ).not.toBe(id(1));
  });

  it("keeps a copied file's own binding after it moves while its old ID has a keeper", async () => {
    await seed([note(1, "Original")]);
    await pull();
    copyFileSync(
      join(folder!.dir, "Original.md"),
      join(folder!.dir, "Copy.md"),
    );
    expect((await scan()).created).toBe(1);
    const first = await folder!.folder.status();
    if (!first.ok) throw new Error(first.refusal.raw);
    const copy = first.value.files.find(
      (file) => file.path === "Copy.md",
    )!.item_id;
    expect(copy).not.toBe(id(1));
    renameSync(join(folder!.dir, "Copy.md"), join(folder!.dir, "Moved.md"));
    const next = await scan();
    expect(next.created).toBe(0);
    const status = await folder!.folder.status();
    expect(
      status.ok &&
        status.value.files.find((file) => file.path === "Moved.md")?.item_id,
    ).toBe(copy);
  });

  it("keeps the old path's replacement as the item after a copy-and-delete move", async () => {
    await seed([note(1, "Original")]);
    await pull();
    copyFileSync(
      join(folder!.dir, "Original.md"),
      join(folder!.dir, "Moved.md"),
    );
    rmSync(join(folder!.dir, "Original.md"));
    put("Original.md", "replacement body\n");
    expect((await scan()).created).toBe(1);
    const status = await folder!.folder.status();
    expect(
      status.ok &&
        status.value.files.find((file) => file.path === "Original.md")?.item_id,
    ).toBe(id(1));
    expect(
      status.ok &&
        status.value.files.find((file) => file.path === "Moved.md")?.item_id,
    ).not.toBe(id(1));
  });

  it("holds a raw file with different bytes at an unbound placement to be judged against that item, never as a new item", async () => {
    await seed([note(1, "Held"), note(2, "Witness")], [], undefined, {
      [id(1)]: "Held.txt",
      [id(2)]: "Witness.txt",
    });
    put("Held.txt", "different\n");
    put("Witness.txt", "body\n");
    const scanned = await scan();
    expect(scanned.created, "the file became a new item").toBe(0);
    const status = await folder!.folder.status();
    expect(
      status.ok &&
        status.value.files.find((file) => file.path === "Witness.txt")?.item_id,
    ).toBe(id(2));
    expect(
      status.ok &&
        status.value.files.find((file) => file.path === "Held.txt")?.item_id,
    ).toBe(id(1));
    expect(
      (await queue()).filter((write) => write.kind === "create_item"),
    ).toEqual([]);
    expect((await pull()).written, "the item was written over the file").toBe(
      0,
    );
    expect(read("Held.txt")).toBe("different\n");
  });
});

describe("folder placement and file publication boundaries", () => {
  it("orders equal-time placement collisions by edge ID", async () => {
    const edges: WireEdgeOptions[] = [];
    await seed([note(1, "First"), note(2, "Second")], edges, undefined, {
      [id(2)]: "Shared.md",
      [id(1)]: "Shared.md",
    });
    const report = await pull();
    expect([report.written, report.beside]).toEqual([2, 1]);
    expect(read("Shared.md")).toContain(`marfa_id: ${id(2)}`);
    expect(read("Shared (2).md")).toContain(`marfa_id: ${id(1)}`);
  });

  it("keeps an unplaced file at its checked-out path instead of its title", async () => {
    await seed([note(1, "Title")]);
    put("Kept.md", `---\nmarfa_id: ${id(1)}\ntitle: Title\n---\nbody\n`);
    await scan();
    const placements = (await queue()).filter(
      (write) =>
        write.kind === "create_edge" && write.to_id === folder!.settings.id,
    );
    expect(placements).toHaveLength(1);
    expect((await folder!.folder.device().withdraw(placements[0].id)).ok).toBe(
      true,
    );
    const report = await pull();
    expect(report.unwritten).toBe(0);
    expect(read("Kept.md")).toContain(id(1));
    expect(existsSync(join(folder!.dir, "Title.md"))).toBe(false);
  });

  it("leaves both files intact when their remote placements swap", async () => {
    const edges: WireEdgeOptions[] = [];
    const { frames } = await seed(
      [note(1, "One"), note(2, "Two")],
      edges,
      undefined,
      { [id(1)]: "One.md", [id(2)]: "Two.md" },
    );
    await pull();
    const before = [read("One.md"), read("Two.md")];
    for (const [at, path] of ["Two.md", "One.md"].entries())
      frames.push(
        edgeEvent(
          String(at + 2),
          "edge.updated",
          wireEdge({ ...edges[at], version: 2, properties: { path } }),
        ),
      );
    expect((await folder!.folder.device().catchUp()).ok).toBe(true);
    const report = await pull();
    expect(report.unwritten).toBe(2);
    expect(report.flagged.map((entry) => entry.item).sort()).toEqual([
      id(1),
      id(2),
    ]);
    expect([read("One.md"), read("Two.md")]).toEqual(before);
  });

  it("keeps the moved file whole when writing it at its new placement fails, and leaves emptied directories after success", async () => {
    const edges: WireEdgeOptions[] = [];
    const { frames } = await seed([note(1, "Moved")], edges, undefined, {
      [id(1)]: "Old/Moved.md",
    });
    await pull();
    const before = read("Old/Moved.md");
    const identity = statSync(join(folder!.dir, "Old/Moved.md")).ino;
    frames.push(
      edgeEvent(
        "2",
        "edge.updated",
        wireEdge({
          ...edges[0],
          version: 2,
          properties: { path: "New/Moved.md" },
        }),
      ),
      copyItemEvent(
        "3",
        "item.updated",
        wireItem({
          ...note(1, "Moved"),
          version: 2,
          properties: { title: "Moved", body: "changed\n" },
        }),
      ),
    );
    expect((await folder!.folder.device().catchUp()).ok).toBe(true);
    process.env.MARFA_TEST_FAULT = "sync-failure=Moved.md";
    const failed = await pull();
    delete process.env.MARFA_TEST_FAULT;
    expect(failed.unwritten).toBe(1);
    expect(read("New/Moved.md")).toBe(before);
    expect(statSync(join(folder!.dir, "New/Moved.md")).ino).toBe(identity);
    expect(existsSync(join(folder!.dir, "Old/Moved.md"))).toBe(false);
    expect(failed.moved).toBe(1);
    const success = await pull();
    expect(success.rewritten).toBe(1);
    expect(read("New/Moved.md")).toContain(id(1));
    expect(read("New/Moved.md")).toContain("changed");
    expect(existsSync(join(folder!.dir, "Old/Moved.md"))).toBe(false);
    expect(statSync(join(folder!.dir, "Old")).isDirectory()).toBe(true);
  });

  it("preserves a replaced file's permission bits", async () => {
    const row = note(1, "Mode");
    const { frames } = await seed([row]);
    await pull();
    chmodSync(join(folder!.dir, "Mode.md"), 0o600);
    frames.push(
      copyItemEvent(
        "2",
        "item.updated",
        wireItem({
          ...row,
          version: 2,
          properties: { title: "Mode", body: "changed\n" },
        }),
      ),
    );
    expect((await folder!.folder.device().catchUp()).ok).toBe(true);
    expect((await pull()).rewritten).toBe(1);
    expect(read("Mode.md")).toContain("changed");
    expect(statSync(join(folder!.dir, "Mode.md")).mode & 0o777).toBe(0o600);
  });

  it("retains temporary files owned by a live process while cleaning an abandoned one", async () => {
    await seed([note(1, "Witness")]);
    await pull();
    const live = `.marfa-${String(process.pid)}-1.tmp`;
    const dead = ".marfa-2147483647-1.tmp";
    put(live, "live bytes\n");
    put(dead, "abandoned bytes\n");
    const report = await scan();
    expect(report.created).toBe(0);
    expect(read(live)).toBe("live bytes\n");
    expect(existsSync(join(folder!.dir, dead))).toBe(false);
  });

  it("fails an unsupported no-replace publication safely and succeeds once it is available", async () => {
    await seed([note(1, "Blocked"), note(2, "Witness")]);
    process.env.MARFA_TEST_FAULT = "rename-new-unsupported=Blocked.md";
    const failed = await pull();
    delete process.env.MARFA_TEST_FAULT;
    expect([failed.unwritten, failed.written]).toEqual([1, 1]);
    expect(failed.flagged.map((entry) => [entry.path, entry.flag])).toEqual([
      ["Blocked.md", "unwritten"],
    ]);
    expect(existsSync(join(folder!.dir, "Blocked.md"))).toBe(false);
    expect(read("Witness.md")).toContain(id(2));
    expect(
      readdirSync(folder!.dir).filter(
        (name) => name.startsWith(".marfa-") && name.endsWith(".tmp"),
      ),
    ).toEqual([]);
    const scanned = await scan();
    expect([scanned.created, scanned.updated, scanned.deleted]).toEqual([
      0, 0, 0,
    ]);
    expect((await pull()).written).toBe(1);
    expect(read("Blocked.md")).toContain(id(1));
    expect((await scan()).created).toBe(0);
  });
});

describe("body links and attachment presentation", () => {
  it("ignores embeds in list fences and indented code while reading a normal list paragraph", async () => {
    const bytes = Buffer.from("image\n");
    const names = ["live.png", "fenced.png", "indented.png", "quoted.png"];
    await seed(
      [
        note(1, "Host"),
        ...names.map((title, at): WireItemOptions => ({
          id: id(at + 2),
          type: "core.file",
          properties: { title, blob_ref: hashOf(bytes) },
        })),
      ],
      [],
      { query: { types: ["core.note", "core.file"] } },
    );
    scriptBlob(folder!.server, bytes);
    await pull();
    const body =
      "- ordinary ![](live.png)\n\n- list code:\n\n  ```\n  ![](fenced.png)\n  ```\n\nOutside the list.\n\n    ![](indented.png)\n\n> ```\n> ![](quoted.png)\n> ```\n";
    put("Host.md", read("Host.md").replace("body\n", body));
    expect((await scan()).embeds).toEqual([]);
    const files = names.map((_, at) => id(at + 2));
    const referenced = (await queue()).filter(
      (write) =>
        write.kind === "create_edge" &&
        write.item_id === id(1) &&
        files.includes(String(write.to_id)),
    );
    expect(referenced.map((write) => write.to_id)).toEqual([id(2)]);
  });

  it("keeps an attachment line for a file the query holds when the host body also embeds it", async () => {
    const bytes = Buffer.from("image\n");
    const image: WireItemOptions = {
      id: id(2),
      type: "core.file",
      properties: { title: "pic.png", blob_ref: hashOf(bytes) },
    };
    const host = note(1, "Host", "![](pic.png)\n");
    const { frames } = await seed(
      [host, image],
      [
        {
          id: id(101),
          from_id: id(2),
          to_id: id(1),
          edge_type: "attached-to",
        },
        {
          id: id(102),
          from_id: id(1),
          to_id: id(2),
          edge_type: "references",
        },
      ],
      { query: { types: ["core.note", "core.file"] } },
    );
    scriptBlob(folder!.server, bytes);
    await pull();
    expect(read("Host.md")).toContain('has-attachment:\n  - "[[pic.png]]"');
    await scan();
    frames.push(
      copyItemEvent(
        "2",
        "item.updated",
        wireItem({
          ...host,
          version: 2,
          properties: { ...host.properties, body: "![](pic.png)\nchanged\n" },
        }),
      ),
    );
    expect((await folder!.folder.device().catchUp()).ok).toBe(true);
    await pull();
    expect(read("Host.md")).toContain("changed");
    expect(read("Host.md")).toContain('has-attachment:\n  - "[[pic.png]]"');
    expect(
      (await queue()).filter(
        (write) =>
          (write.kind === "delete_edge" &&
            [id(101), id(102)].includes(String(write.edge_id))) ||
          (write.kind === "create_edge" &&
            ["attached-to", "references"].includes(
              String((write.body as { edge_type?: unknown } | null)?.edge_type),
            )),
      ),
    ).toEqual([]);
  });
});

describe("folder credential and upload boundaries", () => {
  it("accepts a non-key credential when the current-key door answers forbidden", async () => {
    folder = await folderHarness("extra-c-not-key", {
      key: [refusal(403, "forbidden", "The credential is not an API key")],
      hydrate: false,
    });
    expect(
      folder.server.requests.filter(
        (request) => request.pathname === "/keys/current",
      ),
    ).toHaveLength(1);
    expect(existsSync(join(folder.dir, ".marfa"))).toBe(true);
  });

  it("sends an embedded file to the server for its upload limit decision", async () => {
    const bytes = Buffer.alloc(1024 * 1024, 0x61);
    await seed([note(1, "Host", "![](large.bin)\n")], [], undefined, {
      [id(1)]: "Host.md",
    });
    await pull();
    writeFileSync(join(folder!.dir, "large.bin"), bytes);
    folder!.server.answer(
      "POST",
      "/blobs",
      refusal(413, "request_too_large", "Upload exceeds this server's limit"),
    );
    const pushed = await folder!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    const uploads = folder!.server.requests.filter(
      (request) => request.pathname === "/blobs" && request.method === "POST",
    );
    expect(uploads).toHaveLength(1);
    expect(byteDifference(uploads[0].raw, bytes)).toBeNull();
    expect(
      pushed.value.drain.verdicts.some(
        (verdict) => verdict.verdict === "refused",
      ),
    ).toBe(true);
    expect(
      byteDifference(readFileSync(join(folder!.dir, "large.bin")), bytes),
    ).toBeNull();
  });
});

describe("folder catalog refresh boundaries", () => {
  it("reads the edge catalog at add, hydration and catch-up", async () => {
    folder = await folderHarness("extra-c-catalog", { hydrate: false });
    const reads = () =>
      folder!.server.requests.filter(
        (request) => request.pathname === "/edge-types",
      ).length;
    const added = reads();
    expect(added).toBeGreaterThan(0);
    expect((await folder.folder.hydrate()).ok).toBe(true);
    const hydrated = reads();
    expect(hydrated).toBeGreaterThan(added);
    expect((await folder.folder.device().catchUp()).ok).toBe(true);
    expect(reads()).toBeGreaterThan(hydrated);
  });
});

describe("binary placement identity", () => {
  it("takes back a binary file by its bytes without sending its permission, and sends a permission changed after", async () => {
    const bytes = Buffer.from("#!/bin/sh\necho run\n");
    await seed(
      [
        {
          id: id(1),
          type: "core.file",
          properties: {
            title: "run.bin",
            blob_ref: hashOf(bytes),
            mime_type: "application/octet-stream",
          },
        },
      ],
      [],
      { query: { types: ["core.file"] } },
      { [id(1)]: "run.bin" },
    );
    writeFileSync(join(folder!.dir, "run.bin"), bytes);
    chmodSync(join(folder!.dir, "run.bin"), 0o755);
    const sentPermissions = async () =>
      (await queue())
        .filter((write) => write.kind === "update_item")
        .map(
          (write) =>
            (write.body as { properties?: Record<string, unknown> }).properties
              ?.executable,
        );
    expect((await scan()).created).toBe(0);
    expect(
      await sentPermissions(),
      "the file's permission went with no record",
    ).toEqual([]);
    await scan();
    expect(await sentPermissions()).toEqual([]);
    // The witness: a permission the person changes once the file is bound is sent.
    chmodSync(join(folder!.dir, "run.bin"), 0o644);
    await scan();
    chmodSync(join(folder!.dir, "run.bin"), 0o755);
    await scan();
    expect(await sentPermissions()).toEqual([true]);
  });

  it("holds a binary file with different bytes at an unbound placement to be judged against that item, never as a new item", async () => {
    const bytes = Buffer.from("expected bytes\n");
    const items = [1, 2].map((number): WireItemOptions => ({
      id: id(number),
      type: "core.file",
      properties: {
        title: `File${String(number)}.bin`,
        blob_ref: hashOf(bytes),
      },
    }));
    await seed(
      items,
      [],
      { query: { types: ["core.file"] } },
      { [id(1)]: "Different.bin", [id(2)]: "Witness.bin" },
    );
    put("Different.bin", "different bytes\n");
    writeFileSync(join(folder!.dir, "Witness.bin"), bytes);
    expect((await scan()).created, "the file became a new item").toBe(0);
    const status = await folder!.folder.status();
    expect(
      status.ok &&
        status.value.files.find((file) => file.path === "Witness.bin")?.item_id,
    ).toBe(id(2));
    expect(
      status.ok &&
        status.value.files.find((file) => file.path === "Different.bin")
          ?.item_id,
    ).toBe(id(1));
    expect(
      (await queue()).filter((write) => write.kind === "create_item"),
    ).toEqual([]);
    expect(read("Different.bin")).toBe("different bytes\n");
  });
});

describe("files moved out of their path", () => {
  const moved = () =>
    readdirSync(folder!.dir).filter((name) => name.startsWith(".marfa-"));
  const changed = (row: WireItemOptions, at: string) =>
    copyItemEvent(
      at,
      "item.updated",
      wireItem({
        ...row,
        version: 2,
        properties: { ...row.properties, body: "changed elsewhere\n" },
      }),
    );
  async function changedElsewhere(
    rows: WireItemOptions[],
    paths: Record<string, string> = {},
  ) {
    const { frames } = await seed(rows, [], undefined, paths);
    await pull();
    rows.forEach((row, at) => frames.push(changed(row, String(at + 2))));
    const caught = await folder!.folder.device().catchUp();
    expect(caught.ok && caught.value.applied).toBe(rows.length);
  }

  it("keeps and reports a file under a name kept for a file moved out of its path, while cleaning an abandoned one", async () => {
    await seed([note(1, "Witness")]);
    await pull();
    const kept = ".marfa-kept-0123456789abcdef0123456789abcdef.tmp";
    const ended = spawnSync("true").pid;
    const abandoned = `.marfa-${String(ended)}-1.tmp`;
    put(kept, "a person's save\n");
    put(abandoned, "abandoned bytes\n");
    for (let pass = 0; pass < 2; pass += 1) {
      const report = await scan();
      expect(report.created).toBe(0);
      expect(
        report.flagged.map((file) => [file.path, file.flag]),
        "a file moved out of its path was not reported for the person to check",
      ).toEqual([[kept, "kept"]]);
      expect(read(kept)).toBe("a person's save\n");
      // The witness: the scan cleans up the abandoned one beside it.
      expect(existsSync(join(folder!.dir, abandoned))).toBe(false);
    }
  });

  it("keeps a second save made as the first goes back beside the file, and reports it", async () => {
    await changedElsewhere([note(1, "Kept", "as it was\n")]);
    process.env.MARFA_TEST_FAULT =
      "save-after-last-look=Kept.md,save-during-put-back=Kept.md";
    const pulled = await pull();
    delete process.env.MARFA_TEST_FAULT;
    expect([pulled.rewritten, pulled.unwritten]).toEqual([0, 1]);
    expect(read("Kept.md")).toContain("as it was\nsaved after the last look\n");
    expect(read("Kept (2).md")).toContain("saved again\n");
    expect(pulled.flagged.map((file) => [file.path, file.flag])).toContainEqual(
      ["Kept (2).md", "kept"],
    );
    expect(moved()).toEqual([]);
  });

  it("still reports a second save it kept in a pull that a rate limit then ended, once the command has waited and finished", async () => {
    const bytes = Buffer.from("bytes the pull fetches\n");
    const kept = note(1, "Kept", "as it was\n");
    const { frames } = await seed([kept], [], {
      query: { types: ["core.note", "core.file"] },
    });
    await pull();
    frames.push(
      changed(kept, "2"),
      copyItemEvent(
        "3",
        "item.created",
        wireItem({
          id: id(2),
          type: "core.file",
          properties: {
            title: "late.bin",
            blob_ref: hashOf(bytes),
            mime_type: "application/octet-stream",
          },
        }),
      ),
    );
    let asked = 0;
    scriptBlob(folder!.server, bytes, bytes, () => {
      asked += 1;
      return asked === 1 ? answers.rateLimited(1) : undefined;
    });
    const caught = await folder!.folder.device().catchUp();
    expect(caught.ok && caught.value.applied).toBe(2);
    process.env.MARFA_TEST_FAULT =
      "save-after-last-look=Kept.md,save-during-put-back=Kept.md";
    const pulled = await pull();
    delete process.env.MARFA_TEST_FAULT;

    expect(asked, "no pull was limited").toBe(2);
    expect(existsSync(join(folder!.dir, "late.bin"))).toBe(true);
    expect(read("Kept (2).md")).toContain("saved again\n");
    const flagged = pulled.flagged.map((file) => [file.path, file.flag]);
    expect(flagged).toContainEqual(["Kept (2).md", "kept"]);
    // How a file stood when the first pull ended is not told: it is written since.
    expect(flagged.map(([path]) => path)).not.toContain("late.bin");
  });

  it("keeps a second save under its kept name where no numbered name beside the file is free, and reports it", async () => {
    await changedElsewhere([note(1, "Kept", "as it was\n")]);
    // Directories take every number a save could be moved to, and a pull reads none of them as a file.
    for (let n = 2; n <= 10_001; n += 1) {
      mkdirSync(join(folder!.dir, `Kept (${String(n)}).md`));
    }
    process.env.MARFA_TEST_FAULT =
      "save-after-last-look=Kept.md,save-during-put-back=Kept.md";
    const pulled = await pull();
    delete process.env.MARFA_TEST_FAULT;
    expect(read("Kept.md")).toContain("as it was\nsaved after the last look\n");
    const kept = moved();
    expect(kept).toHaveLength(1);
    expect(kept[0]).toMatch(/^\.marfa-kept-.+\.tmp$/);
    expect(read(kept[0]!)).toContain("saved again\n");
    expect(pulled.flagged.map((file) => [file.path, file.flag])).toContainEqual(
      [kept[0], "kept"],
    );
  });

  it("puts a save back when a pull is cut off after moving it out of its path", async () => {
    await changedElsewhere([note(1, "Kept", "as it was\n")]);
    process.env.MARFA_TEST_FAULT =
      "save-after-last-look=Kept.md,crash-after-exchange=Kept.md";
    await expect(folder!.folder.pull()).rejects.toThrow(/could not be run/);
    delete process.env.MARFA_TEST_FAULT;
    expect(
      moved(),
      "the cut-off pull moved nothing out of the path, so nothing below is about settling it",
    ).toHaveLength(1);
    expect(read("Kept.md")).toContain("changed elsewhere");
    await scan();
    expect(
      read("Kept.md"),
      "a save moved out of its path by a pull that was cut off was not put back",
    ).toContain("as it was\nsaved after the last look\n");
    expect(moved()).toEqual([]);
  });

  it("leaves a file made at the path while a volume with no exchange has the old file moved aside", async () => {
    await changedElsewhere([
      note(1, "Kept", "as it was\n"),
      note(2, "Witness", "as it was\n"),
    ]);
    process.env.MARFA_TEST_FAULT =
      "rename-exchange-unsupported,create-in-the-gap=Kept.md";
    const pulled = await pull();
    delete process.env.MARFA_TEST_FAULT;
    expect([pulled.rewritten, pulled.unwritten]).toEqual([1, 1]);
    expect(read("Kept.md")).toBe("appeared meanwhile\n");
    // The witness: with no exchange, a file nothing appears at is written.
    expect(read("Witness.md")).toContain("changed elsewhere");
    expect(moved()).toEqual([]);
  });

  it("leaves a file unwritten where the volume can neither exchange names nor rename without replacing", async () => {
    await changedElsewhere([
      note(1, "Kept", "as it was\n"),
      note(2, "Witness", "as it was\n"),
    ]);
    const before = read("Kept.md");
    process.env.MARFA_TEST_FAULT =
      "rename-exchange-unsupported=Kept.md,rename-new-unsupported=Kept.md";
    const pulled = await pull();
    delete process.env.MARFA_TEST_FAULT;
    expect([pulled.rewritten, pulled.unwritten]).toEqual([1, 1]);
    expect(read("Kept.md")).toBe(before);
    expect(read("Witness.md")).toContain("changed elsewhere");
    expect(moved()).toEqual([]);
    expect((await pull()).rewritten).toBe(1);
    expect(read("Kept.md")).toContain("changed elsewhere");
  });

  const movedIn = (dir: string) =>
    readdirSync(join(folder!.dir, dir)).filter((name) =>
      name.startsWith(".marfa-"),
    );
  async function cutOffInProjects(
    fault = "save-after-last-look=Kept.md,crash-after-exchange=Kept.md",
  ) {
    await changedElsewhere([note(1, "Kept", "as it was\n")], {
      [id(1)]: "Projects/Kept.md",
    });
    process.env.MARFA_TEST_FAULT = fault;
    await expect(folder!.folder.pull()).rejects.toThrow(/could not be run/);
    delete process.env.MARFA_TEST_FAULT;
    expect(
      movedIn("Projects"),
      "the cut-off pull moved nothing out of the path, so nothing below is about settling it",
    ).toHaveLength(1);
  }

  it("puts a save back in its directory where that directory moved after a pull was cut off", async () => {
    await cutOffInProjects();
    renameSync(join(folder!.dir, "Projects"), join(folder!.dir, "Plans"));
    put("Projects/Kept.md", "a new file\n");
    await scan();
    expect(
      read("Plans/Kept.md"),
      "a save moved out of its path was not put back where its directory went",
    ).toContain("as it was\nsaved after the last look\n");
    expect(movedIn("Plans")).toEqual([]);
    const taken = read("Projects/Kept.md");
    expect(taken).toContain("a new file\n");
    expect(
      taken,
      "a directory that took the moved one's name was settled against",
    ).not.toContain("saved after the last look");
    expect(movedIn("Projects")).toEqual([]);
  });

  it.each([
    ["after it took the path", "crash-after-exchange=Kept.md"],
    [
      "after a save it moved out",
      "save-after-last-look=Kept.md,crash-after-exchange=Kept.md",
    ],
  ])(
    "keeps an item bound to its file where its directory moved after a pull was cut off %s",
    async (_, fault) => {
      await cutOffInProjects(fault);
      renameSync(join(folder!.dir, "Projects"), join(folder!.dir, "Plans"));
      put("Projects/Kept.md", "a new file\n");
      await scan();
      expect(movedIn("Plans")).toEqual([]);
      const status = await folder!.folder.status();
      expect(status.ok, JSON.stringify(status)).toBe(true);
      if (!status.ok) return;
      const itemAt = (path: string) =>
        status.value.files.find((file) => file.path === path)?.item_id;
      expect(
        itemAt("Plans/Kept.md"),
        "the item did not follow its file where its directory moved",
      ).toBe(id(1));
      expect(
        itemAt("Projects/Kept.md"),
        "the item was bound to a file another directory took the old path with",
      ).not.toBe(id(1));
      expect(read("Projects/Kept.md")).toBe("a new file\n");
    },
  );

  it("lists a save it moved out of its path once, where its directory moved within the folder", async () => {
    await cutOffInProjects();
    renameSync(join(folder!.dir, "Projects"), join(folder!.dir, "Plans"));
    const status = await folder!.folder.status();
    expect(status.ok, JSON.stringify(status)).toBe(true);
    if (!status.ok) return;
    const kept = status.value.files.filter((file) => file.flag === "kept");
    expect(
      kept.map((file) => file.path),
      "a save moved out of its path was listed other than once, where it is",
    ).toEqual([`Plans/${movedIn("Plans")[0]!}`]);
    expect(
      (await pull()).flagged.filter((file) => file.flag === "kept"),
    ).toEqual([]);
    // The witness: a scan settles it there.
    await scan();
    expect(read("Plans/Kept.md")).toContain(
      "as it was\nsaved after the last look\n",
    );
  });

  it("reports a save it moved out of its path once, after the directory it was in left the folder", async () => {
    await cutOffInProjects();
    const away = tempFolder("extra-c-moved-away");
    renameSync(join(folder!.dir, "Projects"), join(away, "Projects"));
    const isKept = (file: { path: string; flag?: string }) =>
      file.flag === "kept" && file.path.startsWith("Projects/.marfa-kept-");
    const listed = async () => {
      const status = await folder!.folder.status();
      expect(status.ok, JSON.stringify(status)).toBe(true);
      return status.ok
        ? status.value.files.filter(
            (file) => file.status === "held" && isKept(file),
          )
        : [];
    };
    expect(await listed()).toHaveLength(1);
    expect((await pull()).flagged.filter(isKept)).toEqual([]);
    const report = await scan();
    const reported = report.flagged.filter(isKept);
    expect(
      reported,
      "a save moved out of its path went unreported once its directory left the folder",
    ).toHaveLength(1);
    expect(reported[0]!.reason).toMatch(/no longer in the folder/);
    expect(
      (await scan()).flagged.filter(isKept),
      "a save no longer in the folder was reported again",
    ).toEqual([]);
    expect(await listed()).toEqual([]);
    expect(
      readdirSync(join(away, "Projects")).filter((name) =>
        name.startsWith(".marfa-kept-"),
      ),
    ).toHaveLength(1);
  });

  describe("a volume mounted again", ON_MACOS, () => {
    /** Detaches the image at `mount` and attaches it there again, with another image attached meanwhile so it comes back as another device. */
    function remount(mount: string) {
      const scratch = dirname(mount);
      detachImage(mount);
      const filler = join(scratch, "filler");
      mkdirSync(filler);
      for (const args of [
        [
          "create",
          "-size",
          "16m",
          "-type",
          "SPARSE",
          "-fs",
          "APFS",
          "-volname",
          "filler",
          join(scratch, "filler.sparseimage"),
        ],
        [
          "attach",
          join(scratch, "filler.sparseimage"),
          "-mountpoint",
          filler,
          "-nobrowse",
          "-noautoopen",
        ],
        [
          "attach",
          join(scratch, "case.sparseimage"),
          "-mountpoint",
          mount,
          "-nobrowse",
          "-noautoopen",
        ],
      ]) {
        const run = spawnSync("hdiutil", args);
        expect(run.status, String(run.stderr)).toBe(0);
        if (args[0] === "attach" && args[3] === filler)
          detachImageAtCleanup(filler);
      }
    }

    it("puts a save back where the volume was mounted again after a pull was cut off", async () => {
      const row = note(1, "Kept", "as it was\n");
      const { frames } = await seed([row], [], undefined, {
        [id(1)]: "Projects/Kept.md",
      });
      await onCaseSensitiveVolume(folder!);
      await pull();
      frames.push(changed(row, "2"));
      const caught = await folder!.folder.device().catchUp();
      expect(caught.ok && caught.value.applied).toBe(1);
      process.env.MARFA_TEST_FAULT =
        "save-after-last-look=Kept.md,crash-after-exchange=Kept.md";
      await expect(folder!.folder.pull()).rejects.toThrow(/could not be run/);
      delete process.env.MARFA_TEST_FAULT;
      expect(movedIn("Projects")).toHaveLength(1);
      const mount = dirname(folder!.dir);
      const before = statSync(folder!.dir).dev;
      remount(mount);
      expect(
        statSync(folder!.dir).dev,
        "the volume came back as the same device, so nothing below is about a remount",
      ).not.toBe(before);
      const report = await scan();
      expect(
        read("Projects/Kept.md"),
        "a save moved out of its path was not put back once the volume was mounted again",
      ).toContain("as it was\nsaved after the last look\n");
      expect(movedIn("Projects")).toEqual([]);
      expect(existsSync(join(folder!.dir, "Projects/Kept (2).md"))).toBe(false);
      expect(report.flagged.filter((file) => file.flag === "kept")).toEqual([]);
    });
  });

  it("keeps the file it moved out where the person deleted the file a cut-off pull left on a volume with no exchange", async () => {
    await changedElsewhere([note(1, "Kept", "as it was\n")]);
    process.env.MARFA_TEST_FAULT =
      "rename-exchange-unsupported=Kept.md,crash-after-aside-landing=Kept.md";
    await expect(folder!.folder.pull()).rejects.toThrow(/could not be run/);
    delete process.env.MARFA_TEST_FAULT;
    expect(read("Kept.md")).toContain("changed elsewhere");
    rmSync(join(folder!.dir, "Kept.md"));
    const report = await scan();
    expect(
      existsSync(join(folder!.dir, "Kept.md")),
      "a file the person deleted was brought back",
    ).toBe(false);
    const kept = moved();
    expect(kept).toHaveLength(1);
    expect(read(kept[0]!)).toContain("as it was\n");
    expect(report.flagged.map((file) => [file.path, file.flag])).toContainEqual(
      [kept[0], "kept"],
    );
  });

  it("puts the file back where a pull on a volume with no exchange was cut off before the new file took the path", async () => {
    await changedElsewhere([note(1, "Kept", "as it was\n")]);
    process.env.MARFA_TEST_FAULT =
      "rename-exchange-unsupported=Kept.md,crash-after-withdraw=Kept.md";
    await expect(folder!.folder.pull()).rejects.toThrow(/could not be run/);
    delete process.env.MARFA_TEST_FAULT;
    expect(
      existsSync(join(folder!.dir, "Kept.md")),
      "the cut-off pull left the path filled, so nothing below is about the gap",
    ).toBe(false);
    await scan();
    expect(read("Kept.md")).toContain("as it was\n");
    expect(moved()).toEqual([]);
  });

  it("keeps the file it moved out, and does not bring it back, where the person deleted the file a cut-off pull left", async () => {
    await changedElsewhere([note(1, "Kept", "as it was\n")]);
    process.env.MARFA_TEST_FAULT = "crash-after-exchange=Kept.md";
    await expect(folder!.folder.pull()).rejects.toThrow(/could not be run/);
    delete process.env.MARFA_TEST_FAULT;
    expect(read("Kept.md")).toContain("changed elsewhere");
    rmSync(join(folder!.dir, "Kept.md"));
    const report = await scan();
    expect(
      existsSync(join(folder!.dir, "Kept.md")),
      "a file the person deleted was brought back",
    ).toBe(false);
    const kept = moved();
    expect(kept).toHaveLength(1);
    expect(read(kept[0]!)).toContain("as it was\n");
    expect(report.flagged.map((file) => [file.path, file.flag])).toContainEqual(
      [kept[0], "kept"],
    );
  });

  it("leaves a trashed item's file in place where the volume cannot rename without replacing", async () => {
    const rows = [note(1, "Going"), note(2, "Witness")];
    const { frames } = await seed(rows);
    await pull();
    rows.forEach((row, at) =>
      frames.push(
        copyItemEvent(
          String(at + 2),
          "item.trashed",
          wireItem({ ...row, state: "trashed" }),
        ),
      ),
    );
    const caught = await folder!.folder.device().catchUp();
    expect(caught.ok && caught.value.applied).toBe(2);
    process.env.MARFA_TEST_FAULT = "rename-new-unsupported=Going.md";
    const pulled = await pull();
    delete process.env.MARFA_TEST_FAULT;
    expect([pulled.removed, pulled.unwritten]).toEqual([1, 1]);
    expect(read("Going.md")).toContain("body");
    expect(pulled.flagged.map((file) => [file.path, file.flag])).toContainEqual(
      ["Going.md", "unwritten"],
    );
    // The witness: where the volume can, the same removal goes ahead.
    expect(existsSync(join(folder!.dir, "Witness.md"))).toBe(false);
    expect(moved()).toEqual([]);
  });

  it("keeps a second save of the folder's settings file in the folder's root, and reports it", async () => {
    const { frames } = await seed([note(1, "Witness")]);
    await pull();
    folder!.settings.settings = {
      ...folder!.settings.settings,
      ignore: ["*.log"],
    };
    folder!.settings.version += 1;
    frames.push(
      copyItemEvent("2", "item.updated", folderItem(folder!.settings)),
    );
    const caught = await folder!.folder.device().catchUp();
    expect(caught.ok && caught.value.applied).toBe(1);
    process.env.MARFA_TEST_FAULT =
      "save-after-last-look=folder.yaml,save-during-put-back=folder.yaml";
    const pulled = await pull();
    delete process.env.MARFA_TEST_FAULT;
    expect(pulled.settings).toMatchObject({ written: false });
    expect(read(".marfa/folder.yaml")).toContain("saved after the last look\n");
    expect(
      readdirSync(join(folder!.dir, ".marfa")).filter((name) =>
        name.startsWith("folder"),
      ),
      "a save of the settings file was kept inside the folder's state",
    ).toEqual(["folder.yaml"]);
    const kept = moved();
    expect(kept).toHaveLength(1);
    expect(kept[0]).toMatch(/^\.marfa-kept-.+\.tmp$/);
    expect(read(kept[0]!)).toContain("saved again\n");
    const report = await scan();
    expect(report.flagged.map((file) => [file.path, file.flag])).toContainEqual(
      [kept[0], "kept"],
    );
    expect(report.created).toBe(0);
  });
});
