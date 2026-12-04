import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { extensionsOf } from "../../client/api.js";
import {
  cleanup,
  trackEdgeType,
  trackItem,
  trackKey,
  trackType,
} from "../../utils/setup.js";
import { cliContext, once, releaseHeld, unique } from "./harness.js";
import type { CliContext, ItemEnvelope } from "./harness.js";

let c: CliContext;

beforeAll(async () => {
  c = await cliContext("doors");
});

afterAll(async () => {
  releaseHeld();
  await cleanup(c.ctx);
});

async function note(title: string, body = "b"): Promise<string> {
  const created = await c.cli.json<ItemEnvelope>([
    "items",
    "create",
    "--type",
    "core.note",
    "--properties",
    JSON.stringify({ title, body }),
  ]);
  trackItem(c.ctx, created.item.id);
  return created.item.id;
}

describe("types and edge types", () => {
  it("normalizes an inline or stdin declaration with a read-only key and compares the registered definition", async () => {
    const minted = await c.cli.json<{ id: string; key: string }>([
      "keys",
      "create",
      "--label",
      "type-reader",
      "--source",
      unique("cli-normalize"),
      "--metadata-permission",
      "types=read",
    ]);
    trackKey(c.ctx, minted.id);
    const reader = c.cli.as(minted.key);
    const id = `user.${unique("clinormalize").replace(/-/g, "")}`;
    const input = {
      id,
      fields: { address: { type: "string", format: "url" } },
      required: ["address"],
    };
    interface Normalized {
      type: Record<string, unknown>;
      registered_type: unknown;
      resolved_type: unknown;
    }
    const first = await reader.json<Normalized>([
      "types",
      "normalize",
      "--body",
      JSON.stringify(input),
    ]);
    expect(first).toMatchObject({
      type: {
        id,
        version: 0,
        fields: { address: { type: "url", required: true, searchable: true } },
      },
      registered_type: null,
      resolved_type: null,
    });
    const absent = await reader.refused(["types", "get", id]);
    expect(absent.envelope.error.server?.code).toBe("type_not_found");
    const refused = await reader.refused([
      "types",
      "register",
      "--body",
      JSON.stringify(input),
    ]);
    expect(refused.envelope.error.server?.status).toBe(403);
    await c.cli.json(["types", "register", "--body", JSON.stringify(input)]);
    trackType(c.ctx, id);
    const registered = await reader.json<Normalized>(
      ["types", "normalize", "--file", "-"],
      { stdin: JSON.stringify(input) },
    );
    expect(registered.type).toEqual(first.type);
    expect(registered.registered_type).toEqual(first.type);
    expect(registered.resolved_type).toEqual(first.type);
    const invalid = await reader.refused([
      "types",
      "normalize",
      "--body",
      JSON.stringify({ ...input, stray: true }),
    ]);
    expect(invalid.envelope.error.server?.status).toBe(400);
  });
  it("lists the shipped types, reads one, and registers, replaces and removes one of its own", async () => {
    const listed = await c.cli.json<unknown>(["types", "list"]);
    const ids = JSON.stringify(listed);
    expect(ids).toContain("core.note");
    const read = await c.cli.json<{ id: string }>([
      "types",
      "get",
      "core.note",
    ]);
    expect(read.id).toBe("core.note");

    const id = `user.${unique("clitype").replace(/-/g, "")}`;
    const definition = {
      id,
      description: "A type registered from the terminal.",
      fields: { title: { type: "string", description: "The title." } },
      required: ["title"],
    };
    const registered = await c.cli.json<{ id: string }>([
      "types",
      "register",
      "--body",
      JSON.stringify(definition),
    ]);
    trackType(c.ctx, id);
    expect(registered.id).toBe(id);
    const replaced = await c.cli.json<{ id: string; description: string }>([
      "types",
      "replace",
      id,
      "--body",
      JSON.stringify({
        ...definition,
        description: "Changed from the terminal.",
      }),
    ]);
    expect(replaced.id).toBe(id);
    expect(replaced.description).toBe("Changed from the terminal.");
    const reread = await c.cli.json<{ description: string }>([
      "types",
      "get",
      id,
    ]);
    expect(reread.description).toBe("Changed from the terminal.");
    const standing = await c.cli.json<ItemEnvelope>([
      "items",
      "create",
      "--type",
      id,
      "--properties",
      JSON.stringify({ title: unique("cli-typed") }),
    ]);
    trackItem(c.ctx, standing.item.id);
    const inUse = await c.cli.refused(["types", "delete", id]);
    expect(inUse.envelope.error.server?.code).toBe("type_in_use");
    await c.cli.json(["types", "delete", id, "--force"]);
    const gone = await c.cli.refused(["types", "get", id]);
    expect(gone.envelope.error.code).toBe("not_found");
  });

  it("moves only what a dry run showed, by the confirm it printed", async () => {
    const name = unique("climove").replace(/-/g, "");
    const from = `user.${name}from`;
    const to = `user.${name}to`;
    for (const id of [from, to]) {
      await c.cli.json([
        "types",
        "register",
        "--body",
        JSON.stringify({ id, fields: { title: { type: "string" } } }),
      ]);
      trackType(c.ctx, id);
    }
    const create = async () => {
      const made = await c.cli.json<ItemEnvelope>([
        "items",
        "create",
        "--type",
        from,
        "--properties",
        JSON.stringify({ title: "t" }),
      ]);
      trackItem(c.ctx, made.item.id);
    };
    const printed = async () => {
      const dry = await c.cli.run(["types", "move", from, to, "--dry-run"]);
      expect(dry.code, dry.stderr).toBe(0);
      const confirm = /--confirm ([0-9a-f]{64})/.exec(dry.stdout)?.[1];
      expect(confirm, dry.stdout).toBeDefined();
      return confirm!;
    };

    await create();
    const stale = await printed();
    await create();
    const refused = await c.cli.refused([
      "types",
      "move",
      from,
      to,
      "--confirm",
      stale,
    ]);
    expect(refused.envelope.error.server?.code).toBe("confirmation_stale");
    const moved = await c.cli.json<{ result: { succeeded: number } }>([
      "types",
      "move",
      from,
      to,
      "--confirm",
      await printed(),
    ]);
    expect(moved.result.succeeded).toBe(2);
  });

  it("lists the shipped edge types and registers and removes one of its own", async () => {
    const listed = await c.cli.json<unknown>(["edge-types", "list"]);
    expect(JSON.stringify(listed)).toContain("references");
    const id = unique("cli-edge-type");
    const registered = await c.cli.json<{ id: string }>([
      "edge-types",
      "register",
      "--body",
      JSON.stringify({
        id,
        cardinality: "many-to-many",
        label: "From the terminal",
      }),
    ]);
    trackEdgeType(c.ctx, id);
    expect(registered.id).toBe(id);
    const before = await c.cli.json<unknown>(["edge-types", "list"]);
    expect(JSON.stringify(before)).toContain(id);
    await c.cli.json(["edge-types", "delete", id]);
    const after = await c.cli.json<unknown>(["edge-types", "list"]);
    expect(JSON.stringify(after)).not.toContain(id);
  });
});

