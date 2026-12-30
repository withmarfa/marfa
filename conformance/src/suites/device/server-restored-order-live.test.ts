import { describe, expect, it } from "vitest";
import {
  made,
  note,
  queue,
  TIMEOUT,
  value,
  world,
  type World,
} from "./server-restored.shared.js";

type Linked = [from: string, to: string, type?: string];

interface Case {
  /** The links the backup holds. */
  held: Linked[];
  /** What the person does after it, each step sent before the next. */
  does: string[];
  /** The state and links it leaves, which the released writes must leave again. */
  leaves: string[];
}

const NAMES = ["A", "B", "C", "D", "G", "P", "Q", "R"];

interface Shelf {
  w: World;
  ids: Map<string, string>;
  edges: Map<string, string>;
}

async function caughtUp({ w }: Shelf): Promise<void> {
  for (let tries = 0; tries < 4; tries += 1) {
    if ((await w.device.catchUp()).ok) return;
    value(await w.device.hydrate(["core.note"], "library"));
  }
  throw new Error("the device never caught up");
}

async function shelf(label: string, held: Linked[]): Promise<Shelf> {
  const w = await world(label);
  const on: Shelf = { w, ids: new Map(), edges: new Map() };
  for (const name of NAMES) on.ids.set(name, (await note(w.client(), name)).id);
  for (const [from, to, type = "parent-of"] of held) {
    const linked = await w.client().createEdge({
      from_id: on.ids.get(from) ?? "",
      to_id: on.ids.get(to) ?? "",
      edge_type: type,
    });
    expect(linked.ok, JSON.stringify(linked.error)).toBe(true);
    on.edges.set(`${from}>${to}`, linked.data.edge.id);
  }
  await caughtUp(on);
  return on;
}

// `make N`, `move P>C to Q>C`, `unlink A>B`, `link A>B type`, `edit C`, `bin P`, `unbin P`, `archive C` and `activate C`, and by another client `their unlink A>B`, `their activate C`, `their bin C` and `their unbin C`.
async function queued(on: Shelf, line: string): Promise<void> {
  if (line.startsWith("their ")) return theirs(on, line.slice(6));
  const { w, ids, edges } = on;
  const [verb = "", what = "", ...rest] = line.split(" ");
  const id = ids.get(what) ?? "";
  const ends = (link: string) => link.split(">").map((end) => ids.get(end));
  if (verb === "move") {
    const edge = edges.get(what) ?? "";
    const [from, to] = ends(rest[1] ?? "");
    const [wasFrom] = ends(what);
    const { version } = value(await w.device.edge(edge));
    const moved = from === wasFrom ? { to_id: to } : { from_id: from };
    value(
      await w.device.updateEdge(edge, { properties: {}, version, ...moved }),
    );
    edges.delete(what);
    edges.set(rest[1] ?? "", edge);
  } else if (verb === "link") {
    const [source = "", target = ""] = ends(what);
    const type = rest[0] ?? "parent-of";
    const queued = await w.device.createEdge({ source, target, type });
    edges.set(what, value(queued).edge_id ?? "");
  } else if (verb === "unlink")
    value(await w.device.deleteEdge(edges.get(what) ?? ""));
  else if (verb === "edit") {
    const { version } = value(await w.device.get(id));
    const properties = { title: `${what} again` };
    value(await w.device.update(id, { properties, version }));
  } else if (verb === "make") ids.set(what, await made(w.device, what));
  else if (verb === "bin") value(await w.device.deleteItem(id));
  else if (verb === "archive")
    value(await w.device.transitionItem(id, "archived"));
  else if (verb === "activate")
    value(await w.device.transitionItem(id, "active"));
  else value(await w.device.restoreItem(id));
}

