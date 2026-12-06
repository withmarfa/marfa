import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  connect,
  issuerOrigin,
  registerApp,
  signIn,
} from "../../utils/signed-in.js";
import { Cli, requireBinary } from "./harness.js";

// A server of its own: apps are signed in by a person.
let server: FreshServer;
let origin: string;
let cookie: string;
let local: Cli;

const REGISTERS = "content:write metadata.types:write";
const BIG = 1_050;

beforeAll(async () => {
  server = await bootFreshServer("cli-app-data");
  origin = await issuerOrigin(server);
  cookie = await signIn(server, origin);
  local = new Cli(
    requireBinary(),
    server.apiUrl,
    undefined,
    server.controlSocket,
  );
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

function freshVendor(): string {
  const tag = Array.from({ length: 8 }, () =>
    String.fromCharCode(97 + Math.floor(Math.random() * 26)),
  ).join("");
  return `app.cli${tag}`;
}

async function send(
  token: string,
  path: string,
  body: unknown,
): Promise<Record<string, unknown>> {
  const response = await fetch(`${server.apiUrl}${path}`, {
    method: "POST",
    headers: {
      authorization: `Bearer ${token}`,
      "content-type": "application/json",
    },
    body: JSON.stringify(body),
  });
  const answer = (await response.json()) as Record<string, unknown>;
  expect(response.status, JSON.stringify(answer)).toBeLessThan(300);
  return answer;
}

async function appHolding(count: number): Promise<{
  vendor: string;
  clientId: string;
  token: string;
}> {
  const vendor = freshVendor();
  const app = await registerApp(server, REGISTERS);
  const token = (await connect(server, origin, cookie, app, REGISTERS))
    .access_token!;
  await send(token, "/types", {
    id: `${vendor}.setting`,
    version: 1,
    fields: { title: { type: "string" } },
  });
  const run = randomUUID().slice(0, 8);
  await send(token, "/items/bulk", {
    mode: "create_only",
    items: Array.from({ length: count }, (_, i) => ({
      type: `${vendor}.setting`,
      source_id: `${run}-${i}`,
      properties: { title: `setting ${i}` },
    })),
  });
  return { vendor, clientId: app.clientId, token };
}

interface Listed {
  types: Array<{ type: string; active: number }>;
  data: unknown[];
}

it("lists an app's data and deletes it in pages until none is left, and refuses the delete without --confirm PURGE", async () => {
  const { vendor } = await appHolding(BIG);
  const listed = await local.json<Listed>([
    "apps",
    "vendors",
    "data",
    "list",
    vendor,
    "--limit",
    "2",
  ]);
  expect(listed.types).toEqual([
    expect.objectContaining({ type: `${vendor}.setting`, active: BIG }),
  ]);
  expect(listed.data).toHaveLength(2);

  const unconfirmed = await local.run([
    "apps",
    "vendors",
    "data",
    "delete",
    vendor,
  ]);
  expect(unconfirmed.code).not.toBe(0);
  const still = await local.json<Listed>([
    "apps",
    "vendors",
    "data",
    "list",
    vendor,
  ]);
  expect(still.types[0]!.active).toBe(BIG);

  const deleted = await local.run([
    "apps",
    "vendors",
    "data",
    "delete",
    vendor,
    "--confirm",
    "PURGE",
  ]);
  expect(deleted.code, deleted.stderr).toBe(0);
  expect(deleted.stdout).toContain(
    `1000 items deleted so far, ${BIG - 1_000} left`,
  );
  expect(deleted.stdout).toContain(
    `deleted ${BIG} items and 1 type of ${vendor}`,
  );
  const after = await local.json<Listed>([
    "apps",
    "vendors",
    "data",
    "list",
    vendor,
  ]);
  expect(after).toMatchObject({ types: [], data: [] });
});

it("ends an app with its data with apps revoke --remove-data, and keeps it without", async () => {
  interface Grant {
    id: string;
    client_id: string;
    vendors: string[];
  }
  const grants = async () =>
    (await local.json<{ data: Grant[] }>(["apps", "list"])).data;
  const kept = await appHolding(3);
  const removed = await appHolding(3);
  const grantOf = async (clientId: string) =>
    (await grants()).find((grant) => grant.client_id === clientId)!;
  expect((await grantOf(removed.clientId)).vendors).toEqual([removed.vendor]);

  const keptGrant = await grantOf(kept.clientId);
  expect((await local.run(["apps", "revoke", keptGrant.id])).code).toBe(0);
  const keptData = await local.json<Listed>([
    "apps",
    "vendors",
    "data",
    "list",
    kept.vendor,
  ]);
  expect(keptData.data).toHaveLength(3);

  const removedGrant = await grantOf(removed.clientId);
  // No terminal here, so nothing asks: the command ends nothing and says what to run.
  for (const command of [
    ["apps", "revoke"],
    ["sign-ins", "end"],
  ]) {
    const refused = await local.run([
      ...command,
      removedGrant.id,
      "--remove-data",
    ]);
    expect(refused.code).not.toBe(0);
    expect(refused.stderr).toContain("--dry-run");
    expect(refused.stderr).toContain("--confirm");
    expect(await grantOf(removed.clientId)).toBeDefined();
  }

  const dry = await local.run([
    "apps",
    "revoke",
    removedGrant.id,
    "--remove-data",
    "--dry-run",
  ]);
  expect(dry.code, dry.stderr).toBe(0);
  expect(dry.stdout).toContain(`would delete the data of ${removed.vendor}`);
  expect(dry.stdout).toContain("3 items");
  const shown = await local.json<{ confirm: string }>([
    "sign-ins",
    "end",
    removedGrant.id,
    "--remove-data",
    "--dry-run",
  ]);
  expect(dry.stdout).toContain(
    `to end only this, run it again with --confirm ${shown.confirm}`,
  );
  expect(await grantOf(removed.clientId)).toBeDefined();
  expect(
    (
      await local.json<Listed>([
        "apps",
        "vendors",
        "data",
        "list",
        removed.vendor,
      ])
    ).data,
  ).toHaveLength(3);

  const ended = await local.run([
    "apps",
    "revoke",
    removedGrant.id,
    "--remove-data",
    "--confirm",
    shown.confirm,
  ]);
  expect(ended.code, ended.stderr).toBe(0);
  expect(ended.stdout).toContain(
    `revoked the app ${removedGrant.id} and deleted its data`,
  );
  expect(
    (await grants()).some((grant) => grant.client_id === removed.clientId),
  ).toBe(false);
  const removedData = await local.json<Listed>([
    "apps",
    "vendors",
    "data",
    "list",
    removed.vendor,
  ]);
  expect(removedData).toMatchObject({ types: [], data: [] });
});

it("ends nothing on a confirm that an added item made stale, and refuses a dry run with a confirm", async () => {
  const held = await appHolding(2);
  const grant = (
    await local.json<{
      data: Array<{ id: string; client_id: string }>;
    }>(["apps", "list"])
  ).data.find((one) => one.client_id === held.clientId)!;
  const dry = await local.json<{ confirm: string; keys_kept: number }>([
    "sign-ins",
    "end",
    grant.id,
    "--remove-data",
    "--dry-run",
  ]);
  expect(dry.keys_kept).toBe(0);
  await send(held.token, "/items", {
    type: `${held.vendor}.setting`,
    properties: { title: "written since" },
  });
  const stale = await local.run([
    "sign-ins",
    "end",
    grant.id,
    "--remove-data",
    "--confirm",
    dry.confirm,
  ]);
  expect(stale.code).not.toBe(0);
  expect(stale.stderr).toContain("Nothing ended");
  expect(stale.stderr).toContain("--dry-run");
  const still = await local.json<Listed>([
    "apps",
    "vendors",
    "data",
    "list",
    held.vendor,
  ]);
  expect(still.data).toHaveLength(3);
  expect(
    (await local.json<{ data: unknown[] }>(["apps", "list"])).data,
  ).toEqual(
    expect.arrayContaining([expect.objectContaining({ id: grant.id })]),
  );
  const clash = await local.run([
    "apps",
    "revoke",
    grant.id,
    "--dry-run",
    "--confirm",
    dry.confirm,
  ]);
  expect(clash.code).not.toBe(0);
});

it("asks at a terminal before deleting an app's data, and ends nothing unless the answer is yes", async () => {
  const held = await appHolding(2);
  const grantOf = async () =>
    (
      await local.json<{
        data: Array<{ id: string; client_id: string }>;
      }>(["apps", "list"])
    ).data.find((one) => one.client_id === held.clientId);
  const grant = (await grantOf())!;
  const no = await local.runAtTerminal(
    ["apps", "revoke", grant.id, "--remove-data"],
    "n",
  );
  expect(no.code).not.toBe(0);
  expect(no.stdout).toContain(`would delete the data of ${held.vendor}`);
  expect(no.stdout).toContain("[y/N]");
  expect(await grantOf()).toBeDefined();
  const items = async () =>
    (
      await local.json<Listed>([
        "apps",
        "vendors",
        "data",
        "list",
        held.vendor,
      ])
    ).data;
  expect(await items()).toHaveLength(2);

  const yes = await local.runAtTerminal(
    ["apps", "revoke", grant.id, "--remove-data"],
    "y",
  );
  expect(yes.code, yes.stdout).toBe(0);
  expect(await grantOf()).toBeUndefined();
  expect(await items()).toHaveLength(0);
});
