import { randomUUID } from "node:crypto";
import {
  afterAll,
  beforeAll,
  describe,
  expect,
  it,
  onTestFinished,
} from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TransferImport, TransferStatus } from "../../client/types.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { HOUR_MS, MINUTE_MS, runJob } from "../../utils/moved-clock.js";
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
  endedExport,
  ENDED,
  HOLD,
  itemsOf,
  settled,
  sourceOf,
  start,
  startExport,
} from "../../utils/transfers.js";

// A server of its own: an app's token needs the owner's approval, and a held runner and a moved clock reach every transfer on the instance.
let server: FreshServer;
let origin: string;
let cookie: string;
let client: MarfaClient;
let book: string;

const ROWS = 40;
const MOST_OPEN = 4;
const PROGRESS = "hold:transfer:progress";

function many(rows: number): string {
  const lines = ["ID,Title"];
  for (let at = 1; at <= rows; at++)
    lines.push(`${String(at)},Book ${String(at)}`);
  return `${lines.join("\n")}\n`;
}

const name = (label: string): string => `${label}-${randomUUID()}`;

const importing = (as: string, confirm: boolean): TransferImport => ({
  type: book,
  name: as,
  match_key: "ID",
  content: many(ROWS),
  format: "csv",
  confirm,
});

const writing = (as: string): TransferImport => importing(as, true);
const previewing = (as: string): TransferImport => importing(as, false);

const maintainer = (): MarfaClient =>
  new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.managementKey });

const asToken = (accessToken: string): MarfaClient =>
  new MarfaClient({ baseUrl: server.apiUrl, apiKey: accessToken });

interface Approved {
  app: App;
  accessToken: string;
  refreshToken: string;
}

const WRITE_SCOPE = (): string => `${book}:write offline_access`;

async function signedIn(app: App, scope: string): Promise<Approved> {
  const issued = await connect(server, origin, cookie, app, scope);
  expect(issued.access_token).toBeTruthy();
  expect(issued.refresh_token).toBeTruthy();
  return {
    app,
    accessToken: issued.access_token!,
    refreshToken: issued.refresh_token!,
  };
}

async function approved(scope = WRITE_SCOPE()): Promise<Approved> {
  return signedIn(await registerApp(server, scope), scope);
}

// A refresh issues the chain's next access token and refresh token, and may narrow what the access token holds.
async function refreshed(held: Approved, scope?: string): Promise<Approved> {
  const answer = await token(server, {
    grant_type: "refresh_token",
    refresh_token: held.refreshToken,
    client_id: held.app.clientId,
    ...(scope === undefined ? {} : { scope }),
  });
  expect(answer.status, JSON.stringify(answer.body)).toBe(200);
  if (scope !== undefined) expect(answer.body.scope).toBe(scope);
  return {
    app: held.app,
    accessToken: answer.body.access_token!,
    refreshToken: answer.body.refresh_token!,
  };
}

async function revokeToken(held: Approved, issued: string): Promise<void> {
  const response = await fetch(`${server.apiUrl}/oauth/revoke`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ token: issued, client_id: held.app.clientId }),
  });
  expect(response.status).toBe(200);
}

async function grantOf(
  held: Approved,
): Promise<{ id: string; scopes: string[] }> {
  const listed = await fetch(`${server.apiUrl}/grants`, {
    headers: { authorization: `Bearer ${server.managementKey}` },
  });
  expect(listed.status).toBe(200);
  const body = (await listed.json()) as {
    data: { id: string; client_id: string; scopes: string[] }[];
  };
  const grant = body.data.find((row) => row.client_id === held.app.clientId);
  expect(grant, "the approved app is not listed").toBeDefined();
  return grant!;
}

