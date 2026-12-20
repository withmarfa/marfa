import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  getClientFromEnv,
  trackItem,
  trackKey,
  trackRegisteredTypes,
} from "../../utils/setup.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { localFetch } from "../../utils/control-request.js";
import { itemsArchive } from "../../utils/archive.js";
import { generateId } from "../../generators/items.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let provisioner: MarfaClient;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "item-addresses",
  ));
  provisioner = getClientFromEnv().client;
  trackRegisteredTypes(ctx, provisioner);
});

const elsewhere: Array<[MarfaClient, string]> = [];

afterAll(async () => {
  for (const [by, id] of elsewhere) {
    await by.deleteItem(id);
    await by.purgeItem(id);
  }
  await cleanup(ctx);
});

let minted = 0;

function fresh(): string {
  return randomUUID().replaceAll("-", "").slice(0, 10);
}

// Each test names pages on a host of its own, so nothing another test or an earlier try saved can match.
function site(): string {
  return `https://site-${fresh()}.example.com`;
}

type Body = Parameters<MarfaClient["findItemsByAddress"]>[0];

async function keyed(
  typePermissions: Record<string, string>,
  by: MarfaClient = client,
): Promise<{ client: MarfaClient; key: string }> {
  minted += 1;
  const res = await by.createKey({
    label: `item-addresses-${String(minted)}`,
    source: `${ctx.source}-${String(minted)}`,
    type_permissions: typePermissions,
    ...(Object.values(typePermissions).includes("write") && {
      permissions: ["items.purge"],
    }),
  } as never);
  expect(res.ok, JSON.stringify(res.error)).toBe(true);
  trackKey(ctx, res.data.id);
  return {
    client: new MarfaClient({ baseUrl: apiUrl, apiKey: res.data.key }),
    key: res.data.key,
  };
}

async function save(
  type: string,
  properties: Record<string, unknown>,
  by: MarfaClient = client,
): Promise<string> {
  const made = await by.createItem({ type, properties });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  if (by === client) trackItem(ctx, made.data.item.id);
  else elsewhere.push([by, made.data.item.id]);
  return made.data.item.id;
}

function bookmark(properties: Record<string, unknown>): Promise<string> {
  return save("core.bookmark", properties);
}

async function answer(body: Body, as: MarfaClient = client) {
  const res = await as.findItemsByAddress(body);
  expect(res.status, JSON.stringify(res.error)).toBe(200);
  return res.data.data;
}

async function idsFor(
  address: string,
  extra: Omit<Body, "addresses"> = {},
  as: MarfaClient = client,
): Promise<string[]> {
  const [entry] = await answer({ addresses: [address], ...extra }, as);
  return (entry?.items ?? []).map((item) => item.id).sort();
}

async function sameAs(stored: string, asked: string[]): Promise<void> {
  const id = await bookmark({ url: stored });
  for (const address of asked) {
    expect(await idsFor(address), address).toEqual([id]);
  }
}

async function apart(pairs: Array<[string, string]>): Promise<void> {
  for (const [one, other] of pairs) {
    const id = await bookmark({ url: one });
    expect(await idsFor(one), `${one} finds itself`).toEqual([id]);
    expect(await idsFor(other), `${other} is another page`).toEqual([]);
  }
}

async function registered(
  id: string,
  fields: Record<string, unknown>,
  parent?: string,
): Promise<void> {
  const res = await provisioner.registerType({
    id,
    fields,
    ...(parent !== undefined && { parent }),
  } as never);
  expect(res.ok, JSON.stringify(res.error)).toBe(true);
}

