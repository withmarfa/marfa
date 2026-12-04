import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { cleanup, trackItem, trackType } from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { cliContext, unique } from "./harness.js";
import type { CliContext, ItemEnvelope } from "./harness.js";
import { transferKit } from "./transfer-support.js";
import type { Hooks, Kit } from "./transfer-support.js";

interface Edge {
  id: string;
  edge_type: string;
  to_id: string;
  properties: Record<string, unknown>;
}

let c: CliContext;
let k: Kit;
let companyType: string;
let contactType: string;

const front = (hooks: Hooks) => k.front(hooks);
const write = (text: string) => k.write("contacts.csv", text);

async function register(id: string, fields: Record<string, unknown>) {
  await c.cli.json([
    "types",
    "register",
    "--body",
    JSON.stringify({ id, fields }),
  ]);
  trackType(c.ctx, id);
}

async function create(type: string, props: string[]): Promise<string> {
  const made = await c.cli.json<ItemEnvelope>([
    "items",
    "create",
    "--type",
    type,
    ...props.flatMap((prop) => ["--prop", prop]),
  ]);
  trackItem(c.ctx, made.item.id);
  return made.item.id;
}

/** A company with a title and domain of its own, so each test finds only its own. */
async function company(): Promise<{
  id: string;
  title: string;
  domain: string;
}> {
  const title = unique("Acme");
  const domain = `${unique("acme")}.example`;
  const id = await create(companyType, [`title=${title}`, `domain=${domain}`]);
  return { id, title, domain };
}

async function edgesFrom(item: string): Promise<Edge[]> {
  const listed = await c.cli.json<{ data: Edge[] }>(["items", "edges", item]);
  return listed.data;
}

async function contact(name: string, key: string): Promise<string> {
  const listed = await c.cli.json<{
    data: { id: string; source_id: string }[];
  }>([
    "items",
    "list",
    "--type",
    contactType,
    "--source",
    `import:${contactType}/${name}`,
    "--limit",
    "100",
  ]);
  const found = listed.data.find((item) => item.source_id === key);
  expect(found, `no contact with the key ${key}`).toBeDefined();
  return found!.id;
}

function options(name: string, links: string[]): string[] {
  return [
    "--type",
    contactType,
    "--as",
    name,
    "--match-key",
    "ID",
    ...links.flatMap((link) => ["--link", link]),
    "--yes",
  ];
}

interface Linked {
  action: string;
  edge_type: string;
  to_id?: string;
  from_to_id?: string;
}

const links = (run: Awaited<ReturnType<Kit["importing"]>>["run"]) =>
  run.preview.records.map(
    (record) => (record as unknown as { links: Linked[] }).links,
  );

beforeAll(async () => {
  c = await cliContext("items-links");
  k = transferKit(c, tempFolder("marfa-cli-items-links-"));
  companyType = `user.${unique("cli-link-company")}`;
  contactType = `user.${unique("cli-link-contact")}`;
  await register(companyType, {
    title: { type: "string" },
    domain: { type: "string" },
  });
  await register(contactType, { title: { type: "string" } });
});

afterAll(async () => {
  k.close();
  await cleanup(c.ctx);
});

