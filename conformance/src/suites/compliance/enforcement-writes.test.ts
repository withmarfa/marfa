import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { ApiKeyRequest } from "../../client/types.js";
import { editLineFile, itemsArchive } from "../../utils/archive.js";
import {
  approvedApp,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  callTool,
  connectMcp,
  toolError,
  toolResult,
} from "../../utils/mcp.js";
import { everythingClient } from "../../utils/own-blob-server.js";
import { expectMatchesSchema } from "../../utils/openapi.js";

// A server of its own: these writes replace the enforcement every other file's writes are held to.
let server: FreshServer;
let owner: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("enforcement-writes");
  owner = await everythingClient(server);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

type Config = Record<string, unknown> & {
  enforcement_revision: string;
  enforcement?: unknown;
  types_without_writer?: string[];
};

const strict = (...types: string[]) => ({ strict_mode: { types } });
const allowlist = (types: string[], sources: string[]) => ({
  source_allowlist: { types, sources },
});

async function read(): Promise<Config> {
  const answer = await owner.getConfig();
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  return answer.data as Config;
}

async function patch(body: Record<string, unknown>): Promise<Config> {
  const answer = await owner.patchConfig(body);
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  return answer.data as Config;
}

async function clear(): Promise<void> {
  await patch({ enforcement: null, name: null, trash_retention_days: null });
}

function expectStale(
  answer: { status: number; error?: unknown },
  current: string,
): void {
  expect(answer.status, JSON.stringify(answer.error)).toBe(409);
  const { error } = answer.error as {
    error: { code: string; details?: Record<string, unknown> };
  };
  expect(error.code).toBe("version_conflict");
  expect(error.details?.enforcement_revision).toBe(current);
}

async function key(
  source: string,
  type_permissions: Record<string, string>,
  extra: Partial<ApiKeyRequest> = {},
): Promise<{ id: string; client: MarfaClient }> {
  const minted = await owner.createKey({
    label: source,
    source,
    type_permissions,
    ...extra,
  });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  return {
    id: minted.data.id,
    client: new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: minted.data.key,
    }),
  };
}

async function writerless(
  types: string[],
  sources: string[],
): Promise<string[] | undefined> {
  const answer = await patch({ enforcement: allowlist(types, sources) });
  return answer.types_without_writer;
}

const fresh = (name: string) => `${name}-${randomUUID().slice(0, 8)}`;

// A key restores nothing: the private local command does. The archive says it was made later than
// any clear before it, so a cleared enforcement setting is stored again.
async function restore(enforcement: Record<string, unknown>) {
  const local = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
  const restored = await local.restoreArchive(
    editLineFile(
      itemsArchive([], [], [], (manifest) => ({
        ...manifest,
        created_at: new Date(
          Date.now() + server.clockOffsetMs + 60_000,
        ).toISOString(),
      })),
      "instance",
      () => `${JSON.stringify({ enforcement })}\n`,
    ),
  );
  expect(restored.status, JSON.stringify(restored.error)).toBe(200);
  await expectMatchesSchema("POST", "/restore", 200, restored.data);
  return restored.data;
}

