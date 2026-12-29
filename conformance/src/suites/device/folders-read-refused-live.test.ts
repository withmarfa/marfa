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
  return { opened, open: () => open() };
}

/** A way to the server that refuses to read one item, as no server of ours does: its contract named, and no proof of the reach. The refusal is given before the stream of changes shows the item, or after it. */
async function refusingReads(order: Order) {
  let item: string | undefined;
  const [shown, refused] = [gate(), gate()];
  const asked = { refused: 0 };
  const proxy = createServer((request, response) => {
    void (async () => {
      const chunks: Buffer[] = [];
      for await (const chunk of request) chunks.push(Buffer.from(chunk));
      const path = request.url ?? "/";
      if (
        item !== undefined &&
        request.method === "GET" &&
        path.split("?")[0] === `/items/${item}`
      ) {
        if (order === "after") await shown.opened;
        asked.refused += 1;
        response.writeHead(403, {
          "content-type": "application/json",
          "x-marfa-contract": BUILT_FOR,
        });
        response.end(
          JSON.stringify({ error: { code: "forbidden", message: "Not here" } }),
        );
        refused.open();
        return;
      }
      const headers = new Headers();
      for (const [name, held] of Object.entries(request.headers))
        if (
          held !== undefined &&
          !["host", "connection", "content-length"].includes(name)
        )
          headers.set(name, Array.isArray(held) ? held.join(", ") : held);
      const upstream = await fetch(`${apiUrl}${path}`, {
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
      response.writeHead(upstream.status, returned);
      for await (const chunk of upstream.body ?? []) {
        const shows =
          item !== undefined &&
          path.startsWith("/events") &&
          Buffer.from(chunk).includes(item);
        if (shows && order === "before") await refused.opened;
        response.write(chunk);
        if (shows) shown.open();
      }
      response.end();
    })().catch(() => response.destroy());
  });
  await new Promise<void>((resolve) =>
    proxy.listen(0, "127.0.0.1", () => resolve()),
  );
  closers.push(() => {
    proxy.close();
    proxy.closeAllConnections();
  });
  return {
    url: `http://127.0.0.1:${(proxy.address() as AddressInfo).port}`,
    asked,
    refuse(id: string) {
      item = id;
    },
    answer() {
      item = undefined;
    },
  };
}

it.each(["before", "after"] as const)(
  "fills the copy again and goes on watching where the read of its own write is refused %s the write's event",
  async (order) => {
    const made = await client.createFolder({
      title: `read refused ${order} ${ctx.runId}`,
      query: {
        types: ["core.note"],
        filter: `tags contains "read-refused-${order}-${ctx.runId}"`,
      },
      defaults: {
        type: "core.note",
        tags: [`read-refused-${order}-${ctx.runId}`],
      },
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
    const proxy = await refusingReads(order);
    const base = tempFolder("marfa-read-refused-");
    closers.push(() => rmSync(base, { recursive: true, force: true }));
    const at = new CliFolder(join(base, "folder"), {
      binary: requireBinary(),
      url: proxy.url,
      key: apiKey,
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
    const wait = { timeout: 30_000, interval: 100 };
    const said = () =>
      watching.stderr.split("the server refused a read").length - 1;
    try {
      await vi.waitFor(
        () => expect(watching.stderr).toContain("watching"),
        wait,
      );
      proxy.refuse(one!.from_id);
      save("One.md", `${readFileSync(join(at.dir, "One.md"), "utf8")}More.\n`);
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
    const kept = await client.getItem(one!.from_id);
    expect(kept.data.item.properties.body).toContain("More.");
  },
);
