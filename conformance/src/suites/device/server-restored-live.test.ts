import { randomUUID } from "node:crypto";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { v7 as uuidv7 } from "uuid";
import { describe, expect, it } from "vitest";
import type { CliDevice } from "../../device/cli-adapter.js";
import type { QueuedWrite } from "../../device/protocol.js";
import { ownerOf } from "../../utils/backups.js";
import { controlRequest } from "../../utils/control-request.js";
import { Gate } from "../../utils/device-faults.js";
import { DAY_MS } from "../../utils/moved-clock.js";
import { collectUntil, withStream } from "../../utils/stream.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { pollUntil } from "../../utils/wait.js";
import {
  asStoreBeforeFingerprints,
  asStoreBeforeRestoredAt,
} from "./harness.js";
import {
  ageLogPast,
  edgeKeptAfterRestore,
  TIMEOUT,
  value,
  world,
  note,
  parentOf,
  sent,
  made,
  queue,
  keptBlocked,
  expired,
  title,
  readOnlyWriter,
  readOnlyNote,
  writesTo,
  keyed,
  claim,
  type Operation,
  type World,
  steps,
  serverSteps,
  copySteps,
  put,
  serverRows,
  rowWritesTo,
  byId,
  named,
  batchOf,
} from "./server-restored.shared.js";