describe("metadata and extensions", () => {
  it("replaces and adds tags, lists the tags in use, and writes and removes a namespace", async () => {
    const id = await note(unique("cli-metadata"));
    const replaced = await c.cli.json<{ tags: string[] }>([
      "items",
      "tags",
      "replace",
      id,
      "one",
      "two",
    ]);
    expect(replaced.tags.sort()).toEqual(["one", "two"]);
    const added = await c.cli.json<{ tags: string[] }>([
      "items",
      "tags",
      "add",
      id,
      "three",
    ]);
    expect(added.tags.sort()).toEqual(["one", "three", "two"]);
    const read = await c.cli.json<{ metadata: { tags: string[] } }>([
      "items",
      "get",
      id,
    ]);
    expect(read.metadata.tags.sort()).toEqual(["one", "three", "two"]);
    const inUse = await c.cli.json<unknown>(["tags"]);
    expect(JSON.stringify(inUse)).toContain("three");

    const written = await c.cli.json<{
      data: Array<{ namespace: string; document: Record<string, unknown> }>;
    }>([
      "extensions",
      "write",
      id,
      "app.cursor",
      "--body",
      JSON.stringify({ at: 3 }),
    ]);
    expect(extensionsOf(written)["app.cursor"]).toEqual({ at: 3 });
    const listed = await c.cli.json<{
      data: Array<{ namespace: string; document: Record<string, unknown> }>;
    }>(["extensions", "list", id]);
    expect(extensionsOf(listed)["app.cursor"]).toEqual({ at: 3 });
    const got = await c.cli.json<Record<string, unknown>>([
      "extensions",
      "get",
      id,
      "app.cursor",
    ]);
    expect(JSON.stringify(got)).toContain('"at":3');
    await c.cli.json(["extensions", "delete", id, "app.cursor"]);
    const after = await c.cli.json<unknown>(["extensions", "list", id]);
    expect(JSON.stringify(after)).not.toContain("app.cursor");
  });
});

