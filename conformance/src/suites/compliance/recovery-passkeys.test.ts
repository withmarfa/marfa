import { postSignInForm, signInOutcome } from "../../client/owner-session.js";
import { expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { controlRequest } from "../../utils/control-request.js";
import { visibleText } from "../../utils/page-html.js";
import { testAuthenticator } from "../../utils/passkey-authenticator.js";
import { TEST_OWNER } from "../../utils/target.js";

const HOST = "localhost";
const NEXT = "a recovered owner password";
const LATER = "another recovered owner password";
const TIMEOUT = 2 * FRESH_SERVER_TIMEOUT_MS;

function onLocalhost(url: string): string {
  const own = new URL(url);
  own.hostname = HOST;
  return own.origin;
}

function cookieHeader(response: Response): string {
  return response.headers
    .getSetCookie()
    .map((value) => value.split(";")[0])
    .join("; ");
}

async function withServer(
  label: string,
  run: (server: FreshServer) => Promise<void>,
): Promise<void> {
  const server = await bootFreshServer(label, {
    MARFA_OWNER_RECOVERY: "true",
  });
  try {
    await run(server);
  } finally {
    await server.stop();
  }
}

async function recoveryCode(server: FreshServer): Promise<string> {
  await server.restart();
  const log = await server.output();
  const codes = [...log.matchAll(/recovery code: ([A-Z2-7-]+)/g)].map(
    (match) => match[1]!,
  );
  expect(codes.length).toBeGreaterThan(0);
  return codes.at(-1)!;
}

async function useLocalhost(server: FreshServer): Promise<string> {
  const base = onLocalhost(server.apiUrl);
  const moved = await controlRequest(server.controlSocket, "/config", {
    method: "PATCH",
    body: { sign_in_address: base, confirm_sign_in_address_change: true },
  });
  expect(moved.status, JSON.stringify(moved.body)).toBe(200);
  return base;
}

async function ownerCookie(base: string, password: string): Promise<string> {
  const login = await postSignInForm(base, base, {
    username: TEST_OWNER.username,
    password,
  });
  expect(signInOutcome(login)).toBe("signed_in");
  return cookieHeader(login);
}

const OPTIONS = {
  register: "/auth/passkeys/registration/options",
  authenticate: "/auth/passkeys/sign-in/options",
};

async function ceremony(
  base: string,
  kind: "register" | "authenticate",
  cookies = "",
): Promise<{ challenge: string; cookie: string }> {
  const response = await fetch(base + OPTIONS[kind], {
    method: "POST",
    headers: { origin: base, cookie: cookies },
  });
  expect(response.status).toBe(200);
  const body = (await response.json()) as { challenge: string };
  return {
    challenge: body.challenge,
    cookie: [cookies, cookieHeader(response)].filter(Boolean).join("; "),
  };
}

async function registerPasskey(
  base: string,
  device: ReturnType<typeof testAuthenticator>,
  name: string,
  cookies: string,
): Promise<string> {
  const challenge = await ceremony(base, "register", cookies);
  const response = await fetch(`${base}/auth/passkeys/registration`, {
    method: "POST",
    headers: {
      origin: base,
      cookie: challenge.cookie,
      "content-type": "application/json",
    },
    body: JSON.stringify({
      name,
      response: device.registration(challenge.challenge, base, HOST),
    }),
  });
  expect(response.status).toBe(201);
  return ((await response.json()) as { id: string }).id;
}

async function passkeySignsIn(
  base: string,
  device: ReturnType<typeof testAuthenticator>,
  counter: number,
): Promise<boolean> {
  const challenge = await ceremony(base, "authenticate");
  const response = await fetch(`${base}/auth/passkeys/sign-in`, {
    method: "POST",
    headers: {
      origin: base,
      cookie: challenge.cookie,
      "content-type": "application/json",
    },
    body: JSON.stringify({
      response: device.authentication(challenge.challenge, base, counter, HOST),
    }),
  });
  await response.body?.cancel();
  return response.status === 200;
}

async function passkeyIds(server: FreshServer): Promise<string[]> {
  const listed = await controlRequest(server.controlSocket, "/owner/passkeys");
  expect(listed.status).toBe(200);
  return (listed.body.data as { id: string }[]).map((row) => row.id);
}

async function removedIds(server: FreshServer): Promise<string[]> {
  const audit = await controlRequest(
    server.controlSocket,
    "/audit?action=owner.passkey.removed&limit=20",
  );
  expect(audit.status).toBe(200);
  return (audit.body.data as { resource_id: string }[]).map(
    (row) => row.resource_id,
  );
}

async function keyStillWorks(base: string, key: string): Promise<void> {
  const current = await fetch(`${base}/keys/current`, {
    headers: { authorization: `Bearer ${key}` },
  });
  await current.body?.cancel();
  expect(current.status).toBe(200);
}

function checkbox(html: string): string | undefined {
  return html.match(/<input\b[^>]*\bname="remove_passkeys"[^>]*>/)?.[0];
}

async function openPasswordForm(
  base: string,
  code: string,
): Promise<{ html: string; cookie: string }> {
  const exchanged = await fetch(`${base}/setup/exchange`, {
    method: "POST",
    redirect: "manual",
    headers: {
      "content-type": "application/x-www-form-urlencoded",
      accept: "text/html",
      origin: base,
    },
    body: new URLSearchParams({ code, purpose: "recovery" }),
  });
  expect(exchanged.status).toBe(303);
  const cookie = cookieHeader(exchanged);
  const page = await fetch(`${base}/setup`, { headers: { cookie } });
  expect(page.status).toBe(200);
  return { html: await page.text(), cookie };
}

async function submitRecovery(
  base: string,
  cookie: string,
  password: string,
  remove: boolean,
): Promise<string> {
  const fields: Record<string, string> = {
    password,
    confirm_password: password,
  };
  if (remove) fields.remove_passkeys = "true";
  const sent = await fetch(`${base}/setup/recover`, {
    method: "POST",
    redirect: "manual",
    headers: {
      "content-type": "application/x-www-form-urlencoded",
      origin: base,
      cookie,
    },
    body: new URLSearchParams(fields),
  });
  await sent.body?.cancel();
  expect(sent.status).toBe(303);
  expect(sent.headers.get("location")).toBe("/auth/sign-in");
  const told = cookieHeader(sent)
    .split("; ")
    .find((pair) => pair.startsWith("marfa_recovered="));
  expect(told).toBeDefined();
  return told!;
}

async function recoveredWords(base: string, cookie: string): Promise<string> {
  const page = await fetch(`${base}/auth/sign-in`, { headers: { cookie } });
  expect(page.status).toBe(200);
  return visibleText(await page.text());
}

async function jsonRecover(
  base: string,
  body: Record<string, unknown>,
): Promise<{ status: number; json: Record<string, unknown> }> {
  const response = await fetch(`${base}/setup/recover`, {
    method: "POST",
    headers: { "content-type": "application/json", origin: base },
    body: JSON.stringify(body),
  });
  return {
    status: response.status,
    json: (await response.json()) as Record<string, unknown>,
  };
}

async function twoPasskeys(server: FreshServer, password: string) {
  const code = await recoveryCode(server);
  const base = await useLocalhost(server);
  const cookies = await ownerCookie(base, password);
  const first = testAuthenticator();
  const second = testAuthenticator();
  const ids = [
    await registerPasskey(base, first, "First", cookies),
    await registerPasskey(base, second, "Second", cookies),
  ];
  expect((await passkeyIds(server)).sort()).toEqual([...ids].sort());
  return { base, first, second, ids, code };
}

it(
  "offers no passkey choice and reports none when the owner has no passkey, and removing them changes nothing",
  async () => {
    await withServer("recovery-passkeys-none", async (server) => {
      const code = await recoveryCode(server);
      const formBase = server.apiUrl;
      const opened = await openPasswordForm(formBase, code);
      expect(checkbox(opened.html)).toBeUndefined();
      const told = await submitRecovery(formBase, opened.cookie, LATER, true);
      expect(await recoveredWords(formBase, told)).toContain(
        "Your password has been changed. No passkeys still sign in.",
      );
      const socket = await controlRequest(
        server.controlSocket,
        "/_control/owner/recover",
        {
          method: "POST",
          body: {
            password: "a third recovered password",
            remove_passkeys: true,
          },
        },
      );
      expect(socket.status).toBe(200);
      expect(socket.body).toEqual({ recovered: true, passkeys: 0 });
      await keyStillWorks(formBase, server.managementKey);
    });
  },
  TIMEOUT,
);

it(
  "keeps passkeys when recovery does not ask to remove them, and says how many still sign in",
  async () => {
    await withServer("recovery-passkeys-keep", async (server) => {
      const { base, first, second, ids, code } = await twoPasskeys(
        server,
        TEST_OWNER.password,
      );
      const wrong = await jsonRecover(base, {
        code: "AAAAA-AAAAA-AAAAA-AAAAA-AAAAA",
        password: NEXT,
        remove_passkeys: true,
      });
      expect(wrong.status).toBe(401);
      expect(wrong.json).toMatchObject({
        error: { code: "setup_proof_invalid" },
      });
      expect((await passkeyIds(server)).sort()).toEqual([...ids].sort());

      const opened = await openPasswordForm(base, code);
      const choice = checkbox(opened.html);
      expect(choice).toBeDefined();
      expect(choice).not.toContain("checked");
      const told = await submitRecovery(base, opened.cookie, NEXT, false);
      expect(await recoveredWords(base, told)).toContain(
        "Your password has been changed. 2 passkeys still sign in.",
      );
      expect(await passkeySignsIn(base, first, 1)).toBe(true);
      expect(await passkeySignsIn(base, second, 1)).toBe(true);
      const spent = await jsonRecover(base, {
        code,
        password: LATER,
        remove_passkeys: true,
      });
      expect(spent.status).toBe(401);
      expect(spent.json).toMatchObject({
        error: { code: "setup_proof_invalid" },
      });
      expect((await passkeyIds(server)).sort()).toEqual([...ids].sort());
      expect(await passkeySignsIn(base, first, 2)).toBe(true);
      expect(await removedIds(server)).toEqual([]);
      await keyStillWorks(base, server.managementKey);
    });
  },
  TIMEOUT,
);

it(
  "removes every passkey from the recovery page when asked, and a removed passkey no longer signs in",
  async () => {
    await withServer("recovery-passkeys-page-remove", async (server) => {
      const { base, first, second, ids, code } = await twoPasskeys(
        server,
        TEST_OWNER.password,
      );
      expect(await passkeySignsIn(base, first, 1)).toBe(true);
      const opened = await openPasswordForm(base, code);
      const told = await submitRecovery(base, opened.cookie, NEXT, true);
      expect(await recoveredWords(base, told)).toContain(
        "Your password has been changed. No passkeys still sign in.",
      );
      expect(await passkeyIds(server)).toEqual([]);
      expect(await passkeySignsIn(base, first, 2)).toBe(false);
      expect(await passkeySignsIn(base, second, 1)).toBe(false);
      expect(await removedIds(server)).toEqual(expect.arrayContaining(ids));
      await keyStillWorks(base, server.managementKey);
    });
  },
  TIMEOUT,
);

it(
  "shows a hand-made recovery cookie only its own number, and reads no passkey count from the server for it",
  async () => {
    await withServer("recovery-passkeys-forged", async (server) => {
      const { base, ids } = await twoPasskeys(server, TEST_OWNER.password);
      expect(await recoveredWords(base, "marfa_recovered=0")).toContain(
        "Your password has been changed. No passkeys still sign in.",
      );
      expect(await recoveredWords(base, "marfa_recovered=7")).toContain(
        "Your password has been changed. 7 passkeys still sign in.",
      );
      for (const forged of [
        "-1",
        "2x",
        "two",
        "",
        "1.5",
        "99999999999999999999",
      ]) {
        const text = await recoveredWords(base, `marfa_recovered=${forged}`);
        expect(text).not.toContain("Your password has been changed.");
        expect(text).not.toContain("still sign");
      }
      expect((await passkeyIds(server)).sort()).toEqual([...ids].sort());
    });
  },
  TIMEOUT,
);

it(
  "reports passkeys from the private socket, removes them only when asked, and a removed passkey no longer signs in",
  async () => {
    await withServer("recovery-passkeys-socket", async (server) => {
      const base = await useLocalhost(server);
      const cookies = await ownerCookie(base, TEST_OWNER.password);
      const first = testAuthenticator();
      const second = testAuthenticator();
      const ids = [
        await registerPasskey(base, first, "First", cookies),
        await registerPasskey(base, second, "Second", cookies),
      ];
      const kept = await controlRequest(
        server.controlSocket,
        "/_control/owner/recover",
        { method: "POST", body: { password: NEXT } },
      );
      expect(kept.status).toBe(200);
      expect(kept.body).toEqual({ recovered: true, passkeys: 2 });
      expect(await passkeySignsIn(base, first, 1)).toBe(true);
      expect(await passkeySignsIn(base, second, 1)).toBe(true);
      expect(await removedIds(server)).toEqual([]);
      const removed = await controlRequest(
        server.controlSocket,
        "/_control/owner/recover",
        {
          method: "POST",
          body: { password: LATER, remove_passkeys: true },
        },
      );
      expect(removed.status).toBe(200);
      expect(removed.body).toEqual({ recovered: true, passkeys: 0 });
      expect(await passkeyIds(server)).toEqual([]);
      expect(await passkeySignsIn(base, first, 2)).toBe(false);
      expect(await passkeySignsIn(base, second, 2)).toBe(false);
      expect(await removedIds(server)).toEqual(expect.arrayContaining(ids));
      await keyStillWorks(base, server.managementKey);
    });
  },
  TIMEOUT,
);

it(
  "refuses a wrong or spent recovery code and removes no passkey",
  async () => {
    await withServer("recovery-passkeys-refused", async (server) => {
      const { base, first, ids, code } = await twoPasskeys(
        server,
        TEST_OWNER.password,
      );
      const wrong = await jsonRecover(base, {
        code: "BBBBB-BBBBB-BBBBB-BBBBB-BBBBB",
        password: NEXT,
        remove_passkeys: true,
      });
      expect(wrong.status).toBe(401);
      expect((await passkeyIds(server)).sort()).toEqual([...ids].sort());
      const spentFirst = await jsonRecover(base, { code, password: NEXT });
      expect(spentFirst.status).toBe(200);
      expect(spentFirst.json).toEqual({ recovered: true, passkeys: 2 });
      const spent = await jsonRecover(base, {
        code,
        password: LATER,
        remove_passkeys: true,
      });
      expect(spent.status).toBe(401);
      expect((await passkeyIds(server)).sort()).toEqual([...ids].sort());
      expect(await passkeySignsIn(base, first, 1)).toBe(true);
      expect(await removedIds(server)).toEqual([]);
    });
  },
  TIMEOUT,
);