describe("a server restored behind work this device sent it", () => {
  it(
    "keeps an item made since the backup, blocked until released, where the copy had not caught up past it",
    async () => {
      const w = await world("restored-level");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "made since the backup");
      expect((await sent(w.device)).answered).toBe(1);
      expect(await title(w.client(), id)).toBe("made since the backup");

      await w.restore(image);
      expect(
        (await w.client().getItem(id)).status,
        "the restored server holds the item, so it lost nothing",
      ).toBe(404);
      expect(
        expired(await w.device.catchUp()),
        "a copy level with the restored server's log took it as holding the item",
      ).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);
      const kept = value(await w.device.get(id));
      expect(kept.properties.title).toBe("made since the backup");

      // An edit made to the kept item waits on its create.
      const edit = value(
        await w.device.update(id, {
          properties: { title: "edited once kept" },
          version: kept.version,
        }),
      );
      const create = (await queue(w.device)).find(
        (write) => write.kind === "create_item",
      );
      expect(edit.depends_on).toContain(create?.id);
      const before = w.sent.length;
      value(await w.device.drain());
      expect(
        w.sent
          .slice(before)
          .filter((line) => /^(POST|PATCH) \/items/.test(line)),
        "a blocked write, or one waiting on it, was sent",
      ).toEqual([]);
      expect((await w.client().getItem(id)).status).toBe(404);

      expect(value(await w.device.release({ reason: "server_restored" }))).toBe(
        1,
      );
      value(await w.device.drain());
      expect(await title(w.client(), id)).toBe("edited once kept");
      expect(
        (await queue(w.device)).filter((write) => write.verdict === "blocked"),
      ).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup where the server's log ends behind the copy's cursor",
    async () => {
      const w = await world("restored-ahead");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "taken back by the stream");
      await sent(w.device);
      // The stream carries the item's own event, which shows the server holds
      // it, and moves the cursor past the head the restored log ends at.
      value(await w.device.catchUp());

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await title(w.client(), id)).toBe("taken back by the stream");
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup where the restored server has written past the copy's cursor",
    async () => {
      const w = await world("restored-anchor");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const elsewhere = await note(w.client(), "made elsewhere");
      expect(value(await w.device.catchUp()).applied).toBe(1);

      await w.restore(image);
      // The restored log numbers these as the event the copy took and the one
      // after it, so its head is past the copy's cursor.
      const first = await note(w.client(), "written after the restore");
      const second = await note(w.client(), "and again");
      expect(
        expired(await w.device.catchUp()),
        "a log that numbers other events as the one the copy took was read as the same log",
      ).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([
        ["create_item", elsewhere.id],
      ]);
      const held = value(await w.device.list())
        .map((item) => item.id)
        .sort();
      expect(held).toEqual([elsewhere.id, first.id, second.id].sort());

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await title(w.client(), elsewhere.id)).toBe("made elsewhere");
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup where the restored server has written past the cursor of a copy an upgrade keeps to refill",
    async () => {
      const w = await world("restored-anchor-upgrade");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const elsewhere = await note(w.client(), "made elsewhere");
      expect(value(await w.device.catchUp()).applied).toBe(1);

      await w.restore(image);
      const first = await note(w.client(), "written after the restore");
      const second = await note(w.client(), "and again");
      asStoreBeforeRestoredAt(w.device.store);
      expect(value(await w.device.status()).hydration).toBe("stale");
      const refill = value(await w.device.hydrate(["core.note"], "library"));
      expect(
        refill.in_place,
        "the refill the upgrade owes filled over a copy whose last event the restored log numbers as another",
      ).toBe(false);

      expect(await keptBlocked(w.device)).toEqual([
        ["create_item", elsewhere.id],
      ]);
      const held = value(await w.device.list())
        .map((item) => item.id)
        .sort();
      expect(held).toEqual([elsewhere.id, first.id, second.id].sort());

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await title(w.client(), elsewhere.id)).toBe("made elsewhere");
    },
    TIMEOUT,
  );

  it(
    "puts back an edit the restored server lost to an item it still holds",
    async () => {
      const w = await world("restored-edit");
      const held = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.update(held.id, {
          properties: { title: "after the backup" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);

      await w.restore(image);
      expect(await title(w.client(), held.id)).toBe("before the backup");
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([["update_item", held.id]]);
      expect(value(await w.device.get(held.id)).properties.title).toBe(
        "after the backup",
      );

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await title(w.client(), held.id)).toBe("after the backup");
    },
    TIMEOUT,
  );

  it(
    "keeps what is typed over a restored edit's text in a conflicted copy where another writer changed the text since, and sends it to the item otherwise",
    async () => {
      const w = await world("restored-typed-over");
      const ids: string[] = [];
      for (const label of ["released", "withdrawn", "alone"]) {
        const made = await w.client().createItem({
          type: "core.note",
          tier: "library",
          properties: { title: label, body: "before the backup" },
        });
        expect(made.ok, JSON.stringify(made.error)).toBe(true);
        ids.push(made.data.item.id);
      }
      value(await w.device.catchUp());
      const image = await w.original.image();
      const save = async (id: string, properties: Record<string, unknown>) => {
        const { version } = value(await w.device.get(id));
        return value(
          await w.device.update(id, { version, properties, asRead: true }),
        );
      };
      for (const id of ids) await save(id, { body: "mine" });
      expect((await sent(w.device)).answered).toBe(3);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      const blocked = await queue(w.device);
      expect(blocked.map((row) => row.reason)).toEqual(
        ids.map(() => "server_restored"),
      );
      const alone = ids[2] ?? "";
      const changed = ids.slice(0, 2);
      for (const id of changed) {
        const theirs = await w
          .client()
          .updateItem(id, { version: 1, properties: { body: "theirs" } });
        expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      }
      value(await w.device.catchUp());

      for (const id of ids) {
        expect(value(await w.device.get(id)).properties.body).toBe("mine");
        await save(id, { body: "mine and more" });
        await save(id, { title: "my title" });
        value(await w.device.addTag(id, "mine"));
      }
      value(await w.device.drain());
      const stands = { title: "my title", body: "theirs" };
      for (const id of ids) {
        const writes = (await queue(w.device)).filter(
          (row) => row.item_id === id,
        );
        expect(writes.map((row) => [row.verdict, row.reason])).toEqual([
          ["blocked", "server_restored"],
          [id === alone ? "accepted" : "conflicted", null],
          ["accepted", null],
          ["accepted", null],
        ]);
        const read = await w.client().getItem(id);
        expect(read.data.item.properties).toEqual(
          id === alone ? { title: "my title", body: "mine and more" } : stands,
        );
      }

      const [released, withdrawn] = changed.map(
        (id) => blocked.find((row) => row.item_id === id)?.id ?? "",
      );
      value(await w.device.release({ id: released ?? "" }));
      value(await w.device.withdraw(withdrawn ?? ""));
      value(await w.device.drain());

      for (const id of changed) {
        const read = await w.client().getItem(id);
        expect(read.data.item.properties).toEqual(stands);
      }
      const copies = (await queue(w.device))
        .map((row) => row.conflicted_copy_id)
        .filter((id) => typeof id === "string");
      const kept = [];
      for (const id of copies) {
        const copy = await w.client().getItem(id);
        kept.push(copy.data.item.properties.body);
      }
      // The released edit becomes a conflicted copy too.
      expect(kept.sort()).toEqual(["mine", "mine and more", "mine and more"]);
    },
    TIMEOUT,
  );

  it(
    "lands what is typed on the text a restored server holds at a version that showed this device's own text before",
    async () => {
      const w = await world("restored-version-again");
      const made = await w.client().createItem({
        type: "core.note",
        tier: "library",
        properties: { title: "a note", body: "before the backup" },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const { id } = made.data.item;
      value(await w.device.catchUp());
      const image = await w.original.image();
      const theirs = async (body: string) => {
        const written = await w
          .client()
          .updateItem(id, { version: 1, properties: { body } });
        expect(written.ok, JSON.stringify(written.error)).toBe(true);
      };
      const save = async (body: string) => {
        const { version } = value(await w.device.get(id));
        const edit = { version, properties: { body }, asRead: true };
        value(await w.device.update(id, edit));
        value(await w.device.drain());
        return version;
      };
      value(
        await w.device.update(id, {
          version: 1,
          properties: { body: "mine" },
          asRead: true,
        }),
      );
      await theirs("theirs");
      value(await w.device.catchUp());
      expect(value(await w.device.get(id))).toMatchObject({
        version: 2,
        properties: { body: "mine" },
      });
      value(await w.device.drain());
      expect((await queue(w.device)).map((row) => row.verdict)).toEqual([
        "conflicted",
      ]);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      for (const row of await queue(w.device))
        if (row.verdict === "blocked") value(await w.device.withdraw(row.id));
      await theirs("theirs since");
      value(await w.device.catchUp());

      expect(await save("theirs since and mine")).toBe(2);
      const read = await w.client().getItem(id);
      expect(read.data.item.properties.body).toBe("theirs since and mine");
    },
    TIMEOUT,
  );

  // The restored server's clock moves on and its log loses events, which a
  // second run against the same image could not undo.
  it(
    "puts back an edit the stream showed where the restored server's log has aged past the copy's cursor",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("restored-aged");
      const held = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.update(held.id, {
          properties: { title: "after the backup" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      const cursor = value(await w.device.catchUp()).cursor;

      await w.restore(image);
      expect(await title(w.client(), held.id)).toBe("before the backup");
      await ageLogPast(w, image, cursor, signal);

      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(
        filled.in_place,
        "the copy took the log as aged out, not as a server restored to an earlier point",
      ).toBe(true);

      expect(await keptBlocked(w.device)).toEqual([["update_item", held.id]]);
      expect(value(await w.device.get(held.id)).properties.title).toBe(
        "after the backup",
      );

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await title(w.client(), held.id)).toBe("after the backup");
    },
  );

  it(
    "removes again an edge the restored server holds after this device deleted it",
    async () => {
      const w = await world("restored-edge");
      const from = await note(w.client(), "from");
      const to = await note(w.client(), "to");
      const edge = await w.client().createEdge({
        from_id: from.id,
        to_id: to.id,
        edge_type: "references",
      });
      expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
      const edgeId = edge.data.edge.id;
      value(await w.device.catchUp());
      expect(
        value(await w.device.edgesFrom(from.id)).map((held) => held.id),
      ).toEqual([edgeId]);
      const image = await w.original.image();
      value(await w.device.deleteEdge(edgeId));
      expect((await sent(w.device)).answered).toBe(1);

      await w.restore(image);
      expect((await w.client().getEdge(edgeId)).status).toBe(200);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([["delete_edge", edgeId]]);
      expect(value(await w.device.edgesFrom(from.id))).toEqual([]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect((await w.client().getEdge(edgeId)).status).toBe(404);
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup, with an edit the restored server refused before the copy expired waiting on its create",
    async () => {
      const w = await world("restored-refused-edit");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "made since the backup");
      await sent(w.device);

      await w.restore(image);
      const version = value(await w.device.get(id)).version;
      value(
        await w.device.update(id, {
          properties: { title: "edited after the restore" },
          version,
        }),
      );
      const refused = value(await w.device.drain());
      expect(refused.verdicts.map((verdict) => verdict.verdict)).toEqual([
        "refused",
      ]);
      expect(
        value(await w.device.get(id)).properties.title,
        "the read after the refusal let go of an item the server gave the copy",
      ).toBe("made since the backup");

      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([
        ["create_item", id],
        ["update_item", id],
      ]);
      const queued = await queue(w.device);
      const create = queued.find((write) => write.kind === "create_item");
      const edit = queued.find((write) => write.kind === "update_item");
      expect(
        edit?.depends_on,
        "the refused edit was not made to wait on the create that puts its item back",
      ).toContain(create?.id);

      expect(value(await w.device.release({ reason: "server_restored" }))).toBe(
        2,
      );
      // The edit was queued before its create, so it waits a drain for it.
      value(await w.device.drain());
      value(await w.device.drain());
      expect(await title(w.client(), id)).toBe("edited after the restore");
    },
    TIMEOUT,
  );

  it(
    "sends a tag replace the restored server refused, once its item is made again, naming no tags it read",
    async () => {
      const w = await world("restored-refused-tags");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "tagged since the backup");
      value(await w.device.replaceTags(id, ["before"]));
      await sent(w.device);

      await w.restore(image);
      value(await w.device.replaceTags(id, ["after"]));
      const refused = value(await w.device.drain());
      expect(refused.verdicts.map((verdict) => verdict.verdict)).toEqual([
        "refused",
      ]);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      const replace = (await queue(w.device)).find(
        (write) =>
          write.kind === "replace_tags" &&
          (write.body as { tags?: string[] }).tags?.[0] === "after",
      );
      expect(replace, "the refused replace was not kept").toBeDefined();
      expect(
        replace?.body,
        "a replace sent over an item its create puts back still names tags the server never held",
      ).toEqual({ tags: ["after"] });

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      value(await w.device.drain());
      const verdict = (await queue(w.device)).find(
        (write) => write.id === replace?.id,
      );
      expect(
        verdict?.verdict ?? "accepted",
        "the replace was refused for tags the item put back never had",
      ).not.toBe("blocked");
      const read = await w.client().getItem(id);
      expect(read.ok && read.data.metadata.tags).toContain("after");
    },
    TIMEOUT,
  );

  it(
    "sends an extension write the restored server refused, once its item is made again, naming no revision it read",
    async () => {
      const w = await world("restored-refused-extension");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "extended since the backup");
      value(await w.device.writeExtension(id, "app.notes", { pinned: false }));
      await sent(w.device);
      const read = await w.client().getItemExtension(id, "app.notes");
      expect(read.status, JSON.stringify(read.error)).toBe(200);
      const revision = read.data.revision;

      await w.restore(image);
      const queued = value(
        await w.device.writeExtension(
          id,
          "app.notes",
          { pinned: true },
          revision,
        ),
      );
      const refused = value(await w.device.drain());
      expect(refused.verdicts.map((verdict) => verdict.verdict)).toEqual([
        "refused",
      ]);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      const kept = await queue(w.device);
      const create = kept.find((write) => write.kind === "create_item");
      expect(
        kept.find((write) => write.id === queued.id)?.depends_on,
        "the refused extension write was not made to wait on the create that puts its item back",
      ).toContain(create?.id);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      value(await w.device.drain());
      const settled = (await queue(w.device)).find(
        (write) => write.id === queued.id,
      );
      expect(
        settled?.verdict ?? "accepted",
        "the write was refused for a revision the item put back never had",
      ).not.toBe("blocked");
      const after = await w.client().getItemExtension(id, "app.notes");
      expect(after.data.document).toEqual({ pinned: true });
    },
    TIMEOUT,
  );

  it(
    "puts back the tags the restored server lost from an item it still holds",
    async () => {
      const w = await world("restored-tags");
      const held = await note(w.client(), "tagged after the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.replaceTags(held.id, ["kept"]));
      await sent(w.device);
      // A tag write keeps no receipt, so only the log shows what it lost.
      value(await w.device.catchUp());

      await w.restore(image);
      const before = await w.client().getItem(held.id);
      expect(before.ok && before.data.metadata.tags).toEqual([]);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([["add_tag", held.id]]);
      expect(value(await w.device.get(held.id)).tags).toEqual(["kept"]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const after = await w.client().getItem(held.id);
      expect(after.ok && after.data.metadata.tags).toEqual(["kept"]);
    },
    TIMEOUT,
  );

  it(
    "puts back each tag of an item made since the backup as an add of that tag, waiting on the create",
    async () => {
      const w = await world("restored-create-tags");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const queued = value(
        await w.device.create({
          type: "core.note",
          properties: { title: "made with tags" },
          tags: ["born-a", "born-b"],
        }),
      );
      const id = queued.item_id ?? "";
      await sent(w.device);
      expect((await w.client().getItem(id)).status).toBe(200);

      await w.restore(image);
      expect((await w.client().getItem(id)).status).toBe(404);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([
        ["add_tag", id],
        ["add_tag", id],
        ["create_item", id],
      ]);
      const kept = await queue(w.device);
      const create = kept.find((write) => write.kind === "create_item");
      const adds = kept.filter((write) => write.kind === "add_tag");
      expect(adds.map((write) => write.body).sort()).toEqual([
        { tags: ["born-a"] },
        { tags: ["born-b"] },
      ]);
      for (const add of adds) expect(add.depends_on).toContain(create?.id);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const after = await w.client().getItem(id);
      expect(after.ok && [...after.data.metadata.tags].sort()).toEqual([
        "born-a",
        "born-b",
      ]);
    },
    TIMEOUT,
  );

  it(
    "puts back an edit and the tags this device held, and removes no tag the restored server holds or another writer adds since",
    async () => {
      const w = await world("restored-edit-and-tags");
      const held = await note(w.client(), "before the backup");
      const tagged = await w.client().addTags(held.id, ["before"]);
      expect(tagged.status, JSON.stringify(tagged.error)).toBe(200);
      const other = await note(w.client(), "another item, before the backup");
      await w.client().addTags(other.id, ["before"]);
      value(await w.device.catchUp());
      const image = await w.original.image();
      for (const item of [held, other]) {
        value(
          await w.device.update(item.id, {
            properties: { title: "edited after the backup" },
            version: item.version,
          }),
        );
        value(await w.device.replaceTags(item.id, ["after"]));
      }
      await sent(w.device);
      value(await w.device.catchUp());

      await w.restore(image);
      expect(await title(w.client(), held.id)).toBe("before the backup");
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      const kept = await queue(w.device);
      // The witness: a replace would have removed `before`; recovery queues only adds.
      expect(kept.map((write) => write.kind).sort()).toEqual([
        "add_tag",
        "add_tag",
        "update_item",
        "update_item",
      ]);
      expect(
        kept
          .filter((write) => write.kind === "add_tag")
          .map((write) => write.body),
      ).toEqual([{ tags: ["after"] }, { tags: ["after"] }]);

      const changed = await w.client().addTags(other.id, ["added-since"]);
      expect(changed.status, JSON.stringify(changed.error)).toBe(200);
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());

      expect(await title(w.client(), held.id)).toBe("edited after the backup");
      expect(await title(w.client(), other.id)).toBe("edited after the backup");
      const tags = async (id: string) => {
        const read = await w.client().getItem(id);
        return read.ok ? [...read.data.metadata.tags].sort() : undefined;
      };
      expect(await tags(held.id)).toEqual(["after", "before"]);
      expect(await tags(other.id)).toEqual(["added-since", "after", "before"]);
    },
    TIMEOUT,
  );

  it(
    "puts back in the bin an item the restored server holds out of it after this device trashed it",
    async () => {
      const w = await world("restored-bin");
      const held = await note(w.client(), "trashed after the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.deleteItem(held.id));
      expect((await sent(w.device)).answered).toBe(1);

      await w.restore(image);
      expect((await w.client().getItem(held.id)).status).toBe(200);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([
        ["transition_item", held.id],
      ]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect((await w.client().getItem(held.id)).status).toBe(404);
      const binned = await w.client().getItem(held.id, "trashed");
      expect(binned.ok && binned.data.item.state).toBe("trashed");
    },
    TIMEOUT,
  );

  it(
    "puts back a trash that named an item alone as one, from what the copy held of it",
    async () => {
      const w = await world("restored-named-held");
      const held = await note(w.client(), "settings");
      const child = await note(w.client(), "kept child");
      await parentOf(w.client(), held.id, child.id);
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.trashNamedItem(held.id));
      // `sent` forgets the answered write, so the queue no longer says how
      // the item was trashed.
      expect((await sent(w.device)).answered).toBe(1);
      value(await w.device.catchUp());
      expect(
        value(await w.device.list({ state: "trashed" })).map((item) => item.id),
      ).toEqual([held.id]);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([
        ["trash_named_item", held.id],
      ]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(w.sent).not.toContain(`DELETE /items/${held.id}`);
      expect((await w.client().getItem(held.id)).status).toBe(404);
      expect(await title(w.client(), child.id)).toBe("kept child");
    },
    TIMEOUT,
  );

  it(
    "puts back a trash that named an item alone as one, where only the answer to it remembers the trash",
    async () => {
      const w = await world("restored-named-receipt");
      const held = await note(w.client(), "settings");
      const child = await note(w.client(), "kept child");
      await parentOf(w.client(), held.id, child.id);
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.trashNamedItem(held.id));
      expect((await sent(w.device)).answered).toBe(1);
      value(await w.device.catchUp());
      // A wider slice fills the copy again, which brings no row in the bin.
      value(await w.device.hydrate(["core.note", "core.task"], "library"));
      expect((await w.device.get(held.id)).ok).toBe(false);

      await w.restore(image);
      expect((await w.client().getItem(held.id)).status).toBe(200);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note", "core.task"], "library"));
      expect(await keptBlocked(w.device)).toEqual([
        ["trash_named_item", held.id],
      ]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(w.sent).not.toContain(`DELETE /items/${held.id}`);
      expect((await w.client().getItem(held.id)).status).toBe(404);
      expect(await title(w.client(), child.id)).toBe("kept child");
    },
    TIMEOUT,
  );

  it(
    "puts back no trash another client made of an item alone, and leaves the children and parts it left in place",
    async () => {
      const w = await world("restored-their-named");
      const theirs = await note(w.client(), "trashed alone elsewhere");
      const child = await note(w.client(), "a child their trash left");
      await parentOf(w.client(), theirs.id, child.id);
      const part = await w.client().createItem({
        type: "core.task",
        tier: "library",
        properties: { title: "a part outside the slice" },
      });
      expect(part.ok, JSON.stringify(part.error)).toBe(true);
      const commented = await w.client().createEdge({
        from_id: part.data.item.id,
        to_id: theirs.id,
        edge_type: "comments-on",
      });
      expect(commented.ok, JSON.stringify(commented.error)).toBe(true);
      const mine = await note(w.client(), "trashed by this device");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const named = await w.client().trashNamedItems([{ id: theirs.id }]);
      expect(named.ok, JSON.stringify(named.error)).toBe(true);
      value(await w.device.deleteItem(mine.id));
      expect((await sent(w.device)).answered).toBe(1);
      value(await w.device.catchUp());
      expect(
        value(await w.device.list({ state: "trashed" }))
          .map((item) => item.id)
          .sort(),
      ).toEqual([theirs.id, mine.id].sort());

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      // The witness: the comparison ran and put back this device's own trash.
      expect(await keptBlocked(w.device)).toEqual([
        ["transition_item", mine.id],
      ]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect((await w.client().getItem(mine.id)).status).toBe(404);
      expect(
        w.writes.filter((write) => write.line.includes(theirs.id)),
        "the device sent a trash another client made",
      ).toEqual([]);
      expect(await title(w.client(), theirs.id)).toBe(
        "trashed alone elsewhere",
      );
      expect(await title(w.client(), child.id)).toBe(
        "a child their trash left",
      );
      expect(await title(w.client(), part.data.item.id)).toBe(
        "a part outside the slice",
      );
    },
    TIMEOUT,
  );

  it(
    "puts back this device's delete as a trash of what it took that nobody took out of the bin since",
    async () => {
      const w = await world("restored-own-delete-kept-child");
      const connector = await readOnlyWriter(w);
      const parent = await note(w.client(), "deleted here");
      const kept = await note(w.client(), "restored elsewhere");
      const held = await readOnlyNote(
        connector,
        "read only, restored elsewhere",
      );
      const taken = await note(w.client(), "taken by the delete");
      for (const id of [kept.id, held, taken.id])
        await parentOf(w.client(), parent.id, id);
      value(await w.device.catchUp());
      expect(value(await w.device.get(held)).read_only).toBe(true);
      const image = await w.original.image();
      value(await w.device.deleteItem(parent.id));
      expect((await sent(w.device)).answered).toBe(1);
      for (const id of [kept.id, held]) {
        const restored = await w.client().restoreItem(id);
        expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
      }
      value(await w.device.catchUp());
      expect(
        value(await w.device.list({ state: "trashed" }))
          .map((item) => item.id)
          .sort(),
      ).toEqual([parent.id, taken.id].sort());

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual(
        [
          ["trash_named_item", parent.id],
          ["trash_named_item", taken.id],
        ].sort((left, right) => left.join(" ").localeCompare(right.join(" "))),
      );

      const before = w.sent.length;
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(w.sent.slice(before)).not.toContain(`DELETE /items/${parent.id}`);
      for (const id of [parent.id, taken.id])
        expect((await w.client().getItem(id)).status, id).toBe(404);
      expect(await title(w.client(), kept.id)).toBe("restored elsewhere");
      expect(await title(w.client(), held)).toBe(
        "read only, restored elsewhere",
      );
    },
    TIMEOUT,
  );

  it(
    "puts back this device's delete of a read-only item another client restored and trashed alone since as a trash of it alone",
    async () => {
      const w = await world("restored-own-delete-retrashed");
      const connector = await readOnlyWriter(w);
      const root = await readOnlyNote(connector, "read only root");
      const child = await note(w.client(), "brought back with the root");
      await parentOf(w.client(), root, child.id);
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.deleteItem(root));
      expect((await sent(w.device)).answered).toBe(1);
      const restored = await w.client().restoreItem(root);
      expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
      const named = await w.client().trashNamedItems([{ id: root }]);
      expect(named.ok, JSON.stringify(named.error)).toBe(true);
      value(await w.device.catchUp());
      expect(
        value(await w.device.list({ state: "trashed" })).map((item) => item.id),
      ).toEqual([root]);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["trash_named_item", root]]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect((await w.client().getItem(root)).status).toBe(404);
      expect(await title(w.client(), child.id)).toBe(
        "brought back with the root",
      );
    },
    TIMEOUT,
  );

  it(
    "puts back nothing of this device's delete of an item another client restored since",
    async () => {
      const w = await world("restored-own-delete-undone");
      const root = await note(w.client(), "restored elsewhere");
      const child = await note(w.client(), "brought back with it");
      await parentOf(w.client(), root.id, child.id);
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.deleteItem(root.id));
      expect((await sent(w.device)).answered).toBe(1);
      const restored = await w.client().restoreItem(root.id);
      expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
      // The witness: an edit since the backup is put back, so the comparison ran.
      const edited = value(
        await w.device.update(child.id, {
          properties: { title: "edited here" },
          version: value(await w.device.get(child.id)).version,
        }),
      );
      expect(edited.kind).toBe("update_item");
      expect((await sent(w.device)).answered).toBe(1);
      value(await w.device.catchUp());

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["update_item", child.id]]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await title(w.client(), root.id)).toBe("restored elsewhere");
      expect(await title(w.client(), child.id)).toBe("edited here");
    },
    TIMEOUT,
  );

  it(
    "keeps a file attached since the backup, with an upload of the bytes the restored server lacks",
    async () => {
      const w = await world("restored-upload", {}, ["core.note", "core.file"]);
      const host = await note(w.client(), "holds the attachment");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const folder = tempFolder("marfa-restored-upload-");
      const path = join(folder, "attached.bin");
      writeFileSync(path, `attached ${randomUUID()}`);
      const attached = value(await w.device.attach(host.id, path));
      const fileId = attached.item.item_id ?? "";
      const edgeId = attached.edge.edge_id ?? "";
      const report = await sent(w.device);
      expect(report.answered, JSON.stringify(report)).toBe(3);
      const hash = String(
        value(await w.device.get(fileId)).properties.blob_ref,
      );
      expect((await w.client().downloadBlob(hash)).status).toBe(200);

      await w.restore(image);
      expect(
        (await w.client().downloadBlob(hash)).status,
        "the restored server still holds the bytes, so it lost nothing",
      ).toBe(404);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note", "core.file"], "library"));

      expect(await keptBlocked(w.device)).toEqual([
        ["create_edge", edgeId],
        ["create_item", fileId],
        ["upload_blob", ""],
      ]);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect((await w.client().downloadBlob(hash)).status).toBe(200);
      expect(await title(w.client(), fileId)).toBe("attached.bin");
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup through a hydration of another slice before any catch-up",
    async () => {
      const w = await world("restored-other-slice");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "made since the backup");
      await sent(w.device);

      await w.restore(image);
      value(await w.device.hydrate(["core.note", "core.task"], "library"));

      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await title(w.client(), id)).toBe("made since the backup");
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of an item another client purged after this device edited it, through a hydration of another slice before any catch-up",
    async () => {
      const w = await world("purged-other-slice");
      const held = await note(w.client(), "purged elsewhere");
      value(await w.device.catchUp());
      value(
        await w.device.update(held.id, {
          properties: { title: "edited here" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      expect((await w.client().deleteItem(held.id)).ok).toBe(true);
      expect((await w.client().purgeItem(held.id)).ok).toBe(true);

      value(await w.device.hydrate(["core.note", "core.task"], "library"));

      expect(
        await keptBlocked(w.device),
        "an item the server's log shows purged was kept as lost to a restore",
      ).toEqual([]);
      expect((await w.device.get(held.id)).ok).toBe(false);
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of an item another client edited and then purged after this device edited it, through a hydration of another slice before any catch-up",
    async () => {
      const w = await world("purged-later-other-slice");
      const held = await note(w.client(), "edited and purged elsewhere");
      value(await w.device.catchUp());
      value(
        await w.device.update(held.id, {
          properties: { title: "edited here" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      const theirs = await w.client().updateItem(held.id, {
        properties: { title: "edited elsewhere" },
        version: held.version + 1,
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      expect((await w.client().deleteItem(held.id)).ok).toBe(true);
      expect((await w.client().purgeItem(held.id)).ok).toBe(true);

      value(await w.device.hydrate(["core.note", "core.task"], "library"));

      expect(
        await keptBlocked(w.device),
        "an item the log shows edited here, then edited and purged elsewhere, was kept as lost to a restore",
      ).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "keeps an item another client wrote and purged past this device's edit on a server restored behind that edit, through a hydration of another slice before any catch-up",
    async () => {
      const w = await world("purged-restored-behind-edit");
      const held = await note(w.client(), "restored behind the edit");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.update(held.id, {
          properties: { title: "edited here" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);

      // Restored after the copy's cursor, so the log still holds the copy's last event; others then write the edit's version and past it.
      await w.restore(image);
      for (const [title, version] of [
        ["theirs", held.version],
        ["theirs, again", held.version + 1],
      ] as const) {
        const theirs = await w.client().updateItem(held.id, {
          properties: { title },
          version,
        });
        expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      }
      expect((await w.client().deleteItem(held.id)).ok).toBe(true);
      expect((await w.client().purgeItem(held.id)).ok).toBe(true);

      value(await w.device.hydrate(["core.note", "core.task"], "library"));

      expect(
        await keptBlocked(w.device),
        "a purge past an edit the restored server never held let the edit go",
      ).toEqual([["create_item", held.id]]);
    },
    TIMEOUT,
  );

  it(
    "keeps an item this device moved to another state where others moved, edited and purged it on a server restored behind the move, through a hydration of another slice before any catch-up",
    async () => {
      const w = await world("purged-restored-behind-move");
      const held = await note(w.client(), "restored behind the move");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.transitionItem(held.id, "archived"));
      expect((await sent(w.device)).answered).toBe(1);

      // A move keeps the version and content, so another client's move shows the row as the copy held it before its own.
      await w.restore(image);
      const moved = await w.client().transitionItem(held.id, "archived");
      expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
      const theirs = await w.client().updateItem(held.id, {
        properties: { title: "theirs" },
        version: held.version,
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      expect((await w.client().deleteItem(held.id)).ok).toBe(true);
      expect((await w.client().purgeItem(held.id)).ok).toBe(true);

      value(await w.device.hydrate(["core.note", "core.task"], "library"));

      expect(
        await keptBlocked(w.device),
        "a purge over a move the restored server never held let the move go",
      ).toEqual([["create_item", held.id]]);
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of an item another client tagged, edited and purged after this device edited it, where the copy took its edit's event before the answer",
    async () => {
      for (const [tagged, aged] of [
        [true, false],
        [false, false],
        [true, true],
        [false, true],
      ]) {
        const w = await world(
          `purged-tagged-${String(tagged)}-${aged ? "aged" : "fresh"}`,
        );
        const held = await note(w.client(), "tagged elsewhere");
        value(await w.device.catchUp());
        // The answer is lost, so the copy takes the edit's event first and keeps its receipt, unshown, from the answer sent again.
        w.loseAnswers(
          (method, path) => method !== "GET" && path === `/items/${held.id}`,
        );
        value(
          await w.device.update(held.id, {
            properties: { title: "edited here" },
            version: held.version,
          }),
        );
        value(await w.device.drain());
        w.loseAnswers(() => false);
        value(await w.device.catchUp());
        // Aged, the answer is recorded more than thirty days after the copy took the edit's event, which then shows it no longer (`device/receipt-event-taken-first`).
        if (aged)
          process.env.MARFA_TEST_FAULT = `clock-offset=${String(31 * DAY_MS)}`;
        try {
          expect((await sent(w.device)).answered).toBe(1);
        } finally {
          delete process.env.MARFA_TEST_FAULT;
        }

        if (tagged)
          expect(
            (await w.client().replaceTags(held.id, { tags: ["theirs"] })).ok,
          ).toBe(true);
        const theirs = await w.client().updateItem(held.id, {
          properties: { title: "edited elsewhere" },
          version: held.version + 1,
        });
        expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
        expect((await w.client().deleteItem(held.id)).ok).toBe(true);
        expect((await w.client().purgeItem(held.id)).ok).toBe(true);

        value(await w.device.hydrate(["core.note", "core.task"], "library"));

        // The witness: aged and with no tag write, nothing shows the version set aside.
        expect(
          await keptBlocked(w.device),
          tagged || !aged
            ? "the edit's own event or a tag write showing the version set aside did not let the purged item go"
            : "an item with no write after the cursor showing the version set aside was let go",
        ).toEqual(tagged || !aged ? [] : [["create_item", held.id]]);
      }
    },
    TIMEOUT * 2,
  );

  it(
    "keeps nothing of an item another client purged after the hydration brought it, where the replay carries the purge and the log cannot be read",
    async ({ signal }) => {
      const w = await world("purged-replayed");
      const held = await note(w.client(), "purged during the replay");
      value(await w.device.catchUp());
      value(
        await w.device.update(held.id, {
          properties: { title: "edited here" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);

      // Held after the fill brought the item, so the purge lands in the replay; the failed read of the log leaves the replay's own proof alone.
      const gate = new Gate(
        tempFolder("marfa-purged-replayed-"),
        "gate-hydration-replay",
      );
      process.env.MARFA_TEST_FAULT = `${gate.env.MARFA_TEST_FAULT},restore-check-log-read`;
      try {
        const hydration = w.device.hydrate(
          ["core.note", "core.task"],
          "library",
        );
        await pollUntil(
          "the hydration to fill before its replay",
          () => (gate.reached() === 1 ? true : undefined),
          signal,
        );
        expect((await w.client().deleteItem(held.id)).ok).toBe(true);
        expect((await w.client().purgeItem(held.id)).ok).toBe(true);
        gate.release("all");
        value(await hydration);
      } finally {
        delete process.env.MARFA_TEST_FAULT;
      }

      expect(
        await keptBlocked(w.device),
        "an item the replay showed purged after the fill brought it was kept as lost to a restore",
      ).toEqual([]);
      expect((await w.device.get(held.id)).ok).toBe(false);
    },
    TIMEOUT,
  );

  it(
    "keeps an item this device moved to another state where others moved and purged it on a server restored behind the move, after the hydration brought it, where the log cannot be read",
    async ({ signal }) => {
      const w = await world("purged-replayed-behind-move");
      const held = await note(w.client(), "moved, then purged in the replay");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.transitionItem(held.id, "archived"));
      expect((await sent(w.device)).answered).toBe(1);
      await w.restore(image);

      // The fill brings the version and content the copy set aside; the moves after it, stamped later, show this device's move by time alone.
      const gate = new Gate(
        tempFolder("marfa-purged-replayed-behind-move-"),
        "gate-hydration-replay",
      );
      process.env.MARFA_TEST_FAULT = `${gate.env.MARFA_TEST_FAULT},restore-check-log-read`;
      try {
        const hydration = w.device.hydrate(
          ["core.note", "core.task"],
          "library",
        );
        await pollUntil(
          "the hydration to fill before its replay",
          () => (gate.reached() === 1 ? true : undefined),
          signal,
        );
        const moved = await w.client().transitionItem(held.id, "archived");
        expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
        expect((await w.client().deleteItem(held.id)).ok).toBe(true);
        expect((await w.client().purgeItem(held.id)).ok).toBe(true);
        gate.release("all");
        value(await hydration);
      } finally {
        delete process.env.MARFA_TEST_FAULT;
      }

      expect(
        await keptBlocked(w.device),
        "a purge the replay took let go of a move the restored server never held",
      ).toEqual([["create_item", held.id]]);
    },
    TIMEOUT,
  );

  it(
    "keeps an item another client purged during the replay of a hydration that found a restore",
    async ({ signal }) => {
      const w = await world("purged-restored-replay");
      const held = await note(w.client(), "purged on the restored server");
      value(await w.device.catchUp());
      value(
        await w.device.update(held.id, {
          properties: { title: "edited here" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      const image = await w.original.image();
      const lost = await made(w.device, "made since the backup");
      expect((await sent(w.device)).answered).toBe(1);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      const gate = new Gate(
        tempFolder("marfa-purged-restored-replay-"),
        "gate-hydration-replay",
      );
      process.env.MARFA_TEST_FAULT = gate.env.MARFA_TEST_FAULT;
      try {
        const hydration = w.device.hydrate(["core.note"], "library");
        await pollUntil(
          "the hydration to fill before its replay",
          () => (gate.reached() === 1 ? true : undefined),
          signal,
        );
        expect((await w.client().deleteItem(held.id)).ok).toBe(true);
        expect((await w.client().purgeItem(held.id)).ok).toBe(true);
        gate.release("all");
        value(await hydration);
      } finally {
        delete process.env.MARFA_TEST_FAULT;
      }

      // A purge on the restored server says nothing of what it lost, so the item stays for the person to withdraw.
      expect((await keptBlocked(w.device)).sort()).toEqual(
        [
          ["create_item", held.id],
          ["create_item", lost],
        ].sort(),
      );
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of a change another client made at the version the copy held",
    async () => {
      const w = await world("restored-moved-on");
      const held = await note(w.client(), "tagged elsewhere");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "made since the backup");
      await sent(w.device);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      // After the copy expired, so it holds the item as it was before.
      const tagged = await w.client().addTags(held.id, ["elsewhere"]);
      expect(tagged.ok, JSON.stringify(tagged.error)).toBe(true);
      const now = await w.client().getItem(held.id);
      expect(
        now.ok && now.data.item.version,
        "the tags moved the item to another version",
      ).toBe(held.version);
      value(await w.device.hydrate(["core.note"], "library"));

      expect(
        await keptBlocked(w.device),
        "a change the restored server made after the copy held the item was put back over",
      ).toEqual([["create_item", id]]);
      expect(value(await w.device.get(held.id)).tags).toEqual(["elsewhere"]);
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup under a source its key claims, under that source",
    async () => {
      const w = await world("restored-claimed");
      const own = await claim(w, "restored-claimed-folder");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const sourceId = `${randomUUID()}.md`;
      const id = await keyed(
        w,
        "made under the claim",
        "restored-claimed-folder",
        sourceId,
      );

      await w.restore(image);
      expect((await w.client().getItem(id)).status).toBe(404);
      const clash = await w.client().createItem({
        type: "core.note",
        tier: "library",
        properties: { title: "under the key's own source" },
        source_id: sourceId,
      });
      expect(clash.ok, JSON.stringify(clash.error)).toBe(true);
      expect(clash.data.item.source).toBe(own);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);

      value(await w.device.release({ reason: "server_restored" }));
      const report = value(await w.device.drain());
      expect(
        report.verdicts.map((entry) => [entry.verdict, entry.reason ?? null]),
        JSON.stringify(report),
      ).toEqual([["accepted", null]]);
      const back = await w.client().getItem(id);
      expect(back.ok, JSON.stringify(back.error)).toBe(true);
      expect(
        [back.data.item.source, back.data.item.source_id],
        "the kept create came back under the key's own source",
      ).toEqual(["restored-claimed-folder", sourceId]);
      expect(back.data.item.properties.title).toBe("made under the claim");
      const left = await w.client().getItem(clash.data.item.id);
      expect(left.ok && left.data.item.properties.title).toBe(
        "under the key's own source",
      );
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup under a source the restored key does not claim, blocked until it does",
    async () => {
      const w = await world("restored-unclaimed");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await claim(w, "restored-unclaimed-folder");
      const id = await keyed(
        w,
        "made under a later claim",
        "restored-unclaimed-folder",
        `${randomUUID()}.md`,
      );

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);

      value(await w.device.release({ reason: "server_restored" }));
      const refused = value(await w.device.drain());
      expect(
        refused.verdicts.map((entry) => [entry.verdict, entry.reason]),
        "a create the restored key may not send under its source was dropped or sent under another",
      ).toEqual([["blocked", "credential_refused"]]);
      expect(refused.unclaimed_sources).toEqual(["restored-unclaimed-folder"]);
      expect((await w.client().getItem(id)).status).toBe(404);
      expect(value(await w.device.get(id)).properties.title).toBe(
        "made under a later claim",
      );

      await claim(w, "restored-unclaimed-folder");
      value(await w.device.drain());
      const back = await w.client().getItem(id);
      expect(back.ok, JSON.stringify(back.error)).toBe(true);
      expect(back.data.item.source).toBe("restored-unclaimed-folder");
    },
    TIMEOUT,
  );

  it(
    "keeps another client's edit to a kept item whose create's answer was lost, draining again under a key of another source that claims the item's",
    async () => {
      const w = await world("restored-lost-answer");
      await claim(w, "restored-lost-folder");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await keyed(
        w,
        "made under the claim",
        "restored-lost-folder",
        `${randomUUID()}.md`,
      );

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);
      const kept = value(await w.device.get(id));
      value(
        await w.device.update(id, {
          properties: { body: "edited on the device" },
          version: kept.version,
        }),
      );
      value(await w.device.release({ reason: "server_restored" }));
      w.loseAnswers((method, path) => method === "POST" && path === "/items");
      value(await w.device.drain());
      w.loseAnswers(() => false);
      const landed = await w.client().getItem(id);
      expect(landed.ok, "the kept create never reached the server").toBe(true);
      expect(landed.data.item.properties.title).toBe("made under the claim");

      const edited = await w.client().updateItem(id, {
        properties: { title: "edited elsewhere" },
        version: landed.data.item.version,
      });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);

      const minted = await controlRequest(w.socket(), "/keys", {
        method: "POST",
        body: {
          label: "restored-lost-answer-other",
          source: `restored-lost-other-${randomUUID().slice(0, 8)}`,
          type_permissions: { "core.note": "write" },
          sources: ["restored-lost-folder"],
        },
      });
      expect(minted.status, JSON.stringify(minted.body)).toBe(201);
      const other = w.device.reopen({ key: minted.body.key as string });
      value(await other.hydrate(["core.note"], "library"));
      const before = w.sent.length;
      const report = value(await other.drain());

      expect(
        w.sent.slice(before).filter((line) => line === "POST /items"),
        "the kept create went again under the other key",
      ).toEqual([]);
      expect(
        report.verdicts.find((entry) => entry.kind === "create_item")?.verdict,
        JSON.stringify(report),
      ).toBe("accepted");
      const read = await w.client().getItem(id);
      expect(read.ok, JSON.stringify(read.error)).toBe(true);
      expect(
        [read.data.item.properties.title, read.data.item.properties.body],
        "the other client's edit or the device's later edit was lost",
      ).toEqual(["edited elsewhere", "edited on the device"]);
      expect(value(await other.get(id)).properties).toMatchObject({
        title: "edited elsewhere",
        body: "edited on the device",
      });
    },
    TIMEOUT,
  );
});

describe("a write a restored server lost, released after another writer changed what it names", () => {
  it(
    "keeps an edge update blocked where another writer removed the edge, and makes the edge again on the next release",
    async () => {
      const { w, edgeId } = await edgeKeptAfterRestore("restored-edge-gone");
      const removed = await w.client().deleteEdge(edgeId);
      expect(removed.ok, JSON.stringify(removed.error)).toBe(true);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(
        writesTo(w, `PATCH /edges/${edgeId}`),
        "the kept update was never sent, so nothing below is about its answer",
      ).toHaveLength(1);
      expect(
        await keptBlocked(w.device),
        "the update the server answered 404 was dropped with the person's edge",
      ).toEqual([["update_edge", edgeId]]);
      expect((await w.client().getEdge(edgeId)).status).toBe(404);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const created = writesTo(w, "POST /edges");
      expect(created).toHaveLength(1);
      expect(created[0]?.body).toMatchObject({
        id: edgeId,
        edge_type: "references",
        properties: { weight: 2 },
      });
      expect(
        created[0]?.key,
        "the create went under the key the server keeps its refusal under",
      ).not.toBe(writesTo(w, `PATCH /edges/${edgeId}`)[0]?.key);
      const back = await w.client().getEdge(edgeId);
      expect(back.ok, JSON.stringify(back.error)).toBe(true);
      expect(back.data.edge.properties).toMatchObject({ weight: 2 });
      expect(await queue(w.device)).toEqual(
        expect.not.arrayContaining([
          expect.objectContaining({ verdict: "blocked" }),
        ]),
      );
    },
    TIMEOUT,
  );

  it(
    "keeps an edge made again blocked where another writer's edge now joins the same items",
    async () => {
      const { w, from, to, edgeId } = await edgeKeptAfterRestore(
        "restored-edge-gone-occupied",
      );
      const removed = await w.client().deleteEdge(edgeId);
      expect(removed.ok, JSON.stringify(removed.error)).toBe(true);
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const theirs = await w.client().createEdge({
        from_id: from.id,
        to_id: to.id,
        edge_type: "references",
        properties: { weight: 7 },
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(
        writesTo(w, "POST /edges"),
        "the edge was not sent again, so nothing below is about its answer",
      ).toHaveLength(1);
      expect(await keptBlocked(w.device)).toEqual([["update_edge", edgeId]]);
      const held = await w.client().getEdge(theirs.data.edge.id);
      expect(held.ok && held.data.edge.properties).toMatchObject({
        weight: 7,
      });
    },
    TIMEOUT,
  );

  it(
    "keeps an edge update blocked on the edge another writer changed since, leaves it out of a release of every blocked write, and sends it on that edge when released alone",
    async () => {
      const { w, edgeId } = await edgeKeptAfterRestore("restored-edge-changed");
      const read = await w.client().getEdge(edgeId);
      expect(read.ok, JSON.stringify(read.error)).toBe(true);
      const changed = await w.client().updateEdge(edgeId, {
        properties: { weight: 5 },
        version: read.data.edge.version,
      });
      expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
      const theirs = changed.data.edge;

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(writesTo(w, `PATCH /edges/${edgeId}`)).toHaveLength(1);
      expect(await keptBlocked(w.device)).toEqual([["update_edge", edgeId]]);

      expect(
        value(await w.device.release({ reason: "server_restored" })),
        "a release of every blocked write sent the person's edge over another writer's change",
      ).toBe(0);
      value(await w.device.drain());
      expect(writesTo(w, `PATCH /edges/${edgeId}`)).toHaveLength(1);

      const [kept] = await queue(w.device);
      value(await w.device.release({ id: kept?.id ?? "" }));
      value(await w.device.drain());
      const sentAgain = writesTo(w, `PATCH /edges/${edgeId}`);
      expect(sentAgain).toHaveLength(2);
      expect(sentAgain[1]?.body).toMatchObject({
        version: theirs.version,
        fingerprint: theirs.fingerprint,
      });
      const after = await w.client().getEdge(edgeId);
      expect(after.ok && after.data.edge.properties).toMatchObject({
        weight: 2,
      });
    },
    TIMEOUT,
  );

  it(
    "keeps a removal blocked on the item another writer changed since, leaves it out of a release of every blocked write, and sends it on that item when released alone",
    async () => {
      const w = await world("restored-lifecycle-changed");
      const held = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.deleteItem(held.id));
      expect((await sent(w.device)).answered).toBe(1);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      const [removal] = await queue(w.device);
      expect(
        [removal?.verdict, removal?.reason],
        "the removal the restored server lost was not kept",
      ).toEqual(["blocked", "server_restored"]);
      const edited = await w.client().updateItem(held.id, {
        properties: { title: "edited since" },
        version: held.version,
      });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
      const theirs = edited.data.item;

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const tried = w.writes.length;
      expect((await queue(w.device))[0]?.verdict).toBe("blocked");
      expect(await title(w.client(), held.id)).toBe("edited since");

      expect(
        value(await w.device.release({ reason: "server_restored" })),
        "a release of every blocked write binned an item another writer changed since",
      ).toBe(0);
      value(await w.device.drain());
      expect(w.writes.length).toBe(tried);

      value(await w.device.release({ id: removal?.id ?? "" }));
      value(await w.device.drain());
      const last = w.writes.at(-1);
      expect(
        [last?.query.get("version"), last?.query.get("fingerprint")],
        `the release named a base the person was never shown: ${JSON.stringify(last)}`,
      ).toEqual([String(theirs.version), theirs.fingerprint]);
      const binned = await w.client().getItem(held.id, "any");
      expect(binned.ok, JSON.stringify(binned.error)).toBe(true);
      expect(binned.data.item.state).toBe("trashed");
    },
    TIMEOUT,
  );

  it(
    "keeps blocked an item made again where another writer made an item at its ID, and keeps a copy beside it once released again",
    async () => {
      const w = await world("restored-original-occupied");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "made since the backup");
      await sent(w.device);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);
      const theirs = await w.client().createItem({
        id,
        type: "core.note",
        tier: "library",
        properties: { title: "made elsewhere at that id" },
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const creates = writesTo(w, "POST /items");
      expect(creates.at(-1)?.body).toMatchObject({ id, mode: "create_only" });
      expect(
        await keptBlocked(w.device),
        "the create was taken as the item another writer made",
      ).toEqual([["create_item", id]]);
      expect(await title(w.client(), id)).toBe("made elsewhere at that id");

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const copy = writesTo(w, "POST /items").at(-1);
      expect(copy?.body).toMatchObject({
        conflicted_copy_of: id,
        properties: { title: "made since the backup" },
      });
      const copyId = String(copy?.body.id);
      expect(await title(w.client(), copyId)).toBe("made since the backup");
      expect(await title(w.client(), id)).toBe("made elsewhere at that id");
    },
    TIMEOUT,
  );

  // The server's clock moves on and its log loses events, which a second
  // run against the same image could not undo.
  it(
    "puts back an edit the stream showed where another writer moved the item on after the restore and the log aged past the copy's cursor",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("restored-aged-moved-on");
      const held = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.update(held.id, {
          properties: { title: "after the backup" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      const cursor = value(await w.device.catchUp()).cursor;

      await w.restore(image);
      let version = held.version;
      for (const title of ["theirs once", "theirs twice"]) {
        const edited = await w.client().updateItem(held.id, {
          properties: { title },
          version,
        });
        expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
        version = edited.data.item.version;
      }
      await ageLogPast(w, image, cursor, signal);

      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(filled.in_place).toBe(true);
      expect(
        await keptBlocked(w.device),
        "the fill took the later version over the person's edit and kept nothing",
      ).toEqual([["update_item", held.id]]);
      expect(value(await w.device.get(held.id)).properties.title).toBe(
        "after the backup",
      );
    },
  );

  /** A copy that took this device's edit, a link it made and two notes, and a server put back to before them whose log has let go of exactly the copy's last event. */
  async function lastEventGone(
    label: string,
    signal: AbortSignal,
    away: (w: World) => Promise<void> = () => Promise.resolve(),
  ): Promise<{ w: World; id: string; link: string }> {
    const w = await world(label);
    const held = await note(w.client(), "before the backup");
    const other = await note(w.client(), "linked since");
    value(await w.device.catchUp());
    const image = await w.original.image();
    value(
      await w.device.update(held.id, {
        properties: { title: "after the backup" },
        version: held.version,
      }),
    );
    const link = value(
      await w.device.createEdge({
        source: held.id,
        target: other.id,
        type: "references",
        properties: { weight: 1 },
      }),
    ).edge_id;
    expect((await sent(w.device)).answered).toBe(2);
    for (const n of [1, 2]) await note(w.client(), `lost ${String(n)}`);
    const cursor = value(await w.device.catchUp()).cursor;
    await away(w);

    await w.restore(image);
    const edited = await w.client().updateItem(held.id, {
      properties: { title: "theirs" },
      version: held.version,
    });
    expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
    // The edit and the three notes it writes bring the log to the copy's cursor again.
    await ageLogPast(w, image, String(Number(cursor) - 1), signal);
    await nextHeld(w, cursor, signal);
    return { w, id: held.id, link: link ?? "" };
  }

  async function nextHeld(
    w: World,
    cursor: string,
    signal: AbortSignal,
  ): Promise<void> {
    const next = await withStream(
      w.upstream(),
      w.original.workingKey,
      { lastEventId: cursor },
      (stream) =>
        collectUntil(
          stream,
          (seen) => seen.length > 1,
          "the event after the cursor",
          signal,
        ),
    );
    expect(next.events[1]?.event).toBe("item.created");
  }

  // The server's clock moves on and its log loses events, which a second
  // run against the same image could not undo.
  it(
    "puts back an edit the stream showed where another writer moved the item on after the restore and the log starts right after the copy's cursor, when the copy is filled again",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const { w, id } = await lastEventGone("restored-aged-gap", signal);
      value(await w.device.refill());
      expect(await keptBlocked(w.device)).toContainEqual(["update_item", id]);
    },
  );

  // As above.
  it.for(["a catch-up", "a held stream", "a held stream opened again"])(
    "fills the copy again in place and puts back an edit and a link the stream showed, where %s meets a restored server's log that starts right after the copy's cursor",
    { retry: 0, timeout: TIMEOUT },
    async (how, { signal }) => {
      let following: ReturnType<CliDevice["follow"]> | undefined;
      const { w, id, link } = await lastEventGone(
        "restored-last-event-gone",
        signal,
        async (away) => {
          if (how !== "a held stream opened again") return;
          const from = away.sent.length;
          following = away.device.follow(120);
          await pollUntil(
            "the held stream",
            () =>
              away.sent.slice(from).includes("GET /events") ? true : undefined,
            signal,
          );
          away.answerInstead(() => ({ status: 503, body: {} }));
        },
      );
      w.answerInstead(() => undefined);
      const ended =
        how === "a catch-up"
          ? await w.device.catchUp()
          : await (following ?? w.device.follow(5));
      expect(
        expired(ended),
        "the stream went on from an event that the log no longer holds",
      ).toBe("copy_expired");
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(filled.in_place).toBe(true);
      expect(await keptBlocked(w.device)).toEqual([
        ["create_edge", link],
        ["update_item", id],
      ]);
      expect(value(await w.device.get(id)).properties.title).toBe(
        "after the backup",
      );
    },
  );

  // As above.
  it.for([
    ["the same slice", ["core.note"]],
    ["another slice", ["core.note", "core.task"]],
  ] as const)(
    "puts back an edit and a link the stream showed, where the copy is hydrated with %s and a restored server's log starts right after its cursor",
    { retry: 0, timeout: TIMEOUT },
    async ([, types], { signal }) => {
      const { w, id, link } = await lastEventGone("hydrated-gap", signal);
      value(await w.device.hydrate([...types], "library"));
      expect(await keptBlocked(w.device)).toEqual([
        ["create_edge", link],
        ["update_item", id],
      ]);
    },
  );

  // As above.
  it(
    "fills the copy once and keeps nothing, where the log of a server that was not restored starts right after the copy's cursor",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("last-event-gone");
      const [stays, moves, goes, first, second] = await Promise.all(
        ["stays", "moves on", "goes", "one", "two"].map((title) =>
          note(w.client(), title),
        ),
      );
      const edge = await w.client().createEdge({
        from_id: first!.id,
        to_id: second!.id,
        edge_type: "references",
        properties: { weight: 1 },
      });
      expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
      const link = edge.data.edge;
      value(await w.device.catchUp());
      for (const { id, version } of [stays!, moves!, goes!])
        value(
          await w.device.update(id, {
            version,
            properties: { body: "this device's edit" },
          }),
        );
      value(
        await w.device.updateEdge(link.id, {
          version: link.version,
          properties: { weight: 2 },
        }),
      );
      expect((await sent(w.device)).answered).toBe(4);
      const { cursor } = value(await w.device.catchUp());
      await ageLogPast(
        w,
        w.original.stateDir,
        String(Number(cursor) - 1),
        signal,
        0,
      );
      await nextHeld(w, cursor, signal);
      const moved = await w.client().getItem(moves!.id);
      const theirs = await w.client().updateItem(moves!.id, {
        version: moved.data.item.version,
        properties: { body: "another client's edit" },
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      expect((await w.client().deleteEdge(link.id)).ok).toBe(true);
      expect((await w.client().deleteItem(goes!.id)).ok).toBe(true);
      const purged = await w.client().purgeItem(goes!.id);
      expect(purged.ok, JSON.stringify(purged.error)).toBe(true);

      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(filled.in_place).toBe(true);
      expect(await queue(w.device)).toEqual([]);
      const fresh = w.deviceWith(w.original.workingKey, "last-event-gone-new");
      value(await fresh.hydrate(["core.note"], "library"));
      const held = value(await fresh.list({ limit: 50 }));
      expect(held.map((item) => item.id)).not.toContain(goes!.id);
      expect(value(await w.device.list({ limit: 50 }))).toEqual(held);

      await note(w.client(), "after the fill");
      expect(value(await w.device.catchUp()).applied).toBe(1);
      value(await w.device.follow(1));
    },
  );

  // The server's clock moves on and its log loses events, which a second
  // run against the same server could not undo.
  it(
    "takes an item whose history holds this device's edit when the log aged past the copy's cursor, and keeps nothing",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("aged-history-holds");
      const held = await note(w.client(), "before");
      value(await w.device.catchUp());
      const mine = value(
        await w.device.update(held.id, {
          properties: { title: "this device's edit" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      const cursor = value(await w.device.catchUp()).cursor;
      const read = await w.client().getItem(held.id);
      expect(read.ok && read.data.item.version).toBeGreaterThan(held.version);
      const edited = await w.client().updateItem(held.id, {
        properties: { title: "another writer's since" },
        version: read.data.item.version,
      });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
      await ageLogPast(w, w.original.stateDir, cursor, signal);

      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      const asked = w.sent.length;
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(filled.in_place).toBe(true);
      expect(
        w.sent.slice(asked),
        "the fill took the item without checking its history for the person's edit",
      ).toContain(`GET /items/${held.id}/versions`);
      expect(
        (await queue(w.device)).filter((write) => write.id !== mine.id),
      ).toEqual([]);
      expect(value(await w.device.get(held.id)).properties.title).toBe(
        "another writer's since",
      );
    },
  );

  it(
    "sends a merge of an edit the restored server lost without asking the server to resolve",
    async () => {
      const w = await world("restored-merge");
      const held = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.update(held.id, {
          properties: { body: "mine after the backup" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);

      await w.restore(image);
      const edited = await w.client().updateItem(held.id, {
        properties: { title: "theirs after the restore" },
        version: held.version,
      });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["update_item", held.id]]);
      w.writes.splice(0);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const [merge] = writesTo(w, `PATCH /items/${held.id}`);
      expect(
        merge?.query.get("conflict"),
        "the merge asked the server to resolve a field both sides changed",
      ).toBeNull();
      expect(merge?.body).toMatchObject({ version: held.version });
      expect(merge?.body.version_match).toBeUndefined();
      const read = await w.client().getItem(held.id);
      expect(read.ok && read.data.item.properties).toMatchObject({
        title: "theirs after the restore",
        body: "mine after the backup",
      });
    },
    TIMEOUT,
  );
});

async function drainAfterRowsEvent(label: string, failRead: boolean) {
  const w = await world(label);
  const row = uuidv7();
  const { type, items } = await steps(w.client(), label, [[put(row, 1)]]);
  const item = items[0] ?? "";
  value(await w.device.hydrate([type], "library"));
  value(await w.device.holdTable(type, "steps"));
  value(await w.device.catchUp());
  // Past what an event carries of values, so its event names the rows alone.
  const note = "x".repeat(1024);
  value(
    await w.device.writeRows(
      item,
      "steps",
      Array.from({ length: 80 }, () => ({
        op: "put",
        id: uuidv7(),
        values: { count: 1, note },
      })),
    ),
  );
  expect(value(await w.device.drain()).answered).toBe(1);
  const later = value(
    await w.device.writeRows(item, "steps", [
      { op: "patch", id: row, values: { note: "later" } },
    ]),
  );
  const read = `GET /items/${item}/tables/steps/rows`;
  const rows = `POST /items/${item}/tables/steps/rows`;
  if (failRead)
    w.answerInstead((method, path) =>
      `${method} ${path}` === read
        ? {
            status: 400,
            body: {
              error: {
                code: "validation_failed",
                message: "the request does not read",
              },
            },
          }
        : undefined,
    );
  const before = w.sent.length;
  const report = value(await w.device.drain());
  const during = w.sent.slice(before);
  expect(during, "the drain's catch-up did not re-read the rows").toContain(
    read,
  );
  return {
    w,
    item,
    row,
    later,
    report,
    sentRows: during.filter((line) => line === rows),
  };
}

describe("table rows a server restored behind lost", () => {
  it(
    "keeps the rows this device wrote and removed since the backup, blocked until released, where the copy had not caught up past them",
    async () => {
      const w = await world("restored-rows-level");
      const [kept, changed, removed] = [uuidv7(), uuidv7(), uuidv7()];
      const { type, items } = await steps(w.client(), "restored-rows-level", [
        [put(kept, 1), put(changed, 2), put(removed, 3)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      const added = uuidv7();
      value(
        await w.device.writeRows(item, "steps", [
          put(changed, 20),
          put(added, 4),
          { op: "delete", id: removed },
        ]),
      );
      expect((await sent(w.device)).answered).toBe(1);

      await w.restore(image);
      expect(await serverSteps(w.client(), item)).toEqual({
        [kept]: 1,
        [changed]: 2,
        [removed]: 3,
      });
      expect(
        expired(await w.device.catchUp()),
        "a copy level with the restored server's log took it as holding the rows",
      ).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());

      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      const written = { [kept]: 1, [changed]: 20, [added]: 4 };
      expect(await copySteps(w.device, item)).toEqual(written);
      const before = w.sent.length;
      value(await w.device.drain());
      expect(
        w.sent.slice(before).filter((line) => line.startsWith("POST /items")),
        "a blocked row write was sent",
      ).toEqual([]);

      const held = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      expect(value(await w.device.release({ reason: "server_restored" }))).toBe(
        1,
      );
      value(await w.device.drain());
      expect(await serverSteps(w.client(), item)).toEqual(written);
      expect(
        (await queue(w.device)).filter((write) => write.verdict === "blocked"),
      ).toEqual([]);
      expect(
        byId(rowWritesTo(w, item, from).flat()),
        "a kept row write did not name the row the restored server held",
      ).toEqual(
        byId([
          { ...put(changed, 20), ...named(held[changed]) },
          { ...put(added, 4), ...named(held[added]) },
          { op: "delete", id: removed, ...named(held[removed]) },
        ]),
      );
    },
    TIMEOUT,
  );

  it(
    "keeps the rows this device wrote since the backup where the restored server has written past the copy's cursor, and nothing of a table it holds as the copy did",
    async () => {
      const w = await world("restored-rows-anchor");
      const [lost, untouched] = [uuidv7(), uuidv7()];
      const { type, items } = await steps(w.client(), "restored-rows-anchor", [
        [put(lost, 1)],
        [put(untouched, 1)],
      ]);
      const [written, whole] = [items[0] ?? "", items[1] ?? ""];
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(written, "steps", [put(lost, 10)]));
      await sent(w.device);
      value(await w.device.catchUp());

      await w.restore(image);
      await note(w.client(), "written after the restore");
      await note(w.client(), "and again");
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());

      expect(
        await keptBlocked(w.device),
        "the rows the restored server lost were not kept, or a table it holds as the copy did kept a write",
      ).toEqual([["write_rows", written]]);
      expect(await copySteps(w.device, written)).toEqual({ [lost]: 10 });
      expect(await copySteps(w.device, whole)).toEqual({ [untouched]: 1 });

      const held = await serverRows(w.client(), written);
      const from = w.rowWrites.length;
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await serverSteps(w.client(), written)).toEqual({ [lost]: 10 });
      expect(rowWritesTo(w, written, from)).toEqual([
        [{ ...put(lost, 10), ...named(held[lost]) }],
      ]);
    },
    TIMEOUT,
  );

  it(
    "sends a row write queued before the restore once the kept rows are withdrawn, refusing none of it",
    async () => {
      const w = await world("restored-rows-withdrawn");
      const row = uuidv7();
      const { type, items } = await steps(
        w.client(),
        "restored-rows-withdrawn",
        [[put(row, 1)]],
      );
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(item, "steps", [put(row, 2)]));
      await sent(w.device);
      const later = value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: row, values: { note: "later" } },
        ]),
      );

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      const [kept] = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      expect(kept, "no row write was kept").toBeDefined();
      expect(
        (await queue(w.device)).find((write) => write.id === later.id),
      ).toMatchObject({ follows: kept?.id, verdict: null });
      const held = w.sent.length;
      value(await w.device.drain());
      expect(
        w.sent
          .slice(held)
          .filter((line) => line === `POST /items/${item}/tables/steps/rows`),
        "the later write went ahead of the kept one",
      ).toEqual([]);

      value(await w.device.withdraw(kept?.id));
      value(await w.device.drain());
      expect(
        (await queue(w.device)).find((write) => write.id === later.id),
      ).toMatchObject({ verdict: "accepted" });
      const read = await w.client().rawRequest<{
        data: { id: string; values: Record<string, unknown> }[];
      }>(`/items/${item}/tables/steps/rows?limit=1000`);
      expect(read.data.data.find((one) => one.id === row)?.values).toEqual({
        count: 1,
        note: "later",
      });
    },
    TIMEOUT,
  );

  it(
    "holds a row write queued before the restore until the rows set aside are compared, so the values the restored server lost in the row's other columns are kept",
    async () => {
      const w = await world("restored-rows-held-back");
      const row = uuidv7();
      const { type, items } = await steps(
        w.client(),
        "restored-rows-held-back",
        [[put(row, 1)]],
      );
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(item, "steps", [put(row, 2)]));
      await sent(w.device);
      const later = value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: row, values: { note: "later" } },
        ]),
      );

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      const before = w.sent.length;
      value(await w.device.drain());
      expect(
        w.sent
          .slice(before)
          .filter((line) => line === `POST /items/${item}/tables/steps/rows`),
        "a row write was sent before the rows set aside were compared",
      ).toEqual([]);
      value(await w.device.fillTables());

      const [kept] = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      expect(kept, "no row write was kept").toBeDefined();
      expect(
        (await queue(w.device)).find((write) => write.id === later.id)?.follows,
      ).toBe(kept?.id);
      const held = w.sent.length;
      value(await w.device.drain());
      expect(
        w.sent
          .slice(held)
          .filter((line) => line === `POST /items/${item}/tables/steps/rows`),
        "the later write went ahead of the kept one",
      ).toEqual([]);

      const restored = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      expect(value(await w.device.release({ reason: "server_restored" }))).toBe(
        1,
      );
      value(await w.device.drain());
      const read = await w.client().rawRequest<{
        data: { id: string; values: Record<string, unknown> }[];
      }>(`/items/${item}/tables/steps/rows?limit=1000`);
      expect(read.data.data.find((one) => one.id === row)?.values).toEqual({
        count: 2,
        note: "later",
      });
      expect(
        rowWritesTo(w, item, from),
        "the kept write did not name the row inspected, or the later one named a base",
      ).toEqual([
        [{ ...put(row, 2), ...named(restored[row]) }],
        [{ op: "patch", id: row, values: { note: "later" } }],
      ]);
      expect(
        (await queue(w.device)).find((write) => write.id === later.id),
      ).toMatchObject({ verdict: "accepted" });
    },
    TIMEOUT,
  );

  it(
    "keeps the queue number of a row write queued before the restore when the kept rows go ahead of it, and numbers the kept write above it",
    async () => {
      const w = await world("restored-rows-numbered");
      const row = uuidv7();
      const { type, items } = await steps(
        w.client(),
        "restored-rows-numbered",
        [[put(row, 1)]],
      );
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(item, "steps", [put(row, 2)]));
      await sent(w.device);
      const later = value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: row, values: { note: "later" } },
        ]),
      );

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.drain());
      value(await w.device.fillTables());

      const queued = await queue(w.device);
      const kept = queued.find((write) => write.reason === "server_restored");
      const waiting = queued.find((write) => write.id === later.id);
      expect(kept, "no row write was kept").toBeDefined();
      expect(
        queued.indexOf(kept as QueuedWrite),
        "the kept write is not listed ahead of the write queued before it",
      ).toBeLessThan(queued.indexOf(waiting as QueuedWrite));
      expect(
        waiting?.seq,
        "the write queued before the restore lost the number it was given",
      ).toBe(later.seq);
      expect(kept?.seq).toBeGreaterThan(later.seq);
      expect(kept?.answered_after_seq ?? 0).toBeGreaterThanOrEqual(
        kept?.seq ?? Infinity,
      );

      const next = value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: row, values: { note: "next" } },
        ]),
      );
      expect(next.seq).toBeGreaterThan(kept?.seq ?? Infinity);
    },
    TIMEOUT,
  );

  it(
    "sends no row write a drain judged ready before its own catch-up set the table's rows aside",
    async () => {
      // The witness: with the re-read answered, the same drain sends the write.
      const sent = await drainAfterRowsEvent("rows-sent-mid-drain", false);
      expect(
        sent.sentRows,
        "the drain did not send the row write",
      ).toHaveLength(1);
      expect(
        (await queue(sent.w.device)).find(
          (write) => write.id === sent.later.id,
        ),
      ).toMatchObject({ verdict: "accepted" });

      const { w, item, row, later, report, sentRows } =
        await drainAfterRowsEvent("rows-held-mid-drain", true);
      expect(
        sentRows,
        "a row write went out after the drain's catch-up set its table's rows aside",
      ).toEqual([]);
      expect(report).toMatchObject({
        held: 1,
        stopped: null,
        unavailable: null,
      });
      expect(
        (await queue(w.device)).find((write) => write.id === later.id),
      ).toMatchObject({
        verdict: "blocked",
        reason: "awaiting_dependency",
        batched_with: null,
      });
      expect(value(await w.device.unsent()).map((write) => write.id)).toContain(
        later.id,
      );

      w.answerInstead(() => undefined);
      value(await w.device.fillTables());
      value(await w.device.drain());
      expect(
        (await queue(w.device)).find((write) => write.id === later.id),
      ).toMatchObject({ verdict: "accepted" });
      const held = await w.client().rawRequest<{
        data: { id: string; values: Record<string, unknown> }[];
      }>(`/items/${item}/tables/steps/rows?limit=1000`);
      expect(held.data.data.find((one) => one.id === row)?.values).toEqual({
        count: 1,
        note: "later",
      });
    },
    // Two servers of its own: the witness's and the held case's.
    TIMEOUT * 2,
  );

  it(
    "sets aside a row write whose rows the restored server answers 400 validation_failed, and reads them no more",
    async () => {
      const w = await world("restored-rows-unreadable");
      const row = uuidv7();
      const { type, items } = await steps(
        w.client(),
        "restored-rows-unreadable",
        [[put(row, 1)]],
      );
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(item, "steps", [put(row, 2)]));
      await sent(w.device);

      await w.restore(image);
      const read = `GET /items/${item}/tables/steps/rows`;
      const reads = (): number => w.sent.filter((line) => line === read).length;
      // The table's batches would say that the server lost the write.
      const batches = `GET /items/${item}/tables/steps/batches`;
      w.answerInstead((method, path) =>
        [read, batches].includes(`${method} ${path}`)
          ? {
              status: 400,
              body: {
                error: {
                  code: "validation_failed",
                  message: "the request does not read",
                },
              },
            }
          : undefined,
      );
      const before = reads();
      expect(
        expired(await w.device.catchUp()),
        "an answer about one table's rows ended the catch-up",
      ).toBe("caught up");
      // The witness: the check read the rows the write changed.
      expect(reads()).toBeGreaterThan(before);
      const checked = reads();
      expect(expired(await w.device.catchUp())).toBe("caught up");
      expect(reads(), "the device read again rows it had set aside").toBe(
        checked,
      );
    },
    TIMEOUT,
  );

  it(
    "releases the final outcome of each row this device wrote since the backup, an undo among its writes, on the row the restored server holds",
    async () => {
      const w = await world("restored-rows-final");
      const [a, b, e, f, g] = [
        uuidv7(),
        uuidv7(),
        uuidv7(),
        uuidv7(),
        uuidv7(),
      ];
      const { type, items } = await steps(w.client(), "restored-rows-final", [
        [put(a, 1), put(b, 2), put(e, 3), put(g, 1)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      // Drained one by one, so each undo names a batch of its own write alone.
      const wrote = async (operations: Operation[]): Promise<string> => {
        const queued = value(
          await w.device.writeRows(item, "steps", operations),
        );
        expect(value(await w.device.drain()).answered).toBe(1);
        return queued.id;
      };
      const backedUp = await wrote([
        { op: "patch", id: g, values: { count: 70 } },
      ]);
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.undoRows(
          item,
          "steps",
          await batchOf(w.device, backedUp),
        ),
      );
      expect(value(await w.device.drain()).answered).toBe(1);
      await wrote([
        { op: "patch", id: a, values: { note: "one" } },
        { op: "patch", id: b, values: { note: "gone" } },
      ]);
      await wrote([put(a, 10)]);
      await wrote([
        { op: "patch", id: a, values: { note: "two" } },
        { op: "delete", id: b },
      ]);
      const patched = await wrote([
        { op: "patch", id: e, values: { count: 30 } },
      ]);
      value(
        await w.device.undoRows(
          item,
          "steps",
          await batchOf(w.device, patched),
        ),
      );
      expect(value(await w.device.drain()).answered).toBe(1);
      const made = await wrote([put(f, 6)]);
      value(
        await w.device.undoRows(item, "steps", await batchOf(w.device, made)),
      );
      expect(value(await w.device.drain()).answered).toBe(1);
      value(await w.device.forget());

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());

      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      expect(await copySteps(w.device, item)).toEqual({
        [a]: 10,
        [e]: 3,
        [g]: 1,
      });
      const held = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      expect(value(await w.device.release({ reason: "server_restored" }))).toBe(
        1,
      );
      value(await w.device.drain());
      // The rows the undos put back as the backup held them keep nothing; the same comparison keeps a, b and the undo the backup lacks.
      expect(rowWritesTo(w, item, from)).toEqual([
        byId([
          {
            op: "put",
            id: a,
            values: { count: 10, note: "two" },
            ...named(held[a]),
          },
          { op: "delete", id: b, ...named(held[b]) },
          { op: "put", id: g, values: { count: 1 }, ...named(held[g]) },
        ]),
      ]);
      const now = await serverRows(w.client(), item);
      expect(
        Object.fromEntries(
          Object.entries(now).map(([id, row]) => [id, row.values]),
        ),
      ).toEqual({
        [a]: { count: 10, note: "two" },
        [e]: { count: 3 },
        [g]: { count: 1 },
      });
    },
    TIMEOUT,
  );

  it(
    "keeps a released patch blocked where another writer deleted the row since, then puts the whole row back naming it absent",
    async () => {
      const w = await world("restored-rows-gone");
      const row = uuidv7();
      const { type, items } = await steps(w.client(), "restored-rows-gone", [
        [put(row, 1)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: row, values: { note: "mine" } },
        ]),
      );
      await sent(w.device);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      const held = await serverRows(w.client(), item);
      const removed = await w.client().writeRows(item, "steps", {
        operations: [{ op: "delete", id: row }],
      });
      expect(removed.status, JSON.stringify(removed.error)).toBe(200);

      const from = w.rowWrites.length;
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(rowWritesTo(w, item, from)).toEqual([
        [
          {
            op: "patch",
            id: row,
            values: { note: "mine" },
            ...named(held[row]),
          },
        ],
      ]);
      expect(
        await keptBlocked(w.device),
        "a patch of a row gone since was not kept for the person",
      ).toEqual([["write_rows", item]]);

      const again = w.rowWrites.length;
      expect(
        value(await w.device.release({ reason: "server_restored" })),
        "a row recorded absent was taken as another writer's change",
      ).toBe(1);
      value(await w.device.drain());
      expect(rowWritesTo(w, item, again)).toEqual([
        [
          {
            op: "put",
            id: row,
            values: { count: 1, note: "mine" },
            version: 0,
          },
        ],
      ]);
      expect((await serverRows(w.client(), item))[row]?.values).toEqual({
        count: 1,
        note: "mine",
      });
    },
    TIMEOUT,
  );

  it(
    "keeps a released row write blocked on the row another writer changed since, and sends it again on that row only when released alone",
    async () => {
      const w = await world("restored-rows-changed");
      const row = uuidv7();
      const { type, items } = await steps(w.client(), "restored-rows-changed", [
        [put(row, 1)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(item, "steps", [put(row, 2)]));
      await sent(w.device);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      const [kept] = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      expect(kept, "no row write was kept").toBeDefined();
      const restored = await serverRows(w.client(), item);
      const theirs = await w.client().writeRows(item, "steps", {
        operations: [{ op: "patch", id: row, values: { count: 5 } }],
      });
      expect(theirs.status, JSON.stringify(theirs.error)).toBe(200);
      const changed = await serverRows(w.client(), item);

      const from = w.rowWrites.length;
      expect(value(await w.device.release({ reason: "server_restored" }))).toBe(
        1,
      );
      value(await w.device.drain());
      expect(rowWritesTo(w, item, from)).toEqual([
        [{ ...put(row, 2), ...named(restored[row]) }],
      ]);
      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);

      const between = w.rowWrites.length;
      expect(
        value(await w.device.release({ reason: "server_restored" })),
        "a release of every blocked write took a write over another writer's change",
      ).toBe(0);
      value(await w.device.drain());
      expect(rowWritesTo(w, item, between)).toEqual([]);

      expect(value(await w.device.release({ id: kept?.id ?? "" }))).toBe(1);
      value(await w.device.drain());
      const sends = w.rowWrites.slice(from);
      expect(rowWritesTo(w, item, between)).toEqual([
        [{ ...put(row, 2), ...named(changed[row]) }],
      ]);
      expect(
        sends[1]?.key,
        "a write the server refused under its key went again under it",
      ).not.toBe(sends[0]?.key);
      expect((await serverRows(w.client(), item))[row]?.values).toEqual({
        count: 2,
      });
    },
    TIMEOUT,
  );

  it(
    "keeps the column an earlier write set that the restored server lacks after it answers a later write to the row sent before the restore",
    async () => {
      const w = await world("restored-rows-later-answer");
      const row = uuidv7();
      const { type, items } = await steps(
        w.client(),
        "restored-rows-later-answer",
        [[put(row, 1)]],
      );
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: row, values: { count: 10 } },
        ]),
      );
      await sent(w.device);
      value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: row, values: { note: "x" } },
        ]),
      );
      const rows = `/items/${item}/tables/steps/rows`;
      w.loseAnswers((method, path) => method === "POST" && path === rows);
      value(await w.device.drain());
      w.loseAnswers(() => false);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      // The patch whose answer was lost goes again, and the restored server takes it onto the backup's row.
      await sent(w.device);
      expect((await serverRows(w.client(), item))[row]?.values).toEqual({
        count: 1,
        note: "x",
      });
      value(await w.device.fillTables());

      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      const held = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(rowWritesTo(w, item, from)).toEqual([
        [
          {
            op: "patch",
            id: row,
            values: { count: 10 },
            ...named(held[row]),
          },
        ],
      ]);
      expect((await serverRows(w.client(), item))[row]?.values).toEqual({
        count: 10,
        note: "x",
      });
    },
    TIMEOUT,
  );

  it(
    "puts back a sent row edit the backup lacks before the unsent one queued after it, naming a base only for the first",
    async () => {
      const w = await world("restored-rows-unsent");
      const [row, added] = [uuidv7(), uuidv7()];
      const { type, items } = await steps(w.client(), "restored-rows-unsent", [
        [put(row, 1)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(item, "steps", [put(row, 2)]));
      await sent(w.device);
      value(await w.device.writeRows(item, "steps", [put(added, 7)]));

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      const restored = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(rowWritesTo(w, item, from)).toEqual([
        [{ ...put(row, 2), ...named(restored[row]) }],
        [put(added, 7)],
      ]);
      expect(await serverSteps(w.client(), item)).toEqual({
        [row]: 2,
        [added]: 7,
      });
    },
    TIMEOUT,
  );

  it(
    "sends no later row write past a kept one that waits again because another client changed its row",
    async () => {
      const w = await world("restored-rows-again");
      const row = uuidv7();
      const { type, items } = await steps(w.client(), "restored-rows-again", [
        [put(row, 1)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.image();
      value(await w.device.writeRows(item, "steps", [put(row, 5)]));
      expect((await sent(w.device)).answered).toBe(1);
      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      const later = { op: "patch", id: row, values: { note: "later" } };
      value(await w.device.writeRows(item, "steps", [later]));
      const theirs = await w
        .client()
        .writeRows(item, "steps", { operations: [put(row, 9)] });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const [kept] = await queue(w.device);
      expect(kept?.reason).toBe("server_restored");
      expect((await serverRows(w.client(), item))[row]?.values).toEqual({
        count: 9,
      });
      value(await w.device.release({ id: kept?.id ?? "" }));
      value(await w.device.drain());
      expect((await serverRows(w.client(), item))[row]?.values).toEqual({
        count: 5,
        note: "later",
      });
    },
    TIMEOUT,
  );

  it(
    "puts back a write a second restore lost before a newer one kept from the first that waits again",
    async () => {
      const w = await world("restored-rows-twice");
      const row = uuidv7();
      const { type, items } = await steps(w.client(), "restored-rows-twice", [
        [put(row, 1)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const write = async (operation: Operation): Promise<void> => {
        value(await w.device.writeRows(item, "steps", [operation]));
        expect((await sent(w.device)).answered).toBe(1);
      };
      const compared = async (): Promise<void> => {
        expect(expired(await w.device.catchUp())).toBe("copy_expired");
        value(await w.device.hydrate([type], "library"));
        value(await w.device.fillTables());
      };
      const older = await w.image();
      await write({ op: "put", id: row, values: { note: "first" } });
      const newer = await w.image();
      await write({ op: "patch", id: row, values: { note: "second" } });
      await w.restore(newer);
      await compared();
      await w.restore(older);
      // Refused, because the row is no longer the one it was compared with.
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      await compared();
      expect(await keptBlocked(w.device)).toHaveLength(2);
      for (let round = 0; round < 2; round += 1) {
        for (const kept of await queue(w.device))
          value(await w.device.release({ id: kept.id }));
        value(await w.device.drain());
        value(await w.device.forget());
      }
      expect(await queue(w.device)).toEqual([]);
      expect((await serverRows(w.client(), item))[row]?.values).toEqual({
        note: "second",
      });
    },
    TIMEOUT,
  );

  it(
    "puts back a patch and a delete of rows holding a value withheld from the device's key, naming their version and the values it may read, and keeps blocked a row it cannot put back whole",
    async () => {
      const w = await world("restored-rows-withheld");
      const [patched, removed, partial] = [uuidv7(), uuidv7(), uuidv7()];
      const linked = await note(w.client(), "Named");
      const { type, items } = await steps(
        w.client(),
        "restored-rows-withheld",
        [
          [
            { op: "put", id: patched, values: { count: 1, ref: linked.id } },
            { op: "put", id: removed, values: { count: 2, ref: linked.id } },
          ],
        ],
        { ref: { type: "item" } },
      );
      const item = items[0] ?? "";
      const narrow = w.deviceWith(
        await w.keyFor({ [type]: "write" }),
        "restored-rows-withheld-narrow",
      );
      value(await narrow.hydrate([type], "library"));
      value(await narrow.holdTable(type, "steps"));
      value(await narrow.catchUp());
      const image = await w.original.image();
      const later = await w.client().writeRows(item, "steps", {
        operations: [
          { op: "put", id: partial, values: { count: 3, ref: linked.id } },
        ],
      });
      expect(later.status, JSON.stringify(later.error)).toBe(200);
      value(await narrow.catchUp());
      value(
        await narrow.writeRows(item, "steps", [
          { op: "patch", id: patched, values: { count: 10 } },
          { op: "delete", id: removed },
          { op: "patch", id: partial, values: { count: 30 } },
        ]),
      );
      value(await narrow.drain());
      value(await narrow.forget());

      await w.restore(image);
      expect(expired(await narrow.catchUp())).toBe("copy_expired");
      value(await narrow.hydrate([type], "library"));
      value(await narrow.fillTables());
      expect(await keptBlocked(narrow)).toEqual([
        ["write_rows", item],
        ["write_rows", item],
      ]);
      const held = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      value(await narrow.release({ reason: "server_restored" }));
      value(await narrow.drain());
      expect(rowWritesTo(w, item, from)).toEqual([
        byId([
          {
            op: "patch",
            id: patched,
            values: { count: 10 },
            version: held[patched]?.version,
            expect: { count: 1 },
          },
          {
            op: "delete",
            id: removed,
            version: held[removed]?.version,
            expect: { count: 2 },
          },
        ]),
      ]);
      const now = await serverRows(w.client(), item);
      expect(Object.keys(now)).toEqual([patched]);
      expect(now[patched]?.values).toEqual({ count: 10, ref: linked.id });
      // The row the restored server lacks holds a value the key never read, so it is kept, unsent.
      value(await narrow.forget());
      expect(await keptBlocked(narrow)).toEqual([["write_rows", item]]);
      expect(await copySteps(narrow, item)).toEqual({
        [patched]: 10,
        [partial]: 30,
      });
    },
    TIMEOUT,
  );

  it(
    "sends the other rows of a kept write once a partly readable row in it is found gone, keeping that row blocked in a write of its own",
    async () => {
      const w = await world("restored-rows-partial-gone");
      const [partly, whole] = [uuidv7(), uuidv7()];
      const linked = await note(w.client(), "Named");
      const { type, items } = await steps(
        w.client(),
        "restored-rows-partial-gone",
        [
          [
            { op: "put", id: partly, values: { count: 1, ref: linked.id } },
            put(whole, 2),
          ],
        ],
        { ref: { type: "item" } },
      );
      const item = items[0] ?? "";
      const narrow = w.deviceWith(
        await w.keyFor({ [type]: "write" }),
        "restored-rows-partial-gone-narrow",
      );
      value(await narrow.hydrate([type], "library"));
      value(await narrow.holdTable(type, "steps"));
      value(await narrow.catchUp());
      const image = await w.original.image();
      value(
        await narrow.writeRows(item, "steps", [
          { op: "patch", id: partly, values: { count: 10 } },
          { op: "patch", id: whole, values: { count: 20 } },
        ]),
      );
      value(await narrow.drain());
      value(await narrow.forget());

      await w.restore(image);
      expect(expired(await narrow.catchUp())).toBe("copy_expired");
      value(await narrow.hydrate([type], "library"));
      value(await narrow.fillTables());
      expect(await keptBlocked(narrow)).toEqual([["write_rows", item]]);
      const gone = await w.client().writeRows(item, "steps", {
        operations: [{ op: "delete", id: partly }],
      });
      expect(gone.status, JSON.stringify(gone.error)).toBe(200);

      value(await narrow.release({ reason: "server_restored" }));
      value(await narrow.drain());
      expect(await keptBlocked(narrow)).toEqual([
        ["write_rows", item],
        ["write_rows", item],
      ]);
      const held = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      expect(value(await narrow.release({ reason: "server_restored" }))).toBe(
        2,
      );
      value(await narrow.drain());
      expect(rowWritesTo(w, item, from)).toEqual([
        [
          {
            op: "patch",
            id: whole,
            values: { count: 20 },
            ...named(held[whole]),
          },
        ],
      ]);
      expect(await serverSteps(w.client(), item)).toEqual({ [whole]: 20 });
      value(await narrow.forget());
      expect(await keptBlocked(narrow)).toEqual([["write_rows", item]]);
      expect(await copySteps(narrow, item)).toEqual({
        [partly]: 10,
        [whole]: 20,
      });
    },
    TIMEOUT,
  );
});

describe("a write queued before the device kept fingerprints", () => {
  it(
    "sends a write queued before the upgrade naming the fingerprint the copy holds, and keeps blocked one whose base the copy has moved past until a release decides it from a read",
    async () => {
      const w = await world("unproven-upgrade");
      const [proven, moved] = [
        await note(w.client(), "proven base"),
        await note(w.client(), "moved base"),
      ];
      value(await w.device.hydrate(["core.note"], "library"));
      value(await w.device.catchUp());
      for (const { id, version } of [proven, moved])
        value(
          await w.device.update(id, {
            properties: { title: `mine on ${id}` },
            version,
          }),
        );
      const theirs = await w.client().updateItem(moved.id, {
        properties: { title: "theirs" },
        version: moved.version,
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      value(await w.device.catchUp());
      asStoreBeforeFingerprints(w.device.store);
      // The upgrade owes the copy a fill in place, which keeps the queue as it stands.
      value(await w.device.hydrate(["core.note"], "library"));

      const queued = await queue(w.device);
      const of = (id: string) => queued.find((write) => write.item_id === id);
      expect(
        [of(moved.id)?.verdict, of(moved.id)?.reason],
        "an edit whose base the copy no longer holds was left to go with no fingerprint",
      ).toEqual(["blocked", "server_restored"]);
      // The witness: an edit whose base the copy holds drains, naming its fingerprint.
      expect(of(proven.id)?.verdict).toBeNull();
      const from = w.writes.length;
      value(await w.device.drain());
      const patches = w.writes
        .slice(from)
        .filter((write) => write.line.startsWith("PATCH /items/"));
      expect(patches.map((write) => write.line)).toEqual([
        `PATCH /items/${proven.id}`,
      ]);
      expect(await title(w.client(), proven.id)).toBe(`mine on ${proven.id}`);
      expect(patches[0]?.body.fingerprint).toBeTypeOf("string");
      expect(await title(w.client(), moved.id)).toBe("theirs");

      value(await w.device.release({ id: of(moved.id)?.id ?? "" }));
      value(await w.device.drain());
      expect(
        w.writes
          .slice(from)
          .filter((write) => write.line === `PATCH /items/${moved.id}`),
        "an edit whose base no read proves was laid on another writer's text",
      ).toEqual([]);
      const copy = w.writes
        .slice(from)
        .find((write) => write.line === "POST /items");
      expect(copy?.body.conflicted_copy_of).toBe(moved.id);
      expect(await title(w.client(), moved.id)).toBe("theirs");
      expect(
        await title(w.client(), String(copy?.body.id)),
        "the conflicted copy does not carry the edit",
      ).toBe(`mine on ${moved.id}`);
    },
    TIMEOUT,
  );
});

describe("a server that was not restored", () => {
  it(
    "reads no item again after this device trashed it and another client took it out of the bin",
    async () => {
      const w = await world("not-restored-trash");
      const held = await note(w.client(), "trashed here, restored there");
      value(await w.device.catchUp());
      value(await w.device.deleteItem(held.id));
      await sent(w.device);
      const restored = await w.client().restoreItem(held.id);
      expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
      // The witness: the log of requests holds the device's reads of the item.
      expect(w.sent).toContain(`GET /items/${held.id}`);

      const before = w.sent.length;
      expect(
        expired(await w.device.catchUp()),
        "a trash undone elsewhere was taken as a removal the server lost",
      ).toBe("caught up");
      expect(value(await w.device.get(held.id)).state).toBe("active");
      expect(
        w.sent.slice(before).filter((line) => line.startsWith("GET /items/")),
        "the stream showed the trash, yet the device read the item again",
      ).toEqual([]);
    },
    TIMEOUT,
  );
});

describe("a write answered after the copy took another client's removal of what it names", () => {
  it.each([
    ["reports no restore", "an item", "purge", "fresh"],
    ["reports no restore", "an edge", "deletion", "fresh"],
    ["reports a restore", "an item", "purge", "aged past thirty days"],
  ] as const)(
    "%s for an update to %s whose %s the copy took before the answer, where the removal taken is %s",
    async (_outcome, subject, _removal, age) => {
      const aged = age !== "fresh";
      const w = await world(`removed-before-answer-${subject}-${age}`);
      const from = await note(w.client(), "removed elsewhere");
      const to = await note(w.client(), "linked to");
      const linked = await w.client().createEdge({
        from_id: from.id,
        to_id: to.id,
        edge_type: "references",
        properties: { weight: 1 },
      });
      expect(linked.ok, JSON.stringify(linked.error)).toBe(true);
      const edge = linked.data.edge;
      value(await w.device.catchUp());
      const path =
        subject === "an item" ? `/items/${from.id}` : `/edges/${edge.id}`;
      w.loseAnswers((method, lost) => method !== "GET" && lost === path);
      if (subject === "an item")
        value(
          await w.device.update(from.id, {
            properties: { title: "edited here" },
            version: from.version,
          }),
        );
      else
        value(
          await w.device.updateEdge(edge.id, {
            properties: { weight: 2 },
            version: edge.version,
          }),
        );
      value(await w.device.drain());
      w.loseAnswers(() => false);
      if (subject === "an item") {
        expect((await w.client().deleteItem(from.id)).ok).toBe(true);
        expect((await w.client().purgeItem(from.id)).ok).toBe(true);
      } else expect((await w.client().deleteEdge(edge.id)).ok).toBe(true);
      value(await w.device.catchUp());

      // The witness: a removal the copy took longer ago than the device keeps it leaves the answer unseen, which a restore that lost the write leaves too.
      if (aged)
        process.env.MARFA_TEST_FAULT = `clock-offset=${String(31 * DAY_MS)}`;
      try {
        expect((await sent(w.device)).answered).toBe(1);
        expect(
          expired(await w.device.catchUp()),
          aged
            ? "an answer no event showed was not taken as lost to a restore"
            : "a write answered after the copy took its subject's removal was taken as lost to a restore",
        ).toBe(aged ? "copy_expired" : "caught up");
      } finally {
        delete process.env.MARFA_TEST_FAULT;
      }
    },
    TIMEOUT,
  );
});

describe("an edge update answered after the copy took its own event and another client's later change", () => {
  it.each([
    ["reports no restore", "fresh"],
    ["reports a restore", "aged past thirty days"],
  ] as const)(
    "%s where the copy took the update's own event before the answer and another client moved the edge on, where the event taken is %s",
    async (_outcome, age) => {
      const aged = age !== "fresh";
      const w = await world(
        `own-event-before-answer-${aged ? "aged" : "fresh"}`,
      );
      const from = await note(w.client(), "from");
      const to = await note(w.client(), "to");
      const linked = await w.client().createEdge({
        from_id: from.id,
        to_id: to.id,
        edge_type: "references",
        properties: { weight: 1 },
      });
      expect(linked.ok, JSON.stringify(linked.error)).toBe(true);
      const edge = linked.data.edge;
      value(await w.device.catchUp());
      w.loseAnswers(
        (method, lost) => method !== "GET" && lost === `/edges/${edge.id}`,
      );
      value(
        await w.device.updateEdge(edge.id, {
          properties: { weight: 2 },
          version: edge.version,
        }),
      );
      value(await w.device.drain());
      w.loseAnswers(() => false);
      value(await w.device.catchUp());
      const theirs = await w.client().updateEdge(edge.id, {
        properties: { weight: 3 },
        version: edge.version + 1,
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      value(await w.device.catchUp());

      // The witness: an event the copy took longer ago than the device keeps it leaves the answer unseen, which a restore that lost the write leaves too.
      if (aged)
        process.env.MARFA_TEST_FAULT = `clock-offset=${String(31 * DAY_MS)}`;
      try {
        expect((await sent(w.device)).answered).toBe(1);
        expect(
          expired(await w.device.catchUp()),
          aged
            ? "an answer no event showed was not taken as lost to a restore"
            : "a write whose own event the copy took before the answer was taken as lost to a restore",
        ).toBe(aged ? "copy_expired" : "caught up");
      } finally {
        delete process.env.MARFA_TEST_FAULT;
      }
    },
    TIMEOUT,
  );
});

describe("an edit sent again after a restore, answered as the event the copy took of it before the restore", () => {
  it(
    "reports a second restore that loses the edit sent again, where the copy took the edit's own event before its first answer",
    async () => {
      const w = await world("resent-after-restore");
      const held = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      w.loseAnswers(
        (method, lost) => method !== "GET" && lost === `/items/${held.id}`,
      );
      value(
        await w.device.update(held.id, {
          properties: { title: "after the backup" },
          version: held.version,
        }),
      );
      value(await w.device.drain());
      w.loseAnswers(() => false);
      value(await w.device.catchUp());

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      const second = await w.image();
      // The edit still waits for its first answer, so it is sent again and answered at the version, life and content of the event the copy took on the log the first restore replaced.
      expect((await sent(w.device)).answered).toBe(1);
      expect(await title(w.client(), held.id)).toBe("after the backup");

      // The copy takes no event after the answer, so its cursor stays level with the second restore's log and only the answer shows the loss.
      await w.restore(second);
      expect(await title(w.client(), held.id)).toBe("before the backup");
      expect(
        expired(await w.device.catchUp()),
        "an answer shown by an event taken before the restore hid the write the second restore lost",
      ).toBe("copy_expired");
    },
    TIMEOUT,
  );
});

describe("a server restored behind nothing this device holds", () => {
  it(
    "clears and fills as before where the copy holds nothing the restored server lacks",
    async () => {
      const w = await world("restored-nothing-lost");
      const kept = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      // Made and purged after the copy was taken: the device takes both, so
      // its cursor is past the restored log's head and it holds nothing the
      // restored server lacks.
      const gone = await note(w.client(), "made and purged");
      expect((await w.client().deleteItem(gone.id)).ok).toBe(true);
      expect((await w.client().purgeItem(gone.id)).ok).toBe(true);
      value(await w.device.catchUp());

      await w.restore(image);
      expect(
        expired(await w.device.catchUp()),
        "the restore was not seen, so nothing was compared",
      ).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await queue(w.device)).toEqual([]);
      expect(value(await w.device.list()).map((item) => item.id)).toEqual([
        kept.id,
      ]);
    },
    TIMEOUT,
  );
});

describe("an archive restore and a backup restore", () => {
  it(
    "keeps newer work through an archive restore and a backup restore, expiring nothing",
    async () => {
      const folder = tempFolder("marfa-restored-backups-");
      const w = await world("restored-additive", {
        MARFA_OBJECT_STORE_BUCKET: "",
        MARFA_BACKUP_PATH: folder,
        MARFA_BACKUP_INTERVAL_SECONDS: "0",
      });
      const owner = ownerOf(w.original);
      value(await w.device.catchUp());
      const archive = await w.client().exportArchive();
      expect(archive.ok, JSON.stringify(archive.error)).toBe(true);
      const backup = await owner.runBackup();
      expect(backup.ok, JSON.stringify(backup.error)).toBe(true);

      const first = await made(w.device, "made after the archive");
      value(await w.device.drain());
      value(await w.device.catchUp());
      const restored = await owner.restoreArchive(archive.data);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(expired(await w.device.catchUp())).toBe("caught up");

      const second = await made(w.device, "made after the backup");
      value(await w.device.drain());
      const fromBackup = await owner.restoreBackup(
        backup.data.backup.instance_id,
        backup.data.backup.name,
      );
      expect(fromBackup.status, JSON.stringify(fromBackup.error)).toBe(200);
      expect(expired(await w.device.catchUp())).toBe("caught up");

      expect(
        (await queue(w.device)).filter(
          (write) => write.reason === "server_restored",
        ),
      ).toEqual([]);
      expect(await title(w.client(), first)).toBe("made after the archive");
      expect(await title(w.client(), second)).toBe("made after the backup");
    },
    TIMEOUT,
  );
});

describe("a write a restored server lost, answered longer ago than thirty days", () => {
  // The device's clock moves, not the server's: the restored log then still
  // holds every event after the copy's cursor, as a log kept long enough does.
  async function caughtUpAfter(
    label: string,
    retention: number,
    age: number,
  ): Promise<{ w: World; id: string; ending: string }> {
    const w = await world(label);
    const set = await w
      .operator()
      .patchConfig({ event_log_retention_days: retention });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    value(await w.device.catchUp());
    const image = await w.original.image();
    const id = await made(w.device, "made since the backup");
    expect((await sent(w.device)).answered).toBe(1);

    await w.restore(image);
    process.env.MARFA_TEST_FAULT = `clock-offset=${String(age)}`;
    try {
      return { w, id, ending: expired(await w.device.catchUp()) };
    } finally {
      delete process.env.MARFA_TEST_FAULT;
    }
  }

  it(
    "finds a write a restore lost twenty-nine days after the server answered it",
    async () => {
      const { ending } = await caughtUpAfter(
        "restored-receipt-29-days",
        90,
        29 * DAY_MS,
      );
      expect(ending).toBe("copy_expired");
    },
    TIMEOUT,
  );

  it(
    "finds a write a restore lost forty days after the server answered it, where the server keeps its log ninety days",
    async () => {
      const { w, id, ending } = await caughtUpAfter(
        "restored-receipt-40-days",
        90,
        40 * DAY_MS,
      );
      expect(
        ending,
        "a write answered forty days before was let go while the log could still replay past it",
      ).toBe("copy_expired");
      process.env.MARFA_TEST_FAULT = `clock-offset=${String(40 * DAY_MS)}`;
      try {
        value(await w.device.hydrate(["core.note"], "library"));
        expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);
      } finally {
        delete process.env.MARFA_TEST_FAULT;
      }
    },
    TIMEOUT,
  );

  it(
    "finds a write a restore lost four hundred days after the server answered it, where the server keeps every event",
    async () => {
      const { ending } = await caughtUpAfter(
        "restored-receipt-every-event",
        0,
        400 * DAY_MS,
      );
      expect(ending).toBe("copy_expired");
    },
    TIMEOUT,
  );
});

describe("a write a restored server lost, where the server's log has aged past the copy's cursor", () => {
  // Makes a note after the backup and restores to before it. With `shown`, a
  // stream shows the device the note's event before the restore. The device
  // then sees the restore only once its clock is `age` on.
  async function lostAfter(
    label: string,
    shown: boolean,
    age: number,
    signal: AbortSignal,
  ): Promise<{ w: World; id: string }> {
    const w = await world(label);
    let cursor = value(await w.device.catchUp()).cursor;
    const image = await w.original.image();
    const id = await made(w.device, "made since the backup");
    expect((await sent(w.device)).answered).toBe(1);
    if (shown) cursor = value(await w.device.catchUp()).cursor;

    await w.restore(image);
    await ageLogPast(w, image, cursor, signal);
    process.env.MARFA_TEST_FAULT = `clock-offset=${String(age)}`;
    try {
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(
        filled.in_place,
        "the copy took the log as aged out, not as a server restored to an earlier point",
      ).toBe(true);
    } finally {
      delete process.env.MARFA_TEST_FAULT;
    }
    return { w, id };
  }

  // The restored server's clock moves on and its log loses events, which a
  // second run against the same image could not undo.
  it(
    "keeps a write no event showed, made the day the device last saw the server",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const { w, id } = await lostAfter("restored-unshown-0", false, 0, signal);
      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);
    },
  );

  // As above.
  it(
    "keeps a write no event showed, where the device sees the restore thirty-one days after the server answered it",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const { w, id } = await lostAfter(
        "restored-unshown-31",
        false,
        31 * DAY_MS,
        signal,
      );
      expect(
        await keptBlocked(w.device),
        "an answer no event showed was let go before the device knew the server lost the write",
      ).toEqual([["create_item", id]]);
      expect(value(await w.device.get(id)).properties.title).toBe(
        "made since the backup",
      );
    },
  );

  // As above.
  it(
    "keeps a write an event showed, where the device sees the restore the same day",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const { w, id } = await lostAfter("restored-shown-0", true, 0, signal);
      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);
    },
  );

  // As above.
  it(
    "lets go of a write an event showed, where the device sees the restore thirty-one days after the server answered it",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const { w, id } = await lostAfter(
        "restored-shown-31",
        true,
        31 * DAY_MS,
        signal,
      );
      expect(await keptBlocked(w.device)).toEqual([]);
      const gone = await w.device.get(id);
      expect(gone.ok ? null : gone.refusal.local).toBe("not_held");
    },
  );
});

describe("a key that reads only some types, where other clients write the rest", () => {
  async function narrow(label: string): Promise<{
    w: World;
    device: CliDevice;
  }> {
    const w = await world(label);
    const device = w.deviceWith(
      await w.keyFor({ "core.note": "write" }),
      `${label}-narrow`,
    );
    value(await device.hydrate(["core.note"], "library"));
    return { w, device };
  }

  async function bookmarks(w: World, count: number): Promise<void> {
    for (let n = 0; n < count; n++) {
      const made = await w.client().createItem({
        type: "core.bookmark",
        tier: "library",
        properties: {
          title: `written where the narrow key reads nothing ${String(n)}`,
          url: `https://example.com/narrow-${String(n)}`,
        },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
    }
  }

  // The restored log numbers only bookmarks at and after the copy's cursor, so a stream under the narrow key withholds every event that tells the logs apart.
  async function shownThenRestored(
    label: string,
  ): Promise<{ w: World; device: CliDevice; id: string }> {
    const { w, device } = await narrow(label);
    const image = await w.original.image();
    const id = await made(device, "shown by the stream");
    await sent(device);
    value(await device.catchUp());
    await w.restore(image);
    await bookmarks(w, 3);
    return { w, device, id };
  }

  it(
    "keeps an item the stream showed where the restored server has written past the copy's cursor only in types a narrow key does not read",
    async () => {
      const { w, device, id } = await shownThenRestored("narrow-restored");
      expect(
        expired(await device.catchUp()),
        "a restored log that holds other events at the copy's cursor was read as the same log, because the narrow key's stream withheld them",
      ).toBe("copy_expired");
      value(await device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(device)).toEqual([["create_item", id]]);
      expect(value(await device.get(id)).properties.title).toBe(
        "shown by the stream",
      );

      value(await device.release({ reason: "server_restored" }));
      value(await device.drain());
      expect(await title(w.client(), id)).toBe("shown by the stream");
    },
    TIMEOUT,
  );

  it(
    "keeps an item the stream showed where a held stream opens on a restored server that has written past the copy's cursor only in types a narrow key does not read",
    async () => {
      const { device, id } = await shownThenRestored("narrow-restored-held");
      const followed = await device.follow(3);
      expect(
        followed.ok ? "followed" : followed.refusal.code,
        "a held stream read a restored log as the same log, because the narrow key's stream withheld the events that tell them apart",
      ).toBe("copy_expired");
      value(await device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(device)).toEqual([["create_item", id]]);
    },
    TIMEOUT,
  );

  it(
    "keeps an item the stream showed where the restored server has written past the cursor a narrow key's copy keeps for an upgrade's refill",
    async () => {
      const { device, id } = await shownThenRestored("narrow-restored-upgrade");
      asStoreBeforeRestoredAt(device.store);
      expect(value(await device.status()).hydration).toBe("stale");
      const refill = value(await device.hydrate(["core.note"], "library"));
      expect(
        refill.in_place,
        "the refill the upgrade owes filled over a copy whose last event the restored log holds another event at",
      ).toBe(false);
      expect(await keptBlocked(device)).toEqual([["create_item", id]]);
      expect(value(await device.get(id)).properties.title).toBe(
        "shown by the stream",
      );
    },
    TIMEOUT,
  );

  it(
    "catches up and follows a server that was not restored, where other clients write only types the narrow key does not read",
    async () => {
      const { w, device } = await narrow("narrow-not-restored");
      const id = await made(device, "kept here");
      await sent(device);
      value(await device.catchUp());
      await bookmarks(w, 3);
      expect(
        expired(await device.catchUp()),
        "events the narrow key does not read were taken as a restored log",
      ).toBe("caught up");
      const followed = await device.follow(2);
      expect(followed.ok, JSON.stringify(followed)).toBe(true);
      // The witness: the device's own item, which a restore would hold back, is still sent and held.
      expect(await queue(device)).toEqual([]);
      expect(value(await device.status()).hydration).toBe("complete");
      expect(await title(w.client(), id)).toBe("kept here");
    },
    TIMEOUT,
  );

  // The server's clock moves on and its log loses events, which a second run could not undo.
  it(
    "reports no restore where retention has removed the event at the copy's cursor",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const { w, device } = await narrow("narrow-retained-away");
      const id = await made(device, "kept here");
      await sent(device);
      const cursor = value(await device.catchUp()).cursor;
      await ageLogPast(w, w.original.stateDir, cursor, signal);
      expect(expired(await device.catchUp())).toBe("copy_expired");
      const filled = value(await device.hydrate(["core.note"], "library"));
      expect(
        filled.in_place,
        "a cursor whose event retention removed was taken as a server restored to an earlier point",
      ).toBe(true);
      expect(await queue(device)).toEqual([]);
      expect(value(await device.get(id)).properties.title).toBe("kept here");
    },
  );
});

describe("the read of the head a drain makes before a row write", () => {
  async function holding(label: string): Promise<{ w: World; item: string }> {
    const w = await world(label);
    const { type, items } = await steps(w.client(), label, [
      [put(uuidv7(), 1)],
    ]);
    value(await w.device.hydrate([type], "library"));
    value(await w.device.holdTable(type, "steps"));
    value(await w.device.catchUp());
    return { w, item: items[0] ?? "" };
  }

  it(
    "sends no row write to a restored server that has written past the copy's cursor, and ends the drain copy_expired",
    async () => {
      const { w, item } = await holding("restored-rows-head");
      // The witness: a row write goes out after the drain reads the head.
      value(await w.device.writeRows(item, "steps", [put(uuidv7(), 2)]));
      expect((await sent(w.device)).answered).toBe(1);
      const image = await w.original.image();
      await note(w.client(), "taken by the copy, then lost");
      value(await w.device.catchUp());

      await w.restore(image);
      await note(w.client(), "written after the restore");
      await note(w.client(), "and again");
      value(await w.device.writeRows(item, "steps", [put(uuidv7(), 3)]));
      const from = w.rowWrites.length;
      expect(
        expired(await w.device.drain()),
        "a drain read a restored server's head as one the copy is in step with",
      ).toBe("copy_expired");
      expect(
        w.rowWrites.length,
        "the row write went to the restored server",
      ).toBe(from);
      expect((await queue(w.device)).map((write) => write.kind)).toEqual([
        "write_rows",
      ]);
    },
    TIMEOUT,
  );

  it(
    "sends no row write to a server restored to before the copy's cursor, and ends the drain copy_expired",
    async () => {
      const { w, item } = await holding("restored-rows-behind");
      // The witness: a row write goes out after the drain reads the head.
      value(await w.device.writeRows(item, "steps", [put(uuidv7(), 2)]));
      expect((await sent(w.device)).answered).toBe(1);
      const image = await w.original.image();
      await note(w.client(), "taken by the copy, then lost");
      value(await w.device.catchUp());

      await w.restore(image);
      value(await w.device.writeRows(item, "steps", [put(uuidv7(), 3)]));
      const from = w.rowWrites.length;
      expect(
        expired(await w.device.drain()),
        "a drain read a head behind the copy's cursor as one the copy is in step with",
      ).toBe("copy_expired");
      expect(
        w.rowWrites.length,
        "the row write went to the restored server",
      ).toBe(from);
    },
    TIMEOUT,
  );

  it(
    "sends no row write where something on the way strips the fingerprint header from the stream that reads the head",
    async () => {
      const { w, item } = await holding("unchecked-rows-head");
      value(await w.device.writeRows(item, "steps", [put(uuidv7(), 2)]));
      w.dropHeader("X-Marfa-Cursor-Fingerprint");
      const from = w.rowWrites.length;
      expect(
        expired(await w.device.drain()),
        "a drain sent a row write past a stream the server did not compare",
      ).toBe("stream_incomplete");
      expect(w.rowWrites.length, "the row write was sent").toBe(from);
      expect(value(await w.device.status()).hydration).toBe("complete");

      // The witness: the same write goes once the header reaches the server.
      w.dropHeader(undefined);
      expect((await sent(w.device)).answered).toBe(1);
      expect(w.rowWrites.length).toBe(from + 1);
    },
    TIMEOUT,
  );

  it(
    "ends the catch-up and keeps the copy where something on the way strips the fingerprint header",
    async () => {
      const { w } = await holding("unchecked-catch-up");
      const cursor = value(await w.device.status()).event_cursor;
      await note(w.client(), "held back while the header is stripped");
      w.dropHeader("X-Marfa-Cursor-Fingerprint");
      expect(
        expired(await w.device.catchUp()),
        "a catch-up took a stream the server did not compare",
      ).toBe("stream_incomplete");
      const status = value(await w.device.status());
      expect([status.hydration, status.event_cursor]).toEqual([
        "complete",
        cursor,
      ]);

      w.dropHeader(undefined);
      expect(value(await w.device.catchUp()).cursor).not.toBe(cursor);
    },
    TIMEOUT,
  );
});
