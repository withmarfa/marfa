import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { promisify } from "node:util";
import { describe, it, expect, afterEach } from "vitest";
import { chmodSync, readFileSync, rmSync } from "node:fs";
import { createServer, type Server } from "node:http";
import { dirname, join } from "node:path";
import {
  answers,
  bulkGetOf,
  certifiedRead,
  cursorAhead,
  copyHeadRead,
  copyItemEvent,
  itemsPage,
  refusal as refused,
  copyReplay,
  edgeTypeCatalog,
  typeCatalog,
  wireItem,
} from "../../device/marfa-answers.js";
import {
  BUILT_FOR,
  CONTRACT_HEADER,
  ScriptedServer,
  type Answer,
} from "../../device/scripted-server.js";
import { refusalLine, type HeldCommand } from "../../device/cli-adapter.js";
import { keychainEnv } from "../../utils/keychain.js";
import {
  KEY,
  acceptUploads,
  fileOf,
  folderHarness,
  hashOf,
  hydratedHarness,
  requireBinary,
  scriptBlob,
  scriptHydration,
  scriptKey,
  scriptStats,
  scriptWrites,
  startHarness,
  type Harness,
  type FolderHarness,
} from "./harness.js";
import { ON_MACOS } from "../../utils/platform.js";
import { tempFolder } from "../../utils/temp-folder.js";

/** Scripted rather than real, since the real server answers only the contract the binary was built for; that number is read off the document the binary was generated from, so the fixture moves with it. */

const run = promisify(execFile);

let server: ScriptedServer | undefined;

let harness: Harness | undefined;
let boundFolder: FolderHarness | undefined;

afterEach(async () => {
  await server?.stop();
  server = undefined;
  await harness?.stop();
  harness = undefined;
  await boundFolder?.stop();
  boundFolder = undefined;
});

const builtFor = Number(BUILT_FOR);

async function marfa(
  args: string[],
  stdin?: string,
  extra: Record<string, string> = {},
) {
  const env: Record<string, string> = {};
  for (const [name, value] of Object.entries(process.env)) {
    if (value !== undefined && !name.startsWith("MARFA_")) env[name] = value;
  }
  Object.assign(
    env,
    args.includes("setup") || args.includes("--socket")
      ? { MARFA_KEYCHAIN: "/marfa-test-no-keychain" }
      : keychainEnv(),
    extra,
  );
  try {
    const pending = run(requireBinary(), args, {
      env,
      timeout: 30_000,
      // A docs page at the most the command reads is 10 MiB, twice over in
      // `--json`.
      maxBuffer: 64 * 1024 * 1024,
    });
    // An empty write can outlive a short-lived --help process and raise EPIPE.
    pending.child.stdin?.end(stdin || undefined);
    const { stdout, stderr } = await pending;
    return { code: 0, stdout, stderr };
  } catch (error) {
    const failed = error as { code?: number; stdout?: string; stderr?: string };
    return {
      code: failed.code ?? -1,
      stdout: failed.stdout ?? "",
      stderr: failed.stderr ?? "",
    };
  }
}

function listItems(url: string) {
  return marfa(["--json", "--url", url, "--key", KEY, "items", "list"]);
}

async function scriptItems(
  contract?: string | null,
  status = 200,
): Promise<ScriptedServer> {
  const started = await ScriptedServer.start();
  if (contract !== undefined) started.contract = contract;
  started.copyAnswer("GET", "/items", {
    kind: "json",
    status,
    body:
      status === 200
        ? { data: [], next_cursor: null }
        : { error: { code: "bad_gateway", message: "upstream" } },
  });
  return started;
}

function refusal(stderr: string): {
  error: {
    code: string;
    message: string;
    server: { status: number; code?: string } | null;
  };
  exit: number;
} {
  return JSON.parse(refusalLine(stderr)) as {
    error: {
      code: string;
      message: string;
      server: { status: number; code?: string } | null;
    };
    exit: number;
  };
}

const sent = (scripted: ScriptedServer) =>
  scripted.requests.map((r) => `${r.method} ${r.pathname}`);

const readsDescription = (request: { method: string; pathname: string }) =>
  request.method === "GET" && ["/", "/health"].includes(request.pathname);

function naming(answer: Answer, contract: string | string[] | null): Answer {
  if (answer.kind !== "json") {
    throw new Error("only a JSON answer names a contract of its own");
  }
  return { ...answer, contract };
}

function declined(contract: string): Answer {
  return {
    kind: "json",
    status: 412,
    body: {
      error: {
        code: "contract_mismatch",
        message: "X-Marfa-Contract names another contract.",
      },
    },
    headers: { "x-error-code": "contract_mismatch" },
    contract,
  };
}

describe("the contract the binary was built for", () => {
  it("refuses an answer on another contract rather than reading it", async () => {
    server = await scriptItems(String(builtFor + 1));
    const outcome = await listItems(server.url);
    expect(outcome.code, outcome.stderr).toBe(1);
    const envelope = refusal(outcome.stderr);
    expect(envelope.error.code).toBe("contract_mismatch");
    expect(envelope.exit).toBe(1);
    expect(outcome.stdout).toBe("");
    expect(sent(server)).toEqual(["GET /items"]);
  });

  it("reads an answer on its own contract, sending only the call", async () => {
    // The witness: the same command, the same script, the contract it was
    // built for.
    server = await scriptItems();
    const outcome = await listItems(server.url);
    expect(outcome.code, outcome.stderr).toBe(0);
    expect(JSON.parse(outcome.stdout)).toEqual({ data: [], next_cursor: null });
    expect(sent(server)).toEqual(["GET /items"]);
    expect(server.requests[0]?.headers.authorization).toBe(`Bearer ${KEY}`);
    expect(server.unmatchedRequests).toEqual([]);
  });

  it("refuses a success that names no contract", async () => {
    server = await scriptItems(null);
    const outcome = await listItems(server.url);
    expect(outcome.code, outcome.stderr).toBe(1);
    expect(refusal(outcome.stderr).error.code).toBe("contract_mismatch");
  });

  it("refuses an answer that names its contract twice, differently", async () => {
    const twice = async (contract: string[]) => {
      const started = await ScriptedServer.start();
      started.copyAnswer(
        "GET",
        "/items",
        naming(
          {
            kind: "json",
            status: 200,
            body: { data: [], next_cursor: null },
          },
          contract,
        ),
      );
      server = started;
      const outcome = await listItems(started.url);
      await started.stop();
      server = undefined;
      return outcome;
    };
    const other = String(builtFor + 1);
    for (const contract of [
      [BUILT_FOR, other],
      [other, BUILT_FOR],
    ]) {
      const outcome = await twice(contract);
      expect(
        outcome.code,
        `${contract.join(" then ")}: ${outcome.stderr}`,
      ).toBe(1);
      expect(refusal(outcome.stderr).error.code).toBe("contract_mismatch");
    }
    // The witness: the same contract named twice is one contract, and read.
    const same = await twice([BUILT_FOR, BUILT_FOR]);
    expect(same.code, same.stderr).toBe(0);
  });

  it("hands on a refusal that names no contract, as a proxy's would", async () => {
    server = await scriptItems(null, 502);
    const outcome = await listItems(server.url);
    const envelope = refusal(outcome.stderr);
    expect(envelope.error.code).not.toBe("contract_mismatch");
    expect(envelope.error.server?.status).toBe(502);
    expect([envelope.error.code, envelope.exit, outcome.code]).toEqual([
      "unnamed_answer",
      3,
      3,
    ]);
  });

  it("says a write it refused for its contract was sent and may have taken effect", async () => {
    server = await ScriptedServer.start();
    server.copyAnswer(
      "POST",
      "/items",
      naming(
        { kind: "json", status: 201, body: { item: {} } },
        String(builtFor + 1),
      ),
    );
    const outcome = await marfa([
      "--json",
      "--url",
      server.url,
      "--key",
      KEY,
      "items",
      "create",
      "--type",
      "core.note",
      "--properties",
      JSON.stringify({ title: "sent", body: "sent" }),
    ]);
    expect(outcome.code, outcome.stderr).toBe(1);
    expect(refusal(outcome.stderr).error.code).toBe("contract_mismatch");
    expect(
      outcome.stderr,
      "a write refused for its contract did not say it may have taken effect",
    ).toContain("may have taken effect");
    expect(sent(server)).toEqual(["POST /items"]);
  });

  it("says a write the server refused 412 contract_mismatch was refused before it acted, not that it may have taken effect", async () => {
    server = await ScriptedServer.start();
    server.copyAnswer("POST", "/items", declined(String(builtFor + 1)));
    const outcome = await marfa([
      "--json",
      "--url",
      server.url,
      "--key",
      KEY,
      "items",
      "create",
      "--type",
      "core.note",
      "--properties",
      JSON.stringify({ title: "declined", body: "declined" }),
    ]);
    expect(outcome.code, outcome.stderr).toBe(1);
    const told = refusal(outcome.stderr);
    expect(told.error.code).toBe("contract_mismatch");
    expect(told.error.server?.status).toBe(412);
    expect(
      told.error.message,
      "a write the server refused before acting did not say so",
    ).toContain("refused it before it acted");
    expect(
      told.error.message,
      "a write the server refused before acting was said to have taken effect",
    ).not.toContain("may have taken effect");
    expect(sent(server)).toEqual(["POST /items"]);
  });

  it("refuses a redirect without following it", async () => {
    server = await ScriptedServer.start();
    server.copyAnswer("GET", "/items", {
      kind: "json",
      status: 307,
      body: {},
      headers: { location: "/elsewhere" },
    });
    const outcome = await listItems(server.url);
    expect(outcome.code, outcome.stderr).toBe(1);
    const envelope = refusal(outcome.stderr);
    expect([envelope.error.code, envelope.error.server?.status]).toEqual([
      "redirect",
      307,
    ]);
    expect(outcome.stderr).toContain("/elsewhere");
    expect(sent(server), "the redirect was followed").toEqual(["GET /items"]);
  });

  it("still says which server this is, and that its contract is another", async () => {
    server = await ScriptedServer.start();
    const served = builtFor + 1;
    server.contract = String(served);
    server.copyAnswer("GET", "/health", {
      kind: "json",
      status: 200,
      body: { status: "ok" },
    });
    const outcome = await marfa([
      "--json",
      "--url",
      server.url,
      "--key",
      KEY,
      "status",
    ]);
    expect(outcome.code, outcome.stderr).toBe(0);
    const report = JSON.parse(outcome.stdout) as {
      contract: { served: number; built_for: number };
      stats: unknown;
    };
    expect(report.contract).toEqual({
      served,
      built_for: builtFor,
    });
    expect(report.stats).toBeNull();
    expect(sent(server)).toEqual(["GET /", "GET /health"]);
  });

  it("takes the served contract from the answer's header, whatever the root's body says", async () => {
    // Every answer names its contract in the header, and that is what every
    // other door is held to; a root whose body claimed the built-for
    // contract would otherwise let `status` read on and `whoami` name the
    // server as speaking it.
    const served = builtFor + 1;
    for (const [command, header, body] of [
      ["status", served, builtFor],
      ["whoami", served, builtFor],
      // The witness: the other way about, a body naming another contract
      // under a header naming the built-for one, reports the built-for one.
      ["status", builtFor, served],
      ["whoami", builtFor, served],
    ] as const) {
      server = await ScriptedServer.start();
      server.contract = String(header);
      server.copyAnswer("GET", "/", answers.root(body));
      server.copyAnswer("GET", "/health", {
        kind: "json",
        status: 200,
        body: { status: "ok" },
      });
      server.copyAnswer("GET", "/items/stats", {
        kind: "json",
        status: 200,
        body: {},
      });
      const current = answers.currentKey("fixture-key", { "*": "write" });
      server.copyAnswer("GET", "/keys/current", current);
      const outcome = await marfa([
        "--json",
        "--url",
        server.url,
        "--key",
        KEY,
        command,
      ]);
      const label = `${command} under contract ${String(header)}: ${outcome.stderr}`;
      expect(outcome.code, label).toBe(0);
      const report = JSON.parse(outcome.stdout) as {
        contract: { served: number; built_for: number };
        credential?: { key?: unknown };
      };
      expect(report.contract, label).toEqual({
        served: header,
        built_for: builtFor,
      });
      if (command === "whoami") {
        expect(sent(server).includes("GET /keys/current"), label).toBe(
          header === builtFor,
        );
        if (header === builtFor) {
          expect(report.credential?.key, label).toEqual(
            current.kind === "json" ? current.body : undefined,
          );
        } else {
          expect(report.credential, label).not.toHaveProperty("key");
        }
      }
      await server.stop();
      server = undefined;
    }
  });

  it("refuses an event stream on another contract, and reads one on its own", async () => {
    const events = async (contract?: string) => {
      const started = await ScriptedServer.start();
      if (contract !== undefined) started.contract = contract;
      started.copyAnswer("GET", "/events", {
        kind: "sse",
        frames: [{ id: "1", event: "item.created", data: { id: "i" } }],
      });
      server = started;
      return marfa([
        "--json",
        "--url",
        started.url,
        "--key",
        KEY,
        "events",
        "--for-seconds",
        "1",
      ]);
    };
    const refused = await events(String(builtFor + 1));
    expect(refused.code, refused.stderr).toBe(1);
    expect(refusal(refused.stderr).error.code).toBe("contract_mismatch");
    await server?.stop();
    // The witness: the same stream on the server's default contract, which
    // is the binary's, is read.
    const read = await events();
    expect(read.code, read.stderr).toBe(0);
    expect(read.stdout).toContain("item.created");
  });

  const refusedCursors = [
    {
      name: "cursor_ahead",
      frame: cursorAhead("99", "12"),
      says: "past the end of the server's event log",
    },
    {
      name: "catchup_too_old",
      frame: {
        event: "catchup_too_old",
        data: {
          event_type: "catchup_too_old",
          requested: "5",
          min_retained_id: "9",
        },
      },
      says: "no longer holds the events after the cursor 5",
    },
  ];
  it.each(refusedCursors)(
    "refuses a cursor the stream ends with $name for, with exit 1 and the envelope on standard error",
    async ({ name, frame, says }) => {
      server = await ScriptedServer.start();
      server.copyAnswer("GET", "/events", {
        kind: "sse",
        frames: [frame],
      });
      const args = [
        "--url",
        server.url,
        "--key",
        KEY,
        "events",
        "--cursor",
        "99",
        "--for-seconds",
        "5",
      ];
      const refused = await marfa(["--json", ...args]);
      expect(refused.code, refused.stderr).toBe(1);
      expect(server.requests[0]!.headers["last-event-id"]).toBe("99");
      expect(JSON.parse(refused.stdout.trim())).toMatchObject({
        event: name,
      });
      const { error, exit } = JSON.parse(refused.stderr) as {
        error: { code: string; message: string };
        exit: number;
      };
      expect(error.code).toBe("invalid");
      expect(error.message).toContain(says);
      expect(exit).toBe(1);
      const plain = await marfa(args);
      expect(plain.code, plain.stderr).toBe(1);
      expect(plain.stderr).toContain(says);
      await server.stop();
      // The witness: a stream that ends on any other last frame is read
      // to its end and exits 0.
      server = await ScriptedServer.start();
      server.copyAnswer("GET", "/events", {
        kind: "sse",
        frames: [{ id: "1", event: "item.created", data: { id: "i" } }],
      });
      const read = await marfa([
        "--json",
        "--url",
        server.url,
        "--key",
        KEY,
        "events",
        "--cursor",
        "0",
        "--for-seconds",
        "1",
      ]);
      expect(read.code, read.stderr).toBe(0);
    },
  );

  it("sends the cursor's fingerprint with it, or none without one, and ends the command conflict with exit 1 on log_went_back, naming the restore", async () => {
    const fingerprint = "0123456789abcdef0123456789abcdef";
    server = await ScriptedServer.start();
    server.copyAnswer(
      "GET",
      "/events",
      refused(
        409,
        "log_went_back",
        "The event log holds another event at this cursor.",
        { head: "7" },
      ),
    );
    const args = [
      "--url",
      server.url,
      "--key",
      KEY,
      "events",
      "--cursor",
      "9",
      "--cursor-fingerprint",
      fingerprint,
      "--for-seconds",
      "5",
    ];
    const wentBack = await marfa(["--json", ...args]);
    expect(wentBack.code, wentBack.stderr).toBe(1);
    expect(server.requests[0]!.headers["last-event-id"]).toBe("9");
    expect(server.requests[0]!.headers["x-marfa-cursor-fingerprint"]).toBe(
      fingerprint,
    );
    const { error, exit } = JSON.parse(wentBack.stderr) as {
      error: {
        code: string;
        message: string;
        server: { status: number; code: string };
      };
      exit: number;
    };
    expect(error.code).toBe("conflict");
    expect(error.server).toMatchObject({ status: 409, code: "log_went_back" });
    expect(error.message).toContain("put back to an earlier copy of its data");
    expect(error.message).toContain("the cursor 9");
    expect(exit).toBe(1);
    // Without the option the request asks for fingerprinted markers.
    const alone = await marfa([
      "--json",
      "--url",
      server.url,
      "--key",
      KEY,
      "events",
      "--cursor",
      "9",
      "--for-seconds",
      "1",
    ]);
    expect(alone.code, alone.stderr).toBe(1);
    expect(server.requests[1]!.headers["last-event-id"]).toBe("9");
    expect(server.requests[1]!.headers["x-marfa-cursor-fingerprint"]).toBe(
      "none",
    );
  });

  it("refuses --cursor-fingerprint without --cursor as a usage error", async () => {
    const refusedUsage = await marfa([
      "--url",
      "http://127.0.0.1:9",
      "--key",
      KEY,
      "events",
      "--cursor-fingerprint",
      "0123456789abcdef0123456789abcdef",
    ]);
    expect(refusedUsage.code, refusedUsage.stderr).toBe(2);
    expect(refusedUsage.stderr).toContain("--cursor");
  });

  const endedStreams = [
    { reason: "read_failed", exit: 3, code: "stream_incomplete" },
    { reason: "server_stopping", exit: 3, code: "stream_incomplete" },
    { reason: "credential_ended", exit: 5, code: "unauthorized" },
  ];
  it.each(endedStreams)(
    "ends the command on a stream_incomplete frame for $reason with exit $exit, printing the frame",
    async ({ reason, exit, code }) => {
      server = await ScriptedServer.start();
      const item = { id: "1", event: "item.created", data: { id: "i" } };
      server.copyAnswer(
        "GET",
        "/events",
        { kind: "sse", frames: [item] },
        {
          kind: "sse",
          frames: [
            item,
            {
              event: "stream_incomplete",
              data: { event_type: "stream_incomplete", reason, cursor: "1" },
            },
          ],
        },
      );
      const args = [
        "--json",
        "--url",
        server.url,
        "--key",
        KEY,
        "events",
        "--for-seconds",
        "5",
      ];
      // The witness: the stream before its last frame is read to its end.
      const read = await marfa(args);
      expect(read.code, read.stderr).toBe(0);
      const ended = await marfa(args);
      expect(ended.code, ended.stderr).toBe(exit);
      const printed = ended.stdout
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line) as { event: string });
      expect(printed.map((frame) => frame.event)).toEqual([
        "item.created",
        "stream_incomplete",
      ]);
      const envelope = JSON.parse(ended.stderr) as {
        error: { code: string; message: string };
        exit: number;
      };
      expect(envelope.error.code).toBe(code);
      expect(envelope.exit).toBe(exit);
      if (code === "stream_incomplete")
        expect(envelope.error.message).toContain(reason);
    },
  );

  const framesWithoutData = [
    { event: "cursor_ahead", exit: 1, code: "invalid" },
    { event: "catchup_too_old", exit: 1, code: "invalid" },
    { event: "stream_incomplete", exit: 3, code: "stream_incomplete" },
  ].flatMap((frame) =>
    ["", "data: not json\n"].map((data) => ({ ...frame, data })),
  );
  it.each(framesWithoutData)(
    "ends the command on a $event frame whose data is $data as it does for the frame with its data",
    async ({ event, exit, code, data }) => {
      server = await ScriptedServer.start();
      server.copyAnswer("GET", "/events", {
        kind: "sse",
        frames: [{ raw: `event: ${event}\n${data}\n` }],
      });
      const ended = await marfa([
        "--json",
        "--url",
        server.url,
        "--key",
        KEY,
        "events",
        "--for-seconds",
        "5",
      ]);
      expect(ended.code, ended.stderr).toBe(exit);
      const { error } = JSON.parse(ended.stderr) as {
        error: { code: string; message: string };
      };
      expect(error.code).toBe(code);
      expect(error.message).toContain("unknown");
    },
  );

  it("says in words that the server speaks another contract", async () => {
    server = await ScriptedServer.start();
    server.contract = String(builtFor + 1);
    server.copyAnswer("GET", "/health", {
      kind: "json",
      status: 200,
      body: { status: "ok" },
    });
    const outcome = await marfa(["--url", server.url, "status"]);
    expect(outcome.code, outcome.stderr).toBe(0);
    expect(outcome.stdout).toContain(
      `contract ${String(builtFor + 1)}; this marfa was built for contract ${String(builtFor)}`,
    );
  });

  const statusWithCounts = async (stats: Answer) => {
    const started = await ScriptedServer.start();
    server = started;
    started.copyAnswer("GET", "/health", {
      kind: "json",
      status: 200,
      body: { status: "ok" },
    });
    started.copyAnswer("GET", "/items/stats", stats);
    const outcome = await marfa([
      "--json",
      "--url",
      started.url,
      "--key",
      KEY,
      "status",
    ]);
    return { started, outcome };
  };

  it("describes the server to a key that reaches no type, and says the counts need a working key", async () => {
    const { started, outcome } = await statusWithCounts(
      answers.forbidden("type_not_permitted"),
    );
    expect(outcome.code, outcome.stderr).toBe(0);
    const report = JSON.parse(outcome.stdout) as {
      health: unknown;
      stats: unknown;
      stats_refused: unknown;
    };
    expect(report.health).toEqual({ status: "ok" });
    expect(report.stats).toBeNull();
    expect(report.stats_refused).toBe("type_not_permitted");
    expect(sent(started)).toEqual(["GET /", "GET /health", "GET /items/stats"]);
    const words = await marfa(["--url", started.url, "--key", KEY, "status"]);
    expect(words.code, words.stderr).toBe(0);
    expect(words.stdout).toContain("health ok");
    expect(words.stdout).toContain(
      "this credential's type permissions reach no type",
    );
  });

  it("hands on any other refusal of the counts", async () => {
    const { outcome } = await statusWithCounts(answers.unauthorized());
    expect(outcome.code, outcome.stderr).toBe(5);
    expect(refusal(outcome.stderr).error.server?.status).toBe(401);
  });

  it("claims the owner with setup proof and password read from structured stdin", async () => {
    const claim = async (stdin: string) => {
      const started = await ScriptedServer.start();
      started.answer("POST", "/owner", {
        kind: "json",
        status: 201,
        body: {
          id: "owner",
          username: "owner",
          email: "a@cyzr.me",
          name: "Owner",
          created_at: "2026-01-01T00:00:00Z",
        },
      });
      server = started;
      const outcome = await marfa(
        ["--json", "--url", started.url, "setup", "claim", "--stdin"],
        stdin,
      );
      const claims = started.requests.filter(
        (request) => request.method === "POST" && request.pathname === "/owner",
      );
      await started.stop();
      server = undefined;
      return { outcome, claims };
    };
    const body = {
      username: "owner",
      email: "a@cyzr.me",
      password: "an owner password",
      code: "TEST-SETUP-CODE",
    };
    const read = await claim(JSON.stringify(body));
    expect(read.outcome.code, read.outcome.stderr).toBe(0);
    expect(read.claims).toHaveLength(1);
    expect(JSON.parse(read.claims[0]!.body)).toEqual(body);
    expect(read.claims[0]?.headers.authorization).toBeUndefined();
    expect(read.outcome.stdout).not.toContain(body.password);
    expect(read.outcome.stdout).not.toContain(body.code);
    for (const blank of ["", "  \n", "not JSON"]) {
      const invalid = await claim(blank);
      expect(invalid.outcome.code, invalid.outcome.stderr).toBe(1);
      expect(refusal(invalid.outcome.stderr).error.code).toBe("invalid");
      expect(invalid.claims).toEqual([]);
    }
  });

  // Only macOS has a keychain file that can fail to open; elsewhere one
  // named reads as holding nothing.
  it(
    "reports a keychain that cannot be read as itself, not as no server named",
    ON_MACOS,
    async () => {
      const unreadable = await marfa(["--json", "whoami"], undefined, {
        MARFA_KEYCHAIN: "/marfa-test-no-keychain",
      });
      expect(unreadable.code, unreadable.stderr).toBe(4);
      const error = refusal(unreadable.stderr).error;
      expect(error.code).toBe("no_keychain");
      expect(error.message).toMatch(/keychain/);
      // The witness: with the keychain off nothing is kept, and a server is
      // what the command asks for.
      const off = await marfa(["--json", "whoami"], undefined, {
        MARFA_NO_KEYCHAIN: "1",
      });
      expect(off.code, off.stderr).toBe(2);
      expect(refusal(off.stderr).error.code).toBe("no_server");
    },
  );

  // Only macOS has a keychain file that can fail to open; elsewhere one named reads as holding nothing.
  it(
    "runs a command on held bytes alone when the keychain cannot be read",
    ON_MACOS,
    async () => {
      boundFolder = await folderHarness("contract-unreadable-keychain");
      // As over SSH on a Mac: no server is named and the keychain cannot be
      // read. `whoami` needs the server, so it is the witness that the same
      // environment is refused.
      const unreadable = {
        MARFA_KEYCHAIN: join(dirname(boundFolder.dir), "no-keychain-here"),
        MARFA_FOLDER_REGISTRY: boundFolder.registry,
      };
      const whoami = await marfa(["--json", "whoami"], undefined, unreadable);
      expect(whoami.code, whoami.stderr).toBe(4);
      expect(refusal(whoami.stderr).error.code).toBe("no_keychain");
      const pull = await marfa(
        ["--json", "folders", "pull", boundFolder.dir],
        undefined,
        unreadable,
      );
      expect(pull.code, pull.stderr).toBe(0);
      const named = await marfa(
        [
          "--json",
          "folders",
          "pull",
          boundFolder.dir,
          "--url",
          boundFolder.server.url,
        ],
        undefined,
        unreadable,
      );
      expect(named.code, named.stderr).toBe(5);
      expect(refusal(named.stderr).error.code).toBe("no_credential");
    },
  );

  it("exits 1, not 5, when the server refuses the setup code", async () => {
    const started = await ScriptedServer.start();
    server = started;
    const claim = () =>
      marfa(
        ["--json", "--url", started.url, "setup", "claim", "--stdin"],
        JSON.stringify({
          username: "owner",
          password: "an owner password",
          code: "WRONG-CODE",
        }),
      );
    started.answer(
      "POST",
      "/owner",
      {
        kind: "json",
        status: 401,
        body: {
          error: {
            code: "setup_proof_invalid",
            message: "Setup proof is invalid, expired, spent or replaced",
          },
        },
      },
      answers.unauthorized(),
    );
    const wrong = await claim();
    expect(wrong.code, wrong.stderr).toBe(1);
    expect(refusal(wrong.stderr).error.server?.code).toBe(
      "setup_proof_invalid",
    );
    const credential = await claim();
    expect(credential.code, credential.stderr).toBe(5);
  });

  it("refuses ambiguous or unavailable sockets without falling back to HTTP", async () => {
    server = await ScriptedServer.start();
    for (const ordinary of [
      ["--url", server.url],
      ["--key", KEY],
    ]) {
      const outcome = await marfa([
        "--socket",
        "/marfa-test-missing/control.sock",
        ...ordinary,
        "setup",
        "status",
      ]);
      expect(outcome.code).not.toBe(0);
    }
    const missing = await marfa([
      "--socket",
      "/marfa-test-missing/control.sock",
      "setup",
      "status",
    ]);
    expect(missing.code).not.toBe(0);
    expect(server.requests).toEqual([]);
  });

  it("explains a 401 through --socket as an operation that needs a key, with the credential exit", async () => {
    const socket = await PrivateSocket.start();
    try {
      // Witness: a socket that answers 200 serves a streamed download and a
      // plain read, so what follows is the 401 and not the command line. The
      // refused commands are ones the real server refuses without a key: a
      // blob download is not one of them.
      const out = join(socket.dir, "blob.out");
      const served = await marfa([
        "--json",
        "--socket",
        socket.path,
        "blobs",
        "download",
        STREAMED_HASH,
        "--output",
        out,
      ]);
      expect(served.code, served.stderr).toBe(0);
      expect(readFileSync(out, "utf8")).toBe("streamed bytes");
      const listed = await marfa([
        "--json",
        "--socket",
        socket.path,
        "items",
        "list",
      ]);
      expect(listed.code, listed.stderr).toBe(0);

      socket.denies = true;
      for (const args of [
        ["export"],
        ["events"],
        ["items", "list"],
        ["items", "tags", "add", ID, "kept"],
        [
          "items",
          "bulk-action",
          "tags",
          "--type",
          "core.note",
          "--add",
          "kept",
        ],
      ]) {
        const label = args.join(" ");
        const before = socket.requests;
        const refused = await marfa([
          "--json",
          "--socket",
          socket.path,
          ...args,
        ]);
        expect(refused.code, `${label}: ${refused.stderr}`).toBe(5);
        const { error } = refusal(refused.stderr);
        expect(error.code, label).toBe("unauthorized");
        expect(error.message, label).toContain(NEEDS_A_KEY);
        expect(error.message, label).toContain(WHAT_NEEDS_ONE);
        expect(socket.requests, label).toBeGreaterThan(before);
      }
    } finally {
      await socket.stop();
    }
  });
});

