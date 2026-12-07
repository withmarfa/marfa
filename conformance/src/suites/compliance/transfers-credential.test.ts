import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { Transfer } from "../../client/types.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { HOUR_MS } from "../../utils/moved-clock.js";
import {
  issuerOrigin,
  registerApp,
  signIn,
  connect,
  token,
  type App,
} from "../../utils/signed-in.js";
import {
  bookType,
  clientOf,
  ENDED,
  HOLD,
  itemsOf,
  settled,
  sourceOf,
  start,
} from "../../utils/transfers.js";

// A server of its own: an app's token needs the owner's approval, and a held runner and a moved clock reach every transfer on the instance.
let server: FreshServer;
let origin: string;
let cookie: string;
let client: MarfaClient;
let book: string;

const ROWS = 40;
const PROGRESS = "hold:transfer:progress";

function many(rows: number): string {
  const lines = ["ID,Title"];
  for (let at = 1; at <= rows; at++)
    lines.push(`${String(at)},Book ${String(at)}`);
  return `${lines.join("\n")}\n`;
}

const name = (label: string): string => `${label}-${randomUUID()}`;

const writing = (as: string) => ({
  type: book,
  name: as,
  match_key: "ID",
  content: many(ROWS),
  format: "csv" as const,
  confirm: true,
});

const maintainer = (): MarfaClient =>
  new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.managementKey });

const asToken = (accessToken: string): MarfaClient =>
  new MarfaClient({ baseUrl: server.apiUrl, apiKey: accessToken });

interface Approved {
  app: App;
  accessToken: string;
  refreshToken: string;
}

async function approved(scope: string): Promise<Approved> {
  const app = await registerApp(server, scope);
  const issued = await connect(server, origin, cookie, app, scope);
  expect(issued.access_token).toBeTruthy();
  expect(issued.refresh_token).toBeTruthy();
  return {
    app,
    accessToken: issued.access_token!,
    refreshToken: issued.refresh_token!,
  };
}

async function refreshedTo(held: Approved, scope: string): Promise<string> {
  const answer = await token(server, {
    grant_type: "refresh_token",
    refresh_token: held.refreshToken,
    client_id: held.app.clientId,
    scope,
  });
  expect(answer.status, JSON.stringify(answer.body)).toBe(200);
  expect(answer.body.scope).toBe(scope);
  return answer.body.access_token!;
}

async function revokeToken(held: Approved, accessToken: string): Promise<void> {
  const response = await fetch(`${server.apiUrl}/oauth/revoke`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      token: accessToken,
      client_id: held.app.clientId,
    }),
  });
  expect(response.status).toBe(200);
}

async function mintedKey(label: string): Promise<{ id: string; key: string }> {
  const minted = await controlRequest(server.controlSocket, "/keys", {
    method: "POST",
    body: {
      label,
      source: label,
      type_permissions: { [book]: "write" },
      edge_permissions: {},
      metadata_permissions: {},
      permissions: [],
    },
  });
  expect(minted.status, JSON.stringify(minted.body)).toBe(201);
  return { id: minted.body.id as string, key: minted.body.key as string };
}

// The runner takes one transfer at a time, so a later transfer reaching previewed shows the earlier one ended. A cancel of an ended transfer answers it unchanged, which is how a transfer whose credential is gone is read.
async function waitEnded(id: string, signal: AbortSignal): Promise<Transfer> {
  const sentinel = await start(client, {
    type: book,
    name: name("sentinel"),
    match_key: "ID",
    content: many(1),
    format: "csv",
  });
  await settled(client, sentinel.id, ["previewed"], signal);
  expect((await client.cancelTransfer(sentinel.id)).status).toBe(200);
  const answer = await maintainer().cancelTransfer(id);
  expect(answer.status).toBe(200);
  expect(ENDED).toContain(answer.data.phase);
  return answer.data;
}

