import { afterAll, afterEach, beforeAll, expect, it, vi } from "vitest";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliFolder } from "../../device/cli-adapter.js";
import { BUILT_FOR } from "../../device/scripted-server.js";
import { pastSilentTurns } from "../../utils/core-waits.js";
import {
  cleanup,
  createTestContext,
  trackFolder,
  trackItem,
  trackKey,
} from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { requireBinary } from "./harness.js";
import { value } from "./server-restored.shared.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
const closers: (() => void)[] = [];

beforeAll(async () => {
  ({ client, ctx, apiUrl, apiKey } = await createTestContext(
    "device",
    "folders-read-refused",
  ));
});
afterEach(() => {
  for (const close of closers.splice(0).reverse()) close();
});
afterAll(async () => {
  if (ctx) await cleanup(ctx);
});

type Order = "before" | "after";

function gate() {
  let open = (): void => undefined;
  const opened = new Promise<void>((resolve) => {
    open = resolve;
  });
  const it = {
    opened,
    reached: false,
    open() {
      it.reached = true;
      open();
    },
  };
  return it;
}

interface Asked {
  method: string;
  path: string;
}

interface Hooks {
  /** An answer in place of the server's. */
  instead?(asked: Asked): Promise<Answered | undefined>;
  /** Runs before the server's answer is passed on, or a part of its stream of changes. */
  passing(asked: Asked, status: number, part?: Buffer): Promise<void>;
  /** Runs once an answer has been passed on whole. */
  passed?(asked: Asked): void;
}

interface Answered {
  status: number;
  code: string;
}

async function between(hooks: Hooks): Promise<string> {
  const proxy = createServer((request, response) => {
    void (async () => {
      const chunks: Buffer[] = [];
      for await (const chunk of request) chunks.push(Buffer.from(chunk));
      const url = request.url ?? "/";
      const asked = {
        method: request.method ?? "GET",
        path: url.split("?")[0] ?? "/",
      };
      const instead = await hooks.instead?.(asked);
      if (instead !== undefined) {
        response.writeHead(instead.status, {
          "content-type": "application/json",
          "x-marfa-contract": BUILT_FOR,
        });
        response.end(
          JSON.stringify({
            error: { code: instead.code, message: "Not here" },
          }),
        );
        hooks.passed?.(asked);
        return;
      }
      const headers = new Headers();
      for (const [name, held] of Object.entries(request.headers))
        if (
          held !== undefined &&
          !["host", "connection", "content-length"].includes(name)
        )
          headers.set(name, Array.isArray(held) ? held.join(", ") : held);
      const upstream = await fetch(`${apiUrl}${url}`, {
        method: request.method,
        headers,
        ...(chunks.length === 0 ? {} : { body: Buffer.concat(chunks) }),
        redirect: "manual",
      });
      const returned = Object.fromEntries(upstream.headers);
      for (const name of [
        "content-length",
        "content-encoding",
        "transfer-encoding",
      ])
        delete returned[name];
      await hooks.passing(asked, upstream.status);
      response.writeHead(upstream.status, returned);
      for await (const chunk of upstream.body ?? []) {
        const part = Buffer.from(chunk);
        if (asked.path === "/events")
          await hooks.passing(asked, upstream.status, part);
        response.write(part);
      }
      if (asked.path === "/events") await hooks.passing(asked, upstream.status);
      response.end();
      hooks.passed?.(asked);
    })().catch(() => response.destroy());
  });
  await new Promise<void>((resolve) =>
    proxy.listen(0, "127.0.0.1", () => resolve()),
  );
  closers.push(() => {
    proxy.close();
    proxy.closeAllConnections();
  });
  return `http://127.0.0.1:${(proxy.address() as AddressInfo).port}`;
}

/** Refuses to read one item as no server of ours does: its contract named, and no proof of the reach. The refusal is given before the stream of changes shows the item, or after it. */
async function refusingReads(order: Order) {
  let item: string | undefined;
  const [shown, refused] = [gate(), gate()];
  const asked = { refused: 0 };
  const reads = ({ method, path }: Asked) =>
    item !== undefined && method === "GET" && path === `/items/${item}`;
  const url = await between({
    async instead(request) {
      if (!reads(request)) return undefined;
      if (order === "after") await shown.opened;
      asked.refused += 1;
      return { status: 403, code: "forbidden" };
    },
    async passing(_, __, part) {
      if (item === undefined || !part?.includes(item)) return;
      if (order === "before") await refused.opened;
      shown.open();
    },
    passed(request) {
      if (reads(request)) refused.open();
    },
  });
  return {
    url,
    asked,
    refuse(id: string) {
      item = id;
    },
    answer() {
      item = undefined;
    },
  };
}

