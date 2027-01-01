import {
  existsSync,
  linkSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { randomUUID } from "node:crypto";
import { DatabaseSync } from "node:sqlite";
import { join } from "node:path";
import { describe, it, expect, afterEach } from "vitest";
import { parse as parseYaml } from "yaml";
import {
  answers,
  edgeEvent,
  edgeType,
  edgeTypeCatalog,
  copyHeadRead,
  copyItemEvent,
  copyLiveReplay,
  refusal,
  copyReplay,
  SCRIPTED_EDGE_TYPES,
  wireEdge,
  wireItem,
  SCRIPTED_TYPES,
  typeCatalog,
  wireType,
} from "../../device/marfa-answers.js";
import {
  acceptUploads,
  folderHarness,
  hashOf,
  readsOf,
  scriptBlob,
} from "./harness.js";
import {
  CliFolder,
  type FolderSettings,
  type PushReport,
} from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import { FolderDoor } from "../../device/folder-door.js";
import type { FolderHarness } from "./harness.js";
import type {
  Answer,
  Responder,
  ScriptedServer,
} from "../../device/scripted-server.js";
import type { DoorItem } from "../../device/folder-door.js";
import type {
  WireEdgeOptions,
  WireItemOptions,
} from "../../device/marfa-answers.js";
import {
  EdgeDoor,
  bodyOf,
  checkedThenCaught,
  edit,
  frontOf,
  heldEdges,
  put,
  read,
  scriptFolderWrites,
  sentCreates,
  sentEdgeWrites,
  sentTitles,
  sentUpdates,
  withoutPlacements,
} from "./folders.shared.js";
import { pollUntil } from "../../utils/wait.js";

let harness: FolderHarness | undefined;
let second: FolderHarness | undefined;

afterEach(async () => {
  await harness?.stop();
  await second?.stop();
  harness = undefined;
  second = undefined;
});

function edgeRows(
  items: WireItemOptions[],
  edges: WireEdgeOptions[],
  tags: Record<string, string[]> = {},
): Record<string, Array<{ item: WireItemOptions; tags?: string[] }>> {
  const rows: Record<
    string,
    Array<{ item: WireItemOptions; tags?: string[] }>
  > = {};
  for (const item of items) {
    const drawn: Record<string, { data: unknown[]; next_cursor: null }> = {};
    for (const edge of edges.filter((held) => held.from_id === item.id)) {
      const type = edge.edge_type ?? "references";
      (drawn[type] ??= { data: [], next_cursor: null }).data.push(
        wireEdge(edge),
      );
    }
    // Under the type a hydration asks for, whose subtree it holds.
    const asked = (item.type ?? "core.note").split(".").slice(0, 2).join(".");
    (rows[asked] ??= []).push({
      item: { ...item, edges: drawn },
      tags: tags[item.id],
    });
  }
  return rows;
}

function titled(
  id: string,
  title: string,
  type = "core.note",
): WireItemOptions {
  return { id, type, properties: { title, body: `${title}\n` } };
}

async function edgeHarness(
  label: string,
  items: WireItemOptions[],
  edges: WireEdgeOptions[],
  options: {
    settings?: FolderSettings;
    events?: Responder[];
    lookup?: (text: string) => Answer | undefined;
    door?: (door: FolderDoor) => void;
    edgeTypes?: Responder;
    confirm?: boolean;
    hydrate?: boolean;
    beforeAdd?: (server: ScriptedServer) => void;
    tags?: Record<string, string[]>;
    catalog?: Answer;
  } = {},
): Promise<{ harness: FolderHarness; door: EdgeDoor }> {
  const whole = (type: string) =>
    edges.filter((edge) => edge.edge_type === type);
  const made = await folderHarness(label, {
    settings: options.settings,
    items: edgeRows(items, edges, options.tags),
    edges: {
      "parent-of": whole("parent-of"),
      "attached-to": whole("attached-to"),
    },
    events: options.events,
    lookup: options.lookup,
    edgeTypes: options.edgeTypes,
    confirm: options.confirm,
    hydrate: options.hydrate,
    beforeAdd: options.beforeAdd,
    catalog: options.catalog,
  });
  const door = new EdgeDoor();
  for (const edge of edges) door.hold(edge);
  scriptFolderWrites(made, { edges: door, door: options.door });
  return { harness: made, door };
}

const PASSAGE_TYPE = wireType("user.passage", {
  titleField: "text",
  bodyField: "note",
  fields: {
    text: { type: "string", description: "The passage", required: true },
    note: { type: "string", description: "A note on the passage" },
  },
});

describe("edges in frontmatter", () => {
  const project = "01a00000-0000-7000-8000-00000000e101";
  const child = "01a00000-0000-7000-8000-00000000e102";
  const other = "01a00000-0000-7000-8000-00000000e103";
  const alpha = "01a00000-0000-7000-8000-00000000e104";
  const beta = "01a00000-0000-7000-8000-00000000e105";
  const gamma = "01a00000-0000-7000-8000-00000000e106";
  const third = "01a00000-0000-7000-8000-00000000e10a";

  it("writes an edge in one file only", async () => {
    const made = await edgeHarness(
      "folder-edge-one-file",
      [titled(alpha, "Alpha"), titled(beta, "Beta")],
      [
        {
          id: "01a00000-0000-7000-8000-00000000e1e1",
          from_id: alpha,
          to_id: beta,
          edge_type: "about",
        },
      ],
    );
    harness = made.harness;
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    expect(
      frontOf(harness, "Alpha.md"),
      "the edge is not a line in its source's frontmatter",
    ).toContain('about:\n  - "[[Beta]]"');
    expect(
      bodyOf(harness, "Alpha.md"),
      "the edge was written into the body as well as, or instead of, the frontmatter",
    ).not.toContain("[[Beta]]");
    expect(
      read(harness, "Beta.md"),
      "the edge was written in its target's file too, so one edge is in two files",
    ).not.toContain("Alpha");

    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toEqual([]);
  });

  it("writes parent-of as child-of in the child", async () => {
    const made = await edgeHarness(
      "folder-edge-child-of",
      [titled(project, "Project"), titled(child, "Child")],
      [
        {
          id: "01a00000-0000-7000-8000-00000000e1e2",
          from_id: project,
          to_id: child,
          edge_type: "parent-of",
        },
      ],
    );
    harness = made.harness;
    expect(
      [
        ...new Set(
          harness.server.requests
            .filter((request) => request.pathname === "/edges")
            .map((request) => request.query.get("edge_type")),
        ),
      ],
      "the copy held whole an edge type that neither a child's file nor a host's embeds need",
    ).toEqual(["attached-to", "parent-of"]);
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(
      frontOf(harness, "Child.md"),
      "the child's file does not name its parent under the reverse name",
    ).toContain('child-of: "[[Project]]"');
    expect(
      read(harness, "Project.md"),
      "the parent's file lists its child, so a parent-of edge is written at the end its type does not name",
    ).not.toMatch(/parent-of|\[\[Child\]\]/);

    put(harness, "Second.md", '---\nchild-of: "[[Project]]"\n---\nanother\n');
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const [created] = sentCreates(harness);
    expect(
      sentEdgeWrites(harness),
      "a child-of line did not become the parent's parent-of edge",
    ).toEqual([`create ${project} parent-of ${String(created?.id)}`]);
  });

  it("writes attached-to in the attachment's file, and has-attachment in an image's host", async () => {
    const host = "01a00000-0000-7000-8000-00000000e111";
    const log = "01a00000-0000-7000-8000-00000000e112";
    const image = "01a00000-0000-7000-8000-00000000e113";
    const bytes = Buffer.from([
      0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 2,
    ]);
    const made = await edgeHarness(
      "folder-edge-attachments",
      [
        titled(host, "Host"),
        titled(log, "Log"),
        {
          id: image,
          type: "core.file.image",
          properties: {
            title: "picture.png",
            blob_ref: hashOf(bytes),
            mime_type: "image/png",
          },
        },
      ],
      [
        {
          id: "01a00000-0000-7000-8000-00000000e1e3",
          from_id: log,
          to_id: host,
          edge_type: "attached-to",
        },
        {
          id: "01a00000-0000-7000-8000-00000000e1e4",
          from_id: image,
          to_id: host,
          edge_type: "attached-to",
        },
      ],
      {
        settings: {
          query: { types: ["core.note", "core.file"] },
          defaults: { type: "core.note" },
        },
      },
    );
    harness = made.harness;
    scriptBlob(harness.server, bytes);
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    expect(
      frontOf(harness, "Log.md"),
      "an attachment that carries frontmatter does not say what it is attached to",
    ).toContain('attached-to:\n  - "[[Host]]"');
    expect(
      frontOf(harness, "Host.md"),
      "the host of an image does not name it, so an attachment that cannot carry frontmatter is written nowhere",
    ).toContain('has-attachment:\n  - "[[picture.png]]"');
    expect(
      read(harness, "Host.md"),
      "the host names an attachment whose own file already writes the edge",
    ).not.toContain("Log");
  });

  it("resolves a to item written by id", async () => {
    const made = await edgeHarness(
      "folder-edge-by-id",
      [titled(alpha, "Alpha"), titled(gamma, "Kept", "core.bookmark")],
      [],
    );
    harness = made.harness;
    put(harness, "New.md", `---\nabout: "[[${gamma}]]"\n---\nnew\n`);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const [created] = sentCreates(harness);
    expect(
      sentEdgeWrites(harness),
      "a line naming its target by id made no edge to it",
    ).toEqual([`create ${String(created?.id)} about ${gamma}`]);
    expect(pushed.ok && pushed.value.scan.flagged).toEqual([]);
  });

  it("writes the id form where a name is repeated", async () => {
    const twin = "01a00000-0000-7000-8000-00000000e107";
    const made = await edgeHarness(
      "folder-edge-id-form",
      [titled(alpha, "Alpha"), titled(beta, "Same"), titled(twin, "Same")],
      [
        {
          id: "01a00000-0000-7000-8000-00000000e1e5",
          from_id: alpha,
          to_id: beta,
          edge_type: "about",
        },
      ],
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(
      frontOf(harness, "Alpha.md"),
      "a target whose title another item shares was written by that title, which names two items",
    ).toContain(`about:\n  - "[[${beta}]]"`);

    edit(harness, "Alpha.md", /\nAlpha\n$/, "\nAlpha, edited\n");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toEqual([]);
  });

  it("removes the edge whose line was taken out", async () => {
    const edge = "01a00000-0000-7000-8000-00000000e1e6";
    const made = await edgeHarness(
      "folder-edge-line-removed",
      [titled(alpha, "Alpha"), titled(beta, "Beta"), titled(gamma, "Gamma")],
      [
        { id: edge, from_id: alpha, to_id: beta, edge_type: "about" },
        {
          id: "01a00000-0000-7000-8000-00000000e1e7",
          from_id: alpha,
          to_id: gamma,
          edge_type: "about",
        },
      ],
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    edit(harness, "Alpha.md", '  - "[[Beta]]"\n', "");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentEdgeWrites(harness),
      "taking a line out left its edge, or took another with it",
    ).toEqual([`delete ${edge}`]);
    expect(heldEdges(made.door)).toEqual([`${alpha} about ${gamma}`]);
    expect(
      sentUpdates(harness),
      "a line taken out was sent as an edit of the item, when it changes only an edge",
    ).toEqual([]);
  });

  it("changes no edge of a type whose to item it cannot resolve", async () => {
    const edge = "01a00000-0000-7000-8000-00000000e1e8";
    const made = await edgeHarness(
      "folder-edge-stand-down",
      [titled(alpha, "Alpha"), titled(beta, "Beta"), titled(gamma, "Gamma")],
      [
        {
          id: "01a00000-0000-7000-8000-00000000e1e9",
          from_id: alpha,
          to_id: beta,
          edge_type: "about",
        },
        { id: edge, from_id: alpha, to_id: gamma, edge_type: "about" },
      ],
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    edit(
      harness,
      "Alpha.md",
      /about:\n(?: {2}- .*\n)+/,
      'about:\n  - "[[Beta]]"\n  - "[[Nowhere]]"\nreferences: "[[Beta]]"\n',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
      "a name that resolves to nothing was not flagged",
    ).toEqual([["Alpha.md", "edges"]]);
    expect(pushed.value.scan.flagged[0]?.reason).toContain("[[Nowhere]]");
    expect(
      sentEdgeWrites(harness),
      "an edge type with a name it cannot resolve changed anyway, or a type beside it did not",
    ).toEqual([`create ${alpha} references ${beta}`]);
    expect(
      read(harness, "Alpha.md"),
      "the pull wrote over a file whose line it could not resolve",
    ).toContain("[[Nowhere]]");

    // The witness: without the name, the same removal lands.
    edit(harness, "Alpha.md", '  - "[[Nowhere]]"\n', "");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness).at(-1)).toBe(`delete ${edge}`);
  });

  it("writes and reads back by title a link to an item with no file on this Mac", async () => {
    const made = await edgeHarness(
      "folder-edge-no-file",
      [
        titled(alpha, "Alpha"),
        titled(gamma, "Kept elsewhere", "core.bookmark"),
      ],
      [
        {
          id: "01a00000-0000-7000-8000-00000000e1ea",
          from_id: alpha,
          to_id: gamma,
          edge_type: "about",
        },
      ],
    );
    harness = made.harness;
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    expect(existsSync(join(harness.dir, "Kept elsewhere.md"))).toBe(false);
    expect(
      frontOf(harness, "Alpha.md"),
      "an edge to an item with no file on this Mac was not written, or not by its title",
    ).toContain('about:\n  - "[[Kept elsewhere]]"');

    edit(harness, "Alpha.md", /\nAlpha\n$/, "\nAlpha, edited\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentEdgeWrites(harness),
      "a line naming its target by title did not read back as that target",
    ).toEqual([]);
    expect(pushed.ok && pushed.value.scan.flagged).toEqual([]);
  });

  it("flags an ambiguous name and leaves it as typed", async () => {
    // One Twin in this folder and one only the server holds: the copy alone
    // would read the name as the first.
    const twin = "01a00000-0000-7000-8000-00000000e108";
    const made = await edgeHarness(
      "folder-edge-ambiguous",
      [titled(beta, "Twin"), titled(twin, "twin", "core.bookmark")],
      [],
    );
    harness = made.harness;
    const text = '---\nabout: "[[Twin]]"\n---\nwhich one\n';
    put(harness, "New.md", text);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
      "a name two items answer to was not flagged",
    ).toEqual([["New.md", "edges"]]);
    expect(pushed.value.scan.flagged[0]?.reason).toContain("more than one");
    expect(
      sentEdgeWrites(harness),
      "a name two items answer to was guessed",
    ).toEqual([]);
    expect(read(harness, "New.md"), "the file was not left as typed").toBe(
      text,
    );
    expect(
      harness.server.requests.some(
        (request) =>
          request.pathname === "/items/titles" &&
          request.body.includes('"Twin"'),
      ),
      "the server was not asked for the name",
    ).toBe(true);

    // The witness: the id form names one of the two, and the edge is made.
    edit(harness, "New.md", "[[Twin]]", `[[${twin}]]`);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toEqual([
      `create ${String(sentCreates(harness)[0]?.id)} about ${twin}`,
    ]);
  });

  it("flags an unmatched name and leaves it as typed", async () => {
    const made = await edgeHarness(
      "folder-edge-unmatched",
      [titled(alpha, "Alpha")],
      [],
    );
    harness = made.harness;
    const text = '---\nabout: "[[Nobody]]"\n---\nnamed\n';
    put(harness, "New.md", text);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
      "a name nothing answers to was not flagged",
    ).toEqual([["New.md", "edges"]]);
    expect(pushed.value.scan.flagged[0]?.reason).toContain("matches no item");
    expect(sentEdgeWrites(harness)).toEqual([]);
    expect(read(harness, "New.md"), "the file was not left as typed").toBe(
      text,
    );

    // The witness: a name that matches makes the edge.
    edit(harness, "New.md", "[[Nobody]]", "[[Alpha]]");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toEqual([
      `create ${String(sentCreates(harness)[0]?.id)} about ${alpha}`,
    ]);
  });

  it("writes no edge of a line while one of its names matches no item, and every edge once it does", async () => {
    const made = await edgeHarness(
      "folder-edge-line-unmatched",
      [titled(alpha, "Alpha")],
      [],
    );
    harness = made.harness;
    const text = '---\nabout:\n  - "[[Alpha]]"\n  - "[[Plans]]"\n---\nnamed\n';
    put(harness, "New.md", text);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
      "a line naming something nothing answers to was not flagged",
    ).toEqual([["New.md", "edges"]]);
    expect(pushed.value.scan.flagged[0]?.reason).toContain(
      "[[Plans]] in its about line matches no item",
    );
    expect(
      sentEdgeWrites(harness),
      "the name that resolves made its edge while another on its line matched nothing",
    ).toEqual([]);
    expect(read(harness, "New.md"), "the file was not left as typed").toBe(
      text,
    );

    // The witness: the same line, unedited, with both names resolving.
    put(harness, "Plans.md", "The plans.\n");
    const resolved = await harness.folder.push();
    expect(resolved.ok, JSON.stringify(resolved)).toBe(true);
    if (!resolved.ok) return;
    expect(resolved.value.scan.flagged).toEqual([]);
    const idOf = (title: string) =>
      String(
        sentCreates(harness!).find(
          (sent) =>
            (sent.properties as Record<string, unknown>).title === title,
        )?.id,
      );
    expect(sentEdgeWrites(harness).sort()).toEqual(
      [
        `create ${idOf("New")} about ${alpha}`,
        `create ${idOf("New")} about ${idOf("Plans")}`,
      ].sort(),
    );
    expect(frontOf(harness, "New.md")).toContain(
      'about:\n  - "[[Alpha]]"\n  - "[[Plans]]"',
    );
  });

  it("writes no edge of a line while one of its names matches two items, and every edge once it names one", async () => {
    const twin = "01a00000-0000-7000-8000-00000000e10b";
    const made = await edgeHarness(
      "folder-edge-line-ambiguous",
      [
        titled(alpha, "Alpha"),
        titled(gamma, "Gamma"),
        titled(beta, "Twin"),
        titled(twin, "twin", "core.bookmark"),
      ],
      [],
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    edit(
      harness,
      "Alpha.md",
      /marfa_id:/,
      'about:\n  - "[[Gamma]]"\n  - "[[Twin]]"\nmarfa_id:',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
    ).toEqual([["Alpha.md", "edges"]]);
    expect(pushed.value.scan.flagged[0]?.reason).toContain("more than one");
    expect(
      sentEdgeWrites(harness),
      "the name that resolves made its edge while another on its line named two items",
    ).toEqual([]);

    // The witness: the same line, naming one of the two.
    edit(harness, "Alpha.md", "[[Twin]]", `[[${twin}]]`);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness).sort()).toEqual(
      [
        `create ${alpha} about ${gamma}`,
        `create ${alpha} about ${twin}`,
      ].sort(),
    );
  });

  it("writes no edge of a line while a lookup of one of its names waits, out of reach or refused as a call, and every edge once it answers", async () => {
    let answering = false;
    const made = await edgeHarness(
      "folder-edge-line-waiting",
      [titled(alpha, "Alpha"), titled(beta, "Beta"), titled(gamma, "Gamma")],
      [],
      {
        lookup: () =>
          answering ? undefined : refusal(404, "not_found", "Not found"),
      },
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    edit(
      harness,
      "Alpha.md",
      /marfa_id:/,
      `about:\n  - "[[${beta}]]"\n  - "[[Gamma]]"\nmarfa_id:`,
    );
    await harness.server.offline();
    const offline = await harness.folder.push();
    await harness.server.online();
    expect(offline.ok, JSON.stringify(offline)).toBe(true);
    if (!offline.ok) return;
    expect(offline.value.scan.flagged[0]?.reason).toContain(
      "[[Gamma]] in its about line is looked up once the server can be asked",
    );

    // A write queued out of reach would be sent by this push, which the
    // server answers though it still refuses the lookup.
    const refused = await harness.folder.push();
    expect(refused.ok, JSON.stringify(refused)).toBe(true);
    if (!refused.ok) return;
    expect(refused.value.scan.flagged[0]?.reason).toContain(
      "[[Gamma]] in its about line is looked up once the server can be asked",
    );
    expect(
      sentEdgeWrites(harness),
      "the name that resolves made its edge while another on its line waited",
    ).toEqual([]);

    // The witness: the same line, unedited, once the lookup is answered.
    answering = true;
    const resolved = await harness.folder.push();
    expect(resolved.ok, JSON.stringify(resolved)).toBe(true);
    if (!resolved.ok) return;
    expect(resolved.value.scan.flagged).toEqual([]);
    expect(sentEdgeWrites(harness).sort()).toEqual(
      [
        `create ${alpha} about ${beta}`,
        `create ${alpha} about ${gamma}`,
      ].sort(),
    );
  });

  it("writes no edge of a line while the lookup of one of its names is refused, and every edge once it is answered", async () => {
    let refusing = true;
    const made = await edgeHarness(
      "folder-edge-line-refused",
      [titled(alpha, "Alpha"), titled(beta, "Beta"), titled(gamma, "Gamma")],
      [],
      {
        lookup: (name) =>
          refusing && name === "Gamma"
            ? refusal(403, "forbidden", "This key may not list here")
            : undefined,
      },
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    // An id is left out of the lookup, so the call carries the one name, and
    // the server's refusal is that name's.
    edit(
      harness,
      "Alpha.md",
      /marfa_id:/,
      `about:\n  - "[[${beta}]]"\n  - "[[Gamma]]"\nmarfa_id:`,
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
    ).toEqual([["Alpha.md", "edges"]]);
    expect(pushed.value.scan.flagged[0]?.reason).toContain(
      "[[Gamma]] in its about line could not be looked up (forbidden",
    );
    expect(
      sentEdgeWrites(harness),
      "the name that resolves made its edge while another on its line was refused",
    ).toEqual([]);

    // The witness: the file edited, as a refused name is asked again only
    // then, and the lookup answered.
    refusing = false;
    edit(harness, "Alpha.md", /\nAlpha\n$/, "\nAlpha, edited\n");
    const resolved = await harness.folder.push();
    expect(resolved.ok, JSON.stringify(resolved)).toBe(true);
    if (!resolved.ok) return;
    expect(resolved.value.scan.flagged).toEqual([]);
    expect(sentEdgeWrites(harness).sort()).toEqual(
      [
        `create ${alpha} about ${beta}`,
        `create ${alpha} about ${gamma}`,
      ].sort(),
    );
  });

  it("writes no edge of a child-of line beside an unmatched name, nor once that name makes it two parents", async () => {
    const made = await edgeHarness(
      "folder-edge-line-one-parent",
      [titled(project, "Project")],
      [],
    );
    harness = made.harness;
    const text =
      '---\nchild-of:\n  - "[[Project]]"\n  - "[[Nowhere]]"\n---\nchild\n';
    put(harness, "Child.md", text);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
    ).toEqual([["Child.md", "edges"]]);
    expect(pushed.value.scan.flagged[0]?.reason).toContain(
      "[[Nowhere]] in its child-of line matches no item",
    );
    expect(sentEdgeWrites(harness)).toEqual([]);
    expect(read(harness, "Child.md")).toBe(text);

    put(harness, "Nowhere.md", "Now somewhere.\n");
    const two = await harness.folder.push();
    expect(two.ok, JSON.stringify(two)).toBe(true);
    if (!two.ok) return;
    expect(
      two.value.scan.flagged.map((file) => [file.path, file.flag]),
    ).toEqual([["Child.md", "edges"]]);
    expect(two.value.scan.flagged[0]?.reason).toContain("one at most");
    expect(sentEdgeWrites(harness)).toEqual([]);

    // The witness: the line naming one parent makes the edge.
    edit(harness, "Child.md", '  - "[[Nowhere]]"\n', "");
    expect((await harness.folder.push()).ok).toBe(true);
    const childId = String(
      sentCreates(harness).find(
        (sent) =>
          (sent.properties as Record<string, unknown>).title === "Child",
      )?.id,
    );
    expect(sentEdgeWrites(harness)).toEqual([
      `create ${project} parent-of ${childId}`,
    ]);
  });

  it("keeps a file flagged for the names of a line still held once one of them resolves, and clears it with the last", async () => {
    const made = await edgeHarness("folder-edge-line-flag", [], []);
    harness = made.harness;
    put(
      harness,
      "New.md",
      '---\nabout:\n  - "[[First]]"\n  - "[[Second]]"\n---\nnamed\n',
    );
    expect((await harness.folder.push()).ok).toBe(true);

    put(harness, "First.md", "The first.\n");
    const one = await harness.folder.push();
    expect(one.ok, JSON.stringify(one)).toBe(true);
    if (!one.ok) return;
    expect(
      one.value.scan.flagged.map((file) => [file.path, file.flag]),
      "a name still held on the line let the flag clear",
    ).toEqual([["New.md", "edges"]]);
    expect(one.value.scan.flagged[0]?.reason).toContain(
      "[[Second]] in its about line matches no item",
    );
    expect(one.value.scan.flagged[0]?.reason).not.toContain("[[First]]");
    expect(sentEdgeWrites(harness)).toEqual([]);

    // The witness: the last name resolves, and the flag goes with it.
    put(harness, "Second.md", "The second.\n");
    const both = await harness.folder.push();
    expect(both.ok, JSON.stringify(both)).toBe(true);
    if (!both.ok) return;
    expect(both.value.scan.flagged).toEqual([]);
    expect(sentEdgeWrites(harness)).toHaveLength(2);
  });

  it("creates an edge beside a name that already names one of the line's edges, though another item took that name", async () => {
    const newcomer = "01a00000-0000-7000-8000-00000000e109";
    let appeared: Record<string, unknown> = {};
    const made = await edgeHarness(
      "folder-edge-line-standing",
      [
        titled(alpha, "Alpha"),
        titled(beta, "Beta"),
        titled(gamma, "Gamma"),
        titled(other, "Other"),
      ],
      [
        {
          id: "01a00000-0000-7000-8000-00000000e1eb",
          from_id: alpha,
          to_id: beta,
          edge_type: "about",
        },
      ],
      {
        events: [
          ...checkedThenCaught((): Answer =>
            copyReplay("2", [copyItemEvent("2", "item.created", appeared)]),
          ),
          copyHeadRead("3"),
        ],
      },
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    appeared = wireItem(titled(newcomer, "Beta"));
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      existsSync(join(harness.dir, "Beta (2).md")),
      "the second Beta never reached the folder, so nothing here shares the name",
    ).toBe(true);

    edit(
      harness,
      "Alpha.md",
      '  - "[[Beta]]"',
      '  - "[[Beta]]"\n  - "[[Gamma]]"',
    );
    edit(
      harness,
      "Other.md",
      /marfa_id:/,
      'about:\n  - "[[Beta]]"\n  - "[[Gamma]]"\nmarfa_id:',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
      "only the file with no edge to Beta holds the name",
    ).toEqual([["Other.md", "edges"]]);
    expect(pushed.value.scan.flagged[0]?.reason).toContain("more than one");
    expect(sentEdgeWrites(harness)).toEqual([`create ${alpha} about ${gamma}`]);
  });

  it("writes no edge of a line naming two of its edges by one name, and the edge once it names them apart", async () => {
    const twin = "01a00000-0000-7000-8000-00000000e10b";
    const made = await edgeHarness(
      "folder-edge-line-two-standing",
      [
        titled(alpha, "Alpha"),
        titled(beta, "Beta"),
        titled(twin, "Beta"),
        titled(gamma, "Gamma"),
      ],
      [
        {
          id: "01a00000-0000-7000-8000-00000000e1eb",
          from_id: alpha,
          to_id: beta,
          edge_type: "about",
        },
        {
          id: "01a00000-0000-7000-8000-00000000e1ec",
          from_id: alpha,
          to_id: twin,
          edge_type: "about",
        },
      ],
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    edit(
      harness,
      "Alpha.md",
      /about:[\s\S]*?marfa_id:/,
      'about:\n  - "[[Beta]]"\n  - "[[Gamma]]"\nmarfa_id:',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
    ).toEqual([["Alpha.md", "edges"]]);
    expect(pushed.value.scan.flagged[0]?.reason).toContain("more than one");
    expect(sentEdgeWrites(harness)).toEqual([]);

    // The witness: the same line, each edge named apart.
    edit(
      harness,
      "Alpha.md",
      '  - "[[Beta]]"',
      `  - "[[${beta}]]"\n  - "[[${twin}]]"`,
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toEqual([`create ${alpha} about ${gamma}`]);
  });

  it("writes the edge of a child-of line beside a held parent-of line in the same file", async () => {
    const made = await edgeHarness(
      "folder-edge-line-two-ends",
      [titled(project, "Project")],
      [],
    );
    harness = made.harness;
    put(
      harness,
      "Mid.md",
      '---\nchild-of: "[[Project]]"\nparent-of: "[[Nowhere]]"\n---\nmiddle\n',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
    ).toEqual([["Mid.md", "edges"]]);
    expect(pushed.value.scan.flagged[0]?.reason).toContain(
      "[[Nowhere]] in its parent-of line matches no item",
    );
    const mid = String(
      sentCreates(harness).find(
        (sent) => (sent.properties as Record<string, unknown>).title === "Mid",
      )?.id,
    );
    expect(
      sentEdgeWrites(harness),
      "a line held at one end of a type held back the line at its other end",
    ).toEqual([`create ${project} parent-of ${mid}`]);
  });

  it("moves a shown parent to a held name once it resolves, and creates no edge", async () => {
    const parentEdge = "01a00000-0000-7000-8000-00000000e1ec";
    const made = await edgeHarness(
      "folder-edge-held-move",
      [titled(project, "One"), titled(child, "Child")],
      [
        {
          id: parentEdge,
          from_id: project,
          to_id: child,
          edge_type: "parent-of",
        },
      ],
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    edit(harness, "Child.md", "[[One]]", "[[Later]]");
    const held = await harness.folder.push();
    expect(held.ok, JSON.stringify(held)).toBe(true);
    if (!held.ok) return;
    expect(held.value.scan.flagged[0]?.reason).toContain(
      "[[Later]] in its child-of line matches no item",
    );
    expect(sentEdgeWrites(harness)).toEqual([]);

    put(harness, "Later.md", "Later.\n");
    const moved = await harness.folder.push();
    expect(moved.ok, JSON.stringify(moved)).toBe(true);
    if (!moved.ok) return;
    expect(moved.value.scan.flagged).toEqual([]);
    const later = String(
      sentCreates(harness).find(
        (sent) =>
          (sent.properties as Record<string, unknown>).title === "Later",
      )?.id,
    );
    expect(
      sentEdgeWrites(harness),
      "a held name that resolved made a second edge at an end that holds one",
    ).toEqual([`move ${parentEdge} source ${later}`]);
    expect(heldEdges(made.door)).toEqual([`${later} parent-of ${child}`]);
  });

  it("leaves an existing link unchanged when a same-named item appears", async () => {
    const newcomer = "01a00000-0000-7000-8000-00000000e109";
    let appeared: Record<string, unknown> = {};
    const made = await edgeHarness(
      "folder-edge-stable",
      [titled(alpha, "Alpha"), titled(beta, "Beta")],
      [
        {
          id: "01a00000-0000-7000-8000-00000000e1eb",
          from_id: alpha,
          to_id: beta,
          edge_type: "about",
        },
      ],
      {
        events: [
          ...checkedThenCaught((): Answer =>
            copyReplay("2", [copyItemEvent("2", "item.created", appeared)]),
          ),
          copyHeadRead("3"),
        ],
      },
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(frontOf(harness, "Alpha.md")).toContain('about:\n  - "[[Beta]]"');

    appeared = wireItem(titled(newcomer, "Beta"));
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      existsSync(join(harness.dir, "Beta (2).md")),
      "the second Beta never reached the folder, so nothing here shares the name",
    ).toBe(true);
    edit(harness, "Alpha.md", /\nAlpha\n$/, "\nAlpha, edited\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentEdgeWrites(harness),
      "an edge moved because another item took its target's name",
    ).toEqual([]);
    expect(pushed.value.scan.flagged).toEqual([]);
    expect(
      frontOf(harness, "Alpha.md"),
      "a line that still names its item was not left as typed",
    ).toContain('about:\n  - "[[Beta]]"');
  });

  it("flags a reverse-named edge stated at the wrong end, and changes nothing", async () => {
    const made = await edgeHarness(
      "folder-edge-wrong-end",
      [titled(project, "Project"), titled(child, "Child")],
      [],
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    const childBefore = read(harness, "Child.md");
    edit(
      harness,
      "Project.md",
      /marfa_id:/,
      'parent-of: "[[Child]]"\nmarfa_id:',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
      "a parent-of line in the parent's file was not flagged",
    ).toEqual([["Project.md", "edges"]]);
    expect(pushed.value.scan.flagged[0]?.reason).toContain("child-of");
    expect(
      sentEdgeWrites(harness),
      "a line at the wrong end made an edge",
    ).toEqual([]);
    expect(sentUpdates(harness)).toEqual([]);
    expect(
      read(harness, "Child.md"),
      "the other end's file was rewritten for a line it does not carry",
    ).toBe(childBefore);

    // The witness: the same edge, stated at its end, is made.
    edit(
      harness,
      "Child.md",
      /marfa_id:/,
      'child-of: "[[Project]]"\nmarfa_id:',
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toEqual([
      `create ${project} parent-of ${child}`,
    ]);
  });

  it("learns an edge type the server registers, and reads its line as an edge", async () => {
    let registered = false;
    let later = false;
    const catalog = (): Answer => ({
      kind: "json",
      status: 200,
      body: {
        data: [
          ...SCRIPTED_EDGE_TYPES,
          ...(registered
            ? [
                edgeType("cites"),
                edgeType("mentor-of", {
                  cardinality: "one-to-many",
                  reverse_name: "mentored-by",
                  written_from: "to",
                }),
              ]
            : []),
          ...(later
            ? [
                edgeType("sponsor-of", {
                  cardinality: "one-to-many",
                  reverse_name: "sponsored-by",
                  written_from: "to",
                }),
              ]
            : []),
        ],
        next_cursor: null,
      },
    });
    harness = await folderHarness("folder-edge-registered", {
      items: edgeRows([titled(alpha, "Alpha"), titled(beta, "Beta")], []),
      edgeTypes: catalog,
    });
    const door = new EdgeDoor();
    scriptFolderWrites(harness, { edges: door });
    expect((await harness.folder.pull()).ok).toBe(true);

    registered = true;
    put(harness, "New.md", '---\ncites: "[[Beta]]"\n---\nciting\n');
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    const [created] = sentCreates(harness);
    expect(
      Object.keys((created?.properties ?? {}) as Record<string, unknown>),
      "a line for a type the server registered went up as a property",
    ).not.toContain("cites");
    expect(sentEdgeWrites(harness)).toEqual([
      `create ${String(created?.id)} cites ${beta}`,
    ]);
    expect(
      pushed.value.catch_up.hydrated,
      "a type written at its target, registered since, did not bring a hydration that holds it whole",
    ).not.toBeNull();
    expect(
      harness.server.requests.some(
        (request) =>
          request.pathname === "/edges" &&
          request.query.get("edge_type") === "mentor-of",
      ),
    ).toBe(true);

    later = true;
    const quiet = await harness.folder.push();
    expect(quiet.ok, JSON.stringify(quiet)).toBe(true);
    if (!quiet.ok) return;
    expect(
      quiet.value.catch_up.hydrated,
      "a type registered while no file changed was never read",
    ).not.toBeNull();
  });

  it("queues a line the copy refused once the edge type admits it, the file unchanged", async () => {
    let widened = false;
    const catalog = (): Answer => ({
      kind: "json",
      status: 200,
      body: {
        data: [
          ...SCRIPTED_EDGE_TYPES,
          edgeType("shelved-in", {
            to_type_constraints: widened
              ? ["core.collection", "core.note"]
              : ["core.collection"],
          }),
        ],
        next_cursor: null,
      },
    });
    harness = await folderHarness("folder-edge-refused-retried", {
      items: edgeRows([titled(alpha, "Alpha"), titled(beta, "Beta")], []),
      edgeTypes: catalog,
    });
    const door = new EdgeDoor();
    scriptFolderWrites(harness, { edges: door });
    expect((await harness.folder.pull()).ok).toBe(true);
    const refusedAlpha = (report: Outcome<PushReport>) =>
      report.ok
        ? report.value.scan.flagged.filter(
            (entry) => entry.path === "Alpha.md" && entry.flag === "refused",
          )
        : [];

    edit(harness, "Alpha.md", /marfa_id:/, 'shelved-in: "[[Beta]]"\nmarfa_id:');
    const refused = await harness.folder.push();
    expect(refused.ok, JSON.stringify(refused)).toBe(true);
    expect(refusedAlpha(refused).map((entry) => entry.reason)).toEqual([
      expect.stringContaining("edge_constraint_violation"),
    ]);
    expect(sentEdgeWrites(harness)).toEqual([]);

    const again = await harness.folder.push();
    expect(refusedAlpha(again)).toHaveLength(1);
    expect(sentEdgeWrites(harness)).toEqual([]);

    widened = true;
    expect((await harness.folder.device().catchUp()).ok).toBe(true);
    const taken = await harness.folder.push();
    expect(taken.ok, JSON.stringify(taken)).toBe(true);
    expect(
      refusedAlpha(taken),
      "a line the copy refused stayed refused after the edge type admitted it",
    ).toEqual([]);
    expect(sentEdgeWrites(harness)).toEqual([
      `create ${alpha} shelved-in ${beta}`,
    ]);
    expect(heldEdges(door)).toEqual([`${alpha} shelved-in ${beta}`]);

    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toHaveLength(1);
  });

  it("leaves the names a lookup refused as a whole carried waiting, says why once, and asks for them again at the next push", async () => {
    const back = "01a00000-0000-7000-8000-00000000e10b";
    harness = await folderHarness("folder-edge-lookup-fails", {
      items: edgeRows(
        [titled(alpha, "Alpha"), titled(back, "Back\\", "core.bookmark")],
        [],
      ),
      lookup: (text) =>
        text === "Denied"
          ? refusal(403, "forbidden", "This key may not list here")
          : undefined,
    });
    scriptFolderWrites(harness);
    // YAML reads `\\` in a quoted string as one backslash.
    put(harness, "One.md", '---\nabout: "[[Back\\\\]]"\n---\none\n');
    put(harness, "Two.md", '---\nabout: "[[Alpha]]"\n---\ntwo\n');
    put(harness, "Three.md", '---\nabout: "[[Denied]]"\n---\nthree\n');
    const pushed = await harness.folder.push();
    expect(
      pushed.ok,
      `a lookup the server could not answer ended the push: ${JSON.stringify(pushed)}`,
    ).toBe(true);
    if (!pushed.ok) return;
    // The server refuses a lookup of several names, which names none of
    // them: each name the call carried waits, and the files are made and
    // kept as typed.
    expect(sentEdgeWrites(harness)).toEqual([]);
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]).sort(),
    ).toEqual([
      ["One.md", "edges"],
      ["Three.md", "edges"],
      ["Two.md", "edges"],
    ]);
    for (const flagged of pushed.value.scan.flagged) {
      expect(flagged.reason).toContain("once the server can be asked");
      expect(flagged.reason).not.toContain("forbidden");
    }
    expect(pushed.value.scan.lookup_refused).toContain("several names");
    expect(pushed.value.scan.lookup_refused).toContain("forbidden");
    expect(
      frontOf(harness, "Two.md"),
      "a line that was refused was erased by the pull",
    ).toContain("[[Alpha]]");

    // No name was refused on its own, so each is asked again at the next
    // push, though no file changed.
    const asked = () =>
      harness!.server.requests.filter(
        (request) => request.pathname === "/items/titles",
      ).length;
    const before = asked();
    expect((await harness.folder.push()).ok).toBe(true);
    expect(asked()).toBeGreaterThan(before);
  });

  it("flags a new to item for an end whose edge the file never showed, and deletes nothing", async () => {
    const parentEdge = {
      id: "01a00000-0000-7000-8000-00000000e1ed",
      from_id: project,
      to_id: child,
      edge_type: "parent-of",
    };
    harness = await folderHarness("folder-edge-unshown", {
      items: edgeRows(
        [titled(project, "One"), titled(other, "Two"), titled(child, "Child")],
        [],
      ),
      events: [
        (): Answer =>
          copyReplay("2", [
            edgeEvent("2", "edge.created", wireEdge(parentEdge)),
          ]),
        copyHeadRead("3"),
      ],
    });
    const door = new EdgeDoor();
    scriptFolderWrites(harness, { edges: door });
    expect((await harness.folder.pull()).ok).toBe(true);
    door.hold(parentEdge);
    expect((await harness.folder.device().catchUp()).ok).toBe(true);
    edit(harness, "Child.md", /marfa_id:/, 'child-of: "[[Two]]"\nmarfa_id:');
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
      "a second parent was not flagged",
    ).toEqual([["Child.md", "edges"]]);
    expect(
      sentEdgeWrites(harness),
      "a parent the file never showed was replaced unseen",
    ).toEqual([]);
    expect(heldEdges(door)).toEqual([`${project} parent-of ${child}`]);

    // The witness: once the file shows the parent, the same change replaces it. The text edit has the parent's line written under a new version line, which no buffer read before it carries (`folder-documents/old-buffer-edges`).
    edit(harness, "Child.md", 'child-of: "[[Two]]"\n', "");
    edit(harness, "Child.md", /Child\n$/, "Child, edited\n");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(frontOf(harness, "Child.md")).toContain('child-of: "[[One]]"');
    edit(harness, "Child.md", "[[One]]", "[[Two]]");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(heldEdges(door)).toEqual([`${other} parent-of ${child}`]);
  });

  it("flags a held name that resolves at an end whose edge the file never showed, and writes nothing", async () => {
    const parentEdge = {
      id: "01a00000-0000-7000-8000-00000000e1ed",
      from_id: project,
      to_id: child,
      edge_type: "parent-of",
    };
    harness = await folderHarness("folder-edge-held-unshown", {
      items: edgeRows([titled(project, "One"), titled(child, "Child")], []),
      events: [
        (): Answer =>
          copyReplay("2", [
            edgeEvent("2", "edge.created", wireEdge(parentEdge)),
          ]),
        copyHeadRead("3"),
      ],
    });
    const door = new EdgeDoor();
    scriptFolderWrites(harness, { edges: door });
    expect((await harness.folder.pull()).ok).toBe(true);
    door.hold(parentEdge);
    expect((await harness.folder.device().catchUp()).ok).toBe(true);
    edit(harness, "Child.md", /marfa_id:/, 'child-of: "[[Later]]"\nmarfa_id:');
    const held = await harness.folder.push();
    expect(held.ok, JSON.stringify(held)).toBe(true);
    if (!held.ok) return;
    expect(held.value.scan.flagged[0]?.reason).toContain(
      "[[Later]] in its child-of line matches no item",
    );

    put(harness, "Later.md", "Later.\n");
    const resolved = await harness.folder.push();
    expect(resolved.ok, JSON.stringify(resolved)).toBe(true);
    if (!resolved.ok) return;
    expect(
      resolved.value.scan.flagged.map((file) => [file.path, file.flag]),
    ).toEqual([["Child.md", "edges"]]);
    expect(resolved.value.scan.flagged[0]?.reason).toContain(
      "which the file has not shown yet",
    );
    expect(sentEdgeWrites(harness)).toEqual([]);
    expect(heldEdges(door)).toEqual([`${project} parent-of ${child}`]);

    // The witness: once the file shows the parent, the same name moves it. The text edit has the parent's line written under a new version line, which no buffer read before it carries (`folder-documents/old-buffer-edges`).
    edit(harness, "Child.md", 'child-of: "[[Later]]"\n', "");
    edit(harness, "Child.md", /Child\n$/, "Child, edited\n");
    expect((await harness.folder.push()).ok).toBe(true);
    edit(harness, "Child.md", "[[One]]", "[[Later]]");
    expect((await harness.folder.push()).ok).toBe(true);
    const later = String(
      sentCreates(harness).find(
        (sent) =>
          (sent.properties as Record<string, unknown>).title === "Later",
      )?.id,
    );
    expect(heldEdges(door)).toEqual([`${later} parent-of ${child}`]);
  });

  it("keeps a typed has-attachment to an image the copy does not hold", async () => {
    const image = "01a00000-0000-7000-8000-00000000e10c";
    const made = await edgeHarness(
      "folder-edge-typed-attachment",
      [
        titled(alpha, "Host"),
        {
          id: image,
          type: "core.file.image",
          properties: {
            title: "picture.png",
            blob_ref: hashOf(Buffer.from("a picture")),
            mime_type: "image/png",
          },
        },
      ],
      [],
    );
    harness = made.harness;
    scriptBlob(harness.server, Buffer.from("a picture"));
    expect((await harness.folder.pull()).ok).toBe(true);
    edit(
      harness,
      "Host.md",
      /marfa_id:/,
      'has-attachment: "[[picture.png]]"\nmarfa_id:',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(heldEdges(made.door)).toEqual([`${image} attached-to ${alpha}`]);
    expect(
      frontOf(harness, "Host.md"),
      "the pull erased a line whose edge it made, so the edge is shown in no file",
    ).toContain("has-attachment");
    expect(
      readFileSync(join(harness.dir, "picture.png"), "utf8"),
      "the file the line attached was not written beside its document",
    ).toBe("a picture");
  });

  it("resolves a name by its file's name, and keeps it as typed", async () => {
    const made = await edgeHarness(
      "folder-edge-file-name",
      [titled(alpha, "Alpha")],
      [],
    );
    harness = made.harness;
    put(harness, "notes/g-file.md", "---\ntitle: Different\n---\nnamed so\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const target = String(sentCreates(harness)[0]?.id);
    put(harness, "New.md", '---\nabout: "[[g-file]]"\n---\nby its file\n');
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentEdgeWrites(harness),
      "a name matching a file here, and no title, was not read as that file's item",
    ).toEqual([
      `create ${String(sentCreates(harness)[1]?.id)} about ${target}`,
    ]);
    expect(
      frontOf(harness, "New.md"),
      "the pull wrote the target's title over the file name the person typed",
    ).toContain('"[[g-file]]"');
  });

  it("resolves body links by title and nested filename without repeating references on pull", async () => {
    const made = await edgeHarness("folder-body-names", [], []);
    harness = made.harness;
    put(
      harness,
      "projects/file-name.md",
      "---\ntitle: A different title\n---\ntarget\n",
    );
    put(
      harness,
      "Source.md",
      "---\ntitle: Source\n---\n[[file-name#Heading|shown]] [[A different title]] [[projects/file-name.md#Heading]] [[#local]]\n",
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.scan.flagged).toEqual([]);
    const creates = sentCreates(harness);
    const target = String(
      creates.find(
        (row) =>
          (row.properties as Record<string, unknown>).title ===
          "A different title",
      )?.id,
    );
    const source = String(
      creates.find(
        (row) => (row.properties as Record<string, unknown>).title === "Source",
      )?.id,
    );
    expect(heldEdges(made.door)).toEqual([`${source} references ${target}`]);
    expect(frontOf(harness, "Source.md")).not.toContain("references:");
    expect(bodyOf(harness, "Source.md")).toContain(
      "[[file-name#Heading|shown]]",
    );
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(frontOf(harness, "Source.md")).not.toContain("references:");
    edit(harness, "Source.md", bodyOf(harness, "Source.md"), "links removed\n");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(heldEdges(made.door)).toEqual([]);
  });

  it("writes no edge of a body link while the references line beside it is held, and both once the line resolves", async () => {
    const made = await edgeHarness(
      "folder-body-held-line",
      [titled(alpha, "Alpha")],
      [],
    );
    harness = made.harness;
    put(
      harness,
      "Source.md",
      '---\nreferences: "[[Missing]]"\n---\nsee [[Alpha]]\n',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
    ).toEqual([["Source.md", "edges"]]);
    expect(pushed.value.scan.flagged[0]?.reason).toContain(
      "[[Missing]] in its references line matches no item",
    );
    expect(
      sentEdgeWrites(harness),
      "a body link made its edge while a references line stood the type down",
    ).toEqual([]);

    // The witness: the same file, unedited, once the line resolves.
    put(harness, "Missing.md", "Found.\n");
    const resolved = await harness.folder.push();
    expect(resolved.ok, JSON.stringify(resolved)).toBe(true);
    if (!resolved.ok) return;
    expect(resolved.value.scan.flagged).toEqual([]);
    const idOf = (title: string) =>
      String(
        sentCreates(harness!).find(
          (sent) =>
            (sent.properties as Record<string, unknown>).title === title,
        )?.id,
      );
    expect(sentEdgeWrites(harness).sort()).toEqual(
      [
        `create ${idOf("Source")} references ${alpha}`,
        `create ${idOf("Source")} references ${idOf("Missing")}`,
      ].sort(),
    );
  });

  it("writes no edge of a body link beside a references line not written as a name, and the edge once the line is gone", async () => {
    const made = await edgeHarness(
      "folder-body-unwritten-line",
      [titled(alpha, "Alpha")],
      [],
    );
    harness = made.harness;
    put(
      harness,
      "Source.md",
      "---\nreferences: plain words\n---\nsee [[Alpha]]\n",
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
    ).toEqual([["Source.md", "edges"]]);
    expect(sentEdgeWrites(harness)).toEqual([]);

    // The witness: the same body makes its edge once the line is gone.
    edit(harness, "Source.md", "references: plain words\n", "");
    const cleared = await harness.folder.push();
    expect(cleared.ok, JSON.stringify(cleared)).toBe(true);
    if (!cleared.ok) return;
    expect(cleared.value.scan.flagged).toEqual([]);
    const source = String(
      sentCreates(harness).find(
        (sent) =>
          (sent.properties as Record<string, unknown>).title === "Source",
      )?.id,
    );
    expect(sentEdgeWrites(harness)).toEqual([
      `create ${source} references ${alpha}`,
    ]);
  });

  it("flags a held name that resolves to an edge the device refuses, and writes nothing", async () => {
    const made = await edgeHarness(
      "folder-edge-held-refused",
      [titled(project, "Aaa"), titled(child, "Bbb"), titled(other, "Ccc")],
      [
        {
          id: "01a00000-0000-7000-8000-00000000e1f1",
          from_id: project,
          to_id: child,
          edge_type: "parent-of",
        },
      ],
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    edit(harness, "Aaa.md", /marfa_id:/, 'child-of: "[[Later]]"\nmarfa_id:');
    const held = await harness.folder.push();
    expect(held.ok, JSON.stringify(held)).toBe(true);
    if (!held.ok) return;
    expect(held.value.scan.flagged[0]?.reason).toContain(
      "[[Later]] in its child-of line matches no item",
    );

    edit(harness, "Bbb.md", "title: Bbb", "title: Later");
    const refused = await harness.folder.push();
    expect(refused.ok, JSON.stringify(refused)).toBe(true);
    if (!refused.ok) return;
    expect(
      refused.value.scan.flagged.map((file) => [file.path, file.flag]),
    ).toEqual([["Aaa.md", "refused"]]);
    expect(refused.value.scan.flagged[0]?.reason).toContain("edge_cycle");
    expect(sentEdgeWrites(harness)).toEqual([]);

    // The witness: the same line, naming an item with no such cycle.
    edit(harness, "Aaa.md", "[[Later]]", "[[Ccc]]");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toEqual([
      `create ${other} parent-of ${project}`,
    ]);
  });

  it("reports missing body links and preserves removals until all links resolve", async () => {
    const made = await edgeHarness(
      "folder-body-missing",
      [titled(alpha, "Alpha"), titled(beta, "Beta")],
      [],
    );
    harness = made.harness;
    put(harness, "Source.md", "---\ntitle: Source\n---\n[[Alpha]] [[Beta]]\n");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(heldEdges(made.door)).toHaveLength(2);
    edit(harness, "Source.md", "[[Alpha]] [[Beta]]", "[[Alpha]] [[Nowhere]]");
    const missing = await harness.folder.push();
    expect(missing.ok, JSON.stringify(missing)).toBe(true);
    if (!missing.ok) return;
    expect(missing.value.scan.flagged).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          path: "Source.md",
          flag: "edges",
          reason: expect.stringContaining(
            "[[Nowhere]] in its body matches no item",
          ),
        }),
      ]),
    );
    expect(heldEdges(made.door)).toHaveLength(2);
    expect(bodyOf(harness, "Source.md")).toContain("[[Nowhere]]");
    edit(harness, "Source.md", " [[Nowhere]]", "");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(heldEdges(made.door)).toEqual([
      `${String(sentCreates(harness)[0]?.id)} references ${alpha}`,
    ]);
  });

  it("links the item a table cell link names, and holds one that names nothing under that name", async () => {
    const made = await edgeHarness(
      "folder-body-table-pipe",
      [titled(alpha, "Alpha")],
      [],
    );
    harness = made.harness;
    const table = (cell: string) =>
      `---\ntitle: Source\n---\n| h |\n| - |\n| ${cell} |\n`;
    put(harness, "Source.md", table("[[Alpha\\|shown]]"));
    const resolved = await harness.folder.push();
    expect(resolved.ok, JSON.stringify(resolved)).toBe(true);
    if (!resolved.ok) return;
    expect(resolved.value.scan.flagged).toEqual([]);
    const source = String(sentCreates(harness)[0]?.id);
    expect(heldEdges(made.door)).toEqual([`${source} references ${alpha}`]);
    expect(bodyOf(harness, "Source.md")).toBe(
      "| h |\n| - |\n| [[Alpha\\|shown]] |\n",
    );

    edit(harness, "Source.md", "[[Alpha\\|shown]]", "[[Nothing\\|Label]]");
    const held = await harness.folder.push();
    expect(held.ok, JSON.stringify(held)).toBe(true);
    if (!held.ok) return;
    expect(held.value.scan.flagged).toEqual([
      expect.objectContaining({
        path: "Source.md",
        flag: "edges",
        reason: expect.stringContaining(
          "[[Nothing|Label]] in its body matches no item",
        ),
      }),
    ]);

    put(harness, "Nothing.md", "---\ntitle: Nothing\n---\nHere now.\n");
    const arrived = await harness.folder.push();
    expect(arrived.ok, JSON.stringify(arrived)).toBe(true);
    if (!arrived.ok) return;
    expect(arrived.value.scan.flagged).toEqual([]);
    const nothing = String(
      sentCreates(harness).find(
        (row) =>
          (row.properties as Record<string, unknown>).title === "Nothing",
      )?.id,
    );
    expect(heldEdges(made.door)).toEqual([`${source} references ${nothing}`]);
    expect(bodyOf(harness, "Source.md")).toBe(
      "| h |\n| - |\n| [[Nothing\\|Label]] |\n",
    );
  });

  it("reads a link's backslash as text outside a table", async () => {
    const made = await edgeHarness(
      "folder-body-no-table",
      [titled(alpha, "Alpha")],
      [],
    );
    harness = made.harness;
    // The witness: the same line under a delimiter row makes the edge.
    put(
      harness,
      "Witness.md",
      "---\ntitle: Witness\n---\n| [[Alpha\\|shown]] |\n| - |\n| [[Alpha\\|shown]] |\n",
    );
    put(
      harness,
      "Source.md",
      "---\ntitle: Source\n---\nSee [[Alpha\\|shown]].\n\n| [[Alpha\\|shown]] |\n| b |\n",
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.scan.flagged).toEqual([
      expect.objectContaining({
        path: "Source.md",
        flag: "edges",
        reason: expect.stringContaining(
          "[[Alpha\\|shown]] in its body matches no item",
        ),
      }),
    ]);
    const witness = String(
      sentCreates(harness).find(
        (row) =>
          (row.properties as Record<string, unknown>).title === "Witness",
      )?.id,
    );
    expect(heldEdges(made.door)).toEqual([`${witness} references ${alpha}`]);
  });

  it("ignores body links in code and comments while sending visible links", async () => {
    const made = await edgeHarness(
      "folder-body-code",
      [titled(alpha, "Alpha"), titled(beta, "Beta")],
      [],
    );
    harness = made.harness;
    put(harness, "Source.md", "---\ntitle: Source\n---\n[[Alpha]] [[Beta]]\n");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(heldEdges(made.door)).toHaveLength(2);
    edit(
      harness,
      "Source.md",
      "[[Alpha]] [[Beta]]",
      "[[Alpha]] `[[Beta]]` <!-- [[Beta]] --> %% [[Beta]] %%\n```md\n[[Beta]]\n```\n~~~\n[[Beta]]\n~~~\n[[#local]]",
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.scan.flagged).toEqual([]);
    expect(heldEdges(made.door)).toEqual([
      `${String(sentCreates(harness)[0]?.id)} references ${alpha}`,
    ]);
    expect(frontOf(harness, "Source.md")).not.toContain("references:");
  });

  it.each([
    ["inline triple backticks", "```literal```\n[[Alpha]] `[[Beta]]`\n"],
    ["multiline code spans", "`first\n[[Beta]]\nlast`\n[[Alpha]]\n"],
    ["quoted fences", "> ```\n> [[Beta]]\n> ```\n\n[[Alpha]]\n"],
  ])(
    "keeps visible references and removes code-only references with %s",
    async (_name, body) => {
      const made = await edgeHarness(
        "folder-body-code-boundary",
        [titled(alpha, "Alpha"), titled(beta, "Beta")],
        [],
      );
      harness = made.harness;
      put(
        harness,
        "Source.md",
        "---\ntitle: Source\n---\n[[Alpha]] [[Beta]]\n",
      );
      expect((await harness.folder.push()).ok).toBe(true);
      expect(heldEdges(made.door)).toHaveLength(2);
      edit(harness, "Source.md", "[[Alpha]] [[Beta]]\n", body);
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(pushed.value.scan.flagged).toEqual([]);
      expect(heldEdges(made.door)).toEqual([
        `${String(sentCreates(harness)[0]?.id)} references ${alpha}`,
      ]);
      expect(bodyOf(harness, "Source.md")).toBe(body);
    },
  );

  it("reports ambiguous body links including whole names with heading or alias marks", async () => {
    const made = await edgeHarness(
      "folder-body-ambiguous",
      [
        titled(alpha, "Shared"),
        titled(beta, "Shared"),
        titled(gamma, "C"),
        titled(third, "C# notes"),
        titled(project, "C|shown"),
      ],
      [],
    );
    harness = made.harness;
    put(
      harness,
      "Source.md",
      "---\ntitle: Source\n---\n[[Shared]] [[C# notes]] [[C|shown]]\n",
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    const reason =
      pushed.value.scan.flagged.find((row) => row.path === "Source.md")
        ?.reason ?? "";
    for (const raw of ["Shared", "C# notes", "C|shown"])
      expect(reason).toContain(
        `[[${raw}]] in its body matches more than one item`,
      );
    expect(sentEdgeWrites(harness)).toEqual([]);
    edit(
      harness,
      "Source.md",
      "[[Shared]] [[C# notes]] [[C|shown]]",
      `[[${alpha}]] [[${third}#Heading]]`,
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(heldEdges(made.door)).toHaveLength(2);
  });

  it("waits for body link lookups and retries them when the server returns", async () => {
    const made = await edgeHarness(
      "folder-body-waits",
      [titled(alpha, "Only on server", "core.bookmark")],
      [],
    );
    harness = made.harness;
    put(
      harness,
      "Source.md",
      "---\ntitle: Source\n---\n[[Only on server#Heading|shown]]\n",
    );
    const scanned = await harness.folder.scan();
    expect(scanned.ok && scanned.value.flagged[0]?.reason).toContain(
      "once the server can be asked",
    );
    await harness.server.offline();
    const offline = await harness.folder.push();
    await harness.server.online();
    expect(offline.ok, JSON.stringify(offline)).toBe(true);
    expect(sentEdgeWrites(harness)).toEqual([]);
    const online = await harness.folder.push();
    expect(online.ok, JSON.stringify(online)).toBe(true);
    expect(heldEdges(made.door)).toEqual([
      `${String(sentCreates(harness)[0]?.id)} references ${alpha}`,
    ]);
    expect(frontOf(harness, "Source.md")).not.toContain("references:");
    edit(harness, "Source.md", "[[Only on server#Heading|shown]]", "gone");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(heldEdges(made.door)).toEqual([]);
  });

  it("does not choose between existing references answering to the same body name", async () => {
    const made = await edgeHarness(
      "folder-body-existing-ambiguous",
      [titled(alpha, "Alpha"), titled(beta, "Shared"), titled(gamma, "Shared")],
      [
        {
          id: "01a00000-0000-7000-8000-00000000e1a1",
          from_id: alpha,
          to_id: beta,
          edge_type: "references",
        },
        {
          id: "01a00000-0000-7000-8000-00000000e1a2",
          from_id: alpha,
          to_id: gamma,
          edge_type: "references",
        },
      ],
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(heldEdges(made.door)).toHaveLength(2);
    edit(harness, "Alpha.md", /references:[\s\S]*?(?=marfa_id:)/, "");
    edit(harness, "Alpha.md", "\n---\nAlpha\n", "\n---\n[[Shared]]\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.find((row) => row.path === "Alpha.md")?.reason,
      JSON.stringify(pushed),
    ).toContain("matches more than one item");
    expect(heldEdges(made.door)).toHaveLength(2);
  });

  it("flags a name more common than the lookup lists as matching more than one item", async () => {
    // Bookmarks are outside the copy, so only the server holds them.
    const common = Array.from({ length: 21 }, (_, n) =>
      titled(
        `01a00000-0000-7000-8000-00000000f${String(n).padStart(3, "0")}`,
        "Common",
        "core.bookmark",
      ),
    );
    harness = await folderHarness("folder-edge-common", {
      items: edgeRows([titled(alpha, "Alpha"), ...common], []),
    });
    scriptFolderWrites(harness);
    put(harness, "New.md", '---\nabout: "[[Common]]"\n---\nso common\n');
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.scan.flagged[0]?.reason).toContain(
      "matches more than one item",
    );
    expect(sentEdgeWrites(harness)).toEqual([]);
  });

  it("counts an archived match only the server holds, and none in the bin", async () => {
    const filed = "01a00000-0000-7000-8000-00000000e10d";
    const binned = "01a00000-0000-7000-8000-00000000e10e";
    const made = await edgeHarness(
      "folder-edge-states",
      [
        titled(alpha, "Alpha"),
        { ...titled(filed, "Filed away", "core.bookmark"), state: "archived" },
        { ...titled(binned, "Binned", "core.bookmark"), state: "trashed" },
      ],
      [],
    );
    harness = made.harness;
    put(harness, "One.md", '---\nabout: "[[Filed away]]"\n---\none\n');
    put(harness, "Two.md", '---\nabout: "[[Binned]]"\n---\ntwo\n');
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentEdgeWrites(harness),
      "an archived item only the server holds was not found, or one in the bin was",
    ).toEqual([`create ${String(sentCreates(harness)[0]?.id)} about ${filed}`]);
    expect(pushed.value.scan.flagged.map((file) => file.path)).toEqual([
      "Two.md",
    ]);
  });

  it("matches a title only in the property its type keeps it in", async () => {
    const passage = "01a00000-0000-7000-8000-00000000e10f";
    const made = await edgeHarness(
      "folder-edge-title-field",
      [
        titled(beta, "Solo"),
        {
          id: passage,
          type: "user.passage",
          properties: { text: "a passage", title: "Solo", note: "n" },
        },
      ],
      [],
      { catalog: typeCatalog([PASSAGE_TYPE]) },
    );
    harness = made.harness;
    put(harness, "New.md", '---\nabout: "[[Solo]]"\n---\nwhich\n');
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentEdgeWrites(harness),
      "a property named title on a type whose title lives elsewhere was read as its title",
    ).toEqual([`create ${String(sentCreates(harness)[0]?.id)} about ${beta}`]);
  });

  it("waits for the server to resolve a name, and resolves it at the next pass that reaches it", async () => {
    const made = await edgeHarness(
      "folder-edge-waits",
      [titled(alpha, "Alpha")],
      [],
    );
    harness = made.harness;
    put(harness, "New.md", '---\nabout: "[[Alpha]]"\n---\nsoon\n');
    const scanned = await harness.folder.scan();
    expect(scanned.ok && scanned.value.flagged[0]?.reason).toContain(
      "once the server can be asked",
    );
    await harness.server.offline();
    const offline = await harness.folder.push();
    await harness.server.online();
    expect(offline.ok, JSON.stringify(offline)).toBe(true);
    expect(sentEdgeWrites(harness)).toEqual([]);
    const online = await harness.folder.push();
    expect(online.ok, JSON.stringify(online)).toBe(true);
    expect(
      sentEdgeWrites(harness),
      "a name that waited for the server was never asked again",
    ).toEqual([`create ${String(sentCreates(harness)[0]?.id)} about ${alpha}`]);
  });

  it("writes by id a title a link cannot hold", async () => {
    const made = await edgeHarness(
      "folder-edge-unlinkable",
      [titled(alpha, "Alpha"), titled(beta, "C# notes")],
      [
        {
          id: "01a00000-0000-7000-8000-00000000e1f1",
          from_id: alpha,
          to_id: beta,
          edge_type: "about",
        },
      ],
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(
      frontOf(harness, "Alpha.md"),
      "a title a link reads otherwise was written as a link",
    ).toContain(`"[[${beta}]]"`);
  });

  it("writes an edge of a type no file writes in no file, and flags a line naming it", async () => {
    const edge = {
      id: "01a00000-0000-7000-8000-00000000e1e9",
      from_id: alpha,
      to_id: beta,
      edge_type: "unwritten",
    };
    const catalog = (written_from: "none" | "from") =>
      edgeTypeCatalog([edgeType("unwritten", { written_from })]);
    // The witness: the same edge of a type written from its from end is a line.
    const witness = await edgeHarness(
      "folder-edge-written",
      [titled(alpha, "Alpha"), titled(beta, "Beta")],
      [edge],
      { edgeTypes: () => catalog("from") },
    );
    harness = witness.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(frontOf(harness, "Alpha.md")).toContain("unwritten:");
    await harness.stop();

    const made = await edgeHarness(
      "folder-edge-unwritten",
      [titled(alpha, "Alpha"), titled(beta, "Beta")],
      [edge],
      { edgeTypes: () => catalog("none") },
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    for (const name of ["Alpha.md", "Beta.md"]) {
      expect(read(harness, name), name).not.toMatch(/unwritten|\[\[/);
    }

    put(harness, "New.md", '---\nunwritten: "[[Alpha]]"\n---\nbody\n');
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.scan.flagged[0]?.reason ?? "").toContain(
      "unwritten line is not read: no file writes unwritten edges",
    );
    expect(sentEdgeWrites(harness)).toEqual([]);
  });

  it("flags an in-folder line and a line naming its own item", async () => {
    const made = await edgeHarness(
      "folder-edge-own-item",
      [titled(alpha, "Alpha")],
      [],
    );
    harness = made.harness;
    put(
      harness,
      "New.md",
      '---\nin-folder: "[[Alpha]]"\nabout: "[[New]]"\n---\nitself\n',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    const reason = pushed.value.scan.flagged[0]?.reason ?? "";
    expect(reason).toContain("in-folder line is not read");
    expect(reason).toContain("names this file's own item");
    expect(sentEdgeWrites(harness)).toEqual([]);
  });

  it("holds a file whose line's edge is refused, and says it beside a name it cannot resolve", async () => {
    const made = await edgeHarness(
      "folder-edge-both-flags",
      [titled(alpha, "Alpha"), titled(beta, "Beta")],
      [],
    );
    harness = made.harness;
    made.door.placing = (edge) =>
      edge.edge_type === "about"
        ? answers.edgePermissionDenied("about")
        : undefined;
    put(
      harness,
      "New.md",
      '---\nabout: "[[Beta]]"\nreferences: "[[Nowhere]]"\n---\ntwo ways\n',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.pull?.flagged
        .filter((file) => file.path === "New.md")
        .map((file) => file.flag)
        .sort(),
      "a refused edge, beside a name that resolves to nothing, was not both said",
    ).toEqual(["edges", "refused"]);
  });

  it("holds a pin while a line names its item, and lets go only a pin it made", async () => {
    const kept = "01a00000-0000-7000-8000-00000000e110";
    const manual = "01a00000-0000-7000-8000-00000000e111";
    let archived: Record<string, unknown> = {};
    const made = await edgeHarness(
      "folder-edge-pins",
      [
        titled(alpha, "Alpha"),
        titled(beta, "Beta"),
        titled(kept, "Kept", "core.bookmark"),
        titled(manual, "Manual", "core.bookmark"),
      ],
      [alpha, kept, manual, beta].slice(1).map((target, at) => ({
        id: `01a00000-0000-7000-8000-00000000e1f${String(at + 2)}`,
        from_id: alpha,
        to_id: target,
        edge_type: "about",
      })),
      {
        settings: { query: { types: ["core.note"], state: ["active"] } },
        events: [
          ...checkedThenCaught((): Answer =>
            copyReplay("2", [copyItemEvent("2", "item.updated", archived)]),
          ),
          copyHeadRead("3"),
        ],
      },
    );
    harness = made.harness;
    const device = harness.folder.device();
    expect((await device.pin(manual)).ok).toBe(true);
    expect((await harness.folder.pull()).ok).toBe(true);
    const pinned = async () => {
      const status = await device.status();
      return status.ok ? status.value.pinned : [];
    };
    expect(await pinned()).toEqual(expect.arrayContaining([kept, manual]));

    archived = wireItem({ ...titled(beta, "Beta"), state: "archived" });
    expect((await harness.folder.push()).ok).toBe(true);
    expect(existsSync(join(harness.dir, "Beta.md"))).toBe(false);
    expect(
      await pinned(),
      "the binding took a pin a line still holds",
    ).toContain(beta);

    edit(harness, "Alpha.md", '  - "[[Kept]]"\n', "");
    edit(harness, "Alpha.md", '  - "[[Manual]]"\n', "");
    expect((await harness.folder.push()).ok).toBe(true);
    const after = await pinned();
    expect(after, "a pin no line holds was kept").not.toContain(kept);
    expect(after, "a line let go of a pin somebody else made").toContain(
      manual,
    );
  });

  it("keeps a typed alias as typed, and flags a name that reads two ways", async () => {
    const hash = "01a00000-0000-7000-8000-00000000e112";
    const made = await edgeHarness(
      "folder-edge-alias",
      [
        titled(alpha, "Alpha"),
        titled(beta, "Beta"),
        titled(gamma, "C"),
        titled(hash, "C# notes"),
      ],
      [],
    );
    harness = made.harness;
    put(harness, "One.md", '---\nabout: "[[Beta|the beta]]"\n---\none\n');
    put(harness, "Two.md", '---\nabout: "[[C# notes]]"\n---\ntwo\n');
    put(
      harness,
      "Three.md",
      `---\nchild-of:\n  - "[[Alpha]]"\n  - "[[${alpha}]]"\n---\nthree\n`,
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    const id = (title: string) =>
      String(
        sentCreates(harness!).find(
          (sent) =>
            (sent.properties as Record<string, unknown>).title === title,
        )?.id,
      );
    expect(sentEdgeWrites(harness).sort()).toEqual(
      [
        `create ${id("One")} about ${beta}`,
        `create ${alpha} parent-of ${id("Three")}`,
      ].sort(),
    );
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
      "a name read two ways was guessed",
    ).toEqual([["Two.md", "edges"]]);
    expect(
      frontOf(harness, "One.md"),
      "the pull rewrote the alias the person typed",
    ).toContain('"[[Beta|the beta]]"');
  });

  it("takes a delete of an edge already gone as done", async () => {
    const gone = "01a00000-0000-7000-8000-00000000e1f6";
    const made = await edgeHarness(
      "folder-edge-gone",
      [titled(alpha, "Alpha"), titled(beta, "Beta"), titled(gamma, "Gamma")],
      [
        {
          id: "01a00000-0000-7000-8000-00000000e1f5",
          from_id: alpha,
          to_id: beta,
          edge_type: "about",
        },
        { id: gone, from_id: alpha, to_id: gamma, edge_type: "about" },
      ],
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    made.door.edges.delete(gone);
    edit(harness, "Alpha.md", '  - "[[Gamma]]"\n', "");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(sentEdgeWrites(harness)).toEqual([`delete ${gone}`]);
    expect(
      pushed.ok && pushed.value.pull?.flagged,
      "a delete of an edge already gone held its file for good",
    ).toEqual([]);
  });

  it("replaces the to item of an edge that holds one in one step", async () => {
    const parentEdge = "01a00000-0000-7000-8000-00000000e1ec";
    const threadEdge = "01a00000-0000-7000-8000-00000000e1ee";
    const made = await edgeHarness(
      "folder-edge-replace",
      [
        titled(project, "One"),
        titled(other, "Two"),
        titled(child, "Child"),
        titled(alpha, "Alpha"),
        titled(beta, "Beta"),
      ],
      [
        {
          id: parentEdge,
          from_id: project,
          to_id: child,
          edge_type: "parent-of",
          properties: { since: "spring" },
        },
        {
          id: threadEdge,
          from_id: child,
          to_id: alpha,
          edge_type: "in-thread",
        },
      ],
    );
    harness = made.harness;
    const door = made.door;
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(frontOf(harness, "Child.md")).toContain('in-thread: "[[Alpha]]"');

    edit(harness, "Child.md", "[[One]]", "[[Two]]");
    edit(harness, "Child.md", "[[Alpha]]", "[[Beta]]");
    const moved = await harness.folder.push();
    expect(moved.ok, JSON.stringify(moved)).toBe(true);
    if (!moved.ok) return;
    expect(
      sentEdgeWrites(harness).sort(),
      "the replacement was not sent as one write moving the edge's other end",
    ).toEqual(
      [
        `move ${parentEdge} source ${other}`,
        `move ${threadEdge} target ${beta}`,
      ].sort(),
    );
    expect(heldEdges(door)).toEqual(
      [`${other} parent-of ${child}`, `${child} in-thread ${beta}`].sort(),
    );
    expect(
      door.edges.get(parentEdge)?.properties,
      "the edge moved lost the properties it carried",
    ).toEqual({ since: "spring" });
    const parentsAt = (held: string[]) =>
      held.filter((edge) => edge.endsWith(` parent-of ${child}`)).length;
    expect(
      door.history.map(parentsAt),
      "the server held the child with no parent, or two, between writes",
    ).toEqual(door.history.map(() => 1));
    expect(
      moved.value.pull?.flagged,
      "a replacement taken by the server held its file",
    ).toEqual([]);
    expect(frontOf(harness, "Child.md")).toContain('child-of: "[[Two]]"');

    // The witness: the door's history sees an end emptied where a write empties it. The text edit has the line the move wrote rewritten under a new version line, which no buffer read before the move carries (`folder-documents/old-buffer-edges`).
    edit(harness, "Child.md", /Child\n$/, "Child, edited\n");
    expect((await harness.folder.push()).ok).toBe(true);
    edit(harness, "Child.md", 'child-of: "[[Two]]"\n', "");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toContain(`delete ${parentEdge}`);
    expect(door.history.map(parentsAt).at(-1)).toBe(0);
  });

  it("keeps the old edge where the replace is refused", async () => {
    const parentEdge = "01a00000-0000-7000-8000-00000000e1f7";
    const threadEdge = "01a00000-0000-7000-8000-00000000e1fc";
    const made = await edgeHarness(
      "folder-edge-replace-refused",
      [
        titled(project, "One"),
        titled(other, "Two"),
        titled(third, "Three"),
        titled(child, "Child"),
        titled(alpha, "Alpha"),
        titled(beta, "Beta"),
        titled(gamma, "Gamma"),
      ],
      [
        {
          id: parentEdge,
          from_id: project,
          to_id: child,
          edge_type: "parent-of",
        },
        {
          id: threadEdge,
          from_id: child,
          to_id: alpha,
          edge_type: "in-thread",
        },
      ],
    );
    harness = made.harness;
    const door = made.door;
    expect((await harness.folder.pull()).ok).toBe(true);

    door.placing = (edge) =>
      (edge.edge_type === "parent-of" && edge.from_id === other) ||
      (edge.edge_type === "in-thread" && edge.to_id === beta)
        ? answers.edgePermissionDenied(edge.edge_type)
        : undefined;
    edit(harness, "Child.md", "[[One]]", "[[Two]]");
    edit(harness, "Child.md", "[[Alpha]]", "[[Beta]]");
    const refused = await harness.folder.push();
    expect(refused.ok, JSON.stringify(refused)).toBe(true);
    if (!refused.ok) return;
    expect(sentEdgeWrites(harness).sort()).toEqual(
      [
        `move ${parentEdge} source ${other}`,
        `move ${threadEdge} target ${beta}`,
      ].sort(),
    );
    expect(
      heldEdges(door),
      "a refused move left the child without the edge it had",
    ).toEqual(
      [`${project} parent-of ${child}`, `${child} in-thread ${alpha}`].sort(),
    );
    expect(
      refused.value.pull?.flagged.map((file) => [file.path, file.flag]),
      "the file whose line was refused was not flagged",
    ).toEqual([["Child.md", "refused"]]);
    expect(refused.value.pull?.flagged[0]?.reason).toContain(
      "edge_type_not_permitted",
    );
    expect(read(harness, "Child.md")).toContain('child-of: "[[Two]]"');
    const local = await harness.folder.device().text(["edges", "to", child]);
    expect(
      local.ok && local.value,
      "the copy kept the refused parent rather than the one the server holds",
    ).toContain(project);

    // The witness that the record names each old edge again: the next change
    // moves each from there, in one step, and the file is held no longer.
    door.placing = undefined;
    edit(harness, "Child.md", "[[Two]]", "[[Three]]");
    edit(harness, "Child.md", "[[Beta]]", "[[Gamma]]");
    const next = await harness.folder.push();
    expect(next.ok, JSON.stringify(next)).toBe(true);
    if (!next.ok) return;
    expect(sentEdgeWrites(harness).slice(2).sort()).toEqual(
      [
        `move ${parentEdge} source ${third}`,
        `move ${threadEdge} target ${gamma}`,
      ].sort(),
    );
    expect(heldEdges(door)).toEqual(
      [`${third} parent-of ${child}`, `${child} in-thread ${gamma}`].sort(),
    );
    expect(next.value.pull?.flagged).toEqual([]);
  });

  it("holds a file whose move a plain device drain saw refused", async () => {
    const parentEdge = "01a00000-0000-7000-8000-00000000e1f8";
    const made = await edgeHarness(
      "folder-edge-replace-device-drain",
      [
        titled(project, "One"),
        titled(other, "Two"),
        titled(third, "Three"),
        titled(child, "Child"),
      ],
      [
        {
          id: parentEdge,
          from_id: project,
          to_id: child,
          edge_type: "parent-of",
        },
      ],
    );
    harness = made.harness;
    const door = made.door;
    expect((await harness.folder.pull()).ok).toBe(true);

    door.placing = (edge) =>
      edge.edge_type === "parent-of" && edge.from_id === other
        ? answers.edgePermissionDenied("parent-of")
        : undefined;
    // By id, which a scan with no server resolves from the copy.
    edit(harness, "Child.md", "[[One]]", `[[${other}]]`);
    expect((await harness.folder.scan()).ok).toBe(true);
    expect((await harness.folder.device().drain()).ok).toBe(true);
    // The witness: the plain drain sent the move and the server refused it.
    expect(sentEdgeWrites(harness)).toEqual([
      `move ${parentEdge} source ${other}`,
    ]);
    expect(heldEdges(door)).toEqual([`${project} parent-of ${child}`]);

    const next = await harness.folder.push();
    expect(next.ok, JSON.stringify(next)).toBe(true);
    if (!next.ok) return;
    expect(
      next.value.pull?.flagged.map((file) => [file.path, file.flag]),
      "a move refused under a plain device drain never held its file",
    ).toEqual([["Child.md", "refused"]]);

    door.placing = undefined;
    edit(harness, "Child.md", `[[${other}]]`, "[[Three]]");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness).at(-1)).toBe(
      `move ${parentEdge} source ${third}`,
    );
    expect(heldEdges(door)).toEqual([`${third} parent-of ${child}`]);
  });

  it("makes the edge a line asks for where its move finds the edge deleted elsewhere", async () => {
    const parentEdge = "01a00000-0000-7000-8000-00000000e1f9";
    const made = await edgeHarness(
      "folder-edge-replace-gone",
      [titled(project, "One"), titled(other, "Two"), titled(child, "Child")],
      [
        {
          id: parentEdge,
          from_id: project,
          to_id: child,
          edge_type: "parent-of",
          properties: { since: "spring" },
        },
      ],
    );
    harness = made.harness;
    const door = made.door;
    expect((await harness.folder.pull()).ok).toBe(true);

    door.edges.delete(parentEdge);
    edit(harness, "Child.md", "[[One]]", "[[Two]]");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    // The witness: the move was sent and answered that the edge is gone.
    expect(sentEdgeWrites(harness)[0]).toBe(
      `move ${parentEdge} source ${other}`,
    );
    expect(
      heldEdges(door),
      "the child was left with no parent though its line names one",
    ).toEqual([`${other} parent-of ${child}`]);
    expect(
      [...door.edges.values()].find((edge) => edge.edge_type === "parent-of")
        ?.properties,
      "the edge made in the deleted one's place lost the properties the copy held",
    ).toEqual({ since: "spring" });
    expect(pushed.value.pull?.flagged).toEqual([]);
  });

  it("makes the edge a gone move's line asks for at the next drain, where the first one stops", async () => {
    const parentEdge = "01a00000-0000-7000-8000-00000000e1fb";
    const made = await edgeHarness(
      "folder-edge-replace-gone-stopped",
      [
        titled(project, "One"),
        titled(other, "Two"),
        titled(child, "Child"),
        titled(alpha, "Alpha"),
        titled(beta, "Beta"),
      ],
      [
        {
          id: parentEdge,
          from_id: project,
          to_id: child,
          edge_type: "parent-of",
        },
      ],
    );
    harness = made.harness;
    const door = made.door;
    expect((await harness.folder.pull()).ok).toBe(true);

    door.edges.delete(parentEdge);
    edit(harness, "Child.md", "[[One]]", `[[${other}]]`);
    expect((await harness.folder.scan()).ok).toBe(true);
    expect((await harness.folder.device().drain()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toEqual([
      `move ${parentEdge} source ${other}`,
    ]);

    door.placing = (edge) =>
      edge.edge_type === "in-thread"
        ? refusal(401, "unauthorized", "no credential")
        : undefined;
    edit(harness, "Alpha.md", /marfa_id:/, 'in-thread: "[[Beta]]"\nmarfa_id:');
    const stopped = await harness.folder.push();
    expect(
      stopped.ok && stopped.value.drain.stopped,
      "the drain did not stop",
    ).toBeTruthy();
    expect(heldEdges(door)).toEqual([]);

    door.placing = undefined;
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      heldEdges(door),
      `a drain that stopped lost the edge the line asks for; sent ${JSON.stringify(sentEdgeWrites(harness))}`,
    ).toContain(`${other} parent-of ${child}`);
  });

  it("waits for the create of the item its line now names before it moves the edge", async () => {
    const parentEdge = "01a00000-0000-7000-8000-00000000e1fd";
    let refusedOnce = false;
    const made = await edgeHarness(
      "folder-edge-replace-new-parent",
      [titled(project, "One"), titled(child, "Child")],
      [
        {
          id: parentEdge,
          from_id: project,
          to_id: child,
          edge_type: "parent-of",
        },
      ],
      {
        // The new parent's create is answered with nothing a device can read,
        // once, so it is still to be taken when the move is next in line.
        door: (items) => {
          const create = items.create.bind(items);
          items.create = (sent) => {
            if (!refusedOnce && sent.properties?.title === "Fresh") {
              refusedOnce = true;
              return {
                answer: { kind: "json", status: 200, body: "not json at all" },
              };
            }
            return create(sent);
          };
        },
      },
    );
    harness = made.harness;
    const door = made.door;
    expect((await harness.folder.pull()).ok).toBe(true);

    // Scanned without a drain, so the move is queued behind a create not yet sent.
    put(harness, "Fresh.md", "The new parent.\n");
    expect((await harness.folder.scan()).ok).toBe(true);
    const queued = await harness.folder.device().queue();
    const fresh = queued.ok
      ? queued.value.filter((row) => row.kind === "create_item").at(-1)?.item_id
      : undefined;
    expect(fresh, "the scan queued no create for the new file").toBeDefined();
    edit(harness, "Child.md", "[[One]]", `[[${String(fresh)}]]`);
    expect((await harness.folder.scan()).ok).toBe(true);
    for (let pass = 0; pass < 3; pass += 1) {
      expect((await harness.folder.push()).ok).toBe(true);
    }
    // The witness: the create was refused once, so the move had a chance to overtake it.
    expect(refusedOnce).toBe(true);
    expect(
      heldEdges(door),
      "the move went before the create of the parent it names, and was refused",
    ).toEqual([`${fresh} parent-of ${child}`]);
  });

  it("leaves the server's edge whole where a move dies after its retries", async () => {
    const parentEdge = "01a00000-0000-7000-8000-00000000e1fa";
    const made = await edgeHarness(
      "folder-edge-replace-dead",
      [titled(project, "One"), titled(other, "Two"), titled(child, "Child")],
      [
        {
          id: parentEdge,
          from_id: project,
          to_id: child,
          edge_type: "parent-of",
        },
      ],
    );
    harness = made.harness;
    const door = made.door;
    expect((await harness.folder.pull()).ok).toBe(true);

    door.placing = (edge) =>
      edge.edge_type === "parent-of" && edge.from_id === other
        ? { kind: "json", status: 200, body: "not json at all" }
        : undefined;
    edit(harness, "Child.md", "[[One]]", "[[Two]]");
    const verdicts: string[] = [];
    for (let pass = 0; pass < 6; pass += 1) {
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (pushed.ok) {
        verdicts.push(
          ...pushed.value.drain.verdicts
            .filter((entry) => entry.kind === "update_edge")
            .map((entry) => String(entry.verdict)),
        );
      }
    }
    // The witness: every retry sent the same move, until it died.
    expect(verdicts).toContain("dead");
    expect(new Set(sentEdgeWrites(harness))).toEqual(
      new Set([`move ${parentEdge} source ${other}`]),
    );
    expect(
      heldEdges(door),
      "a move that died left the server's edge anywhere but whole at one end",
    ).toEqual([`${project} parent-of ${child}`]);
  });

  it("flags a line naming too many to items for its edge type, and changes nothing", async () => {
    const made = await edgeHarness(
      "folder-edge-too-many",
      [titled(project, "One"), titled(other, "Two"), titled(child, "Child")],
      [],
    );
    harness = made.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    edit(
      harness,
      "Child.md",
      /marfa_id:/,
      'child-of:\n  - "[[One]]"\n  - "[[Two]]"\nmarfa_id:',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
      "a child-of line naming two parents was not flagged",
    ).toEqual([["Child.md", "edges"]]);
    expect(pushed.value.scan.flagged[0]?.reason).toContain("one at most");
    expect(
      sentEdgeWrites(harness),
      "a line naming more targets than its end holds made an edge",
    ).toEqual([]);

    // The witness: one parent is made.
    edit(harness, "Child.md", '  - "[[Two]]"\n', "");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toEqual([
      `create ${project} parent-of ${child}`,
    ]);
  });
});

function sentTags(harness: FolderHarness): string[] {
  return harness.server.requests.flatMap((request) => {
    const [, items, id, tags, tag] = request.pathname.split("/");
    if (items !== "items" || tags !== "tags") return [];
    if (request.method === "POST") {
      const sent = JSON.parse(request.body) as { tags: string[] };
      return sent.tags.map((named) => `add ${id} ${named}`);
    }
    return request.method === "DELETE"
      ? [`remove ${id} ${decodeURIComponent(tag ?? "")}`]
      : [];
  });
}

function sentTransitions(harness: FolderHarness): string[] {
  return harness.server.requests
    .filter(
      (request) =>
        request.method === "POST" && request.pathname.endsWith("/transition"),
    )
    .map(
      (request) =>
        `${request.pathname.split("/").at(-2)} ${String((JSON.parse(request.body) as { state: string }).state)}`,
    );
}

describe("embedded files", () => {
  const host = "01a00000-0000-7000-8000-00000000e201";
  const pic = "01a00000-0000-7000-8000-00000000e202";
  const chart = "01a00000-0000-7000-8000-00000000e203";
  const scan = "01a00000-0000-7000-8000-00000000e204";
  const other = "01a00000-0000-7000-8000-00000000e205";
  const png = (last: number): Buffer =>
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, last]);

  function fileRow(id: string, title: string, bytes: Buffer): WireItemOptions {
    return {
      id,
      type: "core.file.image",
      properties: { title, blob_ref: hashOf(bytes), mime_type: "image/png" },
    };
  }

  function attached(id: string, file: string, to: string): WireEdgeOptions {
    return { id, from_id: file, to_id: to, edge_type: "attached-to" };
  }

  function referenced(id: string, from: string, file: string): WireEdgeOptions {
    return { id, from_id: from, to_id: file, edge_type: "references" };
  }

  function createdFor(harness: FolderHarness, title: string): string {
    const sent = sentCreates(harness).find(
      (create) =>
        (create.properties as Record<string, unknown>).title === title,
    );
    return String(sent?.id);
  }

  async function placedEmbeds(
    label: string,
    items: WireItemOptions[],
    edges: WireEdgeOptions[],
    paths: Record<string, string>,
    types: string[] = ["core.note", "core.file"],
  ): Promise<{
    harness: FolderHarness;
    door: EdgeDoor;
    placements: Record<string, string>;
    unread: Map<string, Answer>;
  }> {
    const door = new EdgeDoor();
    const unread = new Map<string, Answer>();
    const rows: Record<string, Array<{ item: WireItemOptions }>> = {};
    for (const item of items) {
      const asked = (item.type ?? "core.note").split(".").slice(0, 2).join(".");
      (rows[asked] ??= []).push({ item });
    }
    const made = await folderHarness(label, {
      settings: { query: { types } },
      items: rows,
      edges: {
        "attached-to": edges.filter((edge) => edge.edge_type === "attached-to"),
        references: edges.filter((edge) => edge.edge_type === "references"),
      },
      hydrate: false,
      events: [door.stream()],
    });
    for (const edge of edges) door.hold(edge);
    const placements: Record<string, string> = {};
    for (const [id, path] of Object.entries(paths)) {
      const edge: WireEdgeOptions = {
        id: randomUUID(),
        from_id: id,
        to_id: made.settings.id,
        edge_type: "in-folder",
        properties: { path },
      };
      door.hold(edge);
      placements[id] = edge.id;
    }
    const drawnFrom = (
      id: unknown,
    ): Record<string, { data: unknown[]; next_cursor: null }> => {
      const drawn: Record<string, { data: unknown[]; next_cursor: null }> = {};
      for (const edge of door.edges.values()) {
        if (edge.from_id !== id) continue;
        (drawn[edge.edge_type ?? "references"] ??= {
          data: [],
          next_cursor: null,
        }).data.push(wireEdge(edge));
      }
      return drawn;
    };
    for (const item of items) item.edges = drawnFrom(item.id);
    scriptFolderWrites(made, {
      edges: door,
      // A read by id that asks for its edges is answered with them, as the
      // server's is: the read that holds an attachment outside the query.
      reading: (answer, request) => {
        const standIn = unread.get(request.pathname.split("/").at(-1) ?? "");
        if (standIn !== undefined) return standIn;
        const include = request.query.get("include")?.split(",") ?? [];
        if (answer.kind !== "json" || !include.includes("edges")) return answer;
        const body = answer.body as { item?: Record<string, unknown> };
        if (body.item === undefined) return answer;
        return {
          ...answer,
          body: {
            ...body,
            item: { ...body.item, edges: drawnFrom(body.item.id) },
          },
        };
      },
    });
    const hydrated = await made.folder.hydrate();
    if (!hydrated.ok) {
      await made.stop();
      throw new Error(
        `the fixture could not hydrate: ${JSON.stringify(hydrated)}`,
      );
    }
    return { harness: made, door, placements, unread };
  }

  async function waitingEdgeWrites(made: FolderHarness): Promise<string[]> {
    const queued = await made.folder.device().queue();
    if (!queued.ok) throw new Error(JSON.stringify(queued));
    return withoutPlacements(made, queued.value)
      .filter((row) => row.verdict === null)
      .flatMap((row) =>
        row.kind === "create_edge"
          ? [
              `create ${String(row.item_id)} ${String((row.body as { edge_type?: unknown }).edge_type)} ${String(row.to_id)}`,
            ]
          : row.kind === "delete_edge"
            ? [`delete ${String(row.edge_id)}`]
            : [],
      )
      .sort();
  }

  it("sends an embedded file with its file", async () => {
    harness = await folderHarness("folder-embed-push");
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    mkdirSync(join(harness.dir, "img"), { recursive: true });
    writeFileSync(join(harness.dir, "img", "pic.png"), png(1));
    mkdirSync(join(harness.dir, "charts"), { recursive: true });
    writeFileSync(join(harness.dir, "charts", "chart.png"), png(2));
    writeFileSync(join(harness.dir, "loose.png"), png(3));
    put(
      harness,
      "Note.md",
      "---\ntitle: Note\n---\na picture ![](img/pic.png) and a chart ![[chart.png|300]]\n",
    );
    put(
      harness,
      "Other.md",
      '---\ntitle: Other\nhas-attachment: "[[pic.png]]"\n---\nabout it\n',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentTitles(harness).sort(),
      "an embedded file was not sent with the note that embeds it, or a file nothing embeds was sent",
    ).toEqual(["Note", "Other", "chart.png", "pic.png"]);
    expect(pushed.value.scan.skipped).toBe(1);
    const note = createdFor(harness, "Note");
    const picId = createdFor(harness, "pic.png");
    const chartId = createdFor(harness, "chart.png");
    expect(
      sentCreates(harness).find((create) => create.id === picId)?.type,
      "the embedded file did not go as a file item",
    ).toBe("core.file.image");
    expect(
      heldEdges(edges),
      "an embed of a file outside the query did not both reference it and attach it to the note",
    ).toEqual(
      [
        `${note} references ${picId}`,
        `${note} references ${chartId}`,
        `${picId} attached-to ${note}`,
        `${chartId} attached-to ${note}`,
        `${picId} attached-to ${createdFor(harness, "Other")}`,
      ].sort(),
    );
    const order = harness.server.requests
      .filter((request) => request.method === "POST")
      .map((request) =>
        request.pathname === "/items"
          ? `/items ${String((JSON.parse(request.body) as { properties: { title?: string } }).properties.title)}`
          : request.pathname,
      );
    expect(
      order.indexOf("/blobs"),
      "the embedded file's item went out before its bytes",
    ).toBeLessThan(order.indexOf("/items pic.png"));
    expect(
      pushed.value.pull?.unmatched,
      "an embedded file outside the query was flagged as an item the folder no longer holds",
    ).toBe(0);
    expect(
      frontOf(harness, "Other.md"),
      "a has-attachment line was not written at all, so its absence below says nothing",
    ).toContain("has-attachment");
    expect(
      read(harness, "Note.md"),
      "the note repeats in a line an attachment its body already shows",
    ).not.toContain("has-attachment");

    const writes = sentEdgeWrites(harness).length;
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toHaveLength(writes);

    edit(harness, "Note.md", " and a chart ![[chart.png|300]]", "");
    const dropped = await harness.folder.push();
    expect(dropped.ok, JSON.stringify(dropped)).toBe(true);
    expect(
      heldEdges(edges),
      "taking the embed out took more than its reference",
    ).not.toContain(`${note} references ${chartId}`);
    expect(heldEdges(edges)).toContain(`${chartId} attached-to ${note}`);
    const listed = /^has-attachment: .*\n/m;
    expect(frontOf(harness, "Note.md")).toMatch(listed);
    expect(
      (
        parseYaml(frontOf(harness, "Note.md").slice(4, -4)) as Record<
          string,
          unknown
        >
      )["has-attachment"],
      "an attachment the body no longer shows is not listed",
    ).toEqual(["[[chart.png]]"]);

    edit(harness, "Note.md", listed, "");
    const detached = await harness.folder.push();
    expect(detached.ok, JSON.stringify(detached)).toBe(true);
    expect(
      detached.ok && detached.value.pull?.unmatched,
      "a file neither embedded nor attached was not counted, so the count of none above says nothing",
    ).toBe(1);
  });

  it("references an embedded file, and attaches it only where the query does not hold it", async () => {
    for (const [label, types, inside] of [
      ["folder-embed-reference-outside", ["core.note"], false],
      ["folder-embed-reference-inside", ["core.note", "core.file"], true],
    ] as const) {
      const made = await folderHarness(label, {
        settings: { query: { types: [...types] } },
      });
      if (inside) second = made;
      else harness = made;
      const edges = new EdgeDoor();
      scriptFolderWrites(made, { edges });
      acceptUploads(made.server);
      writeFileSync(join(made.dir, "pic.png"), png(1));
      writeFileSync(join(made.dir, "chart.png"), png(2));
      put(
        made,
        "Note.md",
        "---\ntitle: Note\n---\nby path ![](pic.png) and by name ![[chart.png]]\n",
      );
      const pushed = await made.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      const note = createdFor(made, "Note");
      const pic = createdFor(made, "pic.png");
      const chart = createdFor(made, "chart.png");
      const references = [
        `${note} references ${pic}`,
        `${note} references ${chart}`,
      ];
      const attachments = inside
        ? []
        : [`${pic} attached-to ${note}`, `${chart} attached-to ${note}`];
      expect(
        heldEdges(edges),
        inside
          ? "an embedded file the query holds was attached, or not referenced"
          : "an embedded file outside the query was not both referenced and attached",
      ).toEqual([...references, ...attachments].sort());
      expect(
        frontOf(made, "Note.md"),
        "a line repeats what the body's embeds already show",
      ).not.toMatch(/has-attachment|references/);
    }
  });

  it("keeps a has-attachment line for a file the query holds and the body embeds", async () => {
    harness = await folderHarness("folder-embed-attachment-line", {
      settings: { query: { types: ["core.note", "core.file"] } },
    });
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    writeFileSync(join(harness.dir, "pic.png"), png(1));
    put(
      harness,
      "Note.md",
      '---\ntitle: Note\nhas-attachment: "[[pic.png]]"\n---\nshown ![](pic.png)\n',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const note = createdFor(harness, "Note");
    const pic = createdFor(harness, "pic.png");
    expect(
      heldEdges(edges),
      "the line did not attach the file, or the embed did not reference it",
    ).toEqual(
      [`${note} references ${pic}`, `${pic} attached-to ${note}`].sort(),
    );
    expect(
      frontOf(harness, "Note.md"),
      "the pull dropped the line, so the next read of the file would take the attachment away",
    ).toContain("has-attachment");

    const writes = sentEdgeWrites(harness).length;
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toHaveLength(writes);
    expect(heldEdges(edges)).toEqual(
      [`${note} references ${pic}`, `${pic} attached-to ${note}`].sort(),
    );
  });

  it("reads its embeds again once, and keeps only an outside file's attachment the earlier rule made", async () => {
    const earlier = "01a00000-0000-7000-8000-00000000e2d9";
    for (const [label, types, inside] of [
      ["folder-embed-reread-outside", ["core.note"], false],
      ["folder-embed-reread-inside", ["core.note", "core.file"], true],
    ] as const) {
      const made = await folderHarness(label, {
        settings: { query: { types: [...types] } },
      });
      if (inside) second = made;
      else harness = made;
      scriptFolderWrites(made, { edges: new EdgeDoor() });
      acceptUploads(made.server);
      writeFileSync(join(made.dir, "pic.png"), png(1));
      put(made, "Note.md", "---\ntitle: Note\n---\nshown ![](pic.png)\n");
      expect((await made.folder.push()).ok).toBe(true);
      const note = createdFor(made, "Note");
      const pic = createdFor(made, "pic.png");
      const db = new DatabaseSync(made.folder.store);
      try {
        const now = new Date().toISOString();
        db.prepare(
          "DELETE FROM edges WHERE edge_type IN ('references', 'attached-to') AND (from_id = ? OR to_id = ?)",
        ).run(note, note);
        db.prepare(
          "INSERT INTO edges (id, from_id, to_id, edge_type, properties, version, created_at, updated_at) VALUES (?, ?, ?, 'attached-to', '{}', 1, ?, ?)",
        ).run(earlier, pic, note, now, now);
        db.prepare(
          "UPDATE folder_files SET links = '[]', embeds = NULL, edge_lines = ? WHERE path = 'Note.md'",
        ).run(
          JSON.stringify([{ edge_type: "attached-to", end: "to", other: pic }]),
        );
        db.prepare(
          "DELETE FROM meta WHERE key = 'folder_embeds_references'",
        ).run();
      } finally {
        db.close();
      }
      expect((await made.folder.scan()).ok).toBe(true);
      expect(
        await waitingEdgeWrites(made),
        inside
          ? "the file the query holds kept the attachment its embed alone made, or gained no reference"
          : "the file outside the query lost its attachment, or gained no reference",
      ).toEqual(
        [
          `create ${note} references ${pic}`,
          ...(inside ? [`delete ${earlier}`] : []),
        ].sort(),
      );
      const before = (await waitingEdgeWrites(made)).length;
      expect((await made.folder.scan()).ok).toBe(true);
      expect(await waitingEdgeWrites(made)).toHaveLength(before);
    }
  });

  it("joins a picture that was sent with no edge to the document that embeds it, once", async () => {
    const made = await folderHarness("folder-embed-unjoined");
    harness = made;
    scriptFolderWrites(made, { edges: new EdgeDoor() });
    acceptUploads(made.server);
    writeFileSync(join(made.dir, "pic.png"), png(1));
    put(made, "Note.md", "---\ntitle: Note\n---\nshown ![](pic.png)\n");
    expect((await made.folder.push()).ok).toBe(true);
    const note = createdFor(made, "Note");
    const pic = createdFor(made, "pic.png");
    const unjoined = (rule: string): void => {
      const db = new DatabaseSync(made.folder.store);
      try {
        db.prepare(
          "DELETE FROM edges WHERE edge_type IN ('references', 'attached-to')",
        ).run();
        db.prepare(
          "UPDATE folder_files SET embeds = '[]' WHERE path = 'Note.md'",
        ).run();
        db.prepare(
          "UPDATE meta SET value = ? WHERE key = 'folder_embeds_references'",
        ).run(rule);
      } finally {
        db.close();
      }
    };
    const ruled = (): unknown => {
      const db = new DatabaseSync(made.folder.store);
      try {
        return db
          .prepare(
            "SELECT value FROM meta WHERE key = 'folder_embeds_references'",
          )
          .get()?.value;
      } finally {
        db.close();
      }
    };
    const current = String(ruled());

    unjoined("1");
    expect((await made.folder.scan()).ok).toBe(true);
    const joined = [
      `create ${note} references ${pic}`,
      `create ${pic} attached-to ${note}`,
    ].sort();
    expect(await waitingEdgeWrites(made)).toEqual(joined);

    unjoined(current);
    expect((await made.folder.scan()).ok).toBe(true);
    expect(
      await waitingEdgeWrites(made),
      "the folder read a document again after it had read each once",
    ).toEqual(joined);
  });

  it("references the files a document already embeds when the folder is added afresh", async () => {
    const made = await edgeHarness(
      "folder-embed-fresh-reread",
      [
        {
          id: host,
          properties: { title: "Host", body: "a picture ![[pic.png]]\n" },
        },
        fileRow(pic, "pic.png", png(1)),
      ],
      [attached("01a00000-0000-7000-8000-00000000e2da", pic, host)],
      { settings: { query: { types: ["core.note"] } } },
    );
    harness = made.harness;
    scriptBlob(harness.server, png(1));
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    expect(existsSync(join(harness.dir, "pic.png"))).toBe(true);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      heldEdges(made.door),
      "an embed the folder pulled gained no reference",
    ).toEqual(
      [`${host} references ${pic}`, `${pic} attached-to ${host}`].sort(),
    );

    const writes = sentEdgeWrites(harness).length;
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toHaveLength(writes);
  });

  it("writes an embedded file where its link says", async () => {
    const made = await edgeHarness(
      "folder-embed-pull",
      [
        {
          id: host,
          properties: {
            title: "Host",
            body: "a picture ![](img/pic.png), a chart ![[chart.png]], a logo ![[art/logo.png]] and ![](../../away.png)\n",
          },
        },
        fileRow(pic, "pic.png", png(1)),
        fileRow(chart, "chart.png", png(2)),
        fileRow(scan, "logo.png", png(3)),
      ],
      [
        attached("01a00000-0000-7000-8000-00000000e2e1", pic, host),
        attached("01a00000-0000-7000-8000-00000000e2e2", chart, host),
        attached("01a00000-0000-7000-8000-00000000e2e9", scan, host),
        referenced("01a00000-0000-7000-8000-00000000e2db", host, pic),
        referenced("01a00000-0000-7000-8000-00000000e2dc", host, chart),
        referenced("01a00000-0000-7000-8000-00000000e2dd", host, scan),
      ],
      {
        settings: {
          query: { types: ["core.note"] },
          first_placement: { "core.note": "notes" },
        },
      },
    );
    harness = made.harness;
    scriptBlob(harness.server, png(1));
    scriptBlob(harness.server, png(2));
    scriptBlob(harness.server, png(3));
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(existsSync(join(harness.dir, "notes", "Host.md"))).toBe(true);
    expect(
      readFileSync(join(harness.dir, "art", "logo.png")),
      "a file embedded by a name carrying a directory was not written from the folder's root",
    ).toEqual(png(3));

    expect(
      readFileSync(join(harness.dir, "notes", "img", "pic.png")),
      "an embedded file was not written at its path read from the note that embeds it",
    ).toEqual(png(1));
    expect(
      readFileSync(join(harness.dir, "notes", "chart.png")),
      "a file embedded by name was not written beside the note that embeds it",
    ).toEqual(png(2));
    expect(
      pulled.value.embeds,
      "an embed was reported that names its file, or the one leading out was not",
    ).toEqual([
      expect.objectContaining({
        path: "notes/Host.md",
        reason: expect.stringContaining(
          "![](../../away.png) leads out",
        ) as unknown,
      }),
    ]);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      made.door.placements(harness.settings.id),
      "an embedded file's placement is not the path its link says",
    ).toEqual(
      new Map([
        [host, "notes/Host.md"],
        [pic, "notes/img/pic.png"],
        [chart, "notes/chart.png"],
        [scan, "art/logo.png"],
      ]),
    );

    mkdirSync(join(harness.dir, "charts"));
    renameSync(
      join(harness.dir, "notes", "chart.png"),
      join(harness.dir, "charts", "chart.png"),
    );
    renameSync(
      join(harness.dir, "notes", "img", "pic.png"),
      join(harness.dir, "notes", "pic.png"),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(existsSync(join(harness.dir, "charts", "chart.png"))).toBe(true);
    expect(existsSync(join(harness.dir, "notes", "chart.png"))).toBe(false);
    expect(
      existsSync(join(harness.dir, "notes", "pic.png")),
      "a file a person moved was taken back to the path its unchanged link names",
    ).toBe(true);
    expect(existsSync(join(harness.dir, "notes", "img", "pic.png"))).toBe(
      false,
    );
    const placed = (at: string) =>
      new Map([
        [host, "notes/Host.md"],
        [pic, at],
        [chart, "charts/chart.png"],
        [scan, "art/logo.png"],
      ]);
    const again = await harness.folder.push();
    expect(made.door.placements(harness.settings.id)).toEqual(
      placed("notes/pic.png"),
    );
    expect(
      again.ok && again.value.pull?.embeds,
      "a link that names another path than its file's was not reported",
    ).toContainEqual(
      expect.objectContaining({
        path: "notes/Host.md",
        reason: expect.stringContaining(
          "![](img/pic.png) names notes/img/pic.png",
        ) as unknown,
      }),
    );

    edit(harness, "notes/Host.md", "![](img/pic.png)", "![](drawn/pic.png)");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      readFileSync(join(harness.dir, "notes", "drawn", "pic.png")),
      "a link changed to name another path did not move its file there",
    ).toEqual(png(1));
    expect(made.door.placements(harness.settings.id)).toEqual(
      placed("notes/drawn/pic.png"),
    );
    expect(
      heldEdges(made.door),
      "moving an embedded file changed an edge",
    ).toEqual(
      [
        `${chart} attached-to ${host}`,
        `${pic} attached-to ${host}`,
        `${scan} attached-to ${host}`,
        `${host} references ${chart}`,
        `${host} references ${pic}`,
        `${host} references ${scan}`,
      ].sort(),
    );
  });

  it("reports an embed pointing outside the folder", async () => {
    harness = await folderHarness("folder-embed-outside");
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    // A real file there, so only the folder's rule keeps it from being sent.
    writeFileSync(join(harness.dir, "..", "away.png"), png(1));
    writeFileSync(join(harness.dir, "near.png"), png(2));
    writeFileSync(join(harness.dir, "far.png"), png(3));
    put(
      harness,
      "Note.md",
      "---\ntitle: Note\n---\n![](../away.png) beside ![](near.png) and ![](far.png)\n",
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentTitles(harness).sort(),
      "a file outside the folder was sent, or the ones inside were not",
    ).toEqual(["Note", "far.png", "near.png"]);
    expect(
      pushed.value.scan.embeds,
      "an embed leading out of the folder was not reported",
    ).toEqual([
      expect.objectContaining({
        path: "Note.md",
        flag: "embed",
        reason: expect.stringContaining("![](../away.png)") as unknown,
      }),
    ]);
    const note = createdFor(harness, "Note");
    const near = createdFor(harness, "near.png");
    const far = createdFor(harness, "far.png");
    edit(harness, "Note.md", " and ![](far.png)", "");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      heldEdges(edges),
      "an embed leading out of the folder held back the removal of another's reference",
    ).toEqual(
      [
        `${note} references ${near}`,
        `${near} attached-to ${note}`,
        `${far} attached-to ${note}`,
      ].sort(),
    );

    const elsewhere = await edgeHarness(
      "folder-embed-outside-pull",
      [
        {
          id: host,
          properties: {
            title: "Host",
            body: "![](../away.png) beside ![](near.png)\n",
          },
        },
        fileRow(pic, "away.png", png(1)),
        fileRow(chart, "near.png", png(2)),
      ],
      [
        attached("01a00000-0000-7000-8000-00000000e2e3", pic, host),
        attached("01a00000-0000-7000-8000-00000000e2e4", chart, host),
        referenced("01a00000-0000-7000-8000-00000000e2d4", host, chart),
      ],
    ).then((made) => made.harness);
    second = elsewhere;
    scriptBlob(elsewhere.server, png(1));
    scriptBlob(elsewhere.server, png(2));
    const pulled = await elsewhere.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(
      readFileSync(join(elsewhere.dir, "near.png")),
      "the pull wrote no embedded file at all, so the one below is absent for nothing",
    ).toEqual(png(2));
    expect(existsSync(join(elsewhere.dir, "..", "away.png"))).toBe(false);
    expect(
      pulled.value.embeds,
      "a pull did not report an embed leading out of the folder",
    ).toEqual([
      expect.objectContaining({
        path: "Host.md",
        flag: "embed",
        reason: expect.stringContaining("![](../away.png)") as unknown,
      }),
    ]);
    expect(readFileSync(join(elsewhere.dir, "away.png"))).toEqual(png(1));
    expect(frontOf(elsewhere, "Host.md")).toContain(
      'has-attachment:\n  - "[[away.png]]"',
    );
    expect((await elsewhere.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(elsewhere)).toEqual([]);
  });

  it("writes an item embedded at two paths at the first, and reports the other", async () => {
    const made = await edgeHarness(
      "folder-embed-two-paths",
      [
        {
          id: host,
          properties: { title: "First", body: "![](img/pic.png)\n" },
        },
        {
          id: other,
          properties: { title: "Second", body: "![](art/pic.png)\n" },
        },
        fileRow(pic, "pic.png", png(1)),
      ],
      [
        attached("01a00000-0000-7000-8000-00000000e2e5", pic, host),
        attached("01a00000-0000-7000-8000-00000000e2e6", pic, other),
      ],
    );
    harness = made.harness;
    scriptBlob(harness.server, png(1));
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(
      readFileSync(join(harness.dir, "art", "pic.png")),
      "an item embedded at two paths was not written at the first in path order",
    ).toEqual(png(1));
    expect(
      existsSync(join(harness.dir, "img", "pic.png")),
      "an item embedded at two paths was written twice, as two files of one item",
    ).toBe(false);
    expect(
      pulled.value.embeds,
      "the link naming the other path was not reported",
    ).toEqual([
      expect.objectContaining({
        path: "First.md",
        flag: "embed",
        reason: expect.stringContaining("art/pic.png") as unknown,
      }),
    ]);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(made.door.placements(harness.settings.id).get(pic)).toBe(
      "art/pic.png",
    );
  });

  it("removes only the reference when the embed is taken out", async () => {
    harness = await folderHarness("folder-embed-removed");
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    writeFileSync(join(harness.dir, "a.png"), png(1));
    writeFileSync(join(harness.dir, "b.png"), png(2));
    put(
      harness,
      "Note.md",
      "---\ntitle: Note\n---\nfirst ![](a.png) and more\n![[b.png]]\nthe end\n",
    );
    expect((await harness.folder.push()).ok).toBe(true);
    const note = createdFor(harness, "Note");
    const a = createdFor(harness, "a.png");
    const b = createdFor(harness, "b.png");
    const attachments = [
      `${a} attached-to ${note}`,
      `${b} attached-to ${note}`,
    ];
    expect(
      heldEdges(edges),
      "an embed made no edge, so there is nothing for taking it out to remove",
    ).toEqual(
      [
        `${note} references ${a}`,
        `${note} references ${b}`,
        ...attachments,
      ].sort(),
    );

    edit(harness, "Note.md", " ![](a.png)", "");
    const once = await harness.folder.push();
    expect(once.ok, JSON.stringify(once)).toBe(true);
    expect(
      heldEdges(edges),
      "the reference stayed when its embed was taken out of the body, or the attachment went with it",
    ).toEqual([`${note} references ${b}`, ...attachments].sort());
    edit(harness, "Note.md", "![[b.png]]\n", "");
    const twice = await harness.folder.push();
    expect(twice.ok, JSON.stringify(twice)).toBe(true);
    expect(
      heldEdges(edges),
      "the reference stayed when the line holding its embed was taken out",
    ).toEqual([...attachments].sort());
    expect(
      (
        parseYaml(frontOf(harness, "Note.md").slice(4, -4)) as Record<
          string,
          unknown
        >
      )["has-attachment"],
      "an attachment the body no longer shows is not listed",
    ).toEqual(["[[a.png]]", "[[b.png]]"]);
    expect(
      existsSync(join(harness.dir, "b.png")),
      "the file an embed named went with the embed",
    ).toBe(true);
  });

  it("writes no reference of an embed while the references line beside it is held, and the reference once the line resolves", async () => {
    harness = await folderHarness("folder-embed-held-line");
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    writeFileSync(join(harness.dir, "a.png"), png(1));
    put(
      harness,
      "Note.md",
      '---\ntitle: Note\nreferences: "[[Missing]]"\n---\n![](a.png)\n',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.scan.flagged[0]?.reason).toContain(
      "[[Missing]] in its references line matches no item",
    );
    const note = createdFor(harness, "Note");
    const a = createdFor(harness, "a.png");
    expect(
      heldEdges(edges),
      "an embed made its reference while a references line stood the type down",
    ).toEqual([`${a} attached-to ${note}`]);

    // The witness: the same file, unedited, once the line resolves.
    put(harness, "Missing.md", "---\ntitle: Missing\n---\nFound.\n");
    const resolved = await harness.folder.push();
    expect(resolved.ok, JSON.stringify(resolved)).toBe(true);
    if (!resolved.ok) return;
    expect(resolved.value.scan.flagged).toEqual([]);
    expect(heldEdges(edges)).toEqual(
      [
        `${a} attached-to ${note}`,
        `${note} references ${a}`,
        `${note} references ${createdFor(harness, "Missing")}`,
      ].sort(),
    );
  });

  it("attaches an embedded file outside the query once the has-attachment line beside it resolves or is taken out", async () => {
    for (const [label, resolve] of [
      ["arrives", true],
      ["goes", false],
    ] as const) {
      harness = await folderHarness(`folder-embed-held-attachment-${label}`);
      const edges = new EdgeDoor();
      scriptFolderWrites(harness, { edges });
      acceptUploads(harness.server);
      writeFileSync(join(harness.dir, "a.png"), png(1));
      put(
        harness,
        "Note.md",
        '---\ntitle: Note\nhas-attachment: "[[b.png]]"\n---\n![](a.png)\n',
      );
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(pushed.value.scan.flagged[0]?.reason).toContain(
        "[[b.png]] in its has-attachment line matches no item",
      );
      const note = createdFor(harness, "Note");
      const a = createdFor(harness, "a.png");
      expect(
        heldEdges(edges),
        "an embed attached its file while the has-attachment line stood the type down",
      ).toEqual([`${note} references ${a}`]);

      if (resolve) {
        writeFileSync(join(harness.dir, "b.png"), png(2));
        put(harness, "Other.md", "---\ntitle: Other\n---\n![](b.png)\n");
      } else {
        edit(harness, "Note.md", 'has-attachment: "[[b.png]]"\n', "");
      }
      const resolved = await harness.folder.push();
      expect(resolved.ok, JSON.stringify(resolved)).toBe(true);
      if (!resolved.ok) return;
      expect(resolved.value.scan.flagged).toEqual([]);
      expect(
        heldEdges(edges),
        "the embed's file was not attached once the line stopped holding it",
      ).toEqual(
        [
          `${note} references ${a}`,
          `${a} attached-to ${note}`,
          ...(resolve
            ? [
                `${createdFor(harness, "b.png")} attached-to ${note}`,
                `${createdFor(harness, "b.png")} attached-to ${createdFor(harness, "Other")}`,
                `${createdFor(harness, "Other")} references ${createdFor(harness, "b.png")}`,
              ]
            : []),
        ].sort(),
      );
      await harness.stop();
      harness = undefined;
    }
  });

  it("removes no reference while an embed names nothing, and removes it once none does", async () => {
    harness = await folderHarness("folder-embed-stand-down");
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    writeFileSync(join(harness.dir, "a.png"), png(1));
    writeFileSync(join(harness.dir, "b.png"), png(2));
    // Beside the embed that names it with a raw space, so only the space
    // keeps it from being read.
    writeFileSync(join(harness.dir, "raw x.png"), png(3));
    writeFileSync(join(harness.dir, "empty.png"), Buffer.alloc(0));
    put(harness, "Note.md", "---\ntitle: Note\n---\n![](a.png)\n![](b.png)\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const note = createdFor(harness, "Note");
    const a = createdFor(harness, "a.png");
    const b = createdFor(harness, "b.png");
    const attachments = [
      `${a} attached-to ${note}`,
      `${b} attached-to ${note}`,
    ];
    expect(heldEdges(edges)).toEqual(
      [
        `${note} references ${a}`,
        `${note} references ${b}`,
        ...attachments,
      ].sort(),
    );
    const deletes = async (): Promise<number> => {
      const queued = await harness!.folder.device().queue();
      if (!queued.ok) throw new Error(JSON.stringify(queued));
      return withoutPlacements(harness!, queued.value).filter(
        (row) => row.kind === "delete_edge",
      ).length;
    };

    // One embed taken out while another names no file: an embed gone and an
    // embed that names nothing look the same, so nothing is removed.
    edit(harness, "Note.md", "![](a.png)\n![](b.png)", "![](gone.png)");
    const gone = await harness.folder.scan();
    expect(gone.ok, JSON.stringify(gone)).toBe(true);
    if (!gone.ok) return;
    expect(
      await deletes(),
      "a reference was removed while an embed in the same file named nothing",
    ).toBe(0);
    expect(
      gone.value.embeds,
      "an embed holding back removals was not reported, with its file and its text",
    ).toEqual([
      expect.objectContaining({
        path: "Note.md",
        flag: "embed",
        reason: expect.stringContaining(
          "![](gone.png) names no file",
        ) as unknown,
      }),
    ]);

    // A raw space ends a Markdown path, so it names no file either.
    edit(harness, "Note.md", "![](gone.png)", "![](raw x.png)");
    const spaced = await harness.folder.scan();
    expect(spaced.ok, JSON.stringify(spaced)).toBe(true);
    if (!spaced.ok) return;
    expect(
      await deletes(),
      "a reference was removed while an embed with a raw space named nothing",
    ).toBe(0);
    expect(spaced.value.embeds).toEqual([
      expect.objectContaining({
        path: "Note.md",
        reason: expect.stringContaining(
          "![](raw x.png) has a raw space",
        ) as unknown,
      }),
    ]);
    expect(
      sentTitles(harness),
      "a file named by an embed with a raw space was sent",
    ).not.toContain("raw x.png");

    // An empty file is never sent, so an embed of it names no file sent.
    edit(harness, "Note.md", "![](raw x.png)", "![](empty.png)");
    const empty = await harness.folder.scan();
    expect(empty.ok, JSON.stringify(empty)).toBe(true);
    if (!empty.ok) return;
    expect(
      await deletes(),
      "a reference was removed while an embed of an empty file named nothing sent",
    ).toBe(0);
    expect(empty.value.embeds).toEqual([
      expect.objectContaining({
        path: "Note.md",
        reason: expect.stringContaining(
          "![](empty.png) names no file",
        ) as unknown,
      }),
    ]);

    edit(harness, "Note.md", "![](empty.png)", "![](b.png)");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      await deletes(),
      "no removal was queued at all, so the one held back above is absent for nothing",
    ).toBe(1);
    expect(
      heldEdges(edges),
      "the removal held back while an embed named nothing never landed",
    ).toEqual([`${note} references ${b}`, ...attachments].sort());
  });

  it("lists under has-attachment only what the body does not embed", async () => {
    const made = await edgeHarness(
      "folder-embed-has-attachment",
      [
        {
          id: host,
          properties: { title: "Host", body: "shown ![](pic.png)\n" },
        },
        fileRow(pic, "pic.png", png(1)),
        fileRow(scan, "scan.png", png(2)),
      ],
      [
        attached("01a00000-0000-7000-8000-00000000e2e7", pic, host),
        attached("01a00000-0000-7000-8000-00000000e2e8", scan, host),
        referenced("01a00000-0000-7000-8000-00000000e2d7", host, pic),
      ],
    );
    harness = made.harness;
    scriptBlob(harness.server, png(1));
    scriptBlob(harness.server, png(2));
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    expect(
      frontOf(harness, "Host.md"),
      "an attachment the body does not embed is not listed, so its edge is shown in no file",
    ).toContain('has-attachment:\n  - "[[scan.png]]"');
    expect(
      frontOf(harness, "Host.md"),
      "an attachment the body embeds is listed under has-attachment too, so one edge is said twice",
    ).not.toContain("pic.png");
    expect(existsSync(join(harness.dir, "pic.png"))).toBe(true);
    expect(
      readFileSync(join(harness.dir, "scan.png")),
      "an attachment nothing embeds was not written beside its document",
    ).toEqual(png(2));

    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentEdgeWrites(harness)).toEqual([]);
    edit(
      harness,
      "Host.md",
      /has-attachment:\n {2}- "\[\[scan\.png\]\]"\n/,
      "",
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(heldEdges(made.door)).toEqual(
      [`${host} references ${pic}`, `${pic} attached-to ${host}`].sort(),
    );
    expect(existsSync(join(harness.dir, "scan.png"))).toBe(true);
    expect(pushed.ok && pushed.value.pull?.unmatched).toBe(1);
  });

  it("reads an embed of a note, even one with a dot in its name, as text", async () => {
    harness = await folderHarness("folder-embed-dotted-note");
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    writeFileSync(join(harness.dir, "a.png"), png(1));
    writeFileSync(join(harness.dir, "b.png"), png(2));
    put(harness, "Dr. Smith.md", "---\ntitle: Dr. Smith\n---\na person\n");
    put(harness, "plain.txt", "a text file\n");
    put(
      harness,
      "Note.md",
      "---\ntitle: Note\n---\n![](a.png)\n![](b.png)\n![[Dr. Smith]] ![[v1.2 plan]] ![[2024.05.01]] ![](Dr.%20Smith.md) ![](Other Note.md) ![](plain.txt) ![](../away.png)\n",
    );
    const first = await harness.folder.push();
    expect(first.ok, JSON.stringify(first)).toBe(true);
    if (!first.ok) return;
    const note = createdFor(harness, "Note");
    const a = createdFor(harness, "a.png");
    const b = createdFor(harness, "b.png");
    const attachments = [
      `${a} attached-to ${note}`,
      `${b} attached-to ${note}`,
    ];
    expect(heldEdges(edges)).toEqual(
      [
        `${note} references ${a}`,
        `${note} references ${b}`,
        ...attachments,
      ].sort(),
    );
    const outside = [
      expect.objectContaining({
        path: "Note.md",
        reason: expect.stringContaining(
          "![](../away.png) leads out",
        ) as unknown,
      }),
    ];
    expect(
      first.value.scan.embeds,
      "an embed of a note was read as an embed of a file that names nothing",
    ).toEqual(outside);
    expect(
      first.value.pull?.embeds,
      "a pull read an embed of a note as an embed of a file",
    ).toEqual(outside);

    edit(harness, "Note.md", "![](a.png)\n", "");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      heldEdges(edges),
      "an embed of a note with a dot in its name held back the removal of a taken-out embed's reference",
    ).toEqual([`${note} references ${b}`, ...attachments].sort());
  });

  it("reads embeds in a Markdown body only, and none shown in code", async () => {
    harness = await folderHarness("folder-embed-code");
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    for (const [name, last] of [
      ["a.png", 1],
      ["fenced.png", 2],
      ["inline.png", 3],
      ["plain.png", 4],
    ] as const) {
      writeFileSync(join(harness.dir, name), png(last));
    }
    put(
      harness,
      "Note.md",
      [
        "---\ntitle: Note\n---",
        "![](a.png) ![](../away.png)",
        "```md\n![](fenced.png) ![](../hidden.png)\n```",
        "write `![[inline.png]]` to show one",
        "````\n```\n![](long.png)\n````",
        "%% ![](obsidian.png) %% and <!-- ![](html.png)",
        "--> after",
        "",
      ].join("\n"),
    );
    for (const [name, last] of [
      ["long.png", 5],
      ["obsidian.png", 6],
      ["html.png", 7],
    ] as const) {
      writeFileSync(join(harness.dir, name), png(last));
    }
    put(harness, "plain.txt", "![](plain.png)\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentTitles(harness).sort(),
      "an embed shown in code, or one in a file that is not Markdown, sent its file",
    ).toEqual(["Note", "a.png", "plain"]);
    expect(heldEdges(edges)).toEqual([
      `${createdFor(harness, "Note")} references ${createdFor(harness, "a.png")}`,
      `${createdFor(harness, "a.png")} attached-to ${createdFor(harness, "Note")}`,
    ]);
    expect(
      pushed.value.scan.embeds,
      "an embed in code was reported, or the one outside code was not",
    ).toEqual([
      expect.objectContaining({
        path: "Note.md",
        reason: expect.stringContaining(
          "![](../away.png) leads out",
        ) as unknown,
      }),
    ]);
  });

  it("reads an embed's path as Obsidian reads one", async () => {
    harness = await folderHarness("folder-embed-paths");
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    const files: Array<[string, number]> = [
      ["my image.png", 1],
      ["img/query.png", 2],
      ["img/rooted.png", 3],
      ["sub/near.png", 4],
      ["far.png", 5],
      ["sub/x.png", 6],
      ["my_pic one.png", 7],
      ["sub/sized.png", 8],
      ["img/h#h.png", 9],
      ["img/pic (2).png", 10],
      ["img/pic (3).png", 11],
    ];
    for (const [name, last] of files) {
      mkdirSync(join(harness.dir, name, ".."), { recursive: true });
      writeFileSync(join(harness.dir, name), png(last));
    }
    put(
      harness,
      "sub/Note.md",
      [
        "---\ntitle: Note\n---",
        "![](../my%20image.png)",
        "![](../img/query.png?v=2)",
        "![](/img/rooted.png#part)",
        "![[./near.png]]",
        "![[../far.png]]",
        "![](../my\\_pic%20one.png)",
        // `%23` is a `#` in the name, and an escaped `?` still ends the path.
        "![](../img/h%23h.png) ![](../img/query.png\\?v=3)",
        "![](../img/pic%20(2).png) ![](../img/pic%20\\(3\\).png)",
        "| h | h |\n| - | - |\n| a | ![[sized.png\\|200]] |",
        // Addresses, never a file here, though a file of the name is.
        "![](https://example.com/x.png) ![](//cdn.example.com/x.png) ![](#x.png)",
        "![](../../away.png)",
        "",
      ].join("\n"),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentTitles(harness).sort(),
      "an embed's path was not read as Obsidian reads it, or an address was read as a file here",
    ).toEqual([
      "Note",
      "far.png",
      "h#h.png",
      "my image.png",
      "my_pic one.png",
      "near.png",
      "pic (2).png",
      "pic (3).png",
      "query.png",
      "rooted.png",
      "sized.png",
    ]);
    expect(heldEdges(edges)).toHaveLength(20);
    expect(
      pushed.value.scan.embeds,
      "a path read as Obsidian reads it was reported, or the one leading out was not",
    ).toEqual([
      expect.objectContaining({
        path: "sub/Note.md",
        reason: expect.stringContaining(
          "![](../../away.png) leads out",
        ) as unknown,
      }),
    ]);
  });

  it("reads an embed by name as Obsidian resolves a name", async () => {
    harness = await folderHarness("folder-embed-names");
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    // Deeper but first in path order, then two as shallow as each other.
    const files: Array<[string, number]> = [
      ["a/z/pic.png", 1],
      ["b/pic.png", 2],
      ["notes/pic.png", 3],
      ["a/b/pic.png", 4],
      // Ends in `z/pic.png` but not at a directory's edge.
      ["bz/pic.png", 5],
    ];
    for (const [name, last] of files) {
      mkdirSync(join(harness.dir, name, ".."), { recursive: true });
      writeFileSync(join(harness.dir, name), png(last));
    }
    put(harness, "notes/Near.md", "---\ntitle: Near\n---\n![[pic.png]]\n");
    put(harness, "x/Far.md", "---\ntitle: Far\n---\n![[pic.png]]\n");
    put(harness, "x/Deep.md", "---\ntitle: Deep\n---\n![[z/pic.png]]\n");
    put(harness, "a/b/Rooted.md", "---\ntitle: Rooted\n---\n![[b/pic.png]]\n");
    put(harness, "x/Edge.md", "---\ntitle: Edge\n---\n![[c.png]]\n");
    put(harness, "x/Case.md", "---\ntitle: Case\n---\n![[PIC.PNG]]\n");
    put(
      harness,
      "x/Both.md",
      "---\ntitle: Both\n---\n![](../a/z/pic.png) ![](../b/pic.png)\n",
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    const edge = [
      expect.objectContaining({
        path: "x/Edge.md",
        reason: expect.stringContaining("![[c.png]] names no") as unknown,
      }),
    ];
    expect(
      pushed.value.scan.embeds,
      "a name was read as matching inside a file's name",
    ).toEqual(edge);
    expect(
      pushed.value.pull?.embeds,
      "a path embed was not read as the attachment bound at its path",
    ).toEqual(edge);
    const at = new Map(
      [...edges.placements(harness.settings.id)].map(([id, path]) => [
        String(path),
        id,
      ]),
    );
    const embedded: Array<[string, string]> = [
      ["notes/pic.png", "Near"],
      ["b/pic.png", "Far"],
      ["a/z/pic.png", "Deep"],
      ["b/pic.png", "Rooted"],
      ["b/pic.png", "Case"],
      ["a/z/pic.png", "Both"],
      ["b/pic.png", "Both"],
    ];
    expect(heldEdges(edges)).toEqual(
      embedded
        .flatMap(([path, title]) => {
          const file = String(at.get(path));
          const note = createdFor(harness!, title);
          return [`${note} references ${file}`, `${file} attached-to ${note}`];
        })
        .sort(),
    );
  });

  it("writes a file embedded by name where its placement already answers to the name", async () => {
    const made = await placedEmbeds(
      "folder-embed-named-placed",
      [
        {
          id: host,
          properties: {
            title: "Host",
            body: "a chart ![[chart.png]] and a logo ![[logo.png]]\n",
          },
        },
        fileRow(chart, "chart.png", png(2)),
        fileRow(scan, "logo.png", png(3)),
      ],
      [
        attached("01a00000-0000-7000-8000-00000000e2ea", chart, host),
        attached("01a00000-0000-7000-8000-00000000e2ed", scan, host),
        referenced("01a00000-0000-7000-8000-00000000e2de", host, chart),
        referenced("01a00000-0000-7000-8000-00000000e2df", host, scan),
      ],
      {
        [host]: "notes/Host.md",
        [chart]: "charts/chart.png",
        [scan]: "art/other.png",
      },
    );
    harness = made.harness;
    scriptBlob(harness.server, png(2));
    scriptBlob(harness.server, png(3));
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    expect(
      readFileSync(join(harness.dir, "charts", "chart.png")),
      "a file embedded by name was not written where its placement already answers to the name",
    ).toEqual(png(2));
    expect(existsSync(join(harness.dir, "notes", "chart.png"))).toBe(false);
    expect(
      readFileSync(join(harness.dir, "art", "other.png")),
      "a placed file was written where a name its placement does not answer to puts a new one",
    ).toEqual(png(3));
    expect(existsSync(join(harness.dir, "notes", "logo.png"))).toBe(false);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      harness.server.requests
        .filter(
          (request) =>
            request.pathname.startsWith("/edges") && request.method !== "GET",
        )
        .map((request) => `${request.method} ${request.pathname}`),
      "a fresh machine moved a placement",
    ).toEqual([]);
    expect(made.door.placements(harness.settings.id)).toEqual(
      new Map([
        [host, "notes/Host.md"],
        [chart, "charts/chart.png"],
        [scan, "art/other.png"],
      ]),
    );
  });

  it("writes a file embedded by name where another embed's path names it", async () => {
    const made = await placedEmbeds(
      "folder-embed-named-path",
      [
        {
          id: host,
          properties: { title: "One", body: "a logo ![](sub/logo.png)\n" },
        },
        {
          id: other,
          properties: { title: "Two", body: "the same ![[logo.png]]\n" },
        },
        fileRow(scan, "logo.png", png(4)),
      ],
      [
        attached("01a00000-0000-7000-8000-00000000e2f1", scan, host),
        attached("01a00000-0000-7000-8000-00000000e2f2", scan, other),
      ],
      {},
    );
    harness = made.harness;
    scriptBlob(harness.server, png(4));
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(readFileSync(join(harness.dir, "sub", "logo.png"))).toEqual(png(4));
    expect(
      existsSync(join(harness.dir, "logo.png")),
      "a name another embed's path answers to was written beside its note",
    ).toBe(false);
    expect(pulled.value.embeds).toEqual([]);
  });

  it("follows an embedded file renamed away from its link, and says the link names nothing", async () => {
    harness = await folderHarness("folder-embed-renamed");
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    writeFileSync(join(harness.dir, "a.png"), png(1));
    put(harness, "Note.md", "---\ntitle: Note\n---\n![](a.png)\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const before = heldEdges(edges);
    expect(before).toHaveLength(2);

    renameSync(join(harness.dir, "a.png"), join(harness.dir, "renamed.png"));
    const renamed = await harness.folder.push();
    expect(renamed.ok, JSON.stringify(renamed)).toBe(true);
    if (!renamed.ok) return;
    expect(renamed.value.scan.renamed).toBe(1);
    expect(existsSync(join(harness.dir, "renamed.png"))).toBe(true);
    expect(
      existsSync(join(harness.dir, "a.png")),
      "a file renamed away from its link was moved back",
    ).toBe(false);
    expect(heldEdges(edges), "the rename changed an edge").toEqual(before);
    expect(
      renamed.value.pull?.embeds,
      "a link that no longer names its file was not reported",
    ).toEqual([
      expect.objectContaining({
        path: "Note.md",
        flag: "embed",
        reason: expect.stringContaining(
          "![](a.png) names no attachment",
        ) as unknown,
      }),
    ]);
    expect(
      (
        parseYaml(frontOf(harness, "Note.md").slice(4, -4)) as Record<
          string,
          unknown
        >
      )["has-attachment"],
      "an attachment the body no longer shows is not listed",
    ).toEqual(["[[renamed.png]]"]);
    expect(renamed.value.pull?.unmatched).toBe(0);

    edit(harness, "Note.md", "![](a.png)", "![](renamed.png)");
    const mended = await harness.folder.push();
    expect(mended.ok, JSON.stringify(mended)).toBe(true);
    if (!mended.ok) return;
    expect(mended.value.pull?.embeds).toEqual([]);
    expect(mended.value.pull?.unmatched).toBe(0);
    expect(frontOf(harness, "Note.md")).not.toContain("has-attachment");
    expect(heldEdges(edges)).toEqual(before);
    expect(sentTitles(harness)).toEqual(["Note", "a.png"]);
  });

  it("reports an embed of a file the key cannot read, and writes nothing for it", async () => {
    const secret = "01a00000-0000-7000-8000-00000000e2ff";
    const made = await edgeHarness(
      "folder-embed-unreadable",
      [
        {
          id: host,
          properties: {
            title: "Host",
            body: "![](shown.png) ![](secret.png)\n",
          },
        },
        fileRow(pic, "shown.png", png(1)),
      ],
      [
        attached("01a00000-0000-7000-8000-00000000e2eb", pic, host),
        attached("01a00000-0000-7000-8000-00000000e2ec", secret, host),
      ],
    );
    harness = made.harness;
    scriptBlob(harness.server, png(1));
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(
      readFileSync(join(harness.dir, "shown.png")),
      "the pull wrote no embedded file at all, so the one below is absent for nothing",
    ).toEqual(png(1));
    expect(existsSync(join(harness.dir, "secret.png"))).toBe(false);
    expect(
      pulled.value.embeds,
      "an embed of a file the key cannot read was not reported",
    ).toEqual([
      expect.objectContaining({
        path: "Host.md",
        flag: "embed",
        reason: expect.stringContaining(
          "![](secret.png) names no attachment",
        ) as unknown,
      }),
    ]);
  });

  it("holds attachments whole only where its query holds a document", async () => {
    const wholeTypes = (made: FolderHarness): Array<string | null> => [
      ...new Set(
        made.server.requests
          .filter((request) => request.pathname === "/edges")
          .map((request) => request.query.get("edge_type")),
      ),
    ];
    harness = await folderHarness("folder-embed-whole-notes");
    expect(
      wholeTypes(harness),
      "a folder of notes did not hold attached-to whole, so the check below is about nothing",
    ).toContain("attached-to");
    second = await folderHarness("folder-embed-whole-files", {
      settings: { query: { types: ["core.file"] } },
    });
    expect(
      wholeTypes(second),
      "a folder of files alone, which embeds nothing, held every attachment whole",
    ).not.toContain("attached-to");
    const every = await folderHarness("folder-embed-whole-every", {
      settings: { query: {} },
    });
    try {
      expect(
        wholeTypes(every),
        "a query naming no type, which holds notes, did not hold attachments whole",
      ).toContain("attached-to");
    } finally {
      await every.stop();
    }
  });

  it("keeps an embedded file archived elsewhere where its query holds active items only", async () => {
    const gone = "01a00000-0000-7000-8000-00000000e2f1";
    const picRow = fileRow(pic, "pic.png", png(1));
    const goneRow: WireItemOptions = {
      id: gone,
      properties: { title: "Gone", body: "archived too\n" },
    };
    const made = await edgeHarness(
      "folder-embed-archived",
      [
        { id: host, properties: { title: "Host", body: "![](pic.png)\n" } },
        goneRow,
        picRow,
      ],
      [attached("01a00000-0000-7000-8000-00000000e2f2", pic, host)],
      {
        settings: { query: { types: ["core.note"], state: ["active"] } },
        events: [
          copyReplay("3", [
            copyItemEvent(
              "2",
              "item.state_changed",
              wireItem({ ...picRow, state: "archived" }),
            ),
            copyItemEvent(
              "3",
              "item.state_changed",
              wireItem({ ...goneRow, state: "archived" }),
            ),
          ]),
        ],
      },
    );
    harness = made.harness;
    scriptBlob(harness.server, png(1));
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(existsSync(join(harness.dir, "pic.png"))).toBe(true);
    const caught = await harness.folder.device().catchUp();
    expect(
      caught.ok ? caught.value.applied : 0,
      "the archives never reached the copy",
    ).toBe(2);
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(
      [pulled.value.removed, existsSync(join(harness.dir, "Gone.md"))],
      "a note archived beside it kept its file, so the one below is kept for nothing",
    ).toEqual([1, false]);
    expect(
      readFileSync(join(harness.dir, "pic.png")),
      "a file the note still embeds was taken away because it was archived",
    ).toEqual(png(1));
    expect(pulled.value.unmatched).toBe(0);
  });

  it("lists a trashed embedded file under has-attachment no more than a held one", async () => {
    const picRow = fileRow(pic, "pic.png", png(1));
    const made = await edgeHarness(
      "folder-embed-trashed",
      [
        { id: host, properties: { title: "Host", body: "![](pic.png)\n" } },
        picRow,
      ],
      [attached("01a00000-0000-7000-8000-00000000e2f3", pic, host)],
      {
        events: [
          copyReplay("2", [
            copyItemEvent(
              "2",
              "item.trashed",
              wireItem({ ...picRow, state: "trashed" }),
            ),
          ]),
        ],
      },
    );
    harness = made.harness;
    scriptBlob(harness.server, png(1));
    expect((await harness.folder.pull()).ok).toBe(true);
    const caught = await harness.folder.device().catchUp();
    expect(caught.ok ? caught.value.applied : 0).toBe(1);
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(
      [pulled.value.removed, existsSync(join(harness.dir, "pic.png"))],
      "the trash never reached the folder, so what the note says below is about nothing",
    ).toEqual([1, false]);
    expect(
      frontOf(harness, "Host.md"),
      "an embedded file in the bin was listed under has-attachment beside its embed",
    ).not.toContain("has-attachment");
  });

  it("reads an embed's path whatever its case, and keeps the file's own name", async () => {
    harness = await folderHarness("folder-embed-case");
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    writeFileSync(join(harness.dir, "t10.png"), png(1));
    writeFileSync(join(harness.dir, "b.png"), png(2));
    put(harness, "Note.md", "---\ntitle: Note\n---\n![](T10.PNG) ![](b.png)\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    const note = createdFor(harness, "Note");
    const t10 = createdFor(harness, "t10.png");
    const b = createdFor(harness, "b.png");
    expect(
      heldEdges(edges),
      "an embed differing from its file only in case named nothing",
    ).toEqual(
      [
        `${note} references ${t10}`,
        `${note} references ${b}`,
        `${t10} attached-to ${note}`,
        `${b} attached-to ${note}`,
      ].sort(),
    );
    expect(pushed.value.scan.embeds).toHaveLength(0);
    edit(harness, "Note.md", " ![](b.png)", "");
    const again = await harness.folder.push();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    if (!again.ok) return;
    expect(
      heldEdges(edges),
      "an embed differing from its file in case held back a removal",
    ).toEqual(
      [
        `${note} references ${t10}`,
        `${t10} attached-to ${note}`,
        `${b} attached-to ${note}`,
      ].sort(),
    );
    expect(again.value.pull?.unwritten).toBe(0);
    expect(
      readdirSync(harness.dir)
        .filter((name) => name.endsWith(".png"))
        .sort(),
      "the pull wrote the file under the link's case beside its own",
    ).toEqual(["b.png", "t10.png"]);

    const fresh = await placedEmbeds(
      "folder-embed-case-fresh",
      [
        { id: host, properties: { title: "Host", body: "![](T10.PNG)\n" } },
        fileRow(pic, "t10.png", png(1)),
      ],
      [attached("01a00000-0000-7000-8000-00000000e2f4", pic, host)],
      { [host]: "Host.md", [pic]: "t10.png" },
    );
    const elsewhere = fresh.harness;
    second = elsewhere;
    scriptBlob(elsewhere.server, png(1));
    expect((await elsewhere.folder.pull()).ok).toBe(true);
    expect(
      readdirSync(elsewhere.dir)
        .filter((name) => !name.startsWith("."))
        .sort(),
      "a fresh machine wrote the file under the link's case",
    ).toEqual(["Host.md", "t10.png"]);
  });

  it("reads a name two attachments share as neither, and says so", async () => {
    const twin = "01a00000-0000-7000-8000-00000000e2f5";
    const made = await edgeHarness(
      "folder-embed-shared-name",
      [
        {
          id: host,
          properties: { title: "Host", body: "![[dup.png]] ![[one.png]]\n" },
        },
        fileRow(pic, "dup.png", png(1)),
        fileRow(twin, "dup.png", png(2)),
        fileRow(chart, "one.png", png(3)),
      ],
      [
        attached("01a00000-0000-7000-8000-00000000e2f6", pic, host),
        attached("01a00000-0000-7000-8000-00000000e2f7", twin, host),
        attached("01a00000-0000-7000-8000-00000000e2f8", chart, host),
        referenced("01a00000-0000-7000-8000-00000000e2d0", host, chart),
      ],
    );
    harness = made.harness;
    for (const last of [1, 2, 3]) scriptBlob(harness.server, png(last));
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(
      readFileSync(join(harness.dir, "one.png")),
      "the pull wrote no embedded file at all, so the one below is absent for nothing",
    ).toEqual(png(3));
    expect(
      readdirSync(harness.dir)
        .filter((name) => name.startsWith("dup"))
        .map((name) => readFileSync(join(harness!.dir, name))[8])
        .sort(),
      "a name two attachments share was read as one of them",
    ).toEqual([1, 2]);
    expect(pulled.value.embeds).toEqual([
      expect.objectContaining({
        path: "Host.md",
        reason: expect.stringContaining(
          "![[dup.png]] names no attachment",
        ) as unknown,
      }),
    ]);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const named =
      readFileSync(join(harness.dir, "dup.png"))[8] === 1 ? pic : twin;
    expect(sentEdgeWrites(harness)).toHaveLength(1);
    expect(heldEdges(made.door)).toEqual(
      [
        `${pic} attached-to ${host}`,
        `${twin} attached-to ${host}`,
        `${chart} attached-to ${host}`,
        `${host} references ${chart}`,
        `${host} references ${named}`,
      ].sort(),
    );
  });

  it("writes no file a .txt file's text embeds", async () => {
    const plain = "01a00000-0000-7000-8000-00000000e2f9";
    const made = await placedEmbeds(
      "folder-embed-txt-pull",
      [
        { id: host, properties: { title: "Shown", body: "![](y.png)\n" } },
        {
          id: plain,
          properties: { title: "Plain", body: "![](art/x.png)\n" },
        },
        fileRow(pic, "y.png", png(1)),
        fileRow(chart, "x.png", png(2)),
      ],
      [
        attached("01a00000-0000-7000-8000-00000000e2fa", pic, host),
        attached("01a00000-0000-7000-8000-00000000e2fb", chart, plain),
      ],
      { [host]: "Shown.md", [plain]: "Plain.txt" },
      ["core.note"],
    );
    harness = made.harness;
    scriptBlob(harness.server, png(1));
    scriptBlob(harness.server, png(2));
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    expect(read(harness, "Plain.txt")).toBe("![](art/x.png)\n");
    expect(
      readFileSync(join(harness.dir, "y.png")),
      "a Markdown file's embed wrote nothing, so the absence below says nothing",
    ).toEqual(png(1));
    expect(readFileSync(join(harness.dir, "x.png"))).toEqual(png(2));
    expect(
      existsSync(join(harness.dir, "art", "x.png")),
      "a .txt file's text was read as embedding a file",
    ).toBe(false);
  });

  describe("a folder of notes added again over the files its notes embed", () => {
    const [photo, copy, large, logo] = [
      "01a00000-0000-7000-8000-00000000e401",
      "01a00000-0000-7000-8000-00000000e402",
      "01a00000-0000-7000-8000-00000000e403",
      "01a00000-0000-7000-8000-00000000e404",
    ];
    const edgeId = (n: number): string =>
      `01a00000-0000-7000-8000-00000000e4${String(n).padStart(2, "0")}`;

    async function boundIds(
      made: FolderHarness,
    ): Promise<Record<string, string | undefined>> {
      const status = await made.folder.status();
      if (!status.ok) throw new Error(JSON.stringify(status));
      return Object.fromEntries(
        status.value.files.map((file) => [file.path, file.item_id]),
      );
    }

    function idByTitle(
      created: Array<Record<string, unknown>>,
      title: string,
    ): unknown {
      const named = created.filter(
        (create) => (create.properties as { title?: string }).title === title,
      );
      expect(named).toHaveLength(1);
      return named[0]!.id;
    }

    async function pulledAndRemoved(made: FolderHarness): Promise<void> {
      for (const pass of ["first", "second"]) {
        const pushed = await made.folder.push();
        expect(pushed.ok, `${pass} push: ${JSON.stringify(pushed)}`).toBe(true);
      }
      const removed = await made.folder.remove();
      expect(removed.ok, JSON.stringify(removed)).toBe(true);
    }

    it("takes each back as its own item by placement and bytes, and plans and sends nothing", async () => {
      // Several MB, so the bytes are compared from a file this size too.
      const big = Buffer.concat([png(7), Buffer.alloc(4 * 1024 * 1024, 0x2a)]);
      const made = await placedEmbeds(
        "folder-embed-added-again",
        [
          {
            id: host,
            properties: {
              title: "Host",
              body: "![](photo.png)\n![](copy.png)\n![](big.png)\n",
            },
          },
          fileRow(photo, "photo.png", png(5)),
          fileRow(copy, "copy.png", png(5)),
          fileRow(large, "big.png", big),
        ],
        [
          attached(edgeId(11), photo, host),
          attached(edgeId(12), copy, host),
          attached(edgeId(13), large, host),
        ],
        {
          [host]: "Host.md",
          [photo]: "photo.png",
          [copy]: "copy.png",
          [large]: "big.png",
        },
        ["core.note"],
      );
      harness = made.harness;
      acceptUploads(harness.server);
      scriptBlob(harness.server, png(5));
      scriptBlob(harness.server, big);
      await pulledAndRemoved(harness);
      expect(readFileSync(join(harness.dir, "copy.png"))).toEqual(png(5));
      expect(readFileSync(join(harness.dir, "big.png"))).toEqual(big);

      const added = await harness.folder.add(harness.settings.id, {
        confirm: false,
      });
      expect(added.ok, JSON.stringify(added)).toBe(true);
      if (!added.ok) return;
      expect(
        added.value.first_sync,
        "a folder of notes added again over the files its notes embed planned to send them as new items",
      ).toEqual({
        waiting: false,
        write: null,
        send: null,
        beside: null,
        left: null,
        unread: null,
      });
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        sentCreates(harness),
        "a file a note embeds was sent again as a new item",
      ).toEqual([]);
      expect(sentUpdates(harness)).toEqual([]);
      expect(await boundIds(harness)).toEqual({
        "Host.md": host,
        "photo.png": photo,
        "copy.png": copy,
        "big.png": large,
      });
      expect(
        readdirSync(harness.dir)
          .filter((name) => !name.startsWith("."))
          .sort(),
        "the pull wrote an embedded file again beside the one that held it",
      ).toEqual(["Host.md", "big.png", "copy.png", "photo.png"]);
    });

    it("takes back the file a note embeds when the add confirms its first sync at once", async () => {
      const made = await placedEmbeds(
        "folder-embed-added-again-yes",
        [
          {
            id: host,
            properties: { title: "Host", body: "![](photo.png)\n" },
          },
          fileRow(photo, "photo.png", png(5)),
        ],
        [attached(edgeId(16), photo, host)],
        { [host]: "Host.md", [photo]: "photo.png" },
        ["core.note"],
      );
      harness = made.harness;
      acceptUploads(harness.server);
      scriptBlob(harness.server, png(5));
      await pulledAndRemoved(harness);
      expect(readFileSync(join(harness.dir, "photo.png"))).toEqual(png(5));

      // `--yes`, so no plan reads the folder before its first sync.
      const added = await harness.folder.add(harness.settings.id);
      expect(added.ok, JSON.stringify(added)).toBe(true);
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        sentCreates(harness),
        "a file a note embeds was sent again as a new item",
      ).toEqual([]);
      expect(await boundIds(harness)).toEqual({
        "Host.md": host,
        "photo.png": photo,
      });
      expect(
        readdirSync(harness.dir)
          .filter((name) => !name.startsWith("."))
          .sort(),
        "the pull wrote an embedded file again beside the one that held it",
      ).toEqual(["Host.md", "photo.png"]);
    });

    it("keeps a file whose bytes changed while it was away as a conflicted copy, sends one that holds the bytes of a file placed elsewhere as new, and loses neither item's bytes", async () => {
      const made = await placedEmbeds(
        "folder-embed-added-again-not",
        [
          {
            id: host,
            properties: {
              title: "Host",
              body: "![](chart.png)\n![](logo.png)\n",
            },
          },
          fileRow(chart, "chart.png", png(6)),
          fileRow(logo, "logo.png", png(8)),
        ],
        [attached(edgeId(14), chart, host), attached(edgeId(15), logo, host)],
        {
          [host]: "Host.md",
          [chart]: "chart.png",
          [logo]: "logo.png",
        },
        ["core.note"],
      );
      harness = made.harness;
      acceptUploads(harness.server);
      scriptBlob(harness.server, png(6));
      scriptBlob(harness.server, png(8));
      await pulledAndRemoved(harness);
      writeFileSync(join(harness.dir, "chart.png"), png(9));
      mkdirSync(join(harness.dir, "Other"));
      writeFileSync(join(harness.dir, "Other", "logo.png"), png(8));
      edit(
        harness,
        "Host.md",
        "![](logo.png)\n",
        "![](logo.png)\n![](Other/logo.png)\n",
      );

      const added = await harness.folder.add(harness.settings.id, {
        confirm: false,
      });
      expect(added.ok, JSON.stringify(added)).toBe(true);
      if (!added.ok) return;
      expect(added.value.first_sync).toEqual({
        waiting: true,
        write: 0,
        send: 1,
        beside: 0,
        left: 0,
        unread: null,
      });
      expect((await harness.folder.confirm()).ok).toBe(true);
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      const created = sentCreates(harness);
      expect(
        created
          .map((create) => create.id)
          .filter((id) => id === chart || id === logo),
        "a file whose bytes are not its placed item's was taken as that item",
      ).toEqual([]);
      expect(
        created
          .map((create) => [
            (create.properties as { title?: string }).title,
            create.conflicted_copy_of ?? null,
          ])
          .sort(),
        "a file whose bytes or text changed while it was away was not kept beside its item",
      ).toEqual([
        ["Host", host],
        ["chart.png", chart],
        ["logo.png", null],
      ]);
      expect(
        sentUpdates(harness),
        "a file with no record overwrote its item",
      ).toEqual([]);
      const bound = await boundIds(harness);
      expect(bound["logo.png"]).toBe(logo);
      expect(bound["Other/logo.png"]).toBe(idByTitle(created, "logo.png"));
      expect(bound["chart.png"]).toBe(chart);
      expect(readFileSync(join(harness.dir, "chart.png"))).toEqual(png(6));
      expect(bound["chart (2).png"]).toBe(idByTitle(created, "chart.png"));
      expect(readFileSync(join(harness.dir, "chart (2).png"))).toEqual(png(9));
      expect(
        harness.server.requests.filter(
          (request) => request.method === "DELETE",
        ),
      ).toEqual([]);
    });
    it("holds a file a note embeds while the item attached there cannot be read, sends the rest, and takes it back once it can", async () => {
      const made = await placedEmbeds(
        "folder-embed-added-again-unread",
        [
          {
            id: host,
            properties: { title: "Host", body: "![](photo.png)\n" },
          },
          fileRow(photo, "photo.png", png(5)),
        ],
        [attached(edgeId(17), photo, host)],
        { [host]: "Host.md", [photo]: "photo.png" },
        ["core.note"],
      );
      harness = made.harness;
      acceptUploads(harness.server);
      scriptBlob(harness.server, png(5));
      await pulledAndRemoved(harness);
      made.unread.set(photo, {
        kind: "json",
        status: 503,
        body: { error: { code: "unavailable", message: "scripted" } },
      });
      writeFileSync(join(harness.dir, "New.md"), "A new note.\n");

      const added = await harness.folder.add(harness.settings.id);
      expect(added.ok, JSON.stringify(added)).toBe(true);
      const held = await harness.folder.push();
      expect(held.ok, JSON.stringify(held)).toBe(true);
      if (!held.ok) return;
      expect(
        held.value.scan.flagged.map((file) => [file.path, file.flag]),
      ).toEqual([["photo.png", "waiting"]]);
      expect(held.value.scan.flagged[0]?.reason).toContain(
        "cannot be read yet",
      );
      // The witness that the push sent what it could: the new note.
      expect(
        sentCreates(harness).map(
          (create) => (create.properties as { title?: string }).title,
        ),
        "a file a note embeds was sent as a new item while its item could not be read",
      ).toEqual(["New"]);

      made.unread.delete(photo);
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(pushed.ok && pushed.value.scan.flagged).toEqual([]);
      expect(
        sentCreates(harness).map(
          (create) => (create.properties as { title?: string }).title,
        ),
      ).toEqual(["New"]);
      const bound = await boundIds(harness);
      expect(bound["photo.png"]).toBe(photo);
      expect(
        readdirSync(harness.dir)
          .filter((name) => !name.startsWith("."))
          .sort(),
        "the pull wrote an embedded file again beside the one that held it",
      ).toEqual(["Host.md", "New.md", "photo.png"]);
    });
  });

  describe("a pull over an attached file the server refuses to show", () => {
    const refusals: Array<[string, Answer]> = [
      [
        "a conflict",
        {
          kind: "json",
          status: 409,
          body: { error: { code: "conflict", message: "scripted" } },
        },
      ],
      [
        "an invalid request",
        {
          kind: "json",
          status: 400,
          body: { error: { code: "invalid_request", message: "scripted" } },
        },
      ],
    ];

    it.each(refusals)(
      "writes the other files, reports the attachment and asks for it again, when its read is %s",
      async (_, refusal) => {
        const made = await placedEmbeds(
          "folder-pull-refused-attachment",
          [
            { id: host, properties: { title: "Host", body: "A note.\n" } },
            { id: other, properties: { title: "Other", body: "Another.\n" } },
            fileRow(pic, "pic.png", png(5)),
          ],
          [attached("01a00000-0000-7000-8000-00000000e3f2", pic, host)],
          { [host]: "Host.md", [other]: "Other.md", [pic]: "pic.png" },
          ["core.note"],
        );
        harness = made.harness;
        scriptBlob(harness.server, png(5));
        made.unread.set(pic, refusal);

        const pulled = await harness.folder.pull();
        expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
        if (!pulled.ok) return;
        expect(
          readdirSync(harness.dir)
            .filter((name) => !name.startsWith("."))
            .sort(),
          "a refused read of one attachment stopped the files after it",
        ).toEqual(["Host.md", "Other.md"]);
        const held = pulled.value.embeds.filter(
          (embed) => embed.flag === "attachment",
        );
        expect(held.map((embed) => [embed.path, embed.item])).toEqual([
          ["Host.md", pic],
        ]);
        expect(held[0]?.reason).toContain(pic);
        expect(held[0]?.reason).toContain("cannot be read");
        const status = async () => {
          const read = await harness!.folder.status();
          return read.ok
            ? read.value.files.map((file) => [
                file.path,
                file.status,
                file.flag,
                file.reason?.includes(pic),
              ])
            : read.refusal;
        };
        expect(await status(), "the folder said it was in step").toEqual([
          ["Host.md", "held", "attachment", true],
          ["Other.md", "in_step", undefined, undefined],
        ]);

        made.unread.delete(pic);
        const again = await harness.folder.pull();
        expect(again.ok, JSON.stringify(again)).toBe(true);
        if (!again.ok) return;
        expect(again.value.embeds).toEqual([]);
        expect(
          readdirSync(harness.dir)
            .filter((name) => !name.startsWith("."))
            .sort(),
        ).toEqual(["Host.md", "Other.md", "pic.png"]);
        expect(await status()).toEqual(
          ["Host.md", "Other.md", "pic.png"].map((path) => [
            path,
            "in_step",
            undefined,
            undefined,
          ]),
        );
      },
    );

    it("reads an attachment again when the pull before was stopped while it read it", async ({
      signal,
    }) => {
      const made = await placedEmbeds(
        "folder-pull-stopped-attachment",
        [
          { id: host, properties: { title: "Host", body: "![](pic.png)\n" } },
          fileRow(pic, "pic.png", png(5)),
        ],
        [attached("01a00000-0000-7000-8000-00000000e3f2", pic, host)],
        { [host]: "Host.md", [pic]: "pic.png" },
        ["core.note"],
      );
      harness = made.harness;
      scriptBlob(harness.server, png(5));
      made.unread.set(pic, { kind: "stall" });
      const stopped = harness.folder.hold(["folders", "pull", harness.dir]);
      await pollUntil(
        "the read of the attachment",
        () => readsOf(made.harness.server, pic) || undefined,
        signal,
      );
      await stopped.stop();

      made.unread.delete(pic);
      const pulled = await harness.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      expect(
        readdirSync(harness.dir)
          .filter((name) => !name.startsWith("."))
          .sort(),
        "the attachment whose read was cut off was never read again",
      ).toEqual(["Host.md", "pic.png"]);
    });
  });

  it("removes the reference of an embed taken out between two scans before a push", async () => {
    harness = await folderHarness("folder-embed-two-scans");
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    writeFileSync(join(harness.dir, "a.png"), png(1));
    writeFileSync(join(harness.dir, "b.png"), png(2));
    put(harness, "Note.md", "---\ntitle: Note\n---\n![](a.png)\n![](b.png)\n");
    expect((await harness.folder.scan()).ok).toBe(true);
    edit(harness, "Note.md", "![](a.png)\n", "");
    expect((await harness.folder.scan()).ok).toBe(true);
    expect((await harness.folder.push()).ok).toBe(true);
    const note = createdFor(harness, "Note");
    const a = createdFor(harness, "a.png");
    const b = createdFor(harness, "b.png");
    expect(
      heldEdges(edges),
      "an embed taken out before any pull left its reference, since the scan kept no record of it",
    ).toEqual(
      [
        `${note} references ${b}`,
        `${a} attached-to ${note}`,
        `${b} attached-to ${note}`,
      ].sort(),
    );
  });

  describe("a file attached to a document and embedded by none", () => {
    const edgeId = (n: number): string =>
      `01a00000-0000-7000-8000-00000000e3${String(n).padStart(2, "0")}`;

    function images(made: FolderHarness, dir = ""): string[] {
      return readdirSync(join(made.dir, dir))
        .filter((name) => name.endsWith(".png"))
        .sort();
    }

    it("is written beside its document, and its has-attachment line reads back as the same edge", async () => {
      const made = await edgeHarness(
        "folder-attached-beside",
        [
          { id: host, properties: { title: "Host", body: "no picture\n" } },
          fileRow(scan, "scan.png", png(2)),
        ],
        [attached(edgeId(1), scan, host)],
        {
          settings: {
            query: { types: ["core.note"] },
            first_placement: { "core.note": "notes" },
          },
        },
      );
      harness = made.harness;
      scriptBlob(harness.server, png(2));
      const pulled = await harness.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      if (!pulled.ok) return;
      expect(
        readFileSync(join(harness.dir, "notes", "scan.png")),
        "a file attached to a document and embedded by none was not written beside it",
      ).toEqual(png(2));
      expect(pulled.value.unmatched).toBe(0);
      expect(pulled.value.embeds).toEqual([]);
      expect(
        frontOf(harness, "notes/Host.md"),
        "an attachment the body does not show lost its line once its file was written",
      ).toContain('has-attachment:\n  - "[[scan.png]]"');

      expect((await harness.folder.push()).ok).toBe(true);
      edit(harness, "notes/Host.md", "no picture", "still no picture");
      const edited = await harness.folder.push();
      expect(edited.ok, JSON.stringify(edited)).toBe(true);
      expect(
        sentUpdates(harness),
        "the edit to the note was not sent, so the edges below are unchanged for nothing",
      ).toHaveLength(1);
      expect(
        sentEdgeWrites(harness),
        "reading back a written attachment and its line changed an edge",
      ).toEqual([]);
      expect(heldEdges(made.door)).toEqual([`${scan} attached-to ${host}`]);
      expect(made.door.placements(harness.settings.id).get(scan)).toBe(
        "notes/scan.png",
      );
    });

    it("is written under a number where another attachment of its document has its name, whatever the case", async () => {
      const twin = "01a00000-0000-7000-8000-00000000e3a1";
      const cased = "01a00000-0000-7000-8000-00000000e3a2";
      const made = await edgeHarness(
        "folder-attached-shared-name",
        [
          { id: host, properties: { title: "Host", body: "no picture\n" } },
          fileRow(pic, "dup.png", png(1)),
          fileRow(twin, "dup.png", png(2)),
          fileRow(chart, "Logo.png", png(3)),
          fileRow(cased, "logo.png", png(4)),
        ],
        [
          attached(edgeId(2), pic, host),
          attached(edgeId(3), twin, host),
          attached(edgeId(4), chart, host),
          attached(edgeId(5), cased, host),
        ],
      );
      harness = made.harness;
      for (const last of [1, 2, 3, 4]) scriptBlob(harness.server, png(last));
      const pulled = await harness.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      if (!pulled.ok) return;
      const written = images(harness);
      expect(
        written,
        "two attachments sharing a name, or one differing only in case, were not both written",
      ).toHaveLength(4);
      expect(
        new Set(written.map((name) => name.toLowerCase())).size,
        "two attachments were written at names that differ only in case",
      ).toBe(4);
      expect(
        written.map((name) => readFileSync(join(harness!.dir, name))[8]).sort(),
      ).toEqual([1, 2, 3, 4]);

      expect((await harness.folder.push()).ok).toBe(true);
      expect(
        sentEdgeWrites(harness),
        "a has-attachment line beside a numbered attachment named the wrong file",
      ).toEqual([]);
      expect(heldEdges(made.door)).toHaveLength(4);
    });

    it("is written once, beside the first of its documents in path order, and the other is reported", async () => {
      const made = await placedEmbeds(
        "folder-attached-two-dirs",
        [
          { id: host, properties: { title: "First", body: "one\n" } },
          { id: other, properties: { title: "Second", body: "two\n" } },
          fileRow(pic, "pic.png", png(1)),
        ],
        [attached(edgeId(6), pic, host), attached(edgeId(7), pic, other)],
        { [host]: "a/First.md", [other]: "b/Second.md" },
        ["core.note"],
      );
      harness = made.harness;
      scriptBlob(harness.server, png(1));
      const pulled = await harness.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      if (!pulled.ok) return;
      expect(
        readFileSync(join(harness.dir, "a", "pic.png")),
        "a file attached to two documents was not written beside the first in path order",
      ).toEqual(png(1));
      expect(
        images(harness, "b"),
        "a file attached to two documents was written twice",
      ).toEqual([]);
      expect(
        pulled.value.embeds,
        "the document in the other directory was not told where its attachment is",
      ).toEqual([
        expect.objectContaining({
          path: "b/Second.md",
          flag: "attachment",
          reason: expect.stringContaining("a/pic.png") as unknown,
        }),
      ]);
      expect((await harness.folder.push()).ok).toBe(true);
      expect(
        sentEdgeWrites(harness),
        "a document's line naming an attachment written in another directory changed an edge",
      ).toEqual([]);
    });

    it("follows its document to another directory, and goes back beside it when moved away", async () => {
      const made = await placedEmbeds(
        "folder-attached-follows",
        [
          { id: host, properties: { title: "Host", body: "no picture\n" } },
          fileRow(scan, "scan.png", png(2)),
        ],
        [attached(edgeId(8), scan, host)],
        { [host]: "a/Host.md" },
        ["core.note"],
      );
      harness = made.harness;
      scriptBlob(harness.server, png(2));
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(images(harness, "a")).toEqual(["scan.png"]);

      mkdirSync(join(harness.dir, "b"));
      renameSync(
        join(harness.dir, "a", "Host.md"),
        join(harness.dir, "b", "Host.md"),
      );
      const moved = await harness.folder.push();
      expect(moved.ok, JSON.stringify(moved)).toBe(true);
      expect(
        readFileSync(join(harness.dir, "b", "scan.png")),
        "an attachment did not follow its document to another directory",
      ).toEqual(png(2));
      expect(images(harness, "a")).toEqual([]);

      mkdirSync(join(harness.dir, "c"));
      renameSync(
        join(harness.dir, "b", "scan.png"),
        join(harness.dir, "c", "scan.png"),
      );
      const away = await harness.folder.push();
      expect(away.ok, JSON.stringify(away)).toBe(true);
      expect(existsSync(join(harness.dir, "b", "scan.png"))).toBe(true);
      expect(existsSync(join(harness.dir, "c", "scan.png"))).toBe(false);
      expect((await harness.folder.push()).ok).toBe(true);
      expect(made.door.placements(harness.settings.id).get(scan)).toBe(
        "b/scan.png",
      );
      expect(
        heldEdges(made.door),
        "moving a document and its attachment changed an edge",
      ).toEqual([`${scan} attached-to ${host}`]);
      expect(sentCreates(harness)).toEqual([]);
    });

    it("stays as a file the folder no longer holds when its edge is taken away elsewhere", async () => {
      const edge = attached(edgeId(9), scan, host);
      const made = await edgeHarness(
        "folder-attached-edge-gone",
        [
          { id: host, properties: { title: "Host", body: "no picture\n" } },
          fileRow(scan, "scan.png", png(2)),
        ],
        [edge],
        {
          events: [
            copyReplay("2", [edgeEvent("2", "edge.deleted", wireEdge(edge))]),
          ],
        },
      );
      harness = made.harness;
      scriptBlob(harness.server, png(2));
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(existsSync(join(harness.dir, "scan.png"))).toBe(true);
      const caught = await harness.folder.device().catchUp();
      expect(caught.ok ? caught.value.applied : 0).toBe(1);
      const pulled = await harness.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      if (!pulled.ok) return;
      expect(
        frontOf(harness, "Host.md"),
        "the edge taken away still has its line, so the file below is kept for nothing",
      ).not.toContain("has-attachment");
      expect(
        readFileSync(join(harness.dir, "scan.png")),
        "a file whose attachment edge was taken away was removed",
      ).toEqual(png(2));
      expect(pulled.value.unmatched).toBe(1);
      expect(pulled.value.removed).toBe(0);
    });

    it("is trashed once its grace runs out when its file is deleted, and not written again", async () => {
      const made = await edgeHarness(
        "folder-attached-deleted",
        [
          { id: host, properties: { title: "Host", body: "no picture\n" } },
          fileRow(scan, "scan.png", png(2)),
        ],
        [attached(edgeId(16), scan, host)],
      );
      harness = made.harness;
      scriptBlob(harness.server, png(2));
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(images(harness)).toEqual(["scan.png"]);
      const trashes = (): string[] =>
        harness!.server.requests
          .filter(
            (request) =>
              request.method === "DELETE" &&
              /^\/items\/[^/]+$/.test(request.pathname),
          )
          .map((request) => request.pathname);

      rmSync(join(harness.dir, "scan.png"));
      const early = await harness.folder.push();
      expect(early.ok, JSON.stringify(early)).toBe(true);
      expect(
        trashes(),
        "a deleted attachment was trashed inside its grace",
      ).toEqual([]);
      expect(
        images(harness),
        "a pull inside the grace wrote back an attachment the person deleted",
      ).toEqual([]);
      await new Promise((resolve) => setTimeout(resolve, 6_000));
      const late = await harness.folder.push();
      expect(late.ok, JSON.stringify(late)).toBe(true);
      expect(
        trashes(),
        "an attachment deleted on disk was not trashed once its grace ran out",
      ).toEqual([`/items/${scan}`]);
      const pulled = await harness.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      expect(
        images(harness),
        "a trashed attachment was written again beside its document",
      ).toEqual([]);
    });

    it("is not written again once its document embeds it", async () => {
      const made = await edgeHarness(
        "folder-attached-then-embedded",
        [
          { id: host, properties: { title: "Host", body: "no picture\n" } },
          fileRow(scan, "scan.png", png(2)),
        ],
        [attached(edgeId(10), scan, host)],
      );
      harness = made.harness;
      scriptBlob(harness.server, png(2));
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(images(harness)).toEqual(["scan.png"]);
      edit(harness, "Host.md", "no picture", "a picture ![](scan.png)");
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(
        frontOf(harness, "Host.md"),
        "an attachment the body now shows is still listed",
      ).not.toContain("has-attachment");
      expect(
        images(harness),
        "embedding a file already beside its document wrote a second copy",
      ).toEqual(["scan.png"]);
      expect(sentCreates(harness)).toEqual([]);
      expect(
        heldEdges(made.door),
        "the new embed did not reference the file, or changed its attachment",
      ).toEqual(
        [`${host} references ${scan}`, `${scan} attached-to ${host}`].sort(),
      );
    });

    it("leaves with its document, unless the query holds it on its own", async () => {
      const departing = (label: string, types: string[]) =>
        edgeHarness(
          label,
          [
            { id: host, properties: { title: "Host", body: "no picture\n" } },
            { id: other, properties: { title: "Stays", body: "here\n" } },
            fileRow(scan, "scan.png", png(2)),
          ],
          [attached(edgeId(11), scan, host)],
          {
            settings: { query: { types } },
            events: [
              copyReplay("2", [
                copyItemEvent(
                  "2",
                  "item.trashed",
                  wireItem({
                    id: host,
                    properties: { title: "Host", body: "no picture\n" },
                    state: "trashed",
                  }),
                ),
              ]),
            ],
          },
        ).then((made) => made.harness);

      harness = await departing("folder-attached-leaves", ["core.note"]);
      scriptBlob(harness.server, png(2));
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(images(harness)).toEqual(["scan.png"]);
      expect((await harness.folder.device().catchUp()).ok).toBe(true);
      const pulled = await harness.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      if (!pulled.ok) return;
      expect(existsSync(join(harness.dir, "Host.md"))).toBe(false);
      expect(
        images(harness),
        "an attachment stayed after the document it was there for left",
      ).toEqual([]);
      expect([pulled.value.removed, pulled.value.unmatched]).toEqual([2, 0]);

      // The witness: the same departure, with files in the query, keeps it.
      second = await departing("folder-attached-member", [
        "core.note",
        "core.file",
      ]);
      scriptBlob(second.server, png(2));
      expect((await second.folder.pull()).ok).toBe(true);
      expect((await second.folder.device().catchUp()).ok).toBe(true);
      const kept = await second.folder.pull();
      expect(kept.ok, JSON.stringify(kept)).toBe(true);
      if (!kept.ok) return;
      expect(existsSync(join(second.dir, "Host.md"))).toBe(false);
      expect(
        images(second),
        "a file the query holds on its own left with a document it is attached to",
      ).toEqual(["scan.png"]);
      expect(kept.value.removed).toBe(1);
    });

    it("is kept archived elsewhere while its document is held, where the query holds active items only", async () => {
      const gone = "01a00000-0000-7000-8000-00000000e3e1";
      const scanRow = fileRow(scan, "scan.png", png(2));
      const goneRow: WireItemOptions = {
        id: gone,
        properties: { title: "Gone", body: "archived too\n" },
      };
      const made = await edgeHarness(
        "folder-attached-archived",
        [
          { id: host, properties: { title: "Host", body: "no picture\n" } },
          goneRow,
          scanRow,
        ],
        [attached(edgeId(17), scan, host)],
        {
          settings: { query: { types: ["core.note"], state: ["active"] } },
          events: [
            copyReplay("3", [
              copyItemEvent(
                "2",
                "item.state_changed",
                wireItem({ ...scanRow, state: "archived" }),
              ),
              copyItemEvent(
                "3",
                "item.state_changed",
                wireItem({ ...goneRow, state: "archived" }),
              ),
            ]),
          ],
        },
      );
      harness = made.harness;
      scriptBlob(harness.server, png(2));
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(images(harness)).toEqual(["scan.png"]);
      const caught = await harness.folder.device().catchUp();
      expect(caught.ok ? caught.value.applied : 0).toBe(2);
      const pulled = await harness.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      if (!pulled.ok) return;
      expect(
        [pulled.value.removed, existsSync(join(harness.dir, "Gone.md"))],
        "a note archived beside it kept its file, so the one below is kept for nothing",
      ).toEqual([1, false]);
      expect(
        readFileSync(join(harness.dir, "scan.png")),
        "a file attached to a held note was taken away because it was archived",
      ).toEqual(png(2));
      expect(pulled.value.unmatched).toBe(0);
    });

    it("is reported absent where its bytes cannot be had, and the pass goes on", async () => {
      const made = await edgeHarness(
        "folder-attached-absent",
        [
          { id: host, properties: { title: "Host", body: "no picture\n" } },
          fileRow(pic, "pic.png", png(1)),
          fileRow(scan, "scan.png", png(2)),
        ],
        [attached(edgeId(12), pic, host), attached(edgeId(13), scan, host)],
      );
      harness = made.harness;
      scriptBlob(harness.server, png(1));
      scriptBlob(harness.server, png(2), png(9));
      const pulled = await harness.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      if (!pulled.ok) return;
      expect(
        readFileSync(join(harness.dir, "pic.png")),
        "one attachment whose bytes could not be had kept the other from being written",
      ).toEqual(png(1));
      expect(existsSync(join(harness.dir, "scan.png"))).toBe(false);
      expect(
        pulled.value.flagged
          .filter((file) => file.flag === "absent")
          .map((file) => [file.item, file.path]),
        "an attachment whose bytes could not be had was not reported absent",
      ).toEqual([[scan, "scan.png"]]);
    });

    it("is counted in the first sync's plan", async () => {
      const made = await edgeHarness(
        "folder-attached-first-sync",
        [
          { id: host, properties: { title: "Host", body: "no picture\n" } },
          fileRow(scan, "scan.png", png(2)),
        ],
        [attached(edgeId(14), scan, host)],
        {
          confirm: false,
          hydrate: false,
          // The plan reads the attachment by id, before any door is scripted.
          beforeAdd: (server) => {
            server.copyAnswer(
              "GET",
              `/items/${scan}`,
              answers.updated(wireItem(fileRow(scan, "scan.png", png(2))), []),
            );
            scriptBlob(server, png(2));
          },
        },
      );
      harness = made.harness;
      expect(
        harness.added.first_sync,
        "the first sync's plan left out an attachment it will write",
      ).toEqual({
        waiting: true,
        write: 2,
        send: 0,
        beside: 0,
        left: 0,
        unread: null,
      });
    });

    it("counts toward a large removal when it leaves with its document", async () => {
      const notes = [0, 1, 2, 3, 4, 5].map((n) => ({
        id: `01a00000-0000-7000-8000-00000000e3b${String(n)}`,
        properties: { title: `Note ${String(n)}`, body: "body\n" },
      }));
      const files = [0, 1].map((n) =>
        fileRow(
          `01a00000-0000-7000-8000-00000000e3c${String(n)}`,
          `scan ${String(n)}.png`,
          png(10 + n),
        ),
      );
      const departing = (label: string, settings?: FolderSettings) =>
        edgeHarness(
          label,
          [...notes, ...files],
          files.map((file, at) =>
            attached(edgeId(20 + at), file.id!, notes[at]!.id!),
          ),
          {
            ...(settings ? { settings } : {}),
            events: [
              copyReplay(
                "3",
                notes
                  .slice(0, 2)
                  .map((note, at) =>
                    copyItemEvent(
                      String(at + 2),
                      "item.trashed",
                      wireItem({ ...note, state: "trashed" }),
                    ),
                  ),
              ),
            ],
          },
        ).then((made) => made.harness);

      // The witness: at the default threshold, both notes and both files go.
      const plain = await departing("folder-attached-removal-plain");
      try {
        for (const n of [0, 1]) scriptBlob(plain.server, png(10 + n));
        expect((await plain.folder.pull()).ok).toBe(true);
        expect((await plain.folder.device().catchUp()).ok).toBe(true);
        const taken = await plain.folder.pull();
        expect(taken.ok && taken.value.removed).toBe(4);
      } finally {
        await plain.stop();
      }

      harness = await departing("folder-attached-removal", {
        query: { types: ["core.note"] },
        removal_threshold: { files: 3, fraction: 0.25 },
      });
      for (const n of [0, 1]) scriptBlob(harness.server, png(10 + n));
      expect((await harness.folder.pull()).ok).toBe(true);
      expect((await harness.folder.device().catchUp()).ok).toBe(true);
      const held = await harness.folder.pull();
      expect(
        held.ok && [held.value.removed, held.value.paused],
        "the attachments leaving with their notes were not counted toward the large removal",
      ).toEqual([0, 4]);
      expect(images(harness)).toEqual(["scan 0.png", "scan 1.png"]);
    });

    it.each(["while the body does not show it", "where the body embeds it"])(
      "is put back with its document when a paused removal is restored, %s",
      async (what) => {
        const body = what.startsWith("where")
          ? "![](scan.png)\n"
          : "no picture\n";
        const made = await edgeHarness(
          `folder-attached-restored-${body.length}`,
          [
            { id: host, properties: { title: "Host", body } },
            fileRow(scan, "scan.png", png(2)),
          ],
          [attached(edgeId(30), scan, host)],
          {
            settings: {
              query: { types: ["core.note"] },
              removal_threshold: { files: 1, fraction: 0.25 },
            },
          },
        );
        harness = made.harness;
        scriptBlob(harness.server, png(2));
        expect((await harness.folder.pull()).ok).toBe(true);
        expect(images(harness)).toEqual(["scan.png"]);
        rmSync(join(harness.dir, "Host.md"));
        rmSync(join(harness.dir, "scan.png"));
        const paused = await harness.folder.push();
        expect(paused.ok && paused.value.scan.paused).toBe(2);

        const restored = await harness.folder.restore();
        expect(restored.ok, JSON.stringify(restored)).toBe(true);
        if (!restored.ok) return;
        expect(existsSync(join(harness.dir, "Host.md"))).toBe(true);
        expect(
          images(harness),
          `the restore put back the note and not its file, ${what}`,
        ).toEqual(["scan.png"]);
        expect(restored.value.put_back).toBe(2);
        await new Promise((resolve) => setTimeout(resolve, 6_000));
        expect((await harness.folder.push()).ok).toBe(true);
        expect(
          harness.server.requests.filter(
            (request) =>
              request.method === "DELETE" &&
              /^\/items\/[^/]+$/.test(request.pathname),
          ),
          `a file put back by the restore, ${what}, was trashed`,
        ).toEqual([]);
      },
    );

    it("is not put back when a paused removal is restored with an unmatched document that stays deleted", async () => {
      const plan: WireItemOptions = {
        id: host,
        properties: { title: "Plan", body: "no picture\n" },
      };
      const made = await edgeHarness(
        "folder-attached-restored-unmatched",
        [plan, fileRow(scan, "scan.png", png(2))],
        [attached(edgeId(31), scan, host)],
        {
          settings: {
            query: { types: ["core.note"], filter: 'tags contains "a"' },
            removal_threshold: { files: 1, fraction: 0.25 },
          },
          tags: { [host]: ["a"] },
          events: [
            copyReplay("2", [
              copyItemEvent("2", "metadata.changed", wireItem(plan), {
                tags: ["b"],
              }),
            ]),
          ],
        },
      );
      harness = made.harness;
      scriptBlob(harness.server, png(2));
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(images(harness)).toEqual(["scan.png"]);
      expect((await harness.folder.device().catchUp()).ok).toBe(true);
      const unmatched = await harness.folder.pull();
      expect(unmatched.ok && unmatched.value.unmatched).toBe(1);
      rmSync(join(harness.dir, "Plan.md"));
      rmSync(join(harness.dir, "scan.png"));
      const paused = await harness.folder.push();
      expect(paused.ok && paused.value.scan.paused).toBe(2);

      const restored = await harness.folder.restore();
      expect(restored.ok, JSON.stringify(restored)).toBe(true);
      if (!restored.ok) return;
      expect(existsSync(join(harness.dir, "Plan.md"))).toBe(false);
      expect(
        images(harness),
        "the restore put back the attachment of a note whose deletion it kept",
      ).toEqual([]);
      expect(restored.value.put_back).toBe(0);
      const again = await harness.folder.push();
      expect(again.ok && again.value.scan.paused).toBe(2);
      // Past the rename grace, which the confirm waits out too.
      await new Promise((resolve) => setTimeout(resolve, 6_000));
      const confirmed = await harness.folder.confirm();
      expect(confirmed.ok && confirmed.value.deleted).toBe(2);
      expect((await harness.folder.push()).ok).toBe(true);
      const deleted = harness.server.requests
        .filter(
          (request) =>
            request.method === "DELETE" &&
            /^\/items\/[^/]+$/.test(request.pathname),
        )
        .map((request) => request.pathname)
        .sort();
      expect(deleted, "the attachment was not deleted with its note").toEqual(
        [`/items/${host}`, `/items/${scan}`].sort(),
      );
    });
  });
});

