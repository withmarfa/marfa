import { postSignInForm, signInOutcome } from "../../client/owner-session.js";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { rm } from "node:fs/promises";
import {
  bootUnclaimedServer,
  stopServer,
} from "../../../scripts/marfa-server.js";
import { validatorFor, type OpenApiDocument } from "../../utils/openapi.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  FRESH_SERVER_TIMEOUT_MS,
  keepStatusLog,
} from "../../utils/fresh-server.js";
import { testAuthenticator } from "../../utils/passkey-authenticator.js";
import { visibleText } from "../../utils/page-html.js";
import { faultsOn } from "../../utils/store-faults.js";
import { tempFolder } from "../../utils/temp-folder.js";

let document: OpenApiDocument;
async function expectMatchesSchema(
  method: string,
  path: string,
  status: number,
  body: unknown,
) {
  const schema =
    document.paths[path]?.[method.toLowerCase()]?.responses?.[String(status)]
      ?.content?.["application/json"]?.schema;
  expect(schema).toBeDefined();
  const validate = validatorFor(schema, document);
  expect(validate(body), JSON.stringify(validate.errors)).toBe(true);
}

// Passkeys need a host name, so the instance signs in at localhost.
const HOST = "localhost";
let state: string,
  server: { url: string; controlSocket: string },
  base: string,
  ownerCookie: string;
function onLocalhost(url: string): string {
  const own = new URL(url);
  own.hostname = HOST;
  return own.origin;
}
const owner = {
  username: "owner",
  password: "correct horse battery",
};
const first = testAuthenticator(),
  second = testAuthenticator();
let firstId: string, secondId: string;
const cookie = (response: Response) =>
  response.headers
    .getSetCookie()
    .map((value) => value.split(";")[0])
    .join("; ");
function signInForm(credentials: { username: string; password: string }) {
  return postSignInForm(base, base, credentials);
}
function post(path: string, body: unknown, cookies = "") {
  return fetch(base + path, {
    method: "POST",
    headers: {
      origin: base,
      cookie: cookies,
      "content-type": "application/json",
    },
    body: JSON.stringify(body),
  });
}
const OPTIONS = {
  register: "/auth/passkeys/registration/options",
  authenticate: "/auth/passkeys/sign-in/options",
};
async function options(
  kind: "register" | "authenticate",
  cookies = kind === "register" ? ownerCookie : "",
) {
  const response = await fetch(base + OPTIONS[kind], {
    method: "POST",
    headers: { origin: base, cookie: cookies },
  });
  expect(response.status).toBe(200);
  return {
    body: (await response.json()) as { challenge: string },
    cookie: [cookies, cookie(response)].filter(Boolean).join("; "),
  };
}
async function register(
  device: ReturnType<typeof testAuthenticator>,
  name: string,
) {
  const challenge = await options("register");
  const response = await post(
    "/auth/passkeys/registration",
    {
      name,
      response: device.registration(challenge.body.challenge, base, HOST),
    },
    challenge.cookie,
  );
  expect(response.status).toBe(201);
  return (await response.json()) as { id: string };
}
async function signIn(
  device: ReturnType<typeof testAuthenticator>,
  counter: number,
) {
  const challenge = await options("authenticate");
  return post(
    "/auth/passkeys/sign-in",
    {
      response: device.authentication(
        challenge.body.challenge,
        base,
        counter,
        HOST,
      ),
    },
    challenge.cookie,
  );
}
beforeAll(async () => {
  state = tempFolder("marfa-passkey-conformance-");
  server = await bootUnclaimedServer({ state });
  base = onLocalhost(server.url);
  const moved = await controlRequest(server.controlSocket, "/config", {
    method: "PATCH",
    body: { sign_in_address: base, confirm_sign_in_address_change: true },
  });
  expect(moved.status, JSON.stringify(moved.body)).toBe(200);
  document = (await (
    await fetch(base + "/openapi.json")
  ).json()) as OpenApiDocument;
  const setup = await controlRequest(
    server.controlSocket,
    "/_control/setup/code",
    { method: "POST", body: {} },
  );
  expect(
    (await post("/owner", { ...owner, code: setup.body.code })).status,
  ).toBe(201);
  const login = await signInForm(owner);
  expect(signInOutcome(login)).toBe("signed_in");
  ownerCookie = cookie(login);
}, 2 * FRESH_SERVER_TIMEOUT_MS);
afterAll(async () => {
  if (state) {
    await stopServer({ state });
    keepStatusLog(state);
    await rm(state, { recursive: true, force: true });
  }
}, 2 * FRESH_SERVER_TIMEOUT_MS);