const NEEDS_A_KEY =
  "this operation needs a key or a token, which --socket does not carry; run it without --socket";
const WHAT_NEEDS_ONE =
  "Item properties, edges, tags, search, counts, events and exports need a key. `items summaries`, `items bin`, `items trash`, `items restore` and `items purge` of one item, the `blobs` commands, and `items bulk-action job` and `items bulk-action cancel` work through --socket without one";

/** The directory is short because macOS caps a socket path, and private because the binary refuses any other. */
class PrivateSocket {
  requests = 0;
  denies = false;
  contract: string | null = BUILT_FOR;
  answer: unknown;
  respond?: (method: string) => { body: unknown; contract: string | null };
  bodies: string[] = [];
  asked: string[] = [];

  private constructor(
    readonly dir: string,
    readonly path: string,
    private readonly server: Server,
  ) {}

  static async start(): Promise<PrivateSocket> {
    const dir = tempFolder("m-");
    const path = join(dir, "s");
    const holder: { socket?: PrivateSocket } = {};
    const server = createServer((request, response) => {
      const socket = holder.socket!;
      socket.requests += 1;
      const reply = socket.respond?.(request.method ?? "GET");
      const contract = reply ? reply.contract : socket.contract;
      const named = contract === null ? {} : { [CONTRACT_HEADER]: contract };
      if (socket.denies) {
        response.writeHead(401, {
          "content-type": "application/json",
          ...named,
        });
        response.end(
          JSON.stringify({
            error: { code: "unauthorized", message: "Authentication required" },
          }),
        );
      } else if (socket.answer !== undefined || reply) {
        socket.asked.push(`${request.method} ${request.url}`);
        let body = "";
        request.on("data", (chunk: Buffer) => {
          body += chunk.toString();
        });
        request.on("end", () => {
          socket.bodies.push(body);
        });
        response.writeHead(200, {
          "content-type": "application/json",
          ...named,
        });
        response.end(JSON.stringify(reply ? reply.body : socket.answer));
      } else if (request.url?.startsWith("/blobs/")) {
        response.writeHead(200, {
          "content-type": "application/octet-stream",
          ...named,
        });
        response.end("streamed bytes");
      } else if (request.url?.startsWith("/items")) {
        response.writeHead(200, {
          "content-type": "application/json",
          ...named,
        });
        response.end(JSON.stringify({ data: [], next_cursor: null }));
      } else {
        response.writeHead(501, named).end();
      }
    });
    holder.socket = new PrivateSocket(dir, path, server);
    await new Promise<void>((resolve, reject) => {
      server.once("error", reject);
      server.listen(path, resolve);
    });
    chmodSync(path, 0o600);
    return holder.socket;
  }

  async stop(): Promise<void> {
    this.server.closeAllConnections();
    await new Promise<void>((resolve) => this.server.close(() => resolve()));
    rmSync(this.dir, { recursive: true, force: true });
  }
}

