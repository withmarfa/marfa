import { spawnSync } from "node:child_process";
import type { ChildProcess } from "node:child_process";
import { randomUUID } from "node:crypto";
import { writeFileSync } from "node:fs";
import { createServer, request as httpRequest } from "node:http";
import type { IncomingHttpHeaders, Server } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import { expect } from "vitest";
import { trackItem } from "../../utils/setup.js";
import type { Cli, CliContext } from "./harness.js";

export interface Preview {
  counts: { new: number; changed: number; unchanged: number; refused: number };
  columns: { header: string; to: string | null }[];
  new_table: { title: string; columns: string[] } | null;
  column_hints: { header: string; column: string; date_layouts: string[] }[];
  samples: {
    position: string;
    key: string | null;
    values: Record<string, unknown>;
  }[];
  records: {
    position: string;
    key: string | null;
    outcome: string;
    changes?: { field: string; in_marfa: unknown; from_file: unknown }[];
    reasons?: string[];
  }[];
}

export interface Report {
  finish: { command: string | null; note: string } | null;
  saved: boolean;
  complete: boolean;
  created: number;
  updated: number;
  unchanged: number;
  refused: { position: string; reasons: string[] }[];
  changed_since_preview: { position: string; key: string | null }[];
  failed: unknown[];
  unsettled: unknown[];
  links_not_written: { position: string; key: string | null }[];
  not_attempted: number;
  stopped: string | null;
  table: string | null;
  table_maybe: string | null;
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

export interface Run {
  preview: Preview;
  saved: boolean;
  report?: Report;
}

export interface Exported {
  records: number;
  format: string;
  output: string | null;
  formula_cells: number;
  guarded_cells: number;
}

export interface Answer {
  status: number;
  headers?: Record<string, string>;
  body?: unknown;
}

export interface Sent {
  headers: IncomingHttpHeaders;
  body: string;
}

export interface Hooks {
  reply?: (method: string, path: string, sent: Sent) => Promise<Answer | void>;
  before?: (
    method: string,
    path: string,
    sent: Sent,
  ) => Promise<boolean | void>;
  after?: (method: string, path: string, sent: Sent) => Promise<boolean | void>;
  /** Sends the headers and the first half of the server's answer, then drops the connection. */
  cut?: (method: string, path: string) => boolean;
}

const WORKBOOK = `
import sys, json, zipfile
path, sheets = sys.argv[1], json.loads(sys.argv[2])
def cell(ref, value):
    if isinstance(value, dict):
        if "date" in value:
            return '<c r="%s" s="1"><v>%s</v></c>' % (ref, value["date"])
        if "formula" in value:
            saved = "" if value.get("result") is None else "<v>%s</v>" % value["result"]
            return '<c r="%s"><f>%s</f>%s</c>' % (ref, value["formula"], saved)
        return '<c r="%s" t="e"><v>%s</v></c>' % (ref, value["error"])
    if isinstance(value, (int, float)):
        return '<c r="%s"><v>%s</v></c>' % (ref, value)
    return '<c r="%s" t="inlineStr"><is><t>%s</t></is></c>' % (ref, value)
def sheet(rows):
    body = ""
    for r, row in enumerate(rows, 1):
        body += '<row r="%d">' % r + "".join(cell(chr(65 + c) + str(r), v) for c, v in enumerate(row)) + "</row>"
    return '<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>' + body + "</sheetData></worksheet>"
names = list(sheets)
with zipfile.ZipFile(path, "w") as z:
    z.writestr("[Content_Types].xml", '<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>' + "".join('<Override PartName="/xl/worksheets/sheet%d.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>' % (i + 1) for i in range(len(names))) + "</Types>")
    z.writestr("_rels/.rels", '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>')
    z.writestr("xl/workbook.xml", '<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>' + "".join('<sheet name="%s" sheetId="%d" r:id="rId%d"/>' % (n, i + 1, i + 1) for i, n in enumerate(names)) + "</sheets></workbook>")
    z.writestr("xl/_rels/workbook.xml.rels", '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' + "".join('<Relationship Id="rId%d" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet%d.xml"/>' % (i + 1, i + 1) for i in range(len(names))) + '<Relationship Id="rId99" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>')
    z.writestr("xl/styles.xml", '<?xml version="1.0"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="14" applyNumberFormat="1"/></cellXfs></styleSheet>')
    for i, n in enumerate(names):
        z.writestr("xl/worksheets/sheet%d.xml" % (i + 1), sheet(sheets[n]))
`;

/** The confirm of a previewed transfer, sent after the preview and before any write. */
export const CONFIRM = /^\/transfers\/[^/]+\/confirm$/;

/** Runs `meanwhile` as the command confirms a previewed transfer, before the confirm reaches the server, so it lands after the preview and before any write. */
export function atConfirm(meanwhile: () => Promise<void>): {
  hooks: Hooks;
  confirms: () => number;
} {
  let confirms = 0;
  return {
    hooks: {
      before: async (method, path) => {
        if (method !== "POST" || !CONFIRM.test(path)) return;
        confirms += 1;
        await meanwhile();
      },
    },
    confirms: () => confirms,
  };
}

export type Cell =
  | string
  | number
  | { date: number }
  | { formula: string; result?: number }
  | { error: string };

/** The server a kit's proxy forwards to, and the context that cleans up what an import made; a server of the file's own needs none. */
export interface KitTarget {
  apiUrl: string;
  ctx?: CliContext["ctx"];
}

export function transferKit(c: KitTarget, dir: string) {
  const servers: Server[] = [];
  let contract: string | undefined;
  const contractOf = async (): Promise<string> => {
    contract ??= (await fetch(c.apiUrl)).headers.get("x-marfa-contract") ?? "";
    return contract;
  };

  return {
    workbook(sheets: Record<string, Cell[][]>): string {
      const path = join(dir, `${randomUUID()}.xlsx`);
      const made = spawnSync("python3", [
        "-I",
        "-c",
        WORKBOOK,
        path,
        JSON.stringify(sheets),
      ]);
      expect(made.status, String(made.stderr)).toBe(0);
      return path;
    },

    write(name: string, text: string | Buffer): string {
      const path = join(dir, `${randomUUID()}-${name}`);
      writeFileSync(path, text);
      return path;
    },

    async front(hooks: Hooks = {}): Promise<string> {
      const server = createServer((req, res) => {
        const chunks: Buffer[] = [];
        req.on("data", (chunk: Buffer) => chunks.push(chunk));
        req.on("end", () => {
          void (async () => {
            const method = req.method ?? "GET";
            const path = req.url ?? "/";
            const sent: Sent = {
              headers: req.headers,
              body: Buffer.concat(chunks).toString(),
            };
            if ((await hooks.before?.(method, path, sent)) === true) {
              req.socket.destroy();
              return;
            }
            const instead = await hooks.reply?.(method, path, sent);
            if (instead !== undefined) {
              const text = JSON.stringify(instead.body ?? {});
              res.writeHead(instead.status, {
                "content-type": "application/json",
                // The CLI refuses an answer that does not name the contract it was built for.
                "x-marfa-contract": await contractOf(),
                ...instead.headers,
              });
              res.end(text);
              return;
            }
            const server = new URL(c.apiUrl);
            if (!path.startsWith("/") || path.startsWith("//")) {
              res.writeHead(400).end();
              return;
            }
            const forwarded = httpRequest(
              {
                hostname: server.hostname,
                port: server.port,
                path,
                method,
                headers: { ...req.headers, host: server.host },
              },
              (answer) => {
                const parts: Buffer[] = [];
                answer.on("data", (chunk: Buffer) => parts.push(chunk));
                answer.on("end", () => {
                  void (async () => {
                    if ((await hooks.after?.(method, path, sent)) === true) {
                      req.socket.destroy();
                      return;
                    }
                    const body = Buffer.concat(parts);
                    res.writeHead(answer.statusCode ?? 502, answer.headers);
                    if (hooks.cut?.(method, path) === true) {
                      res.write(
                        body.subarray(0, Math.floor(body.length / 2)),
                        () => req.socket.destroy(),
                      );
                      return;
                    }
                    res.end(body);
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

    async importing(
      kind: "rows" | "items",
      cli: Cli,
      args: string[],
      options: { onStderr?: (stderr: string) => void } = {},
    ): Promise<{ code: number; run: Run; stderr: string }> {
      const out = await cli.run(["--json", kind, "import", ...args], options);
      const run = (
        out.stdout.trim() === "" ? {} : JSON.parse(out.stdout)
      ) as Run;
      const ctx = c.ctx;
      if (ctx !== undefined) {
        for (const id of run.report?.undo.created_items ?? [])
          trackItem(ctx, id);
        if (run.report?.table) trackItem(ctx, run.report.table);
      }
      return { code: out.code, run, stderr: out.stderr };
    },

    close(): void {
      for (const server of servers.splice(0)) server.close();
    },
  };
}

const STOP_NOTICE = "marfa-test: stop raised";
const STOP_NOTICE_WAIT_MS = 10_000;

export const STOP_FAULT = { MARFA_TEST_FAULT: "stop-notice" };

// Ctrl-C once the command says its stop is set, so a request held open until then is answered only to a command that can notice the stop.
export function interrupter(child: ChildProcess): () => Promise<void> {
  const noticed = new Promise<void>((resolve, reject) => {
    const limit = setTimeout(() => {
      reject(new Error("the command never said its stop was set"));
    }, STOP_NOTICE_WAIT_MS);
    child.stderr!.on("data", (chunk: Buffer) => {
      if (chunk.toString().includes(STOP_NOTICE)) {
        clearTimeout(limit);
        resolve();
      }
    });
  });
  noticed.catch(() => undefined);
  return async () => {
    child.kill("SIGINT");
    await noticed;
  };
}

export type Kit = ReturnType<typeof transferKit>;
