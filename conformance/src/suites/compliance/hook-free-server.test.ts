import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { resolve } from "node:path";
import { request as httpRequest } from "node:http";
import { gunzipSync } from "node:zlib";
import { afterAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { listEntries, readEntry } from "../../utils/archive.js";
import { controlRequest } from "../../utils/control-request.js";
import { ON_MACOS } from "../../utils/platform.js";
import {
  connectorBundle,
  connectorSection,
} from "../../utils/plugin-connector.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
} from "../../utils/fresh-server.js";
import { tempFolder } from "../../utils/temp-folder.js";

// The regular harness requires hooks, so release behavior needs a separate process.

const STARTED_BUDGET_MS = 60_000;
const EXIT_BUDGET_MS = 30_000;
const PLAIN_SECRET = /^[0-9a-f]{64}$/;

function releaseProgram(): string {
  const program = process.env.MARFA_SERVER_RELEASE_BIN;
  if (program === undefined || program === "") {
    throw new Error(
      "MARFA_SERVER_RELEASE_BIN is not set; point it at the server built " +
        "without the test-hooks feature (cargo build --release -p marfa-server)",
    );
  }
  const path = resolve(program);
  if (!existsSync(path) || !statSync(path).isFile()) {
    throw new Error(
      `MARFA_SERVER_RELEASE_BIN names ${path}, which is not a file`,
    );
  }
  return path;
}

interface Run {
  child: ChildProcess;
  socket: string;
  output(): string;
  exit: Promise<number | null>;
}

const folders: string[] = [];
const running: Run[] = [];

function folder(prefix: string): string {
  const made = tempFolder(prefix);
  chmodSync(made, 0o700);
  folders.push(made);
  return made;
}

/** A `socket` of `null` leaves the server on its default, beside the database. */
function start(
  data: string,
  settings: Record<string, string> = {},
  socket: string | null = resolve(folder("marfa-hf-socket-"), "control.sock"),
  umask?: string,
): Run {
  const env: NodeJS.ProcessEnv = {};
  for (const [name, value] of Object.entries(process.env)) {
    const own =
      name.startsWith("MARFA_") && name !== "MARFA_SERVER_RELEASE_BIN";
    if (!own && !name.startsWith("OTEL_")) env[name] = value;
  }
  Object.assign(env, {
    MARFA_PORT: "0",
    MARFA_LISTEN_HOST: "127.0.0.1",
    ...(socket === null ? {} : { MARFA_CONTROL_SOCKET: socket }),
    MARFA_DATABASE_PATH: resolve(data, "marfa.db"),
    MARFA_BLOB_PATH: resolve(data, "blobs"),
    MARFA_ENRICHMENT_ENABLED: "false",
    MARFA_ENRICHMENT_OCR_ENABLED: "false",
    ...settings,
  });
  // `$0` is the program, so a path with spaces or quotes reaches `exec` whole.
  const [command, args] =
    umask === undefined
      ? [releaseProgram(), []]
      : ["/bin/sh", ["-c", `umask ${umask}; exec "$0"`, releaseProgram()]];
  const child = spawn(command, args, {
    cwd: data,
    env,
    stdio: ["ignore", "pipe", "pipe"],
  });
  let text = "";
  child.stdout?.on("data", (part: Buffer) => (text += part.toString("utf8")));
  child.stderr?.on("data", (part: Buffer) => (text += part.toString("utf8")));
  const exit = new Promise<number | null>((done) =>
    child.once("exit", (code) => done(code)),
  );
  const run = { child, socket: socket ?? "", output: () => text, exit };
  running.push(run);
  return run;
}

async function within<T>(ms: number, what: string, waiting: Promise<T>) {
  let timer: NodeJS.Timeout | undefined;
  const late = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(`${what} within ${ms} ms`)), ms);
  });
  try {
    return await Promise.race([waiting, late]);
  } finally {
    clearTimeout(timer);
  }
}

/** Resolves once the server says it listens, and fails if it exits first. */
async function listening(run: Run): Promise<void> {
  const polled = (async () => {
    for (;;) {
      if (run.output().includes("Marfa server listening")) return;
      if (run.child.exitCode !== null) {
        throw new Error(
          `the server exited before it listened:\n${run.output()}`,
        );
      }
      await new Promise((again) => setTimeout(again, 100));
    }
  })();
  await within(STARTED_BUDGET_MS, "the server listened", polled);
}

/** Stops a server this file started, by the pid it holds. */
async function stop(run: Run): Promise<void> {
  if (run.child.exitCode === null) run.child.kill("SIGTERM");
  await within(EXIT_BUDGET_MS, "the server stopped", run.exit);
}