describe("occurrences and the bulk doors", () => {
  it("answers an occurrence window with the event inside it and not the one outside", async () => {
    const inside = await c.cli.json<ItemEnvelope>([
      "items",
      "create",
      "--type",
      "core.event",
      "--properties",
      JSON.stringify({
        title: unique("cli-occurrence-in"),
        starts_at: "2026-06-15T10:00:00Z",
        ends_at: "2026-06-15T11:00:00Z",
      }),
    ]);
    trackItem(c.ctx, inside.item.id);
    const outside = await c.cli.json<ItemEnvelope>([
      "items",
      "create",
      "--type",
      "core.event",
      "--properties",
      JSON.stringify({
        title: unique("cli-occurrence-out"),
        starts_at: "2027-06-15T10:00:00Z",
        ends_at: "2027-06-15T11:00:00Z",
      }),
    ]);
    trackItem(c.ctx, outside.item.id);
    const answer = await c.cli.json<{
      data: Array<{ starts_at: string; item: { id: string } }>;
    }>([
      "items",
      "occurrences",
      "--from",
      "2026-06-01T00:00:00Z",
      "--to",
      "2026-07-01T00:00:00Z",
    ]);
    const ids = answer.data.map((row) => row.item.id);
    expect(ids).toContain(inside.item.id);
    expect(ids).not.toContain(outside.item.id);
  });

  it("upserts many items from stdin, reads many by id, and runs a bulk action to its job", async () => {
    const a = unique("cli-bulk-a");
    const b = unique("cli-bulk-b");
    const upserted = await c.cli.json<{
      counts: { created: number };
      results: Array<{ outcome: string; id: string }>;
    }>(["items", "bulk", "--file", "-"], {
      stdin: JSON.stringify([
        {
          type: "core.note",
          source_id: a,
          properties: { title: a, body: "b" },
        },
        {
          type: "core.note",
          source_id: b,
          properties: { title: b, body: "b" },
        },
      ]),
    });
    expect(upserted.counts.created).toBe(2);
    const ids = upserted.results.map((row) => row.id);
    for (const id of ids) trackItem(c.ctx, id);

    const read = await c.cli.json<unknown>(["items", "bulk-get", ...ids]);
    expect(JSON.stringify(read)).toContain(ids[0]!);
    expect(JSON.stringify(read)).toContain(ids[1]!);

    const dry = await c.cli.json<{
      matched: number;
      dry_run: boolean;
      ids: string[];
    }>([
      "items",
      "bulk-action",
      "tags",
      "--add",
      "swept",
      "--source",
      c.ctx.source,
      "--dry-run",
    ]);
    expect(dry.dry_run).toBe(true);
    expect(dry.matched).toBeGreaterThanOrEqual(2);
    expect(dry.ids).toEqual(expect.arrayContaining(ids));

    const job = await c.cli.json<{ id: string; status: string }>([
      "items",
      "bulk-action",
      "tags",
      "--add",
      "swept",
      "--source",
      c.ctx.source,
    ]);
    expect(job.id).toBeTruthy();
    let read_job = { id: job.id, status: job.status };
    const started = Date.now();
    while (
      !["completed", "failed", "canceled"].includes(read_job.status) &&
      Date.now() - started < 20_000
    ) {
      await new Promise((resolve) => setTimeout(resolve, 200));
      read_job = await c.cli.json<{ id: string; status: string }>([
        "items",
        "bulk-action",
        "job",
        job.id,
      ]);
    }
    expect(read_job.id).toBe(job.id);
    expect(read_job.status).toBe("completed");
    const swept = await c.cli.json<{ metadata: { tags: string[] } }>([
      "items",
      "get",
      ids[0]!,
    ]);
    expect(swept.metadata.tags).toContain("swept");
    const canceled = await c.cli.json<{ id: string; status: string }>([
      "items",
      "bulk-action",
      "cancel",
      job.id,
    ]);
    expect(canceled.id).toBe(job.id);
    expect(canceled.status).toBe("completed");
  });
});