describe("POST /items/addresses", () => {
  it("answers each address in the order named with its normalized form and the items that hold it", async () => {
    const base = site();
    const one = await bookmark({ url: `${base}/one`, title: "One" });
    const two = await bookmark({ url: `${base}/two`, title: "Two" });
    const asked = [`${base}/two`, `${base}/one/`, `${base}/none`];
    const res = await client.findItemsByAddress({ addresses: asked });
    expect(res.status, JSON.stringify(res.error)).toBe(200);
    await expectMatchesSchema("POST", "/items/addresses", 200, res.data);
    expect(res.data.data.map((entry) => entry.address)).toEqual(asked);
    expect(res.data.data.map((entry) => entry.normalized)).toEqual([
      `${base}/two`,
      `${base}/one`,
      `${base}/none`,
    ]);
    expect(res.data.data.map((entry) => entry.items.map((i) => i.id))).toEqual([
      [two],
      [one],
      [],
    ]);
    expect(res.data.data[0]?.items[0]).toEqual({
      id: two,
      type: "core.bookmark",
      title: "Two",
      state: "active",
      fields: ["url"],
    });
    expect(res.data.data.every((entry) => entry.more === false)).toBe(true);
  });

  it("takes www, a trailing slash, tracking tags and an in-page anchor as the same page", async () => {
    const host = `site-${fresh()}.example.com`;
    await sameAs(`https://${host}/guide`, [
      `https://www.${host}/guide/`,
      `https://${host}/guide?utm_source=news&utm_medium=email`,
      `https://${host}/guide?fbclid=a&gclid=b&msclkid=c`,
      `https://${host}/guide#setup`,
      `https://${host}/guide#History`,
      `https://${host}/guide#L10`,
      `https://${host}/guide#:~:text=quoted`,
      `https://${host}/guide#History:~:text=quoted`,
      `https://www.${host}/guide/?utm_campaign=x#top`,
    ]);
  });

  it("drops a site's own share parameters there and keeps them on any other site", async () => {
    const video = fresh();
    await sameAs(`https://www.youtube.com/watch?v=${video}`, [
      `https://youtube.com/watch?v=${video}&si=a&feature=share&pp=b`,
    ]);
    await sameAs(`https://youtu.be/${video}?t=4`, [
      `https://youtu.be/${video}?si=a&t=4`,
    ]);
    await sameAs(`https://music.youtube.com/watch?v=${video}`, [
      `https://music.youtube.com/watch?feature=share&v=${video}`,
    ]);
    await sameAs(`https://open.spotify.com/track/${video}`, [
      `https://open.spotify.com/track/${video}?si=a`,
    ]);
    await sameAs(`https://medium.com/p/${video}`, [
      `https://medium.com/p/${video}?source=rss`,
    ]);
    await sameAs(`https://blog.medium.com/p/${video}`, [
      `https://blog.medium.com/p/${video}?source=rss`,
    ]);
    const base = site();
    await apart([
      [`${base}/post?si=a`, `${base}/post`],
      [`${base}/post?source=rss`, `${base}/post`],
      [`${base}/post?feature=share`, `${base}/post`],
      [
        `https://open.spotify.com/track/${video}0?source=a`,
        `https://open.spotify.com/track/${video}0`,
      ],
    ]);
  });

  it("takes http and https, a default port, a trailing dot, host case and a Unicode host as the same page", async () => {
    const label = `s${fresh()}`;
    await sameAs(`https://${label}.example.com/a`, [
      `http://${label}.example.com/a`,
      `https://${label}.example.com:443/a`,
      `http://${label}.example.com:80/a`,
      `https://${label}.example.com./a`,
      `HTTPS://${label.toUpperCase()}.EXAMPLE.COM/a`,
      `https://user:secret@${label}.example.com/a`,
    ]);
    const unicode = `https://bücher-${label}.example/a`;
    const punycode = new URL(unicode).href;
    expect(punycode).toMatch(/^https:\/\/xn--/);
    await sameAs(unicode, [punycode, `https://BÜCHER-${label}.example/a`]);
  });

  it("takes untidy input as the address it names", async () => {
    const base = site();
    await sameAs(`${base}/page`, [
      `  ${base}/page  `,
      `\t${base}/page\n`,
      `${base.slice(0, 12)}\t${base.slice(12)}/pa\r\nge`,
    ]);
  });

  it("keeps an app's route, another query, a ref parameter and the path's case apart", async () => {
    const base = site();
    await apart([
      [`${base}/app#/inbox`, `${base}/app`],
      [`${base}/app#!/sent`, `${base}/app#!/drafts`],
      [`${base}/mail/u/0/#inbox/FMfcgzA`, `${base}/mail/u/0/#inbox/FMfcgzB`],
      [`${base}/mail/u/0/#inbox/FMfcgzC`, `${base}/mail/u/0`],
      [`${base}/keep/#NOTE/1a2b`, `${base}/keep`],
      [`${base}/d/1/edit#gid=0`, `${base}/d/1/edit#gid=1`],
      [`${base}/d/1/edit#heading=h.x1`, `${base}/d/1/edit`],
      [`${base}/app#a&b`, `${base}/app`],
      [`${base}/app#a?b`, `${base}/app`],
      [`${base}/list?page=2`, `${base}/list?page=3`],
      [`${base}/watch?v=abc`, `${base}/watch`],
      [`${base}/post?ref=home`, `${base}/post`],
      [`${base}/Case`, `${base}/case`],
      [`${base}:8443/port`, `${base}/port`],
    ]);
  });

  it("takes query order as the same page and drops an empty query", async () => {
    const base = site();
    await sameAs(`${base}/q?a=1&b=2`, [
      `${base}/q?b=2&a=1`,
      `${base}/q?b=2&utm_source=x&a=1`,
    ]);
    await sameAs(`${base}/empty`, [`${base}/empty?`]);
  });

  it("keeps query values apart by their bytes, even where they are not UTF-8", async () => {
    const base = site();
    await sameAs(`${base}/p?q=%E9`, [`${base}/p?q=%e9`]);
    await apart([
      [`${base}/q?q=%E9`, `${base}/q?q=%E8`],
      [`${base}/r?q=%E9`, `${base}/r?q=%FF`],
      [`${base}/s?%E9=1`, `${base}/s?%E8=1`],
    ]);
    // What a browser's URLSearchParams.sort() then toString() writes for the same query.
    await sameAs(`${base}/t?a=1&a=0&b=%C3%A9&c=x+y+z&%C3%A9=2`, [
      `${base}/t?b=%C3%A9&a=1&%C3%A9=2&a=0&c=x+y%20z`,
    ]);
  });

  it("compares percent escapes whatever their hex case", async () => {
    const base = site();
    await sameAs(`${base}/caf%C3%A9/%7Euser`, [
      `${base}/caf%c3%a9/%7euser`,
      `${base}/café/~user`,
    ]);
    const mailbox = `a~b-${fresh()}@example.com`;
    await sameAs(`mailto:${mailbox}`, [
      `mailto:${mailbox.replace("~", "%7e")}`,
    ]);
  });

  it("compares another scheme by its parsed form", async () => {
    const host = `site-${fresh()}.example.com`;
    const id = await bookmark({ url: `ftp://${host}/file#part` });
    expect(await idsFor(`FTP://${host.toUpperCase()}/file#part`)).toEqual([id]);
    expect(await idsFor(`ftp://${host}/file`)).toEqual([]);
    expect(await idsFor(`https://${host}/file#part`)).toEqual([]);
  });

  it("finds a very long address", async () => {
    const base = site();
    const path = "p".repeat(20_000);
    const id = await bookmark({ url: `${base}/${path}` });
    expect(await idsFor(`${base}/${path}/?utm_source=x`)).toEqual([id]);
  });
});

