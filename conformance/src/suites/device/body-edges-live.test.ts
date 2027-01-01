import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { createServer, type Server } from "node:http";
import { Readable } from "node:stream";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliDevice, CliFolder, newStore } from "../../device/cli-adapter.js";
import type {
  BodyLinks,
  BodyTarget,
  Outcome,
  QueuedWrite,
} from "../../device/protocol.js";
import {
  cleanup,
  createTestContext,
  trackFolder,
  trackItem,
} from "../../utils/setup.js";
import { requireBinary } from "./harness.js";
import { tempFolder } from "../../utils/temp-folder.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
let device: CliDevice;
const dirs: string[] = [];

beforeAll(async () => {
  ({ client, ctx, apiUrl, apiKey } = await createTestContext(
    "device",
    "body-edges",
  ));
  device = await copy();
});
afterAll(async () => {
  for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  if (ctx) await cleanup(ctx);
});

function value<T>(result: Outcome<T>): T {
  expect(result.ok, JSON.stringify(result)).toBe(true);
  if (!result.ok) throw new Error(result.refusal.raw);
  return result.value;
}

async function copy(
  url = apiUrl,
  types = ["core.note", "core.file"],
): Promise<CliDevice> {
  const made = new CliDevice({
    binary: requireBinary(),
    store: newStore("body-edges"),
    url,
    key: apiKey,
  });
  value(await made.hydrate(types, "library"));
  return made;
}

function named(label: string): string {
  return `${label} ${ctx.runId}`;
}

async function note(
  on: CliDevice,
  title: string,
  body = "",
): Promise<{ id: string; write: QueuedWrite }> {
  const write = value(
    await on.create({ type: "core.note", properties: { title, body } }),
  );
  trackItem(ctx, write.item_id!);
  return { id: write.item_id!, write };
}

