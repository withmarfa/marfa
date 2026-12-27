import { existsSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import type { Server } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import { afterAll, beforeAll, expect, it } from "vitest";
import { cleanup } from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { cliContext, systemOpener } from "./harness.js";
import type { CliContext } from "./harness.js";

// A listener of this file's own: the real server answers only a web address.

let c: CliContext;
let dir: string;
let listener: Server;
let url: string;
let answered: string;

beforeAll(async () => {
  c = await cliContext("passkey-link");
  dir = tempFolder("marfa-cli-passkey-link-");
  const current = await fetch(`${c.apiUrl}/keys/current`, {
    headers: { authorization: `Bearer ${c.apiKey}` },
  });
  const contract = current.headers.get("x-marfa-contract") ?? "";
  expect(contract).not.toBe("");
  listener = createServer((request, response) => {
    request.resume();
    response.writeHead(200, {
      "content-type": "application/json",
      "x-marfa-contract": contract,
    });
    response.end(JSON.stringify({ url: answered }));
  });
  await new Promise<void>((resolve) =>
    listener.listen(0, "127.0.0.1", resolve),
  );
  url = `http://127.0.0.1:${String((listener.address() as AddressInfo).port)}`;
});

afterAll(async () => {
  listener?.closeAllConnections();
  await new Promise((resolve) => listener.close(resolve));
  await cleanup(c.ctx);
});

it("opens only an http or https address for a passkey, on any host, and refuses anything else with the address escaped", async () => {
  const add = ["owner", "passkeys", "add"];
  const web = systemOpener(join(dir, "web"), 0);
  for (const address of [
    "https://sign-in.example/auth/sign-in?prompt=login",
    "http://localhost:8600/auth/sign-in?prompt=login",
  ]) {
    answered = address;
    const opened = await c.cli.at(url).withEnv({ PATH: web.path }).run(add);
    expect(opened.code, opened.stderr).toBe(0);
    expect(readFileSync(web.seen, "utf8")).toBe(address);
  }

  const other = systemOpener(join(dir, "other"), 0);
  for (const [address, shown] of [
    ["file:///System/Applications/Calculator.app"],
    ["smb://files.example/share"],
    ["javascript:alert(1)"],
    ["-aCalculator"],
    [" https://sign-in.example/"],
    ["https://sign-in.example/a b"],
    ["https://sign-in.example/\u001b[2J", "https://sign-in.example/\\u{1b}[2J"],
    ["https://sign-in.example/\n", "https://sign-in.example/\\u{a}"],
    ["https://sign-in.example/\u202e", "https://sign-in.example/\\u{202e}"],
  ] as [string, string?][]) {
    answered = address;
    for (const args of [add, [...add, "--no-browser"]]) {
      const refused = await c.cli
        .at(url)
        .withEnv({ PATH: other.path })
        .refused(args);
      expect(refused.code, address).toBe(1);
      expect(refused.envelope.error.code, address).toBe("invalid");
      expect(refused.envelope.error.message).toContain(shown ?? address);
      expect(existsSync(other.seen), address).toBe(false);
    }
  }
});
