import {
  postSignInForm,
  sessionCookieOf,
  signInOutcome,
} from "../../client/owner-session.js";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { randomUUID } from "node:crypto";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  approveAsDrawn,
  authorize,
  authorizeQuery,
  CALLBACK,
  chosenFields,
  codeFor,
  connect,
  issuerOrigin,
  pkce,
  registerApp,
  sentTo,
  token,
  type App,
} from "../../utils/signed-in.js";
import { checkDeviceCode } from "../../utils/device-check.js";
import {
  serveClientDocuments,
  type ClientDocuments,
} from "../../utils/client-documents.js";
import {
  asDrawn,
  decodeEntities,
  heldOn,
  readControls,
} from "../../utils/approval-form.js";
import { visibleText } from "../../utils/page-html.js";
import { testAuthenticator } from "../../utils/passkey-authenticator.js";
import { TEST_OWNER } from "../../utils/target.js";

// The clock only goes forward, so each case signs the stale session in first, lets six minutes pass, then signs the fresh one in; each sign-in uses its own address.
let server: FreshServer;
let origin: string;

const CLIENT_HEADER = "x-conformance-client";
const MINUTE = 60 * 1000;
let addresses = 0;

beforeAll(async () => {
  server = await bootFreshServer("recent-sign-in-consent", {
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

async function signIn(): Promise<string> {
  const response = await postSignInForm(server.apiUrl, origin, TEST_OWNER, {
    [CLIENT_HEADER]: nextAddress(),
  });
  expect(signInOutcome(response)).toBe("signed_in");
  const cookie = /(?:^|,\s*)([\w.-]*marfa_session=[^;]+)/.exec(
    response.headers.get("set-cookie") ?? "",
  )?.[1];
  expect(cookie, "sign-in set no session cookie").toBeTruthy();
  return cookie!;
}

async function pass(ms: number): Promise<void> {
  await server.advanceClock(ms);
}

// Longer than the fifteen minutes sign-in stays recent and device code lookups are counted over, so a case never spends the previous one's lookups.
async function staleAndFresh(): Promise<{ stale: string; fresh: string }> {
  const stale = await signIn();
  await pass(16 * MINUTE);
  return { stale, fresh: await signIn() };
}

function ownerPost(
  path: string,
  cookie: string,
  form: URLSearchParams,
  headers: Record<string, string> = {},
): Promise<Response> {
  return fetch(`${server.apiUrl}${path}`, {
    method: "POST",
    redirect: "manual",
    headers: {
      ...headers,
      cookie,
      origin,
      "content-type": "application/x-www-form-urlencoded",
      [CLIENT_HEADER]: nextAddress(),
    },
    body: form,
  });
}

function ownerGet(path: string, cookie: string): Promise<Response> {
  return fetch(`${server.apiUrl}${path}`, {
    redirect: "manual",
    headers: { cookie, [CLIENT_HEADER]: nextAddress() },
  });
}

async function refused(response: Response): Promise<void> {
  expect(response.status).toBe(403);
  expect(response.headers.get("x-error-code")).toBe("forbidden");
  await response.body?.cancel();
}

const BROWSER = {
  accept: "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
};

const SCRIPT = { accept: "application/json, text/html" };

async function refusedForScript(response: Response): Promise<void> {
  expect(response.status).toBe(403);
  expect(response.headers.get("content-type")).toContain("application/json");
  const body = (await response.json()) as {
    error: { code: string; details?: { needs?: string } };
  };
  expect(body.error.code).toBe("forbidden");
  expect(body.error.details?.needs).toBe("recent_sign_in");
}

async function signInLinkOf(response: Response): Promise<string> {
  expect(response.status).toBe(403);
  expect(response.headers.get("x-error-code")).toBe("forbidden");
  expect(response.headers.get("content-type")).toContain("text/html");
  expect(response.headers.get("location")).toBeNull();
  const href = /<a\b[^>]*href="([^"]*)"[^>]*>Sign In<\/a>/.exec(
    await response.text(),
  )?.[1];
  expect(href, "the page holds no Sign In link").toBeTruthy();
  return decodeEntities(href!);
}

async function signInThrough(
  link: string,
  cookie: string,
): Promise<{ cookie: string; location: URL }> {
  const shown = await ownerGet(link, cookie);
  expect(shown.status).toBe(200);
  const controls = readControls(await shown.text());
  expect(controls.some((c) => c.type === "password")).toBe(true);
  const hidden = controls
    .filter((c) => c.type === "hidden")
    .map((c): [string, string] => [c.name, c.value]);
  const signedIn = await ownerPost(
    "/auth/sign-in",
    cookie,
    new URLSearchParams([
      ...hidden,
      ["username", TEST_OWNER.username],
      ["password", TEST_OWNER.password],
    ]),
    BROWSER,
  );
  expect(signInOutcome(signedIn)).toBe("signed_in");
  const next = sessionCookieOf(signedIn);
  expect(next, "sign-in set no session cookie").toBeTruthy();
  return {
    cookie: next!,
    location: new URL(signedIn.headers.get("location")!, server.apiUrl),
  };
}

function confirmItsYou(body: unknown, cookie: string): Promise<Response> {
  return fetch(`${server.apiUrl}/auth/confirm`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      origin,
      cookie,
      [CLIENT_HEADER]: nextAddress(),
    },
    body: JSON.stringify(body),
  });
}

