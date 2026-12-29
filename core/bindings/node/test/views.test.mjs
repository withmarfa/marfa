// @ts-check
import assert from "node:assert/strict";
import { DatabaseSync } from "node:sqlite";
import { test } from "node:test";
import { Completeness } from "../index.js";
import { AT, hydrated } from "./copy-fixture.mjs";

test("numeric group order and visibility compare values across SQLite number representations", async (t) => {
  const { core, path } = await hydrated(t, []);
  const db = new DatabaseSync(path);
  const put = db.prepare(`INSERT INTO items
    (id,type,state,tier,version,schema_version,source,occurred_at,created_at,updated_at,properties)
    VALUES (?,?,'active','library',1,1,'test',?,?,?,?)`);
  const settings = {
    title: "Numbers",
    query: { types: ["core.note"], tier: "library" },
    group: { by: "properties.rank", order: [1e19] },
  };
  put.run("view", "system.view", AT, AT, AT, JSON.stringify(settings));
  put.run("a", "core.note", AT, AT, AT, JSON.stringify({ rank: 1 }));
  put.run("b", "core.note", AT, AT, AT, JSON.stringify({ rank: 1e19 }));
  assert.deepEqual(core.viewGroups("view").groups.map((group) => group.key), [1e19, 1]);
  const hidden = { ...settings, group: { by: "properties.rank", hidden: [1e19] } };
  db.prepare("UPDATE items SET properties=? WHERE id='view'").run(JSON.stringify(hidden));
  assert.deepEqual(core.viewGroups("view").groups.map((group) => group.key), [1]);
  db.close();
});

test("offline views preserve settings, sort, groups, search, and refusal reasons", async (t) => {
  const { core, path, server } = await hydrated(t, []);
  const db = new DatabaseSync(path);
  const put = db.prepare(`INSERT INTO items
    (id,type,state,tier,version,schema_version,source,occurred_at,created_at,updated_at,properties)
    VALUES (?,?,'active','library',1,1,'test',?,?,?,?)`);
  const settings = {
    title: "Notes",
    query: { types: ["core.note"], tier: "library" },
    sort: [{ by: "properties.amount", direction: "asc" }],
    group: { by: "tags", order: ["second"] },
  };
  put.run("view", "system.view", AT, AT, AT, JSON.stringify(settings));
  put.run("a", "core.note", AT, AT, AT, JSON.stringify({ title: "Note a", amount: 4 }));
  put.run("b", "core.note", AT, AT, AT, JSON.stringify({ title: "Note b", amount: 2 }));
  db.exec("INSERT INTO tags (item_id, tag, position) VALUES ('a','first',0), ('a','second',1)");
  db.exec("INSERT INTO items_fts(rowid,title) SELECT seq,json_extract(properties,'$.title') FROM items WHERE type='core.note'");
  const before = server.asked();
  assert.deepEqual(core.listViews(), {
    completeness: Completeness.Complete,
    views: [{ id: "view", version: 1, state: "active", settings }],
  });
  assert.deepEqual(core.view("view")?.settings, settings);
  assert.equal(core.view("absent"), null);
  assert.deepEqual(core.listInView("view").items.map((row) => row.id), ["b", "a"]);
  assert.deepEqual(core.listInView("view", 1, 1).items.map((row) => row.id), ["a"]);
  assert.deepEqual(core.viewGroups("view", "Europe/London"), {
    completeness: Completeness.Complete,
    groups: [
      { key: "second", count: 1 },
      { key: "first", count: 1 },
      { key: null, count: 1 },
    ],
  });
  assert.equal(core.searchInView("Note", "view", 5).hits.length, 2);
  assert.equal(core.viewChangesAt("view"), null);
  assert.equal(core.filterChangesAt('created_at lt "2026-01-01"'), null);
  assert.match(core.filterChangesAt("created_at eq today", "Asia/Kathmandu") ?? "", /T18:15:00\.000Z$/);
  assert.throws(() => core.filterChangesAt("tags exists", "Mars/Olympus"), { local: { code: "invalid", details: null } });
  db.prepare("UPDATE items SET properties=? WHERE id='view'").run(JSON.stringify({
    ...settings, query: { ...settings.query, filter: "created_at lt this_year" },
  }));
  assert.match(core.viewChangesAt("view", "Asia/Kathmandu") ?? "", /T18:15:00\.000Z$/);
  assert.equal(core.listInView("view", null, null, "Asia/Kathmandu").items.length, new Date(AT).getUTCFullYear() < new Date().getUTCFullYear() ? 2 : 0);
  db.prepare("UPDATE items SET properties=? WHERE id='view'").run(JSON.stringify({
    ...settings, query: { types: ["core.file"] },
  }));
  for (const read of [
    () => core.listInView("view"),
    () => core.searchInView("Note", "view"),
    () => core.viewGroups("view"),
  ]) {
    assert.throws(read, (error) => {
      assert.equal(/** @type {{code:string}} */ (error).code, "invalid");
      assert.match(/** @type {Error} */ (error).message, /view|slice|type/);
      return true;
    });
  }
  assert.equal(server.asked(), before);
  db.close();
});
