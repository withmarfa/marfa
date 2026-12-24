import { expect, it } from "vitest";
import {
  queue,
  TIMEOUT,
  value,
  world,
  type World,
} from "./server-restored.shared.js";

async function linkConflict(
  label: string,
  edit: Record<string, string> = { url: "mine" },
  other = "theirs",
): Promise<{
  w: World;
  id: string;
  shown(): Promise<unknown>;
  held(): Promise<unknown>;
}> {
  const w = await world(label);
  const type = `user.${label}`;
  const registered = await w.client().registerType({
    id: type,
    fields: { url: { type: "string" }, notes: { type: "string" } },
    link_field: "url",
    merge_policy: { default: "keep_both_copies" },
  } as never);
  expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
  const made = await w.client().createItem({
    type,
    tier: "library",
    properties: { url: "original", notes: "as written" },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const id = made.data.item.id;
  value(await w.device.hydrate([type], "library"));
  value(await w.device.update(id, { properties: edit, version: 1 }));
  const theirs = await w
    .client()
    .updateItem(id, { version: 1, properties: { url: other } });
  expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
  value(await w.device.drain());
  return {
    w,
    id,
    shown: async () => value(await w.device.get(id)).properties.url,
    held: async () => (await w.client().getItem(id)).data.item.properties.url,
  };
}

it(
  "keeps a queued edit of a link another writer changed, until a person withdraws it or sets the link again on the item as it now stands",
  async () => {
    const { w, id, shown, held } = await linkConflict("link-conflict-live");
    const kept = await queue(w.device);
    expect(kept.map((write) => [write.verdict, write.reason])).toEqual([
      ["blocked", "conflict_unresolved"],
    ]);
    value(await w.device.catchUp());
    expect([await shown(), await held()]).toEqual(["mine", "theirs"]);

    expect(value(await w.device.release({ id: kept[0]?.id ?? "" }))).toBe(1);
    value(await w.device.drain());
    expect(
      (await queue(w.device)).map((write) => [write.verdict, write.reason]),
    ).toEqual([["blocked", "conflict_unresolved"]]);
    expect([await shown(), await held()]).toEqual(["mine", "theirs"]);

    value(await w.device.withdraw(kept[0]?.id ?? ""));
    expect(await shown()).toBe("theirs");
    const { version } = value(await w.device.get(id));
    value(await w.device.update(id, { properties: { url: "mine" }, version }));
    value(await w.device.drain());
    expect([await shown(), await held()]).toEqual(["mine", "mine"]);
  },
  TIMEOUT,
);

it(
  "lands a queued edit's other fields where both writers set the same link",
  async () => {
    const { w, id } = await linkConflict(
      "link-same-live",
      { url: "mine", notes: "my notes" },
      "mine",
    );
    expect((await queue(w.device)).map((write) => write.verdict)).toEqual([
      "conflicted",
    ]);
    expect((await w.client().getItem(id)).data.item.properties).toEqual({
      url: "mine",
      notes: "my notes",
    });
  },
  TIMEOUT,
);