async function passkeyOptions(
  ceremony: "registration" | "sign-in",
  cookie: string,
): Promise<{ challenge: string; cookie: string }> {
  const response = await fetch(
    `${server.apiUrl}/auth/passkeys/${ceremony}/options`,
    {
      method: "POST",
      headers: { cookie, origin, [CLIENT_HEADER]: nextAddress() },
    },
  );
  expect(response.status).toBe(200);
  const body = (await response.json()) as { challenge: string };
  const set = response.headers
    .getSetCookie()
    .map((line) => line.split(";")[0])
    .join("; ");
  return {
    challenge: body.challenge,
    cookie: [cookie, set].filter(Boolean).join("; "),
  };
}

interface Device {
  clientId: string;
  userCode: string;
  deviceCode: string;
}

async function registerDeviceClient(): Promise<string> {
  const response = await fetch(`${server.apiUrl}/oauth/register`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      client_name: "recent-sign-in device",
      application_type: "native",
      grant_types: [
        "urn:ietf:params:oauth:grant-type:device_code",
        "refresh_token",
      ],
      response_types: [],
      token_endpoint_auth_method: "none",
    }),
  });
  expect(response.status).toBe(201);
  return ((await response.json()) as { client_id: string }).client_id;
}

async function deviceCode(scope: string, clientId?: string): Promise<Device> {
  const id = clientId ?? (await registerDeviceClient());
  const response = await fetch(`${server.apiUrl}/oauth/device-authorization`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ client_id: id, scope }),
  });
  expect(response.status).toBe(200);
  const body = (await response.json()) as {
    user_code: string;
    device_code: string;
  };
  return {
    clientId: id,
    userCode: body.user_code,
    deviceCode: body.device_code,
  };
}

function checked(device: Device, cookie: string): Promise<void> {
  return checkDeviceCode(server.apiUrl, origin, cookie, device.userCode, {
    [CLIENT_HEADER]: nextAddress(),
  });
}

async function deviceScreen(device: Device, cookie: string): Promise<Response> {
  await checked(device, cookie);
  return ownerGet(
    `/auth/device/consent?user_code=${encodeURIComponent(device.userCode)}`,
    cookie,
  );
}

async function deviceApproval(
  device: Device,
  cookie: string,
  scopes: readonly string[],
  headers: Record<string, string> = {},
  held = "",
): Promise<Response> {
  await checked(device, cookie);
  return ownerPost(
    "/auth/device/consent",
    cookie,
    new URLSearchParams([
      ["user_code", device.userCode],
      ["decision", "approve"],
      ...chosenFields(scopes, held),
    ]),
    headers,
  );
}

async function devicePoll(
  device: Device,
): Promise<{ status: number; scope?: string; accessToken?: string }> {
  const response = await fetch(`${server.apiUrl}/oauth/token`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "urn:ietf:params:oauth:grant-type:device_code",
      device_code: device.deviceCode,
      client_id: device.clientId,
    }),
  });
  const body = (await response.json()) as {
    scope?: string;
    access_token?: string;
  };
  return {
    status: response.status,
    scope: body.scope,
    accessToken: body.access_token,
  };
}

function scopesOf(scope: string | undefined): string[] {
  return (scope ?? "").split(" ").filter(Boolean).sort();
}