beforeAll(async () => {
  server = await bootFreshServer("transfers-credential");
  origin = await issuerOrigin(server);
  cookie = await signIn(server, origin);
  client = clientOf(server);
  book = await bookType(client, "xfer-cred");
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

describe("a transfer an app's access token starts", () => {
  it("writes with the scopes of the access token that started it, and a token refreshed to read only writes nothing", async ({
    signal,
  }) => {
    const held = await approved(`${book}:write offline_access`);

    // The witness: the token the owner approved to write does write.
    const wide = name("wide");
    const written = await start(asToken(held.accessToken), writing(wide));
    const done = await settled(
      asToken(held.accessToken),
      written.id,
      ENDED,
      signal,
    );
    expect(done.phase).toBe("completed");
    expect(done.progress.created).toBe(ROWS);
    expect(await itemsOf(client, book, sourceOf(book, wide))).toHaveLength(
      ROWS,
    );

    const readOnly = await refreshedTo(held, `${book}:read`);
    const narrow = name("narrow");
    const refused = await start(asToken(readOnly), writing(narrow));
    const ended = await settled(asToken(readOnly), refused.id, ENDED, signal);
    // The API refuses the token's one write, so every record is listed as failed.
    expect(ended.progress.created).toBe(0);
    expect(ended.progress.failed).toBe(ROWS);
    expect(ended.report?.complete).toBe(false);
    expect(await itemsOf(client, book, sourceOf(book, narrow))).toEqual([]);
  });

  it("sends nothing more once its access token is revoked while it writes", async ({
    signal,
  }) => {
    const held = await approved(`${book}:write offline_access`);
    const as = name("token-revoked");
    await server.setFault(HOLD.betweenWrites);
    const made = await start(asToken(held.accessToken), writing(as));
    await server.waitForHold(HOLD.betweenWrites, signal);
    await revokeToken(held, held.accessToken);
    await server.clearFault(HOLD.betweenWrites);

    const ended = await waitEnded(made.id, signal);
    expect(ended.phase).toBe("failed");
    expect(ended.error?.code).toBe("credential_revoked");
    expect(ended.progress.sent).toBe(0);
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });
});

describe("a write whose progress is being saved", () => {
  it("is sent when nothing comes during the save, and not sent when a cancel comes during it", async ({
    signal,
  }) => {
    // The witness: released with nothing queued behind the save, the write goes out.
    const sent = name("save-sent");
    await server.setFault(PROGRESS);
    const witness = await start(client, writing(sent));
    await server.waitForHold(PROGRESS, signal);
    await server.clearFault(PROGRESS);
    expect((await settled(client, witness.id, ENDED, signal)).phase).toBe(
      "completed",
    );
    expect(await itemsOf(client, book, sourceOf(book, sent))).toHaveLength(
      ROWS,
    );

    const as = name("save-canceled");
    await server.setFault(PROGRESS);
    const made = await start(client, writing(as));
    await server.waitForHold(PROGRESS, signal);
    const canceling = client.cancelTransfer(made.id);
    await server.waitForQueuedWrite("transfers.cancel", signal);
    await server.clearFault(PROGRESS);
    const answer = await canceling;
    expect(answer.status).toBe(200);
    expect(answer.data.phase).toBe("canceled");
    expect(answer.data.progress.sent).toBe(0);
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });

  it("is not sent when the key that started the transfer is revoked during the save", async ({
    signal,
  }) => {
    const minted = await mintedKey(`xfer-save-key-${randomUUID()}`);
    const as = name("save-key-revoked");
    await server.setFault(PROGRESS);
    const made = await start(
      new MarfaClient({ baseUrl: server.apiUrl, apiKey: minted.key }),
      writing(as),
    );
    await server.waitForHold(PROGRESS, signal);
    const revoking = maintainer().revokeKey(minted.id);
    await server.waitForQueuedWrite("key.revoke", signal);
    await server.clearFault(PROGRESS);
    expect((await revoking).ok).toBe(true);

    const ended = await waitEnded(made.id, signal);
    expect(ended.phase).toBe("failed");
    expect(ended.error?.code).toBe("credential_revoked");
    expect(ended.progress.sent).toBe(0);
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });

  it("is not sent when the access token that started the transfer is revoked during the save", async ({
    signal,
  }) => {
    const held = await approved(`${book}:write offline_access`);
    const as = name("save-token-revoked");
    await server.setFault(PROGRESS);
    const made = await start(asToken(held.accessToken), writing(as));
    await server.waitForHold(PROGRESS, signal);
    const revoking = revokeToken(held, held.accessToken);
    await server.waitForQueuedWrite("auth.token.revoked", signal);
    await server.clearFault(PROGRESS);
    await revoking;

    const ended = await waitEnded(made.id, signal);
    expect(ended.phase).toBe("failed");
    expect(ended.error?.code).toBe("credential_revoked");
    expect(ended.progress.sent).toBe(0);
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });
});

describe("a transfer whose access token expires", () => {
  it("sends nothing more once the access token that started it expires while it writes", async ({
    signal,
  }) => {
    const held = await approved(`${book}:write offline_access`);
    const as = name("token-expired");
    await server.setFault(HOLD.betweenWrites);
    const made = await start(asToken(held.accessToken), writing(as));
    await server.waitForHold(HOLD.betweenWrites, signal);
    // An access token lasts an hour, so the clock passes its end while the runner is held.
    await server.advanceClock(HOUR_MS);
    await server.clearFault(HOLD.betweenWrites);

    const ended = await waitEnded(made.id, signal);
    expect(ended.phase).toBe("failed");
    expect(ended.error?.code).toBe("credential_revoked");
    expect(ended.progress.sent).toBe(0);
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });
});
