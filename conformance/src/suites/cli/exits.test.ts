import { rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { cleanup, trackFolder, trackItem } from "../../utils/setup.js";
import { cliContext, unique } from "./harness.js";
import type { CliContext, Refusal } from "./harness.js";
import { keepInKeychain, keychainEnv } from "../../utils/keychain.js";
import { ScriptedServer } from "../../device/scripted-server.js";
import { answers } from "../../device/marfa-answers.js";
import { ON_MACOS } from "../../utils/platform.js";
import { tempFolder } from "../../utils/temp-folder.js";

let c: CliContext;
let dir: string;

beforeAll(async () => {
  c = await cliContext("exits");
  dir = tempFolder("marfa-cli-exits-");
});

afterAll(async () => {
  rmSync(dir, { recursive: true, force: true });
  await cleanup(c.ctx);
});

describe("a reader that goes away", () => {
  it("ends a command that only reads with exit 0 and nothing on standard error", async () => {
    for (const args of [
      ["items", "list", "--limit", "1"],
      ["events", "--for-seconds", "3600"],
    ]) {
      const out = await c.cli.run(args, { unread: { after: 0 } });
      expect(out.code, args.join(" ")).toBe(0);
      expect(out.stderr, args.join(" ")).toBe("");
    }
  });

  it("stops a follow at the first change it cannot print, and exits 0", async () => {
    const device = ["device", "--db", join(dir, "unread-follow")];
    await c.cli.json([
      ...device,
      "hydrate",
      "--type",
      "core.note",
      "--tier",
      "library",
    ]);
    const made = await c.cli.json<{ item: { id: string } }>([
      "items",
      "create",
      "--type",
      "core.note",
      "--properties",
      JSON.stringify({ title: "followed", body: "fixture" }),
    ]);
    trackItem(c.ctx, made.item.id);
    const followed = await c.cli.run(
      [...device, "follow", "--for-seconds", "3600"],
      {
        unread: { after: 0 },
      },
    );
    expect(followed.code, followed.stderr).toBe(0);
  });

  it("stops a folder watch at the first pass it cannot print, and exits 0", async () => {
    const folder = await c.cli.json<{ item: { id: string } }>([
      "folders",
      "create",
      "--title",
      unique("unread-watch"),
      "--query",
      JSON.stringify({ types: ["core.note"] }),
    ]);
    trackFolder(c.ctx, folder.item.id);
    const directory = join(dir, "unread-watch");
    await c.cli.json([
      "folders",
      "add",
      directory,
      "--folder",
      folder.item.id,
      "--yes",
    ]);
    // A pass with nothing to say prints nothing, so it is given a note to send.
    const title = unique("unread");
    writeFileSync(
      join(directory, "unread.md"),
      `---\ntitle: ${title}\n---\nfixture\n`,
    );
    const watched = await c.cli.run(
      ["folders", "watch", directory, "--for-seconds", "3600"],
      { unread: { after: 0 } },
    );
    const sent = await c.cli.json<{ data: { id: string }[] }>([
      "items",
      "list",
      "--type",
      "core.note",
      "--filter",
      `properties.title eq "${title}"`,
    ]);
    for (const item of sent.data) trackItem(c.ctx, item.id);
    expect(watched.code, watched.stderr).toBe(0);
    expect(sent.data).toHaveLength(1);
  });
});

describe("the exit codes", () => {
  it("keeps real drain answers and reports a refused credential as exit five", async () => {
    const store = join(dir, "drain");
    const device = ["device", "--db", store];
    await c.cli.json([
      ...device,
      "hydrate",
      "--type",
      "core.note",
      "--tier",
      "library",
    ]);
    await c.cli.json([
      ...device,
      "items",
      "create",
      "--type",
      "core.note",
      "--properties",
      JSON.stringify({ title: "drain outcome", body: "fixture" }),
    ]);
    const done = await c.cli.run(["--json", ...device, "drain"]);
    expect(done.code, done.stderr).toBe(0);
    expect(JSON.parse(done.stdout).answered).toBe(1);
    expect(JSON.parse(done.stdout).verdicts[0].verdict, done.stdout).toBe(
      "accepted",
    );
    const pending = await c.cli.json<{ id: string }>([
      ...device,
      "items",
      "create",
      "--type",
      "core.note",
      "--properties",
      JSON.stringify({ title: "pending outcome", body: "fixture" }),
    ]);
    const stopped = await c.cli
      .as("marfa_k1_refused_fixture")
      .run(["--json", ...device, "drain"]);
    expect(stopped.code).toBe(5);
    expect(stopped.stderr).toMatch(/^marfa: writing to [^\n]+\n$/);
    const report = JSON.parse(stopped.stdout);
    expect(report.stopped).toBeTruthy();
    expect(report.verdicts[0].id).toBe(pending.id);
    expect(report.verdicts[0].verdict).toBe("blocked");
    const queue = await c.cli.json<{ data: Array<{ id: string }> }>([
      ...device,
      "queue",
    ]);
    expect(queue.data.some((write) => write.id === pending.id)).toBe(true);
  });

  it(
    "keeps an ended folder renewal local while reaching a real server",
    ON_MACOS,
    async () => {
      const folder = await c.cli.json<{ item: { id: string } }>(
        ["folders", "create", "--file", "-", "--title", "renewal fixture"],
        { stdin: JSON.stringify({ query: { types: ["core.note"] } }) },
      );
      trackFolder(c.ctx, folder.item.id);
      const directory = join(dir, "renewal-folder");
      await c.cli.json([
        "folders",
        "add",
        directory,
        "--folder",
        folder.item.id,
        "--yes",
      ]);
      const tokenDoor = await ScriptedServer.start();
      try {
        tokenDoor.answer(
          "POST",
          "/token",
          answers.validation("invalid_grant", "fixture sign-in ended"),
        );
        keepInKeychain(keychainEnv().MARFA_KEYCHAIN!, c.cli.url, {
          kind: "token",
          access_token: "marfa_at_fixture",
          refresh_token: "marfa_rt_fixture",
          expires_at: null,
          client_id: "fixture",
          scope: "*:read",
          token_endpoint: `${tokenDoor.url}/token`,
          revocation_endpoint: null,
        });
        const result = await c.cli
          .as(undefined)
          .refused(["folders", "hydrate", directory]);
        expect(result.code).toBe(5);
        expect(result.envelope.error.code).toBe("signed_out");
        expect(result.envelope.error.server).toBeNull();
      } finally {
        await tokenDoor.stop();
      }
    },
  );

  it("leaves by 0 when done", async () => {
    const outcome = await c.cli.run(["--json", "status"]);
    expect(outcome.code, outcome.stderr).toBe(0);
    expect(outcome.stderr).toBe("");
  });

  it("leaves by 1 when the server refuses, carrying the server's answer", async () => {
    // A well-formed id no item has, so the refusal is the door's rather
    // than the validator's.
    const refused = await c.cli.refused([
      "items",
      "get",
      "00000000-0000-7000-8000-000000000000",
    ]);
    expect(refused.code).toBe(1);
    expect(refused.envelope.exit).toBe(1);
    expect(refused.envelope.error.code).toBe("not_found");
    expect(refused.envelope.error.server?.status).toBe(404);
    expect(refused.envelope.error.server?.code).toBe("item_not_found");
    expect(refused.envelope.error.local).toBeNull();
    expect(Object.keys(refused.envelope.error).sort()).toEqual([
      "code",
      "local",
      "message",
      "retry_after_seconds",
      "server",
    ]);
  });

  it("names no server in a refusal the working copy made itself, and the code it gave it", async () => {
    const store = join(dir, "local-refusal");
    const device = ["device", "--db", store];
    await c.cli.json([
      ...device,
      "hydrate",
      "--type",
      "core.note",
      "--tier",
      "library",
    ]);
    const id = "00000000-0000-7000-8000-000000000000";
    for (const command of [
      ["items", "get", id],
      ["items", "purge", id],
      [
        "items",
        "create",
        "--type",
        "nope.thing",
        "--properties",
        '{"title":"x"}',
      ],
    ]) {
      const refused = await c.cli.refused([...device, ...command]);
      const { error } = refused.envelope;
      expect(refused.code, command.join(" ")).toBe(1);
      expect(error.server, command.join(" ")).toBeNull();
      expect(error.local?.code, command.join(" ")).toBeTypeOf("string");
      expect(error.code, command.join(" ")).not.toBe("not_held");
    }
    const held = (await c.cli.refused([...device, "items", "get", id])).envelope
      .error;
    expect([held.code, held.local?.code]).toEqual(["not_found", "not_held"]);
    const purged = (await c.cli.refused([...device, "items", "purge", id]))
      .envelope.error;
    expect([purged.code, purged.local?.code]).toEqual([
      "not_found",
      "not_held",
    ]);
    const unknown = (
      await c.cli.refused([
        ...device,
        "items",
        "create",
        "--type",
        "nope.thing",
        "--properties",
        '{"title":"x"}',
      ])
    ).envelope.error;
    expect([unknown.code, unknown.local?.code]).toEqual([
      "unknown_type",
      "unknown_type",
    ]);
  });

  it("reports a server's refusal to a device command in server, with no local code", async () => {
    const store = join(dir, "server-refusal");
    const device = ["device", "--db", store];
    await c.cli.json([
      ...device,
      "hydrate",
      "--type",
      "core.note",
      "--tier",
      "library",
    ]);
    const refused = await c.cli.refused([
      ...device,
      "items",
      "purge",
      "00000000-0000-7000-8000-000000000000",
      "--version",
      "1",
    ]);
    expect(refused.code).toBe(1);
    expect(refused.envelope.error.code).toBe("not_found");
    expect(refused.envelope.error.server?.status).toBe(404);
    expect(refused.envelope.error.server?.code).toBe("item_not_found");
    expect(refused.envelope.error.local).toBeNull();
  });

  it("carries the server's own 401 beside the copy_expired a refused key ends a hydration with", async () => {
    const refused = await c.cli
      .as("marfa_k1_refused_fixture")
      .refused([
        "device",
        "--db",
        join(dir, "refused-key"),
        "hydrate",
        "--type",
        "core.note",
        "--tier",
        "library",
      ]);
    expect(refused.envelope.error.code).toBe("copy_expired");
    expect(refused.envelope.error.server?.status).toBe(401);
    expect(refused.envelope.error.server?.code).toBe("unauthorized");
    expect(refused.envelope.error.local).toBeNull();
  });

  it("leaves by 2 when the command line is wrong, with the envelope under --json and the usage text without it", async () => {
    const refused = await c.cli.refused(["items", "get"]);
    expect(refused.code).toBe(2);
    expect(refused.envelope.exit).toBe(2);
    expect(refused.envelope.error.code).toBe("usage");
    expect(refused.envelope.error.server).toBeNull();

    const outcome = await c.cli.run(["items", "get"]);
    expect(outcome.code).toBe(2);
    expect(outcome.stdout).toBe("");
    expect(outcome.stderr).toContain("Usage:");
    expect(outcome.stderr.trimStart().startsWith("{")).toBe(false);
  });

  it("leaves by 3 when the server cannot be reached", async () => {
    const unreachable = await c.cli.refused([
      "--url",
      "http://127.0.0.1:1/gateway?token=marfa_t_secret",
      "--key",
      "marfa_k1_secret",
      "status",
    ]);
    expect(unreachable.code).toBe(3);
    expect(unreachable.envelope.exit).toBe(3);
    expect(unreachable.envelope.error.code).toBe("network");
    expect(unreachable.envelope.error.server).toBeNull();
    const message = unreachable.envelope.error.message;
    expect(message).toContain("http://127.0.0.1:1");
    for (const kept_out of ["gateway", "token", "secret"]) {
      expect(message).not.toContain(kept_out);
    }
    expect(message.startsWith("network")).toBe(false);
  });

  it("asks a person whether the server is running when nothing listens on this machine, and says so only to a person", async () => {
    const people = await c.cli.at("http://127.0.0.1:1").run(["status"]);
    expect(people.code).toBe(3);
    expect(people.stderr).toContain("marfa server status");
    expect(people.stderr).not.toContain("os error");
    const script = await c.cli
      .at("http://127.0.0.1:1")
      .run(["--json", "status"]);
    expect(script.code).toBe(3);
    expect(script.stderr).not.toContain("marfa server status");
  });

  it("leaves by 4 when the working copy refuses under the device rules", async () => {
    const store = join(dir, "copy");
    const made = await c.cli.run(["--json", "device", "--db", store, "status"]);
    expect(made.code, made.stderr).toBe(0);
    expect(
      await c.cli.json(["device", "--db", store, "items", "list"]),
    ).toEqual({ data: [], next_cursor: null, completeness: "complete" });
    const unhydrated = await c.cli.refused([
      "device",
      "--db",
      store,
      "catch-up",
    ]);
    expect(unhydrated.code).toBe(4);
    expect(unhydrated.envelope.exit).toBe(4);
    expect(unhydrated.envelope.error.code).toBe("no_cursor");
  });

  it("leaves by 5 with no credential, and by 5 again when the server refuses the one given", async () => {
    const none = await c.cli.as(undefined).refused(["items", "list"]);
    expect(none.code).toBe(5);
    expect(none.envelope.exit).toBe(5);
    expect(none.envelope.error.code).toBe("no_credential");
    expect(none.envelope.error.server).toBeNull();

    const wrong = await c.cli
      .as("marfa_k1_not_a_key_the_server_minted")
      .refused(["items", "list"]);
    expect(wrong.code).toBe(5);
    expect(wrong.envelope.error.code).toBe("unauthorized");
    expect(wrong.envelope.error.server?.status).toBe(401);
  });

  it("leaves whoami by 5 when the server refuses the key, and names a key it accepts", async () => {
    const live = await c.cli.json<{
      credential: { kind: string; key: { id: string; label: string } };
    }>(["whoami"]);
    expect(live.credential.kind).toBe("key");
    expect(typeof live.credential.key.id).toBe("string");
    expect(typeof live.credential.key.label).toBe("string");

    for (const credential of [
      "marfa_k1_not_a_key_the_server_minted",
      "not_a_marfa_credential_at_all",
    ]) {
      const refused = await c.cli.as(credential).run(["--json", "whoami"]);
      expect(refused.code, refused.stdout).toBe(5);
      expect(refused.stdout).toBe("");
      const envelope = JSON.parse(
        refused.stderr.trim().split("\n").at(-1) ?? "",
      ) as Refusal;
      expect(envelope.error.code).toBe("unauthorized");
      expect(envelope.error.server?.status).toBe(401);
    }
  });
});
