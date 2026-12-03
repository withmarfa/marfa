import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { cleanup, trackItem } from "../../utils/setup.js";
import { cliContext, unique } from "./harness.js";
import type { CliContext, ItemEnvelope } from "./harness.js";

let c: CliContext;

beforeAll(async () => {
  c = await cliContext("items");
});

afterAll(async () => {
  await cleanup(c.ctx);
});

describe("items from the terminal", () => {
  it("trashes only the items trash-named names, judging the version after an @", async () => {
    const make = async (): Promise<string> => {
      const made = await c.cli.json<ItemEnvelope>([
        "items",
        "create",
        "--type",
        "core.note",
        "--prop",
        `title=${unique("cli-named")}`,
      ]);
      trackItem(c.ctx, made.item.id);
      return made.item.id;
    };
    const [parent, child, other] = [await make(), await make(), await make()];
    await c.cli.json([
      "edges",
      "create",
      "--from-id",
      parent,
      "--to-id",
      child,
      "--type",
      "parent-of",
    ]);

    const stale = await c.cli.refused([
      "items",
      "trash-named",
      other,
      `${parent}@9`,
    ]);
    expect(stale.envelope.error.server?.code).toBe("version_conflict");

    await c.cli.json(["items", "trash-named", `${parent}@1`, other]);
    const states: string[] = [];
    for (const id of [parent, child, other])
      states.push(
        (await c.cli.json<ItemEnvelope>(["items", "get", id])).item.state,
      );
    expect(states).toEqual(["trashed", "active", "trashed"]);
  });

  it("creates, reads, updates under the version read, tags, finds and lists a note", async () => {
    const title = unique("cli-note");
    const created = await c.cli.json<ItemEnvelope>([
      "items",
      "create",
      "--type",
      "core.note",
      "--prop",
      `title=${title}`,
      "--prop",
      "body=written from the terminal",
      "--tag",
      "cli",
    ]);
    trackItem(c.ctx, created.item.id);
    expect(created.item.type).toBe("core.note");
    expect(created.item.version).toBe(1);
    expect(created.item.properties.title).toBe(title);
    expect(created.metadata?.tags).toEqual(["cli"]);

    const read = await c.cli.json<ItemEnvelope>([
      "items",
      "get",
      created.item.id,
    ]);
    expect(read.item.id).toBe(created.item.id);
    expect(read.item.properties.body).toBe("written from the terminal");

    const updated = await c.cli.json<ItemEnvelope>([
      "items",
      "update",
      created.item.id,
      "--version",
      "1",
      "--prop",
      "status=done",
    ]);
    expect(updated.item.version).toBe(2);
    expect(updated.item.properties.status).toBe("done");
    expect(updated.item.properties.title).toBe(title);

    const stale = await c.cli.refused([
      "items",
      "update",
      created.item.id,
      "--version",
      "1",
      "--prop",
      "status=again",
    ]);
    expect(stale.code).toBe(1);
    expect(stale.envelope.exit).toBe(1);
    expect(stale.envelope.error.code).toBe("conflict");
    expect(stale.envelope.error.server?.status).toBe(409);
    expect(stale.envelope.error.server?.code).toBe("version_conflict");

    const tagged = await c.cli.json<{ tags: string[] }>([
      "items",
      "tags",
      "add",
      created.item.id,
      "alpha",
      "beta",
    ]);
    expect(tagged.tags.sort()).toEqual(["alpha", "beta", "cli"]);
    const untagged = await c.cli.json<{ tags: string[] }>([
      "items",
      "tags",
      "remove",
      created.item.id,
      "alpha",
    ]);
    expect(untagged.tags.sort()).toEqual(["beta", "cli"]);

    const found = await c.cli.json<{
      data: Array<{ item: { id: string } }>;
    }>(["search", title]);
    expect(found.data.map((hit) => hit.item.id)).toContain(created.item.id);

    const listed = await c.cli.json<{ data: Array<{ id: string }> }>([
      "items",
      "list",
      "--tag",
      "beta",
      "--type",
      "core.note",
    ]);
    expect(listed.data.map((row) => row.id)).toContain(created.item.id);
    const untaggedList = await c.cli.json<{ data: Array<{ id: string }> }>([
      "items",
      "list",
      "--tag",
      "alpha",
      "--type",
      "core.note",
    ]);
    expect(untaggedList.data.map((row) => row.id)).not.toContain(
      created.item.id,
    );

    const versions = await c.cli.json<{
      data: Array<{ version: number; properties: Record<string, unknown> }>;
    }>(["items", "versions", created.item.id]);
    expect(versions.data.map((row) => row.version)).toEqual([1]);
    expect(versions.data[0]!.properties.status).toBeUndefined();

    await c.cli.json([
      "items",
      "update",
      created.item.id,
      "--version",
      "2",
      "--prop",
      "status=later",
    ]);
    const first = await c.cli.json<{
      data: Array<{ version: number; type: string }>;
      next_cursor: string | null;
    }>(["items", "versions", created.item.id, "--limit", "1"]);
    expect(first.data.map((row) => [row.version, row.type])).toEqual([
      [1, "core.note"],
    ]);
    expect(first.next_cursor).not.toBeNull();
    const second = await c.cli.json<{
      data: Array<{ version: number }>;
      next_cursor: string | null;
    }>([
      "items",
      "versions",
      created.item.id,
      "--limit",
      "1",
      "--cursor",
      first.next_cursor!,
    ]);
    expect(second.data.map((row) => row.version)).toEqual([2]);
    expect(second.next_cursor).toBeNull();

    const stats = await c.cli.json<Record<string, number>>([
      "items",
      "stats",
      "--by",
      "type",
    ]);
    expect(stats["core.note"]).toBeGreaterThanOrEqual(1);
    const byState = await c.cli.json<Record<string, number>>([
      "items",
      "stats",
      "--by",
      "state",
    ]);
    expect(byState.active).toBeGreaterThanOrEqual(1);
    expect(byState["core.note"]).toBeUndefined();
  });

  it("takes a note through archive, the bin, restore, and the purge", async () => {
    const created = await c.cli.json<ItemEnvelope>([
      "items",
      "create",
      "--type",
      "core.note",
      "--properties",
      JSON.stringify({ title: unique("cli-lifecycle"), body: "b" }),
    ]);
    const id = created.item.id;

    const archived = await c.cli.json<ItemEnvelope>([
      "items",
      "transition",
      id,
      "--state",
      "archived",
    ]);
    expect(archived.item.state).toBe("archived");

    await c.cli.json(["items", "trash", id]);
    const binned = await c.cli.json<ItemEnvelope>(["items", "get", id]);
    expect(binned.item.id).toBe(id);
    expect(binned.item.state).toBe("trashed");
    const shown = await c.cli.run(["items", "get", id]);
    expect(shown.code).toBe(0);
    expect(shown.stdout).toMatch(/^state +trashed$/m);

    const restored = await c.cli.json<ItemEnvelope>(["items", "restore", id]);
    expect(restored.item.state).toBe("active");

    await c.cli.json(["items", "trash", id]);
    await c.cli.json(["items", "purge", id]);
    const purged = await c.cli.refused(["items", "restore", id]);
    expect(purged.envelope.error.code).toBe("not_found");
    const gone = await c.cli.refused(["items", "get", id]);
    expect(gone.envelope.error.code).toBe("not_found");
    expect(gone.envelope.error.server?.code).toBe("item_not_found");
  });

  it("refuses a property given both ways before sending anything", async () => {
    const refused = await c.cli.refused([
      "items",
      "create",
      "--type",
      "core.note",
      "--properties",
      JSON.stringify({ title: "one" }),
      "--prop",
      "title=two",
    ]);
    expect(refused.code).toBe(1);
    expect(refused.envelope.error.code).toBe("invalid");
    expect(refused.envelope.error.server).toBeNull();
  });
});