const ID = "01JAAAAAAAAAAAAAAAAAAAAAAA";
const ITEM_UUID = "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5c";
/** A connector host named by its ID, which the CLI sends without looking a name up first. */
const HOST_ID = "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b";
const HASH = `sha256:${"a".repeat(64)}`;
const STREAMED_HASH = `sha256:${createHash("sha256").update("streamed bytes").digest("hex")}`;
const WHEN = "2026-01-01T00:00:00Z";
const BACKUP = "20260101T000000.000Z.json";
const LATER = "2026-01-02T00:00:00Z";
const invocations: Record<string, () => string[]> = {
  metrics: () => [],
  "items create": () => ["--type", "core.note"],
  "items list": () => [],
  "items stats": () => [],
  "items counts": () => ["--backref", "parent-of", ID],
  "items get": () => [ID],
  "items update": () => ["--version", "1", "--properties", "{}", ID],
  "items trash": () => [ID],
  "items trash-named": () => [ID],
  "items restore": () => [ID],
  "items transition": () => ["--state", "archived", ID],
  "items versions": () => [ID],
  "items tags replace": () => [ID, "t"],
  "items tags add": () => [ID, "t"],
  "items purge": () => [ID],
  "items tags remove": () => [ID, "t"],
  "items bulk": () => ["--file", fileOf("items.json", '{"items":[]}')],
  "items bulk-action": () => ["tier", "feed", "--type", "core.note"],
  "items bulk-action job": () => [ID],
  "items bulk-action cancel": () => [ID],
  "transfers start": () => [
    "--body",
    '{"import":{"content":"a\\n1\\n","format":"csv","type":"core.note","name":"n"}}',
  ],
  "transfers list": () => [],
  "transfers show": () => [ID],
  "transfers confirm": () => [ID],
  "transfers cancel": () => [ID],
  "transfers file": () => [ID],
  "items bulk-get": () => [ID],
  "items titles": () => ["Ada"],
  "items blobs": () => [`sha256:${"0".repeat(64)}`],
  "items addresses": () => ["https://example.com/a"],
  "items lookup": () => ["--type", "core.note", "--id", ID],
  "items tombstones": () => [
    "--type",
    "core.note",
    "--link",
    "v",
    "--settled-at",
    WHEN,
  ],
  "extensions list": () => [ID],
  "extensions get": () => [ID, "ns"],
  "extensions write": () => ["--body", "{}", ID, "ns"],
  "extensions delete": () => [ID, "ns"],
  "items edges": () => [ID],
  "items backrefs": () => [ID],
  "edges list": () => [],
  "edges create": () => ["--from-id", ID, "--to-id", ID, "--type", "about"],
  "edges get": () => [ID],
  "edges update": () => ["--properties", "{}", "--version", "1", ID],
  "edges delete": () => [ID],
  "edges bulk": () => ["--file", fileOf("edges.json", '{"edges":[]}')],
  "edge-types register": () => ["--body", '{"id":"user.e"}'],
  "edge-types list": () => [],
  "edge-types delete": () => ["user.e"],
  overview: () => [],
  "types list": () => [],
  "types register": () => ["--body", '{"id":"user.t"}'],
  "types normalize": () => ["--body", '{"id":"user.t","fields":{}}'],
  "types get": () => ["core.note"],
  "plugins list": () => [],
  "plugins get": () => ["fixture"],
  "plugins remove": () => ["fixture"],
  "plugins assign": () => ["fixture", "--none"],
  "plugins settings": () => ["fixture"],
  "plugins secret": () => ["fixture", "token", "--clear"],
  "plugins sign-in": () => ["fixture"],
  "hosts add": () => ["Studio"],
  "hosts list": () => [],
  "hosts get": () => [HOST_ID],
  "hosts link": () => [HOST_ID],
  "hosts remove": () => [HOST_ID],
  "plugins mapping show": () => ["fixture"],
  "plugins mapping set": () => [
    "fixture",
    fileOf("mapping.json", '{"version":0,"kinds":{}}'),
  ],
  "plugins mapping rewrite": () => ["fixture", "--dry-run"],
  "plugins mapping preview": () => ["fixture", "--kind", "entry"],
  "plugins pause": () => ["fixture"],
  "plugins resume": () => ["fixture"],
  "plugins run": () => ["fixture"],
  "plugins interval": () => ["fixture", "30"],
  "plugins status": () => ["fixture"],
  "plugins install": () => [
    fileOf(
      "fixture.plugin.json",
      JSON.stringify({
        format: 1,
        name: "fixture",
        title: "Fixture",
        description: "A plugin the contract drives.",
        mark: "lucide:box",
        maker: "Marfa",
        marfa: "0.0.1",
        version: "1.0.0",
        types: [
          {
            id: "fixture.thing",
            description: "A thing the contract drives.",
            fields: { title: { type: "string" } },
          },
        ],
        edge_types: [],
      }),
    ),
  ],
  "tables list": () => [ID],
  "rows list": () => [ID, "lines"],
  "rows get": () => [ID, "lines", ID],
  "rows write": () => ["--body", '{"operations":[]}', ID, "lines"],
  "rows totals": () => [ID, "lines"],
  "rows groups": () => [ID, "lines", "--group", "values.amount"],
  "rows batches": () => [ID, "lines"],
  "rows undo": () => [ID, "lines", ID],
  "types replace": () => ["--body", '{"id":"user.t"}', "user.t"],
  "types delete": () => ["user.t"],
  "types move": () => ["user.t", "user.u"],
  "types set-icon": () => ["user.t", "book-open"],
  "types clear-icon": () => ["user.t"],
  "sources list": () => [],
  "sources get": () => ["github"],
  "sources update": () => ["--name", "GitHub", "github"],
  search: () => ["q"],
  "items occurrences": () => ["--from", WHEN, "--to", LATER],
  tags: () => [],
  "blobs upload": () => [fileOf("blob.txt", "bytes")],
  "blobs download": () => [HASH],
  "blobs url": () => [HASH],
  "keys create": () => ["--label", "l", "--source", "s"],
  "keys list": () => [],
  "keys current": () => [],
  "keys revoke": () => [ID],
  "keys update": () => ["--label", "l", ID],
  "config get": () => [],
  "config replace": () => ["--body", "{}"],
  "config update": () => ["--body", "{}"],
  "config settings": () => [],
  "config check-address": () => ["--body", "{}"],
  export: () => [],
  restore: () => [fileOf("archive.tar", "archive")],
  "views create": () => [
    "--title",
    "Notes",
    "--query",
    '{"types":["core.note"]}',
  ],
  "views update": () => [ID, "--version", "1", "--title", "Notes"],
  "views delete": () => [ID],
  "views items": () => [ID],
  "views groups": () => [ID],
  "webhooks create": () => [
    "--delivery-url",
    "https://example.com/hook",
    "--event",
    "item.created",
  ],
  "webhooks list": () => [],
  "webhooks get": () => [ID],
  "webhooks update": () => ["--inactive", ID],
  "webhooks replace-secret": () => [ID],
  "webhooks delete": () => [ID],
  "webhooks deliveries": () => [ID],
  "webhooks redeliver": () => [ID, ID],
  audit: () => [],
  events: () => ["--for-seconds", "1"],
  "blobs stores": () => [],
  "blobs copies": () => [HASH],
  "blobs delete-copy": () => ["--store", "disk", HASH],
  "blobs orphans": () => [],
  "housekeeping list": () => [],
  "housekeeping run": () => ["heartbeat"],
  "update status": () => [],
  "update start": () => [],
  "connectors kept clear": () => ["--yes", "crm"],
  "connectors kept list": () => [],
  "connectors list": () => [],
  "connectors get": () => [ID],
  "connectors delete": () => [ID],
  "connectors heartbeat": () => [ID],
  "connectors report": () => [
    ID,
    "--outcome",
    "succeeded",
    "--started-at",
    WHEN,
    "--finished-at",
    LATER,
  ],
  "connectors runs": () => [ID],
  "connectors endpoints create": () => [ID],
  "connectors endpoints list": () => [ID],
  "connectors endpoints retire": () => [ID, ID],
  "connectors deliveries list": () => [ID],
  "connectors deliveries body": () => [ID, ID],
  "connectors deliveries handle": () => ["--outcome", "processed", ID, ID],
  "connectors hold": () => ["--process", "p", ID],
  "connectors release": () => ["--process", "p", ID],
  "connectors state get": () => [ID],
  "connectors state put": () => ["--process", "p", "--body", "{}", ID],
  "connectors state delete": () => [ID],
  "connectors agreements write": () => ["--process", "p", "--body", "{}", ID],
  "connectors agreements lookup": () => [ID, ID],
  "connectors agreements list": () => ["--waiting", "true", ID],
  "connectors agreements purged": () => [ID],
  "folders create": () => ["--title", "t"],
  "folders update": () => ["--version", "1", "--title", "t", ID],
  "folders revoke": () => [ID],
  "folders health": () => [ID],
  "folders withdraw": () => [ID, ID],
  "folders directories": () => [ID],
  login: () => ["--no-browser", "--print-token"],
  "profile avatar": () => [],
  "owner password": () => ["--stdin"],
  "profile show": () => [],
  "profile update": () => ["--name", "Profile"],
  "apps list": () => [],
  "apps revoke": () => [ID],
  "apps vendors data delete": () => ["app.fixture", "--confirm", "PURGE"],
  "apps vendors data list": () => ["app.fixture"],
  "apps vendors list": () => [],
  "apps vendors move": () => ["app.fixture", "fixture-client"],
  "sign-ins list": () => [],
  "sign-ins rename": () => [ID, "n"],
  "sign-ins end": () => [ID],
  "setup claim": () => ["--stdin"],
  "cloud link": () => ["--keep-sign-in-address"],
  "cloud unlink": () => [],
  "cloud status": () => [],
};

function codeOf(stderr: string): string {
  try {
    return refusal(stderr).error.code;
  } catch {
    return stderr.split("\n")[0] ?? "";
  }
}

const beyondTheTable: Record<string, () => string[]> = {
  "views get": () => [ID],
  // `items link` sends the read `items get` is the entry for, and refuses an
  // id that is not a lowercase UUIDv7 before it sends anything.
  "items link": () => [ITEM_UUID],
  // `sources clear` sends the update operation `sources update` is the entry for.
  "sources clear": () => ["--name", "github"],
  // `sign-ins end-all` sends the list and end operations `sign-ins list` and `sign-ins end` are the entries for.
  "sign-ins end-all": () => [],
  // `config set` and `config unset` send the update operation `config update` is the entry for.
  "config set": () => ["version_recent_days", "30"],
  "config unset": () => ["version_recent_days"],
  // `rows put`, `rows patch` and `rows delete` send the batch operation `rows write` is the entry for.
  "rows put": () => ["--values", "{}", ID, "lines"],
  "rows patch": () => ["--values", "{}", ID, "lines", ID],
  "rows delete": () => [ID, "lines", ID],
  // `update check` sends the run operation `housekeeping run` is the entry for, then the read `update status` is.
  "update check": () => [],
};

const PRIVATE_SOCKET_TABLE: Record<string, () => string[]> = {
  "apps narrow": () => [ID, "--scope", "core.note:read"],
  "items summaries": () => [],
  "items bin list": () => [],
  "items bin empty": () => ["--confirm", "PURGE"],
  attention: () => [],
  "folders inventory": () => ["--limit", "1"],
  "housekeeping confirm-clock": () => [],
  "owner passkeys list": () => [],
  "owner passkeys rename": () => [ID, "--name", "Studio"],
  "owner passkeys delete": () => [ID],
  "owner passkeys add": () => ["--no-browser"],
  "backups list": () => [],
  "backups run": () => [],
  "backups restore": () => [ID, BACKUP],
  "backups folder adopt": () => [],
};

const stdinFor: Record<string, string> = {
  "owner password": JSON.stringify({
    current_password: "an owner password",
    new_password: "a new owner password",
  }),
  "setup claim": JSON.stringify({
    username: "owner",
    password: "an owner password",
    code: "TEST-SETUP-CODE",
  }),
};

/** `keys keep` would make its origin current in the keychain every file of the project shares, and `items attach` and `items add` cannot succeed against a door whose `{}` is no upload's answer. */
const refusedOnly: Record<string, () => string[]> = {
  "items attach": () => [ID, fileOf("attached.txt", "bytes")],
  "items add": () => [fileOf("added.txt", "bytes")],
  "keys keep": () => [],
};

const NOT_DRIVEN: Record<string, string> = {
  "setup status":
    "requires the private socket; exercised by packaged image smoke and socket refusal cases",
  "setup code":
    "requires the private socket; exercised by packaged image smoke",
  "setup open":
    "requires the private socket; exercised by packaged image smoke",
  "owner recover":
    "requires the private socket; packaged image smoke changes the production password and verifies it after restart",
  status: "describes a server on another contract; held by its own case",
  whoami: "describes a server on another contract; held by its own case",
  logout:
    "revokes and forgets a kept sign-in, which needs a keychain of its own; held by its own case in credential-locks.test.ts",
  "keys forget":
    "forgets a kept credential, sending nothing, which needs a keychain of its own; held by its own case in credential-locks.test.ts",
  operations: "prints the table, sending nothing; held by its own case",
  "types scaffold":
    "prints a definition from its arguments, sending nothing; held by types-scaffold.test.ts",
  "types check":
    "checks local type definitions without sending a request; covered by types-check.test.ts",
  "plugins check":
    "checks a plugin's source folder without sending a request; held by plugins-check.test.ts",
  "plugins bundle":
    "builds a plugin's bundle from its source folder without sending a request; held by cli/plugins.test.ts",
  "plugins index":
    "writes a release's plugins.json from bundles without sending a request; held by plugins-check.test.ts",
  "docs search":
    "reads the docs site, which is not a server; held by its own case",
  "docs topics":
    "reads the docs site, which is not a server; held by its own case",
  "hosts install":
    "sets up the connector host on this machine from a plugins release; held by cli/host-install.test.ts",
  "server install":
    "manages the server on this machine, with launchd, systemd or Docker; held by core/marfa-cli/tests/server.rs",
  "server upgrade":
    "manages the server on this machine, with launchd, systemd or Docker; held by core/marfa-cli/tests/server.rs",
  "server status":
    "manages the server on this machine, with launchd, systemd or Docker; held by core/marfa-cli/tests/server.rs",
  "server start":
    "manages the server on this machine, with launchd, systemd or Docker; held by core/marfa-cli/tests/server.rs",
  "server stop":
    "manages the server on this machine, with launchd, systemd or Docker; held by core/marfa-cli/tests/server.rs",
  "server restart":
    "manages the server on this machine, with launchd, systemd or Docker; held by core/marfa-cli/tests/server.rs",
  "server run":
    "starts marfa-server with an install's settings and supervises it; held by core/marfa-cli/tests/server.rs",
  "server uninstall":
    "manages the server on this machine, with launchd, systemd or Docker; held by core/marfa-cli/tests/server.rs",
  "rows import":
    "uploads a file and runs a transfer on the server, each request held to the document by marfa-cli's driven.rs; held against a server by cli/rows-transfer.test.ts, cli/transfer-files.test.ts and cli/transfer-stops.test.ts",
  "rows export":
    "runs an export transfer on the server and writes its file, each request held to the document by marfa-cli's driven.rs; held against a server by cli/rows-transfer.test.ts and cli/transfer-stops.test.ts",
  "items import":
    "uploads a file and runs a transfer on the server, each request held to the document by marfa-cli's driven.rs; held against a server by cli/items-transfer.test.ts and cli/transfer-files.test.ts",
  "items export":
    "runs an export transfer on the server for a type's, a filter's or a view's items and writes its file, each request held to the document by marfa-cli's driven.rs; held against a server by cli/items-transfer.test.ts",
};

/** Named, so a subcommand added under any other command is its own to drive. */
const GROUPS = ["items bulk-action"];

const THROUGH_THE_CORE = ["device", "folders"];

async function commandTree(path: string[] = []): Promise<string[]> {
  const outcome = await marfa([...path, "--help"]);
  const section =
    (outcome.stdout.split(/^Commands:$/m)[1] ?? "").split(/^\S/m)[0] ?? "";
  // Every line that opens a command, read whole, so a name this pattern
  // does not expect fails here rather than being skipped.
  const lines = section.split("\n").filter((line) => /^ {2}\S/.test(line));
  const names = lines
    .map((line) => {
      const name = /^ {2}(\S+)/.exec(line)?.[1] ?? "";
      if (!/^[a-z][a-z0-9-]*$/.test(name)) {
        throw new Error(`\`marfa ${path.join(" ")} --help\` lists ${name}`);
      }
      return name;
    })
    .filter((name) => name !== "help");
  if (names.length === 0) return [path.join(" ")];
  const leaves: string[] = [];
  for (const name of names)
    leaves.push(...(await commandTree([...path, name])));
  return leaves;
}

const BOUND_CORE_TABLE: Record<string, string> = {
  "folders push":
    "bound-folder content refusal and invalid-contract receipt cases",
};

const KEPT_SIGN_IN = ["logout"];

function commandsOf<Row extends { command: string }>(rows: Row[]): Row[] {
  return rows.filter(
    (row, at) =>
      rows.findIndex((it) => it.command === row.command) === at &&
      !KEPT_SIGN_IN.includes(row.command),
  );
}

async function driven(): Promise<{ command: string }[]> {
  const outcome = await marfa(["--json", "operations"]);
  const rows = commandsOf(
    (JSON.parse(outcome.stdout) as { data: { command: string }[] }).data,
  );
  return [
    ...rows.filter(
      (row) =>
        !Object.hasOwn(BOUND_CORE_TABLE, row.command) &&
        !Object.hasOwn(PRIVATE_SOCKET_TABLE, row.command),
    ),
    ...Object.keys(beyondTheTable).map((command) => ({ command })),
  ];
}

const DESCRIBES = "status";

/**
 * Commands that print nothing against a door answering `{}` on their own
 * contract, so the answers here cannot witness their silence:
 *
 * - `events` reads a stream, and the stream test above reads one on its own contract.
 * - `login` needs a sign-in the door cannot complete, so its refusal is held by its code alone.
 * - `views get` refuses an item that is not a view, and `{}` names no type.
 * - `config set` finds no setting in a listing of `{}`.
 * - `apps vendors data delete` reads no count in `{}`, so it stops unprinted.
 * - `items link` finds no `web_url` in `{}`, so it says the server gives no links and prints nothing.
 * - `transfers file` reads the transfer first, and `{}` is no completed export with a `size_bytes`, so it fetches no file.
 */
const SILENT_HERE = [
  "events",
  "login",
  "views get",
  "config set",
  "apps vendors data delete",
  "items link",
  "transfers file",
];