describe("approving a device", () => {
  it("refuses a session that signed in more than fifteen minutes ago 403 for a permission, and a fresh session approves the same code", async () => {
    const { stale, fresh } = await staleAndFresh();
    const device = await deviceCode("core.note:read keys.manage");
    await refused(
      await deviceApproval(device, stale, ["core.note:read", "keys.manage"]),
    );
    // The witness: the refusal left the code pending, so a fresh session
    // approves the very request, and the token carries the permission.
    const approved = await deviceApproval(device, fresh, [
      "core.note:read",
      "keys.manage",
    ]);
    expect(approved.status).toBe(200);
    await approved.body?.cancel();
    const polled = await devicePoll(device);
    expect(polled.status).toBe(200);
    expect(scopesOf(polled.scope)).toEqual(["core.note:read", "keys.manage"]);
  });

  it("refuses a session that signed in more than fifteen minutes ago 403 for a write, and a fresh session approves the same code", async () => {
    const { stale, fresh } = await staleAndFresh();
    for (const write of ["core.note:write", "*:write", "content:write"]) {
      const device = await deviceCode(`core.note:read ${write}`);
      await refused(
        await deviceApproval(device, stale, ["core.note:read", write]),
      );
      const approved = await deviceApproval(device, fresh, [
        "core.note:read",
        write,
      ]);
      expect(approved.status, write).toBe(200);
      await approved.body?.cancel();
      const polled = await devicePoll(device);
      expect(polled.status, write).toBe(200);
      expect(scopesOf(polled.scope), write).toEqual(
        ["core.note:read", write].sort(),
      );
    }
  });

  it("refuses a session that signed in more than fifteen minutes ago 403 for scopes that only read, and a fresh session approves the same code", async () => {
    const { stale, fresh } = await staleAndFresh();
    const reads = [
      "core.note:read",
      "edge.parent-of:read",
      "metadata:read",
      "profile.name:read",
      "offline_access",
    ];
    const device = await deviceCode(
      [...reads, "keys.manage", "core.note:write"].join(" "),
    );
    await refused(await deviceApproval(device, stale, reads));
    // The witness: the refusals left the code pending, so a fresh session
    // approves the very request.
    const approved = await deviceApproval(device, fresh, reads);
    expect(approved.status).toBe(200);
    await approved.body?.cancel();
    const polled = await devicePoll(device);
    expect(polled.status).toBe(200);
    expect(scopesOf(polled.scope)).toEqual([...reads].sort());
  });

  it("approves from a session that signed in more than fifteen minutes ago a permission the app was approved for before", async () => {
    const stale = await signIn();
    const client = await registerDeviceClient();
    const first = await deviceCode("core.note:read keys.manage", client);
    const approvedFirst = await deviceApproval(first, stale, [
      "core.note:read",
      "keys.manage",
    ]);
    expect(approvedFirst.status).toBe(200);
    await approvedFirst.body?.cancel();
    expect((await devicePoll(first)).status).toBe(200);
    await pass(16 * MINUTE);
    const again = await deviceCode("core.note:read keys.manage", client);
    const held = heldOn(await (await deviceScreen(again, stale)).text());
    const approved = await deviceApproval(
      again,
      stale,
      ["core.note:read", "keys.manage"],
      {},
      held,
    );
    expect(approved.status).toBe(200);
    await approved.body?.cancel();
    const issued = await devicePoll(again);
    expect(issued.status).toBe(200);
    expect(issued.scope?.split(" ").sort()).toEqual([
      "core.note:read",
      "keys.manage",
    ]);
    const widened = await deviceCode(
      "core.note:read keys.manage blobs.manage",
      client,
    );
    await refused(
      await deviceApproval(
        widened,
        stale,
        ["core.note:read", "keys.manage", "blobs.manage"],
        {},
        held,
      ),
    );
  });

  it("refuses a browser that approves a device code on a screen left open past fifteen minutes 403, whatever it asks for, and leaves the code pending", async () => {
    const { stale, fresh } = await staleAndFresh();
    for (const scope of ["keys.manage", "profile.name:read"]) {
      const device = await deviceCode(`core.note:read ${scope}`);
      const scopes = ["core.note:read", scope];
      for (const headers of [BROWSER, { accept: "application/json" }, {}]) {
        await refused(await deviceApproval(device, stale, scopes, headers));
      }
      await refusedForScript(
        await deviceApproval(device, stale, scopes, SCRIPT),
      );
      // The witness: the refusals left the code pending, so a fresh session
      // approves the very same code.
      const approved = await deviceApproval(device, fresh, scopes, BROWSER);
      expect(approved.status, scope).toBe(200);
      await approved.body?.cancel();
      expect(scopesOf((await devicePoll(device)).scope), scope).toEqual(
        [...scopes].sort(),
      );
    }
  });

  it("offers a device approval posted without script from an old sign-in a Sign In link that returns to the same code, which the owner then approves", async () => {
    const { stale } = await staleAndFresh();
    const device = await deviceCode("core.note:read core.note:write");
    const query = `user_code=${encodeURIComponent(device.userCode)}`;
    const allow = async (cookie: string): Promise<Response> => {
      const shown = await ownerGet(`/auth/device/consent?${query}`, cookie);
      expect(shown.status).toBe(200);
      return ownerPost(
        "/auth/device/consent",
        cookie,
        new URLSearchParams([
          ["user_code", device.userCode],
          ["decision", "approve"],
          ...asDrawn(await shown.text()),
        ]),
        BROWSER,
      );
    };
    await checked(device, stale);
    const link = await signInLinkOf(await allow(stale));
    expect(new URL(link, server.apiUrl).searchParams.get("prompt")).toBe(
      "login",
    );
    const { cookie, location } = await signInThrough(link, stale);
    expect(location.pathname).toBe("/auth/device/check");
    expect(location.searchParams.get("user_code")).toBe(device.userCode);
    const check = await ownerGet(
      `${location.pathname}${location.search}`,
      cookie,
    );
    expect(check.status).toBe(200);
    await check.body?.cancel();
    await checked(device, cookie);
    const approved = await allow(cookie);
    expect(approved.status).toBe(200);
    await approved.body?.cancel();
    const polled = await devicePoll(device);
    expect(polled.status).toBe(200);
    expect(scopesOf(polled.scope)).toEqual([
      "core.note:read",
      "core.note:write",
    ]);
  });
});

describe("the device screen", () => {
  it("shows a session that signed in more than fifteen minutes ago a request for access the app does not hold, reads included, with the way to confirm it's them", async () => {
    const { stale, fresh } = await staleAndFresh();
    for (const scope of [
      "core.note:read keys.manage",
      "core.note:write",
      "core.note:read profile.name:read",
    ]) {
      const device = await deviceCode(scope);
      const screen = await deviceScreen(device, stale);
      expect(screen.status, scope).toBe(200);
      const text = visibleText(await screen.text());
      expect(text, scope).toContain("Confirm it’s you");
      const shown = await deviceScreen(device, fresh);
      expect(shown.status, scope).toBe(200);
      expect(visibleText(await shown.text()), scope).toContain(
        "Confirm it’s you",
      );
    }
  });

  it("shows a session that signed in more than fifteen minutes ago a request the app's standing consent covers, with no question", async () => {
    const first = await signIn();
    const client = await registerDeviceClient();
    const scope = "core.note:read profile.name:read offline_access";
    const device = await deviceCode(scope, client);
    // The witness: the first request, which the app does not hold, asks.
    const asked = await deviceScreen(device, first);
    expect(visibleText(await asked.text())).toContain("Confirm it’s you");
    const approved = await deviceApproval(device, first, scope.split(" "));
    expect(approved.status).toBe(200);
    await approved.body?.cancel();
    expect((await devicePoll(device)).status).toBe(200);
    await pass(16 * MINUTE);
    const again = await deviceScreen(await deviceCode(scope, client), first);
    expect(again.status).toBe(200);
    expect(visibleText(await again.text())).not.toContain("Confirm it’s you");
  });
});

