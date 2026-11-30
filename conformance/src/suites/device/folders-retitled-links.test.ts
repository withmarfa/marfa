import { afterEach, describe, expect, it } from "vitest";
import { existsSync, renameSync } from "node:fs";
import { join } from "node:path";
import { refusal } from "../../device/marfa-answers.js";
import type { FolderDoor } from "../../device/folder-door.js";
import type { RecordedRequest } from "../../device/scripted-server.js";
import type { DoorItem } from "../../device/folder-door.js";
import {
  KEY,
  folderHarness,
  scriptFolderItem,
  type FolderHarness,
  type FolderItem,
} from "./harness.js";
import {
  EdgeDoor,
  bodyOf,
  edit,
  frontOf,
  heldEdges,
  idIn,
  isContentWrite,
  isFormOnly,
  put,
  read,
  scriptFolderWrites,
  sentEdgeWrites,
  sentUpdates,
} from "./folders.shared.js";

// A wiki link to an item retitled since it was written is rewritten in the
// folder's file to name the item by its new title, as Obsidian does
// (`folder-documents/body-link-retitled`), once the server took the title
// (`folder-documents/body-link-retitled-waits`), never over bytes the person changed
// (`folder-documents/body-link-retitled-edit`), by id where the title names another
// item too (`folder-documents/body-link-retitled-id`), and unflagged while it waits
// (`folder-documents/body-link-retitled-unflagged`).

let harness: FolderHarness | undefined;
let second: FolderHarness | undefined;
afterEach(async () => {
  await harness?.stop();
  await second?.stop();
  harness = undefined;
  second = undefined;
});

const HOST = [
  "---",
  'about: "[[Old]]"',
  "---",
  "See [[Old]], [[Old|the plan]] and [[Old#Steps]].",
  "",
  "`[[Old]]` stays, as does ![[Old]].",
  "",
].join("\n");
const BODY = HOST.slice(HOST.indexOf("See"));
const REWRITTEN = BODY.replace(
  "See [[Old]], [[Old|the plan]] and [[Old#Steps]].",
  "See [[New]], [[New|the plan]] and [[New#Steps]].",
);

interface Linked {
  door: FolderDoor;
  edges: EdgeDoor;
  held: Map<string, DoorItem>;
  old: string;
  host: string;
}

/** A folder whose push made `Old.md` and `Host.md`, which links to it
 *  three ways in its body and once in a frontmatter line. `joining` runs
 *  before the push, so another folder can join and hear the creates; it is
 *  given a second folder item, scripted before the item doors, whose read
 *  would answer for any id. `text` is what `Host.md` holds, `HOST` unless
 *  given. */
async function linked(
  label: string,
  update?: (
    id: string,
    sent: Parameters<FolderDoor["update"]>[1],
  ) => ReturnType<FolderDoor["update"]> | undefined,
  joining?: (owner: FolderHarness, other: FolderItem) => Promise<void>,
  text = HOST,
): Promise<Linked> {
  const edges = new EdgeDoor();
  harness = await folderHarness(label, {
    items: { "core.note": [] },
    events: [edges.stream()],
  });
  const other = scriptFolderItem(harness.server, {
    query: { types: ["core.note"] },
  });
  let door: FolderDoor | undefined;
  const held = scriptFolderWrites(harness, {
    edges,
    door: (made) => {
      door = made;
      if (update === undefined) return;
      const own = made.update.bind(made);
      made.update = (id, sent, options) =>
        update(id, sent) ?? own(id, sent, options);
    },
  });
  await joining?.(harness, other);
  put(harness, "Old.md", "---\ntitle: Old\n---\nThe plan.\n\n## Steps\n");
  put(harness, "Host.md", text);
  const pushed = await harness.folder.push();
  expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
  const old = idIn(harness, "Old.md")!;
  const host = idIn(harness, "Host.md")!;
  expect(heldEdges(edges)).toEqual(
    (text === HOST
      ? [`${host} about ${old}`, `${host} references ${old}`]
      : [`${host} references ${old}`]
    ).sort(),
  );
  expect(bodyOf(harness, "Host.md")).toBe(
    text.slice(text.indexOf("---\n", 4) + 4),
  );
  return { door: door!, edges, held, old, host };
}

/** Another machine retitles `id`, and the event stream carries it. */
function retitleElsewhere(
  { door, edges, held }: Linked,
  id: string,
  title: string,
): void {
  const answer = door.update(id, {
    properties: { title },
    version: held.get(id)!.version,
  });
  expect(answer.kind === "json" && answer.status).toBe(200);
  edges.logItem("item.updated", answer);
}