function withdraw(grantId: string): Promise<Response> {
  return fetch(`${server.apiUrl}/grants/${grantId}`, {
    method: "DELETE",
    headers: { authorization: `Bearer ${server.managementKey}` },
  });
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
async function waitEnded(
  id: string,
  signal: AbortSignal,
): Promise<TransferStatus> {
  const sentinel = await start(client, previewing(name("sentinel")));
  await settled(client, sentinel.id, ["previewed"], signal);
  expect((await client.cancelTransfer(sentinel.id)).status).toBe(200);
  const answer = await maintainer().cancelTransfer<TransferStatus>(id);
  expect(answer.status).toBe(200);
  expect(ENDED).toContain(answer.data.phase);
  return answer.data;
}

async function expectRevoked(
  id: string,
  as: string,
  signal: AbortSignal,
): Promise<void> {
  const ended = await waitEnded(id, signal);
  expect(ended.phase).toBe("failed");
  expect(ended.error?.code).toBe("credential_revoked");
  expect(ended.progress.sent).toBe(0);
  expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
}

async function expectWritten(
  as: Approved,
  id: string,
  named: string,
  signal: AbortSignal,
): Promise<void> {
  const done = await settled(asToken(as.accessToken), id, ENDED, signal);
  expect(done.phase).toBe("completed");
  expect(done.progress.created).toBe(ROWS);
  expect(await itemsOf(client, book, sourceOf(book, named))).toHaveLength(ROWS);
}

// Past the end of every access token issued so far, then the sweep that deletes them. The owner's browser session lapses with the move, and the later tests approve apps through it.
async function expiredAndRemoved(signal: AbortSignal): Promise<void> {
  await server.advanceClock(HOUR_MS + MINUTE_MS);
  cookie = await signIn(server, origin);
  await runJob(server, "credential-cleanup", signal);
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
    const held = await approved();

    // The witness: the token the owner approved to write does write.
    const wide = name("wide");
    const written = await start(asToken(held.accessToken), writing(wide));
    await expectWritten(held, written.id, wide, signal);

    const readOnly = await refreshed(held, `${book}:read`);
    const narrow = name("narrow");
    const refused = await asToken(readOnly.accessToken).createTransfer(
      writing(narrow),
    );
    expect(refused.status).toBe(403);
    expect(refused.error?.error.code).toBe("type_not_permitted");
    expect(await itemsOf(client, book, sourceOf(book, narrow))).toEqual([]);
  });

  it("is read and confirmed by the token a refresh issued after its preview, and completes", async ({
    signal,
  }) => {
    const held = await approved();
    const as = name("refreshed-confirm");
    const made = await start(asToken(held.accessToken), previewing(as));
    await settled(asToken(held.accessToken), made.id, ["previewed"], signal);

    const next = await refreshed(held);
    const read = await asToken(next.accessToken).getTransfer(made.id);
    expect(read.status).toBe(200);
    expect(read.data.phase).toBe("previewed");
    const confirmed = await asToken(next.accessToken).confirmTransfer(made.id);
    expect(confirmed.status, JSON.stringify(confirmed.error)).toBe(202);
    await expectWritten(next, made.id, as, signal);
  });

  it("writes nothing when a token refreshed to read only confirms it, and writes when confirmed with the scopes it started with", async ({
    signal,
  }) => {
    const held = await approved();

    // The witness: the same preview confirmed with the starting token's scopes writes.
    const kept = name("confirm-wide");
    const witness = await start(asToken(held.accessToken), previewing(kept));
    await settled(asToken(held.accessToken), witness.id, ["previewed"], signal);
    expect(
      (await asToken(held.accessToken).confirmTransfer(witness.id)).status,
    ).toBe(202);
    await expectWritten(held, witness.id, kept, signal);

    const as = name("confirm-narrow");
    const made = await start(asToken(held.accessToken), previewing(as));
    await settled(asToken(held.accessToken), made.id, ["previewed"], signal);
    const readOnly = await refreshed(held, `${book}:read`);
    // A refresh that names no scope takes the scopes the chain started with, so its newest token writes again and only the confirm narrows the transfer.
    const widened = await refreshed(readOnly);
    expect(
      (await asToken(widened.accessToken).getTransfer(made.id)).status,
    ).toBe(200);
    const confirmed = await asToken(readOnly.accessToken).confirmTransfer(
      made.id,
    );
    expect(confirmed.status, JSON.stringify(confirmed.error)).toBe(202);
    const ended = await settled(
      asToken(widened.accessToken),
      made.id,
      ENDED,
      signal,
    );
    expect(ended.progress.created).toBe(0);
    expect(ended.progress.failed).toBe(ROWS);
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });

  it("writes nothing once its refresh chain is refreshed to read only while it writes, and writes when released unrefreshed", async ({
    signal,
  }) => {
    // The witness: released with no refresh, the import writes.
    const kept = await approved();
    const written = name("refresh-kept");
    await server.setFault(HOLD.betweenWrites);
    const witness = await start(asToken(kept.accessToken), writing(written));
    await server.waitForHold(HOLD.betweenWrites, signal);
    await server.clearFault(HOLD.betweenWrites);
    await expectWritten(kept, witness.id, written, signal);

    const held = await approved();
    const as = name("refresh-narrowed");
    await server.setFault(HOLD.betweenWrites);
    const made = await start(asToken(held.accessToken), writing(as));
    await server.waitForHold(HOLD.betweenWrites, signal);
    const readOnly = await refreshed(held, `${book}:read`);
    await server.clearFault(HOLD.betweenWrites);
    const ended = await settled(
      asToken(readOnly.accessToken),
      made.id,
      ENDED,
      signal,
    );
    expect(ended.progress.created).toBe(0);
    expect(ended.progress.failed).toBe(ROWS);
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });

  it("answers a token refreshed without the type no preview, nor after to a wider token of its chain", async ({
    signal,
  }) => {
    const shelf = await bookType(client, `xfer-cred-shelf-${randomUUID()}`);
    const held = await approved(`${book}:write ${shelf}:read offline_access`);
    const as = name("narrowed-read");
    const written = await start(asToken(held.accessToken), writing(as));
    await settled(asToken(held.accessToken), written.id, ["completed"], signal);
    const made = await start(asToken(held.accessToken), {
      ...previewing(as),
      content: "ID,Title\n1,Changed\n",
    });
    await settled(asToken(held.accessToken), made.id, ["previewed"], signal);
    // The witness: the chain with the type reads the value Marfa holds in the preview.
    const whole = await asToken(held.accessToken).getTransfer(made.id);
    expect(
      whole.data.preview?.records.flatMap((record) => record.changes ?? []),
    ).toContainEqual(expect.objectContaining({ in_marfa: "Book 1" }));

    const narrowed = await refreshed(held, `${shelf}:read offline_access`);
    // A refresh that names no scope takes the scopes the chain started with, but the transfer keeps the narrowest it has seen.
    const widened = await refreshed(narrowed);
    for (const reader of [narrowed, widened]) {
      const read = await asToken(reader.accessToken).getTransfer(made.id);
      expect(read.status, JSON.stringify(read.error)).toBe(200);
      expect(read.data).toMatchObject({ phase: "previewed", withheld: true });
      expect(read.data.preview).toBeUndefined();
      expect(JSON.stringify(read.data)).not.toContain("Book 1");
    }
    const canceled = await asToken(widened.accessToken).cancelTransfer(made.id);
    expect(canceled.data).toMatchObject({ phase: "canceled", withheld: true });
    expect(canceled.data.report).toBeUndefined();
  });

  it("answers 404 to a token of another refresh chain of the same app that reads, confirms or cancels it", async ({
    signal,
  }) => {
    const held = await approved();
    const other = await signedIn(held.app, WRITE_SCOPE());
    const made = await start(
      asToken(held.accessToken),
      previewing(name("chain")),
    );
    await settled(asToken(held.accessToken), made.id, ["previewed"], signal);

    const stranger = asToken(other.accessToken);
    for (const answer of [
      await stranger.getTransfer(made.id),
      await stranger.confirmTransfer(made.id),
      await stranger.cancelTransfer(made.id),
    ]) {
      expect(answer.status).toBe(404);
      expect(answer.error?.error.code).toBe("transfer_not_found");
    }
    // The witness: the chain that started it reads it, still previewed.
    const own = await asToken(held.accessToken).getTransfer(made.id);
    expect(own.status).toBe(200);
    expect(own.data.phase).toBe("previewed");
    expect(
      (await asToken(held.accessToken).cancelTransfer(made.id)).status,
    ).toBe(200);
  });
});