describe("every command holds the server to the contract", () => {
  async function table(): Promise<{ operation_id: string; command: string }[]> {
    const outcome = await marfa(["--json", "operations"]);
    expect(outcome.code, outcome.stderr).toBe(0);
    return commandsOf(
      (
        JSON.parse(outcome.stdout) as {
          data: { operation_id: string; command: string }[];
        }
      ).data,
    );
  }

  async function everyDoor(
    contract: string,
    root: string | null = BUILT_FOR,
  ): Promise<ScriptedServer> {
    const started = await ScriptedServer.start();
    started.contract = contract;
    // The root answers the contract the binary was built for, header and
    // body, unless a case says otherwise, so a write that reads the root
    // before it mints is sent, and it is the mint's own answer that has to
    // be refused.
    started.copyAnswer(
      "GET",
      "/",
      Object.assign(answers.root(builtFor), { contract: root }),
    );
    // A link that has failed ends `cloud link`'s wait; the generic answer
    // below is no state, so that wait would never end.
    started.answer("GET", "/cloud/link", {
      kind: "json",
      status: 200,
      body: { state: "failed", failure: { reason: "refused" } },
    });
    // The generic answer names no outcome, which `update check` reads as a failed check.
    started.answer("POST", "/housekeeping/release-check/run", {
      kind: "json",
      status: 200,
      body: { outcome: "succeeded" },
    });
    for (const method of ["GET", "POST", "PUT", "PATCH", "DELETE"]) {
      started.answer(method, /^\/.+/, { kind: "json", status: 200, body: {} });
    }
    return started;
  }

  it("names an invocation for every command in the table, and nothing else", async () => {
    const commands = (await table()).map((row) => row.command);
    expect(commands.length).toBeGreaterThan(0);
    expect(
      [
        ...Object.keys(invocations),
        ...Object.keys(BOUND_CORE_TABLE),
        ...Object.keys(PRIVATE_SOCKET_TABLE),
      ].sort(),
    ).toEqual(commands.filter((command) => command !== DESCRIBES).sort());
    expect(commands).toContain(DESCRIBES);
  });

  it("holds item summaries to the contract through its private socket", async () => {
    const socket = await PrivateSocket.start();
    const body = { data: [], next_cursor: null };
    socket.answer = body;
    try {
      for (const contract of [BUILT_FOR, String(builtFor + 1), null]) {
        socket.contract = contract;
        socket.asked = [];
        const outcome = await marfa([
          "--json",
          "--socket",
          socket.path,
          "items",
          "summaries",
          ...PRIVATE_SOCKET_TABLE["items summaries"]!(),
        ]);
        const label = `items summaries on contract ${String(contract)} (exit ${outcome.code}): ${outcome.stderr}`;
        expect(socket.asked, label).toEqual(["GET /items/summaries"]);
        if (contract === BUILT_FOR) {
          expect(outcome.code, label).toBe(0);
          expect(JSON.parse(outcome.stdout), label).toEqual(body);
        } else {
          expect(outcome.code, label).toBe(1);
          expect(codeOf(outcome.stderr), label).toBe("contract_mismatch");
          expect(outcome.stdout, label).toBe("");
        }
      }
    } finally {
      await socket.stop();
    }
  });

  it("holds both app narrowing responses to the contract through its private socket", async () => {
    const socket = await PrivateSocket.start();
    const scopes = ["core.note:read", "core.note:write"];
    try {
      for (const stage of ["GET", "PATCH"]) {
        for (const contract of [BUILT_FOR, String(builtFor + 1), null]) {
          socket.asked = [];
          socket.bodies = [];
          socket.respond = (method) => ({
            contract: method === stage ? contract : BUILT_FOR,
            body:
              method === "GET"
                ? { data: [{ id: ID, scopes }], next_cursor: null }
                : { scopes: ["core.note:read"] },
          });
          const outcome = await marfa([
            "--json",
            "--socket",
            socket.path,
            "apps",
            "narrow",
            ...PRIVATE_SOCKET_TABLE["apps narrow"]!(),
          ]);
          const label = `${stage} ${contract}: ${outcome.stderr}`;
          const readRefused = stage === "GET" && contract !== BUILT_FOR;
          expect(socket.asked, label).toEqual(
            readRefused
              ? ["GET /grants"]
              : ["GET /grants", `PATCH /grants/${ID}`],
          );
          if (!readRefused) {
            expect(JSON.parse(socket.bodies[1]!), label).toEqual({
              scopes: ["core.note:read"],
              expected_scopes: scopes,
            });
          }
          if (contract === BUILT_FOR) {
            expect(outcome.code, label).toBe(0);
            expect(JSON.parse(outcome.stdout), label).toEqual({
              scopes: ["core.note:read"],
            });
          } else {
            expect(outcome.code, label).toBe(1);
            expect(codeOf(outcome.stderr), label).toBe("contract_mismatch");
            expect(outcome.stdout, label).toBe("");
            expect(
              outcome.stderr.includes("may have taken effect"),
              label,
            ).toBe(stage === "PATCH");
          }
        }
      }
    } finally {
      await socket.stop();
    }
  });

  it("holds every bin command to the contract through its private socket", async () => {
    const socket = await PrivateSocket.start();
    const named = ["--version", "1"];
    const paths: Record<string, [string, string[]]> = {
      "items bin list": [
        "GET /trash",
        PRIVATE_SOCKET_TABLE["items bin list"]!(),
      ],
      "items trash": [`DELETE /items/${ID}?version=1`, [ID, ...named]],
      "items restore": [`POST /items/${ID}/restore?version=1`, [ID, ...named]],
      "items purge": [`POST /items/${ID}/purge?version=1`, [ID, ...named]],
      "items bin empty": [
        "POST /trash/empty",
        PRIVATE_SOCKET_TABLE["items bin empty"]!(),
      ],
    };
    try {
      for (const [command, [path, args]] of Object.entries(paths)) {
        for (const contract of [BUILT_FOR, String(builtFor + 1), null]) {
          socket.contract = contract;
          socket.asked = [];
          socket.answer = {};
          const outcome = await marfa([
            "--json",
            "--socket",
            socket.path,
            ...command.split(" "),
            ...args,
          ]);
          expect(socket.asked, command).toEqual([path]);
          if (contract === BUILT_FOR)
            expect(outcome.code, command + outcome.stderr).toBe(0);
          else {
            expect(outcome.code).toBe(1);
            expect(codeOf(outcome.stderr)).toBe("contract_mismatch");
          }
        }
      }
    } finally {
      await socket.stop();
    }
  });

  it("holds every backup command to the contract through its private socket", async () => {
    const socket = await PrivateSocket.start();
    const paths: Record<string, string> = {
      "backups list": "GET /backups",
      "backups run": "POST /backups",
      "backups restore": `POST /backups/${ID}/${BACKUP}/restore`,
      "backups folder adopt": "POST /backups/folder/adopt",
    };
    expect(Object.keys(paths).sort()).toEqual(
      Object.keys(PRIVATE_SOCKET_TABLE)
        .filter((command) => command.startsWith("backups "))
        .sort(),
    );
    try {
      for (const [command, path] of Object.entries(paths)) {
        for (const contract of [BUILT_FOR, String(builtFor + 1), null]) {
          socket.contract = contract;
          socket.asked = [];
          socket.answer = {};
          const outcome = await marfa([
            "--json",
            "--socket",
            socket.path,
            ...command.split(" "),
            ...PRIVATE_SOCKET_TABLE[command]!(),
          ]);
          expect(socket.asked, command).toEqual([path]);
          if (contract === BUILT_FOR)
            expect(outcome.code, command + outcome.stderr).toBe(0);
          else {
            expect(outcome.code).toBe(1);
            expect(codeOf(outcome.stderr)).toBe("contract_mismatch");
          }
        }
      }
    } finally {
      await socket.stop();
    }
  });

  it("holds every owner passkey command to the contract through its private socket", async () => {
    const socket = await PrivateSocket.start();
    const cases = [
      {
        command: "owner passkeys list",
        args: PRIVATE_SOCKET_TABLE["owner passkeys list"]!(),
        path: "GET /owner/passkeys",
        body: { data: [], next_cursor: null },
      },
      {
        command: "owner passkeys rename",
        args: PRIVATE_SOCKET_TABLE["owner passkeys rename"]!(),
        path: `PATCH /owner/passkeys/${ID}`,
        body: { id: ID, name: "Studio", created_at: WHEN, last_used_at: null },
      },
      {
        command: "owner passkeys delete",
        args: PRIVATE_SOCKET_TABLE["owner passkeys delete"]!(),
        path: `DELETE /owner/passkeys/${ID}`,
        body: { ok: true },
      },
      {
        command: "owner passkeys add",
        args: PRIVATE_SOCKET_TABLE["owner passkeys add"]!(),
        path: "GET /owner/passkeys/add-url",
        body: {
          url: "http://localhost/auth/sign-in?prompt=login&return_to=%2Fauth%2Fowner%2Fpasskeys",
        },
      },
    ];
    expect(
      cases
        .filter((row) => Object.hasOwn(PRIVATE_SOCKET_TABLE, row.command))
        .map((row) => row.command)
        .sort(),
    ).toEqual(
      Object.keys(PRIVATE_SOCKET_TABLE)
        .filter((command) => command.startsWith("owner passkeys "))
        .sort(),
    );
    try {
      for (const row of cases) {
        socket.answer = row.body;
        for (const contract of [BUILT_FOR, String(builtFor + 1), null]) {
          socket.contract = contract;
          socket.asked = [];
          const outcome = await marfa([
            "--json",
            "--socket",
            socket.path,
            ...row.command.split(" "),
            ...row.args,
          ]);
          const label = `${row.command} on contract ${String(contract)} (exit ${outcome.code}): ${outcome.stderr}`;
          expect(socket.asked, label).toEqual([row.path]);
          if (contract === BUILT_FOR) {
            expect(outcome.code, label).toBe(0);
            expect(JSON.parse(outcome.stdout), label).toEqual(row.body);
          } else {
            expect(outcome.code, label).toBe(1);
            expect(codeOf(outcome.stderr), label).toBe("contract_mismatch");
            expect(outcome.stdout, label).toBe("");
          }
        }
      }
    } finally {
      await socket.stop();
    }
  });

  it("sends webhook reads and retries through the private socket", async () => {
    const socket = await PrivateSocket.start();
    const cases = [
      { args: ["list"], path: "GET /webhooks" },
      { args: ["get", ID], path: `GET /webhooks/${ID}` },
      { args: ["deliveries", ID], path: `GET /webhooks/${ID}/deliveries` },
      {
        args: ["redeliver", ID, ID],
        path: `POST /webhooks/${ID}/deliveries/${ID}/redeliver`,
      },
    ];
    try {
      for (const row of cases) {
        socket.asked = [];
        socket.answer = { data: [], next_cursor: null };
        const outcome = await marfa([
          "--json",
          "--socket",
          socket.path,
          "webhooks",
          ...row.args,
        ]);
        expect(outcome.code, outcome.stderr).toBe(0);
        expect(socket.asked).toEqual([row.path]);
      }
    } finally {
      await socket.stop();
    }
  });

  it("holds folder inventory to the contract through its private socket", async () => {
    const socket = await PrivateSocket.start();
    const body = { data: [], next_cursor: null };
    socket.answer = body;
    try {
      for (const contract of [BUILT_FOR, String(builtFor + 1), null]) {
        socket.contract = contract;
        socket.asked = [];
        const outcome = await marfa([
          "--json",
          "--socket",
          socket.path,
          "folders",
          "inventory",
          ...PRIVATE_SOCKET_TABLE["folders inventory"]!(),
        ]);
        const label = `folders inventory on contract ${String(contract)}: ${outcome.stderr}`;
        expect(socket.asked, label).toEqual(["GET /folders?limit=1"]);
        if (contract === BUILT_FOR) {
          expect(outcome.code, label).toBe(0);
          expect(JSON.parse(outcome.stdout), label).toEqual(body);
        } else {
          expect(outcome.code, label).toBe(1);
          expect(codeOf(outcome.stderr), label).toBe("contract_mismatch");
          expect(outcome.stdout, label).toBe("");
        }
      }
    } finally {
      await socket.stop();
    }
  });

  it("holds attention to the contract through its private socket", async () => {
    const socket = await PrivateSocket.start();
    const body = { data: [] };
    socket.answer = body;
    try {
      for (const contract of [BUILT_FOR, String(builtFor + 1), null]) {
        socket.contract = contract;
        socket.asked = [];
        const outcome = await marfa([
          "--json",
          "--socket",
          socket.path,
          "attention",
          ...PRIVATE_SOCKET_TABLE.attention!(),
        ]);
        const label = `attention on contract ${String(contract)}: ${outcome.stderr}`;
        expect(socket.asked, label).toEqual(["GET /attention"]);
        if (contract === BUILT_FOR) {
          expect(outcome.code, label).toBe(0);
          expect(JSON.parse(outcome.stdout), label).toEqual({
            ...body,
            this_machine: [],
          });
        } else {
          expect(outcome.code, label).toBe(1);
          expect(codeOf(outcome.stderr), label).toBe("contract_mismatch");
          expect(outcome.stdout, label).toBe("");
        }
      }
    } finally {
      await socket.stop();
    }
  });

  it("holds the clock confirmation to the contract through its private socket", async () => {
    const socket = await PrivateSocket.start();
    const body = { confirmed_at: WHEN };
    socket.answer = body;
    try {
      for (const contract of [BUILT_FOR, String(builtFor + 1), null]) {
        socket.contract = contract;
        socket.asked = [];
        const outcome = await marfa([
          "--json",
          "--socket",
          socket.path,
          "housekeeping",
          "confirm-clock",
          ...PRIVATE_SOCKET_TABLE["housekeeping confirm-clock"]!(),
        ]);
        const label = `housekeeping confirm-clock on contract ${String(contract)}: ${outcome.stderr}`;
        expect(socket.asked, label).toEqual(["POST /clock/confirm"]);
        if (contract === BUILT_FOR) {
          expect(outcome.code, label).toBe(0);
          expect(JSON.parse(outcome.stdout), label).toEqual(body);
        } else {
          expect(outcome.code, label).toBe(1);
          expect(codeOf(outcome.stderr), label).toBe("contract_mismatch");
          expect(outcome.stdout, label).toBe("");
        }
      }
    } finally {
      await socket.stop();
    }
  });

  it("holds profile update to the contract through its private socket", async () => {
    const socket = await PrivateSocket.start();
    const body = {
      id: "owner",
      username: "owner",
      email: "a@cyzr.me",
      name: "Owner",
      created_at: WHEN,
    };
    socket.answer = body;
    try {
      for (const contract of [BUILT_FOR, String(builtFor + 1), null]) {
        socket.contract = contract;
        socket.asked = [];
        const outcome = await marfa([
          "--json",
          "--socket",
          socket.path,
          "profile",
          "update",
          "--username",
          "owner",
          "--name",
          "Owner",
        ]);
        const label = `profile update on contract ${String(contract)}: ${outcome.stderr}`;
        expect(socket.asked, label).toEqual(["PATCH /profile"]);
        if (contract === BUILT_FOR) {
          expect(outcome.code, label).toBe(0);
          expect(JSON.parse(outcome.stdout), label).toEqual(body);
        } else {
          expect(outcome.code, label).toBe(1);
          expect(codeOf(outcome.stderr), label).toBe("contract_mismatch");
          expect(outcome.stdout, label).toBe("");
          expect(outcome.stderr, label).toContain("may have taken effect");
        }
      }
    } finally {
      await socket.stop();
    }
  });

  it("holds profile update to the contract through its ordinary credential", async () => {
    for (const contract of [BUILT_FOR, String(builtFor + 1), null]) {
      server = await ScriptedServer.start();
      server.contract = contract;
      server.answer("PATCH", "/profile", {
        kind: "json",
        status: 200,
        body: { ok: true },
      });
      const outcome = await marfa([
        "--json",
        "--url",
        server.url,
        "--key",
        KEY,
        "profile",
        "update",
        ...invocations["profile update"]!(),
      ]);
      const label = `profile update on contract ${String(contract)}: ${outcome.stderr}`;
      expect(sent(server), label).toEqual(["PATCH /profile"]);
      expect(server.requests[0]?.headers.authorization, label).toBe(
        `Bearer ${KEY}`,
      );
      expect(JSON.parse(server.requests[0]!.body), label).toEqual({
        name: "Profile",
      });
      if (contract === BUILT_FOR) {
        expect(outcome.code, label).toBe(0);
        expect(JSON.parse(outcome.stdout), label).toEqual({ ok: true });
      } else {
        expect(outcome.code, label).toBe(1);
        expect(codeOf(outcome.stderr), label).toBe("contract_mismatch");
        expect(outcome.stdout, label).toBe("");
        expect(outcome.stderr, label).toContain("may have taken effect");
      }
      await server.stop();
      server = undefined;
    }
  });

  it("holds the profile avatar upload to the contract through its ordinary credential", async () => {
    const avatar = fileOf("profile-avatar.png", "avatar bytes");
    for (const contract of [BUILT_FOR, String(builtFor + 1), null]) {
      server = await ScriptedServer.start();
      server.contract = contract;
      server.answer("PUT", "/profile/avatar", {
        kind: "json",
        status: 200,
        body: { ok: true },
      });
      const outcome = await marfa([
        "--json",
        "--url",
        server.url,
        "--key",
        KEY,
        "profile",
        "update",
        "--avatar",
        avatar,
      ]);
      const label = `profile update --avatar on contract ${String(contract)}: ${outcome.stderr}`;
      expect(sent(server), label).toEqual(["PUT /profile/avatar"]);
      expect(server.requests[0]?.headers.authorization, label).toBe(
        `Bearer ${KEY}`,
      );
      expect(server.requests[0]?.body, label).toBe("avatar bytes");
      if (contract === BUILT_FOR) {
        expect(outcome.code, label).toBe(0);
        expect(JSON.parse(outcome.stdout), label).toEqual({ ok: true });
      } else {
        expect(outcome.code, label).toBe(1);
        expect(codeOf(outcome.stderr), label).toBe("contract_mismatch");
        expect(outcome.stdout, label).toBe("");
        expect(outcome.stderr, label).toContain("may have taken effect");
      }
      await server.stop();
      server = undefined;
    }
  });

  it("holds the profile avatar upload to the contract through its private socket", async () => {
    const socket = await PrivateSocket.start();
    const avatar = fileOf("owner-avatar.png", "avatar bytes");
    const body = {
      id: "owner",
      username: "owner",
      email: "a@cyzr.me",
      name: "Owner",
      created_at: WHEN,
    };
    socket.answer = body;
    try {
      for (const contract of [BUILT_FOR, String(builtFor + 1), null]) {
        socket.contract = contract;
        socket.asked = [];
        const outcome = await marfa([
          "--json",
          "--socket",
          socket.path,
          "profile",
          "update",
          "--avatar",
          avatar,
        ]);
        const label = `profile update --avatar on contract ${String(contract)}: ${outcome.stderr}`;
        expect(socket.asked, label).toEqual(["PUT /profile/avatar"]);
        if (contract === BUILT_FOR) {
          expect(outcome.code, label).toBe(0);
          expect(JSON.parse(outcome.stdout), label).toEqual(body);
        } else {
          expect(outcome.code, label).toBe(1);
          expect(codeOf(outcome.stderr), label).toBe("contract_mismatch");
          expect(outcome.stdout, label).toBe("");
          expect(outcome.stderr, label).toContain("may have taken effect");
        }
      }
    } finally {
      await socket.stop();
    }
  });

  it("refuses a content response on another contract from a bound folder push", async () => {
    expect((await table()).some((row) => row.command === "folders push")).toBe(
      true,
    );
    boundFolder = await folderHarness("contract-bound-push");
    expect((await boundFolder.folder.push()).ok).toBe(true);
    const before = boundFolder.server.requests.length;
    boundFolder.server.contract = String(builtFor + 1);
    const outcome = await marfa(
      [
        "--json",
        "--url",
        boundFolder.server.url,
        "--key",
        KEY,
        "folders",
        "push",
        boundFolder.dir,
      ],
      undefined,
      { MARFA_FOLDER_REGISTRY: boundFolder.registry },
    );
    expect(outcome.code, outcome.stderr).toBe(1);
    expect(codeOf(outcome.stderr)).toBe("contract_mismatch");
    expect(outcome.stdout).toBe("");
    expect(boundFolder.server.requests.slice(before).length).toBeGreaterThan(0);
  });

  it("rejects a health receipt on another contract without stopping content or learning its sequence floor", async () => {
    boundFolder = await folderHarness("contract-health-receipt", {
      statusReport: [
        {
          kind: "json",
          status: 200,
          contract: String(builtFor + 1),
          body: {
            accepted: false,
            sequence: 10_000,
            received_at: "2026-01-01T00:00:00.000Z",
          },
        },
        (request) => ({
          kind: "json",
          status: 200,
          body: {
            accepted: true,
            sequence: (JSON.parse(request.body) as { sequence: number })
              .sequence,
            received_at: "2026-01-01T00:00:00.000Z",
          },
        }),
      ],
    });
    expect((await boundFolder.folder.push()).ok).toBe(true);
    const reports = () =>
      boundFolder!.server.requests
        .filter(
          (request) =>
            request.method === "PUT" &&
            request.pathname === `/folders/${boundFolder!.settings.id}/status`,
        )
        .map(
          (request) =>
            JSON.parse(request.body) as {
              sequence: number;
              last_success_at: string | null;
            },
        );
    expect(reports()).toHaveLength(1);
    expect(reports()[0]?.sequence).toBe(1);
    expect(reports()[0]?.last_success_at).not.toBeNull();
    await new Promise((resolve) => setTimeout(resolve, 1100));
    expect((await boundFolder.folder.push()).ok).toBe(true);
    expect(reports()).toHaveLength(2);
    expect(reports()[1]?.sequence).toBe(2);
    expect(reports()[1]?.last_success_at).not.toBeNull();
  });

  it("sends nothing to print the table", async () => {
    server = await everyDoor(String(builtFor + 1));
    const outcome = await marfa(["--json", "--url", server.url, "operations"]);
    expect(outcome.code, outcome.stderr).toBe(0);
    // Witness: it printed the table it was asked for.
    expect(
      (JSON.parse(outcome.stdout) as { data: unknown[] }).data,
    ).not.toHaveLength(0);
    expect(server.requests).toEqual([]);
  });

  it("reads the docs site, which names no contract and is sent no credential", async () => {
    const markdown = "# Files\n\nKeep files.\n\n";
    server = await ScriptedServer.start();
    // The site names no contract on any answer, as the real one does not.
    server.answer("GET", "/api/docs/search", {
      kind: "json",
      status: 200,
      contract: null,
      body: {
        hits: [
          {
            title: "Files",
            url: "https://docs.marfa.so/files",
            snippets: ["Keep files."],
          },
        ],
      },
    });
    server.answer("GET", "/api/docs/topics", {
      kind: "json",
      status: 200,
      contract: null,
      body: {
        pages: [
          {
            title: "Files",
            url: "https://docs.marfa.so/files",
            description: null,
            breadcrumbs: [],
          },
        ],
      },
    });
    server.answer(
      "GET",
      "/files.md",
      {
        kind: "bytes",
        status: 200,
        body: Buffer.from(markdown),
        contentType: "text/markdown; charset=utf-8",
      },
      {
        kind: "bytes",
        status: 200,
        body: Buffer.from(markdown),
        contentType: "text/markdown; charset=utf-8",
      },
    );
    server.answer("GET", "/missing/page.md", {
      kind: "bytes",
      status: 404,
      body: Buffer.from("not found"),
      contentType: "text/plain; charset=utf-8",
    });
    const site = { MARFA_DOCS_URL: server.url };
    // A server's key and address named for the commands that read a Marfa
    // server must change nothing here: the docs site is addressed only by
    // its own variable.
    const elsewhere = {
      ...site,
      MARFA_API_URL: "http://127.0.0.1:1",
      MARFA_API_KEY: KEY,
    };

    const search = await marfa(
      ["--json", "docs", "search", "keep files", "--limit", "3"],
      undefined,
      elsewhere,
    );
    expect(search.code, search.stderr).toBe(0);
    expect(JSON.parse(search.stdout).hits[0].title).toBe("Files");
    const topics = await marfa(
      ["--json", "docs", "topics"],
      undefined,
      elsewhere,
    );
    expect(topics.code, topics.stderr).toBe(0);
    expect(JSON.parse(topics.stdout).pages[0].title).toBe("Files");
    const page = await marfa(["docs", "/docs/files.md"], undefined, elsewhere);
    expect(page.code, page.stderr).toBe(0);
    expect(page.stdout).toBe(markdown);
    const record = await marfa(
      ["--json", "docs", "files"],
      undefined,
      elsewhere,
    );
    expect(record.code, record.stderr).toBe(0);
    expect(JSON.parse(record.stdout)).toEqual({
      path: "files",
      url: `${server.url}/files.md`,
      markdown,
    });

    expect(sent(server)).toEqual([
      "GET /api/docs/search",
      "GET /api/docs/topics",
      "GET /files.md",
      "GET /files.md",
    ]);
    expect(server.requests[0]?.query.get("q")).toBe("keep files");
    expect(server.requests[0]?.query.get("limit")).toBe("3");
    expect(server.requests[1]?.query.size).toBe(0);
    for (const request of server.requests) {
      expect(request.headers.authorization).toBeUndefined();
    }

    const missing = await marfa(
      ["--json", "docs", "missing/page"],
      undefined,
      site,
    );
    expect(missing.code, missing.stderr).toBe(1);
    expect(missing.stdout).toBe("");
    const envelope = refusal(missing.stderr);
    expect(envelope.error.code).toBe("docs_page_not_found");
    expect(envelope.exit).toBe(1);
    expect(server.unmatchedRequests).toEqual([]);

    // Nothing listens on port 1.
    const down = await marfa(["--json", "docs", "topics"], undefined, {
      MARFA_DOCS_URL: "http://127.0.0.1:1",
    });
    expect(down.code, down.stderr).toBe(3);
    expect(down.stdout).toBe("");
    expect(refusal(down.stderr).error.code).toBe("docs_unreachable");
  });

  const markdownPage = (body: string | Buffer, status = 200): Answer => ({
    kind: "bytes",
    status,
    body: Buffer.from(body),
    contentType: "text/markdown; charset=utf-8",
  });

  const docs = (site: string, args: string[]) =>
    marfa(["--json", "docs", ...args], undefined, {
      MARFA_DOCS_URL: site,
      MARFA_API_URL: "http://127.0.0.1:1",
      MARFA_API_KEY: KEY,
    });

  it("names the page a docs site does not hold, and the site that answers with a fault", async () => {
    server = await ScriptedServer.start();
    server.answer("GET", "/missing/page.md", markdownPage("not found", 404));
    for (const status of [500, 503, 403]) {
      server.answer(
        "GET",
        `/faulty-${String(status)}.md`,
        markdownPage("no", status),
      );
    }
    const missing = await docs(server.url, ["missing/page"]);
    expect(missing.code, missing.stderr).toBe(1);
    expect(refusal(missing.stderr).error.code).toBe("docs_page_not_found");
    expect(missing.stderr).toContain("missing/page");
    for (const status of [500, 503, 403]) {
      const faulty = await docs(server.url, [`faulty-${String(status)}`]);
      expect(faulty.code, `${String(status)}: ${faulty.stderr}`).toBe(3);
      expect(faulty.stdout).toBe("");
      expect(refusal(faulty.stderr).error.code).toBe("docs_unreachable");
      expect(faulty.stderr).toContain(server.url);
    }
  });

  it("helps a docs search that finds nothing, and reads one section of a page", async () => {
    server = await ScriptedServer.start();
    const noHits = {
      kind: "json",
      status: 200,
      contract: null,
      body: { hits: [] },
    } as const;
    // Consumed in order: the plain miss, the miss under --json, the miss
    // when the site cannot list its pages.
    server.answer("GET", "/api/docs/search", noHits, noHits, noHits);
    server.answer(
      "GET",
      "/api/docs/topics",
      {
        kind: "json",
        status: 200,
        contract: null,
        body: {
          pages: [
            {
              title: "Restore an archive",
              url: "https://docs.marfa.so/run/export-and-restore",
              description: null,
              breadcrumbs: [],
            },
            {
              title: "Webhooks",
              url: "https://docs.marfa.so/webhooks",
              description: null,
              breadcrumbs: [],
            },
          ],
        },
      },
      markdownPage("down", 503),
    );
    const page =
      "# Files\n\nKeep files.\n\n## Folders\n\nIn a folder.\n\n### Rules\n\nOne.\n\n## Backup\n\nCopy.\n";
    server.answer("GET", "/files.md", markdownPage(page), markdownPage(page));

    const miss = await marfa(["docs", "search", "archive"], undefined, {
      MARFA_DOCS_URL: server.url,
    });
    expect(miss.code, miss.stderr).toBe(0);
    expect(miss.stdout).toBe(
      'no docs page matches "archive"\nThe closest pages by title:\n  Restore an archive  /run/export-and-restore\n`marfa docs topics` lists every page.\n',
    );
    const json = await docs(server.url, ["search", "archive"]);
    expect(json.code, json.stderr).toBe(0);
    expect(JSON.parse(json.stdout)).toEqual({ hits: [] });
    expect(sent(server)).toEqual([
      "GET /api/docs/search",
      "GET /api/docs/topics",
      "GET /api/docs/search",
    ]);
    const unlisted = await marfa(["docs", "search", "archive"], undefined, {
      MARFA_DOCS_URL: server.url,
    });
    expect(unlisted.code, unlisted.stderr).toBe(0);
    expect(unlisted.stdout).toBe(
      'no docs page matches "archive"\n`marfa docs topics` lists every page.\n',
    );

    const section = await marfa(
      ["docs", "files", "--section", "folders"],
      undefined,
      { MARFA_DOCS_URL: server.url },
    );
    expect(section.code, section.stderr).toBe(0);
    expect(section.stdout).toBe(
      "## Folders\n\nIn a folder.\n\n### Rules\n\nOne.\n",
    );
    const absent = await docs(server.url, ["files", "--section", "nowhere"]);
    expect(absent.code, absent.stderr).toBe(1);
    expect(absent.stdout).toBe("");
    const envelope = refusal(absent.stderr);
    expect(envelope.error.code).toBe("docs_section_not_found");
    expect(envelope.error.message).toContain("files");
    for (const heading of ["Files", "  Folders", "    Rules", "  Backup"]) {
      expect(envelope.error.message).toContain(heading);
    }
    expect(server.unmatchedRequests).toEqual([]);
  });

  it("writes no escape character to a stream that is not a terminal, with NO_COLOR set, or under --json", async () => {
    const nowhere = "http://127.0.0.1:1";
    const runs: Array<[string, string[], Record<string, string>]> = [
      ["help", ["--help"], {}],
      ["a command's help", ["server", "install", "--help"], {}],
      ["a usage error", ["--no-such-option"], {}],
      [
        "a refusal",
        ["server", "status", "--dir", "/marfa-no-install-here"],
        {},
      ],
      [
        "a refusal under --json",
        ["--json", "server", "status", "--dir", "/marfa-no-install-here"],
        {},
      ],
      ["no color asked for", ["--help"], { NO_COLOR: "1" }],
      ["a dumb terminal", ["whoami", "--url", nowhere], { TERM: "dumb" }],
    ];
    for (const [name, args, env] of runs) {
      const ran = await marfa(args, undefined, env);
      expect(`${ran.stdout}${ran.stderr}`, name).not.toBe("");
      expect(ran.stdout, name).not.toContain("\u001b");
      expect(ran.stderr, name).not.toContain("\u001b");
    }
  });

  it("exits 3 with decoding for a docs search or topics answer that is not the JSON read, printing none of it", async () => {
    server = await ScriptedServer.start();
    // Consumed in order: a body that is not the shape read, then entries
    // without the title or the address each carries.
    server.answer(
      "GET",
      "/api/docs/search",
      {
        kind: "json",
        status: 200,
        contract: null,
        body: { hits: "catch-all" },
      },
      {
        kind: "json",
        status: 200,
        contract: null,
        body: { hits: [{ url: "https://docs.marfa.so/untitled" }] },
      },
    );
    server.answer(
      "GET",
      "/api/docs/topics",
      {
        kind: "bytes",
        status: 200,
        body: Buffer.from("<html>catch-all</html>"),
        contentType: "application/json",
      },
      {
        kind: "json",
        status: 200,
        contract: null,
        body: { pages: [{ title: "Nowhere" }] },
      },
    );
    for (const args of [
      ["search", "files"],
      ["topics"],
      ["search", "files"],
      ["topics"],
    ]) {
      const outcome = await docs(server.url, args);
      expect(outcome.code, outcome.stderr).toBe(3);
      expect(outcome.stdout).toBe("");
      expect(refusal(outcome.stderr).error.code).toBe("decoding");
      expect(outcome.stderr).not.toContain("<html>");
    }
    expect(sent(server)).toEqual([
      "GET /api/docs/search",
      "GET /api/docs/topics",
      "GET /api/docs/search",
      "GET /api/docs/topics",
    ]);
  });

  it("exits 3 with decoding for a docs page served as HTML, printing none of it", async () => {
    server = await ScriptedServer.start();
    // Consumed in order: the catch-all page first, then the Markdown.
    server.answer(
      "GET",
      "/files.md",
      {
        kind: "bytes",
        status: 200,
        body: Buffer.from("<html>catch-all</html>"),
        contentType: "text/html; charset=utf-8",
      },
      markdownPage("# Files\n"),
    );
    const outcome = await docs(server.url, ["files"]);
    expect(outcome.code, outcome.stderr).toBe(3);
    expect(outcome.stdout).toBe("");
    expect(refusal(outcome.stderr).error.code).toBe("decoding");
    expect(outcome.stderr).not.toContain("<html>");
    // The witness: the same page served as Markdown is printed.
    const served = await docs(server.url, ["files"]);
    expect(served.code, served.stderr).toBe(0);
    expect(JSON.parse(served.stdout).markdown).toBe("# Files\n");
  });

  async function redirecting(hops: number): Promise<ScriptedServer> {
    const started = await ScriptedServer.start();
    started.answer("GET", /^\/r\d+\.md$/, (request) => {
      const at = Number(/\/r(\d+)\.md/.exec(request.pathname)?.[1]);
      return at < hops
        ? {
            kind: "json",
            status: 302,
            contract: null,
            body: {},
            headers: { location: `/r${String(at + 1)}.md` },
          }
        : markdownPage("# Moved\n");
    });
    return started;
  }

  it("follows up to five redirects in a row from the docs site, and exits 3 with docs_unreachable past that", async () => {
    server = await redirecting(5);
    const five = await docs(server.url, ["r0"]);
    expect(five.code, five.stderr).toBe(0);
    expect(JSON.parse(five.stdout).markdown).toBe("# Moved\n");
    expect(sent(server)).toHaveLength(6);
    await server.stop();

    server = await redirecting(6);
    const six = await docs(server.url, ["r0"]);
    expect(six.code, six.stderr).toBe(3);
    expect(six.stdout).toBe("");
    expect(refusal(six.stderr).error.code).toBe("docs_unreachable");
    expect(sent(server)).toHaveLength(6);
  });

  it("reports the address a docs page was asked for, not the one a redirect led to", async () => {
    server = await redirecting(2);
    const outcome = await docs(server.url, ["r0"]);
    expect(outcome.code, outcome.stderr).toBe(0);
    expect(JSON.parse(outcome.stdout).url).toBe(`${server.url}/r0.md`);
    expect(sent(server)).toEqual(["GET /r0.md", "GET /r1.md", "GET /r2.md"]);
  });

  it("refuses --url, --key and --profile on docs with usage, sending nothing", async () => {
    server = await ScriptedServer.start();
    for (const flags of [
      ["--url", server.url],
      ["--key", KEY],
      ["--profile", "demo"],
    ]) {
      for (const command of [["topics"], ["search", "files"], ["files"]]) {
        const outcome = await marfa(
          [...flags, "--json", "docs", ...command],
          undefined,
          { MARFA_DOCS_URL: server.url },
        );
        expect(outcome.code, outcome.stderr).toBe(2);
        expect(outcome.stdout).toBe("");
        expect(refusal(outcome.stderr).error.code).toBe("usage");
      }
    }
    expect(server.requests).toEqual([]);
  });

  it("refuses a docs page path it does not accept with invalid, sending nothing", async () => {
    server = await ScriptedServer.start();
    for (const named of ["../outside", "a b", "a//b", "a%2fb", "/", ""]) {
      const outcome = await docs(server.url, [named]);
      expect(outcome.code, `${named}: ${outcome.stderr}`).toBe(1);
      expect(outcome.stdout).toBe("");
      expect(refusal(outcome.stderr).error.code).toBe("invalid");
    }
    expect(server.requests).toEqual([]);
  });

  it("refuses a docs address that is not http or https with invalid, sending nothing", async () => {
    server = await ScriptedServer.start();
    const host = server.url.replace("http://", "");
    for (const address of [
      "not a url",
      `ftp://${host}`,
      host,
      `${server.url}/?q=1`,
      `${server.url}#top`,
    ]) {
      const outcome = await docs(address, ["files"]);
      expect(outcome.code, `${address}: ${outcome.stderr}`).toBe(1);
      expect(outcome.stdout).toBe("");
      expect(refusal(outcome.stderr).error.code).toBe("invalid");
    }
    expect(server.requests).toEqual([]);
  });

  it("exits 3 with decoding for a docs answer larger than the command reads", async () => {
    const limit = 10 * 1024 * 1024;
    server = await ScriptedServer.start();
    server.answer("GET", "/big.md", markdownPage(Buffer.alloc(limit + 1, "a")));
    server.answer("GET", "/exact.md", markdownPage(Buffer.alloc(limit, "a")));
    const big = await docs(server.url, ["big"]);
    expect(big.code, big.stderr.slice(0, 300)).toBe(3);
    expect(big.stdout).toBe("");
    expect(refusal(big.stderr).error.code).toBe("decoding");
    // The witness: a body of exactly the limit is read.
    const exact = await docs(server.url, ["exact"]);
    expect(exact.code, exact.stderr.slice(0, 300)).toBe(0);
    expect(JSON.parse(exact.stdout).markdown).toHaveLength(limit);
  });

  it("exits 3 with decoding for a docs page that is not UTF-8", async () => {
    server = await ScriptedServer.start();
    server.answer(
      "GET",
      "/files.md",
      markdownPage(Buffer.from([0xff, 0xfe, 0xfd])),
    );
    const outcome = await docs(server.url, ["files"]);
    expect(outcome.code, outcome.stderr).toBe(3);
    expect(outcome.stdout).toBe("");
    expect(refusal(outcome.stderr).error.code).toBe("decoding");
  });

  it("reads one docs page however it is named: with a slash, under docs/, with .md, or by its address", async () => {
    server = await ScriptedServer.start();
    server.answer("GET", "/files.md", markdownPage("# Files\n"));
    for (const named of [
      "files",
      "/files",
      "files/",
      "files.md",
      "docs/files",
      "/docs/files.md",
      "files#a-heading",
      "files?from=search",
      "https://docs.marfa.so/files",
      "https://docs.marfa.so/docs/files.md",
      "http://docs.marfa.so/files",
    ]) {
      const outcome = await docs(server.url, [named]);
      expect(outcome.code, `${named}: ${outcome.stderr}`).toBe(0);
      expect(JSON.parse(outcome.stdout).path).toBe("files");
    }
    expect(new Set(sent(server))).toEqual(new Set(["GET /files.md"]));
    expect(sent(server)).toHaveLength(11);
  });

  it("posts redelivery with encoded ids and no body", async () => {
    server = await ScriptedServer.start();
    server.answer(
      "POST",
      "/webhooks/webhook%20id/deliveries/delivery%2Fid/redeliver",
      {
        kind: "json",
        status: 202,
        body: { id: "delivery/id", status: "pending" },
      },
    );
    const outcome = await marfa([
      "--json",
      "--url",
      server.url,
      "--key",
      KEY,
      "webhooks",
      "redeliver",
      "webhook id",
      "delivery/id",
    ]);
    expect(outcome.code, outcome.stderr).toBe(0);
    expect(JSON.parse(outcome.stdout)).toMatchObject({
      id: "delivery/id",
      status: "pending",
    });
    expect(server.requests).toHaveLength(1);
    expect(server.requests[0]).toMatchObject({
      method: "POST",
      target: "/webhooks/webhook%20id/deliveries/delivery%2Fid/redeliver",
      body: "",
    });
    expect(server.requests[0]?.headers.authorization).toBe(`Bearer ${KEY}`);
  });

  it("replaces a webhook's secret with an encoded id, naming a secret only when given one", async () => {
    const path = "/webhooks/webhook%20id/secret";
    for (const [flags, body] of [
      [[], {}],
      [["--secret", "s".repeat(32)], { secret: "s".repeat(32) }],
    ] as const) {
      server = await ScriptedServer.start();
      server.answer("POST", path, {
        kind: "json",
        status: 200,
        body: { id: "webhook id", url: "https://example.com", secret: "new" },
      });
      const outcome = await marfa([
        "--json",
        "--url",
        server.url,
        "--key",
        KEY,
        "webhooks",
        "replace-secret",
        "webhook id",
        ...flags,
      ]);
      expect(outcome.code, outcome.stderr).toBe(0);
      expect(JSON.parse(outcome.stdout)).toMatchObject({ secret: "new" });
      const posted = server.requests.filter((sent) => sent.method === "POST");
      expect(posted.map((sent) => sent.target)).toEqual([path]);
      expect(JSON.parse(posted[0]!.body)).toEqual(body);
      await server.stop();
      server = undefined;
    }
  });

  const json = (body: Record<string, unknown>): Answer => ({
    kind: "json",
    status: 200,
    body,
  });

  /** What the command sends to `path`, against a server that answers `read` to a GET of it. */
  async function sentTo(path: string, read: Answer, args: string[]) {
    server = await ScriptedServer.start();
    server.answer("GET", path, read);
    for (const method of ["PUT", "PATCH", "DELETE"]) {
      server.answer(method, path, json({ id: "x", ok: true }));
    }
    const outcome = await marfa([
      "--json",
      "--url",
      server.url,
      "--key",
      KEY,
      ...args,
    ]);
    expect(outcome.code, outcome.stderr).toBe(0);
    const sent = server.requests.filter((one) => one.pathname === path);
    await server.stop();
    server = undefined;
    return sent;
  }

  it("reads a type's revision before replacing it or removing it, and sends one it is given without reading", async () => {
    const body = (extra: Record<string, unknown> = {}) =>
      JSON.stringify({ id: "user.t", fields: {}, ...extra });
    const replace = ["types", "replace", "user.t", "--body"];
    for (const [args, methods, revision] of [
      [[...replace, body()], ["GET", "PUT"], "read"],
      [[...replace, body({ revision: "written" })], ["PUT"], "written"],
      [
        [...replace, body({ revision: "written" }), "--revision", "flagged"],
        ["PUT"],
        "flagged",
      ],
      [["types", "delete", "user.t"], ["GET", "DELETE"], "read"],
      [
        ["types", "delete", "user.t", "--revision", "flagged"],
        ["DELETE"],
        "flagged",
      ],
    ] as const) {
      const sent = await sentTo(
        "/types/user.t",
        json({ id: "user.t", revision: "read" }),
        [...args],
      );
      const label = args.join(" ");
      expect(
        sent.map((one) => one.method),
        label,
      ).toEqual(methods);
      const write = sent.at(-1)!;
      expect(
        write.method === "PUT"
          ? (JSON.parse(write.body) as { revision?: string }).revision
          : write.query.get("revision"),
        label,
      ).toBe(revision);
    }
  });

  it("sends the write with no revision for a type that does not read or is not there", async () => {
    for (const unread of [
      refused(409, "type_chain_unresolvable", "the definition does not read"),
      refused(404, "type_not_found", "no such type"),
    ]) {
      const replaced = await sentTo("/types/user.t", unread, [
        "types",
        "replace",
        "user.t",
        "--body",
        '{"id":"user.t","fields":{}}',
      ]);
      expect(replaced.map((one) => one.method)).toEqual(["GET", "PUT"]);
      expect(JSON.parse(replaced[1]!.body)).not.toHaveProperty("revision");
      const removed = await sentTo("/types/user.t", unread, [
        "types",
        "delete",
        "user.t",
      ]);
      expect(removed.map((one) => one.method)).toEqual(["GET", "DELETE"]);
      expect(removed[1]!.query.has("revision")).toBe(false);
    }
  });

  it("reads a webhook's version before changing it, and sends one it is given without reading", async () => {
    const update = ["webhooks", "update", "w", "--inactive"];
    for (const [args, methods, version] of [
      [update, ["GET", "PATCH"], 4],
      [[...update, "--version", "2"], ["PATCH"], 2],
    ] as const) {
      const sent = await sentTo(
        "/webhooks/w",
        json({ id: "w", url: "https://example.com", version: 4 }),
        [...args],
      );
      expect(sent.map((one) => one.method)).toEqual(methods);
      expect(JSON.parse(sent.at(-1)!.body)).toEqual({
        active: false,
        version,
      });
    }
  });

  it("names each setting a confirmed move left as it was", async () => {
    server = await ScriptedServer.start();
    server.answer("POST", "/types/user.t/move", {
      kind: "json",
      status: 202,
      body: {
        id: "job",
        action: "type_move",
        status: "completed",
        matched: 1,
        succeeded: 1,
        result: {
          settings_rewritten: true,
          settings: [],
          settings_left: [
            { kind: "view", id: "left-view", field: "query.types" },
            { kind: "webhook", id: "left-hook", field: "type_filter" },
          ],
        },
      },
    });
    const outcome = await marfa([
      "--url",
      server.url,
      "--key",
      KEY,
      "types",
      "move",
      "user.t",
      "user.u",
      "--confirm",
      "seen",
    ]);
    expect(outcome.code, outcome.stderr).toBe(0);
    expect(outcome.stdout).toContain("view left-view query.types");
    expect(outcome.stdout).toContain("webhook left-hook type_filter");
    const posted = server.requests.filter((one) => one.method === "POST");
    expect(JSON.parse(posted[0]!.body)).toEqual({
      to: "user.u",
      confirm: "seen",
    });
  });

  it("says why a confirmed move left a setting its dry run showed, and exits with an error", async () => {
    server = await ScriptedServer.start();
    server.answer("POST", "/types/user.t/move", {
      kind: "json",
      status: 202,
      body: {
        id: "job",
        action: "type_move",
        status: "completed",
        matched: 1,
        succeeded: 1,
        result: {
          settings_rewritten: true,
          settings: [],
          settings_left: [
            {
              kind: "folder",
              id: "refused-folder",
              field: "query.types",
              error: {
                code: "validation_error",
                message: "refused by its own rules",
                details: { errors: [{ path: "/defaults/type" }] },
              },
            },
          ],
        },
      },
    });
    const outcome = await marfa([
      "--url",
      server.url,
      "--key",
      KEY,
      "types",
      "move",
      "user.t",
      "user.u",
      "--confirm",
      "seen",
    ]);
    expect(outcome.code, outcome.stdout).not.toBe(0);
    expect(outcome.stdout).toContain(
      "folder refused-folder query.types, validation_error: refused by its own rules (at /defaults/type)",
    );
    expect(outcome.stderr).toContain(
      "1 setting the dry run showed couldn't be changed",
    );
  });

  it("sends no mint to a server whose root names another contract, or none", async () => {
    // The root's header decides, whatever its body says, so the only
    // request is the root's; the witness is the same mint sent on to a
    // root on the built-for contract.
    const mints: Record<string, string[]> = {
      "keys create": invocations["keys create"]?.() ?? [],
      "webhooks create": invocations["webhooks create"]?.() ?? [],
      "webhooks replace-secret":
        invocations["webhooks replace-secret"]?.() ?? [],
    };
    for (const [command, argv] of Object.entries(mints)) {
      for (const header of [String(builtFor + 1), null, BUILT_FOR]) {
        server = await everyDoor(BUILT_FOR, header);
        const outcome = await marfa([
          "--json",
          "--url",
          server.url,
          "--key",
          KEY,
          ...command.split(" "),
          ...argv,
        ]);
        const label = `${command} under a root naming ${String(header)}: ${outcome.stderr.slice(0, 300)}`;
        if (header === BUILT_FOR) {
          expect(sent(server).length, label).toBeGreaterThan(1);
        } else {
          expect(outcome.code, label).toBe(1);
          expect(codeOf(outcome.stderr), label).toBe("contract_mismatch");
          expect(sent(server), label).toEqual(["GET /"]);
        }
        await server.stop();
        server = undefined;
      }
    }
  });

  it("drives every command the binary has, or says why not", async () => {
    const tree = await commandTree();
    // Witness: the tree is read, and reaches below the roots.
    expect(tree).toContain("items create");
    expect(tree).toContain("setup claim");
    expect(tree).not.toContain("keys bootstrap");
    const driven = new Set([
      ...(await table()).map((row) => row.command),
      ...Object.keys(beyondTheTable),
      ...Object.keys(refusedOnly),
      ...Object.keys(NOT_DRIVEN),
    ]);
    const accounted = (command: string) =>
      driven.has(command) ||
      GROUPS.some((group) => command.startsWith(`${group} `));
    const unaccounted = tree.filter(
      (command) =>
        !accounted(command) &&
        !THROUGH_THE_CORE.includes(command.split(" ")[0] ?? ""),
    );
    expect(unaccounted).toEqual([]);
  });

  it("refuses contract_mismatch from every command but status and whoami", async () => {
    const served = String(builtFor + 1);
    const rows = [
      ...(await driven()),
      ...Object.keys(refusedOnly).map((command) => ({ command })),
    ];
    for (const row of rows) {
      if (row.command === DESCRIBES) continue;
      server = await everyDoor(served);
      const argv =
        (
          invocations[row.command] ??
          beyondTheTable[row.command] ??
          refusedOnly[row.command]
        )?.() ?? [];
      const outcome = await marfa(
        [
          "--json",
          "--url",
          server.url,
          "--key",
          KEY,
          ...row.command.split(" "),
          ...argv,
        ],
        stdinFor[row.command],
      );
      const label = `marfa ${row.command} ${argv.join(" ")}: ${outcome.stderr.slice(0, 300)}`;
      expect.soft(outcome.code, label).toBe(1);
      expect.soft(codeOf(outcome.stderr), label).toBe("contract_mismatch");
      // Silence is asserted for every command; its witness is the case
      // below, which holds every table command but
      // `login` (`SILENT_HERE`) and the refusal-only ones to printing.
      if (row.command !== "login") {
        expect.soft(outcome.stdout, label).toBe("");
      }
      // It reached the server: a refusal made before sending anything would
      // say nothing about the answer.
      expect.soft(server.requests.length, label).toBeGreaterThan(0);
      await server.stop();
      server = undefined;
    }
  });

  it("reads every door on its own contract, so the refusal above is the contract's", async () => {
    // The witness: the same invocations against the same answers, on the
    // contract the binary was built for, are not refused for the contract.
    const printed: string[] = [];
    const rows = await driven();
    for (const row of rows) {
      if (row.command === DESCRIBES) continue;
      server = await everyDoor(BUILT_FOR);
      const argv =
        (invocations[row.command] ?? beyondTheTable[row.command])?.() ?? [];
      const outcome = await marfa(
        [
          "--json",
          "--url",
          server.url,
          "--key",
          KEY,
          ...row.command.split(" "),
          ...argv,
        ],
        stdinFor[row.command],
      );
      const label = `marfa ${row.command} ${argv.join(" ")}: ${outcome.stderr.slice(0, 300)}`;
      if (outcome.code !== 0) {
        expect
          .soft(codeOf(outcome.stderr), label)
          .not.toBe("contract_mismatch");
      }
      expect.soft(server.requests.length, label).toBeGreaterThan(0);
      for (const request of server.requests) {
        expect
          .soft(
            request.headers["x-marfa-contract"],
            `${label}: ${request.method} ${request.pathname}`,
          )
          .toBe(readsDescription(request) ? undefined : BUILT_FOR);
      }
      if (outcome.stdout !== "") printed.push(row.command);
      await server.stop();
      server = undefined;
    }
    // The refusal above asserts each command printed nothing, which says
    // something only of a command that prints when it is not refused.
    expect(printed.sort()).toEqual(
      rows
        .map((row) => row.command)
        .filter(
          (command) => command !== DESCRIBES && !SILENT_HERE.includes(command),
        )
        .sort(),
    );
  });
});