/** The rewrites of `id`'s body sent, as each was conditioned. */
function rewrites(
  mac: FolderHarness,
  id: string,
): Array<{ body: unknown; version_match: unknown }> {
  return sentUpdates(mac)
    .filter((sent) => sent.id === id && sent.body.version_match !== undefined)
    .map((sent) => ({
      body: (sent.body.properties as Record<string, unknown>).body,
      version_match: sent.body.version_match,
    }));
}

/** Hears the server's log, then brings the directory to the copy, sending
 *  nothing. */
async function caughtUp(mac: FolderHarness) {
  const heard = await mac.folder.device().catchUp();
  expect(heard.ok, JSON.stringify(heard)).toBe(true);
  return mac.folder.pull();
}

/** Pushes, and expects it to send and write nothing more. A placement's
 *  form alone says how the file is written, not what its links name, and is
 *  sent at most once. */
async function settled(mac: FolderHarness): Promise<void> {
  const host = read(mac, "Host.md");
  const naming = (request: RecordedRequest): boolean =>
    isContentWrite(request) && !isFormOnly(request);
  const before = mac.server.requests.filter(naming).length;
  const pushed = await mac.folder.push();
  expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
  expect(
    mac.server.requests.filter(naming).length,
    "the folder went on writing once its links named the item again",
  ).toBe(before);
  expect(read(mac, "Host.md")).toBe(host);
  const once = mac.server.requests.filter(isContentWrite).length;
  const again = await mac.folder.push();
  expect(again.ok, JSON.stringify(again)).toBe(true);
  expect(
    mac.server.requests.filter(isContentWrite).length,
    "the folder sent a placement's form again",
  ).toBe(once);
}