describe("a start repeated under its Idempotency-Key", () => {
  it("answers the token a refresh issued with the same transfer, which that token reads", async ({
    signal,
  }) => {
    const held = await approved();
    const key = randomUUID();
    const body = previewing(name("replay-refreshed"));
    const first = await asToken(held.accessToken).createTransfer(body, {
      idempotencyKey: key,
    });
    expect(first.status).toBe(202);

    const next = await refreshed(held);
    const again = await asToken(next.accessToken).createTransfer(body, {
      idempotencyKey: key,
    });
    expect(again.status, JSON.stringify(again.error)).toBe(202);
    expect(again.headers.get("idempotency-replayed")).toBe("true");
    expect(again.data.id).toBe(first.data.id);
    await settled(
      asToken(next.accessToken),
      first.data.id,
      ["previewed"],
      signal,
    );
    expect(
      (await asToken(next.accessToken).cancelTransfer(first.data.id)).status,
    ).toBe(200);
  });

  it("refuses a token of another refresh chain of the same app 404 transfer_not_found and starts no second", async ({
    signal,
  }) => {
    const held = await approved();
    const other = await signedIn(held.app, WRITE_SCOPE());
    const opened: string[] = [];
    // Previews left open would hold the limit against the tests after this one, and against its retry.
    onTestFinished(async () => {
      for (const id of opened) await maintainer().cancelTransfer(id);
    });
    const key = randomUUID();
    const body = previewing(name("replay-other"));
    const first = await asToken(held.accessToken).createTransfer(body, {
      idempotencyKey: key,
    });
    expect(first.status).toBe(202);
    opened.push(first.data.id);
    await settled(
      asToken(held.accessToken),
      first.data.id,
      ["previewed"],
      signal,
    );
    // One key holds at most two open transfers, so each filler has a key of its own.
    for (let open = 1; open < MOST_OPEN; open++) {
      const filling = new MarfaClient({
        baseUrl: server.apiUrl,
        apiKey: (await mintedKey(name("replay-filler"))).key,
      });
      const filler = await start(filling, previewing(name("replay-filler")));
      opened.push(filler.id);
      await settled(filling, filler.id, ["previewed"], signal);
    }

    // The witness: with the open transfers at their limit, a start that runs is refused 409.
    const fresh = await asToken(other.accessToken).createTransfer(
      previewing(name("replay-fresh")),
    );
    expect(fresh.status).toBe(409);
    expect(fresh.error?.error.code).toBe("transfer_limit_reached");

    const replayed = await asToken(other.accessToken).createTransfer(body, {
      idempotencyKey: key,
    });
    expect(replayed.status).toBe(404);
    expect(replayed.error?.error.code).toBe("transfer_not_found");
    const own = await asToken(held.accessToken).createTransfer(body, {
      idempotencyKey: key,
    });
    expect(own.status).toBe(202);
    expect(own.data.id).toBe(first.data.id);
  });
});

