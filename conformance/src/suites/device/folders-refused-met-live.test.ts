import { afterAll, describe, expect, it } from "vitest";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { MarfaClient } from "../../client/api.js";
import { CliFolder } from "../../device/cli-adapter.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { DISK_ONLY } from "../../utils/own-blob-server.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { requireBinary } from "./harness.js";
import { value } from "./server-restored.shared.js";

const servers: FreshServer[] = [];

afterAll(async () => {
  for (const server of servers) await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function itemOn(
  client: MarfaClient,
  type: string,
  title: string,
): Promise<string> {
  const made = await client.createItem({ type, properties: { title } });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  return made.data.item.id;
}

async function flagOf(folder: CliFolder, path: string) {
  return value(await folder.status()).files.find((file) => file.path === path)
    ?.flag;
}

describe("a folder's refused edge line, against a real server", () => {
  it(
    "clears once another client frees the one-to-one end and makes the line's edge, and leaves the file as it was",
    async () => {
      const root = tempFolder("marfa-refused-met-live-");
      const dir = join(root, "Home");
      const server = await bootFreshServer("refused-met-live", DISK_ONLY);
      servers.push(server);
      const client = new MarfaClient({
        baseUrl: server.apiUrl,
        apiKey: server.workingKey,
      });
      const target = await itemOn(client, "core.note", "Target");
      // A task is outside the folder's copy, so only the server can judge the line against its edge.
      const holder = await itemOn(client, "core.task", "Holder");
      const taken = await client.createEdge({
        from_id: holder,
        to_id: target,
        edge_type: "supersedes",
      });
      expect(taken.ok, JSON.stringify(taken.error)).toBe(true);
      const made = await client.createFolder({
        title: "Home",
        query: { types: ["core.note"] },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const folder = new CliFolder(dir, {
        binary: requireBinary(),
        url: server.apiUrl,
        key: server.workingKey,
        registry: join(root, "folders.json"),
      });
      value(await folder.add(made.data.item.id));
      const path = join(dir, "Source.md");
      writeFileSync(path, "source\n");
      value(await folder.push());
      const source = /marfa_id:\s*(\S+)/.exec(readFileSync(path, "utf8"))?.[1];
      expect(source, readFileSync(path, "utf8")).toBeDefined();
      writeFileSync(
        path,
        readFileSync(path, "utf8").replace(
          /marfa_id:/,
          `supersedes: "[[${target}]]"\nmarfa_id:`,
        ),
      );
      value(await folder.push());
      expect(
        await flagOf(folder, "Source.md"),
        "the witness: the server refused the line",
      ).toBe("refused");
      const text = readFileSync(path, "utf8");

      const freed = await client.deleteEdge(taken.data.edge.id);
      expect(freed.ok, JSON.stringify(freed.error)).toBe(true);
      const elsewhere = await client.createEdge({
        from_id: source!,
        to_id: target,
        edge_type: "supersedes",
      });
      expect(elsewhere.ok, JSON.stringify(elsewhere.error)).toBe(true);

      value(await folder.push());
      expect(await flagOf(folder, "Source.md")).toBeUndefined();
      expect(readFileSync(path, "utf8")).toBe(text);
      value(await folder.push());
      const queued = value(await folder.device().queue());
      expect(
        queued.filter(
          (write) =>
            write.kind === "create_edge" && write.verdict === "refused",
        ),
        "the refused create leaves",
      ).toEqual([]);
      expect(readFileSync(path, "utf8")).toBe(text);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});
