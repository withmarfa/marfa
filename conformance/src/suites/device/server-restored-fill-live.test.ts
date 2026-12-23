import { describe, expect, it } from "vitest";
import { Gate, withFault } from "../../utils/device-faults.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { pollUntil } from "../../utils/wait.js";
import {
  expired,
  keptBlocked,
  made,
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
  const created = await made(w.device, "made since the backup");
  value(
    await w.device.update(edited.id, {
      properties: { title: "after the backup" },
      version: edited.version,
    }),
  );
  await sent(w.device);
  value(
    await w.device.createEdge({
      source: edited.id,
      target: created,
      type: "comments-on",
    }),
  );
  await sent(w.device);
  value(await w.device.catchUp());
  const [edge] = value(await w.device.edgesFrom(edited.id));
  expect(edge, "the server took no edge").toBeDefined();
  return { image, made: created, edited: edited.id, edge: edge?.id ?? "" };
}

/** Restores the server while the device fills its copy, or before a catch-up of its whole copy finds the restore. */
async function restoredFrom(
  w: World,
  image: string,
  during: boolean,
): Promise<void> {
  if (during) {
    let restoring: Promise<void> | undefined;
    w.answerInstead(async (method, path) => {
      if (method === "GET" && path === "/items")
        await (restoring ??= w.restore(image));
      return undefined;
    });
    const filled = await w.device.hydrate(["core.note"], "library");
    expect(restoring, "the hydration read no page").toBeDefined();
    expect(expired(filled)).toBe("copy_expired");
  } else {
    await w.restore(image);
    expect(expired(await w.device.catchUp())).toBe("copy_expired");
  }
  value(await w.device.hydrate(["core.note"], "library"));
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
    async () => {
      const w = await world("restored-during-fill");
      const lost = await written(w);
      await restoredFrom(w, lost.image, true);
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
      await keptAndPutBack(w, lost);
      expect(filled.restarted).toBe("head_past_log");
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
      await keptAndPutBack(w, lost);
      expect(filled.restarted).toBe("head_past_log");
    },
    TIMEOUT,
  );

  it(
    "keeps an edge a create carried where the server is restored during the fill, as where a catch-up finds the restore",
    async () => {
      for (const during of [false, true]) {
        const w = await world(`restored-carried-edge-${String(during)}`);
        const target = await note(w.client(), "target");
        value(await w.device.catchUp());
        const image = await w.image();
        const id =
          value(
            await w.device.create({
              type: "core.note",
              properties: { title: "linked" },
              edges: { "comments-on": [target.id] },
            }),
          ).item_id ?? "";
        await sent(w.device);
        value(await w.device.catchUp());
        const [edge] = value(await w.device.edgesFrom(id));
        expect(edge, "the server took no edge").toBeDefined();
        await restoredFrom(w, image, during);
        expect(
          await keptBlocked(w.device),
          `during: ${String(during)}`,
        ).toEqual([
          ["create_edge", edge?.id],
          ["create_item", id],
        ]);
        value(await w.device.release({ reason: "server_restored" }));
        value(await w.device.drain());
        const back = await w.client().getEdge(edge?.id ?? "");
        expect(back.status).toBe(200);
        expect([back.data.edge.from_id, back.data.edge.to_id]).toEqual([
          id,
          target.id,
        ]);
      }
    },
    TIMEOUT,
  );

  it(
    "keeps the conflicted copy of this device's edit where the server is restored during the fill, as where a catch-up finds the restore",
    async () => {
      for (const during of [false, true]) {
        const w = await world(`restored-conflicted-copy-${String(during)}`);
        const made = await w.client().createItem({
          type: "core.note",
          tier: "library",
          properties: { title: "edited twice", body: "before the backup" },
        });
        expect(made.ok, JSON.stringify(made.error)).toBe(true);
        const { id, version } = made.data.item;
        value(await w.device.catchUp());
        const image = await w.image();
        const theirs = await w
          .client()
          .updateItem(id, { version, properties: { body: "their words" } });
        expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
        value(
          await w.device.update(id, {
            properties: { body: "my words" },
            version,
          }),
        );
        await sent(w.device);
        value(await w.device.catchUp());
        const copy =
          value(await w.device.list()).find(
            (item) => item.properties.body === "my words",
          )?.id ?? "";
        expect(copy, "the server made no conflicted copy").not.toBe("");
        const [derived] = value(await w.device.edgesFrom(copy));
        await restoredFrom(w, image, during);
        expect(
          await keptBlocked(w.device),
          `during: ${String(during)}`,
        ).toEqual([
          ["add_tag", copy],
          ["create_edge", derived?.id],
          ["create_item", copy],
          ["update_item", id],
        ]);
        value(await w.device.release({ reason: "server_restored" }));
        value(await w.device.drain());
        expect((await w.client().getItem(copy)).data.item.properties.body).toBe(
          "my words",
        );
        expect((await w.client().getEdge(derived?.id ?? "")).status).toBe(200);
      }
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of an item another client edited, an edge it moved or an item it purged during a fill of a server never restored",
    async ({ signal }) => {
      const w = await world("changed-during-fill");
      const own = await written(w);
      const other = await note(w.client(), "elsewhere");
      const purged = await made(w.device, "purged elsewhere");
      await sent(w.device);
      value(await w.device.catchUp());
      const gate = new Gate(
        tempFolder("marfa-changed-during-fill-"),
        "gate-hydration-replay",
      );
      await withFault(gate.env.MARFA_TEST_FAULT ?? "", async () => {
        const hydration = w.device.hydrate(["core.note"], "library");
        await pollUntil(
          "the hydration to fill before its replay",
          () => (gate.reached() === 1 ? true : undefined),
          signal,
        );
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
        expect((await w.client().deleteItem(purged)).ok).toBe(true);
        expect((await w.client().purgeItem(purged)).ok).toBe(true);
        gate.release("all");
        value(await hydration);
      });
      expect(await keptBlocked(w.device)).toEqual([]);
      expect(value(await w.device.get(own.edited)).properties.title).toBe(
        "edited elsewhere",
      );
      expect(
        value(await w.device.edgesFrom(own.edited)).map((edge) => edge.to_id),
      ).toEqual([other.id]);
      expect((await w.device.get(purged)).ok).toBe(false);
      expect(value(await w.device.catchUp()).applied).toBe(0);
    },
    TIMEOUT,
  );
});
