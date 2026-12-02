import { randomUUID } from "node:crypto";
import { writeFileSync } from "node:fs";
import { createServer, request as httpRequest } from "node:http";
import type { Server } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import { trackItem } from "../../utils/setup.js";
import type { Cli, CliContext } from "./harness.js";

/** What `--json` prints for a preview. */
export interface Preview {
  counts: { new: number; changed: number; unchanged: number; refused: number };
  columns: { header: string; to: string | null }[];
  new_table: { title: string; columns: string[] } | null;
  records: {
    position: string;
    key: string | null;
    outcome: string;
    changes?: { field: string; in_marfa: unknown; from_file: unknown }[];
    reasons?: string[];
  }[];
}

/** What `--json` prints for a finished import. */
export interface Report {
  saved: boolean;
  complete: boolean;
  created: number;
  updated: number;
  unchanged: number;
  refused: { position: string; reasons: string[] }[];
  changed_since_preview: { position: string; key: string | null }[];
  failed: unknown[];
  unsettled: unknown[];
  not_attempted: number;
  stopped: string | null;
  table: string | null;
  undo: {
    row_batches: string[];
    created_items: string[];
    changed_items: {
      id: string;
      version_before: number | null;
      version_after: number | null;
    }[];
  };
}

/** The one document an import prints under `--json`. */
export interface Run {
  preview: Preview;
  saved: boolean;
  report?: Report;
}

/** What `--json` prints for an export. */
export interface Exported {
  records: number;
  format: string;
  output: string | null;
  formula_cells: number;
  guarded_cells: number;
}

export interface Hooks {
  /** Acts before a request goes on; answering true drops the connection instead. */
  before?: (method: string, path: string) => Promise<boolean | void>;
  /** Acts after the real server has answered; answering true drops the connection instead of sending the answer back. */
  after?: (method: string, path: string) => Promise<boolean | void>;
}

/**
 * What the import and export fixtures share: files in a folder of the file's
 * own, an import run under `--json`, and a server on a local port that sends
 * every request on to the real one.
 */
export function transferKit(c: CliContext, dir: string) {
  const servers: Server[] = [];

  return {
    /** Writes a file under a name of its own and answers its path. */
    write(name: string, text: string | Buffer): string {
      const path = join(dir, `${randomUUID()}-${name}`);
      writeFileSync(path, text);
      return path;
    },

    /** The address of a server that acts at the moments `hooks` names. */
    async front(hooks: Hooks = {}): Promise<string> {
      const server = createServer((req, res) => {
        const chunks: Buffer[] = [];
        req.on("data", (chunk: Buffer) => chunks.push(chunk));
        req.on("end", () => {
          void (async () => {
            const method = req.method ?? "GET";
            const path = req.url ?? "/";
            if ((await hooks.before?.(method, path)) === true) {
              req.socket.destroy();
              return;
            }
            const target = new URL(path, c.apiUrl);
            const forwarded = httpRequest(
              target,
              { method, headers: { ...req.headers, host: target.host } },
              (answer) => {
                const parts: Buffer[] = [];
                answer.on("data", (chunk: Buffer) => parts.push(chunk));
                answer.on("end", () => {
                  void (async () => {
                    if ((await hooks.after?.(method, path)) === true) {
                      req.socket.destroy();
                      return;
                    }
                    res.writeHead(answer.statusCode ?? 502, answer.headers);
                    res.end(Buffer.concat(parts));
                  })();
                });
              },
            );
            forwarded.end(Buffer.concat(chunks));
          })();
        });
      });
      await new Promise<void>((resolve) => {
        server.listen(0, "127.0.0.1", resolve);
      });
      servers.push(server);
      return `http://127.0.0.1:${String((server.address() as AddressInfo).port)}`;
    },

    /** Runs an import under `--json`, and tracks every item it made for clean-up. */
    async importing(
      kind: "rows" | "items",
      cli: Cli,
      args: string[],
    ): Promise<{ code: number; run: Run; stderr: string }> {
      const out = await cli.run(["--json", kind, "import", ...args]);
      const run = (
        out.stdout.trim() === "" ? {} : JSON.parse(out.stdout)
      ) as Run;
      for (const id of run.report?.undo.created_items ?? [])
        trackItem(c.ctx, id);
      if (run.report?.table) trackItem(c.ctx, run.report.table);
      return { code: out.code, run, stderr: out.stderr };
    },

    close(): void {
      for (const server of servers.splice(0)) server.close();
    },
  };
}

export type Kit = ReturnType<typeof transferKit>;