describe("a server that has added to its answers", () => {
  const added = { added_member: { kind: "new", nested: [1, 2] } };

  it("lists items from a page and an item that carry a member the CLI does not know, as it lists them without", async () => {
    const page = (extra: Record<string, unknown>) => ({
      data: [{ ...wireItem({ id: "n1" }), ...extra }],
      next_cursor: null,
      ...extra,
    });
    const listed = async (extra: Record<string, unknown>) => {
      server = await ScriptedServer.start();
      server.copyAnswer("GET", "/items", {
        kind: "json",
        status: 200,
        body: page(extra),
      });
      const outcome = await listItems(server.url);
      await server.stop();
      server = undefined;
      return outcome;
    };
    // The witness: the page without the member is listed.
    const plain = await listed({});
    expect(plain.code, plain.stderr).toBe(0);
    const extended = await listed(added);
    expect(extended.code, extended.stderr).toBe(0);
    const rows = (text: string) =>
      (JSON.parse(text) as { data: { id: string }[] }).data.map(
        (row) => row.id,
      );
    expect(rows(extended.stdout)).toEqual(rows(plain.stdout));
  });

  it("reads the root of a server that names a member and a feature it does not know", async () => {
    server = await ScriptedServer.start();
    const root = answers.root(builtFor);
    if (root.kind !== "json") throw new Error("the root is JSON");
    const body = root.body as Record<string, unknown>;
    server.copyAnswer(
      "GET",
      "/",
      naming(
        {
          ...root,
          body: {
            ...body,
            ...added,
            features: [...(body.features as string[]), "a-feature-not-yet"],
          },
        },
        BUILT_FOR,
      ),
    );
    server.copyAnswer("GET", "/health", {
      kind: "json",
      status: 200,
      body: { status: "ok", ...added },
    });
    const outcome = await marfa(["--json", "--url", server.url, "status"]);
    expect(outcome.code, outcome.stderr).toBe(0);
    expect(JSON.parse(outcome.stdout)).toMatchObject({
      health: { status: "ok" },
    });
  });

  it("applies an item event that carries a member it does not know, and skips an event of a type it does not know", async () => {
    harness = await startHarness("contract-added");
    const { server: scripted, device } = harness;
    scriptHydration(scripted, { head: "10" });
    const known = copyItemEvent("11", "item.created", {
      ...wireItem({ id: "n2" }),
      ...added,
    });
    const knownFrame = {
      ...known,
      data: { ...(known.data as Record<string, unknown>), ...added },
    };
    scripted.copyAnswer(
      "GET",
      "/events",
      copyReplay("13", [
        knownFrame,
        copyItemEvent("12", "item.not_yet_invented", wireItem({ id: "n9" })),
        copyItemEvent("13", "item.created", wireItem({ id: "n3" })),
      ]),
    );
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    const caught = await device.catchUp();
    expect(caught.ok, JSON.stringify(caught)).toBe(true);
    expect((await device.get("n2")).ok, "the item with a new member").toBe(
      true,
    );
    expect(
      (await device.get("n9")).ok,
      "an event of a type no device knows was applied",
    ).toBe(false);
    expect(
      (await device.get("n3")).ok,
      "an event after the one it did not know",
    ).toBe(true);
    const status = await device.status();
    expect(status.ok && status.value.event_cursor).toBe("13");
  });
});

