import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { controlRequest } from "../../utils/control-request.js";
import { issuerOrigin } from "../../utils/signed-in.js";
import { testAuthenticator } from "../../utils/passkey-authenticator.js";
import { TEST_OWNER } from "../../utils/target.js";
import {
  sessionCookieOf as sessionCookie,
  postSignInForm,
  signInOutcome,
} from "../../client/owner-session.js";

// Cases that sign in from an address of their own take the next one, so the per-address sign-in limit never holds another case back.
let server: FreshServer;
let origin: string;

const CLIENT_HEADER = "x-conformance-client";
const MINUTE = 60 * 1000;
const PAST_RECENT = 16 * MINUTE;
let addresses = 0;

beforeAll(async () => {
  server = await bootFreshServer("confirm-sign-in", {
    MARFA_TRUSTED_PROXY_HEADER: CLIENT_HEADER,
    MARFA_TRUSTED_PROXY_CIDRS: "127.0.0.0/8",
  });
  origin = await issuerOrigin(server);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

function nextAddress(): string {
  addresses += 1;
  return `198.51.100.${String(addresses)}`;
}

async function signIn(address = nextAddress()): Promise<string> {
  const response = await postSignInForm(server.apiUrl, origin, TEST_OWNER, {
    [CLIENT_HEADER]: address,
  });
  expect(signInOutcome(response)).toBe("signed_in");
  const cookie = sessionCookie(response);
  expect(cookie, "sign-in set no session cookie").toBeTruthy();
  return cookie!;
}

function confirm(
  body: unknown,
  cookie: string | undefined,
  address = nextAddress(),
  headers: Record<string, string> = {},
): Promise<Response> {
  return fetch(`${server.apiUrl}/auth/confirm`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      origin,
      [CLIENT_HEADER]: address,
      ...(cookie ? { cookie } : {}),
      ...headers,
    },
    body: JSON.stringify(body),
  });
}

function get(path: string, cookie: string): Promise<Response> {
  return fetch(`${server.apiUrl}${path}`, {
    headers: { cookie, origin, [CLIENT_HEADER]: nextAddress() },
  });
}

// No passkey has this ID, so a session recent enough is answered 404.
function removeAbsent(cookie: string): Promise<Response> {
  return fetch(`${server.apiUrl}/owner/passkeys/absent`, {
    method: "DELETE",
    headers: { cookie, origin, [CLIENT_HEADER]: nextAddress() },
  });
}

function renamePasskey(id: string, cookie: string): Promise<Response> {
  return fetch(`${server.apiUrl}/owner/passkeys/${id}`, {
    method: "PATCH",
    headers: {
      "content-type": "application/json",
      cookie,
      origin,
      [CLIENT_HEADER]: nextAddress(),
    },
    body: JSON.stringify({ name: "Renamed at the edge" }),
  });
}

async function passkeyOptions(
  ceremony: "registration" | "sign-in",
  cookie: string,
): Promise<{ status: number; challenge: string; cookie: string }> {
  const response = await fetch(
    `${server.apiUrl}/auth/passkeys/${ceremony}/options`,
    {
      method: "POST",
      headers: { cookie, origin, [CLIENT_HEADER]: nextAddress() },
    },
  );
  const body = (await response.json()) as { challenge?: string };
  return {
    status: response.status,
    challenge: body.challenge ?? "",
    cookie: [cookie, cookiesOf(response)].filter(Boolean).join("; "),
  };
}

async function registerPasskey(
  cookie: string,
  device: ReturnType<typeof testAuthenticator>,
  name: string,
): Promise<Response> {
  const options = await passkeyOptions("registration", cookie);
  expect(options.status).toBe(200);
  return fetch(`${server.apiUrl}/auth/passkeys/registration`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      origin,
      cookie: options.cookie,
      [CLIENT_HEADER]: nextAddress(),
    },
    body: JSON.stringify({
      name,
      response: device.registration(
        options.challenge,
        origin,
        new URL(origin).hostname,
      ),
    }),
  });
}

async function wasRecent(response: Response): Promise<boolean> {
  expect([403, 404], await response.clone().text()).toContain(response.status);
  return response.status === 404;
}

