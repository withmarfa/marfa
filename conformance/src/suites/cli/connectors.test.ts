import { execFileSync } from "node:child_process";
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { cleanup, requireApiUrl, trackItem } from "../../utils/setup.js";
import { connectorFor } from "../../utils/registered-connector.js";
import { cliContext, unique } from "./harness.js";
import type { CliContext } from "./harness.js";

let c: CliContext;

beforeAll(async () => {
  c = await cliContext("connectors");
});

afterAll(async () => {
  await cleanup(c.ctx);
});

interface Connector {
  id: string;
  key_id: string;
  source: string;
  name: string;
  description: string | null;
  last_heartbeat_at: string | null;
  last_run: { outcome: string } | null;
  problems: Record<string, string>;
}

interface Kept {
  source: string;
  plugin: string | null;
  state: boolean;
  agreements: number;
  purged_links: number;
}

describe("connectors from the terminal", () => {
  it("registers, heartbeats, reports a run, and is removed by the operator", async () => {
    // A key of the connector's own, so the operator's refusal below is not a self-refusal.
    const name = unique("cli-connector");
    const made = await connectorFor(c.ctx, name, {
      register: { name, description: "reads a mailbox" },
    });
    const connector = c.cli.as(made.key);
    const registered = made.registration as unknown as Connector;
    expect(registered.name).toBe(name);
    expect(registered.description).toBe("reads a mailbox");
    expect(registered.key_id).toBe(made.keyId);
    expect(registered.last_heartbeat_at).toBeNull();
    expect(registered.last_run).toBeNull();
    expect(registered.problems).toEqual({});
    await connector.json([
      "connectors",
      "hold",
      registered.id,
      "--process",
      "problems-test",
    ]);
    await connector.json([
      "connectors",
      "state",
      "put",
      registered.id,
      "--process",
      "problems-test",
      "--body",
      "{}",
      "--problems",
      '{"feed":"Feed unavailable"}',
    ]);
    const withProblems = await c.operator.json<{ data: Connector[] }>([
      "connectors",
      "list",
    ]);
    expect(
      withProblems.data.find((row) => row.id === registered.id)?.problems,
    ).toEqual({ feed: "Feed unavailable" });

    const plain = await c.operator.run(["connectors", "list"]);
    expect(plain.code).toBe(0);
    const rowOf = (stdout: string) =>
      stdout.split("\n").find((line) => line.startsWith(registered.id));
    expect(rowOf(plain.stdout)).toContain("feed: Feed unavailable");
    await connector.json([
      "connectors",
      "state",
      "put",
      registered.id,
      "--process",
      "problems-test",
      "--body",
      "{}",
      "--problems",
      "{}",
    ]);
    const clearedPlain = await c.operator.run(["connectors", "list"]);
    expect(clearedPlain.code).toBe(0);
    const clearedRow = rowOf(clearedPlain.stdout);
    expect(clearedRow).toBeDefined();
    expect(clearedRow).not.toContain("Feed unavailable");
    const cleared = await c.operator.json<{ data: Connector[] }>([
      "connectors",
      "list",
    ]);
    expect(
      cleared.data.find((row) => row.id === registered.id)?.problems,
    ).toEqual({});

    const renamed = await made.register({ name: `${name}-renamed` });
    expect(renamed.id).toBe(registered.id);
    expect(renamed.name).toBe(`${name}-renamed`);

    const listed = await c.operator.json<{ data: Connector[] }>([
      "connectors",
      "list",
    ]);
    expect(listed.data.map((row) => row.id)).toContain(registered.id);
    const read = await connector.json<Connector>([
      "connectors",
      "get",
      registered.id,
    ]);
    expect(read.name).toBe(`${name}-renamed`);

    const unrelatedList = await c.cli.json<{ data: Connector[] }>([
      "connectors",
      "list",
    ]);
    expect(unrelatedList.data.map((row) => row.id)).not.toContain(
      registered.id,
    );
    for (const door of ["get", "runs"]) {
      const hidden = await c.cli.refused(["connectors", door, registered.id]);
      expect(hidden.envelope.error.code).toBe("not_found");
      expect(hidden.envelope.error.server?.status).toBe(404);
      expect(hidden.envelope.error.server?.code).toBe("connector_not_found");
    }

    const beat = await connector.json<{ last_heartbeat_at: string }>([
      "connectors",
      "heartbeat",
      registered.id,
    ]);
    expect(beat.last_heartbeat_at).toMatch(/^\d{4}-/);
    const notItsOwn = await c.operator.refused([
      "connectors",
      "heartbeat",
      registered.id,
    ]);
    expect(notItsOwn.code).toBe(1);
    expect(notItsOwn.envelope.error.server?.status).toBe(403);
    expect(notItsOwn.envelope.error.server?.code).toBe("forbidden");

    const run = await connector.json<{ id: string; outcome: string }>([
      "connectors",
      "report",
      registered.id,
      "--outcome",
      "failed",
      "--started-at",
      "2026-09-21T10:00:00Z",
      "--finished-at",
      "2026-09-21T10:01:00Z",
      "--error",
      "the mailbox refused",
    ]);
    expect(run.outcome).toBe("failed");
    const second = await connector.json<{ id: string; outcome: string }>([
      "connectors",
      "report",
      registered.id,
      "--outcome",
      "succeeded",
      "--started-at",
      "2026-09-21T11:00:00Z",
      "--finished-at",
      "2026-09-21T11:01:00Z",
      "--summary",
      "read the mailbox",
    ]);
    const runs = await c.operator.json<{
      data: Array<{ id: string; outcome: string; error: string | null }>;
    }>(["connectors", "runs", registered.id, "--limit", "5"]);
    expect(runs.data.map((row) => row.id)).toEqual([second.id, run.id]);
    expect(runs.data[1]?.error).toBe("the mailbox refused");
    const one = await connector.json<{ data: Array<{ id: string }> }>([
      "connectors",
      "runs",
      registered.id,
      "--limit",
      "1",
    ]);
    expect(one.data.map((row) => row.id)).toEqual([second.id]);
    const after = await c.operator.json<Connector>([
      "connectors",
      "get",
      registered.id,
    ]);
    expect(after.last_heartbeat_at).toBe(beat.last_heartbeat_at);
    expect(after.last_run?.outcome).toBe("succeeded");

    await c.operator.json(["connectors", "delete", registered.id]);
    const gone = await c.cli.refused(["connectors", "get", registered.id]);
    expect(gone.envelope.error.code).toBe("not_found");
    expect(gone.envelope.error.server?.code).toBe("connector_not_found");
  });

  it("makes an endpoint, reads what arrived at it a page at a time, marks it handled, and retires it", async () => {
    const own = await connectorFor(c.ctx, unique("cli-inbound"));
    const connector = c.cli.as(own.key);
    const registered = { id: own.id };

    const made = await connector.json<{
      id: string;
      path: string;
      url: string;
      duplicate_header: string | null;
    }>([
      "connectors",
      "endpoints",
      "create",
      registered.id,
      "--label",
      "sender",
      "--duplicate-header",
      "X-Delivery",
    ]);
    expect(made.duplicate_header).toBe("x-delivery");
    expect(made.url).toBe(`${c.apiUrl.replace(/\/$/, "")}${made.path}`);

    for (let i = 0; i < 2; i++) {
      const sent = await fetch(made.url, {
        method: "POST",
        headers: { "X-Delivery": "d-1" },
        body: "from the sender",
      });
      expect(sent.status).toBe(202);
    }

    interface Page {
      data: { id: string; duplicate_of: { id: string } | null }[];
      next_cursor: string | null;
    }
    const first = await connector.json<Page>([
      "connectors",
      "deliveries",
      "list",
      registered.id,
      "--limit",
      "1",
    ]);
    expect(first.data).toHaveLength(1);
    expect(first.next_cursor).not.toBeNull();
    const rest = await connector.json<Page>([
      "connectors",
      "deliveries",
      "list",
      registered.id,
      "--limit",
      "1",
      "--cursor",
      first.next_cursor ?? "",
    ]);
    const [original] = first.data;
    const [repeat] = rest.data;
    if (original === undefined || repeat === undefined) {
      throw new Error("the two deliveries were not both listed");
    }
    expect(repeat.duplicate_of?.id).toBe(original.id);

    const body = await connector.run([
      "connectors",
      "deliveries",
      "body",
      registered.id,
      original.id,
    ]);
    expect(body.code).toBe(0);
    expect(body.stdout).toBe("from the sender");

    const handled = await connector.json<{ data: { outcome: string }[] }>([
      "connectors",
      "deliveries",
      "handle",
      registered.id,
      original.id,
      repeat.id,
      "--outcome",
      "processed",
    ]);
    expect(handled.data.map((row) => row.outcome)).toEqual([
      "processed",
      "processed",
    ]);
    const waiting = await connector.json<Page>([
      "connectors",
      "deliveries",
      "list",
      registered.id,
    ]);
    expect(waiting.data).toEqual([]);
    const notItsOwn = await c.operator.refused([
      "connectors",
      "deliveries",
      "list",
      registered.id,
    ]);
    expect(notItsOwn.envelope.error.server?.status).toBe(403);

    const listed = await connector.json<{ data: { path: string }[] }>([
      "connectors",
      "endpoints",
      "list",
      registered.id,
    ]);
    expect(listed.data.map((row) => row.path)).toEqual([
      `/inbound/****${made.path.slice(-4)}`,
    ]);
    const retired = await c.operator.json<{ retired_at: string | null }>([
      "connectors",
      "endpoints",
      "retire",
      registered.id,
      made.id,
    ]);
    expect(retired.retired_at).not.toBeNull();
    expect(
      (await fetch(made.url, { method: "POST", body: "late" })).status,
    ).toBe(404);

    await c.operator.json(["connectors", "delete", registered.id]);
  });

  it("holds its registration, keeps its state and agreements, and the operator clears them", async () => {
    const own = await connectorFor(c.ctx, unique("cli-keeper"), {
      keyChanges: { type_permissions: { "core.note": "write" } },
    });
    const connector = c.cli.as(own.key);
    const registered = { id: own.id };

    const held = await connector.json<{ expires_at: string }>([
      "connectors",
      "hold",
      registered.id,
      "--process",
      "first",
    ]);
    expect(held.expires_at).toMatch(/^\d{4}-/);
    const taken = await connector.refused([
      "connectors",
      "hold",
      registered.id,
      "--process",
      "second",
    ]);
    expect(taken.envelope.error.server?.status).toBe(409);
    expect(taken.envelope.error.server?.code).toBe("connector_held");

    const state = await connector.json<{
      state: unknown;
      updated_at: string | null;
    }>([
      "connectors",
      "state",
      "put",
      registered.id,
      "--process",
      "first",
      "--body",
      '{"cursor":"c1"}',
    ]);
    expect(state.state).toEqual({ cursor: "c1" });
    expect(
      await connector.json(["connectors", "state", "get", registered.id]),
    ).toEqual(state);

    const note = await c.cli.json<{ item: { id: string } }>([
      "items",
      "create",
      "--type",
      "core.note",
      "--prop",
      "body=agreed from the terminal",
    ]);
    trackItem(c.ctx, note.item.id);
    const written = await connector.json<{
      written: number;
      cleared: number;
      skipped: string[];
    }>([
      "connectors",
      "agreements",
      "write",
      registered.id,
      "--process",
      "first",
      "--body",
      JSON.stringify({
        set: [
          { item_id: note.item.id, waiting: true, record: { etag: "tag-one" } },
        ],
      }),
    ]);
    expect(written).toEqual({ written: 1, cleared: 0, skipped: [] });
    const found = await connector.json<{ data: { item_id: string }[] }>([
      "connectors",
      "agreements",
      "lookup",
      registered.id,
      note.item.id,
    ]);
    expect(found.data.map((row) => row.item_id)).toEqual([note.item.id]);
    const waiting = await connector.json<{ data: { item_id: string }[] }>([
      "connectors",
      "agreements",
      "list",
      registered.id,
      "--waiting",
      "true",
      "--limit",
      "10",
    ]);
    expect(waiting.data.map((row) => row.item_id)).toEqual([note.item.id]);
    const plain = await connector.run([
      "connectors",
      "agreements",
      "list",
      registered.id,
    ]);
    expect(plain.code, plain.stderr).toBe(0);
    expect(plain.stdout.split("\n")[0]!.split(/ {2,}/)).toEqual([
      "item",
      "waiting",
      "updated",
    ]);
    expect(plain.stdout).toContain(note.item.id);
    expect(plain.stdout).not.toContain("tag-one");

    const gone = await c.cli.json<{ item: { id: string } }>([
      "items",
      "create",
      "--type",
      "core.note",
      "--prop",
      "body=purged from the terminal",
    ]);
    const linked = { item_id: gone.item.id, link: "record-1" };
    await connector.json([
      "connectors",
      "agreements",
      "write",
      registered.id,
      "--process",
      "first",
      "--body",
      JSON.stringify({ set: [{ ...linked, waiting: false, record: {} }] }),
    ]);
    await c.cli.json(["items", "trash", gone.item.id]);
    await c.cli.json(["items", "purge", gone.item.id]);
    const purged = await connector.json<{ data: Record<string, unknown>[] }>([
      "connectors",
      "agreements",
      "purged",
      registered.id,
      "--all",
    ]);
    expect(purged.data).toEqual([
      { ...linked, purged_at: expect.any(String), restored_at: null },
    ]);

    await connector.json([
      "connectors",
      "release",
      registered.id,
      "--process",
      "first",
    ]);
    await connector.json([
      "connectors",
      "hold",
      registered.id,
      "--process",
      "second",
    ]);

    const notItsOwn = await c.operator.refused([
      "connectors",
      "state",
      "get",
      registered.id,
    ]);
    expect(notItsOwn.envelope.error.server?.status).toBe(403);
    await c.operator.json(["connectors", "state", "delete", registered.id]);
    expect(
      await connector.json(["connectors", "state", "get", registered.id]),
    ).toEqual({
      state: {},
      problems: {},
      updated_at: null,
      restored_at: null,
      restored_event_id: null,
    });
    const none = await connector.json<{ data: unknown[] }>([
      "connectors",
      "agreements",
      "lookup",
      registered.id,
      note.item.id,
    ]);
    expect(none.data).toEqual([]);

    await c.operator.json(["connectors", "delete", registered.id]);
  });

  it("names the command that clears what a removed plugin's connector left, shows what goes, and deletes it only on a yes or with --yes", async () => {
    // A space, so the command printed has to quote the source.
    const source = `${unique("cli left")} here`;
    const left = async () => {
      const own = await connectorFor(c.ctx, unique("cli-left"), { source });
      const connector = c.cli.as(own.key);
      const held = [own.id, "--process", "first"];
      await connector.json(["connectors", "hold", ...held]);
      await connector.json([
        "connectors",
        "state",
        "put",
        ...held,
        "--body",
        '{"cursor":"c1"}',
      ]);
      const removed = await c.operator.run(["plugins", "remove", own.plugin]);
      expect(removed.code, removed.stderr).toBe(0);
      return { removed: removed.stdout, plugin: own.plugin };
    };
    const kept = async () => {
      const { data } = await c.operator.json<{ data: Kept[] }>([
        "connectors",
        "kept",
        "list",
      ]);
      return data.find((row) => row.source === source);
    };
    const row: Kept = {
      source,
      plugin: null,
      state: true,
      agreements: 0,
      purged_links: 0,
    };

    expect((await left()).removed).toContain(
      `source ${source} keeps a state document, for the plugin installed again; to delete that: marfa connectors kept clear '${source}'`,
    );
    expect(await kept()).toEqual(row);
    const plain = await c.operator.run(["connectors", "kept", "list"]);
    expect(plain.stdout.split("\n")[0]!.split(/ {2,}/)).toEqual([
      "source",
      "plugin",
      "state",
      "agreements",
      "purged links",
    ]);
    expect(plain.stdout).toContain(source);

    const clear = ["connectors", "kept", "clear", source];
    const unasked = await c.operator.run(clear);
    expect(unasked.code).toBe(2);
    expect(unasked.stdout).toContain(`source ${source} keeps a state document`);
    expect(unasked.stderr).toContain("add --yes");
    expect(unasked.stdout).toContain(
      "Its items stay and count as your own, unless another connector claims this source. A connector that you let sync your own items can then send, change and delete them.",
    );
    expect((await c.operator.refused(clear)).code).toBe(2);
    const declined = await c.operator.runAtTerminal(clear, "n");
    expect(declined.code).not.toBe(0);
    expect(declined.stdout).toContain("count as your own");
    expect(declined.stdout).toContain("nothing deleted");
    expect(await kept()).toEqual(row);

    const agreed = await c.operator.runAtTerminal(clear, "y");
    expect(agreed.code, agreed.stdout).toBe(0);
    expect(agreed.stdout).toContain(
      `deleted a state document of source ${source}; its items stay`,
    );
    expect(await kept()).toBeUndefined();

    await left();
    expect(await c.operator.json<Kept>([...clear, "--yes"])).toEqual(row);
    const again = await c.operator.refused([...clear, "--yes"]);
    expect(again.envelope.error.server?.code).toBe("source_not_found");
  });

  it("prints a command that clears the same source on the same server, whatever its code holds", async () => {
    const url = requireApiUrl();
    for (const source of [
      `-${unique("cli-dash")}`,
      `${unique("cli")} it's $HOME`,
    ]) {
      const own = await connectorFor(c.ctx, unique("cli-odd"), { source });
      await own.client.takeConnectorHold(own.id, "first");
      await own.client.replaceConnectorState(own.id, {
        process: "first",
        state: { cursor: "c1" },
      });
      const removed = await c.operator.run([
        "--url",
        url,
        "plugins",
        "remove",
        own.plugin,
      ]);
      expect(removed.code, removed.stderr).toBe(0);
      const command = removed.stdout.split("to delete that: marfa ")[1]!.trim();
      const read = execFileSync(
        "/bin/sh",
        ["-c", `printf '%s\\n' ${command}`],
        { encoding: "utf8" },
      );
      const words = read.trimEnd().split("\n");
      expect(words.slice(0, 2)).toEqual(["--url", url]);
      const cleared = await c.operator.runAtTerminal(words, "y");
      expect(cleared.code, cleared.stdout).toBe(0);
      expect(cleared.stdout).toContain(
        `deleted a state document of source ${source}`,
      );
    }
  });

  it("says that an installed plugin's connector needs what its source keeps, before it clears it", async () => {
    const source = unique("cli-installed");
    const own = await connectorFor(c.ctx, unique("cli-before"), { source });
    await own.client.takeConnectorHold(own.id, "first");
    await own.client.replaceConnectorState(own.id, {
      process: "first",
      state: { cursor: "c1" },
    });
    await c.operator.json(["plugins", "remove", own.plugin]);
    const next = await connectorFor(c.ctx, unique("cli-after"), {
      source,
      register: false,
    });
    const declined = await c.operator.runAtTerminal(
      ["connectors", "kept", "clear", source],
      "n",
    );
    expect(declined.stdout).toContain(
      `Plugin ${next.plugin} is installed, and its connector needs this when it next runs.`,
    );
    expect(declined.stdout).toContain(
      "it may send or bring in everything again, with older values if this came from a restored backup",
    );
    expect(declined.stdout).not.toContain("count as your own");
  });

  it("exits 2 where it cannot ask, for a source that keeps nothing and for one with a registration, which it points to the command that clears it", async () => {
    const own = await connectorFor(c.ctx, unique("cli-registered"));
    for (const [source, says] of [
      [unique("cli-nothing"), "shows no source"],
      [own.source, `marfa connectors state delete ${own.id}`],
    ] as const) {
      const clear = ["connectors", "kept", "clear", source];
      const piped = await c.operator.run(clear);
      expect(piped.code, piped.stderr).toBe(2);
      expect(piped.stderr).toContain(says);
      const json = await c.operator.refused(clear);
      expect(json.code).toBe(2);
      expect(json.envelope.error.message).toContain(says);
      const asked = await c.operator.runAtTerminal(clear, "y");
      expect(asked.code).toBe(1);
      expect(asked.stdout).toContain(says);
    }
    const sent = await c.operator.run([
      "connectors",
      "kept",
      "clear",
      own.source,
      "--yes",
    ]);
    expect(sent.code).toBe(1);
    expect(sent.stderr).toContain(`marfa connectors state delete ${own.id}`);
  });
});
