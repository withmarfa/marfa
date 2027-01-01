import { afterEach, describe, expect, it } from "vitest";
import { refusal } from "../../device/marfa-answers.js";
import { folderHarness, type FolderHarness } from "./harness.js";
import {
  EdgeDoor,
  edit,
  idIn,
  put,
  read,
  scriptFolderWrites,
} from "./folders.shared.js";

let harness: FolderHarness | undefined;

afterEach(async () => {
  await harness?.stop();
  harness = undefined;
});

function head(edges: EdgeDoor): number {
  return Number(edges.head());
}

async function twoNotes(
  label: string,
  logHead: (edges: EdgeDoor) => number | undefined,
) {
  const edges = new EdgeDoor();
  harness = await folderHarness(label, { events: [edges.stream()] });
  scriptFolderWrites(harness, { edges });
  const made = harness;
  put(made, "Source.md", "source\n");
  put(made, "Target.md", "target\n");
  expect((await made.folder.push()).ok).toBe(true);
  const target = idIn(made, "Target.md") ?? "";
  edges.placing = (edge) => {
    if (edge.edge_type !== "about" && edge.edge_type !== "references") {
      return undefined;
    }
    const named = logHead(edges);
    return refusal(400, "edge_constraint_violation", "Not this edge", {
      to_id: edge.to_id,
      edge_type: edge.edge_type,
      constraint: "cardinality",
      ...(named === undefined ? {} : { log_head: String(named) }),
    });
  };
  return { made, edges, source: idIn(made, "Source.md") ?? "", target };
}

async function flagOf(made: FolderHarness, path: string) {
  const status = await made.folder.status();
  expect(status.ok, JSON.stringify(status)).toBe(true);
  return (status.ok ? status.value.files : []).find(
    (file) => file.path === path,
  )?.flag;
}

async function refusedCreates(made: FolderHarness) {
  const queued = await made.folder.device().queue();
  expect(queued.ok, JSON.stringify(queued)).toBe(true);
  return (queued.ok ? queued.value : []).filter(
    (write) => write.kind === "create_edge" && write.verdict === "refused",
  );
}

async function refusedLine(
  label: string,
  logHead: (edges: EdgeDoor) => number | undefined,
) {
  const made = await twoNotes(label, logHead);
  edit(
    made.made,
    "Source.md",
    /marfa_id:/,
    `about: "[[${made.target}]]"\nmarfa_id:`,
  );
  expect((await made.made.folder.push()).ok).toBe(true);
  expect(await flagOf(made.made, "Source.md")).toBe("refused");
  return made;
}

describe("a folder's refused edge line", () => {
  it("clears once the copy takes its edge from an event after the refusal's log head, and leaves the file as it was", async () => {
    const { made, edges, source, target } = await refusedLine(
      "folder-refused-line-met",
      head,
    );
    const text = read(made, "Source.md");
    edges.placing = undefined;
    edges.create({
      id: "01a00000-0000-7000-8000-0000000e0101",
      from_id: source,
      to_id: target,
      edge_type: "about",
    });

    expect((await made.folder.push()).ok).toBe(true);
    expect(await flagOf(made, "Source.md")).toBeUndefined();
    expect(read(made, "Source.md")).toBe(text);
    expect((await made.folder.push()).ok).toBe(true);
    expect(await refusedCreates(made), "the refused create leaves").toEqual([]);
    expect(read(made, "Source.md")).toBe(text);
  });

  it("stays for an edge event at or before the refusal's log head, and for a refusal that named no log head", async () => {
    // The witness is the test above: the same edge, made by an event after the log head, clears the line.
    const rounds: Array<[string, (edges: EdgeDoor) => number | undefined]> = [
      ["folder-refused-line-at-head", (edges) => head(edges) + 100],
      ["folder-refused-line-no-head", () => undefined],
    ];
    for (const [label, logHead] of rounds) {
      const { made, edges, source, target } = await refusedLine(label, logHead);
      edges.placing = undefined;
      edges.create({
        id: "01a00000-0000-7000-8000-0000000e0102",
        from_id: source,
        to_id: target,
        edge_type: "about",
      });
      expect((await made.folder.push()).ok).toBe(true);
      const held = await made.folder.device().edgesFrom(source);
      expect(
        held.ok && held.value.filter((edge) => edge.edge_type === "about"),
        `the witness: the copy took the edge (${label})`,
      ).toMatchObject([{ to_id: target }]);
      expect(await flagOf(made, "Source.md"), label).toBe("refused");
      await harness?.stop();
      harness = undefined;
    }
  });
});

describe("a refused body link", () => {
  it("leaves its file in step once the copy takes its edge, made before the refusal, unless the file's frontmatter names the item too", async () => {
    for (const [label, front, flag] of [
      ["folder-refused-link-made", "", undefined],
      [
        "folder-refused-link-line-made",
        '---\nreferences: "[[Target]]"\n---\n',
        "refused",
      ],
    ] as const) {
      const { made, edges, source, target } = await twoNotes(
        label,
        (edges) => head(edges) + 100,
      );
      put(made, "Source.md", `${front}see [[Target]]\n`);
      expect((await made.folder.push()).ok).toBe(true);
      expect(await flagOf(made, "Source.md"), `the witness: ${label}`).toBe(
        "refused",
      );

      edges.placing = undefined;
      edges.create({
        id: "01a00000-0000-7000-8000-0000000e0104",
        from_id: source,
        to_id: target,
        edge_type: "references",
      });
      expect((await made.folder.push()).ok).toBe(true);
      expect(await flagOf(made, "Source.md"), label).toBe(flag);
      await harness?.stop();
      harness = undefined;
    }
  });

  it("answers its target once the copy takes its edge from an event after the refusal's log head", async () => {
    const { made, edges, target } = await twoNotes(
      "folder-refused-link-met",
      head,
    );
    const device = made.folder.device();
    const written = await device.create({
      type: "core.note",
      properties: { title: "Linking", body: `see [[${target}]]` },
    });
    expect(written.ok, JSON.stringify(written)).toBe(true);
    const host = written.ok ? (written.value.item_id ?? "") : "";
    expect((await made.folder.push()).ok).toBe(true);
    expect((await made.folder.push()).ok).toBe(true);
    const refused = await device.bodyLinks(host);
    expect(
      refused.ok && refused.value.links.map((link) => link.target),
      "the witness: the link is refused",
    ).toMatchObject([{ state: "refused" }]);

    edges.placing = undefined;
    edges.create({
      id: "01a00000-0000-7000-8000-0000000e0103",
      from_id: host,
      to_id: target,
      edge_type: "references",
    });
    expect((await made.folder.push()).ok).toBe(true);
    const met = await device.bodyLinks(host);
    expect(met.ok && met.value.links.map((link) => link.target)).toEqual([
      { state: "item", id: target },
    ]);
  });
});
