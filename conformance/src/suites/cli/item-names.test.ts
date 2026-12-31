import { join } from "node:path";
import { afterAll, beforeAll, expect, it } from "vitest";
import { cleanup, trackEdge, trackItem, trackView } from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { Cli, cliContext, requireBinary, unique } from "./harness.js";
import type { CliContext, ItemEnvelope } from "./harness.js";
import { transferKit } from "./transfer-support.js";
import type { Kit } from "./transfer-support.js";

let c: CliContext;
let dir: string;
let k: Kit;
let word: string;
/** A note named by a body that holds Markdown, and a comment on a note. */
let marked: string;
let comment: string;
let host: string;
let view: string;

async function note(properties: Record<string, unknown>): Promise<string> {
  const made = await c.cli.json<ItemEnvelope>([
    "items",
    "create",
    "--type",
    "core.note",
    "--properties",
    JSON.stringify(properties),
  ]);
  trackItem(c.ctx, made.item.id);
  return made.item.id;
}

beforeAll(async () => {
  c = await cliContext("item-names");
  dir = tempFolder("marfa-cli-item-names-");
  k = transferKit(c, dir);
  word = unique("names").replaceAll("-", "");
  marked = await note({ body: `# Trip **${word}**\nMonday` });
  host = await note({ title: `Plan ${word}`, body: "the plan" });
  comment = await note({ body: `Looks good ${word}` });
  const edge = await c.cli.json<{ edge: { id: string } }>([
    "edges",
    "create",
    "--from-id",
    comment,
    "--to-id",
    host,
    "--type",
    "comments-on",
  ]);
  trackEdge(c.ctx, edge.edge.id);
  const made = await c.cli.json<ItemEnvelope>([
    "views",
    "create",
    "--title",
    unique("names-view"),
    "--query",
    JSON.stringify({ types: ["core.note"] }),
  ]);
  view = made.item.id;
  trackView(c.ctx, view);
});

afterAll(async () => {
  k?.close();
  await cleanup(c.ctx);
});

/** The line of a table that begins with, or names, the item. */
function row(table: string, id: string): string {
  const line = table.split("\n").find((held) => held.includes(id));
  expect(line, `${id} in ${table}`).toBeDefined();
  return line!.trimEnd();
}

function expectNamed(table: string): void {
  expect(row(table, marked)).toContain(`Trip ${word}`);
  expect(row(table, marked)).not.toContain("**");
  expect(row(table, comment)).toContain(`Comment On Plan ${word}`);
}

async function table(cli: Cli, args: string[]): Promise<string> {
  const out = await cli.run(args);
  expect(out.code, out.stderr).toBe(0);
  return out.stdout;
}

it("names each item in every item list by Marfa's rule", async () => {
  const ids = [marked, comment];
  for (const args of [
    ["items", "list", "--type", "core.note", "--limit", "100"],
    ["search", word],
    ["views", "items", view, "--limit", "100"],
    ["items", "bulk-get", ...ids],
    ["items", "lookup", "--type", "core.note", "--id", marked, "--id", comment],
  ]) {
    expectNamed(await table(c.cli, args));
  }
  const links = await table(c.cli, ["items", "edges", comment]);
  expect(row(links, host)).toContain(`Plan ${word}`);
});

it("names each item in a copy's lists by the same rule", async () => {
  const device = ["device", "--db", join(dir, "copy")];
  await c.cli.json([
    ...device,
    "hydrate",
    "--type",
    "core.note",
    "--tier",
    "library",
  ]);
  expectNamed(await table(c.cli, [...device, "items", "list"]));
  expectNamed(await table(c.cli, [...device, "search", word]));
});

it("asks for no display under --json", async () => {
  const asked: string[] = [];
  const url = await k.front({
    before: async (_method, path, sent) => {
      asked.push(path + sent.body);
      return false;
    },
  });
  const cli = new Cli(requireBinary(), url, c.apiKey);
  const page = await cli.json<{ data: Record<string, unknown>[] }>([
    "items",
    "list",
    "--type",
    "core.note",
  ]);
  expect(page.data.length).toBeGreaterThan(0);
  expect(page.data.every((item) => !("display" in item))).toBe(true);
  // The witness: the same list as a table asks for it.
  await table(cli, ["items", "list", "--type", "core.note"]);
  expect(asked.filter((sent) => sent.includes("display"))).toHaveLength(1);
});

it("lists the items of a server that refuses display, naming each by its own fields", async () => {
  let refused = 0;
  const url = await k.front({
    reply: async (_method, path, sent) => {
      if (!(path + sent.body).includes("display")) return;
      refused += 1;
      return {
        status: 400,
        body: {
          error: {
            code: "validation_error",
            message: "include does not take display",
            details: { field: "include" },
          },
        },
      };
    },
  });
  const cli = new Cli(requireBinary(), url, c.apiKey);
  for (const args of [
    ["items", "list", "--type", "core.note", "--limit", "100"],
    ["search", word],
    ["items", "bulk-get", marked, comment],
  ]) {
    const listed = await table(cli, args);
    expect(row(listed, marked)).toContain(`Trip ${word}`);
    // No host can be named here, so the comment is named by its own words.
    expect(row(listed, comment)).toContain(`Looks good ${word}`);
  }
  expect(refused).toBe(3);
});
