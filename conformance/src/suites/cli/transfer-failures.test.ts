import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { cleanup, trackItem, trackType } from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { cliContext, unique } from "./harness.js";
import type { CliContext, ItemEnvelope } from "./harness.js";
import { transferKit } from "./transfer-support.js";
import type { Hooks, Kit } from "./transfer-support.js";

interface Open {
  id: string;
  phase: string;
}

const LINES = "Code,Name\nC1,One\nC2,Two\nC3,Three\n";
const STARTED =
  /Transfer ([0-9a-f-]{36}) started: marfa transfers show \1 reads it\./;
// The CLI sends a request again for two minutes before it gives up.
const GIVES_UP_MS = 240_000;

let c: CliContext;
let dir: string;
let ledgerType: string;
let k: Kit;

const write = (name: string, text: string) => k.write(name, text);
const importing = (args: string[]) => k.importing("rows", c.cli, args);

async function ledger(): Promise<string> {
  const made = await c.cli.json<ItemEnvelope>([
    "items",
    "create",
    "--type",
    ledgerType,
    "--prop",
    `title=${unique("ledger")}`,
  ]);
  trackItem(c.ctx, made.item.id);
  return made.item.id;
}

const idIn = (stderr: string): string => {
  const found = STARTED.exec(stderr);
  expect(found, stderr).not.toBeNull();
  return found![1]!;
};

const show = (id: string) => c.cli.json<Open>(["transfers", "show", id]);

async function until(id: string, phase: string): Promise<Open> {
  for (let tries = 0; tries < 200; tries++) {
    const read = await show(id);
    if (read.phase === phase) return read;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`transfer ${id} never reached ${phase}`);
}

/** What each request through a proxy was, so a test can say what was sent. */
function seen() {
  const asked: string[] = [];
  const count = (method: string, ending: string) =>
    asked.filter((line) => line === `${method} ${ending}`).length;
  return {
    asked,
    count,
    note: (method: string, path: string) => {
      asked.push(`${method} ${path.replace(/[0-9a-f-]{36}/, "{id}")}`);
    },
  };
}

beforeAll(async () => {
  c = await cliContext("transfer-failures");
  dir = tempFolder("marfa-cli-transfer-failures-");
  k = transferKit(c, dir);
  ledgerType = `user.${unique("cli-xfail-ledger")}`;
  await c.cli.json([
    "types",
    "register",
    "--body",
    JSON.stringify({
      id: ledgerType,
      fields: { title: { type: "string" } },
      tables: {
        lines: {
          label: "Lines",
          columns: {
            code: { type: "string" },
            name: { type: "string" },
          },
        },
      },
    }),
  ]);
  trackType(c.ctx, ledgerType);
});

afterAll(async () => {
  k.close();
  await cleanup(c.ctx);
});