/** One read over the server's private socket, with the headers it came with. */
function readOverSocket(socket: string, path: string) {
  return new Promise<{
    status: number;
    contract: string | undefined;
    body: Record<string, unknown>;
  }>((done, reject) => {
    const req = httpRequest({ socketPath: socket, path }, (res) => {
      let text = "";
      res.setEncoding("utf8");
      res.on("data", (part: string) => (text += part));
      res.on("end", () =>
        done({
          status: res.statusCode ?? 0,
          contract: res.headers["x-marfa-contract"] as string | undefined,
          body: JSON.parse(text) as Record<string, unknown>,
        }),
      );
    });
    req.on("error", reject);
    req.end();
  });
}

afterAll(async () => {
  for (const run of running) {
    if (run.child.exitCode === null) run.child.kill("SIGKILL");
  }
  for (const made of folders) rmSync(made, { recursive: true, force: true });
  await stopFreshServers();
}, FRESH_SERVER_TIMEOUT_MS);

describe("a server built without test hooks", () => {
  it("refuses to start with MARFA_TEST_HOOKS true and names the setting", async () => {
    const data = folder("marfa-hf-data-");
    const refused = start(data, { MARFA_TEST_HOOKS: "true" });
    const code = await within(
      EXIT_BUDGET_MS,
      "the server exited",
      refused.exit,
    );
    expect(code).not.toBe(0);
    expect(refused.output()).toContain("MARFA_TEST_HOOKS");
    expect(refused.output()).not.toContain("Marfa server listening");

    // The witness: the same program, with the setting off, starts.
    const off = start(folder("marfa-hf-data-"), { MARFA_TEST_HOOKS: "false" });
    await listening(off);
    await stop(off);
  });

  it("refuses a release and names the setting, where a hooked server takes it", async () => {
    const refused = start(folder("marfa-hf-data-"), {
      MARFA_TEST_RELEASE: "1.4.0",
    });
    const code = await within(
      EXIT_BUDGET_MS,
      "the server exited",
      refused.exit,
    );
    expect(code).not.toBe(0);
    expect(refused.output()).toContain("MARFA_TEST_RELEASE");
    expect(refused.output()).not.toContain("Marfa server listening");

    // The witness: the same program, without the setting, starts.
    const plain = start(folder("marfa-hf-data-"));
    await listening(plain);
    await stop(plain);
  });

  it("refuses a tuning and names the setting, where a hooked server takes it", async () => {
    const refused = start(folder("marfa-hf-data-"), {
      MARFA_TEST_TUNING: "interval.audit-cleanup=5",
    });
    const code = await within(
      EXIT_BUDGET_MS,
      "the server exited",
      refused.exit,
    );
    expect(code).not.toBe(0);
    expect(refused.output()).toContain("MARFA_TEST_TUNING");
    expect(refused.output()).not.toContain("Marfa server listening");

    const hooked = await bootFreshServer("hook-free-tuning-witness", {
      MARFA_TEST_TUNING: "interval.audit-cleanup=5",
    });
    expect((await fetch(`${hooked.apiUrl}/health`)).status).toBe(200);
  });

  it("refuses a folder with no locks and a folder on a network share, naming each setting", async () => {
    for (const name of ["MARFA_TEST_NO_LOCKS", "MARFA_TEST_NETWORK_SHARE"]) {
      const refused = start(folder("marfa-hf-data-"), { [name]: "/nowhere" });
      const code = await within(
        EXIT_BUDGET_MS,
        "the server exited",
        refused.exit,
      );
      expect(code, name).not.toBe(0);
      expect(refused.output()).toContain(name);
      expect(refused.output()).not.toContain("Marfa server listening");
    }

    // The witness: the same program, without them, starts.
    const plain = start(folder("marfa-hf-data-"));
    await listening(plain);
    await stop(plain);
  });

  it("names the contract of its document at the root, in the document it serves and in a header, as a release build does", async () => {
    const committed = JSON.parse(
      readFileSync(resolve(process.cwd(), "../openapi.json"), "utf8"),
    ) as { info: { version: string } };
    const free = start(folder("marfa-hf-data-"));
    await listening(free);
    try {
      const root = await readOverSocket(free.socket, "/");
      const document = await readOverSocket(free.socket, "/openapi.json");
      expect(root.status).toBe(200);
      expect(document.status).toBe(200);
      expect(String(root.body.contract)).toBe(committed.info.version);
      expect((document.body.info as { version: string }).version).toBe(
        committed.info.version,
      );
      expect(root.contract).toBe(committed.info.version);
      expect(document.contract).toBe(committed.info.version);
    } finally {
      await stop(free);
    }
  });

  it("serves no clock or fault route on its private socket, where a hooked server serves them", async () => {
    const hooked = await bootFreshServer("hook-free-witness");
    const routes = [
      ["GET", "/_control/test/clock"],
      ["GET", "/_control/test/faults"],
    ] as const;
    for (const [method, path] of routes) {
      const served = await controlRequest(hooked.controlSocket, path, {
        method,
      });
      expect(served.status, path).toBe(200);
    }

    const free = start(folder("marfa-hf-data-"));
    await listening(free);
    try {
      for (const [method, path] of routes) {
        const answer = await controlRequest(free.socket, path, { method });
        expect(answer.status, path).toBe(404);
      }
      // The socket itself answers, so the 404 is the route's.
      expect((await controlRequest(free.socket, "/health")).status).toBe(200);
    } finally {
      await stop(free);
    }
  });

  it("starts a connector's sign-in at Google's own authorization address, where a hooked server's fault names another", async () => {
    const name = "signs-in";
    const bundle = connectorBundle(name, "signsin", name, {
      connector: connectorSection("signsin.entry", name, {
        settings: [
          { name: "client_id", label: "ID", kind: "text", required: true },
          {
            name: "client_secret",
            label: "Secret",
            kind: "text",
            secret: true,
            required: true,
          },
          {
            name: "token",
            label: "Token",
            kind: "text",
            secret: true,
            required: false,
          },
        ],
        sign_in: {
          kind: "oauth2",
          provider: "google",
          scopes: ["openid"],
          client_id_setting: "client_id",
          client_secret_setting: "client_secret",
          token_setting: "token",
        },
      }),
    });
    const startAt = async (baseUrl: string, socket: string) => {
      const local = new MarfaClient({ baseUrl, controlSocket: socket });
      const minted = await local.createKey({
        label: "signs in",
        source: "hook-free-sign-in",
        permissions: ["schema.write", "connectors.manage"],
        type_permissions: { "*": "write" },
      });
      expect(minted.status, JSON.stringify(minted.error)).toBe(201);
      const owner = new MarfaClient({ baseUrl, apiKey: minted.data.key });
      expect((await owner.installPlugin(bundle)).status).toBe(201);
      const set = await owner.setConnectorSettings(name, {
        client_id: "an-id.apps.googleusercontent.com",
        client_secret: "a-secret",
      });
      expect(set.status, JSON.stringify(set.error)).toBe(200);
      const started = await owner.startConnectorSignIn(name);
      expect(started.status, JSON.stringify(started.error)).toBe(201);
      const url = new URL(started.data.url as string);
      return `${url.origin}${url.pathname}`;
    };

    // The witness: a hooked server's fault moves the address.
    const hooked = await bootFreshServer("hook-free-sign-in-witness");
    await hooked.setFault("sign-in-provider=http://127.0.0.1:9");
    expect(await startAt(hooked.apiUrl, hooked.controlSocket)).toBe(
      "http://127.0.0.1:9/authorize",
    );

    const free = start(folder("marfa-hf-data-"));
    await listening(free);
    try {
      const port = /listening on port (\d+)/.exec(free.output())?.[1];
      expect(port, free.output()).toBeDefined();
      expect(await startAt(`http://127.0.0.1:${port}`, free.socket)).toBe(
        "https://accounts.google.com/o/oauth2/v2/auth",
      );
      const fault = await controlRequest(free.socket, "/_control/test/faults", {
        method: "PUT",
        body: { name: "sign-in-provider", arg: "http://127.0.0.1:9" },
      });
      expect(fault.status).toBe(404);
    } finally {
      await stop(free);
    }
  });
});

