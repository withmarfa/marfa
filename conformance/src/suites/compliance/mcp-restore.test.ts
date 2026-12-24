import { readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { signInOwnerWithPassword } from "../../client/owner-session.js";
import { faultWaiting } from "../../utils/armed-faults.js";
import {
  backupInFolder,
  instanceIdOf,
  ownerOf,
  partName,
  storedSize,
} from "../../utils/backups.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  callTool,
  connectMcp,
  toolError,
  toolResult,
  type McpConnection,
} from "../../utils/mcp.js";
import { bytesOf, clientsFor } from "../../utils/own-blob-server.js";
import {
  authorize,
  authorizeQuery,
  CALLBACK,
  decide,
  issuerOrigin,
  pkce,
  registerApp,
  sentTo,
  token,
} from "../../utils/signed-in.js";
import { TEST_OWNER } from "../../utils/target.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { pollUntil } from "../../utils/wait.js";

// Servers of their own, sharing one backup folder, so the clock, faults and the folder can be scripted.
const RESTORE = "marfa_restore_backup";
const SCOPE = "backups.manage offline_access";
const CLIENT_HEADER = "x-conformance-client";
const MINUTE = 60 * 1000;
const RECENT_SIGN_IN_MS = 900 * 1000;
const CONFIRMATION_LIFE_MS = 5 * MINUTE;
const HOLD = "hold:restore:before-commit";
const SETTINGS_HOLD = "hold:restore:settings";
const WAIT_LIMIT = "limit:mcp-restore-wait=300";

const folder = tempFolder("marfa-mcp-restore-");
const FOLDER_ONLY = {
  S3_BUCKET: "",
  MARFA_OBJECT_STORE_BUCKET: "",
  MARFA_OBJECT_STORE_ENDPOINT: "",
  MARFA_BACKUP_PATH: folder,
  MARFA_BACKUP_INTERVAL_SECONDS: "0",
  MARFA_TRUSTED_PROXY_HEADER: CLIENT_HEADER,
  MARFA_TRUSTED_PROXY_CIDRS: "127.0.0.0/8",
};

type Answer = Record<string, unknown>;

let origin: FreshServer;
let originId: string;
let target: FreshServer;
let door: FreshServer;
let first: string;
let second: string;
let made: { note: string; hash: string };
let doorAnswer: Answer;
let spent: { access: string; confirm: string };
let addresses = 0;
const connections: McpConnection[] = [];

beforeAll(async () => {
  origin = await bootFreshServer("mcp-restore-origin", FOLDER_ONLY);
  originId = await instanceIdOf(origin);
  const { working } = clientsFor(origin);
  const note = await working.createItem({
    type: "core.note",
    properties: { title: "kept in a backup" },
  });
  expect(note.status, JSON.stringify(note.error)).toBe(201);
  const uploaded = await working.uploadBlob(
    bytesOf("a file the backup copies", 4096),
    "text/plain",
  );
  expect(uploaded.status, JSON.stringify(uploaded.error)).toBe(201);
  const file = await working.createItem({
    type: "core.file",
    properties: { blob_ref: uploaded.data.hash, mime_type: "text/plain" },
  });
  expect(file.status, JSON.stringify(file.error)).toBe(201);
  made = { note: note.data.item.id, hash: uploaded.data.hash };
  first = await backedUp();
  // Backup names are their created_at to the second.
  await origin.advanceClock(2000);
  const later = await working.createItem({
    type: "core.note",
    properties: { title: "kept in the later backup" },
  });
  expect(later.status, JSON.stringify(later.error)).toBe(201);
  second = await backedUp();
  target = await bootFreshServer("mcp-restore-target", FOLDER_ONLY);
  door = await bootFreshServer("mcp-restore-door", FOLDER_ONLY);
}, FRESH_SERVER_TIMEOUT_MS * 3);

