import { describe, expect, it } from "vitest";
import type { Outcome } from "../../device/protocol.js";
import { Gate, withFault } from "../../utils/device-faults.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { pollUntil } from "../../utils/wait.js";
import {
  expired,
  keptBlocked,
  note,
  sent,
  TIMEOUT,
  title,
  value,
  world,
  type World,
} from "./server-restored.shared.js";

interface Written {
  image: string;
  made: string;
  edited: string;
  edge: string;
}

/** An item and an edge the device makes and an item it edits since the image, each shown to it by the stream. */
async function written(w: World): Promise<Written> {
  const edited = await note(w.client(), "before the backup");
  value(await w.device.catchUp());
  const image = await w.image();
  const create = value(
    await w.device.create({
      type: "core.note",
      properties: { title: "made since the backup" },
    }),
  );
  const made = create.item_id ?? "";
  value(
    await w.device.update(edited.id, {
      properties: { title: "after the backup" },
      version: edited.version,
    }),
  );
  await sent(w.device);
  value(
    await w.device.createEdge({
      from_id: edited.id,
      to_id: made,
      edge_type: "references",
    }),
  );
  await sent(w.device);
  value(await w.device.catchUp());
  const [edge] = value(await w.device.edgesFrom(edited.id));
  expect(edge, "the server took no edge").toBeDefined();
  return { image, made, edited: edited.id, edge: edge?.id ?? "" };
}

/** Runs `meanwhile` once a hydration has filled the copy and before it replays the log. */
async function whileFilling<T>(
  label: string,
  hydrate: () => Promise<Outcome<T>>,
  meanwhile: () => Promise<void>,
  signal: AbortSignal,
): Promise<Outcome<T>> {
  const gate = new Gate(tempFolder(`marfa-${label}-`), "gate-hydration-replay");
  return withFault(gate.env.MARFA_TEST_FAULT ?? "", async () => {
    const hydration = hydrate();
    await pollUntil(
      "the hydration to fill before its replay",
      () => (gate.reached() === 1 ? true : undefined),
      signal,
    );
    await meanwhile();
    gate.release("all");
    return hydration;
  });
}

async function keptAndPutBack(w: World, lost: Written): Promise<void> {
  expect(await keptBlocked(w.device)).toEqual([
    ["create_edge", lost.edge],
    ["create_item", lost.made],
    ["update_item", lost.edited],
  ]);
  expect((await w.client().getItem(lost.made)).status).toBe(404);
  value(await w.device.release({ reason: "server_restored" }));
  value(await w.device.drain());
  expect(await title(w.client(), lost.made)).toBe("made since the backup");
  expect(await title(w.client(), lost.edited)).toBe("after the backup");
  expect((await w.client().getEdge(lost.edge)).status).toBe(200);
}

describe("a server restored behind work the stream had shown this device, while the device fills its copy", () => {
  it(
    "keeps an item, an edit and an edge made since the backup where the server is restored during the fill",
    async ({ signal }) => {
      const w = await world("restored-during-fill");
      const lost = await written(w);
      const filled = await whileFilling(
        "restored-during-fill",
        () => w.device.hydrate(["core.note"], "library"),
        () => w.restore(lost.image),
        signal,
      );
      expect(expired(filled)).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      await keptAndPutBack(w, lost);
    },
    TIMEOUT,
  );

  it(
    "keeps an item, an edit and an edge made since the backup where a whole copy is hydrated with another slice after the restore",
    async () => {
      const w = await world("restored-other-slice");
      const lost = await written(w);
      await w.restore(lost.image);
      const filled = value(
        await w.device.hydrate(["core.note", "core.task"], "library"),
      );
      expect(filled.restarted).toBe("head_past_log");
      await keptAndPutBack(w, lost);
    },
    TIMEOUT,
  );

  it(
    "keeps an item, an edit and an edge made since the backup where a fill stopped part way, the server was restored and the copy is hydrated with another slice",
    async () => {
      const w = await world("restored-after-stopped-fill");
      const lost = await written(w);
      w.answerInstead((method, path) =>
        method === "GET" && path === "/items"
          ? {
              status: 503,
              body: { error: { code: "unavailable", message: "at rest" } },
            }
          : undefined,
      );
      expect((await w.device.hydrate(["core.note"], "library")).ok).toBe(false);
      w.answerInstead(() => undefined);
      await w.restore(lost.image);
      const filled = value(
        await w.device.hydrate(["core.note", "core.task"], "library"),
      );
      expect(filled.restarted).toBe("head_past_log");
      await keptAndPutBack(w, lost);
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of an item another client edited, an edge it moved or an item it purged during a fill of a server never restored",
    async ({ signal }) => {
      const w = await world("changed-during-fill");
      const own = await written(w);
      const other = await note(w.client(), "elsewhere");
      const purged = value(
        await w.device.create({
          type: "core.note",
          properties: { title: "purged elsewhere" },
        }),
      ).item_id;
      await sent(w.device);
      value(await w.device.catchUp());
      const filled = await whileFilling(
        "changed-during-fill",
        () => w.device.hydrate(["core.note"], "library"),
        async () => {
          const held = await w.client().getItem(own.edited);
          const edited = await w.client().updateItem(own.edited, {
            version: held.data.item.version,
            properties: { title: "edited elsewhere" },
          });
          expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
          const edge = await w.client().getEdge(own.edge);
          const moved = await w.client().updateEdge(own.edge, {
            version: edge.data.edge.version,
            to_id: other.id,
          });
          expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
          expect((await w.client().deleteItem(purged ?? "")).ok).toBe(true);
          expect((await w.client().purgeItem(purged ?? "")).ok).toBe(true);
        },
        signal,
      );
      value(filled);
      expect(await keptBlocked(w.device)).toEqual([]);
      expect(value(await w.device.get(own.edited)).properties.title).toBe(
        "edited elsewhere",
      );
      expect(
        value(await w.device.edgesFrom(own.edited)).map((edge) => edge.to_id),
      ).toEqual([other.id]);
      expect((await w.device.get(purged ?? "")).ok).toBe(false);
      expect(value(await w.device.catchUp()).applied).toBe(0);
    },
    TIMEOUT,
  );
});