async function consentFor(
  app: App,
  scope: string,
  cookie: string,
  extra: Record<string, string> = {},
): Promise<{ url: URL; verifier: string }> {
  const proof = pkce();
  const landed = await sentTo(
    server,
    await authorize(
      server,
      authorizeQuery(app.clientId, scope, proof, extra),
      cookie,
    ),
  );
  expect(landed?.pathname).toBe("/auth/consent");
  return { url: landed!, verifier: proof.verifier };
}

function decision(
  consent: URL,
  cookie: string,
  scopes: readonly string[],
  headers: Record<string, string> = {},
  held = "",
): Promise<Response> {
  return ownerPost(
    "/auth/consent",
    cookie,
    new URLSearchParams([
      ["decision", "approve"],
      ["authorization_request", consent.search.slice(1)],
      ...chosenFields(scopes, held),
    ]),
    headers,
  );
}

async function heldOnScreen(consent: URL, cookie: string): Promise<string> {
  const screen = await ownerGet(`${consent.pathname}${consent.search}`, cookie);
  return heldOn(await screen.text());
}

async function codeOf(response: Response): Promise<string | null | undefined> {
  const landed = await sentTo(server, response);
  expect(landed?.href.startsWith(CALLBACK)).toBe(true);
  return landed?.searchParams.get("code");
}