describe("how many transfers a refresh chain holds", () => {
  it("counts the transfers of one refresh chain together, whichever of its tokens started them", async ({
    signal,
  }) => {
    const held = await approved();
    const opened: string[] = [];
    onTestFinished(async () => {
      for (const id of opened) await maintainer().cancelTransfer(id);
    });
    const first = await start(
      asToken(held.accessToken),
      previewing(name("chain-first")),
    );
    opened.push(first.id);
    const next = await refreshed(held);
    const second = await start(
      asToken(next.accessToken),
      previewing(name("chain-second")),
    );
    opened.push(second.id);

    for (const token of [held.accessToken, next.accessToken]) {
      const refused = await asToken(token).createTransfer(
        previewing(name("chain-third")),
      );
      expect(refused.status).toBe(409);
      expect(refused.error?.error.code).toBe("transfer_holder_limit_reached");
    }

    // The witness: another refresh chain of the same app holds its own.
    const other = await signedIn(held.app, WRITE_SCOPE());
    const taken = await start(
      asToken(other.accessToken),
      previewing(name("chain-other")),
    );
    opened.push(taken.id);
    await settled(asToken(other.accessToken), taken.id, ["previewed"], signal);
  });
});

describe("a transfer whose refresh chain ends", () => {
  it("sends nothing once its grant is withdrawn before it reads, and the same import without the withdrawal writes", async ({
    signal,
  }) => {
    // The witness: released with its grant standing, the import writes.
    const kept = await approved();
    const written = name("claimed-kept");
    await server.setFault(HOLD.claimed);
    const witness = await start(asToken(kept.accessToken), writing(written));
    await server.waitForHold(HOLD.claimed, signal);
    await server.clearFault(HOLD.claimed);
    await expectWritten(kept, witness.id, written, signal);

    const held = await approved();
    const as = name("claimed-withdrawn");
    await server.setFault(HOLD.claimed);
    const made = await start(asToken(held.accessToken), writing(as));
    await server.waitForHold(HOLD.claimed, signal);
    expect((await withdraw((await grantOf(held)).id)).status).toBe(200);
    await server.clearFault(HOLD.claimed);
    await expectRevoked(made.id, as, signal);
  });

  it("sends nothing more once its grant is narrowed below its refresh chain while it writes", async ({
    signal,
  }) => {
    // The witness: released with its grant unchanged, the import writes.
    const kept = await approved();
    const written = name("narrow-kept");
    await server.setFault(HOLD.betweenWrites);
    const witness = await start(asToken(kept.accessToken), writing(written));
    await server.waitForHold(HOLD.betweenWrites, signal);
    await server.clearFault(HOLD.betweenWrites);
    await expectWritten(kept, witness.id, written, signal);

    const held = await approved();
    const as = name("narrow-grant");
    await server.setFault(HOLD.betweenWrites);
    const made = await start(asToken(held.accessToken), writing(as));
    await server.waitForHold(HOLD.betweenWrites, signal);
    const grant = await grantOf(held);
    const narrowed = await controlRequest(
      server.controlSocket,
      `/grants/${grant.id}`,
      {
        method: "PATCH",
        body: { expected_scopes: grant.scopes, scopes: [`${book}:read`] },
      },
    );
    expect(narrowed.status, JSON.stringify(narrowed.body)).toBe(200);
    await server.clearFault(HOLD.betweenWrites);
    await expectRevoked(made.id, as, signal);
  });

  it("sends nothing more once its refresh token is revoked while it writes", async ({
    signal,
  }) => {
    const held = await approved();
    const as = name("refresh-revoked");
    await server.setFault(HOLD.betweenWrites);
    const made = await start(asToken(held.accessToken), writing(as));
    await server.waitForHold(HOLD.betweenWrites, signal);
    await revokeToken(held, held.refreshToken);
    await server.clearFault(HOLD.betweenWrites);
    await expectRevoked(made.id, as, signal);
  });

  it("goes on when only the access token that started it is revoked while it writes", async ({
    signal,
  }) => {
    const held = await approved();
    const as = name("access-revoked");
    await server.setFault(HOLD.betweenWrites);
    const made = await start(asToken(held.accessToken), writing(as));
    await server.waitForHold(HOLD.betweenWrites, signal);
    await revokeToken(held, held.accessToken);
    // The witness: the revoked token no longer authenticates, so it is the chain that holds the transfer.
    expect((await asToken(held.accessToken).getTransfer(made.id)).status).toBe(
      401,
    );
    await server.clearFault(HOLD.betweenWrites);
    const next = await refreshed(held);
    await expectWritten(next, made.id, as, signal);
  });

  it("completes when the access token that started it expires while it writes, while its refresh chain stands", async ({
    signal,
  }) => {
    const held = await approved();
    const as = name("token-expired");
    await server.setFault(HOLD.betweenWrites);
    const made = await start(asToken(held.accessToken), writing(as));
    await server.waitForHold(HOLD.betweenWrites, signal);
    // An access token lasts an hour, so the clock passes its end while the runner is held.
    await server.advanceClock(HOUR_MS);
    // The owner's browser session lapses with the move too, and the later tests approve apps through it.
    cookie = await signIn(server, origin);
    // The witness: the starting token has expired.
    expect((await asToken(held.accessToken).getTransfer(made.id)).status).toBe(
      401,
    );
    await server.clearFault(HOLD.betweenWrites);
    const next = await refreshed(held);
    await expectWritten(next, made.id, as, signal);
  });

  it("writes nothing after a refresh to read only, once that token expires and is removed", async ({
    signal,
  }) => {
    // The witness: with no refresh, the same expiry and removal leave the import writing.
    const kept = await approved();
    const written = name("swept-kept");
    await server.setFault(HOLD.betweenWrites);
    const witness = await start(asToken(kept.accessToken), writing(written));
    await server.waitForHold(HOLD.betweenWrites, signal);
    await expiredAndRemoved(signal);
    await server.clearFault(HOLD.betweenWrites);
    const done = await waitEnded(witness.id, signal);
    expect(done.progress.created).toBe(ROWS);
    expect(await itemsOf(client, book, sourceOf(book, written))).toHaveLength(
      ROWS,
    );

    const held = await approved();
    const as = name("swept-narrowed");
    await server.setFault(HOLD.betweenWrites);
    const made = await start(asToken(held.accessToken), writing(as));
    await server.waitForHold(HOLD.betweenWrites, signal);
    const readOnly = await refreshed(held, `${book}:read`);
    await expiredAndRemoved(signal);
    // The witness: the read-only token has expired, so only what the refresh stored still binds the import.
    expect(
      (await asToken(readOnly.accessToken).getTransfer(made.id)).status,
    ).toBe(401);
    await server.clearFault(HOLD.betweenWrites);
    const ended = await waitEnded(made.id, signal);
    expect(ended.progress.created).toBe(0);
    expect(ended.progress.failed).toBe(ROWS);
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });

  it("writes nothing when an earlier token of its chain starts it after a refresh to read only, once the read-only token expires and is removed", async ({
    signal,
  }) => {
    // Held at claim, before the runner checks any token of the chain, so only what the start stored binds it.
    // The witness: with no refresh, the same token, expiry and removal leave the import writing.
    const kept = await approved();
    const written = name("earlier-kept");
    await server.setFault(HOLD.claimed);
    const witness = await start(asToken(kept.accessToken), writing(written));
    await server.waitForHold(HOLD.claimed, signal);
    await expiredAndRemoved(signal);
    await server.clearFault(HOLD.claimed);
    const done = await waitEnded(witness.id, signal);
    expect(done.progress.created).toBe(ROWS);

    const held = await approved();
    const readOnly = await refreshed(held, `${book}:read`);
    const as = name("earlier-narrowed");
    await server.setFault(HOLD.claimed);
    const made = await start(asToken(held.accessToken), writing(as));
    await server.waitForHold(HOLD.claimed, signal);
    await expiredAndRemoved(signal);
    // Both tokens have expired, so only what the start stored still binds the import.
    expect(
      (await asToken(readOnly.accessToken).getTransfer(made.id)).status,
    ).toBe(401);
    await server.clearFault(HOLD.claimed);
    const ended = await waitEnded(made.id, signal);
    expect(ended.progress.created).toBe(0);
    expect(ended.progress.failed).toBe(ROWS);
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });
});