describe("a server whose test hooks are off", () => {
  it("takes no default of a stored setting from the environment", async () => {
    const free = start(folder("marfa-hf-data-"), {
      MARFA_TRASH_RETENTION_DAYS: "5",
    });
    await listening(free);
    try {
      const listed = await controlRequest(free.socket, "/config/settings");
      expect(listed.status).toBe(200);
      const entry = (
        listed.body.data as { key: string; value: unknown; default: unknown }[]
      ).find((row) => row.key === "trash_retention_days");
      expect(entry).toMatchObject({ value: 60, default: 60 });
    } finally {
      await stop(free);
    }
  });
});

describe("the environment names a server does not read", () => {
  const warned = (output: string, name: string) =>
    output
      .split("\n")
      .filter((line) => line.includes('"level":"warn"') && line.includes(name));

  it("warns once of each MARFA_ variable it does not read, names the setting it is near, and starts", async () => {
    const value = "leftover-value-never-logged";
    const free = start(folder("marfa-hf-data-"), {
      MARFA_BLOB_CLEANUP_GRACE_MS: value,
      MARFA_BLOB_PATHH: value,
      MARFA_NOT_ANY_SETTING_AT_ALL: value,
      MARFA_API_KEY: value,
      MARFA_PORT: "0",
    });
    await listening(free);
    await stop(free);
    const output = free.output();

    const [grace] = warned(output, "MARFA_BLOB_CLEANUP_GRACE_MS");
    expect(warned(output, "MARFA_BLOB_CLEANUP_GRACE_MS")).toHaveLength(1);
    expect(grace).toContain("blob_cleanup_grace_seconds");
    expect(grace).toContain("a stored setting");
    expect(grace).toContain("PATCH /config");
    // A server that ignores seed names never offers one as the correction.
    expect(grace).not.toContain("MARFA_BLOB_CLEANUP_GRACE_SECONDS");
    const [blobs] = warned(output, "MARFA_BLOB_PATHH");
    expect(warned(output, "MARFA_BLOB_PATHH")).toHaveLength(1);
    expect(blobs).toContain("did you mean MARFA_BLOB_PATH?");
    const [stray] = warned(output, "MARFA_NOT_ANY_SETTING_AT_ALL");
    expect(warned(output, "MARFA_NOT_ANY_SETTING_AT_ALL")).toHaveLength(1);
    expect(stray).not.toContain("did you mean");
    expect(output).not.toContain(value);

    // The witnesses: a name the server reads, and one the command line reads, draw none.
    expect(warned(output, "MARFA_PORT")).toEqual([]);
    expect(warned(output, "MARFA_API_KEY")).toEqual([]);
  });

  it("refuses a variable a letter from the name of a secret, which the server would replace, and starts without it", async () => {
    const data = folder("marfa-hf-data-");
    for (const [wrong, meant] of [
      ["MARFA_AUTH_SECRT", "MARFA_AUTH_SECRET"],
      ["marfa_key_salt", "MARFA_KEY_SALT"],
      ["MARF_AUTH_SECRET", "MARFA_AUTH_SECRET"],
      ["MRFA_KEY_SALT", "MARFA_KEY_SALT"],
      ["MARFA-AUTH-SECRET", "MARFA_AUTH_SECRET"],
    ] as const) {
      const refused = start(data, { [wrong]: randomBytes(32).toString("hex") });
      const code = await within(
        EXIT_BUDGET_MS,
        "the server exited",
        refused.exit,
      );
      expect(code, wrong).not.toBe(0);
      expect(refused.output(), wrong).toContain(wrong);
      expect(refused.output(), wrong).toContain(meant);
      expect(refused.output(), wrong).not.toContain("Marfa server listening");
    }
    expect(existsSync(resolve(data, "marfa.secrets"))).toBe(false);

    // The witness: the same variable, spelled as the server reads it, starts.
    const spelled = start(data, {
      MARFA_AUTH_SECRET: randomBytes(32).toString("hex"),
    });
    await listening(spelled);
    await stop(spelled);
  });

  it("starts, and warns of the near name, when the secret itself is set", async () => {
    const data = folder("marfa-hf-data-");
    const secret = randomBytes(32).toString("hex");
    const run = start(data, {
      MARFA_AUTH_SECRET: secret,
      MARF_AUTH_SECRET: randomBytes(32).toString("hex"),
      MARFA_AUTH_SECRT: randomBytes(32).toString("hex"),
    });
    await listening(run);
    await stop(run);
    const output = run.output();
    expect(warned(output, "MARFA_AUTH_SECRT")).toHaveLength(1);
    expect(output).not.toContain(secret);
  });

  it("logs no warning when another setting refuses the start", async () => {
    const run = start(folder("marfa-hf-data-"), {
      MARFA_NOT_ANY_SETTING_AT_ALL: "x",
      MARFA_PORT: "not-a-port",
    });
    const code = await within(EXIT_BUDGET_MS, "the server exited", run.exit);
    expect(code).not.toBe(0);
    expect(warned(run.output(), "MARFA_NOT_ANY_SETTING_AT_ALL")).toEqual([]);
    expect(run.output()).toContain("MARFA_PORT");
  });
});