describe("approving an app", () => {
  it("refuses a session that signed in more than fifteen minutes ago 403 for a permission or a write, and a fresh session approves the same request", async () => {
    const { stale, fresh } = await staleAndFresh();
    for (const gated of ["keys.manage", "core.note:write", "content:write"]) {
      const scope = `core.note:read ${gated}`;
      const app = await registerApp(server, scope);
      const { url } = await consentFor(app, scope, stale);
      await refused(await decision(url, stale, scope.split(" ")));
      const code = await codeOf(await decision(url, fresh, scope.split(" ")));
      expect(code, gated).toBeTruthy();
    }
  });

  it("refuses a session that signed in more than fifteen minutes ago 403 for scopes that only read, and a fresh session approves the same request", async () => {
    const { stale, fresh } = await staleAndFresh();
    const reads = [
      "core.note:read",
      "edge.parent-of:read",
      "metadata:read",
      "profile:read",
      "offline_access",
    ];
    const scope = [...reads, "keys.manage", "core.note:write"].join(" ");
    const app = await registerApp(server, scope);
    const { url, verifier } = await consentFor(app, scope, stale);
    await refused(await decision(url, stale, reads));
    // The witness: a fresh session approves the very request.
    const code = await codeOf(await decision(url, fresh, reads));
    expect(code).toBeTruthy();
    const exchanged = await token(server, {
      grant_type: "authorization_code",
      code: code!,
      redirect_uri: CALLBACK,
      code_verifier: verifier,
      client_id: app.clientId,
    });
    expect(exchanged.status).toBe(200);
    expect(scopesOf(exchanged.body.scope)).toEqual([...reads].sort());
  });

  it("approves from a session that signed in more than fifteen minutes ago a permission the app was approved for before, and refuses a second one", async () => {
    const first = await signIn();
    const scope = "core.note:read keys.manage";
    const app = await registerApp(server, `${scope} blobs.manage`);
    await codeFor(server, origin, first, app, scope);
    await pass(16 * MINUTE);
    // The witness: the same session is refused a permission the app does not
    // hold, in the same request.
    const wider = `${scope} blobs.manage`;
    const asked = await consentFor(app, wider, first, { prompt: "consent" });
    await refused(
      await decision(
        asked.url,
        first,
        wider.split(" "),
        {},
        await heldOnScreen(asked.url, first),
      ),
    );
    const held = await consentFor(app, scope, first, { prompt: "consent" });
    expect(
      await codeOf(
        await decision(
          held.url,
          first,
          scope.split(" "),
          {},
          await heldOnScreen(held.url, first),
        ),
      ),
    ).toBeTruthy();
  });

  it("refuses a browser that approves a request on a screen left open past fifteen minutes 403, whatever it asks for, and issues no code", async () => {
    const { stale, fresh } = await staleAndFresh();
    for (const gated of ["keys.manage", "core.note:write", "profile:read"]) {
      const scope = `core.note:read ${gated}`;
      const app = await registerApp(server, scope);
      const { url } = await consentFor(app, scope, stale);
      for (const headers of [BROWSER, { accept: "application/json" }, {}])
        await refused(await decision(url, stale, scope.split(" "), headers));
      await refusedForScript(
        await decision(url, stale, scope.split(" "), SCRIPT),
      );
      // The witness: a fresh session approves the very same request.
      expect(
        await codeOf(await decision(url, fresh, scope.split(" "), BROWSER)),
        gated,
      ).toBeTruthy();
    }
  });

  it("refuses a session that signed in more than fifteen minutes ago 403 for a request mixing access the app holds with access it does not, and approves the held part alone", async () => {
    const first = await signIn();
    const held = "core.note:read";
    const app = await registerApp(server, `${held} profile:read`);
    await codeFor(server, origin, first, app, held);
    await pass(16 * MINUTE);
    const wider = `${held} profile:read`;
    const asked = await consentFor(app, wider, first);
    await refused(
      await decision(
        asked.url,
        first,
        wider.split(" "),
        {},
        await heldOnScreen(asked.url, first),
      ),
    );
    const again = await consentFor(app, held, first, { prompt: "consent" });
    expect(
      await codeOf(
        await decision(
          again.url,
          first,
          [held],
          {},
          await heldOnScreen(again.url, first),
        ),
      ),
    ).toBeTruthy();
  });

  it("refuses a session that signed in more than fifteen minutes ago 403 for offline_access added to access the app holds, and answers offline_access the app holds with a code", async () => {
    const first = await signIn();
    const held = "core.note:read";
    const app = await registerApp(server, `${held} offline_access`);
    await codeFor(server, origin, first, app, held);
    const keeping = await registerApp(server, `${held} offline_access`);
    await codeFor(server, origin, first, keeping, `${held} offline_access`);
    await pass(16 * MINUTE);
    const added = `${held} offline_access`;
    const asked = await consentFor(app, added, first);
    await refused(
      await decision(
        asked.url,
        first,
        added.split(" "),
        {},
        await heldOnScreen(asked.url, first),
      ),
    );
    const { silent } = await codeFor(server, origin, first, keeping, added);
    expect(silent).toBe(true);
  });

  it("approves a request that only reads once a session that signed in more than fifteen minutes ago confirms it's the owner, by password or by passkey", async () => {
    const stale = await signIn();
    const rpID = new URL(origin).hostname;
    const device = testAuthenticator();
    const options = await passkeyOptions("registration", stale);
    const added = await fetch(`${server.apiUrl}/auth/passkeys/registration`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        origin,
        cookie: options.cookie,
        [CLIENT_HEADER]: nextAddress(),
      },
      body: JSON.stringify({
        name: "Consent key",
        response: device.registration(options.challenge, origin, rpID),
      }),
    });
    expect(added.status).toBe(201);
    await pass(16 * MINUTE);
    const scope = "core.note:read offline_access";
    const proofs: Record<string, (cookie: string) => Promise<Response>> = {
      password: (cookie) =>
        confirmItsYou({ password: TEST_OWNER.password }, cookie),
      passkey: async (cookie) => {
        const asked = await passkeyOptions("sign-in", cookie);
        return confirmItsYou(
          { passkey: device.authentication(asked.challenge, origin, 1, rpID) },
          asked.cookie,
        );
      },
    };
    let cookie = stale;
    for (const [way, confirm] of Object.entries(proofs)) {
      const app = await registerApp(server, scope);
      const { url } = await consentFor(app, scope, cookie);
      await refusedForScript(
        await decision(url, cookie, scope.split(" "), SCRIPT),
      );
      const confirmed = await confirm(cookie);
      expect(confirmed.status, way).toBe(200);
      cookie = sessionCookieOf(confirmed)!;
      expect(cookie, way).toBeTruthy();
      expect(
        await codeOf(await decision(url, cookie, scope.split(" "))),
        way,
      ).toBeTruthy();
      await pass(16 * MINUTE);
    }
  });

  it("offers a form posted without script from an old sign-in a Sign In link that returns to the same request, which the owner then approves", async () => {
    const { stale } = await staleAndFresh();
    const scope = "core.note:read core.note:write";
    const app = await registerApp(server, scope);
    const { url } = await consentFor(app, scope, stale);
    const link = await signInLinkOf(
      await decision(url, stale, scope.split(" "), BROWSER),
    );
    const added = new URL(url);
    added.searchParams.append("return_to", "https://elsewhere.example/");
    const pointed = await signInThrough(
      await signInLinkOf(
        await decision(added, stale, scope.split(" "), BROWSER),
      ),
      stale,
    );
    expect(pointed.location.origin).toBe(new URL(server.apiUrl).origin);
    expect(pointed.location.pathname).toBe("/auth/consent");
    const { cookie, location } = await signInThrough(link, stale);
    expect(location.pathname).toBe("/auth/consent");
    expect([...location.searchParams]).toEqual([...url.searchParams]);
    const landed = await approveAsDrawn(server, origin, cookie, location);
    expect(landed?.href.startsWith(CALLBACK)).toBe(true);
    expect(landed?.searchParams.get("code")).toBeTruthy();
  });
});