afterAll(async () => {
  for (const connection of connections) {
    await connection.close().catch(() => undefined);
  }
  await stopFreshServers();
  rmSync(folder, { recursive: true, force: true });
}, FRESH_SERVER_TIMEOUT_MS);

async function backedUp(): Promise<string> {
  const run = await ownerOf(origin).runBackup();
  expect(run.status, JSON.stringify(run.error)).toBe(200);
  expect(run.data.outcome).toBe("put");
  return run.data.backup.name;
}

function manifestPath(name: string): string {
  return join(folder, "backups", originId, name);
}

function copyOf(hash: string): string {
  const hex = hash.replace(/^sha256:/, "");
  return join(folder, "files", originId, hex.slice(0, 4), hex);
}

async function signIn(server: FreshServer, issuer: string): Promise<string> {
  addresses += 1;
  return signInOwnerWithPassword(server.apiUrl, issuer, TEST_OWNER, {
    [CLIENT_HEADER]: `198.51.100.${String(addresses)}`,
  });
}

interface Admin {
  connection: McpConnection;
  access: string;
}

/** An app connected to /mcp/admin with backups.manage, through a browser session `cookie` began, or a new one. */
async function appAdmin(server: FreshServer, cookie?: string): Promise<Admin> {
  const issuer = await issuerOrigin(server);
  const session = cookie ?? (await signIn(server, issuer));
  const app = await registerApp(server, SCOPE);
  const proof = pkce();
  let landed = await sentTo(
    server,
    await authorize(
      server,
      authorizeQuery(app.clientId, SCOPE, proof, {
        resource: `${issuer}/mcp/admin`,
      }),
      session,
    ),
  );
  if (landed !== undefined && !landed.href.startsWith(CALLBACK)) {
    landed = await decide(
      server,
      issuer,
      session,
      landed,
      true,
      SCOPE.split(" "),
    );
  }
  const code = landed?.searchParams.get("code");
  expect(code, `no code on ${String(landed)}`).toBeTruthy();
  const exchanged = await token(server, {
    grant_type: "authorization_code",
    code: code!,
    redirect_uri: CALLBACK,
    code_verifier: proof.verifier,
    client_id: app.clientId,
  });
  expect(exchanged.status, JSON.stringify(exchanged.body)).toBe(200);
  const access = exchanged.body.access_token!;
  return { connection: await connected(server, access), access };
}

async function connected(
  server: FreshServer,
  credential: string,
): Promise<McpConnection> {
  const connection = await connectMcp(
    server.apiUrl,
    credential,
    "2026-07-28",
    "/mcp/admin",
  );
  connections.push(connection);
  return connection;
}

function backup(name: string, extra: Answer = {}): Answer {
  return { instance_id: originId, name, ...extra };
}

async function previewed(
  connection: McpConnection,
  args: Answer,
): Promise<Answer> {
  const shown = toolResult(await callTool(connection, RESTORE, args));
  expect(shown.confirm, JSON.stringify(shown)).toEqual(expect.any(String));
  return shown;
}

async function refusedAs(
  connection: McpConnection,
  args: Answer,
  code: string,
): Promise<Answer> {
  const refused = toolError(await callTool(connection, RESTORE, args));
  expect(refused.code, JSON.stringify(refused)).toBe(code);
  return refused;
}

async function noteStatus(server: FreshServer): Promise<number> {
  return (await clientsFor(server).working.getItem(made.note)).status;
}