describe("what frontmatter says", () => {
  it("reads type, tags, tier and state as the item's own", async () => {
    const id = "01a00000-0000-7000-8000-0000000013a1";
    harness = await folderHarness("folder-own-fields", {
      settings: {
        query: { types: ["core.note", "core.bookmark"] },
        defaults: { tags: ["inbox"] },
      },
      items: {
        "core.note": [
          {
            item: { id, properties: { title: "Held", body: "held\n" } },
            tags: ["old", "kept"],
          },
        ],
      },
    });
    const rows = scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);

    const held = read(harness, "Held.md");
    expect(held).toMatch(/^type: core\.note$/m);
    expect(held).toMatch(/^tier: library$/m);
    expect(held).toContain("tags:\n  - kept\n  - old\n");
    expect(held, "an active item's file said its state").not.toMatch(
      /^state:/m,
    );

    put(
      harness,
      "Saved.md",
      '---\ntype: core.bookmark\ntier: library\ntags: [read-later, web]\nstate: archived\nchild-of: "[[Held]]"\nurl: https://example.com\n---\nA page.\n',
    );
    put(harness, "Plain.md", "---\nurl: https://example.org\n---\nA note.\n");
    writeFileSync(
      join(harness.dir, "Held.md"),
      held.replace("  - old\n", "  - new\n"),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);

    const creates = sentCreates(harness);
    const saved = creates.find(
      (sent) => (sent.properties as Record<string, unknown>).title === "Saved",
    );
    const plain = creates.find(
      (sent) => (sent.properties as Record<string, unknown>).title === "Plain",
    );
    expect(
      [saved?.type, saved?.tier],
      "the file's type or tier was not the item's, so the frontmatter says one thing and the item is another",
    ).toEqual(["core.bookmark", "library"]);
    expect(
      saved?.properties,
      "an own field travelled as a property, where every later pull writes it twice and a query never finds it",
    ).toEqual({
      url: "https://example.com",
      body: "A page.\n",
      title: "Saved",
    });
    expect(plain?.type, "a file naming no type took none of the defaults").toBe(
      "core.note",
    );
    const [savedId, plainId] = [String(saved?.id), String(plain?.id)];
    expect(
      sentTags(harness).sort(),
      "the tags a file names were not the item's, or a file naming its own tags took the defaults' as well, or a bound file's tag change went nowhere",
    ).toEqual(
      [
        `add ${savedId} read-later`,
        `add ${savedId} web`,
        `add ${plainId} inbox`,
        `add ${id} new`,
        `remove ${id} old`,
      ].sort(),
    );
    expect(
      sentTransitions(harness),
      "a file naming its state archived made an active item",
    ).toEqual([`${savedId} archived`]);
    expect(
      sentUpdates(harness).filter((sent) => sent.id === id),
      "a change of tags alone went as an edit of the item's properties",
    ).toEqual([]);
    expect(rows.get(id)?.properties).toEqual({ title: "Held", body: "held\n" });
  });

  it.each(["", " null", " ~ # empty"])(
    "refuses an empty null property name before deciding a save is unchanged",
    async (empty) => {
      harness = await folderHarness("folder-empty-null-name");
      const rows = scriptFolderWrites(harness);
      put(
        harness,
        "Item.md",
        "---\ntitle: Item\nlanguage: null # empty\n---\nbody\n",
      );
      expect((await harness.folder.push()).ok).toBe(true);
      const before = read(harness, "Item.md");
      expect(before).toContain("language: null # empty\n");
      const invalid = before.replace("title: Item", `title: Item\n"":${empty}`);
      for (const text of [invalid, invalid.replace("body\n", "changed\n")]) {
        writeFileSync(join(harness.dir, "Item.md"), text);
        const scanned = await harness.folder.scan();
        expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
        if (!scanned.ok) continue;
        expect(scanned.value.updated).toBe(0);
        expect(scanned.value.flagged).toHaveLength(1);
        expect(scanned.value.flagged[0]?.reason).toContain(
          "A property name must not be empty",
        );
        expect(read(harness, "Item.md")).toBe(text);
        expect(sentUpdates(harness)).toEqual([]);
      }
      const id = [...rows.keys()][0]!;
      expect(rows.get(id)?.properties.body).toBe("body\n");
      writeFileSync(
        join(harness.dir, "Item.md"),
        before.replace("body\n", "corrected\n"),
      );
      expect((await harness.folder.push()).ok).toBe(true);
      expect(rows.get(id)?.properties.body).toBe("corrected\n");
      expect(read(harness, "Item.md")).toContain("language: null # empty\n");
    },
  );

  it.each(["   # waiting", " null # unset", " ~  # empty"])(
    "keeps empty property lines through pushes, pulls and later clears",
    async (empty) => {
      harness = await folderHarness("folder-empty-properties");
      const rows = scriptFolderWrites(harness);
      const blanks = `language:${empty}\r\nnotes: null # unset\r\ntilde: ~  # empty\r\n`;
      put(
        harness,
        "Empty.md",
        `---\r\ntitle: Empty\r\n${blanks}status: draft\r\n---\r\nb\r\n`,
      );
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      const [create] = sentCreates(harness);
      const id = [...rows.keys()][0]!;
      expect(create?.properties).toMatchObject({ status: "draft" });
      expect(rows.get(id)?.properties).not.toHaveProperty("language");
      expect(read(harness, "Empty.md")).toContain(blanks);
      expect(rows.get(id)?.properties.tilde).toBeNull();
      writeFileSync(
        join(harness.dir, "Empty.md"),
        read(harness, "Empty.md").replace("title: Empty", "title: 'Empty'"),
      );
      const styled = await harness.folder.scan();
      expect(styled.ok, JSON.stringify(styled)).toBe(true);
      if (styled.ok) expect(styled.value.updated).toBe(0);
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(read(harness, "Empty.md")).toContain(blanks);

      const first = read(harness, "Empty.md");
      writeFileSync(
        join(harness.dir, "Empty.md"),
        first.replace(`language:${empty}`, "language: en # waiting"),
      );
      expect((await harness.folder.push()).ok).toBe(true);
      expect(rows.get(id)?.properties.language).toBe("en");
      const filled = read(harness, "Empty.md");
      expect(filled).toContain("language: en # waiting");
      writeFileSync(
        join(harness.dir, "Empty.md"),
        filled
          .replace("language: en # waiting", `language:${empty}`)
          .replace("status: draft", "status: null # cleared"),
      );
      expect((await harness.folder.push()).ok).toBe(true);
      expect(rows.get(id)?.properties).not.toHaveProperty("language");
      expect(rows.get(id)?.properties).not.toHaveProperty("status");
      expect(read(harness, "Empty.md")).toContain(blanks);
      expect(read(harness, "Empty.md")).toContain("status: null # cleared\r\n");

      const cleared = read(harness, "Empty.md");
      writeFileSync(
        join(harness.dir, "Empty.md"),
        cleared
          .replace("notes: null # unset\r\n", "")
          .replace("b\r\n", "changed\r\n"),
      );
      expect((await harness.folder.push()).ok).toBe(true);
      expect(read(harness, "Empty.md")).not.toContain("notes:");
      expect(read(harness, "Empty.md")).toContain(`language:${empty}\r\n`);
      writeFileSync(
        join(harness.dir, "Empty.md"),
        read(harness, "Empty.md").replace("# empty", "# still empty"),
      );
      const presentation = await harness.folder.scan();
      expect(presentation.ok, JSON.stringify(presentation)).toBe(true);
      if (presentation.ok) expect(presentation.value.updated).toBe(0);
    },
  );

  it("clears a property whose line was taken out of a versioned file", async () => {
    const id = "01a00000-0000-7000-8000-0000000013b1";
    harness = await folderHarness("folder-clears-a-line", {
      items: {
        "core.note": [
          {
            item: {
              id,
              properties: {
                title: "Status",
                body: "the text\n",
                status: "draft",
                language: "en",
              },
            },
          },
        ],
      },
    });
    const rows = scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const written = read(harness, "Status.md");
    // The witness: a versioned file carrying the line to take out.
    expect(written).toMatch(/^status: draft$/m);
    expect(written).toMatch(/^marfa_version: 1$/m);

    writeFileSync(
      join(harness.dir, "Status.md"),
      written.replace("status: draft\n", ""),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const [edit] = sentUpdates(harness).filter((sent) => sent.id === id);
    expect(
      edit?.body.properties_mode,
      "a versioned file's edit was merged, so a line taken out of it clears nothing",
    ).toBe("replace");
    expect(
      rows.get(id)?.properties,
      "the property whose line was taken out is still on the item, and the next pull writes it back",
    ).toEqual({ title: "Status", body: "the text\n", language: "en" });
    expect(read(harness, "Status.md")).not.toMatch(/^status:/m);
  });

  it("merges an edit from a file with no version line", async () => {
    const id = "01a00000-0000-7000-8000-0000000013c1";
    harness = await folderHarness("folder-merges-a-lineless-file", {
      items: {
        "core.note": [
          {
            item: {
              id,
              properties: {
                title: "Loose",
                body: "as it was\n",
                status: "draft",
              },
            },
          },
        ],
      },
    });
    const rows = scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    writeFileSync(
      join(harness.dir, "Loose.md"),
      read(harness, "Loose.md")
        .replace(/^marfa_version: \d+\n/m, "")
        .replace("status: draft\n", "")
        .replace("as it was", "edited"),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const [edit] = sentUpdates(harness).filter((sent) => sent.id === id);
    expect(edit, "the edit was not sent").toBeDefined();
    expect(
      edit?.body.properties_mode,
      "a file with no version line was sent as the item's whole properties, clearing every line its editor happened not to keep",
    ).toBeUndefined();
    expect(rows.get(id)?.properties).toEqual({
      title: "Loose",
      body: "edited\n",
      status: "draft",
    });
  });

  it("takes body and title from the type's display hints", async () => {
    const event = "01a00000-0000-7000-8000-0000000013d1";
    const passage = "01a00000-0000-7000-8000-0000000013d2";
    harness = await folderHarness("folder-display-hints", {
      settings: { query: { types: ["core.event", "user.passage"] } },
      catalog: typeCatalog([PASSAGE_TYPE]),
      items: {
        "core.event": [
          {
            item: {
              id: event,
              type: "core.event",
              properties: {
                title: "Launch",
                description: "Doors at six.\n",
                starts_at: "2026-10-01T18:00:00.000Z",
              },
            },
          },
        ],
        "user.passage": [
          {
            item: {
              id: passage,
              type: "user.passage",
              properties: {
                text: "A line worth keeping",
                note: "Why it matters.\n",
              },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const launch = read(harness, "Launch.md");
    expect(launch, "an event's description was not its file's body").toMatch(
      /\n---\nDoors at six\.\n$/,
    );
    expect(launch).not.toMatch(/^description:/m);
    expect(
      read(harness, "A line worth keeping.md"),
      "a passage's file was not named by its text or its body was not its note",
    ).toMatch(/\n---\nWhy it matters\.\n$/);

    put(
      harness,
      "Party.md",
      "---\nstarts_at: 2026-10-02T18:00:00.000Z\n---\nBring food.\n",
    );
    put(
      harness,
      "Quote.md",
      "---\ntype: user.passage\n---\nWorth a second read.\n",
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const creates = sentCreates(harness);
    expect(
      creates.map((sent) => [sent.type, sent.properties]),
      "a file's body or name went to a fixed property rather than the one its type names",
    ).toEqual([
      [
        "core.event",
        {
          starts_at: "2026-10-02T18:00:00.000Z",
          description: "Bring food.\n",
          title: "Party",
        },
      ],
      ["user.passage", { note: "Worth a second read.\n", text: "Quote" }],
    ]);
  });

  it("takes each display hint from the nearest type that sets it, as the server resolves them", async () => {
    // A subtype naming only a body keeps its parent's title field: the server's read of the type takes each hint from the nearest type that sets it, and so does the folder.
    harness = await folderHarness("folder-partial-hints", {
      settings: { query: { types: ["user.quote", "user.passage"] } },
      catalog: {
        kind: "json",
        status: 200,
        body: {
          data: [
            ...SCRIPTED_TYPES,
            PASSAGE_TYPE,
            {
              id: "user.quote",
              parent: "user.passage",
              label: "quote",
              version: 0,
              fields: { comment: { type: "string" } },
              display_hints: { body_field: "comment" },
            },
          ],
          next_cursor: null,
        },
      },
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    put(harness, "Saying.md", "---\ntype: user.quote\n---\nWorth it.\n");
    // The witness: the parent's own hints still name its title.
    put(harness, "Line.md", "---\ntype: user.passage\n---\nKept.\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentCreates(harness).map((sent) => [sent.type, sent.properties]),
      "a subtype naming only its body did not take its title field from its parent's hints, as the server's read of the type does",
    ).toEqual([
      ["user.passage", { note: "Kept.\n", text: "Line" }],
      ["user.quote", { comment: "Worth it.\n", text: "Saying" }],
    ]);
  });

  it("reports a type that declares a property no file can carry, and keeps it", async () => {
    const id = "01a00000-0000-7000-8000-0000000013e1";
    harness = await folderHarness("folder-uncarried-property", {
      settings: { query: { types: ["user.ticket"] } },
      catalog: {
        kind: "json",
        status: 200,
        body: {
          data: [
            ...SCRIPTED_TYPES,
            wireType("user.ticket", {
              bodyField: "body",
              fields: {
                title: { type: "string" },
                body: { type: "string" },
                state: { type: "string" },
                "parent-of": { type: "string" },
              },
            }),
          ],
          next_cursor: null,
        },
      },
      items: {
        "user.ticket": [
          {
            item: {
              id,
              type: "user.ticket",
              properties: { title: "Ticket", body: "to do\n", state: "open" },
            },
          },
        ],
      },
    });
    const rows = scriptFolderWrites(harness);
    const pulled = await harness.folder.pull();
    expect(pulled.ok).toBe(true);
    if (!pulled.ok) return;
    expect(
      pulled.value.uncarried,
      "a property a file reads as the item's own field or an edge went unreported, so it silently never appears in a file",
    ).toEqual([
      { type: "user.ticket", property: "parent-of" },
      { type: "user.ticket", property: "state" },
    ]);
    const written = read(harness, "Ticket.md");
    expect(
      written,
      "the property was written as a line the next read takes as the item's state",
    ).not.toMatch(/^state:/m);

    writeFileSync(
      join(harness.dir, "Ticket.md"),
      written.replace("to do", "done"),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(rows.get(id)?.properties).toEqual({
      title: "Ticket",
      body: "done\n",
      state: "open",
    });
  });

  it("retypes an item whose frontmatter changes its type", async () => {
    const id = "01a00000-0000-7000-8000-0000000013f1";
    harness = await folderHarness("folder-retype", {
      settings: { query: { types: ["core.note", "core.bookmark"] } },
      items: {
        "core.note": [
          { item: { id, properties: { title: "Link", body: "a page\n" } } },
        ],
      },
    });
    const rows = scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    writeFileSync(
      join(harness.dir, "Link.md"),
      read(harness, "Link.md").replace(
        "type: core.note",
        "type: core.bookmark",
      ),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const [edit] = sentUpdates(harness).filter((sent) => sent.id === id);
    expect(
      [edit?.body.type, edit?.body.retype],
      "the type line did not move the item, so the frontmatter names one type and the item is another",
    ).toEqual(["core.bookmark", true]);
    expect(
      (edit?.body.properties as Record<string, unknown> | undefined)?.type,
      "the type travelled as a property",
    ).toBeUndefined();
    expect(rows.get(id)?.type).toBe("core.bookmark");
    expect(read(harness, "Link.md")).toMatch(/^type: core\.bookmark$/m);
  });

  it("flags a refused retype and keeps the file", async () => {
    const id = "01a00000-0000-7000-8000-000000001401";
    const tagged = "01a00000-0000-7000-8000-000000001402";
    const shelving = "01a00000-0000-7000-8000-000000001403";
    harness = await folderHarness("folder-retype-refused", {
      settings: { query: { types: ["core.note", "core.bookmark"] } },
      items: {
        "core.note": [
          { item: { id, properties: { title: "Link", body: "a page\n" } } },
          {
            item: { id: tagged, properties: { title: "Tagged", body: "t\n" } },
          },
          {
            item: {
              id: shelving,
              properties: { title: "Shelving", body: "s\n" },
            },
          },
        ],
      },
    });
    let door: FolderDoor | undefined;
    const rows = scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
      tagging: (request) =>
        request.pathname.includes(tagged)
          ? refusal(403, "type_not_permitted", "No tags here")
          : undefined,
    });
    const update = door!.update.bind(door!);
    door!.update = ((...args: Parameters<FolderDoor["update"]>) =>
      args[1].retype === true
        ? refusal(
            403,
            "type_not_permitted",
            "This credential may not write core.bookmark",
          )
        : update(...args)) as FolderDoor["update"];
    door!.transition = () =>
      refusal(400, "invalid_transition", "Not from here");
    expect((await harness.folder.pull()).ok).toBe(true);
    const retyped = read(harness, "Link.md")
      .replace("type: core.note", "type: core.bookmark")
      .replace("a page", "a page, bookmarked");
    writeFileSync(join(harness.dir, "Link.md"), retyped);
    const tagging = read(harness, "Tagged.md").replace(
      "tier: library\n",
      "tier: library\ntags:\n  - secret\n",
    );
    writeFileSync(join(harness.dir, "Tagged.md"), tagging);
    const shelved = read(harness, "Shelving.md").replace(
      "tier: library\n",
      "tier: library\nstate: archived\n",
    );
    writeFileSync(join(harness.dir, "Shelving.md"), shelved);

    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentUpdates(harness).filter((sent) => sent.id === id).length,
      "the retype never reached the server, so nothing here was refused",
    ).toBe(1);
    expect(rows.get(id)?.type).toBe("core.note");
    expect(
      read(harness, "Link.md"),
      "the pull wrote the item over the person's retype, so what they wrote is gone and nothing says why",
    ).toBe(retyped);
    expect(
      pushed.value.pull?.flagged,
      "the file was kept without saying why",
    ).toEqual([
      expect.objectContaining({
        path: "Link.md",
        flag: "refused",
        reason:
          "type_not_permitted: This credential may not write core.bookmark",
      }),
      expect.objectContaining({ path: "Shelving.md", flag: "refused" }),
      expect.objectContaining({ path: "Tagged.md", flag: "refused" }),
    ]);
    expect(read(harness, "Tagged.md")).toBe(tagging);
    expect(read(harness, "Shelving.md")).toBe(shelved);

    const again = await harness.folder.push();
    expect(again.ok).toBe(true);
    expect(sentUpdates(harness).filter((sent) => sent.id === id).length).toBe(
      1,
    );
    expect(read(harness, "Link.md")).toBe(retyped);
  });

  const ruled = "First.\n\n---\n\nSecond.\n";

  /** A file's bytes as `folder_files` records them: FNV-1a, 64 bits. */
  function recordedHash(text: string): string {
    let sum = 0xcbf29ce484222325n;
    for (const byte of Buffer.from(text))
      sum = BigInt.asUintN(64, (sum ^ BigInt(byte)) * 0x100000001b3n);
    return sum.toString(16).padStart(16, "0");
  }

  async function pulledNote(label: string) {
    const id = "01a00000-0000-7000-8000-000000001412";
    const pulled = await folderHarness(label, {
      items: {
        "core.note": [
          { item: { id, properties: { title: "Held", body: "as it was\n" } } },
        ],
      },
    });
    harness = pulled;
    const rows = scriptFolderWrites(pulled);
    expect((await pulled.folder.pull()).ok).toBe(true);
    const saveClosing = (closing: string) => {
      const front = read(pulled, "Held.md").split("\n---\n")[0]!;
      put(pulled, "Held.md", `${front}\n${closing}\n${ruled}`);
      return read(pulled, "Held.md");
    };
    return { pulled, rows, id, saveClosing };
  }

  it("reads the whole body below a closing fence with trailing white space, in a new file and in an edit of a pulled note", async () => {
    const { pulled, rows, id, saveClosing } =
      await pulledNote("folder-fence-space");
    saveClosing("---\t ");
    const crlf = (text: string) => text.replaceAll("\n", "\r\n");
    const files: Array<[string, string, string]> = [
      ["Exact", `---\ntitle: Exact\n---\n${ruled}`, ruled],
      ["Space", `---\ntitle: Space\n--- \n${ruled}`, ruled],
      ["Lines", crlf(`---\ntitle: Lines\n--- \n${ruled}`), crlf(ruled)],
      ["Mark", `\u{feff}---\ntitle: Mark\n--- \n${ruled}`, ruled],
    ];
    for (const [name, text] of files) put(pulled, `${name}.md`, text);

    const pushed = await pulled.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(rows.get(id)?.properties.body).toBe(ruled);
    const sent = [...rows.values()].map((row) => [
      row.properties.title,
      row.properties.body,
    ]);
    for (const [name, , body] of files)
      expect(sent).toContainEqual([name, body]);

    expect((await pulled.folder.pull()).ok).toBe(true);
    expect(read(pulled, "Held.md")).toContain(`\n---\t \n${ruled}`);
    const written = read(pulled, "Space.md");
    expect(written).toContain("marfa_id: ");
    expect(written).toContain(`\n--- \n${ruled}`);
  });

  it("holds a file whose frontmatter holds more than one YAML document, new or edited", async () => {
    const { pulled, rows, id, saveClosing } = await pulledNote(
      "folder-two-yaml-documents",
    );
    const edited = saveClosing("...");
    put(pulled, "New.md", `---\ntitle: New\n...\n${ruled}`);
    // The witness: an end marker with nothing after it leaves one document.
    put(pulled, "One.md", `---\ntitle: One\n...\n---\n${ruled}`);

    const pushed = await pulled.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect([sentUpdates(pulled).length, sentTitles(pulled)]).toEqual([
      0,
      ["One"],
    ]);
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
    ).toEqual([
      ["Held.md", "unreadable"],
      ["New.md", "unreadable"],
    ]);
    expect(read(pulled, "Held.md")).toBe(edited);
    expect(rows.get(id)?.properties.body).toBe("as it was\n");
  });

  it("sends the text an earlier build read past before a pull writes over the file, and keeps the file once its item is in the bin", async () => {
    const id = "01a00000-0000-7000-8000-000000001413";
    const short = { title: "Held", body: "\nSecond.\n" };
    const caughtUp = async (label: string, slipped: boolean, away: boolean) => {
      const changed = away
        ? { id, version: 2, properties: short, state: "trashed" }
        : { id, version: 2, properties: { ...short, place: "phone" } };
      const aged = await folderHarness(label, {
        items: { "core.note": [{ item: { id, properties: short } }] },
        events: [
          copyReplay("2", [
            copyItemEvent(
              "2",
              away ? "item.trashed" : "item.updated",
              wireItem(changed),
            ),
          ]),
        ],
      });
      harness = aged;
      const rows = scriptFolderWrites(aged, {
        door: (door) => {
          door.keepHistory(id, [door.rows.get(id)!]);
          door.rows.set(id, { ...changed, source_id: null });
        },
      });
      expect((await aged.folder.pull()).ok).toBe(true);
      if (slipped) {
        const front = read(aged, "Held.md").split("\n---\n")[0]!;
        const text = `${front}\n--- \n${ruled}`;
        put(aged, "Held.md", text);
        const db = new DatabaseSync(join(aged.dir, ".marfa", "core.sqlite"));
        try {
          db.prepare(
            "UPDATE folder_files SET content_hash = :hash, written_hash = :hash WHERE path = 'Held.md'",
          ).run({ hash: recordedHash(text) });
        } finally {
          db.close();
        }
      }
      expect((await aged.folder.device().catchUp()).ok).toBe(true);
      const pulled = await aged.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      return { aged, rows, report: pulled.ok ? pulled.value : undefined };
    };

    // The witnesses: the same file with nothing its item lacks is written over, and removed.
    const plain = await caughtUp("folder-short-plain", false, false);
    expect(plain.report?.rewritten).toBe(1);
    await plain.aged.stop();
    const gone = await caughtUp("folder-short-gone", false, true);
    expect(gone.report?.removed).toBe(1);
    await gone.aged.stop();

    const { aged, rows, report } = await caughtUp("folder-short", true, false);
    expect([report?.rewritten, report?.unwritten]).toEqual([0, 1]);
    expect(read(aged, "Held.md")).toContain(`\n--- \n${ruled}`);
    const pushed = await aged.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(rows.get(id)?.properties).toMatchObject({
      body: ruled,
      place: "phone",
    });
    expect((await aged.folder.pull()).ok).toBe(true);
    const written = read(aged, "Held.md");
    expect(written).toContain("place: phone");
    expect(written).toContain(`\n--- \n${ruled}`);
    await aged.stop();

    const binned = await caughtUp("folder-short-binned", true, true);
    expect([binned.report?.removed, binned.report?.kept]).toEqual([0, 1]);
    const settled = await binned.aged.folder.push();
    expect(settled.ok, JSON.stringify(settled)).toBe(true);
    expect(read(binned.aged, "Held.md")).toContain(`\n--- \n${ruled}`);
    expect([sentUpdates(binned.aged).length, sentTitles(binned.aged)]).toEqual([
      0,
      [],
    ]);
  });

  it("holds a file whose frontmatter does not parse", async () => {
    const id = "01a00000-0000-7000-8000-000000001411";
    harness = await folderHarness("folder-unreadable-frontmatter", {
      items: {
        "core.note": [
          { item: { id, properties: { title: "Held", body: "as it was\n" } } },
        ],
      },
    });
    const rows = scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const written = read(harness, "Held.md");
    const broken = written
      .replace("title: Held", "title: [Held")
      .replace("as it was", "edited");
    writeFileSync(join(harness.dir, "Held.md"), broken);
    put(harness, "New.md", "---\ntitle: New\n  bad: indent\n---\nbody\n");
    put(harness, "Tier.md", "---\ntitle: Tier\ntier: attic\n---\nbody\n");
    put(
      harness,
      "Merged.md",
      "---\nbase: &b {x: 1}\nmerged:\n  <<: *b\n---\nbody\n",
    );
    put(harness, "Keyed.md", "---\n1: one\n---\nbody\n");
    // Empty text is neither a tag nor a state, so these are held; only YAML's
    // null means none.
    put(
      harness,
      "EmptyTags.md",
      '---\ntitle: EmptyTags\ntags: ""\n---\nbody\n',
    );
    put(
      harness,
      "EmptyState.md",
      '---\ntitle: EmptyState\nstate: ""\n---\nbody\n',
    );
    // The witness: a new file that parses, in the same push, is sent.
    put(harness, "Readable.md", "---\ntitle: Readable\n---\nbody\n");

    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      [sentUpdates(harness).length, sentTitles(harness)],
      "frontmatter that does not parse was sent, its lines as body text or its fields lost",
    ).toEqual([0, ["Readable"]]);
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
    ).toEqual([
      ["EmptyState.md", "unreadable"],
      ["EmptyTags.md", "unreadable"],
      ["Held.md", "unreadable"],
      ["Keyed.md", "unreadable"],
      ["Merged.md", "unreadable"],
      ["New.md", "unreadable"],
      ["Tier.md", "unreadable"],
    ]);
    expect(
      pushed.value.scan.flagged.find((file) => file.path === "Tier.md")?.reason,
    ).toContain("attic");
    const pulled = await harness.folder.pull();
    expect(pulled.ok && pulled.value.flagged).toEqual([
      expect.objectContaining({
        path: "Held.md",
        flag: "unreadable",
        reason: expect.any(String) as unknown,
      }),
    ]);
    expect(
      read(harness, "Held.md"),
      "the pull wrote the item over the person's unreadable file",
    ).toBe(broken);
    expect(rows.get(id)?.properties.body).toBe("as it was\n");

    // Moved while unreadable, it is still that item's file; the witness is
    // a readable file taken out in the same pass, which is missing.
    renameSync(join(harness.dir, "Held.md"), join(harness.dir, "Moved.md"));
    rmSync(join(harness.dir, "Readable.md"));
    const moved = await harness.folder.push();
    expect(moved.ok).toBe(true);
    if (!moved.ok) return;
    expect(moved.value.scan.missing).toBe(1);
    expect(sentUpdates(harness)).toEqual([]);

    writeFileSync(
      join(harness.dir, "Moved.md"),
      broken.replace("title: [Held", "title: Held"),
    );
    const mended = await harness.folder.push();
    expect(mended.ok, JSON.stringify(mended)).toBe(true);
    // The witness to every absent update above: once it parses, it is sent.
    expect(sentUpdates(harness).map((sent) => sent.id)).toEqual([id]);
    expect(rows.get(id)?.properties.body).toBe("edited\n");
    expect(
      mended.ok && mended.value.pull?.flagged,
      "a mended file stayed flagged",
    ).toEqual([]);
    expect(
      read(harness, "Moved.md"),
      "the pull did not write the mended file again",
    ).toMatch(/^marfa_version: 2$/m);
  });

  it("sends no own-field change from an old buffer, and flags the lines it would have changed", async () => {
    const id = "01a00000-0000-7000-8000-000000001431";
    const moved = {
      id,
      version: 2,
      type: "core.bookmark",
      properties: { title: "Link", body: "as read\n" },
    };
    harness = await folderHarness("folder-own-fields-stale", {
      settings: { query: { types: ["core.note", "core.bookmark"] } },
      items: {
        "core.note": [
          {
            item: { id, properties: { title: "Link", body: "as read\n" } },
            tags: ["a"],
          },
        ],
      },
      events: [
        copyLiveReplay("2", [
          copyItemEvent("2", "item.updated", wireItem(moved), {
            tags: ["a", "b"],
          }),
        ]),
      ],
    });
    let door: FolderDoor | undefined;
    const rows = scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const held = read(harness, "Link.md");
    door!.update(id, {
      properties: {},
      type: "core.bookmark",
      retype: true,
      version: 1,
    });
    expect((await harness.folder.push()).ok).toBe(true);
    // The witness: the pull wrote the other machine's type and tag out.
    expect(read(harness, "Link.md")).toMatch(/^type: core\.bookmark$/m);
    expect(read(harness, "Link.md")).toContain("  - b\n");

    put(harness, "Link.md", held.replace("as read", "my edit"));
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
      "the old buffer's own-field lines went unsent without a word",
    ).toEqual([["Link.md", "behind"]]);
    expect(pushed.value.scan.flagged[0]?.reason).toMatch(
      /^Marfa didn't change the type to “core\.note” or remove the tag “b”, because /,
    );
    const [edit] = sentUpdates(harness).filter((sent) => sent.id === id);
    expect(
      edit?.body.version,
      "the edit went on a version it was not made against",
    ).toBe(1);
    expect(
      edit?.body.retype,
      "the old buffer's type line moved the item back over the other machine's retype",
    ).toBeUndefined();
    expect(
      sentTags(harness),
      "the old buffer took away a tag another machine added, which it never saw",
    ).toEqual([]);
    expect(rows.get(id)).toMatchObject({
      type: "core.bookmark",
      properties: { title: "Link", body: "my edit\n" },
    });
  });

  it("keeps an archived item's file with its state in the frontmatter", async () => {
    const archived = "01a00000-0000-7000-8000-000000001421";
    const active = "01a00000-0000-7000-8000-000000001422";
    harness = await folderHarness("folder-archived-state", {
      items: {
        "core.note": [
          {
            item: {
              id: archived,
              state: "archived",
              properties: { title: "Shelved", body: "old\n" },
            },
            tags: ["kept"],
          },
          {
            item: {
              id: active,
              properties: { title: "Current", body: "new\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const shelved = read(harness, "Shelved.md");
    expect(
      shelved,
      "an archived item's file does not say so, so an edit of it cannot tell an archived item from an active one",
    ).toMatch(/^state: archived$/m);
    expect(
      [...shelved.matchAll(/^([a-z_]+):/gm)].map((found) => found[1]),
      "the item's own fields were not written first, in their order",
    ).toEqual([
      "type",
      "tier",
      "tags",
      "state",
      "title",
      "marfa_id",
      "marfa_version",
    ]);
    expect(read(harness, "Current.md")).not.toMatch(/^state:/m);

    writeFileSync(
      join(harness.dir, "Shelved.md"),
      shelved.replace("state: archived\n", ""),
    );
    writeFileSync(
      join(harness.dir, "Current.md"),
      read(harness, "Current.md").replace(
        "tier: library\n",
        "tier: library\nstate: archived\n",
      ),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(sentTransitions(harness).sort()).toEqual(
      [`${archived} active`, `${active} archived`].sort(),
    );
    expect(
      existsSync(join(harness.dir, "Current.md")),
      "the file of an item archived from it went",
    ).toBe(true);
    expect(read(harness, "Current.md")).toMatch(/^state: archived$/m);
  });

  it("keeps every save of three scanned before one drain", async () => {
    const id = "01a00000-0000-7000-8000-000000001441";
    harness = await folderHarness("folder-three-saves", {
      items: {
        "core.note": [
          { item: { id, properties: { title: "Three", body: "one\n" } } },
        ],
      },
    });
    const rows = scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const written = read(harness, "Three.md");
    for (const text of [
      written.replace("one\n", "two\n"),
      written
        .replace("one\n", "two\n")
        .replace("title: Three\n", "title: Three\nlang: fr\n"),
      written
        .replace("one\n", "three\n")
        .replace("title: Three\n", "title: Three\nlang: fr\n"),
    ]) {
      put(harness, "Three.md", text);
      expect((await harness.folder.scan()).ok).toBe(true);
    }
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentUpdates(harness).filter((sent) => sent.id === id).length,
      "the three saves did not go as three edits, so nothing here moved one onto another",
    ).toBe(3);
    expect(
      rows.get(id)?.properties,
      "a later save moved onto an earlier one's answer undid a line the person wrote",
    ).toEqual({ title: "Three", body: "three\n", lang: "fr" });
    expect(read(harness, "Three.md")).toMatch(/^lang: fr$/m);
  });

  it("leaves a tag and an archive made elsewhere alone when an old buffer is saved", async () => {
    const id = "01a00000-0000-7000-8000-000000001451";
    const edges = new EdgeDoor();
    harness = await folderHarness("folder-old-buffer-tags", {
      items: {
        "core.note": [
          {
            item: { id, properties: { title: "Kept", body: "as read\n" } },
            tags: ["a"],
          },
        ],
      },
      events: [edges.stream()],
    });
    let door: FolderDoor | undefined;
    scriptFolderWrites(harness, {
      edges,
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const held = read(harness, "Kept.md");
    const row = door!.rows.get(id)!;
    door!.rows.set(id, { ...row, tags: ["a", "b"] });
    edges.logItem(
      "metadata.changed",
      answers.updated(door!.wire(id), ["a", "b"]),
    );
    edges.logItem("item.state_changed", door!.transition(id, "archived"));
    expect((await harness.folder.push()).ok).toBe(true);
    // The witness: the pull wrote the tag and the state out at one version.
    const rewritten = read(harness, "Kept.md");
    expect(rewritten).toContain("  - b\n");
    expect(rewritten).toMatch(/^state: archived$/m);
    expect(rewritten).toMatch(/^marfa_version: 1$/m);

    put(harness, "Kept.md", held.replace("as read", "my edit"));
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentUpdates(harness).filter((sent) => sent.id === id).length,
      "the old buffer's edit never went, so nothing here was read against it",
    ).toBe(1);
    expect(
      sentTags(harness),
      "the old buffer took away a tag another machine added, which it never saw",
    ).toEqual([]);
    expect(
      sentTransitions(harness),
      "the old buffer brought back an item another machine archived",
    ).toEqual([]);
    expect(door!.rows.get(id)?.properties.body).toBe("my edit\n");
    expect(
      pushed.ok && pushed.value.scan.flagged.map((file) => file.reason),
      "the old buffer's own-field lines went unsent without a word",
    ).toEqual([
      expect.stringMatching(
        /^Marfa didn't remove the tag “b” or change the state to active, because /,
      ),
    ]);
  });

  it("keeps both body fields' text when a retype moves the body to another", async () => {
    const bookmark = "01a00000-0000-7000-8000-000000001471";
    const event = "01a00000-0000-7000-8000-000000001472";
    const plain = "01a00000-0000-7000-8000-000000001473";
    harness = await folderHarness("folder-retype-body-fields", {
      settings: {
        query: { types: ["core.note", "core.bookmark", "core.event"] },
      },
      items: {
        "core.bookmark": [
          {
            item: {
              id: bookmark,
              type: "core.bookmark",
              properties: {
                title: "Mark",
                description: "what the page says",
                body: "my notes\n",
              },
            },
          },
        ],
        "core.event": [
          {
            item: {
              id: event,
              type: "core.event",
              properties: {
                title: "Meet",
                description: "the details\n",
                body: "an old note",
              },
            },
          },
        ],
        "core.note": [
          {
            item: { id: plain, properties: { title: "Plain", body: "text\n" } },
          },
        ],
      },
    });
    const rows = scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    for (const [name, from, to] of [
      ["Mark.md", "core.bookmark", "core.event"],
      ["Meet.md", "core.event", "core.note"],
      ["Plain.md", "core.note", "core.event"],
    ]) {
      writeFileSync(
        join(harness.dir, name),
        read(harness, name).replace(`type: ${from}`, `type: ${to}`),
      );
    }
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      [rows.get(bookmark)?.type, rows.get(event)?.type],
      "the retypes did not land, so nothing here moved a body",
    ).toEqual(["core.event", "core.note"]);
    expect(
      rows.get(bookmark)?.properties,
      "the file's body went over the line the new type keeps its body in, or left the old body field",
    ).toEqual({
      title: "Mark",
      description: "what the page says",
      body: "my notes\n",
    });
    expect(
      rows.get(event)?.properties,
      "the file's body went over the line the new type keeps its body in, or left the old body field",
    ).toEqual({
      title: "Meet",
      description: "the details\n",
      body: "an old note",
    });
    expect(
      rows.get(plain)?.properties,
      "with no line of its own, the new body field did not take the body",
    ).toEqual({ title: "Plain", body: "text\n", description: "text\n" });
  });

  it("reads a file the folder never wrote own lines into as leaving them as they are", async () => {
    const id = "01a00000-0000-7000-8000-000000001481";
    const named = "01a00000-0000-7000-8000-000000001482";
    harness = await folderHarness("folder-own-lines-unwritten", {
      settings: { query: { types: ["core.note", "core.bookmark"] } },
      items: {
        "core.note": [
          {
            item: {
              id,
              state: "archived",
              properties: { title: "Older", body: "as it was\n" },
            },
            tags: ["a"],
          },
          { item: { id: named, properties: { title: "Named", body: "n\n" } } },
        ],
      },
    });
    scriptFolderWrites(harness);
    put(
      harness,
      "Older.md",
      `---\ntitle: Older\nmarfa_id: ${id}\nmarfa_version: 1\n---\nedited\n`,
    );
    put(
      harness,
      "Named.md",
      `---\ntype: core.bookmark\ntags: [fresh]\ntitle: Named\nmarfa_id: ${named}\nmarfa_version: 1\n---\nn\n`,
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness: both files were read and judged, each kept as a copy of the item it names.
    expect(
      sentCreates(harness)
        .map((sent) => sent.conflicted_copy_of)
        .sort(),
      "the files were not read, so nothing here was judged",
    ).toEqual([id, named].sort());
    expect(
      [sentTags(harness), sentTransitions(harness), sentUpdates(harness)],
      "lines the file never carried took the item's tags away, brought it back from the archive or retyped it",
    ).toEqual([[], [], []]);
  });

  it("reads own-field lines in each form a file can hold them", async () => {
    const shelved = "01a00000-0000-7000-8000-0000000014d1";
    const trashing = "01a00000-0000-7000-8000-0000000014d2";
    harness = await folderHarness("folder-own-forms", {
      items: {
        "core.note": [
          {
            item: {
              id: shelved,
              state: "archived",
              properties: { title: "Shelved", body: "s\n" },
            },
          },
          {
            item: { id: trashing, properties: { title: "Trash", body: "t\n" } },
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    put(harness, "One.md", "---\ntags: solo\n---\nbody\n");
    put(harness, "Commas.md", "---\ntags: x, y\n---\nbody\n");
    put(harness, "None.md", "---\ntags:\n---\nbody\n");
    for (const [name, line] of [
      ["Shape.md", "tags: {a: 1}"],
      ["Number.md", "tags: [1]"],
    ]) {
      put(harness, name!, `---\n${line}\n---\nbody\n`);
    }
    writeFileSync(
      join(harness.dir, "Shelved.md"),
      read(harness, "Shelved.md").replace("state: archived", "state:"),
    );
    writeFileSync(
      join(harness.dir, "Trash.md"),
      read(harness, "Trash.md").replace(
        "tier: library\n",
        "tier: library\nstate: trashed\n",
      ),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    const byTitle = new Map(
      sentCreates(harness).map((sent) => [
        String((sent.properties as Record<string, unknown>).title),
        String(sent.id),
      ]),
    );
    expect(
      sentTags(harness).sort(),
      "a tags line of one tag, of tags separated by commas, or empty was misread",
    ).toEqual(
      [
        `add ${byTitle.get("One")} solo`,
        `add ${byTitle.get("Commas")} x`,
        `add ${byTitle.get("Commas")} y`,
      ].sort(),
    );
    expect(
      sentTransitions(harness),
      "an empty state line did not bring the item back to active, or a trashed state line moved the item",
    ).toEqual([`${shelved} active`]);
    expect(
      harness.server.requests.filter((request) =>
        request.pathname.endsWith("/restore"),
      ),
      "a state line naming the bin restored or trashed something",
    ).toEqual([]);
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]).sort(),
    ).toEqual(
      [
        ["Number.md", "unreadable"],
        ["Shape.md", "unreadable"],
        ["Trash.md", "unreadable"],
      ].sort(),
    );
  });

  describe("an occurred_at line", () => {
    function createdBy(
      harness: FolderHarness,
    ): Map<string, Record<string, unknown>> {
      return new Map(
        sentCreates(harness).map((sent) => [
          String((sent.properties as Record<string, unknown>).title),
          sent,
        ]),
      );
    }

    it("sets a new item's own time, from a date or from a date and time", async () => {
      harness = await folderHarness("folder-occurred-at-create");
      scriptFolderWrites(harness);
      put(
        harness,
        "Day.md",
        "---\noccurred_at: 2026-10-06 # the day\n---\nd\n",
      );
      put(
        harness,
        "Moment.md",
        "---\noccurred_at: 2026-10-06T09:30:00+01:00\n---\nm\n",
      );
      put(
        harness,
        "Quoted.md",
        '---\noccurred_at: "2026-10-06T09:30:00Z"\n---\nq\n',
      );
      put(
        harness,
        "NoZone.md",
        '---\noccurred_at: "2026-10-06T09:30:00"\n---\nz\n',
      );
      put(harness, "Plain.md", "---\ntitle: Plain\n---\np\n");
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      const created = createdBy(harness);
      expect(
        created.get("Day")?.occurred_at,
        "a date line did not set the item's own time",
      ).toBe("2026-10-06T00:00:00.000Z");
      expect(created.get("Moment")?.occurred_at).toBe(
        "2026-10-06T08:30:00.000Z",
      );
      expect(
        created.get("Quoted")?.occurred_at,
        "a date and time with a zone is read as the instant it names",
      ).toBe("2026-10-06T09:30:00.000Z");
      expect(
        created.has("NoZone"),
        "a date and time with no zone was sent as a time",
      ).toBe(false);
      expect(
        "occurred_at" in (created.get("Plain") ?? {}),
        "a file with no line gave the item a time of its own",
      ).toBe(false);
      for (const sent of created.values()) {
        expect(
          (sent.properties as Record<string, unknown>).occurred_at,
          "the line was also sent as a property, which no type declares",
        ).toBeUndefined();
      }
      expect(read(harness, "Day.md")).toContain(
        "occurred_at: 2026-10-06 # the day\n",
      );
      expect(read(harness, "Moment.md")).toContain(
        "occurred_at: 2026-10-06T09:30:00+01:00\n",
      );
      expect(read(harness, "Plain.md")).not.toContain("occurred_at");
    });

    it("flags a line that is no time, and sends nothing for the file", async () => {
      harness = await folderHarness("folder-occurred-at-unreadable");
      scriptFolderWrites(harness);
      for (const [name, line] of [
        ["Words.md", "occurred_at: yesterday"],
        ["Month.md", "occurred_at: 2026-13-45"],
        ["Number.md", "occurred_at: 20261006"],
        ["List.md", "occurred_at: [2026-10-06]"],
      ]) {
        put(harness, name!, `---\ntitle: ${name}\n${line}\n---\nbody\n`);
      }
      put(
        harness,
        "Fine.md",
        "---\ntitle: Fine\noccurred_at: 2026-10-06\n---\nok\n",
      );
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(
        pushed.value.scan.flagged.map((file) => [file.path, file.flag]).sort(),
      ).toEqual(
        ["List.md", "Month.md", "Number.md", "Words.md"].map((name) => [
          name,
          "unreadable",
        ]),
      );
      expect(
        [...createdBy(harness).keys()],
        "a file whose occurred_at is no time was sent, as an item with a bad property or with the wrong time",
      ).toEqual(["Fine"]);
    });

    it("takes a blank line as no time, and leaves it blank", async () => {
      harness = await folderHarness("folder-occurred-at-blank");
      scriptFolderWrites(harness);
      put(harness, "Blank.md", "---\ntitle: Blank\noccurred_at:\n---\nb\n");
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(
        pushed.value.scan.flagged,
        "a template's empty date was flagged unreadable",
      ).toEqual([]);
      const [sent] = sentCreates(harness);
      expect((sent?.properties as Record<string, unknown>).title).toBe("Blank");
      expect("occurred_at" in (sent ?? {})).toBe(false);
      expect(
        (sent?.properties as Record<string, unknown>).occurred_at,
        "a blank line was sent as a property",
      ).toBeUndefined();
      expect(read(harness, "Blank.md")).toContain("occurred_at:\n");
      expect(sentUpdates(harness)).toEqual([]);
    });

    it("writes the line for an item whose time is its own, and none for one never set", async () => {
      const set = {
        id: "01a00000-0000-7000-8000-000000001801",
        created_at: "2026-09-01T10:00:00.000Z",
        occurred_at: "2026-10-06T00:00:00.000Z",
        properties: { title: "Set", body: "s\n" },
      };
      const never = {
        id: "01a00000-0000-7000-8000-000000001802",
        created_at: "2026-09-01T10:00:00.000Z",
        occurred_at: "2026-09-01T10:00:00.000Z",
        properties: { title: "Never", body: "n\n" },
      };
      harness = await folderHarness("folder-occurred-at-pull", {
        items: { "core.note": [{ item: set }, { item: never }] },
      });
      scriptFolderWrites(harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(
        read(harness, "Set.md"),
        "an item with a time of its own was written without it",
      ).toContain('occurred_at: "2026-10-06T00:00:00.000Z"\n');
      expect(
        read(harness, "Never.md"),
        "an item whose time was never set was given a line, which the next save would send back as a time of its own",
      ).not.toContain("occurred_at");
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        [sentUpdates(harness), sentCreates(harness)],
        "a file the pull wrote was sent back as an edit",
      ).toEqual([[], []]);
    });

    it("follows a time changed elsewhere, and keeps a line in another spelling of the same time", async () => {
      const item = {
        id: "01a00000-0000-7000-8000-000000001804",
        created_at: "2026-09-01T10:00:00.000Z",
        occurred_at: "2026-10-06T00:00:00.000Z",
        properties: { title: "Moving", body: "m\n" },
      };
      harness = await folderHarness("folder-occurred-at-follows", {
        items: { "core.note": [{ item }] },
        events: [
          copyReplay("2", [
            copyItemEvent(
              "2",
              "item.updated",
              wireItem({
                ...item,
                version: 2,
                occurred_at: "2026-10-09T12:00:00.000Z",
              }),
            ),
          ]),
        ],
      });
      scriptFolderWrites(harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      writeFileSync(
        join(harness.dir, "Moving.md"),
        read(harness, "Moving.md").replace(
          'occurred_at: "2026-10-06T00:00:00.000Z"',
          "occurred_at: 2026-10-06 # when it happened",
        ),
      );
      expect((await harness.folder.scan()).ok).toBe(true);
      expect(sentUpdates(harness)).toEqual([]);
      expect((await harness.folder.device().catchUp()).ok).toBe(true);
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(
        read(harness, "Moving.md"),
        "a time changed elsewhere was not written over the line",
      ).toContain('occurred_at: "2026-10-09T12:00:00.000Z" # when it happened');
      expect((await harness.folder.scan()).ok).toBe(true);
      expect(
        sentUpdates(harness),
        "the pull's own write was sent back",
      ).toEqual([]);
    });

    it("sends an edit of the line, and nothing for another spelling of the same time", async () => {
      harness = await folderHarness("folder-occurred-at-edit");
      scriptFolderWrites(harness);
      put(
        harness,
        "Day.md",
        "---\ntitle: Day\noccurred_at: 2026-10-06\n---\nd\n",
      );
      expect((await harness.folder.push()).ok).toBe(true);
      expect(sentUpdates(harness)).toEqual([]);

      writeFileSync(
        join(harness.dir, "Day.md"),
        read(harness, "Day.md").replace(
          "occurred_at: 2026-10-06",
          "occurred_at: 2026-10-06T01:00:00+01:00",
        ),
      );
      expect((await harness.folder.push()).ok).toBe(true);
      expect(
        sentUpdates(harness),
        "another spelling of the item's time was sent as an edit",
      ).toEqual([]);

      writeFileSync(
        join(harness.dir, "Day.md"),
        read(harness, "Day.md").replace(
          "occurred_at: 2026-10-06T01:00:00+01:00",
          "occurred_at: 2026-10-07",
        ),
      );
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      const [sent] = sentUpdates(harness);
      expect(
        sent?.body.occurred_at,
        "an edit of the line did not move the item's time",
      ).toBe("2026-10-07T00:00:00.000Z");
      expect(
        (sent?.body.properties as Record<string, unknown>).occurred_at,
        "the edited line was sent as a property too",
      ).toBeUndefined();
      expect(read(harness, "Day.md")).toContain("occurred_at: 2026-10-07\n");

      writeFileSync(
        join(harness.dir, "Day.md"),
        read(harness, "Day.md").replace("occurred_at: 2026-10-07\n", ""),
      );
      expect((await harness.folder.push()).ok).toBe(true);
      expect(
        sentUpdates(harness).length,
        "a line taken out was sent as an edit",
      ).toBe(1);
    });

    it("sends no time from a file behind the item, and flags the line", async () => {
      const item = {
        id: "01a00000-0000-7000-8000-000000001803",
        created_at: "2026-09-01T10:00:00.000Z",
        occurred_at: "2026-10-06T00:00:00.000Z",
        properties: { title: "Behind", body: "b\n" },
      };
      harness = await folderHarness("folder-occurred-at-behind", {
        items: { "core.note": [{ item }] },
        events: [
          copyReplay("2", [
            copyItemEvent(
              "2",
              "item.updated",
              wireItem({
                ...item,
                version: 2,
                occurred_at: "2026-10-09T00:00:00.000Z",
                properties: { title: "Behind", body: "b\nmore\n" },
              }),
            ),
          ]),
        ],
      });
      scriptFolderWrites(harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      const old = read(harness, "Behind.md");
      expect((await harness.folder.device().catchUp()).ok).toBe(true);
      writeFileSync(
        join(harness.dir, "Behind.md"),
        old.replace(
          'occurred_at: "2026-10-06T00:00:00.000Z"',
          "occurred_at: 2026-10-01",
        ),
      );
      const scanned = await harness.folder.scan();
      expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
      if (!scanned.ok) return;
      expect(
        scanned.value.flagged.map((file) => [file.path, file.flag]),
        "an old buffer's time was sent, or went unsaid",
      ).toEqual([["Behind.md", "behind"]]);
      expect(scanned.value.flagged[0]?.reason).toContain("occurred_at");
      expect(sentUpdates(harness)).toEqual([]);
    });
  });

  it("sends nothing for a save that only reformats the frontmatter", async () => {
    const id = "01a00000-0000-7000-8000-0000000014e1";
    harness = await folderHarness("folder-reformat", {
      items: {
        "core.note": [
          {
            item: { id, properties: { title: "T", body: "b\n", status: "s" } },
            tags: ["a"],
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const lines = read(harness, "T.md").split("\n");
    const end = lines.indexOf("---", 1);
    const front = lines.slice(1, end);
    const own = (line: string) => /^(type|tier|tags|  - )/.test(line);
    writeFileSync(
      join(harness.dir, "T.md"),
      [
        "---",
        ...front
          .filter((line) => !own(line))
          .map((line) => line.replace("title: T", 'title: "T"')),
        ...front.filter(own),
        ...lines.slice(end),
      ].join("\n"),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      [sentUpdates(harness), sentTags(harness)],
      "a save that only moved and quoted lines sent an edit",
    ).toEqual([[], []]);
  });

  it("keeps a tag the person adds and then takes out again at one version, flagged", async () => {
    const id = "01a00000-0000-7000-8000-0000000014f1";
    harness = await folderHarness("folder-tag-add-remove", {
      items: {
        "core.note": [
          {
            item: { id, properties: { title: "T", body: "b\n" } },
            tags: ["a"],
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const written = read(harness, "T.md");
    writeFileSync(
      join(harness.dir, "T.md"),
      written.replace("  - a\n", "  - a\n  - x\n"),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    writeFileSync(join(harness.dir, "T.md"), written);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // At one version line a buffer read before the save looks the same, so the removal waits for a later version.
    expect(sentTags(harness)).toEqual([`add ${id} x`]);
    expect(
      pushed.ok &&
        pushed.value.scan.flagged
          .filter((file) => file.flag === "behind")
          .map((file) => file.reason),
    ).toContainEqual(
      expect.stringMatching(
        /^Marfa didn't remove the tag “x”, because it can't tell this file apart from an older copy of it\./,
      ),
    );
  });

  it("does not re-archive from a buffer written before a restore elsewhere", async () => {
    const id = "01a00000-0000-7000-8000-000000001501";
    const edges = new EdgeDoor();
    harness = await folderHarness("folder-restore-elsewhere", {
      items: {
        "core.note": [
          { item: { id, properties: { title: "T", body: "as read\n" } } },
        ],
      },
      events: [edges.stream()],
    });
    let door: FolderDoor | undefined;
    scriptFolderWrites(harness, {
      edges,
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const oldest = read(harness, "T.md");
    edges.logItem("item.state_changed", door!.transition(id, "archived"));
    expect((await harness.folder.push()).ok).toBe(true);
    const archivedBuffer = read(harness, "T.md");
    expect(archivedBuffer).toMatch(/^state: archived$/m);
    edges.logItem("item.state_changed", door!.transition(id, "active"));
    expect((await harness.folder.push()).ok).toBe(true);
    put(harness, "T.md", oldest.replace("as read", "edit one"));
    expect((await harness.folder.push()).ok).toBe(true);
    put(harness, "T.md", archivedBuffer.replace("as read", "edit two"));
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentTransitions(harness),
      "a buffer written before the restore archived the item again",
    ).toEqual([]);
    expect(door!.rows.get(id)?.state).toBe("active");
    expect(
      pushed.ok && pushed.value.scan.flagged.map((file) => file.flag),
    ).toEqual(["behind"]);
  });

  it("sends no tag change from an old buffer however many tag writes came at one version", async () => {
    const id = "01a00000-0000-7000-8000-000000001511";
    const edges = new EdgeDoor();
    harness = await folderHarness("folder-many-tag-writes", {
      items: {
        "core.note": [
          {
            item: { id, properties: { title: "T", body: "as read\n" } },
            tags: ["a"],
          },
        ],
      },
      events: [edges.stream()],
    });
    let door: FolderDoor | undefined;
    scriptFolderWrites(harness, {
      edges,
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const held = read(harness, "T.md");
    const tags = ["a"];
    for (let n = 1; n <= 9; n += 1) {
      tags.push(`c${n}`);
      const row = door!.rows.get(id)!;
      door!.rows.set(id, { ...row, tags: [...tags] });
      edges.logItem(
        "metadata.changed",
        answers.updated(door!.wire(id), [...tags]),
      );
      expect((await harness.folder.push()).ok).toBe(true);
    }
    put(harness, "T.md", held.replace("as read", "my edit"));
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentTags(harness),
      "an old buffer took away tags another machine added at its version",
    ).toEqual([]);
    expect(door!.rows.get(id)?.tags).toEqual(tags);
  });

  it("reads a quoted version line as the version, and a removed one as no version", async () => {
    const quoted = "01a00000-0000-7000-8000-000000001521";
    const removed = "01a00000-0000-7000-8000-000000001522";
    const decimal = "01a00000-0000-7000-8000-000000001523";
    const ahead = "01a00000-0000-7000-8000-000000001524";
    const edges = new EdgeDoor();
    harness = await folderHarness("folder-quoted-version", {
      settings: { query: { types: ["core.note", "core.bookmark"] } },
      items: {
        "core.note": [
          {
            item: { id: quoted, properties: { title: "Q", body: "as read\n" } },
          },
          {
            item: {
              id: removed,
              properties: { title: "R", body: "as read\n" },
            },
          },
          {
            item: {
              id: decimal,
              properties: { title: "D", body: "as read\n" },
            },
          },
          {
            item: { id: ahead, properties: { title: "A", body: "as read\n" } },
          },
        ],
      },
      events: [edges.stream()],
    });
    let door: FolderDoor | undefined;
    const rows = scriptFolderWrites(harness, {
      edges,
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const buffers = {
      "Q.md": read(harness, "Q.md").replace(
        /^marfa_version: (\d+)$/m,
        'marfa_version: "$1"',
      ),
      "R.md": read(harness, "R.md").replace(/^marfa_version: \d+\n/m, ""),
    };
    const own = {
      "D.md": read(harness, "D.md").replace(
        /^marfa_version: (\d+)$/m,
        "marfa_version: $1.0",
      ),
      "A.md": read(harness, "A.md")
        .replace(/^marfa_version: \d+$/m, "marfa_version: 7")
        .replace("type: core.note", "type: core.bookmark"),
    };
    for (const id of [quoted, removed]) {
      edges.logItem(
        "item.updated",
        door!.update(id, {
          properties: {},
          type: "core.bookmark",
          retype: true,
          version: 1,
        }),
      );
    }
    expect((await harness.folder.push()).ok).toBe(true);
    for (const [name, text] of Object.entries({ ...buffers, ...own })) {
      put(harness, name, text.replace("as read", "my edit"));
    }
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentUpdates(harness).filter((sent) => sent.body.retype === true),
      "an old buffer whose version line was quoted or taken out moved the item back to the type it showed",
    ).toEqual([]);
    expect([rows.get(quoted)?.type, rows.get(removed)?.type]).toEqual([
      "core.bookmark",
      "core.bookmark",
    ]);
    expect(
      sentUpdates(harness).find((sent) => sent.id === quoted)?.body.version,
      "a quoted version line was not read as the version the edit was based on",
    ).toBe(1);
    expect(
      sentUpdates(harness).find((sent) => sent.id === decimal)?.body
        .properties_mode,
      "a version line written 1.0 was not read as the version the copy holds",
    ).toBe("replace");
    expect(
      pushed.ok &&
        pushed.value.scan.flagged.find((file) => file.path === "A.md"),
      "a line ahead of the copy was not held as unproven",
    ).toMatchObject({
      flag: "unproven",
      reason:
        "Marfa can't tell which version of the item this file shows, so it compares the file with each version it holds and keeps the file as a conflicted copy if none matches",
    });
  });

  it("lets a file go once a later save lands after a refused one", async () => {
    const id = "01a00000-0000-7000-8000-000000001531";
    harness = await folderHarness("folder-refused-then-landed", {
      settings: { query: { types: ["core.note", "core.bookmark"] } },
      items: {
        "core.note": [
          { item: { id, properties: { title: "T", body: "as read\n" } } },
        ],
      },
    });
    let door: FolderDoor | undefined;
    scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    const update = door!.update.bind(door!);
    door!.update = ((...args: Parameters<FolderDoor["update"]>) =>
      args[1].retype === true && args[1].type === "core.bookmark"
        ? refusal(403, "type_not_permitted", "no bookmarks")
        : update(...args)) as FolderDoor["update"];
    expect((await harness.folder.pull()).ok).toBe(true);
    const written = read(harness, "T.md");
    put(
      harness,
      "T.md",
      written.replace("type: core.note", "type: core.bookmark"),
    );
    expect((await harness.folder.scan()).ok).toBe(true);
    put(harness, "T.md", written.replace("as read", "my edit"));
    expect((await harness.folder.scan()).ok).toBe(true);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      pushed.ok && pushed.value.drain.verdicts.map((entry) => entry.verdict),
      "the first save was not refused, so nothing here is held",
    ).toContain("refused");
    expect(
      pushed.ok && pushed.value.pull?.flagged,
      "the file stayed held for a save its person had already replaced",
    ).toEqual([]);
    expect(door!.rows.get(id)?.properties.body).toBe("my edit\n");
    expect(read(harness, "T.md")).toMatch(/^marfa_version: 2$/m);
  });

  describe("a refused change holds its file", () => {
    const refusingStatus = (made: FolderDoor): void => {
      const update = made.update.bind(made);
      made.update = ((...args: Parameters<FolderDoor["update"]>) =>
        (args[1].properties as Record<string, unknown> | undefined)?.status ===
        "bad"
          ? refusal(422, "validation_failed", "status is draft or done")
          : update(...args)) as FolderDoor["update"];
    };
    async function refused(
      label: string,
      tags: string[] = [],
    ): Promise<{ id: string; bad: string; door: FolderDoor }> {
      const id = "01a00000-0000-7000-8000-000000001541";
      harness = await folderHarness(label, {
        items: {
          "core.note": [
            {
              item: {
                id,
                properties: { title: "T", body: "as read\n", status: "draft" },
              },
              tags,
            },
          ],
        },
      });
      let door: FolderDoor | undefined;
      scriptFolderWrites(harness, {
        door: (made) => {
          door = made;
          refusingStatus(made);
        },
        tagging: (request) =>
          request.method === "POST" && request.body.includes("forbidden")
            ? refusal(422, "validation_failed", "no such tag")
            : undefined,
      });
      expect((await harness.folder.pull()).ok).toBe(true);
      const bad = read(harness, "T.md").replace("status: draft", "status: bad");
      put(harness, "T.md", bad);
      expect((await harness.folder.scan()).ok).toBe(true);
      return { id, bad, door: door! };
    }
    const heldAs = (pushed: Awaited<ReturnType<CliFolder["push"]>>) =>
      pushed.ok
        ? pushed.value.pull?.flagged.map((file) => [file.path, file.flag])
        : [];

    it("through a rename before the drain", async () => {
      const { bad } = await refused("folder-refused-renamed-before");
      renameSync(join(harness!.dir, "T.md"), join(harness!.dir, "Renamed.md"));
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        heldAs(pushed),
        "a rename cut the file off from its refused edit",
      ).toEqual([["Renamed.md", "refused"]]);
      expect(read(harness!, "Renamed.md")).toBe(
        bad.replace("title: T\n", "title: Renamed\n"),
      );
    });

    it("through a save that only reformats it before the drain", async () => {
      const { bad } = await refused("folder-refused-reformatted");
      const reformatted = bad.replace("title: T", 'title: "T"');
      put(harness!, "T.md", reformatted);
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        heldAs(pushed),
        "a reformat cut the file off from its refused edit",
      ).toEqual([["T.md", "refused"]]);
      expect(read(harness!, "T.md")).toBe(reformatted);
    });

    it("through a later save that only adds a tag", async () => {
      const { bad } = await refused("folder-refused-then-tag", ["a"]);
      const tagged = bad.replace("  - a\n", "  - a\n  - t\n");
      put(harness!, "T.md", tagged);
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        heldAs(pushed),
        "a tag that landed let go of a refused property it does not touch",
      ).toEqual([["T.md", "refused"]]);
      expect(read(harness!, "T.md")).toBe(tagged);
    });

    it("through a later save that only edits the body, where a tag was refused", async () => {
      const id = "01a00000-0000-7000-8000-000000001542";
      harness = await folderHarness("folder-refused-tag-then-body", {
        items: {
          "core.note": [
            {
              item: { id, properties: { title: "T", body: "as read\n" } },
              tags: ["a"],
            },
          ],
        },
      });
      scriptFolderWrites(harness, {
        tagging: (request) =>
          request.method === "POST" && request.body.includes("forbidden")
            ? refusal(422, "validation_failed", "no such tag")
            : undefined,
      });
      expect((await harness.folder.pull()).ok).toBe(true);
      const tagged = read(harness, "T.md").replace(
        "  - a\n",
        "  - a\n  - forbidden\n",
      );
      put(harness, "T.md", tagged);
      expect((await harness.folder.scan()).ok).toBe(true);
      const edited = tagged.replace("as read", "second save");
      put(harness, "T.md", edited);
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        heldAs(pushed),
        "a body edit that landed let go of a refused tag it does not touch",
      ).toEqual([["T.md", "refused"]]);
      expect(read(harness, "T.md")).toBe(edited);
    });

    it("through a rename after the refusal", async () => {
      const { bad } = await refused("folder-refused-renamed-after");
      expect(heldAs(await harness!.folder.push())).toEqual([
        ["T.md", "refused"],
      ]);
      renameSync(join(harness!.dir, "T.md"), join(harness!.dir, "Renamed.md"));
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(heldAs(pushed), "a rename let go of the refused edit").toEqual([
        ["Renamed.md", "refused"],
      ]);
      expect(read(harness!, "Renamed.md")).toBe(
        bad.replace("title: T\n", "title: Renamed\n"),
      );
    });
  });

  it("sends a mended tag from a file whose edit landed beside the refused one", async () => {
    const id = "01a00000-0000-7000-8000-000000001551";
    harness = await folderHarness("folder-refused-tag-mended", {
      items: {
        "core.note": [
          {
            item: { id, properties: { title: "T", body: "as read\n" } },
            tags: ["a"],
          },
        ],
      },
    });
    let door: FolderDoor | undefined;
    scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
      tagging: (request) =>
        request.method === "POST" && request.body.includes("forbidden")
          ? refusal(422, "validation_failed", "no such tag")
          : undefined,
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const first = read(harness, "T.md")
      .replace("  - a\n", "  - a\n  - forbidden\n")
      .replace("as read", "edited");
    put(harness, "T.md", first);
    expect((await harness.folder.push()).ok).toBe(true);
    put(harness, "T.md", first.replace("forbidden", "good"));
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      door!.rows.get(id)?.tags,
      "the mended tag went unsent, the file read as behind although its body edit landed",
    ).toEqual(["a", "good"]);
    expect(pushed.ok && pushed.value.scan.flagged).toEqual([]);
    expect(pushed.ok && pushed.value.pull?.flagged).toEqual([]);
  });

  it("sends a save right after its own edit lands as current", async () => {
    const id = "01a00000-0000-7000-8000-000000001561";
    harness = await folderHarness("folder-save-after-landing", {
      items: {
        "core.note": [
          {
            item: {
              id,
              properties: { title: "T", body: "as read\n", lang: "en" },
            },
          },
        ],
      },
    });
    let door: FolderDoor | undefined;
    scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const one = read(harness, "T.md").replace("as read", "one");
    put(harness, "T.md", one);
    expect((await harness.folder.scan()).ok).toBe(true);
    expect((await harness.folder.device().drain()).ok).toBe(true);
    put(harness, "T.md", one.replace("lang: en\n", ""));
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      door!.rows.get(id)?.properties,
      "a line taken out right after the file's own edit landed was not cleared",
    ).toEqual({ title: "T", body: "one\n" });
  });

  it("takes an own-field change after a version step no file shows", async () => {
    const id = "01a00000-0000-7000-8000-000000001571";
    const edges = new EdgeDoor();
    harness = await folderHarness("folder-invisible-step", {
      items: {
        "core.note": [
          {
            item: { id, properties: { title: "T", body: "as read\n" } },
            tags: ["a"],
          },
        ],
      },
      events: [edges.stream()],
    });
    let door: FolderDoor | undefined;
    scriptFolderWrites(harness, {
      edges,
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    edges.logItem(
      "item.updated",
      door!.update(id, { properties: { title: "T" }, version: 1 }),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    const shown = read(harness, "T.md");
    expect(shown).toMatch(/^marfa_version: 1$/m);
    put(harness, "T.md", shown.replace("  - a\n", "  - a\n  - n\n"));
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentTags(harness),
      "the person's tag, in a file only its line kept from current, was flagged behind rather than sent",
    ).toEqual([`add ${id} n`]);
    expect(pushed.ok && pushed.value.scan.flagged).toEqual([]);
  });

  it("does not re-archive from the buffer of an archive restored elsewhere", async () => {
    const id = "01a00000-0000-7000-8000-000000001581";
    const edges = new EdgeDoor();
    harness = await folderHarness("folder-restored-single-buffer", {
      items: {
        "core.note": [
          { item: { id, properties: { title: "T", body: "as read\n" } } },
        ],
      },
      events: [edges.stream()],
    });
    let door: FolderDoor | undefined;
    scriptFolderWrites(harness, {
      edges,
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    edges.logItem("item.state_changed", door!.transition(id, "archived"));
    expect((await harness.folder.push()).ok).toBe(true);
    const archived = read(harness, "T.md");
    expect(archived).toMatch(/^state: archived$/m);
    edges.logItem("item.state_changed", door!.transition(id, "active"));
    expect((await harness.folder.push()).ok).toBe(true);
    put(harness, "T.md", archived.replace("as read", "edit"));
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentTransitions(harness),
      "the one buffer, written while the item was archived, archived it again after a restore elsewhere",
    ).toEqual([]);
    expect(door!.rows.get(id)?.state).toBe("active");
  });

  it("keeps an unreadable file's item when it moves with no identity", async () => {
    const id = "01a00000-0000-7000-8000-0000000014a1";
    harness = await folderHarness("folder-unreadable-no-identity", {
      items: {
        "core.note": [
          { item: { id, properties: { title: "Held", body: "as it was\n" } } },
        ],
      },
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    writeFileSync(
      join(harness.dir, "Held.md"),
      read(harness, "Held.md").replace("title: Held", "title: [Held"),
    );
    // A hard link leaves both paths with no identity of their own.
    linkSync(join(harness.dir, "Held.md"), join(harness.dir, "Linked.md"));
    renameSync(join(harness.dir, "Held.md"), join(harness.dir, "Moved.md"));
    const scanned = await harness.folder.scan();
    expect(scanned.ok).toBe(true);
    if (!scanned.ok) return;
    expect(
      scanned.value.missing,
      "the moved file lost its item, whose delete is now journaled",
    ).toBe(0);
    expect(scanned.value.flagged.map((file) => file.path).sort()).toEqual([
      "Linked.md",
      "Moved.md",
    ]);
  });

  it("refuses a type no document can be, before sending anything", async () => {
    const id = "01a00000-0000-7000-8000-0000000014b1";
    const settled = "01a00000-0000-7000-8000-0000000014b2";
    harness = await folderHarness("folder-type-unsuited", {
      // The server's catalog holds `system.folder`, so a document naming it
      // is refused for being a system type, not an unknown one.
      catalog: {
        kind: "json",
        status: 200,
        body: {
          data: [...SCRIPTED_TYPES, wireType("system.folder")],
          next_cursor: null,
        },
      },
      items: {
        "core.note": [
          { item: { id, properties: { title: "Typed", body: "text\n" } } },
          {
            item: {
              id: settled,
              properties: { title: "Settled", body: "text\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const typed = read(harness, "Typed.md").replace(
      "type: core.note",
      "type: user.nothing",
    );
    writeFileSync(join(harness.dir, "Typed.md"), typed);
    const system = read(harness, "Settled.md").replace(
      "type: core.note",
      "type: system.folder",
    );
    writeFileSync(join(harness.dir, "Settled.md"), system);
    put(harness, "Bytes.md", "---\ntype: core.file\n---\nnot bytes\n");
    put(harness, "Folder.md", "---\ntype: system.folder\n---\nsettings\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      [sentUpdates(harness).length, sentCreates(harness).length],
      "a type no document can be was sent",
    ).toEqual([0, 0]);
    expect(
      pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
    ).toEqual([
      ["Bytes.md", "refused"],
      ["Folder.md", "refused"],
      ["Settled.md", "refused"],
      ["Typed.md", "refused"],
    ]);
    expect(read(harness, "Typed.md")).toBe(typed);
    expect(read(harness, "Settled.md")).toBe(system);
    const queue = await harness.folder.device().queue();
    expect(
      queue.ok &&
        queue.value.filter((row) => row.kind.endsWith("_item")).length,
      "a type no document can be was queued",
    ).toBe(0);
  });

  describe("a type line that names no type", () => {
    function typeLines(name: string): string[] {
      return frontOf(harness!, name)
        .split("\n")
        .filter((line) => /^type:/.test(line));
    }

    function sentAfter(skip: number): {
      creates: number;
      updates: Array<{ id: string; body: Record<string, unknown> }>;
    } {
      const later = harness!.server.requests.slice(skip);
      return {
        creates: later.filter(
          (request) =>
            request.method === "POST" && request.pathname === "/items",
        ).length,
        updates: later
          .filter(
            (request) =>
              request.method === "PATCH" &&
              /^\/items\/[^/]+$/.test(request.pathname),
          )
          .map((request) => ({
            id: request.pathname.split("/").at(-1) ?? "",
            body: JSON.parse(request.body) as Record<string, unknown>,
          })),
      };
    }

    async function madeFromForeign(
      label: string,
    ): Promise<{ id: string; rows: Map<string, DoorItem> }> {
      harness = await folderHarness(label, {
        settings: { query: { types: ["core.note", "core.bookmark"] } },
      });
      const rows = scriptFolderWrites(harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      put(harness, "Reference.md", "---\ntype: reference\n---\nnotes\n");
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      const [created] = sentCreates(harness);
      expect(
        created?.type,
        "the note was not made, so nothing below is about it",
      ).toBe("core.note");
      return { id: String(created!.id), rows };
    }

    it("makes the note the folder's default type and keeps the line's value as a property", async () => {
      harness = await folderHarness("folder-type-foreign-create");
      scriptFolderWrites(harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      const typed = "---\ntype: reference\ntitle: Reading\n---\nnotes\n";
      put(harness, "Reference.md", typed);
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(
        pushed.value.scan.flagged,
        "a type line naming no type held the note",
      ).toEqual([]);
      const [created] = sentCreates(harness);
      expect(
        [created?.type, (created?.properties as Record<string, unknown>)?.type],
        "the note was not made the folder's default type with the line kept as a property",
      ).toEqual(["core.note", "reference"]);
      expect(
        [
          read(harness, "Reference.md").includes("marfa_id:"),
          typeLines("Reference.md"),
        ],
        "the item was not written back, or writing it changed the person's type line",
      ).toEqual([true, ["type: reference"]]);
    });

    it("sends nothing on the scan after the file is written back", async () => {
      const { id } = await madeFromForeign("folder-type-foreign-again");
      const written = read(harness!, "Reference.md");
      expect(written, "the file was not written back").toContain(
        `marfa_id: ${id}`,
      );
      const skip = harness!.server.requests.length;
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(
        [sentAfter(skip), pushed.value.scan.flagged],
        "the file the folder wrote read back as an edit",
      ).toEqual([{ creates: 0, updates: [] }, []]);
      expect(read(harness!, "Reference.md")).toBe(written);
    });

    it("writes the same file on a second machine", async () => {
      const { id, rows } = await madeFromForeign("folder-type-foreign-first");
      const row = rows.get(id)!;
      second = await folderHarness("folder-type-foreign-second", {
        settings: { query: { types: ["core.note", "core.bookmark"] } },
        items: {
          "core.note": [
            {
              item: {
                id,
                properties: row.properties,
                version: row.version,
                ...(row.occurred_at === undefined
                  ? {}
                  : {
                      occurred_at: row.occurred_at,
                      created_at: row.occurred_at,
                    }),
              },
            },
          ],
        },
      });
      expect((await second.folder.pull()).ok).toBe(true);
      expect(
        read(second, "Reference.md"),
        "a second machine wrote the item's type over the person's line",
      ).toBe(read(harness!, "Reference.md"));
    });

    it("retypes the item when the line comes to name a type, and drops the property", async () => {
      const { id, rows } = await madeFromForeign("folder-type-foreign-retype");
      edit(harness!, "Reference.md", "type: reference", "type: core.bookmark");
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      const [sent] = sentUpdates(harness!).filter((update) => update.id === id);
      expect(
        [
          sent?.body.type,
          sent?.body.retype,
          (sent?.body.properties as Record<string, unknown> | undefined)?.type,
        ],
        "the line naming a type did not retype, or the old word stayed a property",
      ).toEqual(["core.bookmark", true, undefined]);
      expect([rows.get(id)?.type, rows.get(id)?.properties.type]).toEqual([
        "core.bookmark",
        undefined,
      ]);
      expect(read(harness!, "Reference.md")).toMatch(/^type: core\.bookmark$/m);
    });

    it("changes only the property when the line comes to hold another word", async () => {
      const { id, rows } = await madeFromForeign("folder-type-foreign-reword");
      edit(harness!, "Reference.md", "type: reference", "type: article");
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      const [sent] = sentUpdates(harness!).filter((update) => update.id === id);
      expect(
        [
          sent?.body.type,
          (sent?.body.properties as Record<string, unknown> | undefined)?.type,
        ],
        "another word was not sent as the property alone",
      ).toEqual([undefined, "article"]);
      expect([rows.get(id)?.type, rows.get(id)?.properties.type]).toEqual([
        "core.note",
        "article",
      ]);
      expect(read(harness!, "Reference.md")).toMatch(/^type: article$/m);
    });

    it("replaces an app's type property with the word the person writes on the line", async () => {
      const id = "01a00000-0000-7000-8000-0000000099f1";
      harness = await folderHarness("folder-type-foreign-over-app", {
        settings: { query: { types: ["core.note", "core.bookmark"] } },
        items: {
          "core.note": [
            {
              item: {
                id,
                properties: {
                  title: "Held",
                  body: "held\n",
                  type: "core.bookmark",
                },
              },
            },
          ],
        },
      });
      const rows = scriptFolderWrites(harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(
        typeLines("Held.md"),
        "a type property naming a type did not leave the item's type on the line",
      ).toEqual(["type: core.note"]);
      edit(harness, "Held.md", "type: core.note", "type: reference");
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      const [sent] = sentUpdates(harness).filter((update) => update.id === id);
      expect(
        [
          sent?.body.type,
          (sent?.body.properties as Record<string, unknown> | undefined)?.type,
        ],
        "the app's type property was kept over the person's word",
      ).toEqual([undefined, "reference"]);
      expect([rows.get(id)?.type, rows.get(id)?.properties.type]).toEqual([
        "core.note",
        "reference",
      ]);
      expect(typeLines("Held.md")).toEqual(["type: reference"]);
    });

    it("clears the property and keeps the type when the line is taken out", async () => {
      const { id, rows } = await madeFromForeign("folder-type-foreign-removed");
      edit(harness!, "Reference.md", "type: reference\n", "");
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      const [sent] = sentUpdates(harness!).filter((update) => update.id === id);
      expect(
        [
          sent?.body.type,
          sent?.body.properties_mode,
          Object.hasOwn(
            (sent?.body.properties as Record<string, unknown> | undefined) ??
              {},
            "type",
          ),
        ],
        "taking the line out did not clear the property, or moved the type",
      ).toEqual([undefined, "replace", false]);
      expect([rows.get(id)?.type, rows.get(id)?.properties.type]).toEqual([
        "core.note",
        undefined,
      ]);
    });

    it("reads every value the grammar refuses as a property, and still refuses a type the copy does not hold", async () => {
      harness = await folderHarness("folder-type-foreign-forms");
      scriptFolderWrites(harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      const forms: Array<[string, string, unknown]> = [
        ["Number", "type: 2", 2],
        ["List", "type: [a, b]", ["a", "b"]],
        ["Empty", 'type: ""', ""],
        ["Blank", 'type: "  "', "  "],
        ["Capital", "type: Core.Note", "Core.Note"],
        ["Trailing", "type: a.", "a."],
        ["Leading", "type: .b", ".b"],
        ["Wildcard", "type: core.*", "core.*"],
        ["Reserved", "type: schema.thing", "schema.thing"],
      ];
      for (const [title, line] of forms) {
        put(harness, `${title}.md`, `---\n${line}\n---\n${title}\n`);
      }
      const nullLine = "---\ntype:\n---\nNull\n";
      put(harness, "Null.md", nullLine);
      const misspelt = "---\ntype: core.notes\n---\nMisspelt\n";
      put(harness, "Misspelt.md", misspelt);
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(
        pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
        "a dotted type the copy does not hold was not refused, or a value no type can be was held",
      ).toEqual([["Misspelt.md", "refused"]]);
      expect(read(harness, "Misspelt.md")).toBe(misspelt);
      const made = new Map(
        sentCreates(harness).map((sent) => [
          String((sent.properties as Record<string, unknown>).title),
          sent,
        ]),
      );
      for (const [title, line, value] of forms) {
        const sent = made.get(title);
        expect(
          [sent?.type, (sent?.properties as Record<string, unknown>)?.type],
          `${title}: the value was not kept as a property of a note`,
        ).toEqual(["core.note", value]);
        expect(
          typeLines(`${title}.md`),
          `${title}: writing the item back changed its type line`,
        ).toEqual([line]);
      }
      expect(
        made.get("Null")?.type,
        "an empty type line did not make a note",
      ).toBe("core.note");
      expect(
        [read(harness, "Null.md").includes("marfa_id:"), typeLines("Null.md")],
        "the item was not written back, or writing it filled in an empty type line",
      ).toEqual([true, ["type:"]]);
      const skip = harness.server.requests.length;
      const again = await harness.folder.push();
      expect(again.ok, JSON.stringify(again)).toBe(true);
      expect(
        sentAfter(skip),
        "a file the folder wrote back read as an edit",
      ).toEqual({ creates: 0, updates: [] });
    });
  });

  it("takes a versioned file's missing tags line as no tags, and a lineless file's as no change", async () => {
    const versioned = "01a00000-0000-7000-8000-0000000014c1";
    const lineless = "01a00000-0000-7000-8000-0000000014c2";
    harness = await folderHarness("folder-missing-tags-line", {
      items: {
        "core.note": [
          {
            item: { id: versioned, properties: { title: "V", body: "v\n" } },
            tags: ["a"],
          },
          {
            item: { id: lineless, properties: { title: "L", body: "l\n" } },
            tags: ["a"],
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    writeFileSync(
      join(harness.dir, "V.md"),
      read(harness, "V.md").replace("tags:\n  - a\n", ""),
    );
    writeFileSync(
      join(harness.dir, "L.md"),
      read(harness, "L.md")
        .replace("tags:\n  - a\n", "")
        .replace(/^marfa_version: \d+\n/m, "")
        .replace("l\n", "edited\n"),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      sentTags(harness),
      "a versioned file's tags line taken out left the tag, or a file with no version line took one away",
    ).toEqual([`remove ${versioned} a`]);
  });
});
