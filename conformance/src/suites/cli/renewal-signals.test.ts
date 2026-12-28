import { spawn } from "node:child_process";
import type { ChildProcess } from "node:child_process";
import { createServer } from "node:http";
import type { Server, ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";
import { createServer as createSocketServer } from "node:net";
import { setTimeout as sleep } from "node:timers/promises";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  approvedApp,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { keepInKeychain, ownKeychain } from "../../utils/keychain.js";
import { ON_MACOS } from "../../utils/platform.js";
import { stopChildAtCleanup, tempFolder } from "../../utils/temp-folder.js";
import { pollUntil } from "../../utils/wait.js";
import { requireBinary } from "./harness.js";

type Fate = "answer" | "hold" | "cut" | "garble" | "gateway";

/** Stands before the real server and decides what becomes of the answer to a renewal once the server has given it. */
class Relay {
  fate: Fate = "answer";
  renewals = 0;
  /** Takes the body of each renewal the server granted, whatever becomes of it on the way back. */
  renewed: (body: string) => void = () => {};
  private readonly held: (() => void)[] = [];

  private constructor(
    private readonly listener: Server,
    readonly url: string,
  ) {}

  static async before(target: string): Promise<Relay> {
    const listener = createServer((request, response) => {
      void (async () => {
        const chunks: Buffer[] = [];
        for await (const chunk of request) chunks.push(Buffer.from(chunk));
        const headers = new Headers();
        for (const name of ["authorization", "content-type"]) {
          const value = request.headers[name];
          if (typeof value === "string") headers.set(name, value);
        }
        const upstream = await fetch(`${target}${request.url ?? "/"}`, {
          method: request.method,
          headers,
          ...(chunks.length === 0 ? {} : { body: Buffer.concat(chunks) }),
        });
        const body = await upstream.text();
        const answer = () => {
          pass(response, upstream, body);
        };
        if (request.url !== "/oauth/token" || upstream.status !== 200) {
          answer();
          return;
        }
        relay.renewals += 1;
        relay.renewed(body);
        if (relay.fate === "answer") answer();
        else if (relay.fate === "cut") request.socket.destroy();
        else if (relay.fate === "garble") pass(response, upstream, "<html>");
        else if (relay.fate === "gateway")
          response.writeHead(502, { "content-type": "text/html" }).end("lost");
        else relay.held.push(answer);
      })();
    });
    await new Promise<void>((resolve) =>
      listener.listen(0, "127.0.0.1", resolve),
    );
    const { port } = listener.address() as AddressInfo;
    const relay = new Relay(listener, `http://127.0.0.1:${String(port)}`);
    return relay;
  }

  async holding(signal: AbortSignal): Promise<void> {
    await pollUntil(
      "the server's answer to the renewal",
      () => (this.held.length > 0 ? true : undefined),
      signal,
      10,
    );
  }

  release(): void {
    for (const answer of this.held.splice(0)) answer();
  }

  async stop(): Promise<void> {
    this.listener.closeAllConnections();
    await new Promise((resolve) => this.listener.close(resolve));
  }
}

function pass(response: ServerResponse, upstream: Response, body: string) {
  const contract = upstream.headers.get("x-marfa-contract");
  response.writeHead(upstream.status, {
    "content-type":
      upstream.headers.get("content-type") ?? "application/octet-stream",
    ...(contract === null ? {} : { "x-marfa-contract": contract }),
  });
  response.end(body);
}

async function closedPort(): Promise<number> {
  const listener = createSocketServer();
  await new Promise<void>((resolve) =>
    listener.listen(0, "127.0.0.1", resolve),
  );
  const { port } = listener.address() as AddressInfo;
  await new Promise((resolve) => listener.close(resolve));
  return port;
}

interface Ended {
  code: number | null;
  signal: NodeJS.Signals | null;
  stderr: string;
}

// A renewed sign-in is kept in a macOS keychain file of the fixture's own.
describe("a renewal of the kept sign-in", ON_MACOS, () => {
  let server: FreshServer;
  let relay: Relay;
  let keychain: ReturnType<typeof ownKeychain>;
  let home: string;
  // One sign-in serves many renewals: the server refuses an owner's eleventh device code lookup in fifteen minutes.
  let app: { clientId: string; refreshToken: string } | undefined;

  beforeAll(async () => {
    server = await bootFreshServer("cli-renewal-signals");
    keychain = ownKeychain("marfa-cli-renewal-keychain-");
    home = tempFolder("marfa-cli-renewal-home-");
  }, FRESH_SERVER_TIMEOUT_MS);

  afterEach(async () => {
    await relay?.stop();
  });

  afterAll(async () => {
    keychain?.remove();
    await server?.stop();
  }, FRESH_SERVER_TIMEOUT_MS);

  async function signedIn(
    tokenEndpoint?: string,
  ): Promise<{ clientId: string; refreshToken: string }> {
    relay = await Relay.before(server.apiUrl);
    if (app === undefined) {
      const { clientId, refreshToken } = await approvedApp(server, [
        "*:read",
        "offline_access",
      ]);
      if (refreshToken === undefined) throw new Error("no refresh token");
      app = { clientId, refreshToken };
    }
    const { clientId, refreshToken } = app;
    relay.renewed = (body) => {
      const { refresh_token } = JSON.parse(body) as { refresh_token: string };
      app = { clientId, refreshToken: refresh_token };
    };
    keepInKeychain(keychain.path, relay.url, {
      kind: "token",
      access_token: "marfa_at_expired",
      refresh_token: refreshToken,
      // Long past, so the next command renews it.
      expires_at: 1,
      client_id: clientId,
      scope: "*:read offline_access",
      token_endpoint: tokenEndpoint ?? `${relay.url}/oauth/token`,
      revocation_endpoint: null,
    });
    return { clientId, refreshToken };
  }

  function list(): {
    child: ChildProcess;
    said: () => string;
    ended: Promise<Ended>;
  } {
    const env = Object.fromEntries(
      Object.entries(process.env).filter(
        ([name]) => !name.startsWith("MARFA_"),
      ),
    );
    const child = spawn(
      requireBinary(),
      ["--json", "--url", relay.url, "items", "list", "--limit", "1"],
      {
        env: { ...env, HOME: home, MARFA_KEYCHAIN: keychain.path },
        stdio: ["ignore", "ignore", "pipe"],
      },
    );
    stopChildAtCleanup(child);
    let stderr = "";
    child.stderr!.on("data", (chunk: Buffer) => (stderr += chunk.toString()));
    const ended = new Promise<Ended>((resolve, reject) => {
      child.on("error", reject);
      child.on("close", (code, signal) => {
        resolve({ code, signal, stderr });
      });
    });
    return { child, said: () => stderr, ended };
  }

  async function replays(): Promise<number> {
    const listed = await new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.managementKey,
    }).listAudit({ action: "auth.refresh.replayed", limit: 200 });
    expect(listed.status).toBe(200);
    return listed.data.data.length;
  }

  it("keeps the renewed sign-in before it ends by SIGINT, SIGTERM or SIGHUP, so the next command works and no refresh token is replayed", async ({
    signal,
  }) => {
    for (const sent of [null, "SIGINT", "SIGTERM", "SIGHUP"] as const) {
      const { clientId, refreshToken } = await signedIn();
      const before = await replays();
      relay.fate = "hold";
      const first = list();
      await relay.holding(signal);
      if (sent !== null) first.child.kill(sent);
      relay.release();
      const ended = await first.ended;
      // With no signal, the witness that this path keeps the new pair.
      expect(
        { code: ended.code, signal: ended.signal },
        `${String(sent)}: ${ended.stderr}`,
      ).toEqual({ code: sent === null ? 0 : null, signal: sent });

      relay.fate = "answer";
      const next = await list().ended;
      expect(next.code, `${String(sent)}: ${next.stderr}`).toBe(0);
      expect(relay.renewals, String(sent)).toBe(1);
      expect(await replays(), String(sent)).toBe(before);

      // The witness: the refresh token kept before the renewal is spent, and sending it again is seen.
      const spent = await fetch(`${server.apiUrl}/oauth/token`, {
        method: "POST",
        body: new URLSearchParams({
          grant_type: "refresh_token",
          refresh_token: refreshToken,
          client_id: clientId,
        }),
      });
      expect(spent.status).toBe(400);
      expect(await replays(), String(sent)).toBe(before + 1);
      // The replay ended the sign-in.
      app = undefined;
      await relay.stop();
    }
  });

  it("ends at once on a second signal while the server has not answered the renewal", async ({
    signal,
  }) => {
    for (const sent of ["SIGINT", "SIGTERM"] as const) {
      await signedIn();
      relay.fate = "hold";
      const { child, ended } = list();
      await relay.holding(signal);
      child.kill(sent);
      // A repeat within a tenth of a second is one request delivered twice, so the second waits longer than that.
      await sleep(500);
      expect(child.exitCode, sent).toBeNull();
      expect(
        child.signalCode,
        `${sent} did not wait for the renewal`,
      ).toBeNull();
      child.kill(sent);
      // The answer is never released, so only the second signal can end it.
      expect(await ended).toMatchObject({ code: null, signal: sent });
      await relay.stop();
    }
  });

  it("says why it waits once a signal is held for a renewal, and nothing without one", async ({
    signal,
  }) => {
    for (const sent of [null, "SIGINT"] as const) {
      await signedIn();
      relay.fate = "hold";
      const { child, said, ended } = list();
      await relay.holding(signal);
      expect(said()).toBe("");
      if (sent !== null) {
        child.kill(sent);
        await pollUntil(
          "the line that says why the command waits",
          () => (said().endsWith("\n") ? true : undefined),
          signal,
          10,
        );
      }
      relay.release();
      const { stderr } = await ended;
      if (sent === null) expect(stderr).toBe("");
      else {
        expect(stderr).toMatch(/^[^\n]+\n$/);
        for (const part of ["sign-in", "90 seconds", "again", "marfa login"])
          expect(stderr).toContain(part);
      }
      await relay.stop();
    }
  });

  it("says the sign-in may have ended and names marfa login when a renewal that was sent brings back no answer, one it cannot read or a gateway's 5xx, and not when no connection was made", async () => {
    for (const [fate, code] of [
      ["cut", "network"],
      ["garble", "decoding"],
      ["gateway", "unnamed_answer"],
    ] as const) {
      await signedIn();
      relay.fate = fate;
      const failed = await list().ended;
      expect(relay.renewals, fate).toBe(1);
      expect(failed.code, failed.stderr).toBe(3);
      const { error } = JSON.parse(failed.stderr) as {
        error: { code: string; message: string };
      };
      expect(error.code).toBe(code);
      expect(error.message).toContain("sign-in may have ended");
      expect(error.message).toContain("marfa login");
      await relay.stop();
    }

    await signedIn(
      `http://127.0.0.1:${String(await closedPort())}/oauth/token`,
    );
    const refused = await list().ended;
    expect(relay.renewals).toBe(0);
    expect(refused.code, refused.stderr).toBe(3);
    const unmade = JSON.parse(refused.stderr) as {
      error: { code: string; message: string };
    };
    expect(unmade.error.code).toBe("network");
    expect(unmade.error.message).not.toContain("may have ended");
    expect(unmade.error.message).not.toContain("marfa login");
  });
});