describe("what an address matches", () => {
  it("names the fields that hold the address, url for the page and another field for a mention", async () => {
    const base = site();
    const saved = await bookmark({
      url: `${base}/page`,
      source_url: `${base}/page?utm_source=x`,
    });
    const mentions = await bookmark({
      url: `${base}/other`,
      source_url: `${base}/page`,
    });
    const [entry] = await answer({ addresses: [`${base}/page`] });
    const fields = Object.fromEntries(
      (entry?.items ?? []).map((item) => [item.id, item.fields]),
    );
    expect(fields).toEqual({
      [saved]: ["source_url", "url"],
      [mentions]: ["source_url"],
    });
  });

  it("narrows to the fields named, so mentions take no place", async () => {
    const base = site();
    for (let at = 0; at < 21; at += 1) {
      await bookmark({
        url: `${base}/x${String(at)}`,
        source_url: `${base}/popular`,
      });
    }
    const saved = await bookmark({ url: `${base}/popular` });
    const [every] = await answer({ addresses: [`${base}/popular`] });
    expect(every?.items).toHaveLength(20);
    expect(every?.more).toBe(true);
    const [narrowed] = await answer({
      addresses: [`${base}/popular`],
      fields: ["url"],
    });
    expect(narrowed?.items.map((item) => item.id)).toEqual([saved]);
    expect(narrowed?.more).toBe(false);
  });

  it("narrows to the types named and their subtypes", async () => {
    const base = site();
    const parent = `user.page${fresh()}`;
    const child = `${parent}.saved`;
    await registered(parent, { url: { type: "url" } });
    await registered(child, {}, parent);
    const task = await save("core.task", {
      title: "Read",
      url: `${base}/shared`,
    });
    const saved = await bookmark({ url: `${base}/shared` });
    const own = await save(child, { url: `${base}/shared` });
    expect(await idsFor(`${base}/shared`)).toEqual([task, saved, own].sort());
    expect(await idsFor(`${base}/shared`, { type: ["core.task"] })).toEqual([
      task,
    ]);
    expect(await idsFor(`${base}/shared`, { type: [parent] })).toEqual([own]);
    expect(
      await idsFor(`${base}/shared`, { type: ["core.task", `${parent}.*`] }),
    ).toEqual([task, own].sort());
  });

  it("finds an item in the bin only when state names trashed, and answers its state", async () => {
    const base = site();
    const id = await bookmark({ url: `${base}/binned` });
    const archived = await bookmark({ url: `${base}/binned`, title: "kept" });
    const moved = await client.transitionItem(archived, "archived");
    expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
    expect(await idsFor(`${base}/binned`)).toEqual([id, archived].sort());
    expect((await client.deleteItem(id)).status).toBe(200);
    expect(await idsFor(`${base}/binned`)).toEqual([archived]);
    const [trashed] = await answer({
      addresses: [`${base}/binned`],
      state: ["trashed"],
    });
    expect(trashed?.items).toEqual([
      expect.objectContaining({ id, state: "trashed" }),
    ]);
    expect(
      await idsFor(`${base}/binned`, {
        state: ["active", "archived", "trashed"],
      }),
    ).toEqual([id, archived].sort());
  });

  it("finds the owner's own type by a url field and by a list of urls, and not by an undeclared property", async () => {
    const base = site();
    const type = `user.links${fresh()}`;
    await registered(type, {
      home: { type: "url" },
      mirrors: { type: "array", items_type: "url" },
      sources: {
        type: "array",
        items_type: "object",
        items_fields: { href: { type: "url" } },
      },
    });
    const byField = await save(type, { home: `${base}/a` });
    const byList = await save(type, { mirrors: [`${base}/b`, `${base}/a/`] });
    const undeclared = await save(type, {
      elsewhere: `${base}/a`,
      sources: [{ href: `${base}/a` }],
    });
    expect(undeclared).toEqual(expect.any(String));
    const [entry] = await answer({ addresses: [`${base}/a`] });
    expect(
      Object.fromEntries(
        (entry?.items ?? []).map((item) => [item.id, item.fields]),
      ),
    ).toEqual({ [byField]: ["home"], [byList]: ["mirrors"] });
  });

  it("matches nothing for a stored value that is not a URL, keeps it as stored, and finds it once a type change makes it one", async () => {
    const base = site();
    const type = `user.loose${fresh()}`;
    await registered(type, { link: { type: "string" } });
    const unparsed = await save(type, { link: "not a web address" });
    const plain = await save(type, { link: `${base}/later` });
    expect(await idsFor(`${base}/later`), "a string field is not read").toEqual(
      [],
    );
    const replaced = await provisioner.replaceType(type, {
      id: type,
      fields: { link: { type: "url" } },
    });
    expect(replaced.ok, JSON.stringify(replaced.error)).toBe(true);
    expect(await idsFor(`${base}/later`)).toEqual([plain]);
    const kept = await client.getItem(unparsed);
    expect(kept.data.item.properties.link).toBe("not a web address");
    const stopped = await provisioner.replaceType(type, {
      id: type,
      fields: { link: { type: "string" } },
    });
    expect(stopped.ok, JSON.stringify(stopped.error)).toBe(true);
    expect(await idsFor(`${base}/later`)).toEqual([]);
  });

  it("keeps a stored address exactly as it was saved", async () => {
    const base = site();
    const stored = `${base.replace("https://", "HTTP://WWW.")}/Saved/?utm_source=x#Top`;
    const id = await bookmark({ url: stored });
    expect(await idsFor(`${base}/Saved`)).toEqual([id]);
    const read = await client.getItem(id);
    expect(read.data.item.properties.url).toBe(stored);
  });
});