describe("a body link to a retitled item", () => {
  it("names the item by its new title, its alias and heading kept, code, embeds and frontmatter lines left alone", async () => {
    const made = await linked("retitled-elsewhere");
    retitleElsewhere(made, made.old, "New");
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.pull?.relinked).toBe(1);
    expect(existsSync(join(harness!.dir, "New.md"))).toBe(true);
    expect(bodyOf(harness!, "Host.md")).toBe(REWRITTEN);
    // The line names the edge's item, which the pull renders by its title.
    expect(frontOf(harness!, "Host.md")).toContain('about: ["[[New]]"]');
    expect(frontOf(harness!, "Host.md")).not.toContain("references");
    expect(rewrites(harness!, made.host)).toEqual([
      { body: REWRITTEN, version_match: "exact" },
    ]);
    expect(made.held.get(made.host)?.properties.body).toBe(REWRITTEN);
    // The links name the same item, so no edge moves.
    expect(sentEdgeWrites(harness!).sort()).toEqual(
      [
        `create ${made.host} references ${made.old}`,
        `create ${made.host} about ${made.old}`,
      ].sort(),
    );
    await settled(harness!);
  });

  it("names the item by its new title where its file here was renamed", async () => {
    const made = await linked("retitled-here");
    renameSync(join(harness!.dir, "Old.md"), join(harness!.dir, "New.md"));
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(made.held.get(made.old)?.properties.title).toBe("New");
    expect(bodyOf(harness!, "Host.md")).toBe(REWRITTEN);
    expect(rewrites(harness!, made.host)).toHaveLength(1);
    await settled(harness!);
  });

  it("rewrites nothing for a title the server refuses", async () => {
    const made = await linked("retitled-refused", (_, sent) =>
      sent.properties?.title === "New"
        ? refusal(422, "validation_error", "Not a title this server takes")
        : undefined,
    );
    renameSync(join(harness!.dir, "Old.md"), join(harness!.dir, "New.md"));
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(made.held.get(made.old)?.properties.title).toBe("Old");
    expect(bodyOf(harness!, "Host.md")).toBe(BODY);
    expect(rewrites(harness!, made.host)).toEqual([]);
  });

  it("keeps an edit the person made and rewrites the links of what they wrote", async () => {
    const made = await linked("retitled-edited");
    retitleElsewhere(made, made.old, "New");
    put(harness!, "Host.md", `${read(harness!, "Host.md")}A thought.\n`);
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(bodyOf(harness!, "Host.md")).toBe(`${REWRITTEN}A thought.\n`);
    expect(made.held.get(made.host)?.properties.body).toBe(
      `${REWRITTEN}A thought.\n`,
    );
    await settled(harness!);
  });

  it("waits while a write of the linking document is unanswered, and rewrites it once answered", async () => {
    let unreachable = false;
    const made = await linked("retitled-unanswered", (id) =>
      unreachable && id !== undefined
        ? refusal(503, "service_unavailable", "Down for a moment")
        : undefined,
    );
    retitleElsewhere(made, made.old, "New");
    unreachable = true;
    put(harness!, "Host.md", `${read(harness!, "Host.md")}A thought.\n`);
    const waiting = await harness!.folder.push();
    expect(waiting.ok, JSON.stringify(waiting)).toBe(true);
    expect(read(harness!, "Host.md")).toContain("[[Old]], [[Old|the plan]]");
    expect(read(harness!, "Host.md")).toContain("A thought.\n");
    expect(rewrites(harness!, made.host)).toEqual([]);
    // Waiting, the link names the item still, and nothing is flagged.
    const flagged =
      waiting.ok && waiting.value.scan.flagged.map((flag) => flag.reason);
    expect(flagged).toEqual([]);

    unreachable = false;
    expect((await harness!.folder.push()).ok).toBe(true);
    expect(bodyOf(harness!, "Host.md")).toBe(`${REWRITTEN}A thought.\n`);
    await settled(harness!);
  });

  it("names the item by its id where its new title names another item too", async () => {
    const made = await linked("retitled-namesake-title");
    put(harness!, "Other.md", "---\ntitle: New\n---\nAnother note.\n");
    expect((await harness!.folder.push()).ok).toBe(true);
    retitleElsewhere(made, made.old, "New");
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const id = made.old;
    expect(bodyOf(harness!, "Host.md")).toBe(
      BODY.replace(
        "See [[Old]], [[Old|the plan]] and [[Old#Steps]].",
        `See [[${id}|Old]], [[${id}|the plan]] and [[${id}#Steps|Old]].`,
      ),
    );
    await settled(harness!);
  });

  it.each([
    ["a code span", "It`s"],
    ["a comment", "Old <!-- note"],
  ] as const)(
    "names the item by its id where its new title would open %s over the text after the link",
    async (_, title) => {
      const made = await linked(`retitled-reparsed-${title.length}`);
      retitleElsewhere(made, made.old, title);
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      const id = made.old;
      const rewritten = BODY.replace(
        "See [[Old]], [[Old|the plan]] and [[Old#Steps]].",
        `See [[${id}|Old]], [[${id}|the plan]] and [[${id}#Steps|Old]].`,
      );
      expect(bodyOf(harness!, "Host.md")).toBe(rewritten);
      expect(made.held.get(made.host)?.properties.body).toBe(rewritten);
      // The links name the item still, so its edge stands.
      expect(heldEdges(made.edges)).toContain(
        `${made.host} references ${made.old}`,
      );
      await settled(harness!);
    },
  );

  it("leaves a document alone where a link by id would sit in a table row", async () => {
    const table = [
      "---",
      "title: Host",
      "---",
      "| Note | Link |",
      "| --- | --- |",
      "| One | [[Old]] |",
      "",
    ].join("\n");
    const made = await linked("retitled-table", undefined, undefined, table);
    put(harness!, "Other.md", "---\ntitle: New\n---\nAnother note.\n");
    expect((await harness!.folder.push()).ok).toBe(true);
    retitleElsewhere(made, made.old, "New");
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(pushed.ok && pushed.value.pull?.relinked).toBe(0);
    expect(read(harness!, "Host.md")).toContain("| One | [[Old]] |");
    expect(rewrites(harness!, made.host)).toEqual([]);
  });

  it.each([
    ["a table", ""],
    ["a table in a quote", "> "],
    ["a table in a callout", "> [!note]\n> "],
  ])(
    "keeps the escaped pipe of a link in a cell of %s when it renames the link",
    async (_, opening) => {
      const prefix = opening.split("\n").pop()!;
      const body = `${opening}| Note | Link |\n${prefix}| --- | --- |\n${prefix}| [[Old\\|the plan]] | [[Old#Steps\\|steps]] [[Old]] |\n\nSee [[Old|the plan]].\n`;
      const made = await linked(
        "retitled-table-pipe",
        undefined,
        undefined,
        `---\ntitle: Host\n---\n${body}`,
      );
      retitleElsewhere(made, made.old, "New");
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(pushed.value.pull?.relinked).toBe(1);
      const renamed = body.replaceAll("[[Old", "[[New");
      expect(bodyOf(harness!, "Host.md")).toBe(renamed);
      expect(rewrites(harness!, made.host)).toEqual([
        { body: renamed, version_match: "exact" },
      ]);
      expect(heldEdges(made.edges)).toEqual([
        `${made.host} references ${made.old}`,
      ]);
      await settled(harness!);
    },
  );

  it("keeps naming the item when another takes its old title", async () => {
    const made = await linked("retitled-old-name-taken");
    retitleElsewhere(made, made.old, "New");
    put(harness!, "Newcomer.md", "---\ntitle: Old\n---\nA newcomer.\n");
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const newcomer = idIn(harness!, "Newcomer.md")!;
    expect(newcomer).not.toBe(made.old);
    expect(bodyOf(harness!, "Host.md")).toBe(REWRITTEN);
    expect(heldEdges(made.edges)).toEqual(
      [
        `${made.host} about ${made.old}`,
        `${made.host} references ${made.old}`,
      ].sort(),
    );
    await settled(harness!);
  });

  it("reads a line's old name as its edge while the file keeps that name, and holds the line once nothing answers to it", async () => {
    const made = await linked("retitled-line-old-name");
    put(harness!, "Gamma.md", "---\ntitle: Gamma\n---\nGamma.\n");
    put(harness!, "Delta.md", "---\ntitle: Delta\n---\nDelta.\n");
    expect((await harness!.folder.push()).ok).toBe(true);
    const gamma = idIn(harness!, "Gamma.md")!;
    retitleElsewhere(made, made.old, "New");
    const heard = await harness!.folder.device().catchUp();
    expect(heard.ok, JSON.stringify(heard)).toBe(true);
    expect(existsSync(join(harness!.dir, "Old.md"))).toBe(true);

    // A newcomer takes the old name, so only the standing edge settles it.
    put(harness!, "Newcomer.md", "---\ntitle: Old\n---\nA newcomer.\n");
    edit(
      harness!,
      "Host.md",
      /about:.*\n/,
      'about:\n  - "[[Old]]"\n  - "[[Gamma]]"\n',
    );
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.scan.flagged).toEqual([]);
    expect(heldEdges(made.edges)).toContain(`${made.host} about ${gamma}`);
    expect(existsSync(join(harness!.dir, "New.md"))).toBe(true);

    // The file has the new name now, and the newcomer gives the old one up,
    // so it names nothing.
    edit(harness!, "Newcomer.md", "title: Old", "title: Newest");
    expect((await harness!.folder.push()).ok).toBe(true);
    edit(
      harness!,
      "Host.md",
      /about:[\s\S]*?\n(?=[a-z_]+:|---)/,
      'about:\n  - "[[Old]]"\n  - "[[Gamma]]"\n  - "[[Delta]]"\n',
    );
    const held = await harness!.folder.push();
    expect(held.ok, JSON.stringify(held)).toBe(true);
    if (!held.ok) return;
    expect(held.value.scan.flagged[0]?.reason).toContain(
      "[[Old]] in its about line matches no item",
    );
    expect(heldEdges(made.edges)).not.toContain(
      `${made.host} about ${idIn(harness!, "Delta.md")!}`,
    );
  });

  it.each([
    ["two machines hold the folder", "machines"],
    ["one machine holds two folders of it", "folders"],
  ] as const)("is rewritten once where %s", async (_, where) => {
    const made = await linked(
      `retitled-two-${where}`,
      undefined,
      async (owner, other) => {
        second = await folderHarness(
          `retitled-two-${where}-b`,
          where === "machines"
            ? {
                sharing: { server: owner.server, key: "another-mac-key" },
                folder: owner.settings,
              }
            : {
                sharing: { server: owner.server, key: KEY },
                folder: other,
                registry: owner.registry,
              },
        );
      },
    );
    expect((await caughtUp(second!)).ok).toBe(true);
    expect(bodyOf(second!, "Host.md")).toBe(BODY);
    // A folder that has joined sends where it lays its files out first.
    expect((await second!.folder.push()).ok).toBe(true);
    retitleElsewhere(made, made.old, "New");
    // Both rewrite before either sends, and only one rewrite lands.
    expect((await caughtUp(harness!)).ok).toBe(true);
    expect((await caughtUp(second!)).ok).toBe(true);
    expect(bodyOf(harness!, "Host.md")).toBe(REWRITTEN);
    expect(bodyOf(second!, "Host.md")).toBe(REWRITTEN);
    expect((await harness!.folder.push()).ok).toBe(true);
    const later = await second!.folder.push();
    expect(later.ok, JSON.stringify(later)).toBe(true);
    const landed = harness!.server.requests.filter(
      (request) =>
        request.method === "PATCH" &&
        request.pathname === `/items/${made.host}` &&
        request.body.includes('"version_match":"exact"'),
    );
    expect(landed).toHaveLength(2);
    expect(made.held.get(made.host)?.version).toBe(2);
    expect(made.held.get(made.host)?.properties.body).toBe(REWRITTEN);
    expect(bodyOf(second!, "Host.md")).toBe(REWRITTEN);
    // The losing copy took the winner's, and nothing waits.
    const queue = await second!.folder.device().queue();
    expect(
      queue.ok && queue.value.filter((write) => write.answered_at === null),
    ).toEqual([]);
    await settled(second!);
    await settled(harness!);
  });

  it("lands an edit the person made behind a rewrite another machine beat", async () => {
    const made = await linked(
      "retitled-edit-behind",
      undefined,
      async (owner) => {
        second = await folderHarness("retitled-edit-behind-b", {
          sharing: { server: owner.server, key: "another-mac-key" },
          folder: owner.settings,
        });
      },
    );
    expect((await caughtUp(second!)).ok).toBe(true);
    expect((await second!.folder.push()).ok).toBe(true);
    retitleElsewhere(made, made.old, "New");
    expect((await caughtUp(harness!)).ok).toBe(true);
    expect((await caughtUp(second!)).ok).toBe(true);
    expect(bodyOf(second!, "Host.md")).toBe(REWRITTEN);
    // The other machine's rewrite lands first.
    expect((await harness!.folder.push()).ok).toBe(true);
    // The person writes behind this machine's rewrite before it is sent.
    put(second!, "Host.md", `${read(second!, "Host.md")}A thought.\n`);
    const scanned = await second!.folder.scan();
    expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
    const queued = await second!.folder.device().queue();
    expect(
      queued.ok &&
        queued.value.filter(
          (write) =>
            write.kind === "update_item" && write.item_id === made.host,
        ).length,
      "the person's edit is not queued behind this machine's rewrite",
    ).toBe(2);
    const pushed = await second!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const again = await second!.folder.push();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    expect(made.held.get(made.host)?.properties.body).toBe(
      `${REWRITTEN}A thought.\n`,
    );
    expect(bodyOf(second!, "Host.md")).toBe(`${REWRITTEN}A thought.\n`);
    const queue = await second!.folder.device().queue();
    expect(queue.ok).toBe(true);
    if (!queue.ok) return;
    expect(
      queue.value.filter((write) => write.verdict === "refused"),
      "the person's edit was refused for a rewrite they never made",
    ).toEqual([]);
    expect(queue.value.filter((write) => write.answered_at === null)).toEqual(
      [],
    );
    await settled(second!);
  });

  it("takes a rewrite blocked key_spent out of the queue alone, and the edit behind it lands", async () => {
    let spent = false;
    const made = await linked("retitled-key-spent", (_, sent) => {
      const body = sent.properties?.body;
      if (spent || sent.version_match !== "exact") return undefined;
      if (typeof body !== "string" || !body.includes("[[New]]"))
        return undefined;
      spent = true;
      return refusal(
        422,
        "idempotency_key_reused",
        "This key was used for another write",
      );
    });
    retitleElsewhere(made, made.old, "New");
    expect((await caughtUp(harness!)).ok).toBe(true);
    expect(bodyOf(harness!, "Host.md")).toBe(REWRITTEN);
    put(harness!, "Host.md", `${read(harness!, "Host.md")}A thought.\n`);
    const scanned = await harness!.folder.scan();
    expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.drain?.verdicts.map((answer) => [
        answer.kind,
        answer.verdict,
        answer.reason,
      ]),
      "the rewrite was not blocked key_spent, so nothing below is about one",
    ).toContainEqual(["update_item", "blocked", "key_spent"]);
    expect(made.held.get(made.host)?.properties.body).toBe(
      `${REWRITTEN}A thought.\n`,
    );
    const queue = await harness!.folder.device().queue();
    expect(queue.ok).toBe(true);
    if (!queue.ok) return;
    expect(
      queue.value.filter(
        (write) => write.verdict === "blocked" || write.verdict === "refused",
      ),
      "the device's own rewrite stayed in the queue for a person to settle",
    ).toEqual([]);
    await settled(harness!);
  });
});
