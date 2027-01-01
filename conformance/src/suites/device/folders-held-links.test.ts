import { afterEach, describe, expect, it } from "vitest";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import {
  copyItemEvent,
  copyReplay,
  edgeEvent,
  refusal,
  wireEdge,
  wireItem,
  type WireEdgeOptions,
  type WireItemOptions,
} from "../../device/marfa-answers.js";
import type { FolderDoor } from "../../device/folder-door.js";
import type { Answer, SseFrame } from "../../device/scripted-server.js";
import { folderHarness, type FolderHarness } from "./harness.js";
import {
  EdgeDoor,
  lastReport,
  scriptFolderWrites,
  sentCreates,
  sentEdgeWrites,
} from "./folders.shared.js";

let folder: FolderHarness | undefined;
afterEach(async () => {
  await folder?.stop();
  folder = undefined;
});

const id = (n: number) =>
  `01a00000-0000-7000-8000-${String(n).padStart(12, "0")}`;
const note = (n: number, title: string): WireItemOptions => ({
  id: id(n),
  properties: { title, body: `${title}\n` },
});
const text = (name: string) => readFileSync(join(folder!.dir, name), "utf8");
const put = (name: string, text: string) => {
  mkdirSync(join(folder!.dir, name, ".."), { recursive: true });
  writeFileSync(join(folder!.dir, name), text);
};