describe("what a key may find by address", () => {
  it("leaves out an item whose type the key may not read, and refuses a key that reads no type", async () => {
    const base = site();
    const saved = await bookmark({ url: `${base}/scoped` });
    const notes = await keyed({ "core.note": "read" });
    expect(await idsFor(`${base}/scoped`), "the witness finds it").toEqual([
      saved,
    ]);
    expect(await idsFor(`${base}/scoped`, {}, notes.client)).toEqual([]);
    const none = await keyed({});
    const refused = await none.client.findItemsByAddress({
      addresses: [`${base}/scoped`],
    });
    expect(refused.status).toBe(403);
    expect((refused.error as { error?: { code?: string } }).error?.code).toBe(
      "type_not_permitted",
    );
  });

  it("answers an address no item the key may list holds the same, whatever else holds it", async () => {
    const base = site();
    const reader = await keyed({ "core.task": "read" });
    const nothing = async (address: string) =>
      JSON.stringify(
        (await answer({ addresses: [address] }, reader.client))[0],
      ).replaceAll(address, "ADDRESS");
    const empty = await nothing(`${base}/never`);
    await bookmark({ url: `${base}/unreadable` });
    expect(await nothing(`${base}/unreadable`)).toBe(empty);
    const binned = await save("core.task", {
      title: "binned",
      url: `${base}/binned`,
    });
    expect((await client.deleteItem(binned)).status).toBe(200);
    expect(await nothing(`${base}/binned`)).toBe(empty);
  });

  it("leaves out a hidden item unless include names hidden", async () => {
    const base = site();
    const vendor = `addr${fresh()}`;
    const hidden = `app.${vendor}.held`;
    await registered(hidden, { url: { type: "url" } });
    const app = await keyed(
      { [`app.${vendor}.*`]: "write", "core.bookmark": "write" },
      provisioner,
    );
    const held = await save(hidden, { url: `${base}/hidden` }, app.client);
    const shown = await save(
      "core.bookmark",
      { url: `${base}/hidden` },
      app.client,
    );
    expect(await idsFor(`${base}/hidden`, {}, app.client)).toEqual([shown]);
    expect(
      await idsFor(`${base}/hidden`, { include: ["hidden"] }, app.client),
    ).toEqual([held, shown].sort());
  });

  it("lists at most 20 items for an address by id, and counts only the items the key may list", async () => {
    const base = site();
    const reader = await keyed({ "core.task": "write" });
    for (let at = 0; at < 3; at += 1) {
      await bookmark({ url: `${base}/many` });
    }
    const listed: string[] = [];
    for (let at = 0; at < 20; at += 1) {
      listed.push(
        await save(
          "core.task",
          { title: `t${String(at)}`, url: `${base}/many` },
          reader.client,
        ),
      );
    }
    const [twenty] = await answer(
      { addresses: [`${base}/many`] },
      reader.client,
    );
    expect(twenty?.items.map((item) => item.id)).toEqual(listed.sort());
    expect(twenty?.more, "unreadable items set no more").toBe(false);
    await save(
      "core.task",
      { title: "one more", url: `${base}/many` },
      reader.client,
    );
    const [more] = await answer({ addresses: [`${base}/many`] }, reader.client);
    expect(more?.items).toHaveLength(20);
    expect(more?.more).toBe(true);
  });
});