describe("a transfer the command line starts", () => {
  it("names the transfer on standard error as soon as the start answers, and never on standard output", async ({
    signal,
  }) => {
    const item = await ledger();
    let named!: () => void;
    const printed = new Promise<void>((resolve) => {
      named = resolve;
    });
    let held = 0;
    const proxy = await k.front({
      // The first read of the transfer waits for the line, so a command that names the transfer only after it has read, or after anything else it waits for, never gets its answer.
      before: async (method, path) => {
        if (method !== "GET" || !/^\/transfers\/[^/]+$/.test(path)) return;
        held += 1;
        if (held > 1) return;
        await new Promise<void>((resolve, reject) => {
          void printed.then(resolve);
          signal.addEventListener(
            "abort",
            () => {
              reject(
                new Error("the command read the transfer before it named it"),
              );
            },
            { once: true },
          );
        });
      },
    });
    const out = await k.importing(
      "rows",
      c.cli.at(proxy),
      [
        item,
        "lines",
        write("lines.csv", LINES),
        "--match-key",
        "Code",
        "--yes",
      ],
      {
        onStderr: (stderr) => {
          if (STARTED.test(stderr)) named();
        },
      },
    );
    expect(out.code, out.stderr).toBe(0);
    expect(held).toBeGreaterThan(0);
    const id = idIn(out.stderr);
    expect(JSON.stringify(out.run)).not.toContain("started: marfa transfers");
    expect((await show(id)).phase).toBe("completed");
  });

  it("sends a start again by its key when its answer is cut and while the key is held, and makes one transfer", async () => {
    const item = await ledger();
    const keys = new Set<string>();
    const sent = seen();
    let starts = 0;
    const proxy = await k.front({
      before: async (method, path, request) => {
        sent.note(method, path);
        if (method === "POST" && path === "/transfers") {
          starts += 1;
          keys.add(String(request.headers["idempotency-key"]));
        }
      },
      reply: async (method, path) => {
        if (method === "POST" && path === "/transfers" && starts === 2) {
          return {
            status: 409,
            body: {
              error: {
                code: "idempotency_key_in_flight",
                message: "The first send is still being answered.",
              },
            },
          };
        }
      },
      after: async (method, path) =>
        method === "POST" && path === "/transfers" && starts === 1,
    });
    const out = await k.importing("rows", c.cli.at(proxy), [
      item,
      "lines",
      write("lines.csv", LINES),
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(out.code, out.stderr).toBe(0);
    expect(starts).toBe(3);
    expect(keys.size).toBe(1);
    expect(keys.has("undefined")).toBe(false);
    expect(out.stderr.match(/started: marfa transfers show/g)).toHaveLength(1);
  });

  it("says once that the transfer waits for another when it still reads queued after two seconds", async () => {
    const item = await ledger();
    await importing([
      item,
      "lines",
      write("lines.csv", LINES),
      "--match-key",
      "Code",
      "--yes",
    ]);
    let began = 0;
    const proxy = await k.front({
      before: async (method, path) => {
        if (method === "POST" && path === "/transfers") began = Date.now();
      },
      reply: async (method, path, sent) => {
        if (method !== "GET" || !/^\/transfers\/[^/]+$/.test(path)) return;
        if (began === 0 || Date.now() - began > 4000) return;
        const headers = new Headers();
        for (const [name, value] of Object.entries(sent.headers)) {
          if (
            typeof value === "string" &&
            !["host", "connection", "content-length"].includes(name)
          )
            headers.set(name, value);
        }
        const real = (await (
          await fetch(`${c.apiUrl}${path}`, { headers })
        ).json()) as Record<string, unknown>;
        return { status: 200, body: { ...real, phase: "queued" } };
      },
    });
    const out = await c.cli
      .at(proxy)
      .run([
        "rows",
        "export",
        item,
        "lines",
        "--output",
        join(dir, `${unique("q")}.csv`),
      ]);
    expect(out.code, out.stderr).toBe(0);
    expect(
      out.stderr.match(/waits for another transfer in Marfa/g),
    ).toHaveLength(1);
  });
});

describe("a start the server refuses", () => {
  it("says nothing of a transfer that may have started when the start is refused and no answer was lost", async () => {
    const item = await ledger();
    const sent = seen();
    const proxy = await k.front({
      before: async (method, path) => {
        sent.note(method, path);
      },
      reply: async (method, path) =>
        method === "POST" && path === "/transfers"
          ? {
              status: 429,
              headers: { "retry-after": "3600" },
              body: {
                error: { code: "rate_limited", message: "Slow down." },
              },
            }
          : undefined,
    });
    const out = await k.importing("rows", c.cli.at(proxy), [
      item,
      "lines",
      write("lines.csv", LINES),
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(out.code).not.toBe(0);
    expect(sent.count("POST", "/transfers")).toBe(1);
    expect(out.stderr).not.toContain("may have started");
  });
});

describe("a confirmed or canceled import", () => {
  it("names the transfer and its cancel when a confirm is refused, and cancels nothing itself", async () => {
    const item = await ledger();
    const sent = seen();
    const proxy = await k.front({
      before: async (method, path) => {
        sent.note(method, path);
      },
      reply: async (method, path) =>
        method === "POST" && /^\/transfers\/[^/]+\/confirm$/.test(path)
          ? {
              status: 400,
              body: { error: { code: "invalid", message: "Refused." } },
            }
          : undefined,
    });
    const out = await k.importing("rows", c.cli.at(proxy), [
      item,
      "lines",
      write("lines.csv", LINES),
      "--match-key",
      "Code",
      "--yes",
    ]);
    const id = idIn(out.stderr);
    expect(out.code).not.toBe(0);
    expect(sent.count("POST", "/transfers/{id}/cancel")).toBe(0);
    expect(out.stderr).toContain("was not confirmed");
    expect(out.stderr).toContain(`marfa transfers cancel ${id}`);
    expect((await show(id)).phase).toBe("previewed");
    await c.cli.json(["transfers", "cancel", id]);
  });

  it("does not send a confirm again when its answer is cut, and the import finishes", async () => {
    const item = await ledger();
    const sent = seen();
    let cut = 0;
    const proxy = await k.front({
      before: async (method, path) => {
        sent.note(method, path);
      },
      after: async (method, path) => {
        if (method === "POST" && /\/confirm$/.test(path)) {
          cut += 1;
          return true;
        }
      },
    });
    const out = await k.importing("rows", c.cli.at(proxy), [
      item,
      "lines",
      write("lines.csv", LINES),
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(out.code, out.stderr).toBe(0);
    expect(cut).toBe(1);
    expect(sent.count("POST", "/transfers/{id}/confirm")).toBe(1);
    expect(sent.count("POST", "/transfers/{id}/cancel")).toBe(0);
    expect(out.run.report).toMatchObject({ created: 3, complete: true });
  });

  it("names the transfer and its cancel when the cancel of a preview it leaves fails", async () => {
    const item = await ledger();
    const sent = seen();
    const proxy = await k.front({
      before: async (method, path) => {
        sent.note(method, path);
      },
      reply: async (method, path) =>
        method === "POST" && /^\/transfers\/[^/]+\/cancel$/.test(path)
          ? {
              status: 500,
              body: { error: { code: "internal", message: "Broken." } },
            }
          : undefined,
    });
    const out = await k.importing("rows", c.cli.at(proxy), [
      item,
      "lines",
      write("lines.csv", LINES),
      "--match-key",
      "Code",
    ]);
    const id = idIn(out.stderr);
    expect(out.code).not.toBe(0);
    expect(sent.count("POST", "/transfers/{id}/cancel")).toBeGreaterThanOrEqual(
      1,
    );
    expect(out.stderr).toContain(`marfa transfers show ${id}`);
    expect(out.stderr).toContain(`marfa transfers cancel ${id}`);
    await c.cli.json(["transfers", "cancel", id]);
  });
});

describe("an export written to a path", () => {
  const exportArgs = (item: string, output: string) => [
    "rows",
    "export",
    item,
    "lines",
    "--output",
    output,
  ];

  const filled = async (): Promise<string> => {
    const item = await ledger();
    const made = await importing([
      item,
      "lines",
      write("lines.csv", LINES),
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(made.code).toBe(0);
    return item;
  };

  it("sends no start when the path cannot be written", async () => {
    const item = await filled();
    const sent = seen();
    const proxy = await k.front({
      before: async (method, path) => {
        sent.note(method, path);
      },
    });
    const missing = join(dir, "none", "out.csv");
    const refused = await c.cli.at(proxy).run(exportArgs(item, missing));
    expect(refused.code).not.toBe(0);
    expect(sent.count("POST", "/transfers")).toBe(0);
    expect(existsSync(missing)).toBe(false);

    mkdirSync(join(dir, "some"));
    const made = await c.cli
      .at(proxy)
      .run(exportArgs(item, join(dir, "some", "out.csv")));
    expect(made.code, made.stderr).toBe(0);
    expect(sent.count("POST", "/transfers")).toBe(1);
  });

  it("fetches the file again from the start when it stops arriving, and writes it only whole", async () => {
    const item = await filled();
    const path = join(dir, `${unique("again")}.csv`);
    writeFileSync(path, "kept");
    let files = 0;
    const proxy = await k.front({
      before: async (method, url) => {
        if (method === "GET" && /^\/transfers\/[^/]+\/file$/.test(url)) {
          files += 1;
          if (files === 2) expect(readFileSync(path, "utf8")).toBe("kept");
        }
      },
      cut: (method, url) =>
        method === "GET" &&
        /^\/transfers\/[^/]+\/file$/.test(url) &&
        files === 1,
    });
    const out = await c.cli.at(proxy).run(exportArgs(item, path));
    expect(out.code, out.stderr).toBe(0);
    expect(files).toBe(2);
    const whole = join(dir, `${unique("whole")}.csv`);
    await c.cli.run(exportArgs(item, whole));
    expect(readFileSync(path, "utf8")).toBe(readFileSync(whole, "utf8"));
    expect(readFileSync(path, "utf8").split("\r\n")).toHaveLength(5);
  });

  it("writes nothing to standard output for a file of a finished export until the whole file has arrived", async () => {
    const item = await filled();
    const started = await c.cli.json<Open>([
      "transfers",
      "start",
      "--body",
      JSON.stringify({ export: { format: "csv", item, table: "lines" } }),
    ]);
    await until(started.id, "completed");
    const direct = await c.cli.run(["transfers", "file", started.id]);
    expect(direct.code, direct.stderr).toBe(0);
    expect(direct.stdout.split("\r\n")).toHaveLength(5);

    let files = 0;
    const proxy = await k.front({
      before: async (method, url) => {
        if (method === "GET" && /\/file$/.test(url)) files += 1;
      },
      cut: (method, url) =>
        method === "GET" && /\/file$/.test(url) && files === 1,
    });
    const again = await c.cli.at(proxy).run(["transfers", "file", started.id]);
    expect(again.code, again.stderr).toBe(0);
    expect(files).toBe(2);
    expect(again.stdout).toBe(direct.stdout);

    const refused = await c.cli
      .at(proxy)
      .run([
        "transfers",
        "file",
        started.id,
        "--output",
        join(dir, "none", "x.csv"),
      ]);
    expect(refused.code).not.toBe(0);
    expect(files).toBe(2);
  });
});

describe.concurrent(
  "a command line that gives up after its retry budget",
  () => {
    it(
      "names the export and the command that fetches its file again when the file keeps stopping short",
      async () => {
        const item = await ledger();
        await importing([
          item,
          "lines",
          write("lines.csv", LINES),
          "--match-key",
          "Code",
          "--yes",
        ]);
        const folder = join(dir, unique("short"));
        mkdirSync(folder);
        const path = join(folder, "out.csv");
        writeFileSync(path, "kept");
        const proxy = await k.front({
          cut: (method, url) => method === "GET" && /\/file$/.test(url),
        });
        const out = await c.cli
          .at(proxy)
          .run(["rows", "export", item, "lines", "--output", path]);
        const id = idIn(out.stderr);
        expect(out.code).not.toBe(0);
        expect(out.stderr).toContain(`marfa transfers file ${id}`);
        expect(readFileSync(path, "utf8")).toBe("kept");
        expect(readdirSync(folder)).toEqual(["out.csv"]);

        const mended = join(dir, `${unique("mended")}.csv`);
        const fetched = await c.cli.run([
          "transfers",
          "file",
          id,
          "--output",
          mended,
        ]);
        expect(fetched.code, fetched.stderr).toBe(0);
        expect(readFileSync(mended, "utf8").split("\r\n")).toHaveLength(5);
      },
      GIVES_UP_MS,
    );

    it(
      "says a transfer may have started when its start never gets an answer",
      async () => {
        const item = await ledger();
        const proxy = await k.front({
          before: async (method, path) =>
            method === "POST" && path === "/transfers",
        });
        const out = await k.importing("rows", c.cli.at(proxy), [
          item,
          "lines",
          write("lines.csv", LINES),
          "--match-key",
          "Code",
          "--yes",
        ]);
        expect(out.code).not.toBe(0);
        expect(out.stderr).toContain("may have started");
        expect(out.stderr).toContain("marfa transfers list");
        expect(out.stderr).not.toContain("started: marfa transfers show");
      },
      GIVES_UP_MS,
    );

    it(
      "names the transfer and cancels nothing when a confirm is sent and the transfer cannot be read again",
      async () => {
        const item = await ledger();
        const sent = seen();
        let confirmed = false;
        const proxy = await k.front({
          before: async (method, path) => {
            sent.note(method, path);
          },
          reply: async (method, path) =>
            confirmed && method === "GET" && /^\/transfers\/[^/]+$/.test(path)
              ? {
                  status: 503,
                  body: { error: { code: "unavailable", message: "Busy." } },
                }
              : undefined,
          after: async (method, path) => {
            if (method === "POST" && /\/confirm$/.test(path)) {
              confirmed = true;
              return true;
            }
          },
        });
        const out = await k.importing("rows", c.cli.at(proxy), [
          item,
          "lines",
          write("lines.csv", LINES),
          "--match-key",
          "Code",
          "--yes",
        ]);
        const id = idIn(out.stderr);
        expect(out.code).not.toBe(0);
        expect(out.stderr).toContain(`marfa transfers show ${id}`);
        expect(out.stderr).toContain(`marfa transfers cancel ${id}`);
        expect(sent.count("POST", "/transfers/{id}/cancel")).toBe(0);
        const done = await until(id, "completed");
        expect(done.phase).toBe("completed");
      },
      GIVES_UP_MS,
    );
  },
);

export type { Hooks };