describe("the revision of the enforcement", () => {
  it("answers an enforcement_revision that changes with the enforcement and not with another setting", async () => {
    try {
      await clear();
      const none = await read();
      await expectMatchesSchema("GET", "/config", 200, none);
      expect(typeof none.enforcement_revision).toBe("string");

      const other = await patch({ name: "Elsewhere" });
      expect(other.enforcement_revision).toBe(none.enforcement_revision);

      const set = await patch({ enforcement: strict("core.note") });
      expect(set.enforcement_revision).not.toBe(none.enforcement_revision);
      expect((await read()).enforcement_revision).toBe(
        set.enforcement_revision,
      );

      const changed = await patch({ enforcement: strict("core.task") });
      expect(changed.enforcement_revision).not.toBe(set.enforcement_revision);
      expect(changed.enforcement_revision).not.toBe(none.enforcement_revision);

      const removed = await patch({ enforcement: null });
      expect(removed.enforcement_revision).toBe(none.enforcement_revision);
    } finally {
      await clear();
    }
  });

  it("refuses a PATCH naming a revision the enforcement has changed since, and writes nothing of the request", async () => {
    try {
      await clear();
      const seen = await read();
      const theirs = await patch({ enforcement: strict("core.note") });

      const refused = await owner.patchConfig({
        enforcement: strict("core.task"),
        enforcement_revision: seen.enforcement_revision,
        name: "Elsewhere",
        trash_retention_days: 30,
      });
      expectStale(refused, theirs.enforcement_revision);
      await expectMatchesSchema("PATCH", "/config", 409, refused.error);
      expect(await read()).toEqual(theirs);

      const removal = await owner.patchConfig({
        enforcement: null,
        enforcement_revision: seen.enforcement_revision,
      });
      expectStale(removal, theirs.enforcement_revision);
      expect(await read()).toEqual(theirs);

      // The witness: the same body under the current revision is taken.
      const taken = await patch({
        enforcement: strict("core.task"),
        enforcement_revision: theirs.enforcement_revision,
        name: "Elsewhere",
        trash_retention_days: 30,
      });
      expect(taken.enforcement).toEqual(strict("core.task"));
      expect(taken.name).toBe("Elsewhere");
    } finally {
      await clear();
    }
  });

  it("refuses a PUT naming a stale revision, whether it replaces the enforcement or leaves it out", async () => {
    try {
      await clear();
      const seen = await patch({ enforcement: strict("core.note") });
      const theirs = await patch({ enforcement: strict("core.task") });

      // What a client that read before the other write would send back whole.
      const back = await owner.updateConfig({
        ...seen,
        trash_retention_days: 30,
      });
      expectStale(back, theirs.enforcement_revision);
      const without = await owner.updateConfig({
        enforcement_revision: seen.enforcement_revision,
      });
      expectStale(without, theirs.enforcement_revision);
      expect(await read()).toEqual(theirs);

      const taken = await owner.updateConfig({
        ...theirs,
        enforcement: strict("core.note"),
      });
      expect(taken.status, JSON.stringify(taken.error)).toBe(200);
      expect((taken.data as Config).enforcement).toEqual(strict("core.note"));
    } finally {
      await clear();
    }
  });

  it("takes a write that names no revision, whatever changed since the caller read", async () => {
    try {
      await clear();
      await patch({ enforcement: strict("core.note") });
      const patched = await patch({ enforcement: strict("core.task") });
      expect(patched.enforcement).toEqual(strict("core.task"));
      const put = await owner.updateConfig({
        enforcement: strict("core.note"),
      });
      expect(put.status, JSON.stringify(put.error)).toBe(200);
    } finally {
      await clear();
    }
  });

  it("takes a write naming a stale revision that leaves the enforcement as it is", async () => {
    try {
      await clear();
      const seen = await read();
      const theirs = await patch({ enforcement: strict("core.note") });

      const named = await patch({
        name: "Elsewhere",
        enforcement_revision: seen.enforcement_revision,
      });
      expect(named.name).toBe("Elsewhere");
      const same = await patch({
        enforcement: strict("core.note"),
        enforcement_revision: seen.enforcement_revision,
      });
      expect(same.enforcement_revision).toBe(theirs.enforcement_revision);
    } finally {
      await clear();
    }
  });

  it("lets one of the writes naming one revision change the enforcement", async () => {
    try {
      await clear();
      const seen = await read();
      const answers = await Promise.all(
        ["core.note", "core.task", "core.bookmark", "core.file"].map((type) =>
          owner.patchConfig({
            enforcement: strict(type),
            enforcement_revision: seen.enforcement_revision,
          }),
        ),
      );
      const taken = answers.filter((answer) => answer.status === 200);
      expect(taken).toHaveLength(1);
      const held = taken[0]!.data as Config;
      for (const answer of answers.filter((one) => one.status !== 200)) {
        expectStale(answer, held.enforcement_revision);
      }
      expect(await read()).toEqual(held);
    } finally {
      await clear();
    }
  });

  it("refuses a revision read before a restore added to the enforcement", async () => {
    try {
      await clear();
      const seen = await read();
      await restore(strict("core.note"));
      const after = await read();
      expect(after.enforcement).toEqual(strict("core.note"));

      const refused = await owner.patchConfig({
        enforcement: strict("core.task"),
        enforcement_revision: seen.enforcement_revision,
      });
      expectStale(refused, after.enforcement_revision);
    } finally {
      await clear();
    }
  });

  it("holds the settings tool to the revision it is sent", async () => {
    const connection = await connectMcp(
      server.apiUrl,
      server.managementKey,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      await clear();
      const seen = toolResult(
        await callTool(connection, "marfa_settings", {}),
      ) as Config;
      expect(seen.enforcement_revision).toBe(
        (await read()).enforcement_revision,
      );
      const theirs = await patch({ enforcement: strict("core.note") });

      const refused = toolError(
        await callTool(connection, "marfa_change_settings", {
          enforcement: strict("core.task"),
          enforcement_revision: seen.enforcement_revision,
        }),
      );
      expect(refused.code).toBe("version_conflict");
      expect(await read()).toEqual(theirs);

      const taken = toolResult(
        await callTool(connection, "marfa_change_settings", {
          enforcement: allowlist(["core.note"], []),
          enforcement_revision: theirs.enforcement_revision,
        }),
      ) as Config;
      expect(taken.types_without_writer).toEqual(["core.note"]);
    } finally {
      await connection.close();
      await clear();
    }
  });

  it("refuses a revision that is not text, writing nothing", async () => {
    await clear();
    const held = await read();
    for (const enforcement_revision of [1, null, ""]) {
      const refused = await owner.patchConfig({
        enforcement: strict("core.note"),
        enforcement_revision,
      });
      expect(refused.status, JSON.stringify(enforcement_revision)).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
    }
    expect(await read()).toEqual(held);
  });
});