describe("what POST /items/addresses refuses", () => {
  let reader: string | undefined;
  async function refused(body: unknown, key?: string) {
    reader ??= (await keyed({ "core.bookmark": "read" })).key;
    const res = await fetch(`${apiUrl}/items/addresses`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${key ?? reader}`,
        "content-type": "application/json",
      },
      body: JSON.stringify(body),
    });
    return {
      status: res.status,
      body: (await res.json()) as {
        error: { code: string; message: string; details?: { field?: string } };
      },
    };
  }

  it("refuses an address that is not an absolute URL, naming its position", async () => {
    const answer = await refused({
      addresses: ["https://example.com/", "example.com/page", "/relative"],
    });
    expect(answer.status).toBe(400);
    expect(answer.body.error.code).toBe("validation_error");
    expect(answer.body.error.message).toMatch(
      /^addresses\[1\] is not an absolute URL\./,
    );
    expect(answer.body.error.details?.field).toBe("addresses[1]");
  });

  it("refuses a type as GET /items refuses it, whether mistyped or one the key may not read", async () => {
    reader ??= (await keyed({ "core.bookmark": "read" })).key;
    const everyType = (await keyed({ "*": "read" })).key;
    const codes: string[] = [];
    for (const [key, type] of [
      [reader, "core.bookmrk"],
      [reader, "core.task"],
      [everyType, "core.bookmrk"],
      [everyType, "system.connection"],
    ] as const) {
      const listed = await fetch(`${apiUrl}/items?type=${type}`, {
        headers: { authorization: `Bearer ${key}` },
      });
      const listedBody = (await listed.json()) as { error: { code: string } };
      expect(listed.status, type).toBeGreaterThanOrEqual(400);
      const answer = await refused(
        { addresses: ["https://example.com/"], type: [type] },
        key,
      );
      expect([answer.status, answer.body.error.code], type).toEqual([
        listed.status,
        listedBody.error.code,
      ]);
      codes.push(answer.body.error.code);
    }
    expect(codes).toEqual([
      "type_not_permitted",
      "type_not_permitted",
      "unknown_type",
      "forbidden",
    ]);
    const allowed = await refused({
      addresses: ["https://example.com/"],
      type: ["core.bookmark"],
    });
    expect(allowed.status).toBe(200);
  });

  it("refuses no addresses, more than 100, and a state, field list, include or key it does not take", async () => {
    for (const body of [
      {},
      { addresses: [] },
      { addresses: Array.from({ length: 101 }, () => "https://example.com/") },
      { addresses: "https://example.com/" },
      { addresses: ["https://example.com/"], state: ["gone"] },
      { addresses: ["https://example.com/"], state: [] },
      { addresses: ["https://example.com/"], fields: [] },
      { addresses: ["https://example.com/"], include: ["edges"] },
      { addresses: ["https://example.com/"], type: [] },
      { addresses: ["https://example.com/"], sort: "id" },
    ]) {
      const answer = await refused(body);
      expect(answer.status, JSON.stringify(body)).toBe(400);
    }
    const hundred = await client.findItemsByAddress({
      addresses: Array.from({ length: 100 }, () => "https://example.com/"),
    });
    expect(hundred.status).toBe(200);
  });
});

describe("addresses after every write", () => {
  it("answers by each committed write: an update, a bulk write, a retype, a trash, a restore and a purge", async () => {
    const base = site();
    const id = await bookmark({ url: `${base}/before` });
    const updated = await client.updateItem(id, {
      version: 1,
      properties: { url: `${base}/after` },
    } as never);
    expect(updated.ok, JSON.stringify(updated.error)).toBe(true);
    expect(await idsFor(`${base}/before`)).toEqual([]);
    expect(await idsFor(`${base}/after`)).toEqual([id]);

    const bulk = await client.bulkItems([
      {
        type: "core.bookmark",
        source: ctx.source,
        properties: { url: `${base}/bulk` },
      },
    ]);
    expect(bulk.ok, JSON.stringify(bulk.error)).toBe(true);
    const bulkId = bulk.data.results[0]?.id as string;
    trackItem(ctx, bulkId);
    expect(await idsFor(`${base}/bulk`)).toEqual([bulkId]);

    const retyped = await client.updateItem(id, {
      version: 2,
      type: "core.task",
      retype: true,
      properties: { title: "Now a task" },
    } as never);
    expect(retyped.ok, JSON.stringify(retyped.error)).toBe(true);
    expect(await idsFor(`${base}/after`)).toEqual([id]);
    expect(await idsFor(`${base}/after`, { type: ["core.bookmark"] })).toEqual(
      [],
    );

    const every = { state: ["active", "archived", "trashed"] };
    expect((await client.deleteItem(id)).status).toBe(200);
    expect(await idsFor(`${base}/after`)).toEqual([]);
    expect(await idsFor(`${base}/after`, every)).toEqual([id]);
    expect((await client.restoreItem(id)).status).toBe(200);
    expect(await idsFor(`${base}/after`)).toEqual([id]);
    expect((await client.deleteItem(id)).status).toBe(200);
    expect((await client.purgeItem(id)).status).toBe(200);
    expect(await idsFor(`${base}/after`, every)).toEqual([]);
  });

  it("answers the last of many concurrent writes to one item", async () => {
    const base = site();
    const id = await bookmark({ url: `${base}/v0` });
    await Promise.all(
      Array.from({ length: 50 }, async (_, at) => {
        for (;;) {
          const held = await client.getItem(id);
          const written = await client.updateItem(id, {
            version: held.data.item.version,
            properties: { url: `${base}/v${String(at + 1)}` },
          } as never);
          // A write that read the item before another landed is refused with 409 and reads again.
          if (written.status !== 409) {
            expect(written.status, JSON.stringify(written.error)).toBe(200);
            return;
          }
        }
      }),
    );
    const last = (await client.getItem(id)).data.item.properties.url as string;
    const asked = Array.from(
      { length: 51 },
      (_, at) => `${base}/v${String(at)}`,
    );
    const found = await answer({ addresses: asked });
    expect(
      found
        .filter((entry) => entry.items.length > 0)
        .map((entry) => entry.address),
    ).toEqual([last]);
  });
});

// A restore holds every write on its server, so it runs on a server of its own.
describe("addresses after an archive restore", () => {
  let server: FreshServer;
  beforeAll(async () => {
    server = await bootFreshServer("item-addresses-restore");
  }, 2 * FRESH_SERVER_TIMEOUT_MS);
  afterAll(async () => {
    await server?.stop();
  }, 2 * FRESH_SERVER_TIMEOUT_MS);

  it("finds the items an archive restore wrote by the addresses they hold", async () => {
    const restored = generateId();
    const binned = generateId();
    const answer = await localFetch(
      server.controlSocket,
      `${server.apiUrl}/restore`,
      {
        method: "POST",
        headers: { "content-type": "application/x-tar" },
        body: new Uint8Array(
          itemsArchive([
            {
              id: restored,
              type: "core.bookmark",
              source: "item-addresses-archive",
              state: "active",
              properties: { url: "https://www.example.com/restored/" },
            },
            {
              id: binned,
              type: "core.bookmark",
              source: "item-addresses-archive",
              state: "trashed",
              properties: { url: "https://example.com/restored" },
            },
          ]),
        ),
      },
    );
    expect(answer.status).toBe(200);
    const reader = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.workingKey,
    });
    const found = await reader.findItemsByAddress({
      addresses: ["https://example.com/restored"],
      state: ["active", "trashed"],
    });
    expect(found.status, JSON.stringify(found.error)).toBe(200);
    expect(
      found.data.data[0]?.items.map((item) => [item.id, item.state]).sort(),
    ).toEqual(
      [
        [restored, "active"],
        [binned, "trashed"],
      ].sort(),
    );
  });
});
