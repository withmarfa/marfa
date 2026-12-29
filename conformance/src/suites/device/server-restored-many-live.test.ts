import { expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import {
  expired,
  keptBlocked,
  made,
  note,
  parentOf,
  sent,
  TIMEOUT,
  value,
  world,
} from "./server-restored.shared.js";

async function many(
  client: MarfaClient,
  count: number,
  type = "core.note",
): Promise<string[]> {
  const written = await client.bulkItems(
    Array.from({ length: count }, (_, at) => ({
      type,
      tier: "library" as const,
      properties: { title: `imported ${String(at)}` },
    })),
  );
  expect(written.ok, JSON.stringify(written.error)).toBe(true);
  return written.data.results.map((result) => result.id ?? "");
}

it(
  "fills again in one hydration within its request limit where the restored server lacks many more items and links than that",
  async () => {
    const lost = 600;
    const w = await world("restored-many", {
      MARFA_RATE_LIMIT_ENABLED: "true",
      MARFA_RATE_LIMIT_REQUESTS: "300",
    });
    const folder = await note(w.client(), "kept");
    const image = await w.image();
    const own = [
      await made(w.device, "written here"),
      await made(w.device, "written here too"),
    ];
    await sent(w.device);
    const imported = await many(w.client(), lost);
    const linked = await w.client().bulkEdges({
      edges: imported.map((to_id) => ({
        from_id: folder.id,
        to_id,
        edge_type: "parent-of",
      })),
    });
    expect(linked.ok, JSON.stringify(linked.error)).toBe(true);
    value(await w.device.hydrate(["core.note"], "library"));
    await w.restore(image);
    expect(expired(await w.device.catchUp())).toBe("copy_expired");

    const from = w.sent.length;
    const asked = w.writes.length;
    value(await w.device.hydrate(["core.note"], "library"));
    const read = w.sent.slice(from);
    const named = [
      ...read.map((line) => /^GET \/(?:items|edges)\/(.{36})$/.exec(line)?.[1]),
      ...w.writes
        .slice(asked)
        .filter(({ line }) => line === "POST /items/bulk-get")
        .flatMap(({ body }) => body.ids as string[]),
    ].filter((id) => id !== undefined);
    expect(named.sort()).toEqual([...own, ...imported].sort());

    const kept = await keptBlocked(w.device);
    expect(new Set(kept.map(([, id]) => id)).size).toBe(kept.length);
    expect(
      kept.filter(([kind]) => kind === "create_item").map(([, id]) => id),
    ).toEqual([...own, ...imported].sort((a, b) => a.localeCompare(b)));
    expect(kept.filter(([kind]) => kind === "create_edge")).toHaveLength(lost);
  },
  TIMEOUT,
);

/** The answer with no version that reads on any row of the items. */
function spoiled(answer: unknown, ids: string[]): unknown {
  if (Array.isArray(answer)) return answer.map((held) => spoiled(held, ids));
  if (typeof answer !== "object" || answer === null) return answer;
  const held = Object.fromEntries(
    Object.entries(answer).map(([name, part]) => [name, spoiled(part, ids)]),
  );
  return ids.includes(String(held.id)) && "version" in held
    ? { ...held, version: "x" }
    : held;
}

it(
  "takes each item and link read with others as a read of it alone would, one that does not read among them",
  async () => {
    const w = await world("restored-many-kinds");
    const client = w.client();
    const retitle = async (id: string, title: string): Promise<void> => {
      const { version } = (await client.getItem(id)).data.item;
      const wrote = await client.updateItem(id, {
        version,
        properties: { title },
      });
      expect(wrote.ok, JSON.stringify(wrote.error)).toBe(true);
    };
    const [same, edited, binned, unread, home] = await many(client, 5);
    if (!same || !edited || !binned || !unread || !home)
      throw new Error("the notes were not made");
    const hidden = "app.many.setting";
    const registered = await client.registerType({
      id: hidden,
      fields: { title: { type: "string" } },
    });
    expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
    const [setting, unreadSetting] = await many(client, 2, hidden);
    if (!setting || !unreadSetting)
      throw new Error("the settings were not made");
    const moved = await client.createEdge({
      from_id: same,
      to_id: edited,
      edge_type: "parent-of",
    });
    for (const id of [binned, setting])
      expect((await client.deleteItem(id)).ok).toBe(true);
    const image = await w.image();

    for (const id of [binned, setting])
      expect((await client.restoreItem(id)).ok).toBe(true);
    for (const id of [edited, binned, unread, setting])
      await retitle(id, "since");
    const { id: edge, version } = moved.data.edge;
    const move = await client.updateEdge(edge, { from_id: home, version });
    expect(move.ok, JSON.stringify(move.error)).toBe(true);
    const gone = (await note(client, "made since")).id;
    await parentOf(client, home, gone);
    const [unset] = await many(client, 1, hidden);
    value(await w.device.hydrate(["core.note", hidden], "all"));
    await w.restore(image);
    expect(expired(await w.device.catchUp())).toBe("copy_expired");

    // A slice that brings none of them leaves each to be read.
    w.rewriteAnswers((_, __, answer) =>
      spoiled(answer, [unread, unreadSetting]),
    );
    value(await w.device.hydrate(["core.task"], "library"));
    w.rewriteAnswers(() => undefined);
    const kept = await keptBlocked(w.device);
    expect(kept.filter(([kind]) => kind !== "create_edge")).toEqual(
      [
        ["create_item", gone],
        ["create_item", unset],
        ["update_edge", edge],
        ["update_item", edited],
        ["update_item", binned],
        ["update_item", setting],
      ].sort((a, b) => a.join(" ").localeCompare(b.join(" "))),
    );
    expect(kept.filter(([kind]) => kind === "create_edge")).toHaveLength(1);
  },
  TIMEOUT,
);