describe("links and tombstones", () => {
  it("finds an item by its link and its natural key, and settles a purge's tombstone later", async () => {
    const type = `user.${unique("clilinked").replace(/-/g, "")}`;
    const registered = await c.cli.json<{ id: string; link_field?: string }>([
      "types",
      "register",
      "--body",
      JSON.stringify({
        id: type,
        fields: { vendor_id: { type: "string" } },
        link_field: "vendor_id",
      }),
    ]);
    trackType(c.ctx, type);
    expect(registered.link_field).toBe("vendor_id");

    const link = unique("cli-link");
    const key = unique("cli-key");
    const created = await c.cli.json<ItemEnvelope>([
      "items",
      "create",
      "--type",
      type,
      "--source-id",
      key,
      "--properties",
      JSON.stringify({ vendor_id: link }),
    ]);
    trackItem(c.ctx, created.item.id);
    const byLink = await c.cli.json<{ data: Array<{ id: string }> }>([
      "items",
      "lookup",
      "--type",
      type,
      "--link",
      link,
    ]);
    expect(byLink.data.map((row) => row.id)).toEqual([created.item.id]);
    const byKey = await c.cli.json<{ data: Array<{ id: string }> }>([
      "items",
      "lookup",
      "--type",
      type,
      "--source",
      c.ctx.source,
      "--source-id",
      key,
    ]);
    expect(byKey.data.map((row) => row.id)).toEqual([created.item.id]);

    await c.cli.json(["items", "trash", created.item.id]);
    await c.cli.json(["items", "purge", created.item.id]);
    const purged = await c.cli.json<{
      data: unknown[];
      tombstones: Array<{ key: string; purged_at: string }>;
    }>(["items", "lookup", "--type", type, "--link", link]);
    expect(purged.data).toEqual([]);
    const [tombstone] = purged.tombstones;
    expect(tombstone?.key).toBe(link);
    const later = new Date(
      Date.parse(tombstone?.purged_at ?? "") + 3_600_000,
    ).toISOString();
    const moved = await c.cli.json<{
      data: Array<{ settled_at: string }>;
    }>([
      "items",
      "tombstones",
      "--type",
      type,
      "--link",
      link,
      "--settled-at",
      later,
    ]);
    expect(moved.data[0]?.settled_at).toBe(later);
  });
});

describe("the event stream", () => {
  it("delivers a write made while the stream is open, one frame per line", async () => {
    const stream = c.cli.hold([
      "events",
      "--type",
      "core.note",
      "--for-seconds",
      "6",
    ]);
    let stdout = "";
    let stderr = "";
    stream.stdout!.on("data", (chunk: Buffer) => {
      stdout += chunk.toString();
    });
    stream.stderr!.on("data", (chunk: Buffer) => {
      stderr += chunk.toString();
    });
    // The stream announces its cursor first; the write goes out once it has.
    const opened = Date.now();
    while (!stdout.includes("stream_cursor") && Date.now() - opened < 5000) {
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    expect(stdout, "the stream did not open with its cursor").toContain(
      "stream_cursor",
    );
    const id = await note(unique("cli-event"));
    const other = await c.cli.json<ItemEnvelope>([
      "items",
      "create",
      "--type",
      "core.bookmark",
      "--properties",
      JSON.stringify({
        title: unique("cli-event-other"),
        url: "https://example.com/",
      }),
    ]);
    trackItem(c.ctx, other.item.id);
    const code = await once(stream, "close");
    expect(code, stderr).toBe(0);
    const frames = stdout
      .split("\n")
      .filter((line) => line.trim() !== "")
      .map(
        (line) =>
          JSON.parse(line) as {
            event: string;
            data: { item?: { id: string } };
          },
      );
    const created = frames.find(
      (frame) => frame.event === "item.created" && frame.data.item?.id === id,
    );
    expect(
      created,
      `the write was not delivered; frames: ${stdout.slice(0, 500)}`,
    ).toBeDefined();
    expect(
      frames.find((frame) => frame.data.item?.id === other.item.id),
      "a write of another type came through the type filter",
    ).toBeUndefined();
  });
});