describe("the authorization screen", () => {
  it("shows a session that signed in more than fifteen minutes ago a request for access the app does not hold, reads included, with the way to confirm it's them", async () => {
    const { stale, fresh } = await staleAndFresh();
    for (const scope of [
      "core.note:read keys.manage",
      "core.note:write",
      "core.note:read edge.parent-of:read profile:read",
    ]) {
      const app = await registerApp(server, scope);
      const { url } = await consentFor(app, scope, stale);
      const screen = await ownerGet(`${url.pathname}${url.search}`, stale);
      expect(screen.status, scope).toBe(200);
      const text = visibleText(await screen.text());
      expect(text, scope).toContain("Confirm it’s you");
      const shown = await ownerGet(`${url.pathname}${url.search}`, fresh);
      expect(shown.status, scope).toBe(200);
      expect(visibleText(await shown.text()), scope).toContain(
        "Confirm it’s you",
      );
    }
  });

  it("shows a session that signed in more than fifteen minutes ago a request the app's standing consent covers, with no question", async () => {
    const first = await signIn();
    const scope =
      "core.note:read edge.parent-of:read profile:read offline_access";
    const app = await registerApp(server, scope);
    // The witness: the first request, which the app does not hold, asks.
    const asked = await consentFor(app, scope, first);
    const screen = await ownerGet(
      `${asked.url.pathname}${asked.url.search}`,
      first,
    );
    expect(visibleText(await screen.text())).toContain("Confirm it’s you");
    await codeFor(server, origin, first, app, scope);
    await pass(16 * MINUTE);
    const { url } = await consentFor(app, scope, first, { prompt: "consent" });
    const shown = await ownerGet(`${url.pathname}${url.search}`, first);
    expect(shown.status).toBe(200);
    expect(visibleText(await shown.text())).not.toContain("Confirm it’s you");
  });

  it("answers a request a standing consent covers with a code, whatever the age of the session", async () => {
    for (const scope of [
      "core.note:read keys.manage",
      "core.note:read profile:read offline_access",
    ]) {
      const first = await signIn();
      const app = await registerApp(server, scope);
      await codeFor(server, origin, first, app, scope);
      await pass(16 * MINUTE);
      const { silent } = await codeFor(server, origin, first, app, scope);
      expect(silent, scope).toBe(true);
    }
  });

  it("sends a request that only reads and no standing consent covers to the redirect URI as consent_required under prompt=none, whatever the age of the session", async () => {
    const { stale, fresh } = await staleAndFresh();
    const scope = "core.note:read offline_access";
    for (const cookie of [stale, fresh]) {
      const app = await registerApp(server, scope);
      const landed = await sentTo(
        server,
        await authorize(
          server,
          authorizeQuery(app.clientId, scope, pkce(), { prompt: "none" }),
          cookie,
        ),
      );
      expect(landed?.href.startsWith(CALLBACK)).toBe(true);
      expect(landed?.searchParams.get("error")).toBe("consent_required");
      expect(landed?.searchParams.get("code")).toBeNull();
    }
  });

  it("shows the sign-in form to a browser that holds a session and opens the sign-in page with prompt=login", async () => {
    const { stale } = await staleAndFresh();
    const page = await ownerGet(
      `/auth/sign-in?prompt=login&return_to=${encodeURIComponent("/auth/forgot-password")}`,
      stale,
    );
    expect(page.status).toBe(200);
    expect(
      readControls(await page.text()).some((c) => c.type === "password"),
    ).toBe(true);
  });
});

const VENDOR_SCOPE = "content:write metadata.types:write";
const DEVICE_GRANT = "urn:ietf:params:oauth:grant-type:device_code";

async function readsItem(accessToken: string, id: string): Promise<boolean> {
  const response = await fetch(`${server.apiUrl}/items/${id}`, {
    headers: { authorization: `Bearer ${accessToken}` },
  });
  await response.body?.cancel();
  return response.status === 200;
}