describe("a transfer whose key is refused while it writes", () => {
  const linking = (as: string, content: string): TransferImport => ({
    type: book,
    name: as,
    match_key: "ID",
    content,
    format: "csv",
    links: [`Sequel=about:${book}`],
    confirm: true,
  });

  // Each import first changes two items it wrote before, then links them in a second write.
  async function linkedAfterChanges(
    own: MarfaClient,
    as: string,
    signal: AbortSignal,
  ): Promise<string> {
    const seeded = await start(
      own,
      linking(as, "ID,Title,Sequel\n1,Dune,\n2,Emma,\n"),
    );
    expect((await settled(own, seeded.id, ENDED, signal)).phase).toBe(
      "completed",
    );
    await server.setFault(`${HOLD.betweenWrites}=2`);
    const made = await start(
      own,
      linking(
        as,
        "ID,Title,Sequel\n1,Dune changed,Emma\n2,Emma changed,Dune\n",
      ),
    );
    await server.waitForHold(HOLD.betweenWrites, signal);
    return made.id;
  }

  async function linkingKey(): Promise<{ id: string; own: MarfaClient }> {
    const label = `xfer-refused-${randomUUID()}`;
    const minted = await controlRequest(server.controlSocket, "/keys", {
      method: "POST",
      body: {
        label,
        source: label,
        type_permissions: { [book]: "write" },
        edge_permissions: { about: "write" },
        metadata_permissions: {},
        permissions: [],
      },
    });
    expect(minted.status, JSON.stringify(minted.body)).toBe(201);
    return {
      id: minted.body.id as string,
      own: new MarfaClient({
        baseUrl: server.apiUrl,
        apiKey: minted.body.key as string,
      }),
    };
  }

  it("sends nothing more and ends credential_refused once its key is narrowed to reach no type, and writes its links when released unnarrowed", async ({
    signal,
  }) => {
    // The witness: released with its key unchanged, the import writes its links.
    const kept = await linkingKey();
    const keptAs = name("refused-kept");
    const witness = await linkedAfterChanges(kept.own, keptAs, signal);
    await server.clearFault(HOLD.betweenWrites);
    const written = await settled(kept.own, witness, ENDED, signal);
    expect(written.phase).toBe("completed");
    expect(written.report?.complete).toBe(true);

    const held = await linkingKey();
    const as = name("refused-narrowed");
    const made = await linkedAfterChanges(held.own, as, signal);
    const narrowed = await controlRequest(
      server.controlSocket,
      `/keys/${held.id}`,
      { method: "PATCH", body: { type_permissions: {} } },
    );
    expect(narrowed.status, JSON.stringify(narrowed.body)).toBe(200);
    await server.clearFault(HOLD.betweenWrites);
    const ended = await waitEnded(made, signal);
    expect(ended.phase).toBe("failed");
    expect(ended.error?.code).toBe("credential_refused");
    // A maintainer is not shown the report, so the key reads it once it may read the type again.
    const widened = await controlRequest(
      server.controlSocket,
      `/keys/${held.id}`,
      { method: "PATCH", body: { type_permissions: { [book]: "write" } } },
    );
    expect(widened.status, JSON.stringify(widened.body)).toBe(200);
    const reported = await held.own.getTransfer(made);
    expect(reported.data.report?.complete).toBe(false);
    // The changes went in the first write; the refused second write was the links, and nothing followed it.
    const titles = (await itemsOf(client, book, sourceOf(book, as)))
      .map((item) => item.properties.title)
      .sort();
    expect(titles).toEqual(["Dune changed", "Emma changed"]);
    expect(ended.progress.sent).toBe(2);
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
    await expectRevoked(made.id, as, signal);
  });

  it("is not sent when the grant of the app that started the transfer is withdrawn during the save", async ({
    signal,
  }) => {
    const held = await approved();
    const grant = await grantOf(held);
    const as = name("save-grant-withdrawn");
    await server.setFault(PROGRESS);
    const made = await start(asToken(held.accessToken), writing(as));
    await server.waitForHold(PROGRESS, signal);
    const withdrawing = withdraw(grant.id);
    await server.waitForQueuedWrite("auth.grant.revoked", signal);
    await server.clearFault(PROGRESS);
    expect((await withdrawing).status).toBe(200);
    await expectRevoked(made.id, as, signal);
  });
});

