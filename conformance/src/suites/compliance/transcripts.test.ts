import { describe, it, expect, beforeAll, afterAll } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { cleanup, createTestContext, trackItem } from "../../utils/setup.js";

let client: MarfaClient;
let ctx: TestContext;

beforeAll(async () => {
  ({ ctx, client } = await createTestContext("compliance", "transcripts"));
});

afterAll(async () => {
  await cleanup(ctx);
});

async function file(
  type: "core.file" | "core.file.audio",
  mime: string,
  bytes: string,
) {
  const blob = await client.uploadBlob(
    new TextEncoder().encode(`${bytes} ${ctx.runId} ${Math.random()}`),
    mime,
  );
  expect(blob.ok, JSON.stringify(blob.error)).toBe(true);
  const made = await client.createItem({
    type,
    source: ctx.source,
    properties: { title: bytes, blob_ref: blob.data.hash, mime_type: mime },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackItem(ctx, made.data.item.id);
  return made.data.item.id;
}

const recording = () => file("core.file.audio", "audio/mpeg", "recording");

const transcript = () =>
  file("core.file", "text/vtt", "WEBVTT\n\n00:00.000 --> 00:02.000\nHello.");

async function link(from: string, to: string) {
  const made = await client.createEdge({
    from_id: from,
    to_id: to,
    edge_type: "derived-from",
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
}

async function sources(id: string) {
  const listed = await client.listItemEdges(id, { edge_type: "derived-from" });
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data.map((edge) => edge.to_id);
}

describe("a recording's transcript", () => {
  it("takes a transcript with no recording, and one linked to its recording", async () => {
    const alone = await transcript();
    expect(await sources(alone)).toEqual([]);

    const sound = await recording();
    const words = await transcript();
    await link(words, sound);
    expect(await sources(words)).toEqual([sound]);
  });

  it("keeps a transcript active when its recording is deleted and purged", async () => {
    const sound = await recording();
    const words = await transcript();
    await link(words, sound);

    expect((await client.deleteItem(sound)).ok).toBe(true);
    const binned = await client.getItem(words);
    expect(binned.data.item.state).toBe("active");
    expect(await sources(words)).toEqual([sound]);

    const purged = await client.purgeItem(sound);
    expect(purged.ok, JSON.stringify(purged.error)).toBe(true);
    expect((await client.getItem(words)).data.item.state).toBe("active");
    expect(await sources(words)).toEqual([]);
  });

  it("ships core.file and core.file.audio with guidance for a transcript", async () => {
    for (const type of ["core.file", "core.file.audio"]) {
      const read = await client.getType(type);
      expect(read.status, JSON.stringify(read.error)).toBe(200);
      const guidance = (read.data as { guidance?: string }).guidance ?? "";
      expect(guidance, type).toContain("text/vtt");
      expect(guidance, type).toContain("derived-from");
    }
  });
});
