import { postSignInForm, signInOutcome } from "../../client/owner-session.js";
import { expect, it } from "vitest";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
} from "../../utils/fresh-server.js";
import { testAuthenticator } from "../../utils/passkey-authenticator.js";
import { TEST_OWNER } from "../../utils/target.js";
import { Cli, requireBinary } from "./harness.js";

const HOST = "localhost";
const FIRST = "a recovered owner password";
const SECOND = "another recovered owner password";
const THIRD = "a final recovered owner password";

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

async function registerTwo(
  base: string,
  cookies: string,
): Promise<{
  first: ReturnType<typeof testAuthenticator>;
  second: ReturnType<typeof testAuthenticator>;
}> {
  const first = testAuthenticator();
  const second = testAuthenticator();
  for (const [device, name] of [
    [first, "First"],
    [second, "Second"],
  ] as const) {
    const options = await fetch(`${base}/auth/passkeys/registration/options`, {
      method: "POST",
      headers: { origin: base, cookie: cookies },
    });
    expect(options.status).toBe(200);
    const challenge = (await options.json()) as { challenge: string };
    const cookie = [cookies, cookieHeader(options)].filter(Boolean).join("; ");
    const registered = await fetch(`${base}/auth/passkeys/registration`, {
      method: "POST",
      headers: {
        origin: base,
        cookie,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        name,
        response: device.registration(challenge.challenge, base, HOST),
      }),
    });
    expect(registered.status).toBe(201);
  }
  return { first, second };
}

async function signsIn(
  base: string,
  device: ReturnType<typeof testAuthenticator>,
  counter: number,
): Promise<boolean> {
  const options = await fetch(`${base}/auth/passkeys/sign-in/options`, {
    method: "POST",
    headers: { origin: base },
  });
  expect(options.status).toBe(200);
  const challenge = (await options.json()) as { challenge: string };
  const response = await fetch(`${base}/auth/passkeys/sign-in`, {
    method: "POST",
    headers: {
      origin: base,
      cookie: cookieHeader(options),
      "content-type": "application/json",
    },
    body: JSON.stringify({
      response: device.authentication(challenge.challenge, base, counter, HOST),
    }),
  });
  await response.body?.cancel();
  return response.status === 200;
}

it(
  "prints how many passkeys still sign in, and removes them only with --remove-passkeys",
  async () => {
    const binary = requireBinary();
    const server = await bootFreshServer("cli-owner-recover");
    try {
      const cli = new Cli(
        binary,
        server.apiUrl,
        undefined,
        server.controlSocket,
      );
      const none = await cli.run(
        ["owner", "recover", "--stdin", "--remove-passkeys"],
        {
          stdin: JSON.stringify({ password: FIRST }),
        },
      );
      expect(none.code, none.stderr).toBe(0);
      expect(none.stdout).toContain("No passkeys still sign in.");
      expect(none.stdout).not.toContain("--remove-passkeys");

      const base = onLocalhost(server.apiUrl);
      const moved = await controlRequest(server.controlSocket, "/config", {
        method: "PATCH",
        body: { sign_in_address: base, confirm_sign_in_address_change: true },
      });
      expect(moved.status, JSON.stringify(moved.body)).toBe(200);
      const login = await postSignInForm(base, base, {
        username: TEST_OWNER.username,
        password: FIRST,
      });
      expect(signInOutcome(login)).toBe("signed_in");
      const { first, second } = await registerTwo(base, cookieHeader(login));

      const kept = await cli.run(["owner", "recover", "--stdin"], {
        stdin: JSON.stringify({ password: SECOND }),
      });
      expect(kept.code, kept.stderr).toBe(0);
      expect(kept.stdout).toContain(
        "2 passkeys still sign in. Run again with --remove-passkeys to remove them.",
      );
      expect(await signsIn(base, first, 1)).toBe(true);
      expect(await signsIn(base, second, 1)).toBe(true);

      const removed = await cli.run(
        ["owner", "recover", "--stdin", "--remove-passkeys"],
        { stdin: JSON.stringify({ password: THIRD }) },
      );
      expect(removed.code, removed.stderr).toBe(0);
      expect(removed.stdout).toContain("No passkeys still sign in.");
      expect(removed.stdout).not.toContain("--remove-passkeys");
      expect(await signsIn(base, first, 2)).toBe(false);
      expect(await signsIn(base, second, 2)).toBe(false);
    } finally {
      await server.stop();
    }
  },
  2 * FRESH_SERVER_TIMEOUT_MS,
);