async function seed(
  items: WireItemOptions[] = [],
  lookup?: (name: string) => Answer | undefined,
) {
  const rows: Record<string, { item: WireItemOptions }[]> = {
    "core.note": items.map((item) => ({ item })),
  };
  const frames: SseFrame[] = [];
  folder = await folderHarness("held-links", {
    items: rows,
    edges: { "parent-of": [], "attached-to": [] },
    lookup,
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
  const door = new EdgeDoor();
  let itemDoor: FolderDoor | undefined;
  scriptFolderWrites(folder, {
    edges: door,
    door: (made) => {
      itemDoor = made;
    },
  });
  const elsewhere = (
    item: WireItemOptions,
    event:
      "item.created" | "item.updated" | "item.state_changed" | "item.trashed",
  ) => {
    if (event === "item.created") rows["core.note"]!.push({ item });
    frames.push(
      copyItemEvent(String(frames.length + 2), event, wireItem(item)),
    );
  };
  const edgeElsewhere = (
    event: "edge.created" | "edge.deleted",
    edge: WireEdgeOptions,
  ) => {
    if (event === "edge.created") door.hold(edge);
    else door.edges.delete(edge.id);
    frames.push(edgeEvent(String(frames.length + 2), event, wireEdge(edge)));
  };
  return { elsewhere, edgeElsewhere, door, itemDoor: itemDoor! };
}

async function push() {
  const result = await folder!.folder.push();
  expect(result.ok, JSON.stringify(result)).toBe(true);
  if (!result.ok) throw new Error(result.refusal.raw);
  return result.value.scan;
}

async function fileAt(path: string) {
  const status = await folder!.folder.status();
  if (!status.ok) throw new Error(status.refusal.raw);
  const found = status.value.files.find((file) => file.path === path);
  expect(found, `${path} is not in the folder's status`).toBeDefined();
  return found!;
}

function created(title: string): string {
  const sent = sentCreates(folder!).find(
    (create) => (create.properties as Record<string, unknown>).title === title,
  );
  expect(sent, `no item titled ${title} was created`).toBeDefined();
  return String(sent!.id);
}

function edges(): string[] {
  return sentEdgeWrites(folder!)
    .filter((write) => write.startsWith("create "))
    .sort();
}

function linked(door: EdgeDoor): string[] {
  return [...door.edges.values()]
    .filter((edge) => edge.edge_type === "references")
    .map((edge) => edge.to_id);
}

function lookups(): number {
  return titleCalls().length;
}

function titleCalls(): string[][] {
  return folder!.server.requests
    .filter((request) => request.pathname === "/items/titles")
    .map((request) => (JSON.parse(request.body) as { names: string[] }).names);
}

async function twoPasses(first: "A.md" | "B.md", then: "A.md" | "B.md") {
  await seed();
  const text = {
    "A.md": "See [[B]].\n",
    "B.md": '---\nchild-of: "[[A]]"\n---\nB\n',
  };
  put(first, text[first]);
  const held = await push();
  expect(held.created, "a document was held back for its link").toBe(1);
  expect(held.flagged.map((file) => [file.path, file.flag])).toEqual([
    [first, "edges"],
  ]);

  put(then, text[then]);
  const resolved = await push();
  expect(resolved.created).toBe(1);
  expect(resolved.flagged).toEqual([]);
  const [a, b] = [created("A"), created("B")];
  expect(edges()).toEqual(
    [`create ${a} parent-of ${b}`, `create ${a} references ${b}`].sort(),
  );
  for (const path of ["A.md", "B.md"]) {
    expect((await fileAt(path)).status, path).not.toBe("held");
  }
}

describe("links held until their target exists", () => {
  it("resolves a body link once its target is created on this machine, and asks nothing while the folder is quiet", async () => {
    await seed();
    put("Ticket.md", "See [[Decision]].\n");
    const first = await push();
    expect(first.created).toBe(1);
    expect(first.flagged.map((file) => [file.path, file.flag])).toEqual([
      ["Ticket.md", "edges"],
    ]);
    expect(first.flagged[0]?.reason).toContain("matches no item");
    expect(await fileAt("Ticket.md")).toMatchObject({
      status: "in_step",
      flag: "edges",
    });
    expect(lastReport(folder!).problems).toEqual([]);

    // The witness: the first push asked the server for the name.
    const asked = lookups();
    expect(asked).toBeGreaterThan(0);
    // The push after the first takes in what the first sent; from then on the folder is quiet.
    await push();
    const settled = lookups();
    for (let pass = 0; pass < 3; pass++) await push();
    expect(lookups(), "a quiet folder asked for the held name again").toBe(
      settled,
    );
    expect(edges()).toEqual([]);
    expect((await fileAt("Ticket.md")).reason).toContain("matches no item");

    put("Decision.md", "The decision.\n");
    const second = await push();
    expect(second.created).toBe(1);
    expect(second.flagged).toEqual([]);
    expect(edges()).toEqual([
      `create ${created("Ticket")} references ${created("Decision")}`,
    ]);
    const ticket = await fileAt("Ticket.md");
    expect(ticket.status).not.toBe("held");
    expect(ticket.flag).toBeUndefined();
  });

  it("writes an edit made elsewhere into a note whose link names no item, and looks the links of the new text up at the next push", async () => {
    const { elsewhere } = await seed();
    put("Ticket.md", "See [[Decision]].\n");
    const said = await folder!.folder
      .device()
      .rootText(["folders", "push", folder!.dir]);
    expect(said.ok && said.value).toContain(
      "1 with a link that isn't connected, the text sent",
    );
    expect(said.ok && said.value).not.toContain("held, not sent");
    const ticket = created("Ticket");
    const edited = (version: number, body: string) =>
      elsewhere(
        { id: ticket, version, properties: { title: "Ticket", body } },
        "item.updated",
      );

    edited(2, "See [[Decision]] and [[Plan]].\n");
    await push();
    expect(text("Ticket.md")).toContain("See [[Decision]] and [[Plan]].\n");
    const waiting = await fileAt("Ticket.md");
    expect(waiting).toMatchObject({ status: "in_step", flag: "edges" });
    for (const name of ["Decision", "Plan"]) {
      expect(waiting.reason).toContain(
        `[[${name}]] in its body is looked up once the server can be asked`,
      );
    }

    await push();
    expect(titleCalls().at(-1)).toEqual(["Decision", "Plan"]);
    const asked = await fileAt("Ticket.md");
    expect(asked).toMatchObject({ status: "in_step", flag: "edges" });
    expect(asked.reason).toContain("[[Plan]] in its body matches no item");

    edited(3, "Nothing linked.\n");
    await push();
    expect(text("Ticket.md")).toContain("Nothing linked.\n");
    const clear = await fileAt("Ticket.md");
    expect(clear.status).toBe("in_step");
    expect(clear.flag).toBeUndefined();
  });

  it("writes nothing over a note whose own edge line names no item, and counts it as a held file until its line is taken out", async () => {
    const { elsewhere } = await seed();
    const own = '---\nabout: "[[Decision]]"\n---\nmine\n';
    put("Ticket.md", own);
    await push();
    elsewhere(
      {
        id: created("Ticket"),
        version: 2,
        properties: { title: "Ticket", body: "theirs\n" },
      },
      "item.updated",
    );
    await push();
    expect(text("Ticket.md")).toBe(own);
    const held = await fileAt("Ticket.md");
    expect(held).toMatchObject({ status: "held", flag: "edges" });
    expect(held.reason).toContain(
      "[[Decision]] in its about line matches no item",
    );
    expect(lastReport(folder!).problems).toEqual([
      { code: "held_file", count: 1 },
    ]);

    // The witness: the same change arrives once the line is gone.
    put("Ticket.md", "mine\n");
    await push();
    expect(text("Ticket.md")).toContain("theirs\n");
  });

  it("writes nothing over a note whose link or edge line was taken out, until its other link names an item", async () => {
    for (const [own, shown, version] of [
      ["See [[Decision]] and [[Plan]].\n", "[[Decision]] and ", 3],
      [
        '---\nreferences: "[[Decision]]"\n---\nSee [[Plan]].\n',
        'references: "[[Decision]]"\n',
        2,
      ],
    ] as const) {
      const { elsewhere, door } = await seed();
      put("Decision.md", "The decision.\n");
      put("Ticket.md", own);
      await push();
      expect(text("Ticket.md"), "the witness").toContain(shown);
      put("Ticket.md", text("Ticket.md").replace(shown, ""));
      await push();
      elsewhere(
        {
          id: created("Ticket"),
          version,
          properties: { title: "Ticket", body: "See [[Plan]] soon.\n" },
        },
        "item.updated",
      );
      await push();
      expect(text("Ticket.md")).not.toContain("soon");
      expect(text("Ticket.md")).not.toContain("Decision");
      expect(linked(door)).toEqual([created("Decision")]);
      const held = await fileAt("Ticket.md");
      expect(held).toMatchObject({ status: "held", flag: "edges" });
      expect(held.reason).toContain("[[Plan]] in its body matches no item");
      expect(held.reason).toContain("the link to “Decision” was taken out");

      put("Plan.md", "The plan.\n");
      await push();
      await push();
      expect(linked(door)).toEqual([created("Plan")]);
      expect(text("Ticket.md")).toContain("See [[Plan]] soon.\n");
      expect(text("Ticket.md")).not.toContain("Decision");
      expect((await fileAt("Ticket.md")).flag).toBeUndefined();
      await folder!.stop();
      folder = undefined;
    }
  });

  it("keeps the edge of a link that an edit made elsewhere took out, as a line of the file", async () => {
    const { elsewhere, door } = await seed();
    put("Decision.md", "The decision.\n");
    put("Ticket.md", "See [[Decision]] and [[Plan]].\n");
    await push();
    elsewhere(
      {
        id: created("Ticket"),
        version: 2,
        properties: { title: "Ticket", body: "See [[Plan]].\n" },
      },
      "item.updated",
    );
    await push();
    expect(text("Ticket.md")).toContain("\nSee [[Plan]].\n");
    expect(text("Ticket.md")).toContain('references: ["[[Decision]]"]\n');

    put("Plan.md", "The plan.\n");
    await push();
    await push();
    expect(linked(door).sort()).toEqual(
      [created("Decision"), created("Plan")].sort(),
    );
  });

  it("leaves a link removed elsewhere removed while another link of the note names no item", async () => {
    const { edgeElsewhere, door } = await seed();
    put("Real.md", "Real.\n");
    put("Ticket.md", '---\nabout: "[[Real]]"\n---\nSee [[Plan]].\n');
    await push();
    await push();
    expect(edges()).toEqual([
      `create ${created("Ticket")} about ${created("Real")}`,
    ]);

    const removed = [...door.edges.values()].find(
      (edge) => edge.edge_type === "about",
    );
    expect(removed, "the witness").toBeDefined();
    edgeElsewhere("edge.deleted", removed!);
    // A watch hears of the removal before the scan that reads the file, as here.
    const heard = await folder!.folder.device().catchUp();
    expect(heard.ok, JSON.stringify(heard)).toBe(true);
    await push();
    expect(text("Ticket.md")).not.toContain("about:");

    put("Plan.md", "The plan.\n");
    await push();
    await push();
    expect(edges()).toEqual([
      `create ${created("Ticket")} about ${created("Real")}`,
      `create ${created("Ticket")} references ${created("Plan")}`,
    ]);
    expect((await fileAt("Ticket.md")).flag).toBeUndefined();
  });

  it("names a note by its new title in the edge lines of other notes after one push, also where the two name each other", async () => {
    const { elsewhere } = await seed();
    put("Plan.md", "The plan.\n");
    put("Goal.md", "The goal.\n");
    await push();
    put("Plan.md", `---\nabout: "[[Goal]]"\n${text("Plan.md").slice(4)}`);
    put("Goal.md", `---\nabout: "[[Plan]]"\n${text("Goal.md").slice(4)}`);
    put("Ticket.md", '---\nabout: "[[Plan]]"\n---\nbody\n');
    await push();
    for (const [title, to] of [
      ["Plan", "Roadmap"],
      ["Goal", "Aim"],
    ] as const) {
      elsewhere(
        {
          id: created(title),
          version: 2,
          properties: { title: to, body: `The ${title.toLowerCase()}.\n` },
        },
        "item.updated",
      );
    }
    await push();
    expect(text("Roadmap.md")).toMatch(/about: .*\[\[Aim\]\]/);
    expect(text("Aim.md")).toMatch(/about: .*\[\[Roadmap\]\]/);
    expect(text("Ticket.md")).toMatch(/about: .*\[\[Roadmap\]\]/);
  });

  it("keeps the edge of a line left as it was while its item is renamed and another note takes the name", async () => {
    const { door } = await seed();
    put("Plan.md", "The plan.\n");
    put("Ticket.md", '---\nabout: "[[Plan]]"\n---\nbody\n');
    await push();
    await push();
    renameSync(join(folder!.dir, "Plan.md"), join(folder!.dir, "Roadmap.md"));
    put("Plan.md", "Another plan.\n");
    put("Ticket.md", `${text("Ticket.md")}more\n`);
    const scanned = await push();
    expect(scanned).toMatchObject({ created: 1, renamed: 1, flagged: [] });
    const about = () =>
      [...door.edges.values()]
        .filter((edge) => edge.edge_type === "about")
        .map((edge) => edge.to_id);
    expect(about()).toEqual([created("Plan")]);
    await push();
    expect(text("Ticket.md")).toMatch(/about: .*\[\[Roadmap\]\]/);

    // The witness: the same name in a line that the person changed is the newcomer's.
    put(
      "Ticket.md",
      text("Ticket.md").replace(/about: .*\n/, 'about: "[[Plan]]"\n'),
    );
    await push();
    expect(about()).toHaveLength(1);
    expect(about()).not.toEqual([created("Plan")]);
  });

  it("resolves a link once its target, created on another device, is pulled in", async () => {
    const { elsewhere } = await seed();
    put("Ticket.md", '---\nabout: "[[Remote]]"\n---\nbody\n');
    const first = await push();
    expect(first.flagged.map((file) => file.flag)).toEqual(["edges"]);
    expect(first.flagged[0]?.reason).toContain("matches no item");

    elsewhere(note(1, "Remote"), "item.created");
    await push();
    const resolved = await push();
    expect(resolved.flagged).toEqual([]);
    expect(edges()).toEqual([`create ${created("Ticket")} about ${id(1)}`]);
    expect((await fileAt("Ticket.md")).status).not.toBe("held");
  });

  it("creates and links two new documents that link each other in one pass", async () => {
    await seed();
    put("A.md", "See [[B]].\n");
    put("B.md", '---\nchild-of: "[[A]]"\n---\nB\n');
    const report = await push();
    expect(report.created).toBe(2);
    expect(report.flagged).toEqual([]);
    const [a, b] = [created("A"), created("B")];
    expect(edges()).toEqual(
      [`create ${a} parent-of ${b}`, `create ${a} references ${b}`].sort(),
    );
  });

  it("creates and links two documents that link each other, A.md written a pass before B.md", async () => {
    await twoPasses("A.md", "B.md");
  });

  it("creates and links two documents that link each other, B.md written a pass before A.md", async () => {
    await twoPasses("B.md", "A.md");
  });

  it("never guesses between two items of one name, and resolves once one goes to the bin", async () => {
    const one = note(1, "Same");
    const { elsewhere } = await seed([one, note(2, "Same")]);
    put("Ticket.md", "See [[Same]].\n");
    const first = await push();
    expect(first.flagged.map((file) => file.flag)).toEqual(["edges"]);
    expect(first.flagged[0]?.reason).toContain("more than one item");

    await push();
    const asked = lookups();
    put("Other.md", "other\n");
    await push();
    expect(
      lookups(),
      "a name the copy holds twice was asked of the server",
    ).toBe(asked);
    expect(titleCalls().flat()).not.toContain("Same");
    expect(edges()).toEqual([]);
    expect((await fileAt("Ticket.md")).reason).toContain("more than one item");

    one.state = "trashed";
    elsewhere({ ...one, version: 2 }, "item.trashed");
    await push();
    await push();
    expect(edges()).toEqual([
      `create ${created("Ticket")} references ${id(2)}`,
    ]);
    expect((await fileAt("Ticket.md")).status).not.toBe("held");
    expect(
      titleCalls().flat(),
      "the name was not asked once the copy held it once",
    ).toContain("Same");
  });

  it("asks the server for the names of a scan in calls of 200, each distinct name once", async () => {
    await seed();
    const names = Array.from(
      { length: 450 },
      (_, n) => `Absent ${String(n).padStart(3, "0")}`,
    );
    const links = (from: number, to: number) =>
      `${names
        .slice(from, to)
        .map((name) => `[[${name}]]`)
        .join(" ")}\n`;
    // 150 names are linked from both files.
    put("A.md", links(0, 300));
    put("B.md", links(150, 450));
    const first = await push();
    expect(first.created).toBe(2);
    const calls = titleCalls();
    expect(calls.map((call) => call.length)).toEqual([200, 200, 50]);
    expect([...calls.flat()].sort()).toEqual([...names].sort());
    expect(
      folder!.server.requests.filter(
        (request) =>
          request.pathname === "/items" &&
          (request.query.get("filter") ?? "").includes(" contains "),
      ),
      "a name was looked up with a listing, one request for each",
    ).toEqual([]);
  });

  it("leaves a name the copy holds under two items out of the lookup, and asks the rest", async () => {
    await seed([note(1, "Twin"), note(2, "Twin")]);
    put("Ticket.md", "See [[Twin]] and [[Absent]].\n");
    const first = await push();
    expect(first.flagged[0]?.reason).toContain("more than one item");
    expect(titleCalls().flat()).toEqual(["Absent"]);
  });

  it("does not ask again for a name a lookup of it alone was refused, and the file stays flagged with the refusal", async () => {
    await seed([], (name) =>
      name === "Denied"
        ? refusal(403, "forbidden", "This key may not list here")
        : undefined,
    );
    put("Ticket.md", "See [[Denied]].\n");
    const first = await push();
    expect(titleCalls()).toEqual([["Denied"]]);
    expect(first.flagged.map((file) => [file.path, file.flag])).toEqual([
      ["Ticket.md", "edges"],
    ]);
    expect(first.flagged[0]?.reason).toContain(
      "[[Denied]] in its body could not be looked up (forbidden",
    );
    expect(first.lookup_refused).toBeNull();

    // The witness that the copy changed: a new note is made, and its name
    // is no lookup the held file makes.
    put("Decision.md", "The decision.\n");
    const second = await push();
    expect(second.created).toBe(1);
    const ticket = await fileAt("Ticket.md");
    expect(ticket.status).toBe("in_step");
    expect(ticket.reason).toContain(
      "[[Denied]] in its body could not be looked up",
    );
    expect(titleCalls(), "the refused name was asked again").toEqual([
      ["Denied"],
    ]);
  });

  it("holds the links a server without the title lookup left waiting, says so once, and resolves them once it has one, the files unedited", async () => {
    let upgraded = false;
    await seed([note(1, "Target")], () =>
      upgraded ? undefined : refusal(404, "not_found", "Not found"),
    );
    put("Ticket.md", "See [[Target]] and [[Decision]].\n");
    put("Decision.md", "The decision.\n");
    const old = await push();
    expect(old.created).toBe(2);
    expect(lookups(), "the old server was asked more than once").toBe(1);
    expect(old.flagged.map((file) => [file.path, file.flag])).toEqual([
      ["Ticket.md", "edges"],
    ]);
    const reason = old.flagged[0]?.reason ?? "";
    expect(reason).toContain(
      "[[Target]] in its body is looked up once the server can be asked",
    );
    expect(reason).toContain(
      "[[Decision]] in its body is looked up once the server can be asked",
    );
    expect(reason, "each file was told the server's refusal").not.toContain(
      "not_found",
    );
    expect(old.lookup_refused).toContain("no title lookup");
    expect(edges()).toEqual([]);

    upgraded = true;
    const now = await push();
    expect(now.flagged).toEqual([]);
    expect(now.lookup_refused).toBeNull();
    expect(edges()).toEqual(
      [
        `create ${created("Ticket")} references ${id(1)}`,
        `create ${created("Ticket")} references ${created("Decision")}`,
      ].sort(),
    );
    expect((await fileAt("Ticket.md")).status).not.toBe("held");
  });

  it("holds the one link a server without the title lookup refused, as the call's refusal and not the name's", async () => {
    let upgraded = false;
    await seed([note(1, "Target")], () =>
      upgraded ? undefined : refusal(404, "not_found", "Not found"),
    );
    put("Ticket.md", "See [[Target]].\n");
    const old = await push();
    expect(titleCalls()).toEqual([["Target"]]);
    expect(old.flagged.map((file) => [file.path, file.flag])).toEqual([
      ["Ticket.md", "edges"],
    ]);
    const reason = old.flagged[0]?.reason ?? "";
    expect(reason).toContain(
      "[[Target]] in its body is looked up once the server can be asked",
    );
    expect(
      reason,
      "the name was flagged with the server's refusal",
    ).not.toContain("could not be looked up");
    expect(old.lookup_refused).toContain("no title lookup");

    upgraded = true;
    const now = await push();
    expect(now.flagged).toEqual([]);
    expect(now.lookup_refused).toBeNull();
    expect(edges()).toEqual([
      `create ${created("Ticket")} references ${id(1)}`,
    ]);
  });

  it("holds a link as waiting while the server is out of reach, and resolves it once it answers", async () => {
    await seed([note(1, "Target")]);
    await folder!.server.offline();
    put("Ticket.md", "See [[Target]].\n");
    const offline = await push();
    await folder!.server.online();
    expect(offline.flagged.map((file) => file.flag)).toEqual(["edges"]);
    expect(offline.flagged[0]?.reason).toContain(
      "once the server can be asked",
    );
    expect((await fileAt("Ticket.md")).reason).toContain(
      "once the server can be asked",
    );
    expect(edges()).toEqual([]);

    expect((await push()).flagged).toEqual([]);
    expect(edges()).toEqual([
      `create ${created("Ticket")} references ${id(1)}`,
    ]);
    expect((await fileAt("Ticket.md")).status).not.toBe("held");
  });
});

describe("a held file the person deletes", () => {
  const ticket = note(10, "Ticket");
  const parent = note(12, "Parent");
  const path = () => join(folder!.dir, "Ticket.md");

  async function deletedHeldTicket() {
    const seeded = await seed([ticket]);
    await push();
    const text = readFileSync(path(), "utf8");
    expect(text.startsWith("---\n"), text).toBe(true);
    writeFileSync(
      path(),
      text.replace(/^---\n/, '---\nchild-of: "[[Missing]]"\n'),
    );
    const held = await push();
    expect(held.flagged.map((file) => [file.path, file.flag])).toEqual([
      ["Ticket.md", "edges"],
    ]);
    expect(held.flagged[0]?.reason).toContain("matches no item");
    rmSync(path());
    const scanned = await folder!.folder.scan();
    expect(scanned.ok && scanned.value.missing).toBe(1);
    return seeded;
  }

  async function deletesQueued(): Promise<string[]> {
    const queued = await folder!.folder.device().queue();
    expect(queued.ok).toBe(true);
    if (!queued.ok) return [];
    return queued.value
      .filter((row) => row.kind === "delete_item")
      .map((row) => String(row.item_id));
  }

  async function sweptUnwritten() {
    const pulled = await folder!.folder.pull();
    expect(pulled.ok).toBe(true);
    if (!pulled.ok) return;
    expect(
      pulled.value.revived,
      "the person's delete was written back as a change made elsewhere",
    ).toBe(0);
    expect(existsSync(path())).toBe(false);
    await new Promise((resolve) => setTimeout(resolve, 6_000));
    const swept = await folder!.folder.scan();
    expect(swept.ok && swept.value.deleted).toBe(1);
  }

  it("trashes the item of a deleted file held for a parent no item is named for", async () => {
    await deletedHeldTicket();
    await sweptUnwritten();
    expect(
      await deletesQueued(),
      "the person's delete was never sent, and the file's absence stands on every pass",
    ).toEqual([ticket.id]);
  });

  it("trashes the item of a deleted held file once an item of the held name appears", async () => {
    const { elsewhere } = await deletedHeldTicket();
    elsewhere(note(11, "Missing"), "item.created");
    const caught = await folder!.folder.device().catchUp();
    expect(caught.ok && caught.value.applied).toBe(1);
    await sweptUnwritten();
    // The witness that the pull took the new item in.
    expect(existsSync(join(folder!.dir, "Missing.md"))).toBe(true);
    expect(await deletesQueued()).toEqual([ticket.id]);
  });

  it("writes back a deleted held file when another device changes its item inside the grace", async () => {
    const { elsewhere } = await deletedHeldTicket();
    elsewhere(
      {
        ...ticket,
        version: 5,
        properties: { title: "Ticket", body: "Their edit\n" },
      },
      "item.updated",
    );
    const caught = await folder!.folder.device().catchUp();
    expect(caught.ok && caught.value.applied).toBe(1);
    const pulled = await folder!.folder.pull();
    expect(pulled.ok && pulled.value.revived).toBe(1);
    expect(readFileSync(path(), "utf8")).toContain("Their edit");

    await new Promise((resolve) => setTimeout(resolve, 6_000));
    const swept = await folder!.folder.scan();
    expect(swept.ok && swept.value.deleted).toBe(0);
    expect(
      await deletesQueued(),
      "a delete was sent for an item changed elsewhere after the person deleted its file",
    ).toEqual([]);
  });

  async function deletedHeldLine(line: "child-of" | "about") {
    const seeded = await seed([ticket, parent]);
    await push();
    const text = readFileSync(path(), "utf8");
    writeFileSync(
      path(),
      text.replace(/^---\n/, `---\n${line}: "[[Parent]]"\n`),
    );
    expect((await push()).flagged).toEqual([]);
    expect(edges()).toHaveLength(1);
    const shown = new RegExp(`^${line}: .*\n`, "m");
    const linked = readFileSync(path(), "utf8");
    expect(linked).toMatch(shown);
    writeFileSync(
      path(),
      linked.replace(shown, `${line}: ["[[Parent]]", "[[Missing]]"]\n`),
    );
    const held = await push();
    expect(held.flagged.map((file) => [file.path, file.flag])).toEqual([
      ["Ticket.md", "edges"],
    ]);
    expect(held.flagged[0]?.reason).toContain("matches no item");
    rmSync(path());
    const scanned = await folder!.folder.scan();
    expect(scanned.ok && scanned.value.missing).toBe(1);
    return seeded;
  }

  async function writtenBack(): Promise<string> {
    const caught = await folder!.folder.device().catchUp();
    expect(caught.ok && caught.value.applied).toBe(1);
    const pulled = await folder!.folder.pull();
    expect(
      pulled.ok && pulled.value.revived,
      "the change another device made did not bring the file back",
    ).toBe(1);
    const text = readFileSync(path(), "utf8");
    await new Promise((resolve) => setTimeout(resolve, 6_000));
    const swept = await folder!.folder.scan();
    expect(swept.ok && swept.value.deleted).toBe(0);
    expect(await deletesQueued()).toEqual([]);
    return text;
  }

  it("writes back a deleted held file when another device removes an edge its held line made", async () => {
    const { edgeElsewhere, door } = await deletedHeldLine("child-of");
    const edge = [...door.edges.values()].find(
      (held) => held.edge_type === "parent-of" && held.to_id === ticket.id,
    );
    expect(edge, "the server holds the line's edge").toBeDefined();
    edgeElsewhere("edge.deleted", edge!);
    expect(await writtenBack()).not.toContain("[[Parent]]");
  });

  it("writes back a deleted held file when another device adds an edge to its held line", async () => {
    const { elsewhere, edgeElsewhere } = await deletedHeldLine("about");
    elsewhere(note(13, "Other"), "item.created");
    const caught = await folder!.folder.device().catchUp();
    expect(caught.ok && caught.value.applied).toBe(1);
    edgeElsewhere("edge.created", {
      id: id(14),
      from_id: ticket.id,
      to_id: id(13),
      edge_type: "about",
    });
    expect(await writtenBack()).toContain("[[Other]]");
  });

  async function deletedRefusedTicket() {
    const seeded = await seed([ticket]);
    await push();
    const own = seeded.itemDoor.update.bind(seeded.itemDoor);
    seeded.itemDoor.update = (item, sent, options) =>
      item === ticket.id
        ? refusal(422, "validation_error", "Not a body this server takes")
        : own(item, sent, options);
    writeFileSync(path(), `${readFileSync(path(), "utf8")}Their own edit.\n`);
    await push();
    const refused = await fileAt("Ticket.md");
    expect(refused.flag, JSON.stringify(refused)).toBe("refused");
    const text = readFileSync(path(), "utf8");
    expect(text).toContain("Their own edit.");
    const version = Number(/^marfa_version: (\d+)$/m.exec(text)?.[1]);
    expect(version, text).toBeGreaterThan(0);
    rmSync(path());
    const scanned = await folder!.folder.scan();
    expect(scanned.ok && scanned.value.missing).toBe(1);
    return { ...seeded, version };
  }

  it("trashes the item of a deleted file whose edit the server refused", async () => {
    await deletedRefusedTicket();
    await sweptUnwritten();
    expect(await deletesQueued()).toEqual([ticket.id]);
  });

  it("writes back a deleted file whose edit the server refused when another device archives its item", async () => {
    const { elsewhere, version } = await deletedRefusedTicket();
    elsewhere({ ...ticket, version, state: "archived" }, "item.state_changed");
    const caught = await folder!.folder.device().catchUp();
    expect(caught.ok && caught.value.applied).toBe(1);
    const pulled = await folder!.folder.pull();
    expect(pulled.ok && pulled.value.revived).toBe(1);
    const text = readFileSync(path(), "utf8");
    expect(text).toContain("state: archived");
    expect(text).toMatch(new RegExp(`^marfa_version: ${version}$`, "m"));
    expect(await deletesQueued()).toEqual([]);
  });
});