async function theirs({ w, ids, edges }: Shelf, line: string): Promise<void> {
  const [verb = "", what = ""] = line.split(" ");
  const id = ids.get(what) ?? "";
  const answer =
    verb === "unlink"
      ? await w.client().deleteEdge(edges.get(what) ?? "")
      : verb === "bin"
        ? await w.client().deleteItem(id)
        : verb === "activate"
          ? await w.client().rawRequest(`/items/${id}/transition`, {
              method: "POST",
              body: { state: "active" },
            })
          : await w.client().rawRequest(`/items/${id}/restore`, {
              method: "POST",
              body: {},
            });
  expect(answer.ok, `${line}: ${JSON.stringify(answer.error)}`).toBe(true);
}

async function act(on: Shelf, line: string): Promise<void> {
  await queued(on, line);
  // A moved link moves the copy's reach, which ends the drain.
  await on.w.device.drain();
  await caughtUp(on);
  value(await on.w.device.forget());
}

async function stands({ w, ids }: Shelf): Promise<string[]> {
  const name = (id: string) =>
    [...ids].find(([, held]) => held === id)?.[0] ?? id;
  const found: string[] = [];
  for (const [at, id] of ids) {
    const read = await w.client().rawRequest<{
      item: { state: string; properties: { title: string } };
    }>(`/items/${id}?state=any`);
    const { state, properties } = read.data.item;
    if (state !== "active") found.push(`${at} ${state}`);
    if (properties.title !== at) found.push(`${at} is ${properties.title}`);
    const listed = await w.client().rawRequest<{
      data: Array<{ from_id: string; to_id: string; edge_type: string }>;
    }>(`/items/${id}/edges`);
    for (const edge of listed.ok ? listed.data.data : [])
      found.push(`${name(edge.from_id)}>${name(edge.to_id)} ${edge.edge_type}`);
  }
  return found.sort();
}

const kept = async ({ w }: Shelf) =>
  (await queue(w.device)).filter((write) => write.reason === "server_restored");

const CASES: Array<[string, Case]> = [
  [
    "a note moved out of a folder, which is then binned, and moved on",
    {
      held: [["P", "C"]],
      does: ["move P>C to Q>C", "bin P", "move Q>C to R>C"],
      leaves: ["P trashed", "R>C parent-of"],
    },
  ],
  [
    "a note moved into a folder, which is then binned",
    {
      held: [["P", "C"]],
      does: ["move P>C to Q>C", "bin Q"],
      leaves: ["C trashed", "Q trashed", "Q>C parent-of"],
    },
  ],
  [
    "a note taken out of a folder in the folder binned",
    {
      held: [
        ["G", "P"],
        ["P", "C"],
        ["P", "D"],
      ],
      does: ["move P>C to Q>C", "edit D", "bin G"],
      leaves: [
        "D is D again",
        "D trashed",
        "G trashed",
        "G>P parent-of",
        "P trashed",
        "P>D parent-of",
        "Q>C parent-of",
      ],
    },
  ],
  [
    "two folders binned that had each taken in a note of the other",
    {
      held: [
        ["P", "A"],
        ["P", "B"],
        ["Q", "C"],
        ["Q", "D"],
      ],
      does: [
        "move P>A to Q>A",
        "move Q>C to P>C",
        "bin P",
        "move Q>D to R>D",
        "bin Q",
      ],
      leaves: [
        "A trashed",
        "B trashed",
        "C trashed",
        "P trashed",
        "P>B parent-of",
        "P>C parent-of",
        "Q trashed",
        "Q>A parent-of",
        "R>D parent-of",
      ],
    },
  ],
  [
    "a folder put in the folder it had held, each then binned",
    {
      held: [
        ["P", "Q"],
        ["Q", "C"],
      ],
      does: ["unlink P>Q", "link Q>P", "bin P", "bin Q"],
      leaves: [
        "C trashed",
        "P trashed",
        "Q trashed",
        "Q>C parent-of",
        "Q>P parent-of",
      ],
    },
  ],
  [
    "a link removed and made again",
    {
      held: [
        ["P", "C"],
        ["A", "B", "references"],
      ],
      does: ["unlink P>C", "link P>C", "unlink A>B", "link A>B references"],
      leaves: ["A>B references", "P>C parent-of"],
    },
  ],
  [
    "two links that took each other's place, and one moved at both ends",
    {
      held: [
        ["A", "B", "supersedes"],
        ["C", "D", "supersedes"],
        ["P", "Q", "supersedes"],
      ],
      does: [
        "move A>B to A>G",
        "move C>D to C>B",
        "move A>G to A>D",
        "edit A",
        "move P>Q to P>R",
        "move P>R to D>R",
      ],
      leaves: [
        "A is A again",
        "A>D supersedes",
        "C>B supersedes",
        "D>R supersedes",
      ],
    },
  ],
  [
    "a note edited and then binned",
    {
      held: [["P", "C"]],
      does: ["edit C", "bin C"],
      leaves: ["C is C again", "C trashed", "P>C parent-of"],
    },
  ],
  [
    "a folder taken out of the bin, and a note of it linked to one then binned",
    {
      held: [
        ["P", "C"],
        ["P", "D"],
      ],
      does: ["unbin P", "edit D", "link C>A references", "bin A"],
      leaves: [
        "A trashed",
        "C>A references",
        "D is D again",
        "P>C parent-of",
        "P>D parent-of",
      ],
    },
  ],
  [
    "a note moved out of a folder, which is then binned, and what it holds edited",
    {
      held: [
        ["P", "C"],
        ["C", "D"],
      ],
      does: ["move P>C to Q>C", "bin P", "edit D"],
      leaves: ["C>D parent-of", "D is D again", "P trashed", "Q>C parent-of"],
    },
  ],
];