// A refusal may still renew the session that sent it, as any use does after a minute; it never sends another session.
function sendsNoOtherSession(response: Response, cookie: string): boolean {
  const sent = sessionCookie(response);
  return sent === undefined || sent === cookie;
}

async function code(response: Response): Promise<string> {
  const body = (await response.json()) as { error: { code: string } };
  return body.error.code;
}

async function field(response: Response): Promise<unknown> {
  const body = (await response.json()) as {
    error: { details?: { field?: unknown } | null };
  };
  return body.error.details?.field;
}

describe("confirming with the password", () => {
  it("replaces a stale session with a new one, so the change that was refused runs", async () => {
    const stale = await signIn();
    await server.advanceClock(PAST_RECENT);
    const refused = await removeAbsent(stale);
    expect(refused.status).toBe(403);
    const refusal = (await refused.json()) as {
      error: { code: string; details?: { needs?: string } };
    };
    expect(refusal.error.code).toBe("forbidden");
    expect(refusal.error.details?.needs).toBe("recent_sign_in");

    const confirmed = await confirm({ password: TEST_OWNER.password }, stale);
    expect(confirmed.status).toBe(200);
    expect(await confirmed.json()).toEqual({ ok: true });
    const renewed = sessionCookie(confirmed);
    expect(renewed).toBeTruthy();
    expect(renewed).not.toBe(stale);

    expect(await wasRecent(await removeAbsent(renewed!))).toBe(true);
    expect((await get("/owner/passkeys", stale)).status).toBe(401);
    expect((await get("/owner/passkeys", renewed!)).status).toBe(200);
  });

  it("refuses a session dated later than the clock until the owner confirms, and then lets the change run", async () => {
    const jump = async (ms: number): Promise<void> => {
      const moved = await controlRequest(
        server.controlSocket,
        "/_control/test/clock",
        { method: "POST", body: { jump_ms: ms } },
      );
      expect(moved.status, JSON.stringify(moved.body)).toBe(200);
    };
    const session = await signIn();
    // The witness: the session is recent before the clock goes back.
    expect(await wasRecent(await removeAbsent(session))).toBe(true);
    await jump(-2 * MINUTE);
    try {
      const refused = await removeAbsent(session);
      expect(refused.status).toBe(403);
      const refusal = (await refused.json()) as {
        error: { code: string; details?: { needs?: string } };
      };
      expect(refusal.error.code).toBe("forbidden");
      expect(refusal.error.details?.needs).toBe("recent_sign_in");

      const confirmed = await confirm(
        { password: TEST_OWNER.password },
        session,
      );
      expect(confirmed.status).toBe(200);
      const renewed = sessionCookie(confirmed);
      expect(renewed).toBeTruthy();
      expect(await wasRecent(await removeAbsent(renewed!))).toBe(true);
    } finally {
      await jump(2 * MINUTE);
    }
  });

  it("dates the new session from the confirmation, so it goes stale fifteen minutes after it", async () => {
    const stale = await signIn();
    await server.advanceClock(PAST_RECENT);
    const renewed = sessionCookie(
      await confirm({ password: TEST_OWNER.password }, stale),
    )!;
    await server.advanceClock(14 * MINUTE);
    expect(await wasRecent(await removeAbsent(renewed))).toBe(true);
    await server.advanceClock(2 * MINUTE);
    const again = await removeAbsent(renewed);
    expect(again.status).toBe(403);
    expect(await code(again)).toBe("forbidden");
  });

  it("answers a wrong password 401 and leaves the session as it was", async () => {
    const stale = await signIn();
    await server.advanceClock(PAST_RECENT);
    const wrong = await confirm({ password: "not the password" }, stale);
    expect(wrong.status).toBe(401);
    expect(await code(wrong.clone())).toBe("unauthorized");
    expect(await field(wrong)).toBe("password");
    expect(sendsNoOtherSession(wrong, stale)).toBe(true);
    expect((await get("/owner/passkeys", stale)).status).toBe(200);
    expect((await removeAbsent(stale)).status).toBe(403);
    expect(
      (await confirm({ password: TEST_OWNER.password }, stale)).status,
    ).toBe(200);
  });

  it("counts a confirmation in the lane a password sign-in counts in, and answers the lockout with the wait", async () => {
    const stale = await signIn();
    await server.advanceClock(PAST_RECENT);
    const address = nextAddress();
    for (let attempt = 0; attempt < 5; attempt++) {
      expect(
        (await confirm({ password: "wrong one" }, stale, address)).status,
      ).toBe(401);
      const direct = await postSignInForm(
        server.apiUrl,
        origin,
        { ...TEST_OWNER, password: "wrong two" },
        { [CLIENT_HEADER]: address },
      );
      expect(signInOutcome(direct)).toBe("invalid_credentials");
    }
    const askedAt = Date.now();
    const locked = await confirm(
      { password: TEST_OWNER.password },
      stale,
      address,
    );
    expect(locked.status).toBe(429);
    expect(await code(locked)).toBe("rate_limited");
    const wait = Number(locked.headers.get("retry-after"));
    expect(wait).toBeGreaterThan(0);

    const form = await postSignInForm(server.apiUrl, origin, TEST_OWNER, {
      [CLIENT_HEADER]: address,
    });
    expect(form.status).toBe(302);
    expect(form.headers.get("location")).toContain("too_many_attempts");
    // The wait is the whole seconds left in the same lockout, rounded up, so
    // it falls as the clock runs: the page's answer comes later than the
    // confirmation's and may be shorter by the whole seconds in between.
    const elapsed = Math.ceil((Date.now() - askedAt) / 1000);
    const formWait = Number(
      new URL(form.headers.get("location") ?? "", origin).searchParams.get(
        "retry_after_seconds",
      ),
    );
    expect(Number.isInteger(formWait)).toBe(true);
    expect(formWait).toBeLessThanOrEqual(wait);
    expect(formWait).toBeGreaterThanOrEqual(wait - elapsed);

    expect(sendsNoOtherSession(locked, stale)).toBe(true);
    expect((await get("/owner/passkeys", stale)).status).toBe(200);
    expect((await removeAbsent(stale)).status).toBe(403);
    expect(
      (await confirm({ password: TEST_OWNER.password }, stale)).status,
    ).toBe(200);
  });
});