/** A note in step in a directory that a watch holds, and the way to it. */
async function watched(label: string, url: string, key: string) {
  const tag = `read-refused-${label}-${ctx.runId}`;
  const made = await client.createFolder({
    title: tag,
    query: { types: ["core.note"], filter: `tags contains "${tag}"` },
    defaults: { type: "core.note", tags: [tag] },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const folder = made.data.item.id;
  trackFolder(ctx, folder);
  const placements = async () => {
    const listed = await client.listItemBackrefs(folder, {
      edge_type: "in-folder",
      limit: 200,
    });
    expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
    for (const edge of listed.data.data) trackItem(ctx, edge.from_id);
    return listed.data.data;
  };
  const base = tempFolder("marfa-read-refused-");
  closers.push(() => rmSync(base, { recursive: true, force: true }));
  const at = new CliFolder(join(base, "folder"), {
    binary: requireBinary(),
    url,
    key,
    registry: join(base, "folders.json"),
  });
  mkdirSync(at.dir);
  const save = (name: string, text: string) =>
    writeFileSync(join(at.dir, name), text);
  save("One.md", "One.\n");
  value(await at.add(folder));
  value(await at.push());
  const [one] = await placements();
  const watching = at.watchText();
  await vi.waitFor(() => expect(watching.stderr).toContain("watching"), wait);
  return {
    at,
    id: one!.from_id,
    placements,
    save,
    saveMore: () =>
      save("One.md", `${readFileSync(join(at.dir, "One.md"), "utf8")}More.\n`),
    watching,
    said: () => watching.stderr.split("the server refused a read").length - 1,
  };
}

const wait = { timeout: 30_000, interval: 100 };

it.each(["before", "after"] as const)(
  "fills the copy again and goes on watching where the read of its own write is refused %s the write's event",
  async (order) => {
    const proxy = await refusingReads(order);
    const { at, id, placements, save, saveMore, said, watching } =
      await watched(order, proxy.url, apiKey);
    try {
      proxy.refuse(id);
      saveMore();
      await vi.waitFor(() => expect(said(), watching.stderr).toBe(1), wait);
      expect(watching.stderr).toContain("(403 forbidden)");
      await vi.waitFor(
        async () => expect(value(await at.status()).unavailable).toBe(true),
        wait,
      );
      save("Two.md", "Two.\n");
      await pastSilentTurns(3_000);
      expect(said(), watching.stderr).toBe(1);
      expect(
        proxy.asked.refused,
        "each refusal did not lengthen the wait",
      ).toBeLessThanOrEqual(6);
      expect(await placements()).toHaveLength(1);

      proxy.answer();
      await vi.waitFor(async () => {
        expect(await placements(), watching.stderr).toHaveLength(2);
        expect(value(await at.status()).unavailable).toBe(false);
      }, wait);
      expect(watching.running(), watching.stderr).toBe(true);
    } finally {
      await watching.stop();
    }
    const kept = await client.getItem(id);
    expect(kept.data.item.properties.body).toContain("More.");
  },
);

it("goes on watching where its key's access changes as its own write is answered", async () => {
  const minted = await client.createKey({
    label: `${ctx.source}-narrowed`,
    source: `${ctx.source}-narrowed`,
    type_permissions: { "*": "write" },
    edge_permissions: { "*": "write" },
    metadata_permissions: { "*": "read" },
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  trackKey(ctx, minted.data.id);
  let item: string | undefined;
  const expired = gate();
  const statuses: number[] = [];
  const url = await between({
    // A request after the refused read begins to fill the copy again.
    instead: () => {
      if (statuses.length > 0) expired.open();
      return Promise.resolve(undefined);
    },
    async passing({ method, path }, status) {
      if (item === undefined) return;
      // The stream tells of the write only once the read after it has expired the copy.
      if (path === "/events") await expired.opened;
      if (path !== `/items/${item}`) return;
      if (method === "GET") statuses.push(status);
      if (method !== "PATCH") return;
      const narrowed = await client.updateKey(minted.data.id, {
        type_permissions: { "*": "write", "core.task": "none" },
      });
      expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);
    },
  });
  const { at, id, placements, save, saveMore, said, watching } = await watched(
    "narrowed",
    url,
    minted.data.key,
  );
  try {
    item = id;
    saveMore();
    await vi.waitFor(async () => {
      expect(statuses[0]).toBe(409);
      expect(expired.reached || !(await at.status()).ok).toBe(true);
    }, wait);
    expired.open();
    save("Two.md", "Two.\n");
    await vi.waitFor(async () => {
      expect(await placements(), watching.stderr).toHaveLength(2);
      expect(value(await at.status()).unavailable).toBe(false);
    }, wait);
    expect(watching.running(), watching.stderr).toBe(true);
    expect(said(), watching.stderr).toBe(0);
  } finally {
    await watching.stop();
  }
  const kept = await client.getItem(id);
  expect(kept.data.item.properties.body).toContain("More.");
});