describe("the types a source allow-list leaves without a writer", () => {
  it("names each listed type that no key under a listed source may write, and keeps the list as sent", async () => {
    try {
      const source = fresh("notes");
      await key(source, { "core.note": "write", "core.task": "read" });
      const sent = allowlist(
        ["core.task", "core.note", "core.bookmark"],
        [source, fresh("nobody")],
      );
      const answer = await patch({ enforcement: sent });
      expect(answer.types_without_writer).toEqual([
        "core.task",
        "core.bookmark",
      ]);
      await expectMatchesSchema("PATCH", "/config", 200, answer);
      const held = await read();
      expect(held.enforcement).toEqual(sent);
      expect("types_without_writer" in held).toBe(false);

      const put = await owner.updateConfig({
        enforcement: allowlist(["core.note"], []),
      });
      expect(put.status, JSON.stringify(put.error)).toBe(200);
      expect((put.data as Config).types_without_writer).toEqual(["core.note"]);
    } finally {
      await clear();
    }
  });

  it("counts a grant through a wildcard, a claimed source and an import source", async () => {
    try {
      const wild = fresh("wild");
      await key(wild, { "core.*": "write", "core.task": "read" });
      expect(
        await writerless(["core.note", "core.task", "app.acme.thing"], [wild]),
      ).toEqual(["core.task", "app.acme.thing"]);

      const apps = fresh("apps");
      await key(apps, { "app.*": "write" });
      expect(await writerless(["core.note", "app.acme.thing"], [apps])).toEqual(
        ["core.note"],
      );

      const claimed = fresh("claimed");
      await key(
        fresh("claimer"),
        { "core.note": "write" },
        { sources: [claimed] },
      );
      expect(await writerless(["core.note"], [claimed])).toBeUndefined();

      // Any key that writes the type may name its import source.
      expect(
        await writerless(
          ["core.note", "core.bookmark"],
          ["import:core.note/old"],
        ),
      ).toEqual(["core.bookmark"]);
    } finally {
      await clear();
    }
  });

  it("judges a key by the allow-list its own override holds it to", async () => {
    try {
      const source = fresh("held");
      const held = await key(
        source,
        { "core.note": "write" },
        {
          enforcement_override: allowlist(["core.note"], [fresh("other")]),
        },
      );
      expect(await writerless(["core.note"], [source])).toEqual(["core.note"]);
      const refused = await held.client.createItem({
        type: "core.note",
        properties: { title: "held" },
      });
      expect(refused.status, JSON.stringify(refused.error)).toBe(403);
    } finally {
      await clear();
    }
  });

  it("names a type once its only writer is revoked", async () => {
    try {
      const source = fresh("revoked");
      const only = await key(source, { "core.note": "write" });
      // The witness: while the key stands, the type has a writer.
      expect(await writerless(["core.note"], [source])).toBeUndefined();
      expect((await owner.revokeKey(only.id)).status).toBe(200);
      expect(await writerless(["core.note"], [source])).toEqual(["core.note"]);
    } finally {
      await clear();
    }
  });

  it("names a type once its only writer has expired", async () => {
    try {
      const source = fresh("expired");
      const expires_at = new Date(
        Date.now() + server.clockOffsetMs + 3_600_000,
      ).toISOString();
      await key(source, { "core.note": "write" }, { expires_at });
      expect(await writerless(["core.note"], [source])).toBeUndefined();
      await server.advanceClock(7_200_000);
      expect(await writerless(["core.note"], [source])).toEqual(["core.note"]);
    } finally {
      await clear();
    }
  });

  it("judges the keys as they stand in the write, after a revoke queued ahead of it", async ({
    signal,
  }) => {
    const source = fresh("queued");
    const only = await key(source, { "core.note": "write" });
    expect(await writerless(["core.note"], [source])).toBeUndefined();
    await clear();
    await server.setFault("hold:bulk-page");
    // Holds the writer, so the revoke and the write queue behind it in order.
    const holding = owner.bulkItems({
      mode: "upsert",
      items: [{ type: "core.task", properties: { title: "held" } }],
    });
    let revoked;
    let written;
    try {
      try {
        await server.waitForHold("hold:bulk-page", signal);
        revoked = owner.revokeKey(only.id);
        await server.waitForQueuedWrite("key.revoke", signal);
        written = writerless(["core.note"], [source]);
        await server.waitForQueuedWrite("config.update", signal);
      } finally {
        await server.clearFault("hold:bulk-page");
      }
      expect((await holding).status).toBe(200);
      expect((await revoked).status).toBe(200);
      expect(await written).toEqual(["core.note"]);
    } finally {
      await clear();
    }
  });

  it("counts an app's grant, and not one the owner ended", async () => {
    try {
      const app = await approvedApp(server, ["core.note:write"]);
      const client = new MarfaClient({
        baseUrl: server.apiUrl,
        apiKey: app.token,
      });
      const made = await client.createItem({
        type: "core.note",
        properties: { title: "mine" },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      const source = made.data.item.source!;

      expect(await writerless(["core.note", "core.task"], [source])).toEqual([
        "core.task",
      ]);

      const grants = await fetch(`${server.apiUrl}/grants`, {
        headers: { Authorization: `Bearer ${server.managementKey}` },
      });
      const { data } = (await grants.json()) as {
        data: { id: string; client_id: string }[];
      };
      const grant = data.find((one) => one.client_id === app.clientId);
      const ended = await fetch(`${server.apiUrl}/grants/${grant!.id}`, {
        method: "DELETE",
        headers: { Authorization: `Bearer ${server.managementKey}` },
      });
      expect(ended.status).toBe(200);
      expect(await writerless(["core.note"], [source])).toEqual(["core.note"]);
    } finally {
      await clear();
    }
  });

  it("names each type a restored allow-list leaves without a writer, and none once a key may write it", async () => {
    try {
      await clear();
      const source = fresh("restored");
      const list = allowlist(["core.task", "core.note"], [source]);
      const unwritable = await restore(list);
      expect(unwritable.enforcement_added).toEqual(["source_allowlist"]);
      expect(unwritable.types_without_writer).toEqual([
        "core.task",
        "core.note",
      ]);
      expect((await read()).enforcement).toEqual(list);

      await clear();
      await key(source, { "core.note": "write", "core.task": "write" });
      const written = await restore(list);
      expect(written.enforcement_added).toEqual(["source_allowlist"]);
      expect("types_without_writer" in written).toBe(false);
    } finally {
      await clear();
    }
  });

  it("answers a restore that adds no allow-list with no types_without_writer", async () => {
    try {
      await clear();
      const list = allowlist(["core.note"], [fresh("unheld")]);
      // The witness: the same list, added, is answered with the type.
      expect((await restore(list)).types_without_writer).toEqual(["core.note"]);

      const kept = await restore(list);
      expect(kept.enforcement_skipped).toEqual(["source_allowlist"]);
      expect("types_without_writer" in kept).toBe(false);

      const other = await restore(strict("core.note"));
      expect(other.enforcement_added).toEqual(["strict_mode"]);
      expect("types_without_writer" in other).toBe(false);
    } finally {
      await clear();
    }
  });

  it("answers a write that removes the allow-list, or sets none, with no types_without_writer", async () => {
    try {
      // The witness: the same list, set, is answered with the type.
      expect(await writerless(["core.note"], [])).toEqual(["core.note"]);
      for (const body of [
        { enforcement: null },
        { enforcement: strict("core.note") },
        { enforcement: allowlist([], []) },
        { name: "Elsewhere" },
      ]) {
        const answer = await patch(body);
        expect("types_without_writer" in answer, JSON.stringify(body)).toBe(
          false,
        );
      }
      const put = await owner.updateConfig({});
      expect(put.status, JSON.stringify(put.error)).toBe(200);
      expect("types_without_writer" in (put.data as Config)).toBe(false);
    } finally {
      await clear();
    }
  });
});