describe("confirming while strangers are limited", () => {
  it(
    "confirms while strangers keep the sign-in limit every address shares spent",
    async () => {
      // The case spends the hour every address shares, so it has a server of its own.
      const crowded = await bootFreshServer("confirm-sign-in-crowded", {
        MARFA_TRUSTED_PROXY_HEADER: CLIENT_HEADER,
        MARFA_TRUSTED_PROXY_CIDRS: "127.0.0.0/8",
      });
      try {
        const crowdedOrigin = await issuerOrigin(crowded);
        const signInAt = (
          username: string,
          password: string,
          address: string,
        ) =>
          postSignInForm(
            crowded.apiUrl,
            crowdedOrigin,
            { username, password },
            { [CLIENT_HEADER]: address },
          );
        const signedIn = await signInAt(
          TEST_OWNER.username,
          TEST_OWNER.password,
          "10.4.0.1",
        );
        expect(signInOutcome(signedIn)).toBe("signed_in");
        const stale = sessionCookie(signedIn)!;
        expect(stale).toBeTruthy();
        for (let a = 1; a <= 10; a++) {
          for (let i = 0; i < 10; i++) {
            const stranger = await signInAt(
              `stranger-${String(a)}-${String(i)}@example.test`,
              "not the password",
              `10.4.${String(a)}.1`,
            );
            expect(signInOutcome(stranger)).toBe("invalid_credentials");
          }
        }
        const spent = await signInAt(
          "stranger@example.test",
          "not the password",
          "10.4.99.1",
        );
        expect(
          signInOutcome(spent),
          "the hour every address shares is not spent",
        ).toBe("too_many_attempts");
        await crowded.advanceClock(PAST_RECENT);
        const confirmed = await fetch(`${crowded.apiUrl}/auth/confirm`, {
          method: "POST",
          headers: {
            "content-type": "application/json",
            origin: crowdedOrigin,
            [CLIENT_HEADER]: "10.4.98.1",
            cookie: stale,
          },
          body: JSON.stringify({ password: TEST_OWNER.password }),
        });
        expect(confirmed.status).toBe(200);
        expect(sessionCookie(confirmed)).toBeTruthy();
      } finally {
        await crowded.stop();
      }
    },
    4 * FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("a confirmation names no account", () => {
  it("refuses a body that names a username, both proofs, or neither, and replaces nothing", async () => {
    const stale = await signIn();
    // A minute or more since the session was last used, so its use is recorded.
    await server.advanceClock(PAST_RECENT);
    for (const body of [
      { username: "someone", password: TEST_OWNER.password },
      { password: TEST_OWNER.password, passkey: {} },
      {},
    ]) {
      const refused = await confirm(body, stale);
      expect(refused.status, JSON.stringify(Object.keys(body))).toBe(400);
      expect(sendsNoOtherSession(refused, stale)).toBe(true);
    }
    expect((await get("/owner/passkeys", stale)).status).toBe(200);
    expect((await removeAbsent(stale)).status).toBe(403);
  });

  it("refuses a passkey that is not registered to the signed-in owner, and leaves the session as it was", async () => {
    const owner = await signIn();
    const rpID = new URL(origin).hostname;
    const registered = testAuthenticator();
    const stranger = testAuthenticator();
    const added = await registerPasskey(owner, registered, "Confirm key");
    expect(added.status).toBe(201);

    await server.advanceClock(PAST_RECENT);
    const asked = await passkeyOptions("sign-in", owner);
    const refused = await confirm(
      { passkey: stranger.authentication(asked.challenge, origin, 1, rpID) },
      asked.cookie,
    );
    expect(refused.status).toBe(401);
    expect(sendsNoOtherSession(refused, owner)).toBe(true);
    expect((await get("/owner/passkeys", owner)).status).toBe(200);
    expect((await removeAbsent(owner)).status).toBe(403);
  });
});

describe("confirming with a passkey", () => {
  it("replaces a stale session when the owner's passkey signs", async () => {
    const stale = await signIn();
    const rpID = new URL(origin).hostname;
    const device = testAuthenticator();
    const added = await registerPasskey(stale, device, "Confirm key");
    expect(added.status).toBe(201);

    await server.advanceClock(PAST_RECENT);
    expect((await removeAbsent(stale)).status).toBe(403);
    const asked = await passkeyOptions("sign-in", stale);
    const confirmed = await confirm(
      { passkey: device.authentication(asked.challenge, origin, 1, rpID) },
      asked.cookie,
    );
    expect(confirmed.status).toBe(200);
    const renewed = sessionCookie(confirmed);
    expect(renewed).toBeTruthy();
    expect(await wasRecent(await removeAbsent(renewed!))).toBe(true);
    expect((await get("/owner/passkeys", stale)).status).toBe(401);
  });
});

async function browserSessions(): Promise<string[]> {
  const listed = await controlRequest(server.controlSocket, "/owner/sign-ins");
  expect(listed.status).toBe(200);
  const { data } = listed.body as unknown as {
    data: { id: string; kind: string }[];
  };
  return data.filter((row) => row.kind === "browser").map((row) => row.id);
}

describe("signing in again in a browser that holds a session", () => {
  // The witness: `held` signs in with no cookie, which leaves `elsewhere` listed.
  async function twoBrowsers() {
    const elsewhere = await signIn();
    const others = await browserSessions();
    const held = await signIn();
    const listed = await browserSessions();
    expect(listed).toEqual(expect.arrayContaining(others));
    const heldId = listed.find((id) => !others.includes(id));
    expect(heldId).toBeDefined();
    return { elsewhere, others, held, heldId: heldId! };
  }

  async function expectReplaced(
    {
      elsewhere,
      others,
      held,
      heldId,
    }: Awaited<ReturnType<typeof twoBrowsers>>,
    signedIn: Response,
  ): Promise<void> {
    const fresh = sessionCookie(signedIn);
    expect(fresh, "sign-in set no session cookie").toBeTruthy();
    const left = await browserSessions();
    expect(left).toHaveLength(others.length + 1);
    expect(left).toEqual(expect.arrayContaining(others));
    expect(left).not.toContain(heldId);
    expect((await get("/owner/passkeys", held)).status).toBe(401);
    expect((await get("/owner/passkeys", elsewhere)).status).toBe(200);
    expect((await get("/owner/passkeys", fresh!)).status).toBe(200);
  }

  it("ends the session a browser held when it signs in again with the password, and no other browser's", async () => {
    const browsers = await twoBrowsers();
    const send = (password: string) =>
      postSignInForm(
        server.apiUrl,
        origin,
        { ...TEST_OWNER, password },
        { [CLIENT_HEADER]: nextAddress(), cookie: browsers.held },
      );
    expect(signInOutcome(await send("not the password"))).toBe(
      "invalid_credentials",
    );
    expect((await get("/owner/passkeys", browsers.held)).status).toBe(200);

    const again = await send(TEST_OWNER.password);
    expect(signInOutcome(again)).toBe("signed_in");
    await expectReplaced(browsers, again);
  });

  it("ends the session a browser held when it signs in again with a passkey, and no other browser's", async () => {
    const browsers = await twoBrowsers();
    const rpID = new URL(origin).hostname;
    const device = testAuthenticator();
    const added = await registerPasskey(browsers.held, device, "Again key");
    expect(added.status).toBe(201);
    const send = async (signer: ReturnType<typeof testAuthenticator>) => {
      const asked = await passkeyOptions("sign-in", browsers.held);
      return fetch(`${server.apiUrl}/auth/passkeys/sign-in`, {
        method: "POST",
        headers: {
          "content-type": "application/json",
          origin,
          cookie: asked.cookie,
          [CLIENT_HEADER]: nextAddress(),
        },
        body: JSON.stringify({
          response: signer.authentication(asked.challenge, origin, 1, rpID),
        }),
      });
    };
    expect((await send(testAuthenticator())).status).toBe(401);
    expect((await get("/owner/passkeys", browsers.held)).status).toBe(200);

    const again = await send(device);
    expect(again.status, await again.clone().text()).toBe(200);
    await expectReplaced(browsers, again);
  });
});

interface AuditEntry {
  actor: { kind: string; id: string; name: string } | null;
  resource_type: string;
  resource_id: string | null;
  details: Record<string, unknown> | null;
}

async function audited(action: string): Promise<AuditEntry[]> {
  const response = await fetch(
    `${server.apiUrl}/audit?${new URLSearchParams({ action, limit: "200" })}`,
    { headers: { authorization: `Bearer ${server.managementKey}` } },
  );
  expect(response.status).toBe(200);
  return ((await response.json()) as { data: AuditEntry[] }).data;
}

async function confirmedSessionId(cookie: string): Promise<string> {
  const confirmed = await confirm({ password: TEST_OWNER.password }, cookie);
  expect(confirmed.status).toBe(200);
  const [entry] = await audited("auth.sign_in.success");
  const id = entry?.details?.confirmed_session;
  expect(id).toBeTypeOf("string");
  return id as string;
}

describe("a refused confirmation in the audit log", () => {
  it("records a refused confirmation in the audit log as a refused password sign-in, with its reason", async () => {
    const stale = await signIn();
    // Past the recent sign-in, and past any lockout an earlier case recorded.
    await server.advanceClock(PAST_RECENT);
    const failed = "auth.sign_in.failed";
    const before = (await audited(failed)).length;
    const sent = "a wrong confirmation password";
    const wrong = await confirm({ password: sent }, stale);
    expect(wrong.status).toBe(401);
    const refused = await audited(failed);
    expect(refused).toHaveLength(before + 1);
    expect(refused[0]?.resource_type).toBe("owner");
    expect(refused[0]?.details).toMatchObject({
      method: "password",
      reason: "invalid_credentials",
    });

    const address = nextAddress();
    for (let attempt = 0; attempt < 10; attempt++) {
      const spent = await confirm({ password: sent }, stale, address);
      expect(spent.status).toBe(401);
    }
    const locked = await confirm(
      { password: TEST_OWNER.password },
      stale,
      address,
    );
    expect(locked.status).toBe(429);
    const held = await audited(failed);
    expect(held).toHaveLength(before + 12);
    expect(held[0]?.resource_type).toBe("owner");
    expect(held[0]?.details).toMatchObject({
      method: "password",
      reason: "too_many_attempts",
    });
    const again = await confirm(
      { password: TEST_OWNER.password },
      stale,
      address,
    );
    expect(again.status).toBe(429);
    expect(await audited(failed)).toHaveLength(before + 12);

    const recorded = held.slice(0, 12);
    expect(JSON.stringify(recorded)).not.toContain(sent);
    expect(JSON.stringify(recorded)).not.toContain(TEST_OWNER.password);
    const session = await confirmedSessionId(stale);
    expect(await audited(failed)).toHaveLength(before + 12);
    for (const entry of recorded) {
      expect(entry.actor).toMatchObject({ kind: "browser", id: session });
    }
  });

  it("records the next refused confirmation when the record of the one before could not be written", async () => {
    const stale = await signIn();
    // A new quarter hour, past the case before's record and its windows.
    await server.advanceClock(15 * MINUTE);
    const failed = "auth.sign_in.failed";
    const address = nextAddress();
    for (let attempt = 0; attempt < 10; attempt++) {
      const spent = await confirm({ password: "wrong" }, stale, address);
      expect(spent.status).toBe(401);
    }
    const before = (await audited(failed)).length;
    await server.setFault("fail:lock=1");
    const right = { password: TEST_OWNER.password };
    const unrecorded = await confirm(right, stale, address);
    expect(unrecorded.status).toBe(503);
    expect(await audited(failed)).toHaveLength(before);
    const locked = await confirm(right, stale, address);
    expect(locked.status).toBe(429);
    const held = await audited(failed);
    expect(held).toHaveLength(before + 1);
    expect(held[0]?.details).toMatchObject({ reason: "too_many_attempts" });
  });

  it("records a refused passkey confirmation in the audit log as a refused passkey sign-in", async () => {
    const stale = await signIn();
    const rpID = new URL(origin).hostname;
    const device = testAuthenticator();
    const added = await registerPasskey(stale, device, "Audited key");
    expect(added.status).toBe(201);
    const passkeyId = ((await added.json()) as { id: string }).id;

    await server.advanceClock(PAST_RECENT);
    const failed = "auth.sign_in.failed";
    const before = (await audited(failed)).length;
    const asked = await passkeyOptions("sign-in", stale);
    const signed = device.authentication(asked.challenge, origin, 1, rpID);
    const other = device.authentication("b3RoZXI", origin, 1, rpID);
    signed.response.signature = other.response.signature;
    const refused = await confirm({ passkey: signed }, asked.cookie);
    expect(refused.status).toBe(401);

    const held = await audited(failed);
    expect(held).toHaveLength(before + 1);
    expect(held[0]?.resource_type).toBe("passkey");
    expect(held[0]?.resource_id).toBe(passkeyId);
    expect(held[0]?.details).toMatchObject({ method: "passkey" });
    const session = await confirmedSessionId(stale);
    expect(await audited(failed)).toHaveLength(before + 1);
    expect(held[0]?.actor).toMatchObject({ kind: "browser", id: session });
  });
});

describe("a stale session changing a passkey", () => {
  it("refuses a rename and a removal from a session created more than fifteen minutes ago, and a recent session makes both", async () => {
    const holder = await signIn();
    const added = await registerPasskey(
      holder,
      testAuthenticator(),
      "Kept by age",
    );
    expect(added.status).toBe(201);

    await server.advanceClock(PAST_RECENT);
    const fresh = await signIn();
    const listed = await get("/owner/passkeys", fresh);
    expect(listed.status).toBe(200);
    const id = (
      (await listed.json()) as { data: { id: string; name: string }[] }
    ).data.find((row) => row.name === "Kept by age")!.id;
    const change = (method: string, cookie: string) =>
      fetch(`${server.apiUrl}/owner/passkeys/${id}`, {
        method,
        headers: {
          "content-type": "application/json",
          cookie,
          origin,
          [CLIENT_HEADER]: nextAddress(),
        },
        ...(method === "PATCH"
          ? { body: JSON.stringify({ name: "Renamed by age" }) }
          : {}),
      });
    for (const method of ["PATCH", "DELETE"]) {
      const refused = await change(method, holder);
      expect(refused.status, method).toBe(403);
      expect(await code(refused)).toBe("forbidden");
    }
    const kept = (await (await get("/owner/passkeys", fresh)).json()) as {
      data: { id: string; name: string }[];
    };
    expect(kept.data.find((row) => row.id === id)?.name).toBe("Kept by age");

    const renamed = await change("PATCH", fresh);
    expect(renamed.status).toBe(200);
    expect(((await renamed.json()) as { name: string }).name).toBe(
      "Renamed by age",
    );
    expect((await change("DELETE", fresh)).status).toBe(200);
  });

  it("lets a rename ten minutes after the sign-in pass without asking to sign in again", async () => {
    const holder = await signIn();
    const added = await registerPasskey(
      holder,
      testAuthenticator(),
      "Ten minutes old",
    );
    expect(added.status).toBe(201);
    const { id } = (await added.json()) as { id: string };
    await server.advanceClock(10 * MINUTE);
    const renamed = await renamePasskey(id, holder);
    expect(renamed.status, await renamed.clone().text()).toBe(200);
    expect(((await renamed.json()) as { name: string }).name).toBe(
      "Renamed at the edge",
    );
  });

  it("lets a rename through at exactly fifteen minutes after the sign-in and refuses it one millisecond later", async () => {
    await server.pauseClock(true);
    try {
      const holder = await signIn();
      const added = await registerPasskey(
        holder,
        testAuthenticator(),
        "At the edge",
      );
      expect(added.status).toBe(201);
      const { id } = (await added.json()) as { id: string };
      await server.advanceClock(15 * MINUTE);
      const atEdge = await renamePasskey(id, holder);
      expect(atEdge.status, await atEdge.clone().text()).toBe(200);
      await server.advanceClock(1);
      const past = await renamePasskey(id, holder);
      expect(past.status).toBe(403);
      expect(await code(past)).toBe("forbidden");
    } finally {
      await server.pauseClock(false);
    }
  });
});

describe("a stale session adding a passkey", () => {
  it("refuses a passkey registration from a stale session", async () => {
    const stale = await signIn();
    const options = () =>
      fetch(`${server.apiUrl}/auth/passkeys/registration/options`, {
        method: "POST",
        headers: { cookie: stale, origin, [CLIENT_HEADER]: nextAddress() },
      });
    expect((await options()).status).toBe(200);
    await server.advanceClock(PAST_RECENT);
    const refused = await options();
    expect(refused.status).toBe(403);
    const refusal = (await refused.json()) as {
      error: { code: string; details?: { needs?: string } };
    };
    expect(refusal.error.code).toBe("forbidden");
    expect(refusal.error.details?.needs).toBe("recent_sign_in");
  });
});

describe("a confirmation without a signed-in owner session", () => {
  it("is refused with no cookie, with an ended session, and with a key", async () => {
    const none = await confirm({ password: TEST_OWNER.password }, undefined);
    expect(none.status).toBe(401);
    expect(none.headers.get("set-cookie")).toBeNull();
    const noneForeign = await confirm(
      { password: TEST_OWNER.password },
      undefined,
      nextAddress(),
      { origin: "https://foreign.example" },
    );
    expect(noneForeign.status).toBe(401);

    const ended = await signIn();
    const out = await fetch(`${server.apiUrl}/auth/sign-out`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        origin,
        cookie: ended,
        [CLIENT_HEADER]: nextAddress(),
      },
      body: "{}",
    });
    expect(out.status).toBe(200);
    const afterEnd = await confirm({ password: TEST_OWNER.password }, ended);
    expect(afterEnd.status).toBe(401);
    expect(afterEnd.headers.get("set-cookie")).toBeNull();
    expect(await code(afterEnd.clone())).toBe("unauthorized");
    expect(await field(afterEnd)).toBeUndefined();

    const withKey = await confirm(
      { password: TEST_OWNER.password },
      undefined,
      nextAddress(),
      {
        authorization: `Bearer ${server.managementKey}`,
      },
    );
    expect(withKey.status).toBe(401);
  });

  it("is refused from another origin, and sets no session", async () => {
    const stale = await signIn();
    const foreign = await confirm(
      { password: TEST_OWNER.password },
      stale,
      nextAddress(),
      { origin: "https://foreign.example" },
    );
    expect(foreign.status).toBe(403);
    expect(foreign.headers.get("set-cookie")).toBeNull();
  });
});

function cookiesOf(response: Response): string {
  return response.headers
    .getSetCookie()
    .map((line) => line.split(";")[0])
    .join("; ");
}
