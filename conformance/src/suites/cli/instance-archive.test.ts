import { readFileSync, rmSync, statSync } from "node:fs";
import { join } from "node:path";
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { readLineFile } from "../../utils/archive.js";
import { cleanup, trackItem } from "../../utils/setup.js";
import { cliContext, releaseHeld, unique } from "./harness.js";
import type { CliContext, ItemEnvelope } from "./harness.js";
import { tempFolder } from "../../utils/temp-folder.js";

let c: CliContext;
let dir: string;

beforeAll(async () => {
  c = await cliContext("instance-archive");
  dir = tempFolder("marfa-cli-instance-archive-");
});

afterAll(async () => {
  releaseHeld();
  rmSync(dir, { recursive: true, force: true });
  await cleanup(c.ctx);
});

describe("the instance's archive from the terminal", () => {
  it("exports the instance as an archive to a file, narrowed by source", async () => {
    const title = unique("cli-export");
    const created = await c.cli.json<ItemEnvelope>([
      "items",
      "create",
      "--type",
      "core.note",
      "--properties",
      JSON.stringify({ title, body: "b" }),
    ]);
    trackItem(c.ctx, created.item.id);

    const archive = join(dir, "export.tar");
    const report = await c.cli.json<{ path: string; size_bytes: number }>([
      "export",
      "--source",
      c.ctx.source,
      "--output",
      archive,
    ]);
    expect(report.size_bytes).toBeGreaterThan(0);
    expect(statSync(archive).size).toBe(report.size_bytes);
    // The archive's items carry the note by its title: the body is
    // witnessed, not only its length.
    expect(
      readLineFile(new Uint8Array(readFileSync(archive)), "items"),
    ).toContain(title);
  });

  it("exports the whole archive, the bin included, unless a state is named", async () => {
    const title = unique("cli-export-default");
    const created = await c.cli.json<ItemEnvelope>([
      "items",
      "create",
      "--type",
      "core.note",
      "--properties",
      JSON.stringify({ title, body: "b" }),
    ]);
    trackItem(c.ctx, created.item.id);
    const binned = unique("cli-export-default-bin");
    const inBin = await c.cli.json<ItemEnvelope>([
      "items",
      "create",
      "--type",
      "core.note",
      "--properties",
      JSON.stringify({ title: binned, body: "b" }),
    ]);
    trackItem(c.ctx, inBin.item.id);
    const trashed = await c.cli.run(["items", "trash", inBin.item.id]);
    expect(trashed.code, trashed.stderr).toBe(0);

    const plain = join(dir, "default.tar");
    const report = await c.cli.json<{ content_type: string }>([
      "export",
      "--output",
      plain,
    ]);
    expect(report.content_type).toBe("application/x-tar");
    const archive = new Uint8Array(readFileSync(plain));
    expect(readLineFile(archive, "items")).toContain(title);
    expect(readLineFile(archive, "items")).toContain(binned);
    // The witness: naming a state narrows it, so the bin was producible apart.
    const active = join(dir, "active.tar");
    await c.cli.json(["export", "--state", "active", "--output", active]);
    const narrowed = readLineFile(
      new Uint8Array(readFileSync(active)),
      "items",
    );
    expect(narrowed).toContain(title);
    expect(narrowed).not.toContain(binned);
    const piped = await c.cli.run(["export"]);
    expect(piped.code, piped.stderr).toBe(0);
    expect(piped.stdout.startsWith("manifest.json")).toBe(true);

    const removed = await c.cli.run(["export", "--format", "ndjson"]);
    expect(removed.code).toBe(2);
  });

  it("takes an archive back through the private socket and refuses ordinary keys", async () => {
    const title = unique("cli-restore");
    const created = await c.cli.json<ItemEnvelope>([
      "items",
      "create",
      "--type",
      "core.note",
      "--properties",
      JSON.stringify({ title, body: "b" }),
    ]);
    trackItem(c.ctx, created.item.id);

    const archive = join(dir, "restore.tar");
    const written = await c.cli.json<{ size_bytes: number }>([
      "export",
      "--output",
      archive,
    ]);
    expect(written.size_bytes).toBeGreaterThan(0);

    // Every item in it is already here, so the restore counts duplicates
    // rather than imports. That the counts come back at all is what says
    // the archive reached the door and was read.
    const socket = process.env.MARFA_CONTROL_SOCKET;
    expect(
      socket,
      "the fixture exposes its private control socket",
    ).toBeTruthy();
    const report = await c.cli.viaSocket(socket!).json<{
      imported: number;
      duplicates: number;
      edges_imported: number;
    }>(["restore", archive]);
    expect(report.duplicates).toBeGreaterThanOrEqual(1);
    expect(report.imported).toBeGreaterThanOrEqual(0);

    const refused = await c.cli.refused(["restore", archive]);
    expect(refused.envelope.error.server?.status).toBe(403);
    const managerRefused = await c.operator.refused(["restore", archive]);
    expect(managerRefused.envelope.error.server?.status).toBe(403);
  });
});