async function vendorClaimedSince(
  cookie: string,
): Promise<{ early: App; earlyToken: string; item: string }> {
  const tag = Array.from({ length: 8 }, () =>
    String.fromCharCode(97 + Math.floor(Math.random() * 26)),
  ).join("");
  const vendor = `app.vendor${tag}`;
  const registration = {
    software_id: `dev.example.${randomUUID()}`,
    grant_types: ["authorization_code", "refresh_token", DEVICE_GRANT],
  };
  const early = await registerApp(server, VENDOR_SCOPE, registration);
  const earlyToken = (
    await connect(server, origin, cookie, early, VENDOR_SCOPE)
  ).access_token!;
  const claimer = await registerApp(server, VENDOR_SCOPE, registration);
  const claimed = (await connect(server, origin, cookie, claimer, VENDOR_SCOPE))
    .access_token!;
  const send = (path: string, body: unknown) =>
    fetch(`${server.apiUrl}${path}`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${claimed}`,
        "content-type": "application/json",
      },
      body: JSON.stringify(body),
    });
  const type = await send("/types", {
    id: `${vendor}.setting`,
    version: 1,
    fields: { title: { type: "string" } },
  });
  expect(type.status, await type.text()).toBe(201);
  const made = await send("/items", {
    type: `${vendor}.setting`,
    properties: { title: "kept by the claiming sign-in" },
  });
  expect(made.status).toBe(201);
  const item = ((await made.json()) as { item: { id: string } }).item.id;
  expect(await readsItem(claimed, item)).toBe(true);
  expect(await readsItem(earlyToken, item)).toBe(false);
  return { early, earlyToken, item };
}

async function confirmedByPassword(cookie: string): Promise<string> {
  const confirmed = await confirmItsYou(
    { password: TEST_OWNER.password },
    cookie,
  );
  expect(confirmed.status).toBe(200);
  const next = sessionCookieOf(confirmed);
  expect(next, "confirming set no session cookie").toBeTruthy();
  return next!;
}

describe("approving access the app holds that would share a vendor", () => {
  it("shows an app's held request that would share a vendor with the way to confirm it's them, refuses it 403 from a session that signed in more than fifteen minutes ago, and approves it once confirmed", async () => {
    const stale = await signIn();
    const { early, earlyToken, item } = await vendorClaimedSince(stale);
    await pass(16 * MINUTE);
    const { url, verifier } = await consentFor(early, VENDOR_SCOPE, stale);
    const screen = await ownerGet(`${url.pathname}${url.search}`, stale);
    expect(screen.status).toBe(200);
    const html = await screen.text();
    expect(visibleText(html)).toContain("Confirm it’s you");
    const held = heldOn(html);
    const scopes = VENDOR_SCOPE.split(" ");
    await refused(await decision(url, stale, scopes, {}, held));
    await refusedForScript(await decision(url, stale, scopes, SCRIPT, held));
    expect(await readsItem(earlyToken, item)).toBe(false);
    const cookie = await confirmedByPassword(stale);
    const code = await codeOf(await decision(url, cookie, scopes, {}, held));
    const exchanged = await token(server, {
      grant_type: "authorization_code",
      code: code!,
      redirect_uri: CALLBACK,
      code_verifier: verifier,
      client_id: early.clientId,
    });
    expect(exchanged.status).toBe(200);
    expect(await readsItem(exchanged.body.access_token!, item)).toBe(true);
  });

  it("approves an app's held request that would share a vendor from a fresh session, then answers it with a code and no question from an older one", async () => {
    const stale = await signIn();
    const { early, item } = await vendorClaimedSince(stale);
    await pass(16 * MINUTE);
    const fresh = await signIn();
    const { url, verifier } = await consentFor(early, VENDOR_SCOPE, fresh);
    const screen = await ownerGet(`${url.pathname}${url.search}`, fresh);
    const drawn = await screen.text();
    expect(visibleText(drawn)).toContain("Confirm it’s you");
    const code = await codeOf(
      await decision(url, fresh, VENDOR_SCOPE.split(" "), {}, heldOn(drawn)),
    );
    const exchanged = await token(server, {
      grant_type: "authorization_code",
      code: code!,
      redirect_uri: CALLBACK,
      code_verifier: verifier,
      client_id: early.clientId,
    });
    expect(exchanged.status).toBe(200);
    expect(await readsItem(exchanged.body.access_token!, item)).toBe(true);
    const { silent } = await codeFor(
      server,
      origin,
      stale,
      early,
      VENDOR_SCOPE,
    );
    expect(silent).toBe(true);
    const again = await consentFor(early, VENDOR_SCOPE, stale, {
      prompt: "consent",
    });
    const shown = await ownerGet(
      `${again.url.pathname}${again.url.search}`,
      stale,
    );
    expect(shown.status).toBe(200);
    expect(visibleText(await shown.text())).not.toContain("Confirm it’s you");
  });

  it("shows a device code the app holds that would share a vendor with the way to confirm it's them, refuses it 403 from a session that signed in more than fifteen minutes ago, and approves it once confirmed", async () => {
    const stale = await signIn();
    const { early, earlyToken, item } = await vendorClaimedSince(stale);
    await pass(16 * MINUTE);
    const device = await deviceCode(VENDOR_SCOPE, early.clientId);
    const screen = await deviceScreen(device, stale);
    expect(screen.status).toBe(200);
    const html = await screen.text();
    expect(visibleText(html)).toContain("Confirm it’s you");
    const held = heldOn(html);
    const scopes = VENDOR_SCOPE.split(" ");
    await refused(await deviceApproval(device, stale, scopes, {}, held));
    await refusedForScript(
      await deviceApproval(device, stale, scopes, SCRIPT, held),
    );
    expect(await readsItem(earlyToken, item)).toBe(false);
    const cookie = await confirmedByPassword(stale);
    const approved = await deviceApproval(device, cookie, scopes, {}, held);
    expect(approved.status).toBe(200);
    await approved.body?.cancel();
    const polled = await devicePoll(device);
    expect(polled.status).toBe(200);
    expect(await readsItem(polled.accessToken!, item)).toBe(true);
  });

  it("approves a device code the app holds that would share a vendor from a fresh session, then one that shares nothing new from an older session with no question", async () => {
    const stale = await signIn();
    const { early, item } = await vendorClaimedSince(stale);
    await pass(16 * MINUTE);
    const fresh = await signIn();
    const scopes = VENDOR_SCOPE.split(" ");
    const device = await deviceCode(VENDOR_SCOPE, early.clientId);
    const drawn = await (await deviceScreen(device, fresh)).text();
    expect(visibleText(drawn)).toContain("Confirm it’s you");
    const held = heldOn(drawn);
    const approved = await deviceApproval(device, fresh, scopes, {}, held);
    expect(approved.status).toBe(200);
    await approved.body?.cancel();
    const polled = await devicePoll(device);
    expect(polled.status).toBe(200);
    expect(await readsItem(polled.accessToken!, item)).toBe(true);
    const again = await deviceCode(VENDOR_SCOPE, early.clientId);
    const screen = await deviceScreen(again, stale);
    expect(screen.status).toBe(200);
    const html = await screen.text();
    expect(visibleText(html)).not.toContain("Confirm it’s you");
    const second = await deviceApproval(again, stale, scopes, {}, heldOn(html));
    expect(second.status).toBe(200);
    await second.body?.cancel();
    expect((await devicePoll(again)).status).toBe(200);
  });
});

const ANOTHER_CALLBACK = "http://127.0.0.1:9/another";
const DOCUMENT_SCOPE = "core.note:read";

describe("approving access the app holds that would approve a redirect not approved before", () => {
  let documents: ClientDocuments;

  beforeAll(async () => {
    documents = await serveClientDocuments(
      server,
      "published.recent-sign-in.example",
    );
  });

  afterAll(async () => {
    await documents.close();
  });

  const document = {
    client_name: "A published app",
    grant_types: ["authorization_code", "refresh_token", DEVICE_GRANT],
    scope: DOCUMENT_SCOPE,
  };

  // The server reads a client's metadata document again once an hour has passed, so the redirect added here reaches its registration.
  async function approvedThenWidened(cookie: string): Promise<App> {
    const clientId = documents.publish({
      ...document,
      redirect_uris: [CALLBACK],
    });
    const app = { clientId };
    const { silent } = await codeFor(
      server,
      origin,
      cookie,
      app,
      DOCUMENT_SCOPE,
    );
    expect(silent).toBe(false);
    documents.replace(clientId, {
      ...document,
      redirect_uris: [CALLBACK, ANOTHER_CALLBACK],
    });
    await pass(61 * MINUTE);
    return app;
  }

  async function landing(
    app: App,
    cookie: string,
    redirect: string,
    extra: Record<string, string> = {},
  ): Promise<URL | undefined> {
    return sentTo(
      server,
      await authorize(
        server,
        authorizeQuery(app.clientId, DOCUMENT_SCOPE, pkce(), {
          redirect_uri: redirect,
          ...extra,
        }),
        cookie,
      ),
    );
  }

  it("answers a request to a redirect the app's approval covers with a code and no question, and shows a request to one its metadata document added since with the way to confirm it's them, refuses it 403 from a session that signed in more than fifteen minutes ago, and approves it once confirmed", async () => {
    const stale = await signIn();
    const app = await approvedThenWidened(stale);
    const approved = await landing(app, stale, CALLBACK);
    expect(approved?.href.startsWith(CALLBACK)).toBe(true);
    expect(approved?.searchParams.get("code")).toBeTruthy();
    const { url } = await consentFor(app, DOCUMENT_SCOPE, stale, {
      redirect_uri: ANOTHER_CALLBACK,
    });
    const screen = await ownerGet(`${url.pathname}${url.search}`, stale);
    expect(screen.status).toBe(200);
    const html = await screen.text();
    expect(visibleText(html)).toContain("Confirm it’s you");
    const held = heldOn(html);
    const scopes = [DOCUMENT_SCOPE];
    await refused(await decision(url, stale, scopes, {}, held));
    await refusedForScript(await decision(url, stale, scopes, SCRIPT, held));
    expect((await landing(app, stale, ANOTHER_CALLBACK))?.pathname).toBe(
      "/auth/consent",
    );
    const cookie = await confirmedByPassword(stale);
    const answered = await sentTo(
      server,
      await decision(url, cookie, scopes, {}, held),
    );
    expect(answered?.href.startsWith(ANOTHER_CALLBACK)).toBe(true);
    expect(answered?.searchParams.get("code")).toBeTruthy();
    await pass(16 * MINUTE);
    const again = await landing(app, cookie, ANOTHER_CALLBACK);
    expect(again?.href.startsWith(ANOTHER_CALLBACK)).toBe(true);
    expect(again?.searchParams.get("code")).toBeTruthy();
  });

  it("sends a request to a redirect its metadata document added since to that redirect as consent_required under prompt=none, and answers one to a redirect the app's approval covers with a code", async () => {
    const cookie = await signIn();
    const app = await approvedThenWidened(cookie);
    const approved = await landing(app, cookie, CALLBACK, { prompt: "none" });
    expect(approved?.href.startsWith(CALLBACK)).toBe(true);
    expect(approved?.searchParams.get("code")).toBeTruthy();
    const added = await landing(app, cookie, ANOTHER_CALLBACK, {
      prompt: "none",
    });
    expect(added?.href.startsWith(ANOTHER_CALLBACK)).toBe(true);
    expect(added?.searchParams.get("error")).toBe("consent_required");
    expect(added?.searchParams.get("code")).toBeNull();
  });

  it("shows a device code the app holds whose approval would approve a redirect its metadata document added since with the way to confirm it's them, refuses it 403 from a session that signed in more than fifteen minutes ago, leaving the code pending, and approves it once confirmed", async () => {
    const stale = await signIn();
    const app = await approvedThenWidened(stale);
    const device = await deviceCode(DOCUMENT_SCOPE, app.clientId);
    const screen = await deviceScreen(device, stale);
    expect(screen.status).toBe(200);
    const html = await screen.text();
    expect(visibleText(html)).toContain("Confirm it’s you");
    const held = heldOn(html);
    const scopes = [DOCUMENT_SCOPE];
    await refused(await deviceApproval(device, stale, scopes, {}, held));
    await refusedForScript(
      await deviceApproval(device, stale, scopes, SCRIPT, held),
    );
    expect((await devicePoll(device)).status).toBe(400);
    expect((await landing(app, stale, ANOTHER_CALLBACK))?.pathname).toBe(
      "/auth/consent",
    );
    const cookie = await confirmedByPassword(stale);
    const approved = await deviceApproval(device, cookie, scopes, {}, held);
    expect(approved.status).toBe(200);
    await approved.body?.cancel();
    expect((await devicePoll(device)).status).toBe(200);
    const again = await landing(app, cookie, ANOTHER_CALLBACK);
    expect(again?.href.startsWith(ANOTHER_CALLBACK)).toBe(true);
    expect(again?.searchParams.get("code")).toBeTruthy();
  });
});