describe("the contract the working copy was built for", () => {
  const other = String(builtFor + 1);

  it.each([
    ["its own", BUILT_FOR],
    ["another", other],
    ["none", null],
  ] as const)(
    "refuses a redirect a hydration is answered with, naming %s contract, without following it",
    async (_named, contract) => {
      harness = await startHarness(`contract-redirect-${String(contract)}`);
      const { server: scripted, device } = harness;
      scripted.copyAnswer("GET", "/events", {
        kind: "json",
        status: 307,
        body: {},
        contract,
        headers: { Location: "/elsewhere" },
      });
      const refused = await device.hydrate(["core.note"], "library");
      expect(refused.ok, "a hydration followed a redirect").toBe(false);
      if (!refused.ok) {
        expect(refused.refusal.code).toBe("redirect");
        expect(refused.refusal.raw).toContain("/elsewhere");
      }
      expect(
        scripted.requests.map((request) => request.pathname),
        "the redirect was followed",
      ).toEqual(["/", "/events"]);
      const status = await device.status();
      expect(status.ok && status.value.hydration).toBe("never");
    },
  );

  it("names its contract on every request but a read of the root, a write, a read and a stream among them", async () => {
    harness = await hydratedHarness("contract-sent");
    const { server: scripted, device } = harness;
    scripted.copyAnswer(
      "GET",
      "/events",
      copyReplay("11", [
        copyItemEvent("11", "item.created", wireItem({ id: "n2" })),
      ]),
    );
    expect((await device.catchUp()).ok).toBe(true);
    const queued = await device.create({
      type: "core.note",
      properties: { title: "named", body: "named" },
    });
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    const id = queued.value.item_id ?? "";
    scriptWrites(scripted, {
      read: [answers.updated(wireItem({ id }))],
      create: [answers.created(wireItem({ id }))],
    });
    scripted.copyAnswer("GET", "/", naming(answers.root(builtFor), BUILT_FOR));
    expect((await device.drain()).ok).toBe(true);

    const pinned = wireItem({ id: "pinned", type: "core.bookmark" });
    scripted.copyAnswer("GET", "/items/pinned", answers.updated(pinned));
    scripted.copyAnswer(
      "POST",
      "/items/bulk-get",
      bulkGetOf([certifiedRead(answers.updated(pinned))], {
        withReach: true,
        hidden: false,
      }),
    );
    expect((await device.pin("pinned")).ok).toBe(true);
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);

    // The witness: the run made a read, a write, a stream, a bulk read and a
    // read of the root, so the loop below holds each kind to the rule.
    const made = sent(scripted);
    expect(made).toContain("POST /items");
    expect(made).toContain("POST /items/bulk-get");
    expect(made).toContain("GET /events");
    expect(made).toContain("GET /");
    for (const request of scripted.requests) {
      expect(
        request.headers["x-marfa-contract"],
        `${request.method} ${request.pathname}`,
      ).toBe(readsDescription(request) ? undefined : BUILT_FOR);
    }
  });

  it("refuses a hydration from a server on another contract, holding nothing", async () => {
    harness = await startHarness("contract-hydrate");
    const { server: scripted, device } = harness;
    scriptHydration(scripted, {
      head: "10",
      items: { "core.note": [{ item: { id: "n1" } }] },
    });
    scripted.contract = other;
    const refused = await device.hydrate(["core.note"], "library");
    expect(
      refused.ok,
      "a copy hydrated from a server on another contract",
    ).toBe(false);
    if (!refused.ok) {
      expect(refused.refusal.code).toBe("contract_mismatch");
      expect(refused.refusal.raw).toContain(`contract ${other}`);
      expect(refused.refusal.raw).toContain(`contract ${String(builtFor)}`);
    }
    expect(
      sent(scripted),
      "the device asked for more after an answer that named another contract",
    ).toEqual(["GET /"]);
    const status = await device.status();
    expect(status.ok && status.value.hydration).toBe("never");

    // The witness: the same script on the core's own contract hydrates, and
    // the item is held.
    scripted.contract = String(builtFor);
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    expect((await device.get("n1")).ok).toBe(true);
  });

  it("refuses a catch-up from a server on another contract", async () => {
    harness = await startHarness("contract-catch-up");
    const { server: scripted, device } = harness;
    scriptHydration(scripted, { head: "10" });
    scripted.copyAnswer(
      "GET",
      "/events",
      copyReplay("11", [
        copyItemEvent("11", "item.created", wireItem({ id: "n2" })),
      ]),
    );
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);

    scripted.contract = other;
    const refused = await device.catchUp();
    expect(refused.ok).toBe(false);
    if (!refused.ok) expect(refused.refusal.code).toBe("contract_mismatch");
    expect(
      (await device.get("n2")).ok,
      "an event from a stream on another contract reached the copy",
    ).toBe(false);
    const status = await device.status();
    expect(status.ok && status.value.event_cursor).toBe("10");

    // The witness: the same stream on the core's own contract is applied.
    scripted.contract = String(builtFor);
    expect((await device.catchUp()).ok).toBe(true);
    expect((await device.get("n2")).ok).toBe(true);
  });

  it("ends a held stream on another contract rather than asking again", async () => {
    harness = await startHarness("contract-follow");
    const { server: scripted, device } = harness;
    scriptHydration(scripted, { head: "10" });
    scripted.copyAnswer(
      "GET",
      "/events",
      copyReplay("11", [
        copyItemEvent("11", "item.created", wireItem({ id: "n2" })),
      ]),
    );
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);

    const asked = scripted.requests.length;
    scripted.contract = other;
    const refused = await device.follow(10);
    expect(
      refused.ok,
      "a follow went on asking a server on another contract until its time was up",
    ).toBe(false);
    if (!refused.ok) expect(refused.refusal.code).toBe("contract_mismatch");
    expect(
      scripted.requests.length - asked,
      "the follow asked again after an answer on another contract",
    ).toBeLessThanOrEqual(2);
    expect(
      (await device.get("n2")).ok,
      "an event from a stream on another contract reached the copy",
    ).toBe(false);

    // The witness: on the core's own contract the same stream is followed,
    // and its event applied.
    scripted.contract = String(builtFor);
    const followed = await device.follow(2);
    expect(followed.ok, JSON.stringify(followed)).toBe(true);
    expect((await device.get("n2")).ok).toBe(true);
  });

  it("ends a drain on an answer from another contract, and sends the write again under its key", async () => {
    harness = await hydratedHarness("contract-drain");
    const { server: scripted, device } = harness;
    const queued = await device.create({
      type: "core.note",
      properties: { title: "sent once", body: "sent once" },
    });
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    const id = queued.value.item_id ?? "";
    scriptWrites(scripted, {
      read: [answers.updated(wireItem({ id }))],
      create: [answers.created(wireItem({ id }))],
    });

    scripted.contract = other;
    // The root on the core's own contract, so the instance is read and the
    // answer refused is the one this case is about.
    scripted.copyAnswer("GET", "/", naming(answers.root(builtFor), BUILT_FOR));
    const refused = await device.drain();
    expect(
      refused.ok,
      "a drain read an answer from a server on another contract",
    ).toBe(false);
    if (!refused.ok) {
      expect(refused.refusal.code).toBe("contract_mismatch");
      expect(refused.refusal.raw).toContain("may have taken effect");
    }
    const queue = await device.queue();
    expect(queue.ok).toBe(true);
    if (queue.ok) {
      expect(
        queue.value.find((row) => row.id === queued.value.id)?.verdict,
        "the write took a verdict from an answer that was not read",
      ).toBeNull();
    }

    // The witness: on the core's own contract the same write is answered,
    // under the key it was sent with the first time, so the server answers
    // it from its record rather than writing it twice.
    scripted.contract = String(builtFor);
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (drained.ok) {
      expect(drained.value.verdicts.map((entry) => entry.verdict)).toEqual([
        "accepted",
      ]);
    }
    const keys = scripted.requests
      .filter((request) => request.method === "POST")
      .map((request) => request.headers["idempotency-key"]);
    expect(keys).toEqual([
      queued.value.idempotency_key,
      queued.value.idempotency_key,
    ]);
  });

  it("ends the pass at the first answer on another contract, sending nothing after it", async () => {
    harness = await hydratedHarness("contract-drain-ends");
    const { server: scripted, device } = harness;
    const put = await device.putBlob(
      fileOf("note.txt", Buffer.from("a note, as bytes\n")),
      "text/plain",
    );
    expect(put.ok, JSON.stringify(put)).toBe(true);
    const queued = await device.create({
      type: "core.note",
      properties: { title: "after the upload", body: "after the upload" },
    });
    expect(queued.ok).toBe(true);
    if (!put.ok || !queued.ok) return;
    acceptUploads(scripted);
    scriptWrites(scripted, {
      read: [answers.updated(wireItem({ id: queued.value.item_id ?? "" }))],
      create: [answers.created(wireItem({ id: queued.value.item_id ?? "" }))],
    });

    scripted.contract = other;
    // The root on the core's own contract, so the instance is read and the
    // answer refused is the one this case is about.
    scripted.copyAnswer("GET", "/", naming(answers.root(builtFor), BUILT_FOR));
    const ended = await device.drain();
    expect(ended.ok).toBe(false);
    if (!ended.ok) {
      expect(ended.refusal.code).toBe("contract_mismatch");
      expect(
        ended.refusal.raw,
        "the refusal of an upload's answer did not say the upload may have taken effect",
      ).toContain("may have taken effect");
    }
    const posts = () =>
      scripted.requests
        .filter((request) => request.method === "POST")
        .map((request) => request.pathname);
    expect(
      posts(),
      "the drain went on sending after an answer on another contract",
    ).toEqual(["/blobs"]);
    const queue = await device.queue();
    expect(queue.ok && queue.value.map((row) => row.verdict)).toEqual([
      null,
      null,
    ]);

    // The witness: on the core's own contract the pass sends both, and each
    // is answered.
    scripted.contract = String(builtFor);
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (drained.ok) {
      expect(drained.value.verdicts.map((entry) => entry.verdict)).toEqual([
        "accepted",
        "accepted",
      ]);
    }
    expect(posts()).toEqual(["/blobs", "/blobs", "/items"]);
  });

  it("says a write the server refused 412 contract_mismatch was refused before it acted, leaving it unsent for the next drain", async () => {
    harness = await hydratedHarness("contract-drain-declined");
    const { server: scripted, device } = harness;
    const queued = await device.create({
      type: "core.note",
      properties: { title: "declined", body: "declined" },
    });
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    const id = queued.value.item_id ?? "";
    scriptWrites(scripted, {
      read: [answers.updated(wireItem({ id }))],
      create: [
        declined(String(builtFor + 1)),
        declined(String(builtFor + 1)),
        answers.created(wireItem({ id })),
      ],
    });
    // Twice, so the first refusal is shown to leave the write as a first
    // attempt still, with no earlier attempt to name.
    for (const attempt of [1, 2]) {
      const refused = await device.drain();
      expect(refused.ok, `attempt ${String(attempt)}`).toBe(false);
      if (refused.ok) return;
      expect(refused.refusal.code).toBe("contract_mismatch");
      expect(
        refused.refusal.raw,
        "a write the server refused before acting did not say so",
      ).toContain("refused this attempt before it acted");
      expect(
        refused.refusal.raw,
        "a write the server refused before acting was said to have taken effect",
      ).not.toContain("may have taken effect");
      expect(
        refused.refusal.raw,
        "a first attempt was said to follow an earlier one",
      ).not.toContain("earlier attempt");
    }

    // The witness: the same write is then answered, under its key.
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (drained.ok) {
      expect(drained.value.verdicts.map((entry) => entry.verdict)).toEqual([
        "accepted",
      ]);
    }
    const keys = scripted.requests
      .filter((request) => request.method === "POST")
      .filter((request) => request.pathname === "/items")
      .map((request) => request.headers["idempotency-key"]);
    expect(keys).toEqual([
      queued.value.idempotency_key,
      queued.value.idempotency_key,
      queued.value.idempotency_key,
    ]);
  });

  it("says the outcome of an earlier attempt stays unknown when the server refuses a write sent before 412 contract_mismatch", async () => {
    harness = await hydratedHarness("contract-drain-declined-after");
    const { server: scripted, device } = harness;
    const queued = await device.create({
      type: "core.note",
      properties: { title: "lost then declined", body: "lost then declined" },
    });
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    const id = queued.value.item_id ?? "";
    scriptWrites(scripted, {
      read: [answers.updated(wireItem({ id }))],
      create: [
        { kind: "drop" },
        declined(String(builtFor + 1)),
        answers.created(wireItem({ id })),
      ],
      lookup: [answers.lookup([]), answers.lookup([]), answers.lookup([])],
    });
    await device.drain();
    const refused = await device.drain();
    expect(refused.ok).toBe(false);
    if (refused.ok) return;
    expect(refused.refusal.code).toBe("contract_mismatch");
    expect(
      refused.refusal.raw,
      "a write sent before was not said to follow an attempt whose outcome is unknown",
    ).toContain("outcome of an earlier attempt");
    expect(refused.refusal.raw).toContain(
      "refused this attempt before it acted",
    );
    expect(
      refused.refusal.raw,
      "this attempt's refusal was said to have taken effect",
    ).not.toContain("may have taken effect");
  });

  it("keeps an item a 404 naming no contract says is gone, since a proxy's says nothing of the server's items", async () => {
    const held = {
      id: "01a00000-0000-7000-8000-00000000000a",
      version: 3,
      properties: { title: "held", body: "held" },
    };
    harness = await hydratedHarness("contract-proxy-404", {
      items: { "core.note": [{ item: held }] },
    });
    const { server: scripted, device } = harness;
    const notFound = (contract?: null) => ({
      ...refused(404, "item_not_found", "no such item"),
      ...(contract === null ? { contract } : {}),
    });
    // Each refused update is reconciled against the server's item: the first
    // read is answered by a proxy, the second by the server.
    scriptWrites(scripted, {
      update: [refused(400, "invalid_properties", "not a title")],
      read: [notFound(null), notFound()],
    });
    scripted.copyAnswer("GET", "/events", copyReplay("1", []));
    const reads = () =>
      scripted.requests.filter(
        (request) =>
          request.method === "GET" && request.pathname === `/items/${held.id}`,
      ).length;
    const edit = () =>
      device.update(held.id, {
        properties: { title: "edited" },
        version: held.version,
      });

    expect((await edit()).ok).toBe(true);
    const first = await device.drain();
    expect(first.ok && first.value.verdicts[0]?.verdict).toBe("refused");
    expect(
      (await device.get(held.id)).ok,
      "the copy forgot an item the server holds because a proxy answered 404",
    ).toBe(true);
    const beforeCatchUp = reads();
    const caught = await device.catchUp();
    expect(
      caught.ok,
      `a proxy's 404 was taken as the server losing the item: ${JSON.stringify(caught)}`,
    ).toBe(true);
    expect(reads(), "a catch-up read an item only a proxy said was gone").toBe(
      beforeCatchUp,
    );
    expect((await device.get(held.id)).ok).toBe(true);

    // The witness: the server's own 404 says the item is missing. A purge and a server restored to before the item both answer it, so the copy keeps the item until the stream says which.
    expect((await edit()).ok).toBe(true);
    const second = await device.drain();
    expect(second.ok && second.value.verdicts[0]?.verdict).toBe("refused");
    expect((await device.get(held.id)).ok).toBe(true);
    const expired = await device.catchUp();
    expect(
      expired.ok,
      "the server's own 404 was not taken as its word that the item is missing",
    ).toBe(false);
    if (!expired.ok) expect(expired.refusal.code).toBe("copy_expired");
    expect(reads()).toBeGreaterThan(beforeCatchUp);
  });

  it("refuses a blob's link from a server on another contract", async () => {
    harness = await hydratedHarness("contract-blob");
    const { server: scripted, device } = harness;
    const bytes = Buffer.from("bytes behind a link\n");
    const hash = scriptBlob(scripted, bytes);

    scripted.contract = other;
    const refused = await device.blob(hash);
    expect(refused.ok).toBe(false);
    if (!refused.ok) expect(refused.refusal.code).toBe("contract_mismatch");
    expect(
      scripted.requests.some((request) =>
        request.pathname.startsWith("/links/"),
      ),
      "the device followed a link it was handed on another contract",
    ).toBe(false);

    // The witness: on the core's own contract the link is followed, and the
    // bytes it serves, which like an object store's name no contract, are
    // kept.
    scripted.contract = String(builtFor);
    const fetched = await device.blob(hash);
    expect(fetched.ok, JSON.stringify(fetched)).toBe(true);
    if (fetched.ok) expect(readFileSync(fetched.value.path)).toEqual(bytes);
  });

  it("refuses a success the working copy is given that names no contract", async () => {
    harness = await startHarness("contract-unnamed-success");
    const { server: scripted, device } = harness;
    scriptHydration(scripted, { head: "10" });
    scripted.contract = null;
    const refused = await device.hydrate(["core.note"], "library");
    expect(refused.ok).toBe(false);
    if (!refused.ok) {
      expect(refused.refusal.code).toBe("contract_mismatch");
      expect(refused.refusal.raw).toContain("naming no contract");
      expect(refused.refusal.raw).toContain(scripted.url);
      expect(refused.refusal.raw).toContain(`contract ${String(builtFor)}`);
    }
  });

  it("takes a refusal that names no contract as the network's, ending the pass uncounted", async () => {
    const held = {
      id: "01a00000-0000-7000-8000-00000000000a",
      version: 3,
      properties: { title: "held", body: "held" },
    };
    harness = await hydratedHarness("contract-proxy-refusal", {
      items: { "core.note": [{ item: held }] },
    });
    const { server: scripted, device } = harness;
    const unnamed = (status: number, code: string): Answer => ({
      kind: "json",
      status,
      body: { error: { code, message: "answered at the edge" } },
      contract: null,
    });
    scriptWrites(scripted, {
      update: [
        ...Array.from({ length: 6 }, () => unnamed(404, "not_found")),
        unnamed(401, "access_denied"),
        refused(403, "forbidden", "the key may not write this"),
      ],
      read: [answers.updated(wireItem(held))],
      create: [
        (request) =>
          answers.created(
            wireItem({ id: (JSON.parse(request.body) as { id: string }).id }),
          ),
      ],
    });
    expect(
      (
        await device.update(held.id, {
          properties: { title: "edited" },
          version: held.version,
        })
      ).ok,
    ).toBe(true);
    expect(
      (
        await device.create({
          type: "core.note",
          properties: { title: "behind", body: "held" },
        })
      ).ok,
    ).toBe(true);
    // A proxy restarting under a watch that drains each second: one past
    // the ceiling.
    for (let pass = 0; pass < 7; pass += 1) {
      const drained = await device.drain();
      expect(drained.ok, JSON.stringify(drained)).toBe(true);
      if (!drained.ok) return;
      expect(
        [
          drained.value.answered,
          drained.value.undelivered,
          drained.value.stopped,
        ],
        "an answer from in front of the server was counted as the server's, or stopped the queue as a refused credential",
      ).toEqual([0, 2, null]);
      expect(drained.value.unavailable).toMatch(/naming no contract/);
      expect(
        drained.value.verdicts.map((verdict) => [
          verdict.verdict,
          verdict.refusals,
        ]),
        "a proxy's answer was counted against a write the server never saw",
      ).toEqual([[null, 0]]);
    }
    expect(
      scripted.requests.filter((request) => request.method === "POST").length,
      "the pass went on past an answer from in front of the server",
    ).toBe(0);

    // The witness: the server's own refusal, naming its contract, refuses.
    const own = await device.drain();
    expect(own.ok && own.value.verdicts[0]?.verdict).toBe("refused");
  });

  it("takes a refusal naming no contract on any read as the network's, never as the server's word", async () => {
    harness = await hydratedHarness("contract-unnamed-reads");
    const { server: scripted, device } = harness;
    const unnamed = (status: number, code: string): Answer => ({
      kind: "json",
      status,
      body: { error: { code, message: "answered at the edge" } },
      contract: null,
    });

    // The stream a catch-up reads. The hydration's head read answers once
    // more first.
    scripted.copyAnswer("GET", "/events", unnamed(401, "access_denied"));
    expect((await device.catchUp()).ok).toBe(true);
    const stream = await device.catchUp();
    expect(stream.ok).toBe(false);
    if (!stream.ok) {
      expect(
        [
          stream.refusal.code === "unauthorized",
          stream.refusal.raw.includes('"exit":3'),
        ],
        "a gateway's 401 on the stream was read as the credential refused",
      ).toEqual([false, true]);
    }
    // The catalog it reads before the stream: the scripted catalog answers
    // once more, then the proxy does.
    scripted.copyAnswer("GET", "/types", unnamed(404, "not_found"));
    expect((await device.catchUp()).ok).toBe(false);
    const streamsBefore = scripted.requests.filter(
      (request) => request.pathname === "/events",
    ).length;
    const catalog = await device.catchUp();
    expect(catalog.ok).toBe(false);
    if (!catalog.ok) expect(catalog.refusal.code).toBe("unnamed_answer");
    expect(
      scripted.requests.filter((request) => request.pathname === "/events")
        .length,
      "the catch-up went past a catalog read refused naming no contract",
    ).toBe(streamsBefore);

    const hash = hashOf(Buffer.from("bytes behind a gateway\n"));
    scripted.copyAnswer(
      "GET",
      `/blobs/${hash}/url`,
      unnamed(401, "access_denied"),
    );
    const blob = await device.blob(hash);
    expect(blob.ok).toBe(false);
    if (!blob.ok) {
      expect(
        blob.refusal.code,
        "a gateway's 401 on a blob's link was read as the credential refused",
      ).toBe("unnamed_answer");
    }

    const THEIRS = "01a00000-0000-7000-8000-0000000000ca";
    const current = {
      id: THEIRS,
      version: 1,
      properties: { title: "theirs", body: "theirs" },
      tier: "library" as const,
      occurred_at: "2026-01-01T00:00:00.000Z",
      source_id: "gated.md",
      type: "core.note",
    };
    expect(
      (
        await device.create({
          type: "core.note",
          properties: { title: "mine" },
          source: "notes",
          sourceId: "gated.md",
          version: 0,
        })
      ).ok,
    ).toBe(true);
    scriptWrites(scripted, {
      create: [answers.ancestorUnavailable(current, 0)],
      read: [unnamed(403, "forbidden")],
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    expect(drained.value.unavailable).toMatch(/naming no contract/);
    expect(
      drained.value.verdicts.map((verdict) => [
        verdict.verdict,
        verdict.refusals,
      ]),
      "a proxy's read refusal changed the original settled create verdict or counted a failure",
    ).toEqual([["refused", 0]]);
    expect((await device.drain()).ok).toBe(true);
    expect(
      scripted.requests.filter(
        (request) =>
          request.method === "POST" && request.pathname !== "/items/lookup",
      ),
    ).toHaveLength(1);
  });

  it("ends the pass when the read of the item a create landed on answers on another contract", async () => {
    const THEIRS = "01a00000-0000-7000-8000-0000000000c9";
    const current = {
      id: THEIRS,
      version: 1,
      properties: { title: "theirs", body: "theirs" },
      tier: "library" as const,
      occurred_at: "2026-01-01T00:00:00.000Z",
      source_id: "landed.md",
      type: "core.note",
    };
    harness = await hydratedHarness("contract-landed-read");
    const { server: scripted, device } = harness;
    for (const [title, sourceId] of [
      ["mine", "landed.md"],
      ["behind", "behind.md"],
    ] as const) {
      expect(
        (
          await device.create({
            type: "core.note",
            properties: { title },
            source: "notes",
            sourceId,
            version: 0,
          })
        ).ok,
      ).toBe(true);
    }
    scriptWrites(scripted, {
      create: [answers.ancestorUnavailable(current, 0)],
      read: [
        naming(
          answers.updated(
            wireItem({ id: THEIRS, source: "notes", source_id: "landed.md" }),
          ),
          String(builtFor + 1),
        ),
      ],
    });
    const drained = await device.drain();
    expect(
      drained.ok,
      "a drain read a landed item on another contract and went on as though it could not read it",
    ).toBe(false);
    if (!drained.ok) expect(drained.refusal.code).toBe("contract_mismatch");
    expect(
      scripted.requests.filter(
        (request) =>
          request.method === "POST" && request.pathname !== "/items/lookup",
      ).length,
      "the pass went on past an answer on another contract",
    ).toBe(1);
    const queue = await device.queue();
    expect(
      queue.ok && queue.value.map((row) => [row.verdict, row.refusals]),
      "a failed read changed the original refusal or answered the unrelated create",
    ).toEqual([
      ["refused", 0],
      [null, 0],
    ]);
    const retry = await device.drain();
    expect(retry.ok ? null : retry.refusal.code).toBe("contract_mismatch");
    expect(
      scripted.requests.filter(
        (request) =>
          request.method === "POST" && request.pathname !== "/items/lookup",
      ),
    ).toHaveLength(1);
  });

  it("hands the working copy a refusal that names no contract, as a proxy's would", async () => {
    harness = await startHarness("contract-unnamed-refusal");
    const { server: scripted, device } = harness;
    scripted.contract = null;
    // The root on the core's own contract, so the refusal handed on is the
    // head read's.
    scripted.copyAnswer("GET", "/", naming(answers.root(builtFor), BUILT_FOR));
    scripted.copyAnswer("GET", "/events", {
      kind: "json",
      status: 502,
      body: { error: { code: "bad_gateway", message: "upstream" } },
    });
    const refused = await device.hydrate(["core.note"], "library");
    expect(refused.ok).toBe(false);
    if (!refused.ok) {
      expect(refused.refusal.code).toBe("unnamed_answer");
      expect(refused.refusal.raw).toContain("502");
      expect(refused.refusal.raw).toContain('"exit":3');
    }
  });

  it("applies nothing from a page on another contract, after a head read and a catalog on its own", async () => {
    harness = await startHarness("contract-page");
    const { server: scripted, device } = harness;
    let pageOn = other;
    scripted.copyAnswer("GET", "/events", (request) =>
      request.headers["last-event-id"]
        ? copyReplay("10", [])
        : copyHeadRead("10"),
    );
    scripted.copyAnswer("GET", "/types", typeCatalog());
    scripted.copyAnswer("GET", "/edge-types", edgeTypeCatalog());
    scriptKey(scripted);
    scriptStats(scripted);
    scripted.copyAnswer("GET", "/items", () =>
      naming(itemsPage([{ item: wireItem({ id: "n1" }) }]), pageOn),
    );
    const refused = await device.hydrate(["core.note"], "library");
    expect(refused.ok, "a copy hydrated from a page on another contract").toBe(
      false,
    );
    if (!refused.ok) expect(refused.refusal.code).toBe("contract_mismatch");
    expect(sent(scripted)).toEqual([
      "GET /",
      "GET /events",
      "GET /types",
      "GET /edge-types",
      "GET /keys/current",
      "GET /items/stats",
      "GET /items",
    ]);
    const status = await device.status();
    expect(
      status.ok && status.value.items,
      "an item from a page on another contract reached the copy",
    ).toBe(0);

    // The witness: the same page on the core's own contract is applied.
    pageOn = String(builtFor);
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    expect((await device.get("n1")).ok).toBe(true);
  });

  it("refuses a catch-up whose catalog is on another contract, before opening its stream", async () => {
    harness = await startHarness("contract-catch-up-catalog");
    const { server: scripted, device } = harness;
    let catalogOn = String(builtFor);
    scripted.copyAnswer(
      "GET",
      "/events",
      copyHeadRead("10"),
      copyReplay("10", []),
      copyReplay("11", [
        copyItemEvent("11", "item.created", wireItem({ id: "n2" })),
      ]),
    );
    scripted.copyAnswer("GET", "/types", () =>
      naming(typeCatalog(), catalogOn),
    );
    scripted.copyAnswer("GET", "/edge-types", edgeTypeCatalog());
    scriptKey(scripted);
    scriptStats(scripted);
    scripted.copyAnswer("GET", "/items", itemsPage([]));
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);

    catalogOn = other;
    const before = scripted.requests.length;
    const refused = await device.catchUp();
    expect(refused.ok).toBe(false);
    if (!refused.ok) expect(refused.refusal.code).toBe("contract_mismatch");
    expect(
      sent(scripted).slice(before),
      "the device opened the stream after a catalog on another contract",
    ).toEqual(["GET /", "GET /types"]);

    // The witness: with the catalog on the core's own contract, the stream
    // is opened and its event applied.
    catalogOn = String(builtFor);
    expect((await device.catchUp()).ok).toBe(true);
    expect((await device.get("n2")).ok).toBe(true);
  });

  /** The core waits up to a minute on a body, so an answer refused on its headers is refused well inside this endless one. */
  const endless: Answer = { kind: "sse", frames: [], hold: true };
  const PROMPTLY_MS = 5_000;

  /**
   * The control each case below starts with: the same call on the core's
   * own contract, which reads the body, is still waiting on it once the
   * bound has passed. Without it the bound holds for a device that never
   * reads a body at all.
   */
  async function waitsOnTheBody(held: HeldCommand): Promise<void> {
    try {
      await new Promise((resolve) => setTimeout(resolve, PROMPTLY_MS));
      expect(
        held.running(),
        `the call on the core's own contract did not wait on the endless body, so the bound below measures nothing: ${held.stderr}`,
      ).toBe(true);
    } finally {
      await held.stop();
    }
  }

  it("refuses a catalog on another contract on its headers, without waiting on its body", async () => {
    harness = await startHarness("contract-catalog-endless");
    const { server: scripted, device } = harness;
    scripted.copyAnswer("GET", "/events", (request) =>
      request.headers["last-event-id"]
        ? copyReplay("10", [])
        : copyHeadRead("10"),
    );
    scripted.copyAnswer("GET", "/types", typeCatalog(), typeCatalog(), endless);
    scripted.copyAnswer("GET", "/edge-types", edgeTypeCatalog());
    scriptKey(scripted);
    scriptStats(scripted);
    scripted.copyAnswer("GET", "/items", itemsPage([]));
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    await waitsOnTheBody(device.hold(["catch-up"]));

    scripted.contract = other;
    const started = Date.now();
    const refused = await device.catchUp();
    const elapsed = Date.now() - started;
    expect(refused.ok).toBe(false);
    if (!refused.ok) expect(refused.refusal.code).toBe("contract_mismatch");
    expect(elapsed).toBeLessThan(PROMPTLY_MS);
  });

  it("refuses a write's answer on another contract on its headers, without waiting on its body", async () => {
    harness = await hydratedHarness("contract-write-endless");
    const { server: scripted, device } = harness;
    const queued = await device.create({
      type: "core.note",
      properties: { title: "endless", body: "endless" },
    });
    expect(queued.ok).toBe(true);
    scripted.answer("POST", "/items", endless);
    await waitsOnTheBody(device.hold(["drain"]));

    scripted.contract = other;
    const started = Date.now();
    const refused = await device.drain();
    const elapsed = Date.now() - started;
    expect(refused.ok).toBe(false);
    if (!refused.ok) expect(refused.refusal.code).toBe("contract_mismatch");
    expect(elapsed).toBeLessThan(PROMPTLY_MS);
  });

  it("refuses a blob's link on another contract on its headers, without waiting on its body", async () => {
    harness = await hydratedHarness("contract-link-endless");
    const { server: scripted, device } = harness;
    const hash = `sha256:${"c".repeat(64)}`;
    scripted.copyAnswer("GET", `/blobs/${hash}/url`, endless);
    await waitsOnTheBody(device.hold(["blobs", "get", hash]));

    scripted.contract = other;
    const started = Date.now();
    const refused = await device.blob(hash);
    const elapsed = Date.now() - started;
    expect(refused.ok).toBe(false);
    if (!refused.ok) expect(refused.refusal.code).toBe("contract_mismatch");
    expect(elapsed).toBeLessThan(PROMPTLY_MS);
  });

  it("refuses an event stream's refusal on another contract rather than reading its envelope", async () => {
    harness = await startHarness("contract-stream-refused");
    const { server: scripted, device } = harness;
    let refusalOn = other;
    scripted.copyAnswer("GET", "/events", () =>
      naming(
        refused(401, "unauthorized", "Invalid or missing credential"),
        refusalOn,
      ),
    );
    const onAnother = await device.hydrate(["core.note"], "library");
    expect(onAnother.ok).toBe(false);
    if (!onAnother.ok) {
      expect(onAnother.refusal.code).toBe("contract_mismatch");
    }

    // The witness: the same refusal on the core's own contract is read as
    // the refusal it is.
    refusalOn = String(builtFor);
    const onItsOwn = await device.hydrate(["core.note"], "library");
    expect(onItsOwn.ok).toBe(false);
    if (!onItsOwn.ok) {
      expect(onItsOwn.refusal.code).toBe("copy_expired");
      expect(onItsOwn.refusal.raw).toContain("credential_ended");
    }
  });

  it("says a read refused on another contract sent no write, naming the server and the status, with exit 1", async () => {
    harness = await startHarness("contract-read-words");
    const { server: scripted, device } = harness;
    scriptHydration(scripted, { head: "10" });
    const hash = scriptBlob(scripted, Buffer.from("bytes behind a link\n"));
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);

    scripted.contract = other;
    // The root on the core's own contract, so the instance is read and the
    // answer refused is the one this case is about.
    scripted.copyAnswer("GET", "/", naming(answers.root(builtFor), BUILT_FOR));
    const reads = {
      "the head read": await device.hydrate(["core.note"], "library"),
      "the catalog": await device.catchUp(),
      "the link door": await device.blob(hash),
    };
    for (const [read, outcome] of Object.entries(reads)) {
      expect(outcome.ok, read).toBe(false);
      if (outcome.ok) continue;
      const envelope = JSON.parse(outcome.refusal.raw) as {
        error: {
          code: string;
          message: string;
          server: { status: number; code?: string } | null;
        };
        exit: number;
      };
      expect(envelope.error.code, read).toBe("contract_mismatch");
      expect(envelope.error.message, read).not.toContain(
        "may have taken effect",
      );
      expect(envelope.error.message, read).toContain(scripted.url);
      expect(envelope.error.server?.status, read).toBe(200);
      expect(envelope.exit, read).toBe(1);
    }

    // The witness: a write's answer refused on the same contract says so,
    // in the same field.
    const queued = await device.create({
      type: "core.note",
      properties: { title: "sent", body: "sent" },
    });
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    if (!queued.ok) return;
    scriptWrites(scripted, {
      read: [answers.updated(wireItem({ id: queued.value.item_id ?? "" }))],
      create: [answers.created(wireItem({ id: queued.value.item_id ?? "" }))],
    });
    const drained = await device.drain();
    expect(drained.ok).toBe(false);
    if (drained.ok) return;
    const written = JSON.parse(refusalLine(drained.refusal.raw)) as {
      error: { code: string; message: string };
    };
    expect(written.error.code).toBe("contract_mismatch");
    expect(
      written.error.message,
      "a write's answer refused on another contract did not say the write may have taken effect, so its absence above proves nothing",
    ).toContain("may have taken effect");
  });

  it("refuses a contract that only begins with the one it speaks", async () => {
    harness = await startHarness("contract-prefix");
    const { server: scripted, device } = harness;
    scriptHydration(scripted, { head: "10" });
    scripted.contract = `${BUILT_FOR}0`;
    const refused = await device.hydrate(["core.note"], "library");
    expect(refused.ok).toBe(false);
    if (!refused.ok) expect(refused.refusal.code).toBe("contract_mismatch");

    // The witness: the contract itself is read.
    scripted.contract = BUILT_FOR;
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
  });

  it("refuses an answer the working copy is given that names its contract twice, differently", async () => {
    harness = await startHarness("contract-named-twice");
    const { server: scripted, device } = harness;
    const orders = [
      [BUILT_FOR, other],
      [other, BUILT_FOR],
      // The witness, last: the same contract named twice is one contract.
      [BUILT_FOR, BUILT_FOR],
    ];
    let catalogOn = orders[0] ?? [];
    scripted.copyAnswer("GET", "/events", (request) =>
      request.headers["last-event-id"]
        ? copyReplay("10", [])
        : copyHeadRead("10"),
    );
    scripted.copyAnswer("GET", "/types", () =>
      naming(certifiedRead(typeCatalog(), BUILT_FOR), catalogOn),
    );
    scripted.copyAnswer("GET", "/edge-types", edgeTypeCatalog());
    scriptKey(scripted);
    scriptStats(scripted);
    scripted.copyAnswer("GET", "/items", itemsPage([]));
    for (const order of orders.slice(0, 2)) {
      catalogOn = order;
      const refused = await device.hydrate(["core.note"], "library");
      expect(refused.ok, order.join(" then ")).toBe(false);
      if (!refused.ok) {
        expect(refused.refusal.code, order.join(" then ")).toBe(
          "contract_mismatch",
        );
      }
    }
    catalogOn = orders[2] ?? [];
    const read = await device.hydrate(["core.note"], "library");
    expect(read.ok, JSON.stringify(read)).toBe(true);
  });

  it("reads a blob as absent only on the server's own 404, never on a proxy's", async () => {
    harness = await hydratedHarness("contract-blob-404");
    const { server: scripted, device } = harness;
    const hash = `sha256:${"a".repeat(64)}`;
    let notFoundOn: string | null = null;
    scripted.copyAnswer("GET", `/blobs/${hash}/url`, () =>
      naming(refused(404, "blob_not_found", "no such blob"), notFoundOn),
    );
    const proxy = await device.blob(hash);
    expect(proxy.ok).toBe(false);
    if (!proxy.ok) {
      expect(
        proxy.refusal.code,
        "a proxy's 404 was read as the server holding no such bytes",
      ).not.toBe("bytes_absent");
    }

    // The witness: the server's own 404 is the bytes' absence.
    notFoundOn = BUILT_FOR;
    const own = await device.blob(hash);
    expect(own.ok).toBe(false);
    if (!own.ok) expect(own.refusal.code).toBe("bytes_absent");
  });

  it("ends the pass when the read a refusal is reconciled against answers on another contract", async () => {
    const held = {
      id: "01a00000-0000-7000-8000-00000000000b",
      version: 3,
      properties: { title: "held", body: "held" },
    };
    harness = await hydratedHarness("contract-reconcile", {
      items: { "core.note": [{ item: held }] },
    });
    const { server: scripted, device } = harness;
    const edited = await device.update(held.id, {
      properties: { title: "edited" },
      version: held.version,
    });
    expect(edited.ok).toBe(true);
    const queued = await device.create({
      type: "core.note",
      properties: { title: "after the refusal", body: "after the refusal" },
    });
    expect(queued.ok).toBe(true);
    if (!edited.ok || !queued.ok) return;
    scriptWrites(scripted, {
      update: [refused(400, "invalid_properties", "not a title")],
      // The update is refused on the core's own contract, and the read it
      // is reconciled against answers on another, as a server mid-upgrade
      // would.
      read: [
        naming(answers.updated(wireItem(held)), other),
        answers.updated(wireItem(held)),
      ],
      create: [answers.created(wireItem({ id: queued.value.item_id ?? "" }))],
    });

    const ended = await device.drain();
    expect(ended.ok, "a drain went on after a read on another contract").toBe(
      false,
    );
    if (!ended.ok) expect(ended.refusal.code).toBe("contract_mismatch");
    expect(
      sent(scripted).includes("POST /items"),
      "the drain sent a write after meeting an answer on another contract",
    ).toBe(false);
    const queue = await device.queue();
    expect(
      queue.ok && queue.value.map((row) => [row.id, row.verdict]),
      "the refusal the server gave was not kept",
    ).toEqual([
      [edited.value.id, "refused"],
      [queued.value.id, null],
    ]);

    // The witness: the next pass, on the core's own contract, sends the
    // write this one held back.
    scripted.contract = String(builtFor);
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (drained.ok) {
      expect(drained.value.verdicts.map((entry) => entry.verdict)).toEqual([
        "accepted",
      ]);
    }
    expect(
      sent(scripted).filter((line) => line === "POST /items"),
    ).toHaveLength(1);
  });
});