describe("items import with --link", () => {
  it("links each item to the one its cell names by title, by a field and by a source id, and a second run changes nothing", async () => {
    const byTitle = await company();
    const byField = await company();
    const companies = unique("companies");
    const loaded = await k.importing("items", c.cli, [
      "--type",
      companyType,
      "--as",
      companies,
      "--match-key",
      "Ref",
      "--yes",
      write(`Ref,Title\nR1,${unique("Initech")}\n`),
    ]);
    expect(loaded.code).toBe(0);
    const bySource = loaded.run.report!.undo.created_items[0]!;
    const name = unique("contacts");
    const args = [
      ...options(name, [
        `Employer=about:${companyType}`,
        `Domain=references:${companyType}/domain`,
        `Ref=derived-from:import:${companyType}/${companies}`,
      ]),
      write(
        `ID,Title,Employer,Domain,Ref\n1,Ada,${byTitle.title.toUpperCase()},${byField.domain},R1\n`,
      ),
    ];
    const first = await k.importing("items", c.cli, args);
    expect(first.code, first.stderr).toBe(0);
    expect(first.run.report).toMatchObject({ created: 1, complete: true });

    const ada = await contact(name, "1");
    const held = await edgesFrom(ada);
    expect(held.map((edge) => [edge.edge_type, edge.to_id]).sort()).toEqual([
      ["about", byTitle.id],
      ["derived-from", bySource],
      ["references", byField.id],
    ]);
    for (const edge of held)
      expect(edge.properties.import_source).toBe(
        `import:${contactType}/${name}`,
      );

    const again = await k.importing("items", c.cli, args);
    expect(again.code).toBe(0);
    expect(again.run.preview.counts).toMatchObject({
      unchanged: 1,
      changed: 0,
    });
    expect(await edgesFrom(ada)).toEqual(held);
  });

  it("refuses a record whose cell names no item or more than one, and saves the others", async () => {
    const one = await company();
    const twin = unique("Twin");
    await create(companyType, [`title=${twin}`]);
    await create(companyType, [`title=${twin}`]);
    const name = unique("unfound");
    const { code, run } = await k.importing("items", c.cli, [
      ...options(name, [`Employer=about:${companyType}`]),
      write(
        `ID,Title,Employer\n1,Ada,${one.title}\n2,Grace,${unique("Nobody")}\n3,Mary,${twin}\n`,
      ),
    ]);
    expect(code).toBe(1);
    expect(run.preview.records.map((record) => record.outcome)).toEqual([
      "new",
      "refused",
      "refused",
    ]);
    expect(run.preview.records[1]!.reasons![0]).toContain("finds no");
    expect(run.preview.records[2]!.reasons![0]).toContain("finds 2 items");
    expect(run.report).toMatchObject({ created: 1 });
  });

  it("moves or replaces the links it wrote when the file names another item, and leaves an edge it did not write", async () => {
    const [old, next, mine] = [
      await company(),
      await company(),
      await company(),
    ];
    // `about` takes many edges, so one is replaced; `in-thread` holds one, so it is moved.
    for (const edgeType of ["about", "in-thread"]) {
      const name = unique("moving");
      const args = options(name, [`Employer=${edgeType}:${companyType}`]);
      const first = await k.importing("items", c.cli, [
        ...args,
        write(`ID,Title,Employer\n1,Ada,${old.title}\n`),
      ]);
      expect(first.code, first.stderr).toBe(0);
      const ada = await contact(name, "1");
      const made = (await edgesFrom(ada))[0]!;
      await c.cli.json([
        "edges",
        "create",
        "--from-id",
        ada,
        "--to-id",
        mine.id,
        "--type",
        "references",
      ]);

      const second = await k.importing("items", c.cli, [
        ...args,
        write(`ID,Title,Employer\n1,Ada,${next.title}\n`),
      ]);
      expect(second.code, second.stderr).toBe(0);
      expect(second.run.report).toMatchObject({ updated: 1, complete: true });
      const planned = links(second.run)[0]!;
      const held = await edgesFrom(ada);
      expect(held.map((edge) => [edge.edge_type, edge.to_id]).sort()).toEqual(
        [
          [edgeType, next.id],
          ["references", mine.id],
        ].sort(),
      );
      if (edgeType === "in-thread") {
        expect(planned).toMatchObject([
          { action: "move", from_to_id: old.id, to_id: next.id },
        ]);
        expect(held.find((edge) => edge.edge_type === edgeType)!.id).toBe(
          made.id,
        );
      } else {
        expect(planned).toMatchObject([
          { action: "add", to_id: next.id },
          { action: "remove", from_to_id: old.id },
        ]);
      }
    }
  });

  it("removes the links it wrote for a blank cell only under --blanks clear", async () => {
    const [theirs, mine] = [await company(), await company()];
    const name = unique("blank");
    const args = options(name, [`Employer=about:${companyType}`]);
    const first = await k.importing("items", c.cli, [
      ...args,
      write(`ID,Title,Employer\n1,Ada,${theirs.title}\n`),
    ]);
    expect(first.code, first.stderr).toBe(0);
    const ada = await contact(name, "1");
    await c.cli.json([
      "edges",
      "create",
      "--from-id",
      ada,
      "--to-id",
      mine.id,
      "--type",
      "about",
    ]);
    const blank = write("ID,Title,Employer\n1,Ada,\n");

    const kept = await k.importing("items", c.cli, [...args, blank]);
    expect(kept.code).toBe(0);
    expect(await edgesFrom(ada)).toHaveLength(2);

    const cleared = await k.importing("items", c.cli, [
      ...args,
      "--blanks",
      "clear",
      blank,
    ]);
    expect(cleared.code, cleared.stderr).toBe(0);
    expect((await edgesFrom(ada)).map((edge) => edge.to_id)).toEqual([mine.id]);
  });

  it("refuses to name another item where an item holds one edge and the import did not write it", async () => {
    const [held, named] = [await company(), await company()];
    const name = unique("held");
    const args = options(name, [`Employer=in-thread:${companyType}`]);
    const first = await k.importing("items", c.cli, [
      ...args,
      write("ID,Title,Employer\n1,Ada,\n"),
    ]);
    expect(first.code, first.stderr).toBe(0);
    const ada = await contact(name, "1");
    await c.cli.json([
      "edges",
      "create",
      "--from-id",
      ada,
      "--to-id",
      held.id,
      "--type",
      "in-thread",
    ]);

    const { code, run } = await k.importing("items", c.cli, [
      ...args,
      write(`ID,Title,Employer\n1,Ada,${named.title}\n`),
    ]);
    expect(code).toBe(1);
    expect(run.preview.records[0]!.reasons![0]).toContain("did not write");
    expect((await edgesFrom(ada)).map((edge) => edge.to_id)).toEqual([held.id]);
  });

  it("keeps a link edited just before its removal arrives, reports it as changed since the preview and removes the others", async () => {
    const employer = await company();
    const name = unique("edited");
    const args = options(name, [`Employer=about:${companyType}`]);
    const first = await k.importing("items", c.cli, [
      ...args,
      write(
        `ID,Title,Employer\n1,Ada,${employer.title}\n2,Grace,${employer.title}\n`,
      ),
    ]);
    expect(first.code, first.stderr).toBe(0);
    const [ada, grace] = [await contact(name, "1"), await contact(name, "2")];
    let edited: string | undefined;
    // The edit lands after the import's last read of the link.
    const proxy = await front({
      before: async (method, path) => {
        if (method !== "DELETE" || edited !== undefined) return;
        edited = path.split("?")[0]!.split("/").pop()!;
        await c.cli.json([
          "edges",
          "update",
          edited,
          "--version",
          "1",
          "--properties",
          '{"note":"kept"}',
        ]);
      },
    });
    const { code, run } = await k.importing("items", c.cli.at(proxy), [
      ...args,
      "--blanks",
      "clear",
      write("ID,Title,Employer\n1,Ada,\n2,Grace,\n"),
    ]);
    expect(code).toBe(1);
    expect(run.report).toMatchObject({
      updated: 1,
      complete: false,
    });
    expect(run.report!.changed_since_preview).toHaveLength(1);
    expect(run.report!.undo).toMatchObject({
      removed_links: [expect.anything()],
    });
    const held = [...(await edgesFrom(ada)), ...(await edgesFrom(grace))];
    expect(held.map((edge) => edge.id)).toEqual([edited]);
  });

  it("reports a link Marfa refuses beside the saved record, exits 1 and prints the command that finishes it", async () => {
    const gone = await company();
    const name = unique("refused");
    let trashed = false;
    const proxy = await front({
      before: async (method, path) => {
        if (method === "POST" && path === "/edges/bulk" && !trashed) {
          trashed = true;
          await c.cli.json(["items", "trash", gone.id]);
        }
      },
    });
    const link = `Employer=about:${companyType}`;
    const { code, run } = await k.importing("items", c.cli.at(proxy), [
      ...options(name, [link]),
      write(`ID,Title,Employer\n1,Ada,${gone.title}\n`),
    ]);
    expect(trashed).toBe(true);
    expect(code).toBe(1);
    expect(run.report).toMatchObject({
      created: 1,
      complete: false,
      links_not_written: [{ key: "1" }],
    });
    expect(run.report!.finish!.command).toContain("--link");
  });
});