describe("the secrets of a server that was not configured by hand", () => {
  const secretsOf = (data: string) => resolve(data, "marfa.secrets");

  function lines(data: string): Record<string, string> {
    return Object.fromEntries(
      readFileSync(secretsOf(data), "utf8")
        .split("\n")
        .filter((line) => line !== "")
        .map((line) => line.split("=") as [string, string]),
    );
  }

  it("generates both into a file only its owner can read, and keeps them across a restart", async () => {
    const data = folder("marfa-hf-data-");
    const first = start(data);
    await listening(first);
    await stop(first);
    const generated = lines(data);
    expect(Object.keys(generated).sort()).toEqual(["auth_secret", "key_salt"]);
    expect(generated.key_salt).toMatch(PLAIN_SECRET);
    expect(generated.auth_secret).toMatch(PLAIN_SECRET);
    expect(generated.key_salt).not.toBe(generated.auth_secret);
    expect(statSync(secretsOf(data)).mode & 0o777).toBe(0o600);

    const written = readFileSync(secretsOf(data));
    const second = start(data);
    await listening(second);
    await stop(second);
    expect(readFileSync(secretsOf(data)).equals(written)).toBe(true);
  });

  it("writes only the secret the environment does not give, and none when it gives both", async () => {
    const given = randomBytes(32).toString("hex");
    const half = folder("marfa-hf-data-");
    const partial = start(half, { MARFA_KEY_SALT: given });
    await listening(partial);
    await stop(partial);
    const kept = lines(half);
    expect(Object.keys(kept)).toEqual(["auth_secret"]);
    expect(Object.values(kept).join()).not.toContain(given);

    const whole = folder("marfa-hf-data-");
    const both = start(whole, {
      MARFA_KEY_SALT: given,
      MARFA_AUTH_SECRET: randomBytes(32).toString("hex"),
    });
    await listening(both);
    await stop(both);
    expect(existsSync(secretsOf(whole))).toBe(false);
  });

  it("uses the secret in the file, and refuses to replace a file that was lost", async () => {
    const data = folder("marfa-hf-data-");
    const first = start(data);
    await listening(first);
    await stop(first);
    expect(existsSync(resolve(data, "marfa.db"))).toBe(true);

    const salt = randomBytes(32).toString("hex");
    const auth = randomBytes(32).toString("hex");
    writeFileSync(secretsOf(data), `key_salt=${salt}\nauth_secret=${auth}\n`, {
      mode: 0o600,
    });
    const second = start(data);
    await listening(second);
    await stop(second);
    expect(lines(data)).toEqual({ key_salt: salt, auth_secret: auth });

    // The database is there and the file is not: not a first start.
    rmSync(secretsOf(data));
    const refused = start(data);
    const code = await within(
      EXIT_BUDGET_MS,
      "the server exited",
      refused.exit,
    );
    expect(code).not.toBe(0);
    expect(refused.output()).toContain("MARFA_KEY_SALT");
    expect(refused.output()).not.toContain("Marfa server listening");
    expect(existsSync(secretsOf(data))).toBe(false);

    // The witness: the owner who gives the salt is let in.
    const restored = start(data, { MARFA_KEY_SALT: salt });
    await listening(restored);
    await stop(restored);
  });

  /** The names of an archive's entries and all its text, line files unzipped. */
  function readable(archive: Uint8Array): { names: string[]; text: string } {
    const entries = listEntries(archive);
    return {
      names: entries.map((entry) => entry.name),
      text: entries
        .map((entry) =>
          entry.name.endsWith(".gz")
            ? gunzipSync(entry.body).toString("utf8")
            : entry.body.toString("latin1"),
        )
        .join("\n"),
    };
  }

  /** An export of a running server, taken with a key the private socket mints. */
  async function exportsOf(run: Run): Promise<{
    archive: Uint8Array;
    lines: string;
    instanceId: string;
  }> {
    const port = /listening on port (\d+)/.exec(run.output())?.[1];
    expect(port, run.output()).toBeDefined();
    const baseUrl = `http://127.0.0.1:${port}`;
    const local = new MarfaClient({ baseUrl, controlSocket: run.socket });
    const minted = await local.createKey({
      label: "reaches everything",
      source: "secrets-export",
    });
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    const client = new MarfaClient({ baseUrl, apiKey: minted.data.key });
    const note = await client.createItem({
      type: "core.note",
      properties: { body: "an item for the export to carry" },
    });
    expect(note.ok, JSON.stringify(note.error)).toBe(true);
    const archive = await client.exportArchive({});
    expect(archive.status).toBe(200);
    const lines = await client.exportItems({});
    expect(lines.status).toBe(200);
    const manifest = JSON.parse(
      readEntry(archive.data, "manifest.json") ?? "{}",
    ) as { instance_id: string };
    return {
      archive: archive.data,
      lines: lines.data,
      instanceId: manifest.instance_id,
    };
  }

  it("leaves marfa.secrets out of an export, whether the file was generated or the secrets came from the environment", async () => {
    const generated = folder("marfa-hf-data-");
    const first = start(generated);
    await listening(first);
    const fromFile = lines(generated);
    const fromFileExport = await exportsOf(first);
    await stop(first);

    const given = {
      MARFA_KEY_SALT: randomBytes(32).toString("hex"),
      MARFA_AUTH_SECRET: randomBytes(32).toString("hex"),
    };
    const environment = folder("marfa-hf-data-");
    const second = start(environment, given);
    await listening(second);
    const fromEnvironmentExport = await exportsOf(second);
    await stop(second);
    expect(existsSync(secretsOf(environment))).toBe(false);

    const cases = [
      { exported: fromFileExport, secrets: Object.values(fromFile) },
      { exported: fromEnvironmentExport, secrets: Object.values(given) },
    ];
    for (const { exported, secrets } of cases) {
      const { names, text } = readable(exported.archive);
      // The witnesses: the export carries the item and the instance's name,
      // so a search of its text could have found a secret.
      expect(text).toContain("an item for the export to carry");
      expect(text).toContain(exported.instanceId);
      expect(exported.lines).toContain("an item for the export to carry");
      expect(secrets).toHaveLength(2);
      expect(names).not.toContain("marfa.secrets");
      for (const secret of secrets) {
        expect(secret).toMatch(PLAIN_SECRET);
        expect(text).not.toContain(secret);
        expect(exported.lines).not.toContain(secret);
        expect(
          Buffer.from(exported.archive).includes(Buffer.from(secret)),
        ).toBe(false);
      }
    }
  });
});