describe("an export an app's access token starts", () => {
  // The export reads the type's items as the app, so each test writes one of its own first.
  async function completedExport(
    as: Approved,
    signal: AbortSignal,
  ): Promise<string> {
    const written = await client.bulkItems({
      items: [{ type: book, properties: { title: name("exported") } }],
      mode: "create_only",
    });
    expect(written.status, JSON.stringify(written.error)).toBe(200);
    const made = await startExport(asToken(as.accessToken), {
      type: book,
      format: "csv",
    });
    const ended = await endedExport(asToken(as.accessToken), made.id, signal);
    expect(ended.phase, JSON.stringify(ended.error)).toBe("completed");
    return made.id;
  }

  async function fileText(as: string, id: string): Promise<string> {
    const file = await asToken(as).getTransferFile(id);
    expect(file.status, JSON.stringify(file.error)).toBe(200);
    return new TextDecoder().decode(file.data);
  }

  it("answers its file to the token a refresh issued once the token that started it is revoked", async ({
    signal,
  }) => {
    const held = await approved();
    const id = await completedExport(held, signal);
    const first = await fileText(held.accessToken, id);
    expect(first).toContain("title");

    const next = await refreshed(held);
    await revokeToken(held, held.accessToken);
    // The witness that the starting token is gone: it is refused, so only the chain can be what answers next.
    expect((await asToken(held.accessToken).getTransferFile(id)).status).toBe(
      401,
    );
    expect(await fileText(next.accessToken, id)).toBe(first);
  });

  it("answers 404 transfer_not_found to a token of another refresh chain of the same app that asks for its file", async ({
    signal,
  }) => {
    const held = await approved();
    const other = await signedIn(held.app, WRITE_SCOPE());
    const id = await completedExport(held, signal);
    // The witness: the starting chain is given the file.
    await fileText(held.accessToken, id);

    const refused = await asToken(other.accessToken).getTransferFile(id);
    expect(refused.status).toBe(404);
    expect(refused.error?.error.code).toBe("transfer_not_found");
  });

  it("reads no more once its grant is withdrawn while it reads, and keeps no file", async ({
    signal,
  }) => {
    // The witness: the same export, held and released with its grant standing, completes with a file.
    const kept = await approved();
    await server.setFault(HOLD.betweenPages);
    const witness = await startExport(asToken(kept.accessToken), {
      type: book,
      format: "csv",
    });
    await server.waitForHold(HOLD.betweenPages, signal);
    await server.clearFault(HOLD.betweenPages);
    const done = await endedExport(
      asToken(kept.accessToken),
      witness.id,
      signal,
    );
    expect(done.phase, JSON.stringify(done.error)).toBe("completed");
    expect(
      (await asToken(kept.accessToken).getTransferFile(witness.id)).status,
    ).toBe(200);

    const held = await approved();
    const grant = await grantOf(held);
    await server.setFault(HOLD.betweenPages);
    const made = await startExport(asToken(held.accessToken), {
      type: book,
      format: "csv",
    });
    await server.waitForHold(HOLD.betweenPages, signal);
    const reading = await asToken(held.accessToken).getExport(made.id);
    expect(reading.data.phase).toBe("reading");
    expect((await withdraw(grant.id)).status).toBe(200);
    await server.clearFault(HOLD.betweenPages);
    const ended = await waitEnded(made.id, signal);
    expect(ended.phase).toBe("failed");
    expect(ended.error?.code).toBe("credential_revoked");
    expect(ended.progress.records).toBe(reading.data.progress.records);
    expect((await maintainer().getTransferFile(made.id)).status).toBe(404);
  });

  it("answers no file to a token refreshed without the type, nor after to a wider token of its chain", async ({
    signal,
  }) => {
    const shelf = await bookType(client, `xfer-cred-shelf-${randomUUID()}`);
    const scope = `${book}:write ${shelf}:read offline_access`;
    const held = await approved(scope);
    const id = await completedExport(held, signal);
    // The witness: the chain with the type is given the file.
    await fileText(held.accessToken, id);

    const narrowed = await refreshed(held, `${shelf}:read offline_access`);
    const withheld = await asToken(narrowed.accessToken).getTransferFile(id);
    expect(withheld.status).toBe(404);
    expect(withheld.error?.error.code).toBe("transfer_file_not_found");

    // A refresh that names no scope takes the scopes the chain started with, but the transfer keeps the narrowest it has seen.
    const widened = await refreshed(narrowed);
    const still = await asToken(widened.accessToken).getTransferFile(id);
    expect(still.status).toBe(404);
    expect(still.error?.error.code).toBe("transfer_file_not_found");
  });
});