async function remoteNote(title: string): Promise<string> {
  const made = await client.createItem({
    type: "core.note",
    properties: { title, body: "" },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackItem(ctx, made.data.item.id);
  return made.data.item.id;
}

async function setBody(on: CliDevice, id: string, body: string) {
  const held = value(await on.get(id));
  return value(
    await on.update(id, { version: held.version, properties: { body } }),
  );
}

async function writtenElsewhere(id: string, body: string) {
  const stored = await client.getItem(id);
  expect(stored.ok, JSON.stringify(stored.error)).toBe(true);
  const changed = await client.updateItem(id, {
    version: stored.data.item.version,
    properties: { body },
  });
  expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
}

async function linkedElsewhere(source: string, target: string) {
  const made = await client.createEdge({
    from_id: source,
    to_id: target,
    edge_type: "references",
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
}

async function drained(on: CliDevice) {
  const report = value(await on.drain());
  expect(report.unavailable).toBeNull();
  return report;
}

async function unsent(on: CliDevice): Promise<QueuedWrite[]> {
  return value(await on.queue()).filter((write) => write.verdict === null);
}

async function referencesFrom(id: string): Promise<string[]> {
  const listed = await client.listItemEdges(id, { edge_type: "references" });
  expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
  return listed.data.data.map((edge) => edge.to_id).sort();
}

async function attachedTo(id: string): Promise<string[]> {
  const listed = await client.listItemBackrefs(id, {
    edge_type: "attached-to",
  });
  expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
  return listed.data.data.map((edge) => edge.from_id).sort();
}

function targets(names: BodyLinks["links"]): BodyTarget[] {
  return names.map((name) => name.target);
}

function scratch(): string {
  const dir = tempFolder("marfa-body-edges-");
  dirs.push(dir);
  return dir;
}

describe("links", () => {
  it("makes a references edge for a link to a held item, to one created earlier in the queue, and to one only the server holds", async () => {
    const held = await note(device, named("Held"));
    await drained(device);
    const remote = await remoteNote(named("Remote"));
    const later = await note(device, named("Later"));
    const host = await note(
      device,
      named("Host"),
      `[[${named("Held")}]] then [[${named("Later")}]] then [[${named("Remote")}]] and [[${named("Held")}]] again`,
    );
    expect(
      (await unsent(device)).filter((write) => write.kind === "create_edge"),
      "a title was taken as naming one item before the server was asked",
    ).toEqual([]);
    expect(targets(value(await device.bodyLinks(host.id)).links)).toEqual([
      { state: "pending" },
      { state: "pending" },
      { state: "pending" },
    ]);
    const report = await drained(device);
    const edges = report.verdicts.filter(
      (verdict) => verdict.kind === "create_edge",
    );
    expect(edges.map((verdict) => verdict.verdict)).toEqual([
      "accepted",
      "accepted",
      "accepted",
    ]);
    expect(await referencesFrom(host.id)).toEqual(
      [held.id, later.id, remote].sort(),
    );
    expect(targets(value(await device.bodyLinks(host.id)).links)).toEqual([
      { state: "item", id: held.id },
      { state: "item", id: later.id },
      { state: "item", id: remote },
    ]);
  });

  it("makes no edge for a link to the item itself or in a comment, and reads an event's description as its body", async () => {
    const target = await note(device, named("Commented target"));
    const host = await note(device, named("Self host"));
    await drained(device);
    await setBody(
      device,
      host.id,
      [
        `[[${host.id}]] and [[${named("Self host")}]]`,
        `<!-- [[${named("Commented target")}]] -->`,
        `%% [[${named("Commented target")}]] %%`,
      ].join("\n"),
    );
    await drained(device);
    expect(
      await referencesFrom(host.id),
      "a link to the item itself, or one in a comment, made an edge",
    ).toEqual([]);

    // The witness: the same name outside a comment, in the property an
    // event keeps its body in, is a link.
    const made = value(
      await device.create({
        type: "core.event",
        properties: {
          title: named("Event host"),
          description: `[[${named("Commented target")}]]`,
        },
      }),
    );
    trackItem(ctx, made.item_id!);
    await drained(device);
    expect(await referencesFrom(made.item_id!)).toEqual([target.id]);
  });

  it("pins an item only the server holds before its edge is queued, and lets the pin go once no edge needs it", async () => {
    const remote = await remoteNote(named("Pinned remote"));
    const host = await note(
      device,
      named("Pin host"),
      `[[${named("Pinned remote")}]]`,
    );
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([remote]);
    expect(
      value(await device.status()).pinned,
      "an item only the server holds was linked without being held",
    ).toContain(remote);
    expect(value(await device.get(remote)).id).toBe(remote);

    await setBody(device, host.id, "no link now");
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([]);
    expect(
      value(await device.status()).pinned,
      "a body's pin stayed after no edge needed it",
    ).not.toContain(remote);
  });

  it("queues no edge write for an edit that leaves the body as it was", async () => {
    const target = await note(device, named("Unchanged target"));
    const body = `see [[${named("Unchanged target")}]]`;
    const host = await note(device, named("Unchanged host"), body);
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([target.id]);
    let held = value(await device.get(host.id));
    value(
      await device.update(host.id, {
        version: held.version,
        properties: { title: named("Unchanged host renamed") },
      }),
    );
    held = value(await device.get(host.id));
    value(
      await device.update(host.id, {
        version: held.version,
        properties: { body },
      }),
    );
    expect((await unsent(device)).map((write) => write.kind)).toEqual([
      "update_item",
      "update_item",
    ]);
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([target.id]);
  });

  it("takes the edge with a link taken out, and leaves edges of another type and ones no body named", async () => {
    const gone = await note(device, named("Gone"));
    const kept = await note(device, named("Kept"));
    const elsewhere = await remoteNote(named("Elsewhere"));
    const host = await note(
      device,
      named("Removal host"),
      `[[${named("Gone")}]] [[${named("Kept")}]]`,
    );
    await drained(device);
    value(
      await device.createEdge({
        source: host.id,
        target: gone.id,
        type: "about",
      }),
    );
    const made = await client.createEdge({
      from_id: host.id,
      to_id: elsewhere,
      edge_type: "references",
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    await drained(device);
    value(await device.catchUp());
    await setBody(device, host.id, `only [[${named("Kept")}]]`);
    const deletes = (await unsent(device)).filter(
      (write) => write.kind === "delete_edge",
    );
    expect(deletes.map((write) => [write.item_id, write.to_id])).toEqual([
      [host.id, gone.id],
    ]);
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([kept.id, elsewhere].sort());
    const about = await client.listItemEdges(host.id, { edge_type: "about" });
    expect(about.ok).toBe(true);
    expect(about.data.data.map((edge) => edge.to_id)).toEqual([gone.id]);
  });

  it("reads an alias and a heading as the name before them, and a link in code as text", async () => {
    const alias = await note(device, named("Alias"));
    const heading = await note(device, named("Heading"));
    await note(device, named("Coded"));
    const host = await note(
      device,
      named("Forms host"),
      `[[${named("Alias")}|shown]] [[${named("Heading")}#Part]] [[#local]]\n\`[[${named("Coded")}]]\`\n\`\`\`\n[[${named("Coded")}]]\n\`\`\`\n`,
    );
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual(
      [alias.id, heading.id].sort(),
    );
    const links = value(await device.bodyLinks(host.id)).links;
    expect(links.map((link) => [link.text, link.name, link.target])).toEqual([
      [
        `[[${named("Alias")}|shown]]`,
        named("Alias"),
        { state: "item", id: alias.id },
      ],
      [
        `[[${named("Heading")}#Part]]`,
        named("Heading"),
        { state: "item", id: heading.id },
      ],
    ]);
  });

  it("makes the edge of a link to a row to the row's item, and none for a link to a row alone", async () => {
    const chat = await note(device, named("Row chat"));
    const row = "019a6f3e-7b1c-7d2e-8f00-0123456789ab";
    const host = await note(
      device,
      named("Row host"),
      `[[${named("Row chat")}#^${row}]] [[#^${row}]]\n`,
    );
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([chat.id]);
    const links = value(await device.bodyLinks(host.id)).links;
    expect(links.map((link) => [link.text, link.name, link.target])).toEqual([
      [
        `[[${named("Row chat")}#^${row}]]`,
        named("Row chat"),
        { state: "item", id: chat.id },
      ],
    ]);
  });

  it.each([
    ["a table", ""],
    ["a table in a quote", "> "],
    ["a table in a callout", "> [!note]\n> "],
  ])(
    "makes the edge of a link with an escaped pipe in a cell of %s",
    async (form, opening) => {
      const name = named(`Cell plan ${form}`);
      const plan = await note(device, name);
      const prefix = opening.split("\n").pop()!;
      const table = (cell: string) =>
        `${opening}| h |\n${prefix}| - |\n${prefix}| ${cell} |\n`;
      const typed = [`[[${name}\\|Label]]`, `[[${name}#Part\\|Other]]`];
      const body = table(typed.join(" "));
      const host = await note(device, named(`Cell host ${form}`), body);
      await drained(device);
      expect(await referencesFrom(host.id)).toEqual([plan.id]);
      const links = value(await device.bodyLinks(host.id)).links;
      expect(links.map((link) => [link.text, link.name, link.target])).toEqual(
        typed.map((text) => [text, name, { state: "item", id: plan.id }]),
      );
      const stored = await client.getItem(host.id);
      expect(stored.ok).toBe(true);
      expect(stored.data.item.properties.body).toBe(body);
    },
  );

  it("holds a link with an escaped pipe in a table cell under its name, until the item arrives", async () => {
    const name = named("Nothing yet in a cell");
    const host = await note(
      device,
      named("Cell waiting host"),
      `| h |\n| - |\n| [[${name}\\|Label]] |\n`,
    );
    await drained(device);
    expect(targets(value(await device.bodyLinks(host.id)).links)).toEqual([
      { state: "missing" },
    ]);
    expect(await referencesFrom(host.id)).toEqual([]);
    const arrived = await remoteNote(name);
    value(await device.catchUp());
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([arrived]);
  });

  it("keeps the backslash of a link outside a table, whose name then matches nothing", async () => {
    const name = named("Outside plan");
    const plan = await note(device, name);
    // The witness: the same name with a bare bar makes the edge.
    const bare = await note(
      device,
      named("Outside bare host"),
      `See [[${name}|Label]].`,
    );
    const escaped = await note(
      device,
      named("Outside escaped host"),
      `See [[${name}\\|Label]].\n\n| a | [[${name}\\|Label]] |\n| b | c |\n`,
    );
    await drained(device);
    expect(await referencesFrom(bare.id)).toEqual([plan.id]);
    expect(await referencesFrom(escaped.id)).toEqual([]);
  });

  it("reports a name it cannot resolve, keeps the body as typed, and resolves it once the item arrives by catch-up", async () => {
    const body = `waiting on [[${named("Nobody yet")}]]`;
    const host = await note(device, named("Waiting host"), body);
    await drained(device);
    expect(targets(value(await device.bodyLinks(host.id)).links)).toEqual([
      { state: "missing" },
    ]);
    const stored = await client.getItem(host.id);
    expect(stored.ok).toBe(true);
    expect(stored.data.item.properties.body).toBe(body);
    expect(await referencesFrom(host.id)).toEqual([]);
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([]);
    const arrived = await remoteNote(named("Nobody yet"));
    value(await device.catchUp());
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([arrived]);
    expect(targets(value(await device.bodyLinks(host.id)).links)).toEqual([
      { state: "item", id: arrived },
    ]);
  });

  it("resolves a waiting name at the next hydration", async () => {
    const fresh = await copy();
    const host = await note(
      fresh,
      named("Hydration host"),
      `[[${named("Hydrated later")}]]`,
    );
    await drained(fresh);
    expect(targets(value(await fresh.bodyLinks(host.id)).links)).toEqual([
      { state: "missing" },
    ]);
    const arrived = await remoteNote(named("Hydrated later"));
    value(await fresh.hydrate(["core.note", "core.file"], "library"));
    await drained(fresh);
    expect(await referencesFrom(host.id)).toEqual([arrived]);
  });

  it("reports an ambiguous name and makes no edge", async () => {
    await remoteNote(named("Twin"));
    await remoteNote(named("Twin"));
    value(await device.catchUp());
    const host = await note(device, named("Twin host"), `[[${named("Twin")}]]`);
    await drained(device);
    expect(targets(value(await device.bodyLinks(host.id)).links)).toEqual([
      { state: "ambiguous" },
    ]);
    expect(await referencesFrom(host.id)).toEqual([]);
  });

  it("reports a refused edge write against its link, and keeps the body", async () => {
    const target = await remoteNote(named("Binned"));
    value(await device.catchUp());
    const body = `by id [[${target}]]`;
    const host = await note(device, named("Refused host"), body);
    const queued = (await unsent(device)).filter(
      (write) => write.kind === "create_edge" && write.item_id === host.id,
    );
    expect(queued, "a held id waited for the server").toHaveLength(1);
    const binned = await client.deleteItem(target);
    expect(binned.ok, JSON.stringify(binned.error)).toBe(true);
    const report = await drained(device);
    const edge = report.verdicts.find((verdict) => verdict.id === queued[0].id);
    expect(edge?.verdict).toBe("refused");
    const link = value(await device.bodyLinks(host.id)).links[0];
    expect(link.target.state).toBe("refused");
    const stored = await client.getItem(host.id);
    expect(stored.ok).toBe(true);
    expect(stored.data.item.properties.body).toBe(body);
    expect(
      value(await device.queue()).find((write) => write.id === queued[0].id)
        ?.verdict,
      "a refused edge left the queue without a discard",
    ).toBe("refused");
  });

  it("queues a body's edge to wait on the write that changed the body", async () => {
    const target = await note(device, named("Waited on target"));
    const host = await note(device, named("Waiting edit host"));
    await drained(device);
    const edit = await setBody(device, host.id, `[[${target.id}]]`);
    const edge = (await unsent(device)).find(
      (write) => write.kind === "create_edge" && write.item_id === host.id,
    );
    expect(edge?.to_id).toBe(target.id);
    expect(
      edge?.depends_on,
      "the edge would be sent whatever became of the body's write",
    ).toContain(edit.id);
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([target.id]);
  });

  it("reads a retyped item's body in the property its new type keeps it in", async () => {
    const events = await copy(apiUrl, ["core.note", "core.event", "core.file"]);
    const target = await note(events, named("Retype target"));
    const host = await note(events, named("Retyped host"), `[[${target.id}]]`);
    await drained(events);
    expect(await referencesFrom(host.id)).toEqual([target.id]);
    let held = value(await events.get(host.id));
    value(
      await events.update(host.id, {
        version: held.version,
        type: "core.event",
        replace: true,
        properties: {
          title: named("Retyped host"),
          description: `[[${target.id}]]`,
        },
      }),
    );
    expect(
      (await unsent(events)).map((write) => write.kind),
      "a body the retype only moved changed its edges",
    ).toEqual(["update_item"]);
    // The witness: the event's description is its body now.
    held = value(await events.get(host.id));
    expect(held.type).toBe("core.event");
    value(
      await events.update(host.id, {
        version: held.version,
        properties: { description: "no link" },
      }),
    );
    expect((await unsent(events)).map((write) => write.kind)).toEqual([
      "update_item",
      "update_item",
      "delete_edge",
    ]);
  });

  it("reads an edit based on an older version once the server answers it, and sends its edges at the next drain", async () => {
    const target = await note(device, named("Older edit target"));
    const host = await note(device, named("Older edit host"));
    await drained(device);
    const read = value(await device.get(host.id)).version;
    value(
      await device.update(host.id, {
        version: read,
        properties: { title: named("Older edit host, renamed") },
      }),
    );
    await drained(device);
    expect(value(await device.get(host.id)).version).toBeGreaterThan(read);
    value(
      await device.update(host.id, {
        version: read,
        asRead: true,
        properties: { body: `[[${target.id}]]` },
      }),
    );
    expect(
      (await unsent(device)).map((write) => write.kind),
      "an edit the server will merge was read against the copy's newer item",
    ).toEqual(["update_item"]);
    await drained(device);
    const queued = (await unsent(device)).filter(
      (write) => write.kind === "create_edge" && write.item_id === host.id,
    );
    expect(
      queued.map((write) => write.to_id),
      "the merged body's link was not read once the server answered",
    ).toEqual([target.id]);
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([target.id]);
  });

  it("takes the edge of a link to an item renamed since, when the link is taken out", async () => {
    const plan = await note(device, named("Plan"));
    const host = await note(
      device,
      named("Renamed link host"),
      `see [[${named("Plan")}]]`,
    );
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([plan.id]);
    const held = value(await device.get(plan.id));
    value(
      await device.update(plan.id, {
        version: held.version,
        properties: { title: named("Plan v2") },
      }),
    );
    await drained(device);
    expect(
      targets(value(await device.bodyLinks(host.id)).links),
      "a rename made a link with an edge read as naming nothing",
    ).toEqual([{ state: "item", id: plan.id }]);
    await setBody(device, host.id, "no link");
    const deletes = (await unsent(device)).filter(
      (write) => write.kind === "delete_edge",
    );
    expect(deletes.map((write) => [write.item_id, write.to_id])).toEqual([
      [host.id, plan.id],
    ]);
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([]);
  });

  it("answers a link with the item it named when another item takes the old title, and a link to that item is added or taken out", async () => {
    for (const [label, spelling] of [
      ["plain", ""],
      ["heading", "#Heading"],
      ["alias", "|alias"],
    ] as const) {
      const title = named(`Retitled ${label}`);
      const plan = await note(device, title);
      const host = await note(
        device,
        named(`Retitled host ${label}`),
        `see [[${title}${spelling}]]`,
      );
      await drained(device);
      expect(await referencesFrom(host.id)).toEqual([plan.id]);
      const held = value(await device.get(plan.id));
      value(
        await device.update(plan.id, {
          version: held.version,
          properties: { title: `${title} v2` },
        }),
      );
      const taker = await note(device, title);
      await drained(device);
      const original = `[[${title}${spelling}]]`;
      const links = async () => value(await device.bodyLinks(host.id)).links;
      const edges = async (kind: string) =>
        (await unsent(device))
          .filter((write) => write.kind === kind && write.item_id === host.id)
          .map((write) => write.to_id);

      for (const added of [taker.id, `${taker.id}|${title}`]) {
        await setBody(device, host.id, `${original} [[${added}]]`);
        expect(
          targets(await links()),
          `${original} with [[${added}]] answered the old link with the new item`,
        ).toEqual([
          { state: "item", id: plan.id },
          { state: "item", id: taker.id },
        ]);
        expect(await edges("create_edge")).toEqual([taker.id]);
        expect(await edges("delete_edge")).toEqual([]);
        await drained(device);
        expect(await referencesFrom(host.id)).toEqual(
          [plan.id, taker.id].sort(),
        );

        await setBody(device, host.id, original);
        expect(
          await edges("delete_edge"),
          `taking out [[${added}]] kept its edge`,
        ).toEqual([taker.id]);
        expect(targets(await links())).toEqual([
          { state: "item", id: plan.id },
        ]);
        await drained(device);
        expect(await referencesFrom(host.id)).toEqual([plan.id]);
      }

      await setBody(device, host.id, `${original} [[${taker.id}]]`);
      await drained(device);
      await setBody(device, host.id, `[[${taker.id}]]`);
      expect(
        await edges("delete_edge"),
        `taking out ${original} left the renamed item's edge`,
      ).toEqual([plan.id]);
      await drained(device);
      expect(await referencesFrom(host.id)).toEqual([taker.id]);
    }
  });

  it("answers a link typed afresh by the titles, not by an earlier link of that spelling another device took out", async () => {
    const title = named("Typed afresh");
    const plan = await note(device, title);
    const host = await note(device, named("Typed afresh host"), `[[${title}]]`);
    await drained(device);
    const held = value(await device.get(plan.id));
    value(
      await device.update(plan.id, {
        version: held.version,
        properties: { title: `${title} v2` },
      }),
    );
    const taker = await note(device, title);
    await drained(device);
    await setBody(device, host.id, `[[${title}]] [[${taker.id}]]`);
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([plan.id, taker.id].sort());

    const stored = await client.getItem(host.id);
    expect(stored.ok, JSON.stringify(stored.error)).toBe(true);
    const changed = await client.updateItem(host.id, {
      version: stored.data.item.version,
      properties: { body: `[[${plan.id}]] [[${taker.id}]]` },
    });
    expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
    value(await device.catchUp());

    await setBody(device, host.id, `[[${title}]] [[${taker.id}]]`);
    expect(
      targets(value(await device.bodyLinks(host.id)).links),
      "a spelling typed afresh was answered by a record of the old one",
    ).toEqual([
      { state: "item", id: taker.id },
      { state: "item", id: taker.id },
    ]);
    expect(
      (await unsent(device))
        .filter((write) => write.kind === "delete_edge")
        .map((write) => write.to_id),
    ).toEqual([plan.id]);
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([taker.id]);
  });

  it("answers a link from another device with the item it named after a rename, when another item takes the old title", async () => {
    for (const renamedHere of [true, false]) {
      const title = named(`Elsewhere ${renamedHere ? "here" : "there"}`);
      const plan = await note(device, title);
      const host = await note(device, named(`Elsewhere host ${title}`));
      await drained(device);
      await writtenElsewhere(host.id, `see [[${title}]]`);
      await linkedElsewhere(host.id, plan.id);
      value(await device.catchUp());

      if (renamedHere) {
        const held = value(await device.get(plan.id));
        value(
          await device.update(plan.id, {
            version: held.version,
            properties: { title: `${title} v2` },
          }),
        );
        await drained(device);
      } else {
        const stored = await client.getItem(plan.id);
        expect(stored.ok, JSON.stringify(stored.error)).toBe(true);
        const renamed = await client.updateItem(plan.id, {
          version: stored.data.item.version,
          properties: { title: `${title} v2` },
        });
        expect(renamed.ok, JSON.stringify(renamed.error)).toBe(true);
        value(await device.catchUp());
      }
      const links = async () => value(await device.bodyLinks(host.id)).links;
      expect(
        targets(await links()),
        "a rename made another device's link read as naming nothing",
      ).toEqual([{ state: "item", id: plan.id }]);

      const taker = await note(device, title);
      await drained(device);
      await setBody(device, host.id, `[[${title}]] [[${taker.id}]]`);
      expect(
        targets(await links()),
        "another device's link was answered with the item that took its title",
      ).toEqual([
        { state: "item", id: plan.id },
        { state: "item", id: taker.id },
      ]);
      const queued = (await unsent(device)).filter(
        (write) => write.item_id === host.id,
      );
      expect(
        queued
          .filter((write) => write.kind === "create_edge")
          .map((write) => write.to_id),
      ).toEqual([taker.id]);
      expect(queued.filter((write) => write.kind === "delete_edge")).toEqual(
        [],
      );
      await drained(device);
      expect(await referencesFrom(host.id)).toEqual([plan.id, taker.id].sort());
      expect(targets(await links())).toEqual([
        { state: "item", id: plan.id },
        { state: "item", id: taker.id },
      ]);
    }
  });

  it("answers a link this device left missing with the item another device linked it to, after that item is renamed", async () => {
    const title = named("Linked elsewhere later");
    const host = await note(
      device,
      named("Linked elsewhere later host"),
      `[[${title}]]`,
    );
    await drained(device);
    expect(targets(value(await device.bodyLinks(host.id)).links)).toEqual([
      { state: "missing" },
    ]);
    const plan = await remoteNote(title);
    await linkedElsewhere(host.id, plan);
    const stored = await client.getItem(plan);
    expect(stored.ok, JSON.stringify(stored.error)).toBe(true);
    const renamed = await client.updateItem(plan, {
      version: stored.data.item.version,
      properties: { title: `${title} v2` },
    });
    expect(renamed.ok, JSON.stringify(renamed.error)).toBe(true);
    value(await device.catchUp());
    expect(
      targets(value(await device.bodyLinks(host.id)).links),
      "the record of a name the server had not found stood in for the item another device linked",
    ).toEqual([{ state: "item", id: plan }]);
  });

  it("keeps what a link from another device named through a hydration that lands its item renamed", async () => {
    const on = await copy();
    const title = named("Hydrated after a rename");
    const plan = await note(on, title);
    const host = await note(on, named(`Hydrated host ${title}`));
    await drained(on);
    await writtenElsewhere(host.id, `see [[${title}]]`);
    await linkedElsewhere(host.id, plan.id);
    value(await on.catchUp());

    const stored = await client.getItem(plan.id);
    expect(stored.ok, JSON.stringify(stored.error)).toBe(true);
    const renamed = await client.updateItem(plan.id, {
      version: stored.data.item.version,
      properties: { title: `${title} v2` },
    });
    expect(renamed.ok, JSON.stringify(renamed.error)).toBe(true);
    value(await on.hydrate(["core.note", "core.file"], "library"));
    expect(
      value(await on.get(plan.id)).properties.title,
      "the hydration did not land the rename, so the answer below proves nothing",
    ).toBe(`${title} v2`);
    expect(
      targets(value(await on.bodyLinks(host.id)).links),
      "a hydration that landed the rename left another device's link naming nothing",
    ).toEqual([{ state: "item", id: plan.id }]);
  });

  it("takes the edge of a link to a renamed item out with an edit based on an older version", async () => {
    const title = named("Older edit renamed");
    const plan = await note(device, title);
    const host = await note(
      device,
      named("Older edit renamed host"),
      `[[${title}]]`,
    );
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([plan.id]);
    const held = value(await device.get(plan.id));
    value(
      await device.update(plan.id, {
        version: held.version,
        properties: { title: `${title} v2` },
      }),
    );
    await drained(device);
    const read = value(await device.get(host.id)).version;
    value(
      await device.update(host.id, {
        version: read,
        properties: { title: named("Older edit renamed host, renamed") },
      }),
    );
    await drained(device);
    value(
      await device.update(host.id, {
        version: read,
        asRead: true,
        properties: { body: "no link" },
      }),
    );
    await drained(device);
    expect(
      (await unsent(device))
        .filter((write) => write.kind === "delete_edge")
        .map((write) => [write.item_id, write.to_id]),
      "the edit's answer was read without what the link it took out named",
    ).toEqual([[host.id, plan.id]]);
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([]);
  });

  it("reads a link another device takes out and puts back by the titles, not by the item the link taken out named", async () => {
    const title = named("Put back");
    const plan = await note(device, title);
    const host = await note(
      device,
      named("Put back host"),
      `[[${title}]] [[${plan.id}]]`,
    );
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([plan.id]);
    const held = value(await device.get(plan.id));
    value(
      await device.update(plan.id, {
        version: held.version,
        properties: { title: `${title} v2` },
      }),
    );
    const taker = await note(device, title);
    await drained(device);

    await writtenElsewhere(host.id, `[[${plan.id}]]`);
    value(await device.catchUp());
    await writtenElsewhere(host.id, `[[${title}]] [[${plan.id}]]`);
    await linkedElsewhere(host.id, taker.id);
    value(await device.catchUp());
    expect(
      targets(value(await device.bodyLinks(host.id)).links),
      "a link put back elsewhere was answered with the item the link taken out named",
    ).toEqual([
      { state: "item", id: taker.id },
      { state: "item", id: plan.id },
    ]);
  });

  it("makes an edge for a fresh link by a title another item took, once the server has answered", async () => {
    const title = named("Fresh retitled");
    const plan = await note(device, title);
    const host = await note(
      device,
      named("Fresh retitled host"),
      `[[${title}]]`,
    );
    await drained(device);
    const held = value(await device.get(plan.id));
    value(
      await device.update(plan.id, {
        version: held.version,
        properties: { title: `${title} v2` },
      }),
    );
    const taker = await note(device, title);
    await drained(device);
    const fresh = await note(
      device,
      named("Fresh retitled reader"),
      `[[${title}]]`,
    );
    expect(
      (await unsent(device)).filter(
        (write) => write.kind === "create_edge" && write.item_id === fresh.id,
      ),
      "a title was taken as naming one item before the server was asked",
    ).toEqual([]);
    expect(targets(value(await device.bodyLinks(fresh.id)).links)).toEqual([
      { state: "pending" },
    ]);
    await drained(device);
    expect(await referencesFrom(fresh.id)).toEqual([taker.id]);
    expect(await referencesFrom(host.id)).toEqual([plan.id]);
  });

  it("names the item with an id whatever a referenced item is titled", async () => {
    for (const [label, held, shown] of [
      ["held", true, false],
      ["held alias", true, true],
      ["only the server's", false, false],
      ["only the server's alias", false, true],
    ] as const) {
      const target = await remoteNote(named(`Id target ${label}`));
      const titled = await note(device, target);
      const host = await note(
        device,
        named(`Id host ${label}`),
        `[[${titled.id}]]`,
      );
      await drained(device);
      expect(await referencesFrom(host.id)).toEqual([titled.id]);
      if (held) value(await device.catchUp());
      await setBody(
        device,
        host.id,
        `[[${titled.id}]] [[${target}${shown ? "|shown" : ""}]]`,
      );
      const queued = (await unsent(device)).filter(
        (write) => write.kind === "create_edge" && write.item_id === host.id,
      );
      expect(
        queued.map((write) => write.to_id),
        `the id of an item the copy ${held ? "holds" : "does not hold"} was taken for the item titled with it`,
      ).toEqual(held ? [target] : []);
      expect(targets(value(await device.bodyLinks(host.id)).links)).toEqual([
        { state: "item", id: titled.id },
        held ? { state: "item", id: target } : { state: "pending" },
      ]);
      await drained(device);
      expect(await referencesFrom(host.id)).toEqual([titled.id, target].sort());
      expect(targets(value(await device.bodyLinks(host.id)).links)).toEqual([
        { state: "item", id: titled.id },
        { state: "item", id: target },
      ]);
    }
  });

  it("asks the server for an id the copy does not hold, whatever a referenced item is titled", async () => {
    const absent = uuidv7();
    const titled = await note(device, absent);
    const host = await note(
      device,
      named("Absent id host"),
      `[[${titled.id}]]`,
    );
    await drained(device);
    await setBody(device, host.id, `[[${titled.id}]] [[${absent}]]`);
    expect(targets(value(await device.bodyLinks(host.id)).links)).toEqual([
      { state: "item", id: titled.id },
      { state: "pending" },
    ]);
    await drained(device);
    expect(targets(value(await device.bodyLinks(host.id)).links)).toEqual([
      { state: "item", id: titled.id },
      { state: "missing" },
    ]);
    expect(await referencesFrom(host.id)).toEqual([titled.id]);
  });

  it("stops waiting on a name once another writer takes it out of the body", async () => {
    const host = await note(
      device,
      named("Changed elsewhere host"),
      `[[${named("Never linked")}]]`,
    );
    await drained(device);
    expect(targets(value(await device.bodyLinks(host.id)).links)).toEqual([
      { state: "missing" },
    ]);
    const stored = await client.getItem(host.id);
    expect(stored.ok).toBe(true);
    const changed = await client.updateItem(host.id, {
      version: stored.data.item.version,
      properties: { body: "changed elsewhere" },
    });
    expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
    value(await device.catchUp());
    await remoteNote(named("Never linked"));
    value(await device.catchUp());
    await drained(device);
    expect(
      await referencesFrom(host.id),
      "a name the body no longer carries was linked when its item arrived",
    ).toEqual([]);
    expect(value(await device.bodyLinks(host.id)).links).toEqual([]);
  });
});

describe("embeds", () => {
  it("makes an embed of an image and of a video, by name and by path, a references edge to the file", async () => {
    const dir = scratch();
    mkdirSync(join(dir, "media"));
    const photoName = `photo-${ctx.runId}.png`;
    const clipName = `clip-${ctx.runId}.mp4`;
    writeFileSync(join(dir, photoName), `png ${ctx.runId}`);
    writeFileSync(join(dir, "media", clipName), `mp4 ${ctx.runId}`);
    const photo = value(await device.addFile(join(dir, photoName)))[1];
    const clip = value(await device.addFile(join(dir, "media", clipName)))[1];
    for (const file of [photo, clip]) trackItem(ctx, file.item_id!);
    await drained(device);
    const host = await note(
      device,
      named("Embed host"),
      `![[${photoName}]] and ![](media/${clipName}) and ![[A note]] and ![](${ctx.runId}.md)`,
    );
    expect(
      targets(value(await device.bodyLinks(host.id)).embeds),
      "an embed of a note was read as a file",
    ).toEqual([{ state: "pending" }, { state: "pending" }]);
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual(
      [photo.item_id!, clip.item_id!].sort(),
    );
    expect(
      await attachedTo(host.id),
      "an embed attached its file to the note",
    ).toEqual([]);
    const embeds = value(await device.bodyLinks(host.id)).embeds;
    expect(embeds.map((embed) => [embed.text, embed.target])).toEqual([
      [`![[${photoName}]]`, { state: "item", id: photo.item_id! }],
      [`![](media/${clipName})`, { state: "item", id: clip.item_id! }],
    ]);
    await setBody(device, host.id, `![](${photoName}) ![[${clipName}]]`);
    expect(
      (await unsent(device)).map((write) => write.kind),
      "the same files named another way churned their edges",
    ).toEqual(["update_item"]);
    await drained(device);
    await setBody(device, host.id, `![[${clipName}]]`);
    const deletes = (await unsent(device)).filter(
      (write) => write.kind === "delete_edge",
    );
    expect(deletes.map((write) => [write.item_id, write.to_id])).toEqual([
      [host.id, photo.item_id!],
    ]);
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([clip.item_id!]);
    const kept = await client.getItem(photo.item_id!);
    expect(kept.ok, "taking the embed out took the file item").toBe(true);
    expect(kept.data.item.type).toBe("core.file.image");
  });

  it("binds an embed with a size in a table cell, and one with a Markdown escape in its path, to its file", async () => {
    const dir = scratch();
    const sized = `sized-${ctx.runId}.png`;
    const escaped = `my_pic-${ctx.runId}.png`;
    writeFileSync(join(dir, sized), `sized ${ctx.runId}`);
    writeFileSync(join(dir, escaped), `escaped ${ctx.runId}`);
    const joined = `ab-${ctx.runId}.png`;
    writeFileSync(join(dir, joined), `joined ${ctx.runId}`);
    const joinedFile = value(await device.addFile(join(dir, joined)))[1];
    trackItem(ctx, joinedFile.item_id!);
    const sizedFile = value(await device.addFile(join(dir, sized)))[1];
    const escapedFile = value(await device.addFile(join(dir, escaped)))[1];
    for (const file of [sizedFile, escapedFile]) trackItem(ctx, file.item_id!);
    await drained(device);
    const cell = `![[${sized}\\|200]]`;
    const path = `![](my\\_pic-${ctx.runId}.png)`;
    const table = ["| h | h |", "| - | - |", `| a | ${cell} |`].join("\n");
    const callout = ["> [!note]", ...table.split("\n").map((l) => `> ${l}`)];
    const host = await note(
      device,
      named("Escaped embed host"),
      `${path}\n\n${table}`,
    );
    await drained(device);
    expect(
      await referencesFrom(host.id),
      "an embed with an escaped pipe in a table cell, or an escaped underscore in its path, made no edge to its file",
    ).toEqual([sizedFile.item_id!, escapedFile.item_id!].sort());
    expect(
      value(await device.bodyLinks(host.id)).embeds.map((embed) => [
        embed.text,
        embed.target,
      ]),
    ).toEqual([
      [path, { state: "item", id: escapedFile.item_id! }],
      [cell, { state: "item", id: sizedFile.item_id! }],
    ]);
    const quoted = await note(
      device,
      named("Callout embed host"),
      callout.join("\n"),
    );
    await drained(device);
    expect(await referencesFrom(quoted.id)).toEqual([sizedFile.item_id!]);
    // The witness: the same text outside a table keeps its backslash, and
    // names no file.
    const plain = await note(device, named("Plain embed host"), cell);
    await drained(device);
    expect(
      await referencesFrom(plain.id),
      "an escaped pipe outside a table cell was read as a bar",
    ).toEqual([]);
    expect(value(await device.bodyLinks(plain.id)).embeds).toEqual([]);
    const other = await note(
      device,
      named("Other backslash host"),
      `![](a\\b-${ctx.runId}.png)`,
    );
    await drained(device);
    expect(
      await referencesFrom(other.id),
      "a backslash before a letter was read as an escape",
    ).toEqual([]);

    const numbered = `pic-${ctx.runId} (2).png`;
    writeFileSync(join(dir, numbered), `numbered ${ctx.runId}`);
    const numberedFile = value(await device.addFile(join(dir, numbered)))[1];
    trackItem(ctx, numberedFile.item_id!);
    await drained(device);
    for (const [label, ending] of [
      ["balanced", "(2)"],
      ["escaped", "\\(2\\)"],
    ] as const) {
      const host = await note(
        device,
        named(`Parentheses host ${label}`),
        `![](pic-${ctx.runId}%20${ending}.png)`,
      );
      await drained(device);
      expect(
        await referencesFrom(host.id),
        `a path with ${label} parentheses was not read whole`,
      ).toEqual([numberedFile.item_id!]);
    }
  });

  it("ends an embed path at an escaped question mark or hash and keeps a percent-encoded one in the name", async () => {
    const dir = scratch();
    const marked = `q#h-${ctx.runId}.png`;
    const bare = `q-${ctx.runId}.png`;
    writeFileSync(join(dir, marked), `marked ${ctx.runId}`);
    writeFileSync(join(dir, bare), `bare ${ctx.runId}`);
    const markedFile = value(await device.addFile(join(dir, marked)))[1];
    const bareFile = value(await device.addFile(join(dir, bare)))[1];
    for (const file of [markedFile, bareFile]) trackItem(ctx, file.item_id!);
    await drained(device);
    // `%23` is a `#` in the name; `\#` is still a URL's fragment mark.
    const encoded = await note(
      device,
      named("Percent hash host"),
      `![](q%23h-${ctx.runId}.png)`,
    );
    await drained(device);
    expect(
      await referencesFrom(encoded.id),
      "a percent-encoded # was read as a fragment",
    ).toEqual([markedFile.item_id!]);
    for (const [label, text] of [
      ["an escaped #", `![](q-${ctx.runId}.png\\#frag)`],
      ["an escaped ?", `![](q-${ctx.runId}.png\\?x=1)`],
      ["a bare #", `![](q-${ctx.runId}.png#frag)`],
    ] as const) {
      const host = await note(device, named(`Fragment host ${label}`), text);
      await drained(device);
      expect(
        await referencesFrom(host.id),
        `${label} stayed in the path`,
      ).toEqual([bareFile.item_id!]);
    }
    const cut = await note(
      device,
      named("Cut at escaped mark host"),
      `![](q\\#h-${ctx.runId}.png)`,
    );
    await drained(device);
    expect(
      await referencesFrom(cut.id),
      "an escaped # was kept in the path",
    ).toEqual([]);
  });

  it("embeds an attached file by the text the attach answers, and references it beside the attachment", async () => {
    const dir = scratch();
    const name = `pasted-${ctx.runId}.png`;
    writeFileSync(join(dir, name), `pasted ${ctx.runId}`);
    const host = await note(device, named("Attach host"));
    const first = value(await device.attach(host.id, join(dir, name)));
    const second = value(await device.attach(host.id, join(dir, name)));
    const files = [first.item.item_id!, second.item.item_id!];
    for (const file of files) trackItem(ctx, file);
    const texts = [];
    for (const file of files) {
      texts.push(value(await device.embedText(host.id, file)).embed);
    }
    expect(texts).toEqual([`![[${name}]]`, `![[pasted-${ctx.runId} 2.png]]`]);
    expect(
      [first.embed, second.embed],
      "the attach did not answer the text that embeds the file it attached",
    ).toEqual(texts);
    const before = (await unsent(device)).length;
    await setBody(device, host.id, texts.join("\n"));
    const after = (await unsent(device)).slice(before);
    expect(
      after.map((write) => [write.kind, write.item_id, write.to_id]),
      "an embed made an edge other than its reference",
    ).toEqual([
      ["update_item", host.id, null],
      ...files.map((file) => ["create_edge", host.id, file]),
    ]);
    expect(targets(value(await device.bodyLinks(host.id)).embeds)).toEqual(
      files.map((id) => ({ state: "item", id })),
    );
    await drained(device);
    expect(await attachedTo(host.id)).toEqual([...files].sort());
    expect(await referencesFrom(host.id)).toEqual([...files].sort());

    await setBody(device, host.id, texts[1]!);
    expect(
      (await unsent(device))
        .filter((write) => write.kind === "delete_edge")
        .map((write) => [write.item_id, write.to_id]),
      "taking the embed out deleted more than its reference",
    ).toEqual([[host.id, files[0]!]]);
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([files[1]!]);
    expect(
      await attachedTo(host.id),
      "taking the embed out took the file's attachment",
    ).toEqual([...files].sort());
    const refused = await device.embedText(host.id, host.id);
    expect(refused.ok, "a note was given embed text").toBe(false);
    if (!refused.ok) expect(refused.refusal.code).toBe("invalid");
    const elsewhere = await note(device, named("Unattached host"));
    const unattached = await device.embedText(elsewhere.id, files[0]!);
    expect(
      unattached.ok,
      "a file was given embed text in an item it is not attached to",
    ).toBe(false);
    if (!unattached.ok) {
      expect(unattached.refusal.code).toBe("invalid");
      expect(unattached.refusal.raw).toContain("not attached");
    }
  });

  it("keeps a title its caller gives, and answers no embed text where that title is shared", async () => {
    const dir = scratch();
    const name = `given-${ctx.runId}.png`;
    writeFileSync(join(dir, name), `given ${ctx.runId}`);
    const host = await note(device, named("Given title host"));
    const first = value(await device.attach(host.id, join(dir, name)));
    const given = value(
      await device.attach(host.id, join(dir, name), { title: name }),
    );
    for (const file of [first, given]) trackItem(ctx, file.item.item_id!);
    // The witness: an attach whose title names its file alone answers one.
    expect(first.embed).toBe(`![[${name}]]`);
    expect(
      value(await device.get(given.item.item_id!)).properties.title,
      "the title the caller gave was changed",
    ).toBe(name);
    expect(
      given.embed,
      "the attach answered embed text that names two attachments",
    ).toBeNull();
  });

  it("reads an embed as the file attached to the item before other file items of that name", async () => {
    const dir = scratch();
    const name = `shared-${ctx.runId}.png`;
    writeFileSync(join(dir, name), `shared ${ctx.runId}`);
    const standalone = value(await device.addFile(join(dir, name)))[1];
    trackItem(ctx, standalone.item_id!);
    const host = await note(device, named("Lookup host"));
    const attached = value(await device.attach(host.id, join(dir, name)));
    trackItem(ctx, attached.item.item_id!);
    await drained(device);
    await setBody(device, host.id, `![[${name}]]`);
    expect(
      (await unsent(device)).map((write) => [write.kind, write.to_id]),
      "the embed made an edge to another file of the name",
    ).toEqual([
      ["update_item", null],
      ["create_edge", attached.item.item_id!],
    ]);
    expect(targets(value(await device.bodyLinks(host.id)).embeds)).toEqual([
      { state: "item", id: attached.item.item_id! },
    ]);
    // The witness: in an item with no attachment of the name, both files
    // answer to it.
    const other = await note(
      device,
      named("Unattached lookup host"),
      `![[${name}]]`,
    );
    await drained(device);
    expect(targets(value(await device.bodyLinks(other.id)).embeds)).toEqual([
      { state: "ambiguous" },
    ]);
  });
});

describe("between writers", () => {
  it("settles an edge two copies both made as one, and leaves no refusal", async () => {
    const other = await copy();
    const target = await remoteNote(named("Raced"));
    const host = await note(device, named("Race host"));
    await drained(device);
    value(await other.catchUp());
    value(await device.catchUp());
    await setBody(device, host.id, `[[${target}]]`);
    await setBody(other, host.id, `[[${target}]] too`);
    await drained(device);
    const report = await drained(other);
    const duplicate = report.verdicts.find(
      (verdict) => verdict.kind === "create_edge",
    );
    expect(duplicate?.verdict).toBe("refused");
    expect(
      value(await other.queue()).filter(
        (write) => write.kind === "create_edge",
      ),
      "a duplicate edge stayed in the queue to discard",
    ).toEqual([]);
    expect(await referencesFrom(host.id)).toEqual([target]);
    value(await other.catchUp());
    expect(targets(value(await other.bodyLinks(host.id)).links)).toEqual([
      { state: "item", id: target },
    ]);
  });

  it("adds each embed's reference once on each copy, keeps the attachment an earlier embed made, and settles two copies' references as one", async () => {
    const dir = scratch();
    const name = `earlier-${ctx.runId}.png`;
    writeFileSync(join(dir, name), `earlier ${ctx.runId}`);
    const file = value(await device.addFile(join(dir, name)))[1].item_id!;
    trackItem(ctx, file);
    await drained(device);
    const host = await remoteNote(named("Earlier embed host"));
    await writtenElsewhere(host, `![[${name}]]`);
    const attachment = await client.createEdge({
      from_id: file,
      to_id: host,
      edge_type: "attached-to",
    });
    expect(attachment.ok, JSON.stringify(attachment.error)).toBe(true);
    expect(
      await referencesFrom(host),
      "the earlier state already holds the reference",
    ).toEqual([]);

    const [first, second] = [await copy(), await copy()];
    await drained(first);
    const report = await drained(second);
    expect(
      report.verdicts.find((verdict) => verdict.kind === "create_edge")
        ?.verdict,
      "the second copy did not read the body again, so the one edge below says nothing about two",
    ).toBe("refused");
    expect(
      value(await second.queue()).filter(
        (write) => write.kind === "create_edge",
      ),
      "a duplicate reference stayed in the queue to discard",
    ).toEqual([]);
    expect(await referencesFrom(host)).toEqual([file]);
    expect(
      await attachedTo(host),
      "reading the body again took the attachment away",
    ).toEqual([file]);

    await drained(first);
    expect(await unsent(first)).toEqual([]);
  });

  it("sends no edge write whose body lost to another device's, and keeps the edge the kept body names", async () => {
    const other = await copy();
    const target = await note(device, named("Contested target"));
    const host = await note(
      device,
      named("Contested host"),
      `[[${named("Contested target")}]] and text`,
    );
    await drained(device);
    value(await other.catchUp());
    await setBody(device, host.id, "text alone");
    expect(
      (await unsent(device)).map((write) => write.kind),
      "taking the link out queued no delete",
    ).toEqual(["update_item", "delete_edge"]);
    await setBody(
      other,
      host.id,
      `[[${named("Contested target")}]] and text, edited elsewhere`,
    );
    await drained(other);
    const report = await drained(device);
    expect(
      report.verdicts.find((verdict) => verdict.kind === "update_item")
        ?.verdict,
    ).toBe("conflicted");
    expect(
      report.verdicts.find((verdict) => verdict.kind === "delete_edge")
        ?.verdict,
    ).toBe("refused");
    expect(await referencesFrom(host.id)).toEqual([target.id]);
    expect(
      value(await device.queue()).filter(
        (write) => write.kind === "delete_edge" && write.verdict === "refused",
      ),
      "an edge write a lost body made stayed in the queue to discard",
    ).toEqual([]);
    value(await device.catchUp());
    expect(targets(value(await device.bodyLinks(host.id)).links)).toEqual([
      { state: "item", id: target.id },
    ]);
  });

  it("sends no edge write from a body sent to the conflicted copy an edit ahead of it made, and keeps the edge the kept body names", async () => {
    const other = await copy();
    const target = await note(device, named("Followed target"));
    await note(device, named("Followed later target"));
    const host = await note(
      device,
      named("Followed host"),
      `[[${named("Followed target")}]] and text`,
    );
    await drained(device);
    value(await other.catchUp());
    await setBody(device, host.id, "text alone");
    // Made over the first edit's body, so it follows that edit's copy.
    await setBody(device, host.id, `[[${named("Followed later target")}]]`);
    // The link names a row the copy looks up as the drain begins.
    expect((await unsent(device)).map((write) => write.kind)).toEqual([
      "update_item",
      "delete_edge",
      "update_item",
    ]);
    await setBody(
      other,
      host.id,
      `[[${named("Followed target")}]] and text, edited elsewhere`,
    );
    await drained(other);
    const report = await drained(device);
    const edits = report.verdicts.filter(
      (verdict) => verdict.kind === "update_item",
    );
    expect(edits.map((verdict) => verdict.verdict)).toEqual([
      "conflicted",
      "accepted",
    ]);
    const conflicted = edits[0]?.conflicted_copy_id;
    expect(conflicted).toEqual(expect.any(String));
    trackItem(ctx, String(conflicted));
    expect(edits[1]?.item_id).toBe(conflicted);
    expect(
      report.verdicts.find(
        (verdict) =>
          verdict.kind === "create_edge" && verdict.item_id === host.id,
      )?.verdict,
      "the edge the body sent to the conflicted copy asked for was not taken out",
    ).toBe("refused");
    expect(
      await referencesFrom(host.id),
      "an edge from a body the item does not hold reached the item",
    ).toEqual([target.id]);
    expect(
      value(await device.queue()).filter(
        (write) =>
          write.kind === "create_edge" &&
          write.item_id === host.id &&
          write.verdict === "refused",
      ),
      "an edge write a body sent to the conflicted copy made stayed in the queue to discard",
    ).toEqual([]);
  });

  it("draws the links of text sent to a conflicted copy from that copy", async () => {
    const target = await note(device, named("Copy target"));
    await drained(device);
    const link = `[[${named("Copy target")}]]`;
    for (const answered of [true, false]) {
      const at = `the conflict answered first ${String(answered)}`;
      const host = await note(device, named(`Copy host ${String(answered)}`));
      await drained(device);
      const { version } = value(await device.get(host.id));
      const save = async (body: string) =>
        value(
          await device.update(host.id, {
            version,
            properties: { body },
            asRead: true,
          }),
        );
      await save("mine");
      await writtenElsewhere(host.id, "theirs");
      if (answered) await drained(device);
      const saved = await save(`mine ${link}`);
      await drained(device);
      value(await device.catchUp());
      await drained(device);

      const copy = (
        value(await device.queue()).find((write) => write.id === saved.id) ?? {}
      ).item_id;
      trackItem(ctx, String(copy));
      expect(copy, at).not.toBe(host.id);
      expect(await referencesFrom(String(copy)), at).toEqual([target.id]);
      expect(await referencesFrom(host.id), at).toEqual([]);
    }
  });

  it("waits offline, and resolves and sends at the drain after reconnecting", async () => {
    let down = false;
    const proxy: Server = createServer(async (request, response) => {
      if (down) {
        request.socket.destroy();
        return;
      }
      try {
        const bytes: Buffer[] = [];
        for await (const chunk of request) bytes.push(Buffer.from(chunk));
        const body = Buffer.concat(bytes);
        const headers = new Headers();
        for (const [name, header] of Object.entries(request.headers)) {
          if (
            header !== undefined &&
            ![
              "host",
              "connection",
              "transfer-encoding",
              "content-length",
            ].includes(name)
          )
            headers.set(
              name,
              Array.isArray(header) ? header.join(", ") : header,
            );
        }
        const upstream = await fetch(
          `${apiUrl.replace(/\/$/, "")}${request.url}`,
          {
            method: request.method,
            headers,
            ...(body.length ? { body } : {}),
          },
        );
        const returned = Object.fromEntries(upstream.headers);
        delete returned["content-length"];
        delete returned["content-encoding"];
        response.writeHead(upstream.status, returned);
        if (!upstream.body) response.end();
        else {
          const stream = Readable.fromWeb(
            upstream.body as import("node:stream/web").ReadableStream,
          );
          stream.on("error", () => response.destroy());
          response.on("close", () => stream.destroy());
          stream.pipe(response);
        }
      } catch {
        response.destroy();
      }
    });
    await new Promise<void>((resolve) => proxy.listen(0, "127.0.0.1", resolve));
    try {
      const address = proxy.address();
      if (!address || typeof address === "string")
        throw new Error("no proxy port");
      const offline = await copy(`http://127.0.0.1:${address.port}`);
      const target = await remoteNote(named("Reached"));
      value(await offline.catchUp());
      down = true;
      const host = await note(
        offline,
        named("Offline host"),
        `[[${named("Reached")}]]`,
      );
      const away = value(await offline.drain());
      expect(
        away.unavailable,
        "the drain reached a server that was down",
      ).not.toBeNull();
      expect(targets(value(await offline.bodyLinks(host.id)).links)).toEqual([
        { state: "pending" },
      ]);
      down = false;
      await drained(offline);
      expect(await referencesFrom(host.id)).toEqual([target]);
      expect(targets(value(await offline.bodyLinks(host.id)).links)).toEqual([
        { state: "item", id: target },
      ]);
    } finally {
      await new Promise<void>((resolve) => proxy.close(() => resolve()));
    }
  });

  it("agrees with a folder on the same item, and neither repeats the other's edge", async () => {
    const dir = scratch();
    const folder = new CliFolder(dir, {
      binary: requireBinary(),
      url: apiUrl,
      key: apiKey,
      registry: join(dir, "registry.json"),
    });
    const settings = await client.createFolder({
      title: named("Body edges folder"),
      query: { types: ["core.note"], filter: `source eq "${ctx.source}"` },
    });
    expect(settings.ok, JSON.stringify(settings.error)).toBe(true);
    trackFolder(ctx, settings.data.item.id);
    const target = await note(device, named("Shared target"));
    const other = await note(device, named("Shared other"));
    const host = await note(
      device,
      named("Shared host"),
      `[[${named("Shared target")}]]`,
    );
    await drained(device);
    value(await folder.add(settings.data.item.id));
    value(await folder.hydrate());
    value(await folder.pull());
    const path = join(dir, `${named("Shared host")}.md`);
    let text = readFileSync(path, "utf8");
    expect(text).toContain(`[[${named("Shared target")}]]`);
    expect(text, "a line repeats the body's link").not.toContain("references:");
    writeFileSync(
      path,
      text.replace(
        `[[${named("Shared target")}]]`,
        `[[${named("Shared target")}]] [[${named("Shared other")}]]`,
      ),
    );
    const pushed = value(await folder.push());
    expect(pushed.scan.flagged).toEqual([]);
    expect(await referencesFrom(host.id)).toEqual([target.id, other.id].sort());
    value(await device.catchUp());
    expect(targets(value(await device.bodyLinks(host.id)).links)).toEqual([
      { state: "item", id: target.id },
      { state: "item", id: other.id },
    ]);
    await setBody(device, host.id, `[[${named("Shared other")}]]`);
    expect(
      (await unsent(device)).map((write) => write.kind),
      "the copy made again an edge the folder made",
    ).toEqual(["update_item", "delete_edge"]);
    await drained(device);
    expect(await referencesFrom(host.id)).toEqual([other.id]);
    value(await folder.push());
    text = readFileSync(path, "utf8");
    expect(text).not.toContain(`[[${named("Shared target")}]]`);
    expect(text).not.toContain("references:");
  });
});