describe("the files a server keeps", () => {
  function modes(root: string): [string, number][] {
    const found: [string, number][] = [[root, statSync(root).mode & 0o777]];
    for (const entry of readdirSync(root, { withFileTypes: true })) {
      const path = resolve(root, entry.name);
      if (entry.isDirectory()) found.push(...modes(path));
      else if (entry.isFile()) found.push([path, statSync(path).mode & 0o777]);
    }
    return found;
  }

  const reachable = (root: string) =>
    modes(root).filter(([, mode]) => (mode & 0o077) !== 0);

  async function written(run: Run): Promise<void> {
    const port = /listening on port (\d+)/.exec(run.output())?.[1];
    expect(port, run.output()).toBeDefined();
    const baseUrl = `http://127.0.0.1:${port}`;
    const local = new MarfaClient({ baseUrl, controlSocket: run.socket });
    const minted = await local.createKey({
      label: "keeps files",
      source: "private-files",
    });
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    const client = new MarfaClient({ baseUrl, apiKey: minted.data.key });
    const note = await client.createItem({
      type: "core.note",
      properties: { body: "an item for the database to hold" },
    });
    expect(note.ok, JSON.stringify(note.error)).toBe(true);
    const upload = await client.uploadBlob(
      new TextEncoder().encode("bytes for the files folder"),
      "text/plain",
    );
    expect(upload.ok, JSON.stringify(upload.error)).toBe(true);
  }

  it("keeps no file or folder in its data folder open to group or others, though it starts under umask 022", async () => {
    const data = folder("marfa-hf-data-");
    const run = start(data, {}, undefined, "022");
    await listening(run);
    await written(run);
    // The witnesses: the database, its log and the blob were made and are listed.
    const seen = modes(data).map(([path]) => path);
    expect(seen).toContain(resolve(data, "marfa.db"));
    expect(seen.some((path) => path.startsWith(resolve(data, "blobs/")))).toBe(
      true,
    );
    expect(seen.some((path) => path.endsWith("marfa.db-wal"))).toBe(true);
    expect(reachable(data)).toEqual([]);
    await stop(run);
    expect(reachable(data)).toEqual([]);
  });

  const mode = (path: string) => statSync(path).mode & 0o777;

  async function refusal(run: Run): Promise<number | null> {
    return within(EXIT_BUDGET_MS, "the server refused to start", run.exit);
  }

  it("makes a database and blob folder it owns private when an earlier start left them open", async () => {
    const data = folder("marfa-hf-data-");
    const first = start(data);
    await listening(first);
    await written(first);
    await stop(first);
    chmodSync(resolve(data, "marfa.db"), 0o644);
    chmodSync(resolve(data, "blobs"), 0o755);
    // The witness: before the second start, both are open.
    expect([
      mode(resolve(data, "marfa.db")),
      mode(resolve(data, "blobs")),
    ]).toEqual([0o644, 0o755]);
    const second = start(data);
    await listening(second);
    expect([
      mode(resolve(data, "marfa.db")),
      mode(resolve(data, "blobs")),
    ]).toEqual([0o600, 0o700]);
    await stop(second);
  });

  it("makes a database named by a file URI with an escaped path private when an earlier start left it open", async () => {
    const data = folder("marfa-hf-data-");
    const held = resolve(data, "uri data");
    mkdirSync(held, { mode: 0o700 });
    const settings = {
      MARFA_DATABASE_PATH: `file:${encodeURI(resolve(held, "marfa.db"))}`,
    };
    const first = start(data, settings);
    await listening(first);
    await stop(first);
    const database = resolve(held, "marfa.db");
    // The witness: the URI named the file with a space in its folder.
    expect(existsSync(database)).toBe(true);
    chmodSync(database, 0o644);
    const second = start(data, settings);
    await listening(second);
    expect(mode(database)).toBe(0o600);
    await stop(second);
  });

  it("leaves a shared folder that holds its database, and the other files there, as they were", async () => {
    const data = folder("marfa-hf-data-");
    const shared = resolve(data, "shared");
    mkdirSync(shared);
    chmodSync(shared, 0o755);
    const other = resolve(shared, "notes.txt");
    writeFileSync(other, "not the server's");
    chmodSync(other, 0o644);
    const run = start(data, {
      MARFA_DATABASE_PATH: resolve(shared, "marfa.db"),
    });
    await listening(run);
    await written(run);
    // The witness: the server keeps its database there, private.
    expect(mode(resolve(shared, "marfa.db"))).toBe(0o600);
    expect([mode(shared), mode(other)]).toEqual([0o755, 0o644]);
    await stop(run);
    expect([mode(shared), mode(other)]).toEqual([0o755, 0o644]);
  });

  it("names its release beside its database once it serves, and not before", async () => {
    const data = folder("marfa-hf-data-");
    const record = resolve(data, "marfa.db.release");
    writeFileSync(record, "0.0.1\n");
    chmodSync(record, 0o644);
    // A start that refuses leaves what an earlier release named.
    const refused = start(data, { MARFA_PORT: "soon" });
    expect(await refusal(refused), refused.output()).not.toBe(0);
    expect(readFileSync(record, "utf8")).toBe("0.0.1\n");
    // The witness: a start that serves replaces it with its own release, privately.
    const run = start(data);
    await listening(run);
    const port = /listening on port (\d+)/.exec(run.output())?.[1];
    expect(port, run.output()).toBeDefined();
    const answer = await fetch(`http://127.0.0.1:${port}/`);
    const { version } = (await answer.json()) as { version: string };
    await within(
      EXIT_BUDGET_MS,
      "the release was named",
      (async () => {
        while (readFileSync(record, "utf8") !== `${version}\n`) {
          await new Promise((again) => setTimeout(again, 20));
        }
      })(),
    );
    expect(mode(record)).toBe(0o600);
    await stop(run);
  });

  it("refuses to start on a blob folder that is a symbolic link, and leaves what it points to as it was", async () => {
    const data = folder("marfa-hf-data-");
    const outside = folder("marfa-hf-outside-");
    chmodSync(outside, 0o755);
    const linked = resolve(data, "blobs");
    symlinkSync(outside, linked);
    const run = start(data);
    expect(await refusal(run), run.output()).not.toBe(0);
    expect(run.output()).toContain(linked);
    expect(run.output()).toContain("symbolic link");
    expect(mode(outside)).toBe(0o755);
  });

  it("refuses to start on a blob folder named through a symbolic link with a trailing slash, and leaves what it points to as it was", async () => {
    const data = folder("marfa-hf-data-");
    const outside = folder("marfa-hf-outside-");
    chmodSync(outside, 0o755);
    const linked = resolve(data, "linked");
    symlinkSync(outside, linked);
    const run = start(data, { MARFA_BLOB_PATH: `${linked}/` });
    expect(await refusal(run), run.output()).not.toBe(0);
    expect(run.output()).toContain(linked);
    expect(run.output()).toContain("symbolic link");
    expect(mode(outside)).toBe(0o755);
  });

  it(
    "refuses to start through a symbolic link whose access control list lets another account remove it",
    ON_MACOS,
    async () => {
      const data = folder("marfa-hf-data-");
      const real = folder("marfa-hf-real-");
      const via = resolve(data, "via");
      symlinkSync(real, via);
      const settings = { MARFA_BLOB_PATH: resolve(via, "blobs") };
      // The witness: through the same link with nothing granted, the server starts.
      const first = start(data, settings);
      await listening(first);
      await stop(first);
      const granted = spawnSync("chmod", [
        "-h",
        "+a",
        "everyone allow delete",
        via,
      ]);
      expect(granted.status, granted.stderr.toString()).toBe(0);
      const run = start(data, settings);
      expect(await refusal(run), run.output()).not.toBe(0);
      expect(run.output()).toContain(via);
      expect(run.output()).toContain("access control list");
    },
  );

  it("refuses to start on a blob folder another account owns, and leaves it as it was", async () => {
    // As the system's administrator account, the server would own the folder.
    expect(process.getuid?.(), "the fixture runs as a superuser").not.toBe(0);
    const theirs = "/usr";
    const before = mode(theirs);
    // The witness: the folder is open to the server's account for reading.
    expect(before & 0o005).toBe(0o005);
    const run = start(folder("marfa-hf-data-"), { MARFA_BLOB_PATH: theirs });
    expect(await refusal(run), run.output()).not.toBe(0);
    expect(run.output()).toContain(theirs);
    expect(run.output()).toContain("belongs to another account");
    expect(mode(theirs)).toBe(before);
  });

  it("refuses to start when another account could write to a folder on the way to its blob folder, and leaves the blob folder as it was", async () => {
    const data = folder("marfa-hf-data-");
    const shared = resolve(data, "shared");
    const blobs = resolve(shared, "blobs");
    mkdirSync(blobs, { recursive: true });
    chmodSync(blobs, 0o755);
    chmodSync(shared, 0o777);
    const run = start(data, { MARFA_BLOB_PATH: blobs });
    expect(await refusal(run), run.output()).not.toBe(0);
    expect(run.output()).toContain(shared);
    expect(run.output()).toContain("written by another account");
    expect(mode(blobs)).toBe(0o755);
  });

  it("refuses to start with its database in a folder other accounts can add files to, and makes nothing there", async () => {
    const data = folder("marfa-hf-data-");
    const open = realpathSync("/tmp");
    // The witness: the system's temporary folder lets every account add files.
    expect(statSync(open).mode & 0o1777).toBe(0o1777);
    const database = resolve(
      open,
      `marfa-hf-${randomBytes(6).toString("hex")}.db`,
    );
    const run = start(data, { MARFA_DATABASE_PATH: database });
    expect(await refusal(run), run.output()).not.toBe(0);
    expect(run.output()).toContain(open);
    expect(run.output()).toContain("lets other accounts add files");
    expect(existsSync(database)).toBe(false);
  });

  function passOn(shared: string): void {
    const granted =
      process.platform === "darwin"
        ? spawnSync("chmod", [
            "+a",
            "everyone allow read,file_inherit,directory_inherit",
            shared,
          ])
        : spawnSync("setfacl", ["-d", "-m", "o::r", shared]);
    expect(granted.status, granted.stderr.toString()).toBe(0);
  }

  it("refuses to start in a database folder that passes access on to another account, and makes nothing there, not even its control socket's folder", async () => {
    const data = folder("marfa-hf-data-");
    const shared = resolve(data, "shared");
    mkdirSync(shared, { mode: 0o700 });
    passOn(shared);
    const run = start(
      data,
      { MARFA_DATABASE_PATH: resolve(shared, "marfa.db") },
      null,
    );
    expect(await refusal(run), run.output()).not.toBe(0);
    expect(run.output()).toContain(shared);
    expect(run.output()).toContain("passes access");
    expect(readdirSync(shared)).toEqual([]);
  });

  it("refuses a blob folder that is the folder holding its database, or one above it, and leaves that folder as it was", async () => {
    const data = folder("marfa-hf-data-");
    const shared = resolve(data, "shared");
    mkdirSync(shared);
    const other = resolve(shared, "notes.txt");
    writeFileSync(other, "not the server's");
    chmodSync(other, 0o644);
    chmodSync(shared, 0o755);
    const database = resolve(shared, "marfa.db");
    // The witness: with a blob folder beside it, the server starts and leaves the folder open.
    const first = start(data, { MARFA_DATABASE_PATH: database });
    await listening(first);
    await stop(first);
    expect([mode(shared), mode(other)]).toEqual([0o755, 0o644]);
    for (const blobs of [shared, data]) {
      const run = start(data, {
        MARFA_DATABASE_PATH: database,
        MARFA_BLOB_PATH: blobs,
      });
      expect(await refusal(run), run.output()).not.toBe(0);
      expect(run.output()).toContain(`${blobs} holds the database`);
      expect([mode(shared), mode(other)]).toEqual([0o755, 0o644]);
    }
  });

  it("starts with an in-memory database from a folder other accounts can add files to, and makes nothing there", async () => {
    const open = folder("marfa-hf-open-");
    chmodSync(open, 0o777);
    const blobs = resolve(folder("marfa-hf-data-"), "blobs");
    // The witness: a database file in that folder is refused.
    const refused = start(open, {
      MARFA_DATABASE_PATH: resolve(open, "marfa.db"),
      MARFA_BLOB_PATH: blobs,
    });
    expect(await refusal(refused), refused.output()).not.toBe(0);
    expect(refused.output()).toContain(open);
    const run = start(open, {
      MARFA_DATABASE_PATH: ":memory:",
      MARFA_BLOB_PATH: blobs,
    });
    await listening(run);
    await stop(run);
    expect(readdirSync(open)).toEqual([]);
  });

  it("refuses to make its blob folder in a folder that passes access on to another account, and makes nothing there", async () => {
    const data = folder("marfa-hf-data-");
    const shared = resolve(data, "shared");
    mkdirSync(shared, { mode: 0o700 });
    passOn(shared);
    const run = start(data, { MARFA_BLOB_PATH: resolve(shared, "blobs") });
    expect(await refusal(run), run.output()).not.toBe(0);
    expect(run.output()).toContain(shared);
    expect(run.output()).toContain("passes access");
    expect(readdirSync(shared)).toEqual([]);
  });
});