const WAIT = "/auth/sign-in?error=too_many_attempts&retry_after_seconds=120";
const signInPage = async (path = "/auth/sign-in") =>
  visibleText(await (await fetch(base + path)).text());
const signInMarkup = async (path = "/auth/sign-in") =>
  (await fetch(base + path)).text();
/** The page's own script names the attribute, so only an element counts. */
const ADVICE = /<[a-z]+\b[^>]*\bdata-passkey-advice\b[^>]*>/;

describe("owner passkeys", () => {
  it("offers no passkey on the sign-in page, nor names one when an owner is told to wait, until the owner has one", async () => {
    expect((await signInPage()).toLowerCase()).not.toContain("passkey");
    const waiting = await signInPage(WAIT);
    expect(waiting).toContain("Try again in 2 minutes.");
    expect(waiting.toLowerCase()).not.toContain("passkey");
    expect(await signInMarkup(WAIT)).not.toMatch(ADVICE);
  });
  it("registers and lists independent owner credentials", async () => {
    firstId = (await register(first, "First")).id;
    secondId = (await register(second, "Second")).id;
    const duplicateChallenge = await options("register");
    const response = first.registration(
      duplicateChallenge.body.challenge,
      base,
      HOST,
    );
    response.id = response.rawId = Buffer.from(
      "alternate outer identity",
    ).toString("base64url");
    const duplicate = await post(
      "/auth/passkeys/registration",
      { response },
      duplicateChallenge.cookie,
    );
    expect(duplicate.status).toBe(409);
    const list = await fetch(base + "/owner/passkeys", {
      headers: { origin: base, cookie: ownerCookie },
    });
    expect(list.status).toBe(200);
    const listed = await list.json();
    await expectMatchesSchema("GET", "/owner/passkeys", 200, listed);
    expect(
      (listed as { data: { name: string }[] }).data
        .map((row) => row.name)
        .sort(),
    ).toEqual(["First", "Second"]);
    const page = await fetch(base + "/auth/owner/passkeys", {
      headers: { cookie: ownerCookie },
    });
    const html = await page.text();
    expect(html).toContain("HTTPS");
    for (const [id, name] of [
      [firstId, "First"],
      [secondId, "Second"],
    ] as const) {
      const opens = `data-passkey-row="${id}" data-name="${name}" data-more-label="More for {name}">`;
      expect(html).toContain(opens);
      const row = html.split(opens)[1]!.split("</li>")[0]!;
      expect(row).toContain(`aria-label="More for ${name}"`);
      expect(row).toContain(`data-menu-action="rename-passkey"`);
      expect(row).toContain(`data-menu-action="remove-passkey"`);
    }
    const signed = await signIn(first, 1);
    expect(signed.status).toBe(200);
    expect(
      (
        await fetch(base + "/owner/passkeys", {
          headers: { cookie: cookie(signed) },
        })
      ).status,
    ).toBe(200);
  });
  it("offers a passkey on the sign-in page, and names one when an owner is told to wait, once the owner has one for this address", async () => {
    expect(await signInPage()).toContain("Use Passkey");
    expect(await signInPage(WAIT)).toContain(
      "Try again in 2 minutes, or use a passkey.",
    );
    expect(await signInMarkup(WAIT)).toMatch(
      /<[a-z]+\b(?=[^>]*\bdata-passkey-advice\b)(?=[^>]*\bhidden\b)[^>]*>, or use a passkey/,
    );
  });
  it("gives passkey options only to a POST, answers a registration 201 with the passkey, and a passkey sign-in with only ok and its session cookie", async () => {
    for (const path of Object.values(OPTIONS)) {
      const asked = await fetch(base + path, {
        headers: { origin: base, cookie: ownerCookie },
      });
      expect(asked.status, path).toBe(404);
    }
    const device = testAuthenticator();
    const challenge = await options("register");
    const registered = await post(
      "/auth/passkeys/registration",
      {
        name: "Shapes",
        response: device.registration(challenge.body.challenge, base, HOST),
      },
      challenge.cookie,
    );
    expect(registered.status).toBe(201);
    const added = (await registered.json()) as Record<string, unknown>;
    expect(added).toEqual({
      id: expect.any(String),
      name: "Shapes",
      created_at: expect.any(String),
      last_used_at: null,
    });
    const signed = await signIn(device, 1);
    expect(signed.status).toBe(200);
    expect(await signed.json()).toEqual({ ok: true });
    const line = signed.headers.getSetCookie().join("\n");
    expect(line).toMatch(/^marfa_session=[^;]+;/m);
    expect(line).toContain("HttpOnly");
    const removed = await controlRequest(
      server.controlSocket,
      "/owner/passkeys/" + String(added.id),
      { method: "DELETE" },
    );
    expect(removed.status).toBe(200);
  });
  it("refuses a passkey sign-in that says neither Origin nor Referer, and opens no session", async () => {
    const device = testAuthenticator();
    const id = (await register(device, "Unsaid")).id;
    const unsaid = await options("authenticate");
    const refused = await fetch(base + "/auth/passkeys/sign-in", {
      method: "POST",
      headers: { cookie: unsaid.cookie, "content-type": "application/json" },
      body: JSON.stringify({
        response: device.authentication(unsaid.body.challenge, base, 1, HOST),
      }),
    });
    expect(refused.status).toBe(403);
    expect(cookie(refused)).not.toContain("marfa_session");
    // The witness: the same passkey, with the page's Origin, signs in.
    const signed = await signIn(device, 2);
    expect(signed.status).toBe(200);
    expect(cookie(signed)).toContain("marfa_session");
    const removed = await controlRequest(
      server.controlSocket,
      "/owner/passkeys/" + id,
      { method: "DELETE" },
    );
    expect(removed.status).toBe(200);
  });
  it("renames safely through owner and private local authority", async () => {
    const renamed = await controlRequest(
      server.controlSocket,
      "/owner/passkeys/" + firstId,
      { method: "PATCH", body: { name: "  Renamed first  " } },
    );
    expect(renamed.status).toBe(200);
    await expectMatchesSchema(
      "PATCH",
      "/owner/passkeys/{id}",
      200,
      renamed.body,
    );
    expect(renamed.body).toMatchObject({
      id: firstId,
      name: "Renamed first",
      created_at: expect.any(String),
    });
    expect(Object.keys(renamed.body).sort()).toEqual([
      "created_at",
      "id",
      "last_used_at",
      "name",
    ]);
    const afterRename = await fetch(base + "/owner/passkeys", {
      headers: { origin: base, cookie: ownerCookie },
    });
    const kept = (
      (await afterRename.json()) as { data: { id: string; name: string }[] }
    ).data.find((row) => row.id === secondId);
    expect(kept?.name, "another passkey was renamed with it").toBe("Second");
    for (const name of [
      " ",
      "x".repeat(201),
      "bad\u0000name",
      "bad\u202ename",
    ]) {
      const refused = await controlRequest(
        server.controlSocket,
        "/owner/passkeys/" + firstId,
        { method: "PATCH", body: { name } },
      );
      expect(refused.status).toBe(400);
    }
    const temporary = await register(testAuthenticator(), "Temporary");
    const removed = await controlRequest(
      server.controlSocket,
      "/owner/passkeys/" + temporary.id,
      { method: "DELETE" },
    );
    expect(removed.status).toBe(200);
    await expectMatchesSchema(
      "DELETE",
      "/owner/passkeys/{id}",
      200,
      removed.body,
    );
    const afterRemoval = await fetch(base + "/owner/passkeys", {
      headers: { origin: base, cookie: ownerCookie },
    });
    const remaining = (
      (await afterRemoval.json()) as { data: { id: string }[] }
    ).data.map((row) => row.id);
    expect(remaining, "the removal took another passkey").toEqual(
      expect.arrayContaining([firstId, secondId]),
    );
    expect(remaining).not.toContain(temporary.id);
    expect(
      (
        await controlRequest(
          server.controlSocket,
          "/owner/passkeys/" + temporary.id,
          { method: "DELETE" },
        )
      ).status,
    ).toBe(404);
    const unknown = await controlRequest(
      server.controlSocket,
      "/owner/passkeys/missing",
      { method: "DELETE" },
    );
    expect(unknown.status).toBe(404);
    expect(unknown.body).toMatchObject({
      error: { code: "passkey_not_found" },
    });
    const missingRename = await fetch(base + "/owner/passkeys/missing", {
      method: "PATCH",
      headers: {
        origin: base,
        cookie: ownerCookie,
        "content-type": "application/json",
      },
      body: JSON.stringify({ name: "Missing passkey" }),
    });
    expect(missingRename.status).toBe(404);
    const missingRenameBody = await missingRename.json();
    expect(missingRenameBody).toMatchObject({
      error: { code: "passkey_not_found" },
    });
    await expectMatchesSchema(
      "PATCH",
      "/owner/passkeys/{id}",
      404,
      missingRenameBody,
    );
    const link = await controlRequest(
      server.controlSocket,
      "/owner/passkeys/add-url",
    );
    expect(link.status).toBe(200);
    const url = new URL(String(link.body.url));
    expect(url.origin).toBe(base);
    expect(url.pathname).toBe("/auth/sign-in");
    expect(Object.fromEntries(url.searchParams)).toEqual({
      prompt: "login",
      return_to: "/auth/owner/passkeys",
    });
    expect((await fetch(base + "/owner/passkeys/add-url")).status).toBe(401);
    const rename = await fetch(base + "/owner/passkeys/" + firstId, {
      method: "PATCH",
      headers: {
        origin: base,
        cookie: ownerCookie,
        "content-type": "application/json",
      },
      body: JSON.stringify({ name: "First" }),
    });
    expect(rename.status).toBe(200);
  });
  it("refuses a passkey name at registration by the rename rule", async () => {
    const stored = async () =>
      (
        (await (
          await fetch(base + "/owner/passkeys", {
            headers: { origin: base, cookie: ownerCookie },
          })
        ).json()) as { data: unknown[] }
      ).data.length;
    const before = await stored();
    const challenge = await options("register");
    const response = testAuthenticator().registration(
      challenge.body.challenge,
      base,
      HOST,
    );
    for (const name of [
      " ",
      "x".repeat(509),
      "bad\u0000name",
      "\u001b[31mred",
      "bad\u202ename",
    ]) {
      const refused = await post(
        "/auth/passkeys/registration",
        { name, response },
        challenge.cookie,
      );
      expect(refused.status, JSON.stringify(name)).toBe(400);
      expect(await refused.json()).toMatchObject({
        error: { code: "validation_error" },
      });
    }
    expect(await stored(), "nothing was stored").toBe(before);
    // The same registration with a name the rule allows is the witness that it was producible.
    const accepted = await post(
      "/auth/passkeys/registration",
      { name: "Accepted", response },
      challenge.cookie,
    );
    expect(accepted.status).toBe(201);
    expect(await stored()).toBe(before + 1);
    const id = ((await accepted.json()) as { id: string }).id;
    const removed = await fetch(base + "/owner/passkeys/" + id, {
      method: "DELETE",
      headers: { origin: base, cookie: ownerCookie },
    });
    expect(removed.status).toBe(200);
  });
  it("requires owner authority and the instance origin for passkey management", async () => {
    const absent = await fetch(base + "/owner/passkeys", {
      headers: { origin: base },
    });
    expect(absent.status).toBe(401);
    const foreign = await fetch(base + "/owner/passkeys/" + firstId, {
      method: "DELETE",
      headers: {
        origin: "https://foreign.example",
        cookie: ownerCookie,
        "content-type": "application/json",
      },
    });
    expect(foreign.status).toBe(403);
    expect((await signIn(first, 2)).status).toBe(200);
  });
  it("refuses wrong credentials and keeps password attempts independent", async () => {
    const challenge = await options("authenticate");
    const response = first.authentication(
      challenge.body.challenge,
      base,
      3,
      HOST,
    );
    const forged = testAuthenticator().authentication(
      challenge.body.challenge,
      base,
      3,
      HOST,
    );
    forged.id = first.id;
    forged.rawId = first.id;
    const refused = await post(
      "/auth/passkeys/sign-in",
      { response: forged },
      challenge.cookie,
    );
    expect(refused.status).toBe(401);
    expect(cookie(refused)).not.toContain("marfa_session");
    const replay = await post(
      "/auth/passkeys/sign-in",
      { response },
      challenge.cookie,
    );
    expect(replay.status).toBe(400);
    // More passkey attempts than the password-address limit do not spend it.
    for (let i = 0; i < 11; i++) {
      const attempt = await options("authenticate");
      const rejected = await post(
        "/auth/passkeys/sign-in",
        {
          response: testAuthenticator().authentication(
            attempt.body.challenge,
            base,
            1,
            HOST,
          ),
        },
        attempt.cookie,
      );
      expect(rejected.status).toBe(401);
    }
    expect(signInOutcome(await signInForm(owner))).toBe("signed_in");
    for (let i = 0; i < 11; i++)
      await signInForm({ ...owner, password: "incorrect password" });
    expect(signInOutcome(await signInForm(owner))).toBe("too_many_attempts");
    expect((await signIn(first, 3)).status).toBe(200);
    expect(signInOutcome(await signInForm(owner))).toBe("too_many_attempts");
  });
  it("signs in on an unanswered challenge however many others are asked for, and only once", async () => {
    const device = testAuthenticator();
    const id = (await register(device, "Pending")).id;
    const pending = await options("authenticate");
    for (let batch = 0; batch < 22; batch++)
      await Promise.all(
        Array.from({ length: 50 }, () => options("authenticate")),
      );
    const answer = (counter: number) =>
      post(
        "/auth/passkeys/sign-in",
        {
          response: device.authentication(
            pending.body.challenge,
            base,
            counter,
            HOST,
          ),
        },
        pending.cookie,
      );
    const signed = await answer(1);
    expect(signed.status).toBe(200);
    expect(cookie(signed)).toContain("marfa_session");
    const again = await answer(2);
    expect(again.status).toBe(400);
    expect(cookie(again)).not.toContain("marfa_session");
    const removed = await controlRequest(
      server.controlSocket,
      "/owner/passkeys/" + id,
      { method: "DELETE" },
    );
    expect(removed.status).toBe(200);
  });
  it("records the last use of only the passkey that signed in, and only when it signed in", async () => {
    const used = testAuthenticator(),
      idle = testAuthenticator();
    const usedId = (await register(used, "Used")).id;
    const idleId = (await register(idle, "Idle")).id;
    const lastUsed = async () => {
      const list = await fetch(base + "/owner/passkeys", {
        headers: { origin: base, cookie: ownerCookie },
      });
      expect(list.status).toBe(200);
      const { data } = (await list.json()) as {
        data: { id: string; last_used_at: string | null }[];
      };
      return Object.fromEntries(
        data
          .filter((row) => row.id === usedId || row.id === idleId)
          .map((row) => [
            row.id === usedId ? "used" : "idle",
            row.last_used_at,
          ]),
      );
    };
    expect(await lastUsed()).toEqual({ used: null, idle: null });

    const challenge = await options("authenticate");
    const forged = testAuthenticator().authentication(
      challenge.body.challenge,
      base,
      1,
      HOST,
    );
    forged.id = forged.rawId = used.id;
    const refused = await post(
      "/auth/passkeys/sign-in",
      { response: forged },
      challenge.cookie,
    );
    expect(refused.status).toBe(401);
    expect(await lastUsed()).toEqual({ used: null, idle: null });

    const from = Math.floor(Date.now() / 1000) * 1000;
    expect((await signIn(used, 1)).status).toBe(200);
    const after = await lastUsed();
    expect(after.idle).toBeNull();
    const at = Date.parse(String(after.used));
    expect(at).toBeGreaterThanOrEqual(from);
    expect(at).toBeLessThanOrEqual(Date.now());

    for (const id of [usedId, idleId])
      expect(
        (
          await controlRequest(server.controlSocket, "/owner/passkeys/" + id, {
            method: "DELETE",
          })
        ).status,
      ).toBe(200);
  });
  it("registers a passkey under the owner's current username and keeps the earlier passkeys working after the username changes", async () => {
    const rename = (username: string) =>
      controlRequest(server.controlSocket, "/profile", {
        method: "PATCH",
        body: { username },
      });
    const registration = async () => {
      const asked = await options("register");
      return (
        asked.body as unknown as {
          user: { name: string; displayName: string };
        }
      ).user;
    };
    // The witness: before the change the passkey is made for the first username.
    expect(await registration()).toEqual(
      expect.objectContaining({ name: "owner", displayName: "owner" }),
    );
    expect((await rename("Renamed.Owner")).status).toBe(200);
    try {
      expect(await registration()).toEqual(
        expect.objectContaining({
          name: "renamed.owner",
          displayName: "owner",
        }),
      );
      const third = testAuthenticator();
      const challenge = await options("register");
      const added = await post(
        "/auth/passkeys/registration",
        {
          name: "Third",
          response: third.registration(challenge.body.challenge, base, HOST),
        },
        challenge.cookie,
      );
      expect(added.status).toBe(201);
      const thirdId = ((await added.json()) as { id: string }).id;
      expect((await signIn(third, 1)).status).toBe(200);
      expect((await signIn(first, 100)).status).toBe(200);
      expect(
        (
          await fetch(base + "/owner/passkeys/" + thirdId, {
            method: "DELETE",
            headers: { origin: base, cookie: ownerCookie },
          })
        ).status,
      ).toBe(200);
    } finally {
      expect((await rename(owner.username)).status).toBe(200);
    }
  });
  it(
    "preserves individual removal and other passkeys across restart",
    async () => {
      expect((await signIn(second, 1)).status).toBe(200);
      expect(
        (
          await fetch(base + "/owner/passkeys/" + firstId, {
            method: "DELETE",
            headers: { origin: base, cookie: ownerCookie },
          })
        ).status,
      ).toBe(200);
      expect((await signIn(first, 3)).status).toBe(401);
      expect(
        (
          await controlRequest(
            server.controlSocket,
            "/owner/passkeys/" + secondId,
            { method: "PATCH", body: { name: "Persistent second" } },
          )
        ).status,
      ).toBe(200);
      const port = Number(new URL(base).port);
      await stopServer({ state });
      server = await bootUnclaimedServer({ state, port });
      base = onLocalhost(server.url);
      expect((await signIn(first, 3)).status).toBe(401);
      expect((await signIn(second, 2)).status).toBe(200);
      const inventory = await controlRequest(
        server.controlSocket,
        "/owner/passkeys",
      );
      expect(inventory.body).toEqual({
        data: [
          {
            id: secondId,
            name: "Persistent second",
            created_at: expect.any(String),
            last_used_at: expect.any(String),
          },
        ],
        next_cursor: null,
      });
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );
  it("refuses an assertion with no live challenge while writes wait for the lock, as one on a live challenge does", async () => {
    const ended = await options("authenticate");
    const moved = await controlRequest(
      server.controlSocket,
      "/_control/test/clock",
      { method: "POST", body: { advance_ms: 5 * 60_000 } },
    );
    expect(moved.status).toBe(200);
    const answered = await options("authenticate");
    const attempt = (cookies: string) =>
      post(
        "/auth/passkeys/sign-in",
        {
          response: testAuthenticator().authentication(
            answered.body.challenge,
            base,
            1,
            HOST,
          ),
        },
        cookies,
      );
    expect((await attempt(answered.cookie)).status).toBe(401);
    const live = await options("authenticate");
    const unreadable = `${live.cookie.split("=")[0]!}=unreadable`;

    const faults = faultsOn(server.controlSocket);
    await faults.setFault("refuse:write-lock");
    try {
      for (const [challenge, cookies] of Object.entries({
        missing: "",
        unreadable,
        ended: ended.cookie,
        answered: answered.cookie,
      })) {
        const refused = await attempt(cookies);
        expect(refused.status, challenge).toBe(400);
      }
      // The witness: an answer to a live challenge spends it, so it waits.
      const waited = await attempt(live.cookie);
      expect(waited.status).toBe(503);
      expect(
        ((await waited.json()) as { error: { code: string } }).error.code,
      ).toBe("write_contention");
    } finally {
      await faults.clearFault("refuse:write-lock");
    }
  });
  it("offers no passkey once the sign-in address has moved to a host the passkey was not made for", async () => {
    const move = async (address: string) => {
      const moved = await controlRequest(server.controlSocket, "/config", {
        method: "PATCH",
        body: {
          sign_in_address: address,
          confirm_sign_in_address_change: true,
          skip_sign_in_address_check: true,
        },
      });
      expect(moved.status, JSON.stringify(moved.body)).toBe(200);
    };
    try {
      // The witness: at the host the passkeys were made for, one is offered and named.
      expect(await signInPage()).toContain("Use Passkey");
      expect(await signInMarkup(WAIT)).toMatch(ADVICE);

      for (const address of [
        base.replace("localhost", "127.0.0.1"),
        "https://elsewhere.example",
      ]) {
        await move(address);
        expect((await signInPage()).toLowerCase(), address).not.toContain(
          "passkey",
        );
        const waiting = await signInPage(WAIT);
        expect(waiting, address).toContain("Try again in 2 minutes.");
        expect(waiting.toLowerCase(), address).not.toContain("passkey");
        expect(await signInMarkup(WAIT), address).not.toMatch(ADVICE);
      }
    } finally {
      // Last, so the move and its undoing disturb no other test.
      await move(base);
    }
  });
});