async function restored({ held, does, leaves }: Case): Promise<Shelf> {
  const on = await shelf("restored-order", held);
  if (does[0]?.startsWith("unbin")) await act(on, `bin ${does[0].slice(6)}`);
  const before = await stands(on);
  const image = await on.w.original.image();
  for (const line of does) await act(on, line);
  expect(await stands(on)).toEqual(leaves);
  await on.w.restore(image);
  expect(await stands(on), "the restored server lost nothing").toEqual(before);
  await caughtUp(on);
  return on;
}

async function drained(on: Shelf): Promise<void> {
  await on.w.device.drain();
  await caughtUp(on);
  const writes = await queue(on.w.device);
  const refused = writes.filter((write) => write.verdict === "refused");
  expect(refused.map((write) => [write.kind, write.reason])).toEqual([]);
}

describe("what a restore lost, put back", () => {
  it.each(CASES)(
    "leaves %s as the person left it, released all at once",
    async (_, given) => {
      const on = await restored(given);
      value(await on.w.device.release({ reason: "server_restored" }));
      await drained(on);
      expect(await stands(on)).toEqual(given.leaves);
      expect(await kept(on)).toEqual([]);
    },
    TIMEOUT,
  );

  it.each(CASES)(
    "leaves %s as the person left it, released one by one from the last",
    async (_, given) => {
      const on = await restored(given);
      for (let last = (await kept(on)).at(-1); last !== undefined;) {
        value(await on.w.device.release({ id: last.id }));
        await drained(on);
        last = (await kept(on)).at(-1);
      }
      expect(await stands(on)).toEqual(given.leaves);
    },
    TIMEOUT * 2,
  );

  it.each(["all at once", "the removal first"])(
    "leaves the notes of a binned folder in the bin where the link to one was removed there",
    async (how) => {
      const given: Case = {
        held: [
          ["P", "C"],
          ["C", "D"],
        ],
        does: ["bin P", "unlink P>C"],
        leaves: ["C trashed", "C>D parent-of", "D trashed", "P trashed"],
      };
      const on = await restored(given);
      const [first, last] = await kept(on);
      expect([first?.kind, last?.kind]).toEqual([
        "transition_item",
        "delete_edge",
      ]);
      const one = { id: last?.id ?? "" };
      const all = { reason: "server_restored" as const };
      if (how === "the removal first") {
        value(await on.w.device.release(one));
        await drained(on);
      }
      value(await on.w.device.release(all));
      await drained(on);
      expect(await stands(on)).toEqual(given.leaves);
    },
    TIMEOUT,
  );

  it(
    "holds a trash until the move out of the folder is sent or withdrawn",
    async () => {
      const on = await restored({
        held: [["P", "C"]],
        does: ["move P>C to Q>C", "bin P"],
        leaves: ["P trashed", "Q>C parent-of"],
      });
      const [move, bin] = await kept(on);
      value(await on.w.device.release({ id: bin?.id ?? "" }));
      await drained(on);
      const [, held] = await queue(on.w.device);
      expect([held?.verdict, held?.reason]).toEqual([
        "blocked",
        "awaiting_dependency",
      ]);
      expect(await stands(on)).toEqual(["P>C parent-of"]);

      value(await on.w.device.withdraw(move?.id ?? ""));
      await drained(on);
      expect(await stands(on)).toEqual([
        "C trashed",
        "P trashed",
        "P>C parent-of",
      ]);
    },
    TIMEOUT,
  );

  it(
    "leaves out of the bin a note another client took out of the folder before its trash",
    async () => {
      const on = await restored({
        held: [
          ["P", "C"],
          ["P", "D"],
        ],
        does: ["their unlink P>C", "bin P"],
        leaves: ["D trashed", "P trashed", "P>D parent-of"],
      });
      value(await on.w.device.release({ reason: "server_restored" }));
      await drained(on);
      expect(await stands(on)).toEqual([
        "D trashed",
        "P trashed",
        "P>C parent-of",
        "P>D parent-of",
      ]);
    },
    TIMEOUT,
  );

  it(
    "withdraws a released trash that waits for the move out of the folder",
    async () => {
      const on = await restored({
        held: [["P", "C"]],
        does: ["move P>C to Q>C", "bin P"],
        leaves: ["P trashed", "Q>C parent-of"],
      });
      const [, bin] = await kept(on);
      const id = bin?.id ?? "";
      value(await on.w.device.release({ id }));
      await drained(on);
      expect(value(await on.w.device.withdraw(id))).toEqual([id]);
      value(await on.w.device.release({ reason: "server_restored" }));
      await drained(on);
      expect(await stands(on)).toEqual(["Q>C parent-of"]);
    },
    TIMEOUT,
  );

  it.each(["before", "after"])(
    "leaves out of the bin a note the person edited, binned and took out again %s the release went",
    async (when) => {
      const on = await restored({
        held: [],
        does: ["edit C", "bin C"],
        leaves: ["C is C again", "C trashed"],
      });
      await queued(on, "unbin C");
      if (when === "before") {
        await on.w.device.drain();
        await caughtUp(on);
      }
      value(await on.w.device.release({ reason: "server_restored" }));
      await on.w.device.drain();
      expect(await stands(on)).toEqual(["C is C again"]);
      expect(await kept(on)).toEqual([]);
    },
    TIMEOUT,
  );

  it.each([
    ["an archive", [], ["archive C"], "activate C", []],
    ["the trash of a folder", [["P", "C"]], ["bin P"], "unbin P", []],
    [
      "the trash of a folder, a note of which another client kept,",
      [
        ["P", "C"],
        ["P", "D"],
      ],
      ["bin P", "their unbin D"],
      "unbin P",
      [],
    ],
    [
      "nothing of an archive, where another client then binned the note,",
      [],
      ["archive C"],
      "activate C",
      ["transition_item"],
      "their bin C",
    ],
  ] as Array<[string, Linked[], string[], string, string[], string?]>)(
    "lets go of %s the person takes back while it waits",
    async (_, held, does, undoes, left, meanwhile) => {
      const on = await shelf("restored-undone-kept", held);
      const before = await stands(on);
      const image = await on.w.original.image();
      for (const line of does) await act(on, line);
      await on.w.restore(image);
      await caughtUp(on);
      expect((await kept(on)).length).toBeGreaterThan(0);
      if (meanwhile !== undefined) await queued(on, meanwhile);
      await queued(on, undoes);
      const undone = value(await on.w.device.drain()).verdicts.at(-1);
      expect(undone?.verdict).toBe("refused");
      await caughtUp(on);
      expect((await kept(on)).map((write) => write.kind)).toEqual(left);
      if (left.length === 0) expect(await stands(on)).toEqual(before);
    },
    TIMEOUT,
  );

  it(
    "lets go of an archive once the person bins the note and takes it out again",
    async () => {
      const on = await restored({
        held: [],
        does: ["archive C"],
        leaves: ["C archived"],
      });
      await act(on, "bin C");
      expect(await kept(on)).toEqual([]);
      await act(on, "unbin C");
      expect(await stands(on)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "puts back an archive the copy had not read back",
    async () => {
      const on = await shelf("restored-archive", []);
      const image = await on.w.original.image();
      await queued(on, "archive C");
      await unread(on);
      await on.w.restore(image);
      await caughtUp(on);
      value(await on.w.device.release({ reason: "server_restored" }));
      await drained(on);
      expect(await stands(on)).toEqual(["C archived"]);
    },
    TIMEOUT,
  );

  it(
    "leaves active a note another client took out of the archive since the backup",
    async () => {
      const on = await shelf("restored-archive-held", []);
      await act(on, "archive C");
      const image = await on.w.original.image();
      await act(on, "edit D");
      await on.w.restore(image);
      await queued(on, "their activate C");
      await caughtUp(on);
      expect((await kept(on)).map((write) => write.kind)).toEqual([
        "update_item",
      ]);
      expect(await stands(on)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "puts back a removal whose trash another client made meanwhile",
    async () => {
      const on = await restored({
        held: [["A", "C", "references"]],
        does: ["bin C", "unlink A>C"],
        leaves: ["C trashed"],
      });
      const { id, version } = (
        await on.w.client().getItem(on.ids.get("C") ?? "")
      ).data.item;
      expect((await on.w.client().deleteItem(id, { version })).ok).toBe(true);
      await caughtUp(on);
      value(await on.w.device.release({ reason: "server_restored" }));
      await drained(on);
      await drained(on);
      expect(await stands(on)).toEqual(["C trashed"]);
    },
    TIMEOUT,
  );
});

// A drain that reads nothing back, as where the connection ends once the writes are answered.
async function unread({ w }: Shelf) {
  w.answerInstead((method, path) =>
    method === "GET" && path !== "/" ? { status: 503, body: {} } : undefined,
  );
  const drained = await w.device.drain();
  w.answerInstead(() => undefined);
  return drained.ok ? drained.value.verdicts : [];
}

describe("what a person takes back before the device finds the restore", () => {
  it.each([
    ["a note it made", [], "make N", "bin N", "item_not_found", []],
    [
      "the removal of a folder",
      [["P", "C"]],
      "bin P",
      "unbin P",
      "invalid_transition",
      ["P>C parent-of"],
    ],
    ["an archive", [], "archive C", "activate C", "state_conflict", []],
    ["a removal", [], "bin C", "activate C", "state_conflict", []],
  ] as Array<[string, Linked[], string, string, string, string[]]>)(
    "keeps nothing of %s",
    async (_, held, does, undoes, reason, leaves) => {
      const on = await shelf("restored-undone", held);
      const image = await on.w.original.image();
      await queued(on, does);
      value(await on.w.device.drain());
      await on.w.restore(image);
      await queued(on, undoes);
      const [undone] = await unread(on);
      expect([undone?.verdict, undone?.reason]).toEqual(["refused", reason]);
      await caughtUp(on);
      expect(await kept(on)).toEqual([]);
      on.ids.delete("N");
      expect(await stands(on)).toEqual(leaves);
    },
    TIMEOUT,
  );

  it.each(["before", "after"])(
    "offers a note the person took out of the bin %s the device found that the server lacks it",
    async (when) => {
      const on = await shelf("restored-undone-lost", []);
      const image = await on.w.original.image();
      await act(on, "make N");
      await act(on, "bin N");
      await on.w.restore(image);
      await queued(on, "unbin N");
      if (when === "before") await on.w.device.drain();
      await caughtUp(on);
      expect((await kept(on)).map((write) => write.kind)).toEqual([
        "create_item",
      ]);
      value(await on.w.device.release({ reason: "server_restored" }));
      await on.w.device.drain();
      expect(await stands(on)).toEqual([]);
      expect((await on.w.client().getItem(on.ids.get("N") ?? "")).status).toBe(
        200,
      );
    },
    TIMEOUT,
  );

  it(
    "leaves out of the bin a note the person took out of a folder whose trash goes back",
    async () => {
      const on = await shelf("restored-undone-part", [
        ["P", "C"],
        ["P", "D"],
      ]);
      const image = await on.w.original.image();
      await act(on, "bin P");
      await on.w.restore(image);
      await act(on, "unbin C");
      value(await on.w.device.release({ reason: "server_restored" }));
      await drained(on);
      expect(await stands(on)).toEqual([
        "D trashed",
        "P trashed",
        "P>C parent-of",
        "P>D parent-of",
      ]);
    },
    TIMEOUT,
  );

  it(
    "takes up again a link the server refused where the one it had taken away came back",
    async () => {
      const on = await shelf("restored-refused-link", [["P", "C"]]);
      const image = await on.w.original.image();
      await queued(on, "unlink P>C");
      value(await on.w.device.drain());
      await on.w.restore(image);
      await queued(on, "link Q>C");
      const edge = on.edges.get("Q>C") ?? "";
      const properties = { note: "written since" };
      value(await on.w.device.updateEdge(edge, { properties, version: 0 }));
      const { verdicts } = value(await on.w.device.drain());
      expect(verdicts.map((write) => [write.kind, write.reason])).toEqual([
        ["create_edge", "edge_constraint_violation"],
        ["update_edge", "the create_edge it waits for was refused"],
      ]);
      await caughtUp(on);
      value(await on.w.device.release({ reason: "server_restored" }));
      await drained(on);
      expect(await stands(on)).toEqual(["Q>C parent-of"]);
      expect((await on.w.client().getEdge(edge)).data.edge.properties).toEqual(
        properties,
      );
    },
    TIMEOUT,
  );

  it(
    "takes up the last of the links the server refused in one place",
    async () => {
      const on = await shelf("restored-refused-links", [["P", "C"]]);
      const image = await on.w.original.image();
      await queued(on, "unlink P>C");
      value(await on.w.device.drain());
      await on.w.restore(image);
      for (const link of ["link Q>C", "link R>C"]) {
        await queued(on, link);
        const { verdicts } = value(await on.w.device.drain());
        expect(verdicts.map((write) => write.reason)).toEqual([
          "edge_constraint_violation",
        ]);
      }
      await caughtUp(on);
      value(await on.w.device.release({ reason: "server_restored" }));
      value(await on.w.device.drain());
      expect(await stands(on)).toEqual(["R>C parent-of"]);
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of a refused link the person then removed",
    async () => {
      const on = await shelf("restored-refused-removed", [["P", "C"]]);
      const image = await on.w.original.image();
      await queued(on, "unlink P>C");
      value(await on.w.device.drain());
      await on.w.restore(image);
      await queued(on, "link R>C");
      await on.w.device.drain();
      await queued(on, "link Q>C");
      await queued(on, "unlink Q>C");
      await on.w.device.drain();
      await caughtUp(on);
      expect((await kept(on)).map((write) => write.kind)).toEqual([
        "delete_edge",
      ]);
      value(await on.w.device.release({ reason: "server_restored" }));
      value(await on.w.device.drain());
      expect(await stands(on)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "makes again a note the server answered and the device never read back",
    async () => {
      const on = await shelf("restored-unread-create", []);
      const image = await on.w.original.image();
      await queued(on, "make N");
      await unread(on);
      await on.w.restore(image);
      value(await on.w.device.hydrate(["core.note"], "library"));
      expect((await kept(on)).map((write) => write.kind)).toEqual([
        "create_item",
      ]);
      value(await on.w.device.release({ reason: "server_restored" }));
      await drained(on);
      const read = await on.w.client().getItem(on.ids.get("N") ?? "");
      expect(read.status).toBe(200);
    },
    TIMEOUT,
  );
});