describe("marfa_restore_backup restores a backup by name", () => {
  it("restores nothing without a confirmation, and previews what the backup holds and that a restore only adds", async () => {
    const { connection } = await appAdmin(target);
    const shown = await previewed(connection, backup(first));
    const stored = await backupInFolder(folder, originId, first);
    const counts = Object.fromEntries(
      Object.entries(stored.manifest.archive).filter(([key]) =>
        key.endsWith("_count"),
      ),
    );
    expect(Object.keys(counts).length).toBeGreaterThan(0);
    expect(shown).toMatchObject({
      instance_id: originId,
      name: first,
      created_at: stored.manifest.archive.created_at,
      written_by: stored.manifest.archive.written_by,
      size_bytes: storedSize(stored),
      holds: counts,
      from_this_instance: false,
      missing_files: [],
      allow_missing_files: false,
    });
    expect(String(shown.adds)).toContain("adds what this instance lacks");
    expect(String(shown.adds)).toContain("changes nothing it holds");
    const notRestored = shown.not_restored as Answer[];
    expect(notRestored.length).toBeGreaterThan(0);
    for (const entry of notRestored) {
      expect(entry).toEqual({
        kind: expect.any(String),
        message: expect.any(String),
      });
    }
    expect(String(shown.next)).toContain("Nothing has been restored");
    expect(await noteStatus(target)).toBe(404);

    // The instance that took the backup previews it as its own.
    const own = await appAdmin(origin);
    const mine = await previewed(own.connection, backup(first));
    expect(mine.from_this_instance).toBe(true);
    expect(mine.previous_instance).toBeUndefined();

    const absent = await refusedAs(
      connection,
      backup("20200101T000000Z.json"),
      "backup_not_found",
    );
    expect(absent.confirm).toBeUndefined();
    // The witness: the restore door answers the same name the same way.
    const atDoor = await ownerOf(target).restoreBackup(
      originId,
      "20200101T000000Z.json",
    );
    expect(atDoor.status).toBe(404);
    expect(atDoor.error?.error.code).toBe("backup_not_found");
    expect(await noteStatus(target)).toBe(404);
  });

  it("refuses an app whose sign-in is no longer recent, on the preview and on the confirmation, and restores nothing", async () => {
    const issuer = await issuerOrigin(door);
    const cookie = await signIn(door, issuer);
    const { connection } = await appAdmin(door, cookie);
    // A minute short of the recent window, so the preview's token outlives the sign-in.
    await door.advanceClock(RECENT_SIGN_IN_MS - MINUTE);
    const shown = await previewed(connection, backup(first));
    await door.advanceClock(2 * MINUTE);

    const confirmed = await refusedAs(
      connection,
      backup(first, { confirm: shown.confirm }),
      "insufficient_user_authentication",
    );
    expect(confirmed.details).toEqual({ max_age: 900 });
    expect(String(confirmed.next)).toMatch(/sign in/i);
    const again = await refusedAs(
      connection,
      backup(first),
      "insufficient_user_authentication",
    );
    expect(again.details).toEqual({ max_age: 900 });
    expect(again.confirm).toBeUndefined();
    expect(await noteStatus(door)).toBe(404);
  });

  it("refuses a key with app_sign_in_required, on the preview and on the confirmation, and restores nothing", async () => {
    const key = await connected(door, door.managementKey);
    const app = await appAdmin(door);
    const shown = await previewed(app.connection, backup(first));
    await refusedAs(key, backup(first), "app_sign_in_required");
    await refusedAs(
      key,
      backup(first, { confirm: shown.confirm }),
      "app_sign_in_required",
    );
    expect(await noteStatus(door)).toBe(404);
  });

  // The restore through the door fills that server, so a second run cannot compare counts.
  it(
    "restores the backup with the confirmation the preview gave and answers the counts the restore door answers",
    { retry: 0 },
    async () => {
      const { connection, access } = await appAdmin(target);
      const shown = await previewed(connection, backup(first));
      const restored = toolResult(
        await callTool(
          connection,
          RESTORE,
          backup(first, { confirm: shown.confirm }),
        ),
      );
      expect(restored.status).toBe("restored");
      expect(restored.restored).toBe(true);
      expect(restored.already_done).toBeUndefined();
      expect(await noteStatus(target)).toBe(200);
      spent = { access, confirm: String(shown.confirm) };

      const atDoor = await ownerOf(door).restoreBackup(originId, first);
      expect(atDoor.status, JSON.stringify(atDoor.error)).toBe(200);
      doorAnswer = atDoor.data as unknown as Answer;
      expect(doorAnswer.imported).toBeGreaterThan(0);
      for (const [field, value] of Object.entries(doorAnswer)) {
        expect(restored[field], field).toEqual(value);
      }

      const repeated = toolResult(
        await callTool(
          connection,
          RESTORE,
          backup(first, { confirm: shown.confirm }),
        ),
      );
      expect(repeated).toMatchObject({
        status: "restored",
        restored: true,
        already_done: true,
      });
      expect(String(repeated.next)).toContain("already restored");
    },
  );

  it("answers already done to a spent confirmation after the server restarts", async () => {
    await target.restart();
    const connection = await connected(target, spent.access);
    const repeated = toolResult(
      await callTool(
        connection,
        RESTORE,
        backup(first, { confirm: spent.confirm }),
      ),
    );
    expect(repeated).toMatchObject({
      status: "restored",
      restored: true,
      already_done: true,
      backup: backup(first),
    });
    expect(repeated.imported).toBeUndefined();
  });

  it("answers a stale confirmation with a new preview when the backup was replaced under the same name", async () => {
    const { connection } = await appAdmin(target);
    const shown = await previewed(connection, backup(second));
    const kept = readFileSync(manifestPath(second));
    const earlier = await backupInFolder(folder, originId, first);
    writeFileSync(manifestPath(second), readFileSync(manifestPath(first)));
    try {
      const stale = await refusedAs(
        connection,
        backup(second, { confirm: shown.confirm }),
        "confirmation_stale",
      );
      expect(stale.confirm).toEqual(expect.any(String));
      expect(stale.confirm).not.toBe(shown.confirm);
      expect(stale.created_at).toBe(earlier.manifest.archive.created_at);
      expect(stale.created_at).not.toBe(shown.created_at);
    } finally {
      writeFileSync(manifestPath(second), kept);
    }
    // The witness: with the backup as previewed, the same token restores.
    const restored = toolResult(
      await callTool(
        connection,
        RESTORE,
        backup(second, { confirm: shown.confirm }),
      ),
    );
    expect(restored.status).toBe("restored");
  });

  it("names in the preview each type the instance defines differently from the backup, as the restore then does", async () => {
    const { working } = clientsFor(origin);
    const id = "user.previewed";
    const fields = { title: { type: "string" as const } };
    const registered = await working.registerType({ id, fields });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    await origin.advanceClock(2000);
    const name = await backedUp();
    const { connection } = await appAdmin(origin);
    const same = await previewed(connection, backup(name));
    expect(same.types_kept).toEqual([]);

    const changed = await working.replaceType(id, {
      id,
      description: "Changed since the backup.",
      fields,
    });
    expect(changed.status, JSON.stringify(changed.error)).toBe(200);
    const shown = await previewed(connection, backup(name));
    expect(shown).toMatchObject({ types_kept: [id], edge_types_kept: [] });
    const restored = toolResult(
      await callTool(
        connection,
        RESTORE,
        backup(name, { confirm: shown.confirm }),
      ),
    );
    expect(restored).toMatchObject({
      status: "restored",
      types_kept: [id],
      edge_types_kept: [],
    });
    expect((await working.getType(id)).data.description).toBe(
      "Changed since the backup.",
    );
  });

  it("answers a stale confirmation with a new preview when allow_missing_files differs from the preview's", async () => {
    const { connection } = await appAdmin(target);
    const shown = await previewed(connection, backup(first));
    const stale = await refusedAs(
      connection,
      backup(first, { confirm: shown.confirm, allow_missing_files: true }),
      "confirmation_stale",
    );
    expect(stale.confirm).toEqual(expect.any(String));
    expect(stale.allow_missing_files).toBe(true);
    // The witness: with the preview's flag, the same token restores.
    const restored = toolResult(
      await callTool(
        connection,
        RESTORE,
        backup(first, { confirm: shown.confirm }),
      ),
    );
    expect(restored.status).toBe("restored");
  });

  it("refuses as stale, without a preview, a confirmation of another backup, another credential or one past five minutes", async () => {
    const issuer = await issuerOrigin(target);
    const cookie = await signIn(target, issuer);
    const { connection } = await appAdmin(target, cookie);
    const other = await appAdmin(target, cookie);
    const shown = await previewed(connection, backup(first));

    const otherBackup = await refusedAs(
      connection,
      backup(second, { confirm: shown.confirm }),
      "confirmation_stale",
    );
    expect(otherBackup.confirm).toBeUndefined();
    const otherCredential = await refusedAs(
      other.connection,
      backup(first, { confirm: shown.confirm }),
      "confirmation_stale",
    );
    expect(otherCredential.confirm).toBeUndefined();
    // The witness: the same token restores for the backup and credential it was given for.
    const restored = toolResult(
      await callTool(
        connection,
        RESTORE,
        backup(first, { confirm: shown.confirm }),
      ),
    );
    expect(restored.status).toBe("restored");

    const later = await previewed(connection, backup(first));
    await target.advanceClock(CONFIRMATION_LIFE_MS + 1000);
    const expired = await refusedAs(
      connection,
      backup(first, { confirm: later.confirm }),
      "confirmation_stale",
    );
    expect(expired.confirm).toBeUndefined();
  });

  it("keeps the confirmation unspent when the restore is refused for a missing part, and restores on it once the part is back", async () => {
    const { connection } = await appAdmin(target);
    const shown = await previewed(connection, backup(first));
    const stored = await backupInFolder(folder, originId, first);
    const part = join(
      folder,
      "backup-parts",
      originId,
      partName(stored.manifest.parts[0]!),
    );
    renameSync(part, `${part}.away`);
    try {
      await refusedAs(
        connection,
        backup(first, { confirm: shown.confirm }),
        "backup_parts_missing",
      );
    } finally {
      renameSync(`${part}.away`, part);
    }
    const restored = toolResult(
      await callTool(
        connection,
        RESTORE,
        backup(first, { confirm: shown.confirm }),
      ),
    );
    expect(restored.status).toBe("restored");
    expect(restored.already_done).toBeUndefined();
  });

  it("previews a backup another instance took with where that instance keeps its backups, and restores it", async () => {
    const { connection } = await appAdmin(target);
    const shown = await previewed(connection, backup(first));
    expect(shown.from_this_instance).toBe(false);
    expect(shown.previous_instance).toEqual(doorAnswer.previous_instance);
    expect(shown.previous_instance).toMatchObject({
      instance_id: originId,
      destination: "folder",
    });
    const restored = toolResult(
      await callTool(
        connection,
        RESTORE,
        backup(first, { confirm: shown.confirm }),
      ),
    );
    expect(restored.status).toBe("restored");
    expect(restored.previous_instance).toEqual(doorAnswer.previous_instance);
  });

  it(
    "lists in the preview the files the backup folder lacks, refuses the confirmation without allow_missing_files and restores with it",
    async () => {
      const lacking = await bootFreshServer("mcp-restore-lacking", FOLDER_ONLY);
      const copy = copyOf(made.hash);
      const kept = readFileSync(copy);
      rmSync(copy);
      try {
        const { connection } = await appAdmin(lacking);
        const shown = await previewed(connection, backup(first));
        expect(shown.missing_files).toEqual([made.hash]);
        expect(String(shown.next)).toContain("allow_missing_files");
        await refusedAs(
          connection,
          backup(first, { confirm: shown.confirm }),
          "backup_files_missing",
        );
        expect(await noteStatus(lacking)).toBe(404);

        const allowed = await previewed(
          connection,
          backup(first, { allow_missing_files: true }),
        );
        expect(allowed.missing_files).toEqual([made.hash]);
        expect(allowed.allow_missing_files).toBe(true);
        const restored = toolResult(
          await callTool(
            connection,
            RESTORE,
            backup(first, {
              allow_missing_files: true,
              confirm: allowed.confirm,
            }),
          ),
        );
        expect(restored.status).toBe("restored");
        expect(restored.blobs_missing).toEqual([made.hash]);
        expect(await noteStatus(lacking)).toBe(200);
      } finally {
        writeFileSync(copy, kept);
        await lacking.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS * 2,
  );

  it(
    "answers a stale confirmation with a new preview when the files the backup folder lacks differ from the preview's, with allow_missing_files",
    async () => {
      // A server of its own, since one that restored the backup holds the file whole.
      const moved = await bootFreshServer("mcp-restore-moved", FOLDER_ONLY);
      const copy = copyOf(made.hash);
      const kept = readFileSync(copy);
      try {
        const { connection } = await appAdmin(moved);
        const shown = await previewed(
          connection,
          backup(first, { allow_missing_files: true }),
        );
        expect(shown.missing_files).toEqual([]);
        rmSync(copy);
        const stale = await refusedAs(
          connection,
          backup(first, { allow_missing_files: true, confirm: shown.confirm }),
          "confirmation_stale",
        );
        expect(stale.missing_files).toEqual([made.hash]);
        expect(stale.confirm).toEqual(expect.any(String));
        expect(await noteStatus(moved)).toBe(404);
        // The witness: the confirmation of the preview that lists the file restores without it.
        const restored = toolResult(
          await callTool(
            connection,
            RESTORE,
            backup(first, {
              allow_missing_files: true,
              confirm: stale.confirm,
            }),
          ),
        );
        expect(restored.status).toBe("restored");
        expect(restored.blobs_missing).toEqual([made.hash]);
        expect(await noteStatus(moved)).toBe(200);
      } finally {
        writeFileSync(copy, kept);
        await moved.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS * 2,
  );

  it(
    "restores without a file whose copy in the backup folder is damaged at the right size, and names it in blobs_missing, with allow_missing_files",
    async () => {
      // A server of its own, since one that restored the backup holds the file whole.
      const damaged = await bootFreshServer("mcp-restore-damaged", FOLDER_ONLY);
      const copy = copyOf(made.hash);
      const kept = readFileSync(copy);
      const flipped = Buffer.from(kept);
      flipped[0] = flipped[0]! ^ 0xff;
      writeFileSync(copy, flipped);
      try {
        const { connection } = await appAdmin(damaged);
        // The preview judges a copy by its size, so it does not list the damaged one.
        const shown = await previewed(
          connection,
          backup(first, { allow_missing_files: true }),
        );
        expect(shown.missing_files).toEqual([]);
        const restored = toolResult(
          await callTool(
            connection,
            RESTORE,
            backup(first, {
              allow_missing_files: true,
              confirm: shown.confirm,
            }),
          ),
        );
        expect(restored.status, JSON.stringify(restored)).toBe("restored");
        expect(restored.blobs_missing).toEqual([made.hash]);
        expect(await noteStatus(damaged)).toBe(200);
      } finally {
        writeFileSync(copy, kept);
        await damaged.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS * 2,
  );

  it("answers running while the restore outlasts the wait, again while it runs, and its outcome once it ends", async ({
    signal,
  }) => {
    const { connection } = await appAdmin(target);
    const shown = await previewed(connection, backup(first));
    const confirmed = backup(first, { confirm: shown.confirm });
    await target.setFault(WAIT_LIMIT);
    await target.setFault(HOLD);
    try {
      const running = toolResult(
        await callTool(connection, RESTORE, confirmed),
      );
      expect(running).toMatchObject({
        status: "running",
        restored: false,
        backup: backup(first),
      });
      expect(String(running.next)).toContain("confirm");
      await target.waitForHold(HOLD, signal);
      const still = toolResult(await callTool(connection, RESTORE, confirmed));
      expect(still.status).toBe("running");
      await target.clearFault(HOLD);
      const outcome = await pollUntil(
        "the restore's outcome",
        async () => {
          const answer = toolResult(
            await callTool(connection, RESTORE, confirmed),
          );
          return answer.status === "restored" ? answer : undefined;
        },
        signal,
      );
      expect(outcome).toMatchObject({ restored: true, already_done: true });
      expect(outcome.imported).toEqual(expect.any(Number));
    } finally {
      await target.clearFault();
    }
  });

  it("restores on a confirmation whose five minutes end while the restore runs, keeps its outcome five minutes after it ends, and then answers stale", async ({
    signal,
  }) => {
    const { connection } = await appAdmin(target);
    const shown = await previewed(connection, backup(first));
    const confirmed = backup(first, { confirm: shown.confirm });
    const expiresAt = Date.parse(String(shown.expires_at));
    // The confirmation is sent seconds before its token expires.
    await target.advanceClock(CONFIRMATION_LIFE_MS - 2500);
    await target.setFault(WAIT_LIMIT);
    await target.setFault(SETTINGS_HOLD);
    try {
      const running = toolResult(
        await callTool(connection, RESTORE, confirmed),
      );
      expect(running.status).toBe("running");
      await target.waitForHold(SETTINGS_HOLD, signal);
      // A clock move writes, which the running restore refuses, so time passes on its own here.
      await pollUntil(
        "the server's clock to pass the token's expiry",
        () =>
          Date.now() + target.clockOffsetMs > expiresAt + 200
            ? true
            : undefined,
        signal,
      );
      await target.clearFault(SETTINGS_HOLD);
      const outcome = await pollUntil(
        "the restore's outcome",
        async () => {
          const answer = toolResult(
            await callTool(connection, RESTORE, confirmed),
          );
          return answer.status === "restored" ? answer : undefined;
        },
        signal,
      );
      expect(outcome).toMatchObject({ restored: true, already_done: true });
      expect(outcome.imported).toEqual(expect.any(Number));

      // Four minutes past the token's expiry, and within five minutes of the restore's end.
      await target.advanceClock(4 * MINUTE);
      const kept = toolResult(await callTool(connection, RESTORE, confirmed));
      expect(kept).toMatchObject({ restored: true, already_done: true });
      expect(kept.imported).toEqual(outcome.imported);

      await target.advanceClock(2 * MINUTE);
      const stale = await refusedAs(
        connection,
        confirmed,
        "confirmation_stale",
      );
      expect(stale.confirm).toBeUndefined();
    } finally {
      await target.clearFault();
    }
  });

  it("starts one restore for calls that send the same confirmation at once", async ({
    signal,
  }) => {
    const { connection } = await appAdmin(target);
    const shown = await previewed(connection, backup(first));
    const confirmed = backup(first, { confirm: shown.confirm });
    await target.setFault(WAIT_LIMIT);
    await target.setFault(HOLD);
    try {
      const answers = await Promise.all([
        callTool(connection, RESTORE, confirmed),
        callTool(connection, RESTORE, confirmed),
        callTool(connection, RESTORE, confirmed),
      ]);
      for (const answer of answers) {
        expect(toolResult(answer).status).toBe("running");
      }
      await target.waitForHold(HOLD, signal);
      expect(await faultWaiting(target, HOLD)).toBe(1);
      // The witness: a confirmation of another preview, sent while the first restore runs, starts a second restore, which the first refuses.
      const other = await previewed(connection, backup(first));
      await refusedAs(
        connection,
        backup(first, { confirm: other.confirm }),
        "write_contention",
      );
      await target.clearFault(HOLD);
      const outcome = await pollUntil(
        "the restore's outcome",
        async () => {
          const answer = toolResult(
            await callTool(connection, RESTORE, confirmed),
          );
          return answer.status === "restored" ? answer : undefined;
        },
        signal,
      );
      expect(outcome).toMatchObject({ restored: true, already_done: true });
    } finally {
      await target.clearFault();
    }
  });
});
