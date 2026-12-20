import { postSignInForm, signInOutcome } from "../../client/owner-session.js";
import { randomUUID } from "node:crypto";
import { rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { afterAll, beforeAll, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { png } from "../../utils/avatars.js";
import { ownerOf } from "../../utils/backups.js";
import { clientsFor, everythingClient } from "../../utils/own-blob-server.js";
import { issuerOrigin } from "../../utils/signed-in.js";
import { TEST_OWNER } from "../../utils/target.js";
import { Cli, requireBinary, unique } from "./harness.js";
import { tempFolder } from "../../utils/temp-folder.js";

let server: FreshServer;
let local: Cli, keyed: Cli;
beforeAll(async () => {
  server = await bootFreshServer("cli-owner-commands");
  const binary = requireBinary();
  local = new Cli(binary, server.apiUrl, undefined, server.controlSocket);
  keyed = new Cli(binary, server.apiUrl, server.managementKey);
}, FRESH_SERVER_TIMEOUT_MS);
afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

it("ends every browser sign-in at once, sparing a named one and leaving apps and keys alone", async () => {
  interface SignIn {
    id: string;
    kind: string;
  }
  const kinds = async () =>
    (await local.json<{ data: SignIn[] }>(["sign-ins", "list"])).data;
  const browsers = (await kinds()).filter((row) => row.kind === "browser");
  expect(browsers.length).toBeGreaterThan(0);
  const others = (await kinds()).filter((row) => row.kind !== "browser");
  expect(others.length).toBeGreaterThan(0);

  const misspelled = await local.refused([
    "sign-ins",
    "end-all",
    "--keep",
    `${browsers[0]!.id}-nosuch`,
  ]);
  expect(misspelled.code).toBe(1);
  expect(misspelled.envelope.error.server?.code).toBe("validation_error");
  expect(misspelled.envelope.error.message).toContain(
    `${browsers[0]!.id}-nosuch`,
  );
  expect((await kinds()).filter((row) => row.kind === "browser")).toHaveLength(
    browsers.length,
  );

  const kept = await local.json<{ ended: number }>([
    "sign-ins",
    "end-all",
    ...browsers.flatMap((row) => ["--keep", row.id]),
  ]);
  expect(kept.ended).toBe(0);
  expect((await kinds()).filter((row) => row.kind === "browser")).toHaveLength(
    browsers.length,
  );

  const ended = await local.json<{ ended: number; failed: unknown[] }>([
    "sign-ins",
    "end-all",
  ]);
  expect(ended).toMatchObject({ ended: browsers.length, failed: [] });
  const after = await kinds();
  expect(after.filter((row) => row.kind === "browser")).toEqual([]);
  expect(after.map((row) => row.id).sort()).toEqual(
    others.map((row) => row.id).sort(),
  );
  expect(
    (await keyed.json<{ id: string }>(["keys", "current"])).id,
  ).toBeTruthy();
  const plain = await local.run(["sign-ins", "end-all"]);
  expect(plain.stdout.trim()).toBe("ended 0 sign-ins");

  expect(await keyed.json(["sign-ins", "end-all"])).toMatchObject({
    ended: 0,
    failed: [],
  });
});

it("clears the owner's avatar", async () => {
  const dir = tempFolder("marfa-cli-owner-avatar-");
  try {
    const file = join(dir, "me.png");
    await writeFile(file, png(16, 16));
    const owner = () =>
      local.json<{ avatar: string | null }>(["profile", "show"]);
    const updated = await local.json<{ avatar: string | null }>([
      "profile",
      "update",
      "--avatar",
      file,
    ]);
    expect(updated.avatar).toMatch(/\/profile\/avatar$/);
    expect((await owner()).avatar).toBe(updated.avatar);

    const cleared = await local.json<{ avatar: string | null }>([
      "profile",
      "update",
      "--clear-avatar",
    ]);
    expect(cleared.avatar).toBeNull();
    expect((await owner()).avatar).toBeNull();
    const gone = await local.refused([
      "profile",
      "avatar",
      "--output",
      join(dir, "gone.png"),
    ]);
    expect(gone.envelope.error.server?.status).toBe(404);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

it("holds a sign-in address change until its flag confirms it, and tells a key a person is the way", async () => {
  const address = "https://moved.example";
  const body = JSON.stringify({ sign_in_address: address });
  const keyedTry = await keyed.run(["config", "update", "--body", body]);
  expect(keyedTry.code).toBe(1);
  expect(keyedTry.stderr).toContain("a person does it from an app");
  expect(keyedTry.stderr).toContain("private local command");
  const keyedJson = await keyed.refused(["config", "update", "--body", body]);
  expect(keyedJson.envelope.error.server?.code).toBe("app_sign_in_required");
  const malformed = JSON.stringify({
    sign_in_address: "https://a.example/path",
  });
  const sent = await fetch(`${server.apiUrl}/config`, {
    method: "PATCH",
    headers: {
      authorization: `Bearer ${server.managementKey}`,
      "content-type": "application/json",
    },
    body: malformed,
  });
  const direct = (await sent.json()) as { error: { details?: unknown } };
  expect(direct.error.details).toBeDefined();
  const detailed = await keyed.refused([
    "config",
    "update",
    "--body",
    malformed,
  ]);
  expect(detailed.envelope.error.server?.details).toEqual(direct.error.details);

  const held = await local.run(["config", "update", "--body", body]);
  expect(held.code).toBe(1);
  expect(held.stderr).toContain("sign_in_address_change_unconfirmed");
  expect(held.stderr).toContain("--confirm-address-change");
  const stored = await local.json<{ sign_in_address?: string }>([
    "config",
    "get",
  ]);
  expect(stored.sign_in_address).toBeUndefined();

  const heldSet = await local.run([
    "config",
    "set",
    "sign_in_address",
    address,
  ]);
  expect(heldSet.code).toBe(1);
  expect(heldSet.stderr).toContain("sign_in_address_change_unconfirmed");
  expect(heldSet.stderr).toContain("--confirm-address-change");
  const uncheckedSet = await local.run([
    "config",
    "set",
    "sign_in_address",
    address,
    "--confirm-address-change",
  ]);
  expect(uncheckedSet.code).toBe(1);
  expect(uncheckedSet.stderr).toContain("sign_in_address_check_failed");
  expect(uncheckedSet.stderr).toContain("`config update`");
  expect(uncheckedSet.stderr).toContain("`config replace`");
  expect(uncheckedSet.stderr).toContain("`--skip-sign-in-address-check`");

  const unchecked = await local.run([
    "config",
    "update",
    "--body",
    body,
    "--confirm-address-change",
  ]);
  expect(unchecked.code).toBe(1);
  expect(unchecked.stderr).toContain("sign_in_address_check_failed");
  expect(unchecked.stderr).toContain("--skip-sign-in-address-check");
  expect(
    (await local.json<{ sign_in_address?: string }>(["config", "get"]))
      .sign_in_address,
  ).toBeUndefined();

  const moved = await local.json<{ sign_in_address?: string }>([
    "config",
    "update",
    "--body",
    body,
    "--confirm-address-change",
    "--skip-sign-in-address-check",
  ]);
  expect(moved.sign_in_address).toBe(address);
});

it("holds an unset of the sign-in address until its flag confirms it", async () => {
  const address = "https://moved.example";
  const stored = async () =>
    (await local.json<{ sign_in_address?: string }>(["config", "get"]))
      .sign_in_address;
  // The default address has to be listed, or the unset is refused before it is held.
  const own = `http://localhost:${new URL(server.apiUrl).port}`;
  await local.json([
    "config",
    "update",
    "--body",
    JSON.stringify({ sign_in_address: address, addresses: [address, own] }),
    "--confirm-address-change",
    "--skip-sign-in-address-check",
  ]);
  expect(await stored()).toBe(address);

  const held = await local.run(["config", "unset", "sign_in_address"]);
  expect(held.code).toBe(1);
  expect(held.stderr).toContain("sign_in_address_change_unconfirmed");
  expect(held.stderr).toContain("--confirm-address-change");
  expect(held.stderr).not.toContain("confirm_sign_in_address_change");
  expect(await stored()).toBe(address);

  const confirmed = await local.run([
    "config",
    "unset",
    "sign_in_address",
    "--confirm-address-change",
  ]);
  expect(confirmed.code, confirmed.stderr).toBe(0);
  expect(await stored()).toBeUndefined();
});

async function signsIn(password: string): Promise<boolean> {
  const response = await postSignInForm(
    server.apiUrl,
    await issuerOrigin(server),
    { username: TEST_OWNER.username, password },
  );
  await response.body?.cancel();
  const outcome = signInOutcome(response);
  expect(["signed_in", "invalid_credentials"]).toContain(outcome);
  return outcome === "signed_in";
}

async function logged(path: string): Promise<number> {
  const log = await server.output();
  return log
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .filter((line) => (JSON.parse(line) as { path?: string }).path === path)
    .length;
}

interface Setting {
  key: string;
  value: unknown;
  stored: unknown;
  secret: boolean;
  set?: boolean;
}

async function setting(name: string): Promise<Setting> {
  const listed = await keyed.json<{ data: Setting[] }>(["config", "settings"]);
  const found = listed.data.find((row) => row.key === name);
  expect(found, `${name} is listed`).toBeDefined();
  return found!;
}

it("replaces the owner's password with a key and with the private socket, asking for no password as an argument", async () => {
  const forward = JSON.stringify({
    current_password: TEST_OWNER.password,
    new_password: "a different long password",
  });
  const back = JSON.stringify({
    current_password: "a different long password",
    new_password: TEST_OWNER.password,
  });

  for (const argv of [
    ["owner", "password", "a different long password"],
    ["owner", "password", "--new-password", "a different long password"],
  ]) {
    const refused = await keyed.refused(argv);
    expect(refused.code).toBe(2);
    expect(refused.envelope.error.code).toBe("usage");
  }
  expect(await signsIn(TEST_OWNER.password)).toBe(true);

  // The witness: a key's `owner passkeys list` is a request the log holds,
  // and so is the one `owner password` makes before it asks for anything.
  const seen = await logged("/owner/passkeys");
  await keyed.json(["owner", "passkeys", "list"]);
  expect(await logged("/owner/passkeys")).toBe(seen + 1);

  const none = await keyed.refused(["owner", "password"]);
  expect(none.code).toBe(2);
  expect(none.envelope.error.message).toContain("--stdin");
  expect(await logged("/owner/passkeys")).toBe(seen + 1);

  const changed = await keyed.json(["owner", "password", "--stdin"], {
    stdin: forward,
  });
  expect(changed).toEqual({ ok: true });
  expect(await signsIn(TEST_OWNER.password)).toBe(false);
  expect(await signsIn("a different long password")).toBe(true);

  // The witness: the socket is held to the current password too, and the
  // refusal it gets is the password's, not a missing key.
  const wrong = await local.refused(["owner", "password", "--stdin"], {
    stdin: forward,
  });
  expect(wrong.envelope.error.server?.code).toBe("unauthorized");
  expect(wrong.envelope.error.message).not.toContain("needs a key");
  expect(wrong.code).toBe(1);

  const mistyped = await keyed.refused(["owner", "password", "--stdin"], {
    stdin: JSON.stringify({
      current_password: "not the owner's password",
      new_password: "a different long password",
    }),
  });
  expect(mistyped.envelope.error.server?.code).toBe("unauthorized");
  expect(mistyped.code).toBe(1);
  expect(await signsIn("a different long password")).toBe(true);

  const restored = await local.json(["owner", "password", "--stdin"], {
    stdin: back,
  });
  expect(restored).toEqual({ ok: true });
  expect(await signsIn(TEST_OWNER.password)).toBe(true);

  // A key that cannot manage sign-ins is refused before anything is read:
  // the input here is not JSON, and the refusal is still the server's.
  const minted = await local.json<{ key: string }>([
    "keys",
    "create",
    "--label",
    "cannot manage sign-ins",
    "--source",
    "cli-owner-password-narrow",
    "--permission",
    "audit.read",
  ]);
  const narrow = await keyed
    .as(minted.key)
    .refused(["owner", "password", "--stdin"], { stdin: "not json" });
  expect(narrow.envelope.error.server?.code).toBe("forbidden");
});

it("sets one setting by name as the kind it holds, and removes it", async () => {
  const before = await setting("trash_retention_days");
  expect(typeof before.value).toBe("number");

  expect(
    await keyed.json(["config", "set", "trash_retention_days", "45"]),
  ).toMatchObject({});
  expect((await setting("trash_retention_days")).stored).toBe(45);

  await keyed.json(["config", "set", "enrichment_ocr_enabled", "false"]);
  expect((await setting("enrichment_ocr_enabled")).stored).toBe(false);

  await keyed.json(["config", "set", "otel_sample_ratio", "0.5"]);
  expect((await setting("otel_sample_ratio")).stored).toBe(0.5);
  expect(
    (await keyed.json<{ otel_sample_ratio: unknown }>(["config", "get"]))
      .otel_sample_ratio,
  ).toBe(0.5);
  await keyed.json(["config", "set", "max_request_bytes", "1099511627776"]);
  expect((await setting("max_request_bytes")).stored).toBe(1099511627776);
  const fraction = await keyed.refused([
    "config",
    "set",
    "trash_retention_days",
    "1.5",
  ]);
  expect(fraction.code).toBe(1);
  expect(fraction.envelope.error.server?.code).toBe("validation_error");
  expect(fraction.envelope.error.message).toContain(
    "must be a whole number, from 0 to 36500",
  );

  const region = ["config", "set", "object_store_region", "eu-west-2"];
  const keyedRegion = await keyed.run(region);
  expect(keyedRegion.code).toBe(1);
  expect(keyedRegion.stderr).toContain("a person does it from an app");
  expect(keyedRegion.stderr).toContain("private local command");
  const keyedRegionJson = await keyed.refused(region);
  expect(keyedRegionJson.envelope.error.server?.code).toBe(
    "app_sign_in_required",
  );
  expect((await setting("object_store_region")).stored).toBeNull();
  await local.json(region);
  expect((await setting("object_store_region")).stored).toBe("eu-west-2");

  for (const [name, value] of [
    ["trash_retention_days", "many"],
    ["trash_retention_days", "-1"],
    ["otel_sample_ratio", "half"],
    ["enrichment_ocr_enabled", "yes"],
    ["no_such_setting", "1"],
  ] as const) {
    const refused = await keyed.refused(["config", "set", name, value]);
    expect(refused.code, `${name} ${value}`).toBe(2);
    expect(refused.envelope.error.code).toBe("usage");
  }
  expect((await setting("trash_retention_days")).stored).toBe(45);

  await keyed.json(["config", "unset", "trash_retention_days"]);
  const after = await setting("trash_retention_days");
  expect(after.stored).toBeNull();
  expect(after.value).toBe(before.value);
  await keyed.json(["config", "unset", "enrichment_ocr_enabled"]);
  await keyed.json(["config", "unset", "otel_sample_ratio"]);
  await keyed.json(["config", "unset", "max_request_bytes"]);
  await local.json(["config", "unset", "object_store_region"]);
  expect((await setting("object_store_region")).stored).toBeNull();
});

it("reads a secret setting from standard input and refuses it as an argument", async () => {
  const name = "heartbeat_url";
  expect((await setting(name)).secret).toBe(true);
  const given = await keyed.refused([
    "config",
    "set",
    name,
    "https://heartbeat.example/received",
  ]);
  expect(given.code).toBe(2);
  expect(given.envelope.error.code).toBe("usage");
  expect(given.envelope.error.message).not.toContain("heartbeat.example");
  expect((await setting(name)).set).toBeFalsy();

  await keyed.json(["config", "set", name], {
    stdin: "https://heartbeat.example/received\n",
  });
  const stored = await setting(name);
  expect(stored.set).toBe(true);
  expect(stored.value).toBeNull();

  const empty = await keyed.refused(["config", "set", name], { stdin: "" });
  expect(empty.code).toBe(2);
  expect((await setting(name)).set).toBe(true);

  await keyed.json(["config", "unset", name]);
  expect((await setting(name)).set).toBeFalsy();
});

it(
  "shows in plain output whether a secret setting is set, and names a stored value it cannot read as unreadable",
  async () => {
    // Servers of their own: a restore replaces the instance this file's other tests use.
    const env = { MARFA_POSTHOG_HOST: "", MARFA_POSTHOG_PROJECT_TOKEN: "" };
    const origin = await bootFreshServer("cli-settings-secret-origin", env);
    let own: FreshServer | undefined;
    try {
      own = await bootFreshServer("cli-settings-secret-plain", env);
      const cli = new Cli(requireBinary(), own.apiUrl, own.managementKey);
      const row = async (name: string) => {
        const plain = await cli.run(["config", "settings"]);
        expect(plain.code, plain.stderr).toBe(0);
        const line = plain.stdout
          .split("\n")
          .find((text) => text.startsWith(`${name} `));
        expect(line, plain.stdout).toBeDefined();
        return line!.trim().split(/\s{2,}/);
      };
      const held = "heartbeat_url";
      const lost = "posthog_project_token";
      expect(await row(held)).toEqual([held, "(not set)", "default"]);
      await cli.json(["config", "set", held], {
        stdin: "https://heartbeat.example/received\n",
      });
      expect(await row(held)).toEqual([held, "(set)", "stored"]);
      expect(await row(lost)).toEqual([lost, "(not set)", "default"]);

      const set = await clientsFor(origin).operator.patchConfig({
        posthog_host: `https://${randomUUID()}.example.test`,
        [lost]: `phc_${randomUUID()}`,
      });
      expect(set.status, JSON.stringify(set.error)).toBe(200);
      const archive = await (
        await everythingClient(origin)
      ).exportArchive({ state: "any", files: "false" });
      expect(archive.status).toBe(200);
      const restored = await ownerOf(own).restoreArchive(
        new Uint8Array(archive.data),
      );
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(restored.data.secrets_to_set).toContain(lost);

      expect(await row(lost)).toEqual([lost, "(not set)", "unreadable"]);
      expect(await row(held)).toEqual([held, "(set)", "stored"]);
    } finally {
      await own?.stop();
      await origin.stop();
    }
  },
  2 * FRESH_SERVER_TIMEOUT_MS,
);

it("lists in plain output every setting only the environment sets, and whether it is set", async () => {
  const { start_only } = await keyed.json<{
    start_only: { name: string; set: boolean }[];
  }>(["config", "settings"]);
  expect(start_only.some((setting) => setting.set)).toBe(true);
  expect(start_only.some((setting) => !setting.set)).toBe(true);

  const plain = await keyed.run(["config", "settings"]);
  expect(plain.code, plain.stderr).toBe(0);
  const lines = plain.stdout.split("\n").map((line) => line.trim());
  const head = lines.findIndex((line) => /^start-only\s+value$/.test(line));
  expect(head, plain.stdout).toBeGreaterThan(0);
  expect(
    lines
      .slice(head + 1)
      .filter((line) => line !== "")
      .map((line) => line.split(/\s{2,}/)),
  ).toEqual(
    start_only.map((setting) => [
      setting.name,
      setting.set ? "(set)" : "(not set)",
    ]),
  );
});

it("refuses a mint through the private socket that names no access, and mints every permission and map for --all-access", async () => {
  const mint = (...flags: string[]) => [
    "keys",
    "create",
    "--label",
    "socket-access",
    "--source",
    unique("cli-socket-access"),
    ...flags,
  ];
  const before = (
    await local.json<{ data: Array<{ id: string }> }>(["keys", "list"])
  ).data.length;

  const bare = await local.refused(mint());
  expect(bare.code).toBe(2);
  expect(bare.envelope.error.code).toBe("usage");
  expect(bare.envelope.error.server).toBeNull();
  for (const flag of [
    "--permission",
    "--type-permission",
    "--extension-permission",
    "--edge-permission",
    "--metadata-permission",
    "--profile-permission",
    "--claim",
    "--no-permissions",
    "--all-access",
  ]) {
    expect(bare.envelope.error.message).toContain(flag);
  }
  for (const narrower of [
    ["--permission", "audit.read"],
    ["--type-permission", "core.note=read"],
    ["--extension-permission", "*=read"],
    ["--edge-permission", "*=read"],
    ["--metadata-permission", "*=read"],
    ["--profile-permission", "*=read"],
    ["--no-permissions"],
  ]) {
    const conflicting = await local.refused(mint("--all-access", ...narrower));
    expect(conflicting.code, narrower.join(" ")).toBe(2);
    expect(conflicting.envelope.error.code, narrower.join(" ")).toBe("usage");
  }
  expect(
    (await local.json<{ data: Array<{ id: string }> }>(["keys", "list"])).data,
    "a refused mint made a key",
  ).toHaveLength(before);

  // The witness: the same mint through a key names nothing and is made.
  await keyed.json(mint());

  const wide = await local.json<{ id: string }>(mint("--all-access"));
  const held = (
    await local.json<{ data: Array<Record<string, unknown>> }>(["keys", "list"])
  ).data.find((key) => key.id === wide.id)!;
  expect((held.permissions as string[]).length).toBe(14);
  for (const map of [
    "type_permissions",
    "extension_permissions",
    "edge_permissions",
    "metadata_permissions",
    "profile_permissions",
  ]) {
    expect(held[map], map).toEqual({ "*": "write" });
  }
});
