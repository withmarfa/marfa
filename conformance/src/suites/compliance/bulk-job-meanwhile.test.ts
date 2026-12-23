import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type {
  BulkActionJob,
  TypeMoveDryRun,
  TypeSetting,
} from "../../client/types.js";
import { HOLD, queue } from "../../utils/bulk-jobs.js";
import { callTool, connectMcp, toolResult } from "../../utils/mcp.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";

let server: FreshServer;
let operator: MarfaClient;
let working: MarfaClient;

const queued: string[] = [];
let counter = 0;
const fresh = (what: string): string => `${what}-${String((counter += 1))}`;

beforeAll(async () => {
  server = await bootFreshServer("bulk-job-meanwhile");
  operator = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.managementKey,
  });
  working = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterEach(async ({ signal }) => {
  await server.clearFault();
  for (const id of queued.splice(0)) {
    await operator.bulkActionCancel(id);
    await operator.pollBulkActionToTerminal(id, signal);
  }
}, 120_000);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

async function dealTypes(): Promise<{
  deal: string;
  contract: string;
  other: string;
}> {
  const ns = fresh("move").replace("-", "");
  const types = {
    deal: `${ns}.deal`,
    contract: `${ns}.contract`,
    other: `${ns}.other`,
  };
  for (const id of Object.values(types)) {
    const r = await working.registerType({
      id,
      fields: { name: { type: "string" } },
    } as never);
    expect(r.ok, JSON.stringify(r.error)).toBe(true);
  }
  return types;
}

describe("an item changed after its job selected it", () => {
  async function editedWhileHeld(
    make: (tag: string) => Promise<[string, string]>,
    job: (tag: string, ids: [string, string]) => Promise<string>,
    edit: (id: string) => Promise<void>,
    signal: AbortSignal,
  ): Promise<{ tag: string; ids: [string, string]; ended: BulkActionJob }> {
    const tag = fresh("edited");
    const ids = await make(tag);
    await server.setFault(HOLD.claimed);
    const id = await job(tag, ids);
    queued.push(id);
    await server.waitForHold(HOLD.claimed, signal);
    await edit(ids[0]);
    await server.clearFault();
    const ended = await working.pollBulkActionToTerminal(id, signal);
    expect(ended.status, ended.error).toBe("completed");
    return { tag, ids, ended };
  }

  async function notes(
    tag: string,
    state?: "trashed" | "archived",
  ): Promise<[string, string]> {
    const made: string[] = [];
    for (const title of ["first", "second"]) {
      const r = await working.createItem({
        type: "core.note",
        properties: { title, body: tag },
        tags: [tag],
        ...(state && { state }),
      });
      expect(r.ok, JSON.stringify(r.error)).toBe(true);
      made.push(r.data.item.id);
    }
    return made as [string, string];
  }

  async function retitle(id: string): Promise<void> {
    const read = await working.getItem(id);
    expect(read.ok, JSON.stringify(read.error)).toBe(true);
    const r = await working.updateItem(id, {
      properties: { title: "the person's" },
      version: read.data.item.version,
    });
    expect(r.ok, JSON.stringify(r.error)).toBe(true);
  }

  async function itemOf(id: string) {
    const read = await working.getItem(id);
    expect(read.ok, JSON.stringify(read.error)).toBe(true);
    return read.data;
  }

  async function binned(tag: string, id: string) {
    const listed = await working.listItems({
      state: "trashed",
      tags: [tag],
      limit: 100,
    });
    expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
    return listed.data.data.find((item) => item.id === id);
  }

  /** The witness: the item the person left alone took the job's write, so the job did write. */
  function reportsOnlyTheEdited(
    ended: BulkActionJob,
    edited: string,
    code: string,
  ): void {
    expect(ended.result).toMatchObject({ succeeded: 1, errored: 1 });
    expect(ended.result?.errors).toHaveLength(1);
    expect(ended.result?.errors?.[0]).toMatchObject({ id: edited, code });
  }

  it("leaves an item updated after it was selected and reports it with the code its own update answers (update_properties)", async ({
    signal,
  }) => {
    const { ids, ended } = await editedWhileHeld(
      (tag) => notes(tag),
      (tag) =>
        queue(working, {
          action: "update_properties",
          patch: { title: "the job's" },
          filter: { tags: [tag] },
        }),
      retitle,
      signal,
    );
    reportsOnlyTheEdited(ended, ids[0], "version_conflict");
    expect((await itemOf(ids[0])).item.properties.title).toBe("the person's");
    expect((await itemOf(ids[1])).item.properties.title).toBe("the job's");
  });

  it("leaves an item edited after it was selected and reports it with the code its own tag change answers (update_tags)", async ({
    signal,
  }) => {
    const { ids, ended } = await editedWhileHeld(
      (tag) => notes(tag),
      (tag) =>
        queue(working, {
          action: "update_tags",
          add: [`${tag}-marked`],
          filter: { tags: [tag] },
        }),
      retitle,
      signal,
    );
    reportsOnlyTheEdited(ended, ids[0], "version_conflict");
    const [edited, left] = [await itemOf(ids[0]), await itemOf(ids[1])];
    expect(edited.item.properties.title).toBe("the person's");
    expect(edited.metadata.tags.some((t) => t.endsWith("-marked"))).toBe(false);
    expect(left.metadata.tags.some((t) => t.endsWith("-marked"))).toBe(true);
  });

  it("leaves an item edited after it was selected and reports it with the code its own purge answers (purge)", async ({
    signal,
  }) => {
    const { tag, ids, ended } = await editedWhileHeld(
      (tag) => notes(tag, "trashed"),
      (tag) =>
        queue(working, {
          action: "purge",
          confirm: "PURGE",
          filter: { tags: [tag], state: "trashed" },
        }),
      async (id) => {
        expect((await working.transitionItem(id, "active")).ok).toBe(true);
        await retitle(id);
        expect((await working.transitionItem(id, "trashed")).ok).toBe(true);
      },
      signal,
    );
    reportsOnlyTheEdited(ended, ids[0], "version_conflict");
    const kept = await binned(tag, ids[0]);
    expect(kept?.properties.title).toBe("the person's");
    expect(await binned(tag, ids[1])).toBeUndefined();
  });

  it("leaves an item moved out of its state after it was selected, and reports it invalid_transition (transition)", async ({
    signal,
  }) => {
    const { tag, ids, ended } = await editedWhileHeld(
      (tag) => notes(tag, "archived"),
      (tag) =>
        queue(working, {
          action: "transition",
          state: "active",
          filter: { tags: [tag], state: "archived" },
        }),
      async (id) => {
        expect((await working.transitionItem(id, "trashed")).ok).toBe(true);
      },
      signal,
    );
    reportsOnlyTheEdited(ended, ids[0], "invalid_transition");
    expect(await binned(tag, ids[0])).toBeDefined();
    expect((await itemOf(ids[1])).item.state).toBe("active");
  });

  it("leaves an item moved to a third type after it was selected, and reports it with the code its own move answers (type move)", async ({
    signal,
  }) => {
    const types = await dealTypes();
    const { ids, ended } = await editedWhileHeld(
      async () => {
        const made: string[] = [];
        for (const name of ["first", "second"]) {
          const r = await working.createItem({
            type: types.deal,
            properties: { name },
          });
          expect(r.ok, JSON.stringify(r.error)).toBe(true);
          made.push(r.data.item.id);
        }
        return made as [string, string];
      },
      async () => {
        const moved = await working.moveType(types.deal, {
          to: types.contract,
        });
        expect(moved.status, JSON.stringify(moved.error)).toBe(202);
        return (moved.data as BulkActionJob).id;
      },
      async (id) => {
        const read = await itemOf(id);
        const r = await working.updateItem(id, {
          type: types.other,
          retype: true,
          version: read.item.version,
        });
        expect(r.ok, JSON.stringify(r.error)).toBe(true);
      },
      signal,
    );
    reportsOnlyTheEdited(ended, ids[0], "version_conflict");
    expect((await itemOf(ids[0])).item.type).toBe(types.other);
    expect((await itemOf(ids[1])).item.type).toBe(types.contract);
  });
});

describe("a type move held before its last step", () => {
  it("rewrites no setting, and says why, when the type it moves to is gone by then", async ({
    signal,
  }) => {
    const types = await dealTypes();
    const made = await working.createItem({
      type: types.deal,
      properties: { name: "deal" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    const shown = await working.createView({
      title: "Deals",
      query: { types: [types.deal] },
    });
    expect(shown.status, JSON.stringify(shown.error)).toBe(201);

    await server.setFault(HOLD.finishing);
    const moved = await working.moveType(types.deal, { to: types.contract });
    expect(moved.status, JSON.stringify(moved.error)).toBe(202);
    const id = (moved.data as BulkActionJob).id;
    queued.push(id);
    await server.waitForHold(HOLD.finishing, signal);
    const gone = await working.deleteType(types.contract, true);
    expect(gone.ok, JSON.stringify(gone.error)).toBe(true);
    await server.clearFault();

    const ended = await working.pollBulkActionToTerminal(id, signal);
    expect(ended.status, ended.error).toBe("completed");
    // The witness that the move reached its last step with nothing left to keep it from rewriting.
    expect(ended.result).toMatchObject({
      succeeded: 1,
      remaining: 0,
      remaining_hidden: false,
      settings_rewritten: false,
      settings_error: { code: "unknown_type" },
    });
    const view = await working.getItem(shown.data.item.id);
    expect(view.ok, JSON.stringify(view.error)).toBe(true);
    expect(view.data.item.properties.query).toEqual({ types: [types.deal] });
  });

  it("rewrites none of the settings, and says why, when one of them would be refused by then", async ({
    signal,
  }) => {
    const types = await dealTypes();
    const made = await working.createItem({
      type: types.deal,
      properties: { name: "deal" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    const linked = `${types.deal.split(".")[0]}.linked`;
    const registered = await working.registerEdgeType({
      id: linked,
      cardinality: "many-to-many",
    });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    // Settings are rewritten in the order they were made, so the valid view
    // is rewritten before the grouped one refuses.
    const valid = await working.createView({
      title: "Deals",
      query: { types: [types.deal] },
    });
    expect(valid.status, JSON.stringify(valid.error)).toBe(201);
    const grouped = await working.createView({
      title: "Deals by link",
      query: { types: [types.deal] },
      group: { by: `edge[${linked}]` },
    });
    expect(grouped.status, JSON.stringify(grouped.error)).toBe(201);
    const hook = await working.createWebhook({
      url: "http://127.0.0.1:9/hook",
      events: ["item.updated"],
      type_filter: types.deal,
    });
    expect(hook.status, JSON.stringify(hook.error)).toBe(201);

    await server.setFault(HOLD.finishing);
    const moved = await working.moveType(types.deal, { to: types.contract });
    expect(moved.status, JSON.stringify(moved.error)).toBe(202);
    const id = (moved.data as BulkActionJob).id;
    queued.push(id);
    await server.waitForHold(HOLD.finishing, signal);
    const gone = await working.deleteEdgeType(linked);
    expect(gone.ok, JSON.stringify(gone.error)).toBe(true);
    await server.clearFault();

    const ended = await working.pollBulkActionToTerminal(id, signal);
    expect(ended.status, ended.error).toBe("completed");
    // The witness that the move reached its last step with every item moved and `to` registered.
    expect(ended.result).toMatchObject({
      succeeded: 1,
      remaining: 0,
      remaining_hidden: false,
      settings_rewritten: false,
      settings_error: { code: "validation_error" },
    });
    for (const view of [valid, grouped]) {
      const read = await working.getItem(view.data.item.id);
      expect(read.ok, JSON.stringify(read.error)).toBe(true);
      expect(read.data.item.properties.query).toEqual({ types: [types.deal] });
    }
    const kept = await working.getWebhook(hook.data.id);
    expect(kept.ok, JSON.stringify(kept.error)).toBe(true);
    expect(kept.data.type_filter).toBe(types.deal);
    expect((await working.deleteWebhook(hook.data.id)).ok).toBe(true);
  });

  it("rewrites none of the settings, and says why, when a view or folder comes to name the type in a way a move can't rewrite", async ({
    signal,
  }) => {
    async function movedPastAFilter(edited: boolean) {
      const types = await dealTypes();
      const made = await working.createItem({
        type: types.deal,
        properties: { name: "deal" },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const kept = await working.createView({
        title: fresh("kept"),
        query: { types: [types.deal] },
      });
      expect(kept.status, JSON.stringify(kept.error)).toBe(201);
      const view = await working.createView({
        title: fresh("view"),
        query: { filter: `type eq "${types.deal}"` },
      });
      expect(view.status, JSON.stringify(view.error)).toBe(201);
      const folder = await working.createFolder({
        title: fresh("folder"),
        query: { filter: `type eq "${types.deal}"` },
      });
      expect(folder.status, JSON.stringify(folder.error)).toBe(201);

      await server.setFault(HOLD.finishing);
      const moved = await working.moveType(types.deal, { to: types.contract });
      expect(moved.status, JSON.stringify(moved.error)).toBe(202);
      const id = (moved.data as BulkActionJob).id;
      queued.push(id);
      await server.waitForHold(HOLD.finishing, signal);
      const filter = `type starts_with "${types.deal.slice(0, -1)}"`;
      if (edited) {
        const viewRead = await working.getItem(view.data.item.id);
        const viewEdit = await working.updateView(view.data.item.id, {
          query: { filter },
          version: viewRead.data.item.version,
        });
        expect(viewEdit.ok, JSON.stringify(viewEdit.error)).toBe(true);
        const folderRead = await working.getItem(folder.data.item.id);
        const folderEdit = await working.updateFolder(folder.data.item.id, {
          query: { filter },
          version: folderRead.data.item.version,
        });
        expect(folderEdit.ok, JSON.stringify(folderEdit.error)).toBe(true);
      }
      await server.clearFault();
      const ended = await working.pollBulkActionToTerminal(id, signal);
      expect(ended.status, ended.error).toBe("completed");
      return { types, kept, view, folder, filter, ended };
    }

    const held = await movedPastAFilter(true);
    expect(held.ended.result).toMatchObject({
      succeeded: 1,
      remaining: 0,
      remaining_hidden: false,
      settings_rewritten: false,
      settings_error: { code: "type_move_blocked" },
    });
    const answered = held.ended.result?.settings_error;
    const blocked = (answered?.details?.settings ?? []) as {
      id: string;
      reason: string;
    }[];
    expect(blocked.map((one) => `${one.id} ${one.reason}`).sort()).toEqual(
      [
        `${held.view.data.item.id} filter_term`,
        `${held.folder.data.item.id} filter_term`,
      ].sort(),
    );
    const left = await working.getItem(held.kept.data.item.id);
    expect(left.data.item.properties.query).toEqual({
      types: [held.types.deal],
    });
    for (const one of [held.view, held.folder]) {
      const stopped = await working.getItem(one.data.item.id);
      expect(stopped.data.item.properties.query).toEqual({
        filter: held.filter,
      });
    }
    const asked = await working.moveType(held.types.deal, {
      to: held.types.contract,
    });
    expect(asked.status, JSON.stringify(asked.error)).toBe(409);
    expect({
      code: answered?.code,
      message: answered?.message,
      details: answered?.details,
    }).toEqual({
      code: asked.error?.error.code,
      message: asked.error?.error.message,
      details: asked.error?.error.details,
    });

    // The witness: the same move with no edit while it ran rewrites all three.
    const plain = await movedPastAFilter(false);
    expect(plain.ended.result).toMatchObject({ settings_rewritten: true });
    expect(plain.ended.result).not.toHaveProperty("settings_error");
    const rewritten = await working.getItem(plain.kept.data.item.id);
    expect(rewritten.data.item.properties.query).toEqual({
      types: [plain.types.contract],
    });
    for (const one of [plain.view, plain.folder]) {
      const moved = await working.getItem(one.data.item.id);
      expect(moved.data.item.properties.query).toEqual({
        filter: `type eq "${plain.types.contract}"`,
      });
    }
  });
});

describe("a type move that names the dry run it was agreed from", () => {
  async function setting(
    kind: "view" | "folder",
    query: Record<string, unknown>,
  ): Promise<string> {
    const body = { title: fresh("setting"), query };
    const r =
      kind === "view"
        ? await working.createView(body)
        : await working.createFolder(body);
    expect(r.status, JSON.stringify(r.error)).toBe(201);
    return r.data.item.id;
  }

  async function hookOn(type: string): Promise<string> {
    const r = await working.createWebhook({
      url: "http://127.0.0.1:9/hook",
      events: ["item.updated"],
      type_filter: type,
    });
    expect(r.status, JSON.stringify(r.error)).toBe(201);
    return r.data.id;
  }

  async function settingsOf(id: string): Promise<Record<string, unknown>> {
    const r = await working.getItem(id);
    expect(r.ok, JSON.stringify(r.error)).toBe(true);
    return r.data.item.properties;
  }

  async function filterOf(hook: string): Promise<string | null | undefined> {
    const r = await working.getWebhook(hook);
    expect(r.ok, JSON.stringify(r.error)).toBe(true);
    return r.data.type_filter;
  }

  async function oneDeal() {
    const types = await dealTypes();
    const made = await working.createItem({
      type: types.deal,
      properties: { name: "deal" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    return types;
  }

  async function confirmOf(from: string, to: string): Promise<string> {
    const dry = await working.moveType(from, { to, dry_run: true });
    expect(dry.status, JSON.stringify(dry.error)).toBe(200);
    return (dry.data as TypeMoveDryRun).confirm;
  }

  async function start(
    from: string,
    to: string,
    confirm?: string,
  ): Promise<string> {
    const moved = await working.moveType(from, { to, confirm });
    expect(moved.status, JSON.stringify(moved.error)).toBe(202);
    const id = (moved.data as BulkActionJob).id;
    queued.push(id);
    return id;
  }

  const named = (settings: TypeSetting[] | undefined): string[] =>
    (settings ?? []).map((one) => `${String(one.id)} ${one.field}`).sort();

  function mcpMoves(schema: Awaited<ReturnType<typeof connectMcp>>) {
    return {
      previewOf: async (from: string, to: string) =>
        toolResult(await callTool(schema, "marfa_move_items", { from, to })),
      startedBy: async (
        from: string,
        to: string,
        confirm: unknown,
      ): Promise<string> => {
        const started = toolResult(
          await callTool(schema, "marfa_move_items", { from, to, confirm }),
        );
        const id = (started.job as { id: string }).id;
        queued.push(id);
        return id;
      },
    };
  }

  it("rewrites only the settings its dry run listed, and answers each one made while it ran", async ({
    signal,
  }) => {
    const types = await oneDeal();
    const shown = await setting("view", { types: [types.deal] });
    const folder = await setting("folder", { types: [types.deal] });
    const hook = await hookOn(types.deal);
    const confirm = await confirmOf(types.deal, types.contract);

    await server.setFault(HOLD.finishing);
    const id = await start(types.deal, types.contract, confirm);
    await server.waitForHold(HOLD.finishing, signal);
    const lateView = await setting("view", { types: [types.deal] });
    const lateHook = await hookOn(types.deal);
    // A term no move can rewrite, which would stop every setting if it were listed.
    const blocking = await setting("view", {
      filter: `type starts_with "${types.deal.slice(0, -1)}"`,
    });
    const read = await working.getItem(folder);
    const placed = await working.updateFolder(folder, {
      first_placement: { [types.deal]: "Deals" },
      version: read.data.item.version,
    });
    expect(placed.ok, JSON.stringify(placed.error)).toBe(true);
    await server.clearFault();

    const ended = await working.pollBulkActionToTerminal(id, signal);
    expect(ended.status, ended.error).toBe("completed");
    expect(ended.result).toMatchObject({
      succeeded: 1,
      remaining: 0,
      settings_rewritten: true,
    });
    expect(named(ended.result?.settings)).toEqual(
      [
        `${shown} query.types`,
        `${folder} query.types`,
        `${hook} type_filter`,
      ].sort(),
    );
    expect(named(ended.result?.settings_left)).toEqual(
      [
        `${lateView} query.types`,
        `${lateHook} type_filter`,
        `${blocking} query.filter`,
        `${folder} first_placement`,
      ].sort(),
    );
    expect((await settingsOf(shown)).query).toEqual({
      types: [types.contract],
    });
    expect(await settingsOf(folder)).toMatchObject({
      query: { types: [types.contract] },
      first_placement: { [types.deal]: "Deals" },
    });
    expect(await filterOf(hook)).toBe(types.contract);
    expect((await settingsOf(lateView)).query).toEqual({
      types: [types.deal],
    });
    expect(await filterOf(lateHook)).toBe(types.deal);

    // The witness: a move that names no `confirm` rewrites a setting made while it runs.
    const plain = await oneDeal();
    await server.setFault(HOLD.finishing);
    const unconfirmed = await start(plain.deal, plain.contract);
    await server.waitForHold(HOLD.finishing, signal);
    const met = await setting("view", { types: [plain.deal] });
    await server.clearFault();
    const done = await working.pollBulkActionToTerminal(unconfirmed, signal);
    expect(done.status, done.error).toBe("completed");
    expect(done.result).not.toHaveProperty("settings_left");
    expect((await settingsOf(met)).query).toEqual({ types: [plain.contract] });
  });

  it("rewrites only the settings a marfa_move_items preview listed, and answers each one made while it ran", async ({
    signal,
  }) => {
    const schema = await connectMcp(
      server.apiUrl,
      server.workingKey,
      "2026-07-28",
      "/mcp/schema",
    );
    try {
      const { previewOf, startedBy } = mcpMoves(schema);

      const types = await oneDeal();
      const shown = await setting("view", { types: [types.deal] });
      const hook = await hookOn(types.deal);
      const preview = await previewOf(types.deal, types.contract);
      expect(named(preview.settings as TypeSetting[])).toEqual(
        [`${shown} query.types`, `${hook} type_filter`].sort(),
      );

      await server.setFault(HOLD.finishing);
      const id = await startedBy(types.deal, types.contract, preview.confirm);
      await server.waitForHold(HOLD.finishing, signal);
      const lateView = await setting("view", { types: [types.deal] });
      const lateHook = await hookOn(types.deal);
      // A term no move can rewrite, which would stop every setting if it were listed.
      const blocking = await setting("view", {
        filter: `type starts_with "${types.deal.slice(0, -1)}"`,
      });
      await server.clearFault();

      const ended = await working.pollBulkActionToTerminal(id, signal);
      expect(ended.status, ended.error).toBe("completed");
      expect(ended.result).toMatchObject({
        succeeded: 1,
        settings_rewritten: true,
      });
      const told = toolResult(
        await callTool(schema, "marfa_move_items", { job_id: id }),
      );
      const result = (told.job as { result: Record<string, unknown> }).result;
      expect(named(result.settings as TypeSetting[])).toEqual(
        [`${shown} query.types`, `${hook} type_filter`].sort(),
      );
      expect(named(result.settings_left as TypeSetting[])).toEqual(
        [
          `${lateView} query.types`,
          `${lateHook} type_filter`,
          `${blocking} query.filter`,
        ].sort(),
      );
      expect((await settingsOf(shown)).query).toEqual({
        types: [types.contract],
      });
      expect(await filterOf(hook)).toBe(types.contract);
      expect((await settingsOf(lateView)).query).toEqual({
        types: [types.deal],
      });
      expect(await filterOf(lateHook)).toBe(types.deal);

      // The witness: with no setting made while it ran, every listed setting is rewritten and none is left.
      const calm = await oneDeal();
      const calmView = await setting("view", { types: [calm.deal] });
      const calmPreview = await previewOf(calm.deal, calm.contract);
      await server.setFault(HOLD.finishing);
      const calmId = await startedBy(
        calm.deal,
        calm.contract,
        calmPreview.confirm,
      );
      await server.waitForHold(HOLD.finishing, signal);
      await server.clearFault();
      const calmEnded = await working.pollBulkActionToTerminal(calmId, signal);
      expect(calmEnded.status, calmEnded.error).toBe("completed");
      expect(calmEnded.result).toMatchObject({
        settings_rewritten: true,
        settings_left: [],
      });
      expect((await settingsOf(calmView)).query).toEqual({
        types: [calm.contract],
      });
    } finally {
      await schema.close();
    }
  });

  const refusedOf = (settings: TypeSetting[] | undefined) =>
    (settings ?? []).filter((one) => one.error !== undefined);

  it("leaves a listed folder it can't rewrite, says why, and rewrites the other listed settings", async ({
    signal,
  }) => {
    // The folder gains a default of the old type while the move is held,
    // which the folder refuses beside a query naming only the new one.
    async function movedPastADefault(confirmed: boolean) {
      const types = await oneDeal();
      const view = await setting("view", { types: [types.deal] });
      const folder = await setting("folder", { types: [types.deal] });
      const hook = await hookOn(types.deal);
      const confirm = confirmed
        ? await confirmOf(types.deal, types.contract)
        : undefined;
      await server.setFault(HOLD.finishing);
      const id = await start(types.deal, types.contract, confirm);
      await server.waitForHold(HOLD.finishing, signal);
      const read = await working.getItem(folder);
      const changed = await working.updateFolder(folder, {
        defaults: { type: types.deal },
        version: read.data.item.version,
      });
      expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
      await server.clearFault();
      const ended = await working.pollBulkActionToTerminal(id, signal);
      expect(ended.status, ended.error).toBe("completed");
      return { types, view, folder, hook, ended };
    }

    const held = await movedPastADefault(true);
    expect(held.ended.result).toMatchObject({
      succeeded: 1,
      remaining: 0,
      settings_rewritten: true,
    });
    expect(held.ended.result).not.toHaveProperty("settings_error");
    expect(named(held.ended.result?.settings)).toEqual(
      [`${held.view} query.types`, `${held.hook} type_filter`].sort(),
    );
    expect(named(held.ended.result?.settings_left)).toEqual(
      [`${held.folder} defaults.type`, `${held.folder} query.types`].sort(),
    );
    const refused = refusedOf(held.ended.result?.settings_left);
    expect(named(refused)).toEqual([`${held.folder} query.types`]);
    expect(refused[0]?.error).toMatchObject({
      code: "validation_error",
      details: { errors: [{ path: "/defaults/type" }] },
    });
    expect((await settingsOf(held.view)).query).toEqual({
      types: [held.types.contract],
    });
    expect(await filterOf(held.hook)).toBe(held.types.contract);
    expect(await settingsOf(held.folder)).toMatchObject({
      query: { types: [held.types.deal] },
      defaults: { type: held.types.deal },
    });

    // The witness: with no `confirm` the default moves with the query, so
    // the same change refuses nothing.
    const plain = await movedPastADefault(false);
    expect(plain.ended.result).toMatchObject({ settings_rewritten: true });
    expect(await settingsOf(plain.folder)).toMatchObject({
      query: { types: [plain.types.contract] },
      defaults: { type: plain.types.contract },
    });
  });

  it("leaves a listed folder a marfa_move_items move can't rewrite, says why, and rewrites the other listed settings", async ({
    signal,
  }) => {
    const schema = await connectMcp(
      server.apiUrl,
      server.workingKey,
      "2026-07-28",
      "/mcp/schema",
    );
    try {
      const { previewOf, startedBy } = mcpMoves(schema);
      // The folder gains a default of the old type, before the preview or
      // while the move is held. The folder refuses it beside a query naming
      // only the new type, unless the preview listed the default too.
      async function moved(defaultBeforePreview: boolean) {
        const types = await oneDeal();
        const view = await setting("view", { types: [types.deal] });
        const folder = await setting("folder", { types: [types.deal] });
        const hook = await hookOn(types.deal);
        const setDefault = async () => {
          const read = await working.getItem(folder);
          const changed = await working.updateFolder(folder, {
            defaults: { type: types.deal },
            version: read.data.item.version,
          });
          expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
        };
        if (defaultBeforePreview) await setDefault();
        const preview = await previewOf(types.deal, types.contract);
        await server.setFault(HOLD.finishing);
        const id = await startedBy(types.deal, types.contract, preview.confirm);
        await server.waitForHold(HOLD.finishing, signal);
        if (!defaultBeforePreview) await setDefault();
        await server.clearFault();
        const ended = await working.pollBulkActionToTerminal(id, signal);
        expect(ended.status, ended.error).toBe("completed");
        const told = toolResult(
          await callTool(schema, "marfa_move_items", { job_id: id }),
        );
        const result = (told.job as { result: Record<string, unknown> }).result;
        return { types, view, folder, hook, result };
      }

      const held = await moved(false);
      expect(held.result).toMatchObject({
        succeeded: 1,
        remaining: 0,
        settings_rewritten: true,
      });
      expect(held.result).not.toHaveProperty("settings_error");
      expect(named(held.result.settings as TypeSetting[])).toEqual(
        [`${held.view} query.types`, `${held.hook} type_filter`].sort(),
      );
      expect(named(held.result.settings_left as TypeSetting[])).toEqual(
        [`${held.folder} defaults.type`, `${held.folder} query.types`].sort(),
      );
      const refused = refusedOf(held.result.settings_left as TypeSetting[]);
      expect(named(refused)).toEqual([`${held.folder} query.types`]);
      expect(refused[0]?.error).toMatchObject({
        code: "validation_error",
        details: { errors: [{ path: "/defaults/type" }] },
      });
      expect((await settingsOf(held.view)).query).toEqual({
        types: [held.types.contract],
      });
      expect(await filterOf(held.hook)).toBe(held.types.contract);
      expect(await settingsOf(held.folder)).toMatchObject({
        query: { types: [held.types.deal] },
        defaults: { type: held.types.deal },
      });

      // The witness: a default the preview listed moves with the query, so
      // the same folder refuses nothing.
      const listed = await moved(true);
      expect(listed.result).toMatchObject({
        settings_rewritten: true,
        settings_left: [],
      });
      expect(await settingsOf(listed.folder)).toMatchObject({
        query: { types: [listed.types.contract] },
        defaults: { type: listed.types.contract },
      });
    } finally {
      await schema.close();
    }
  });

  it("leaves a listed view a move can no longer rewrite, and rewrites the other listed settings", async ({
    signal,
  }) => {
    const types = await oneDeal();
    const shown = await setting("view", { types: [types.deal] });
    const changed = await setting("view", {
      filter: `type eq "${types.deal}"`,
    });
    const confirm = await confirmOf(types.deal, types.contract);

    await server.setFault(HOLD.finishing);
    const id = await start(types.deal, types.contract, confirm);
    await server.waitForHold(HOLD.finishing, signal);
    const filter = `type starts_with "${types.deal.slice(0, -1)}"`;
    const read = await working.getItem(changed);
    const edited = await working.updateView(changed, {
      query: { filter },
      version: read.data.item.version,
    });
    expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
    await server.clearFault();

    const ended = await working.pollBulkActionToTerminal(id, signal);
    expect(ended.status, ended.error).toBe("completed");
    expect(ended.result).toMatchObject({
      remaining: 0,
      settings_rewritten: true,
    });
    expect(named(ended.result?.settings)).toEqual([`${shown} query.types`]);
    expect(ended.result?.settings_left).toMatchObject([
      {
        id: changed,
        field: "query.filter",
        reason: "filter_term",
        error: {
          code: "type_move_blocked",
          details: { settings: [{ id: changed, reason: "filter_term" }] },
        },
      },
    ]);
    expect((await settingsOf(shown)).query).toEqual({
      types: [types.contract],
    });
    expect((await settingsOf(changed)).query).toEqual({ filter });
  });

  it("leaves a listed view a marfa_move_items move can no longer rewrite, and rewrites the other listed settings", async ({
    signal,
  }) => {
    const schema = await connectMcp(
      server.apiUrl,
      server.workingKey,
      "2026-07-28",
      "/mcp/schema",
    );
    try {
      const { previewOf, startedBy } = mcpMoves(schema);
      const types = await oneDeal();
      const shown = await setting("view", { types: [types.deal] });
      const changed = await setting("view", {
        filter: `type eq "${types.deal}"`,
      });
      const preview = await previewOf(types.deal, types.contract);

      await server.setFault(HOLD.finishing);
      const id = await startedBy(types.deal, types.contract, preview.confirm);
      await server.waitForHold(HOLD.finishing, signal);
      const filter = `type starts_with "${types.deal.slice(0, -1)}"`;
      const read = await working.getItem(changed);
      const edited = await working.updateView(changed, {
        query: { filter },
        version: read.data.item.version,
      });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
      await server.clearFault();

      const ended = await working.pollBulkActionToTerminal(id, signal);
      expect(ended.status, ended.error).toBe("completed");
      const told = toolResult(
        await callTool(schema, "marfa_move_items", { job_id: id }),
      );
      const result = (told.job as { result: Record<string, unknown> }).result;
      expect(result).toMatchObject({ remaining: 0, settings_rewritten: true });
      expect(named(result.settings as TypeSetting[])).toEqual([
        `${shown} query.types`,
      ]);
      expect(result.settings_left).toMatchObject([
        {
          id: changed,
          field: "query.filter",
          reason: "filter_term",
          error: {
            code: "type_move_blocked",
            details: { settings: [{ id: changed, reason: "filter_term" }] },
          },
        },
      ]);
      expect((await settingsOf(shown)).query).toEqual({
        types: [types.contract],
      });
      expect((await settingsOf(changed)).query).toEqual({ filter });
    } finally {
      await schema.close();
    }
  });

  it("takes a second move naming the same confirm while nothing differs, and refuses one once something does", async ({
    signal,
  }) => {
    const types = await oneDeal();
    const shown = await setting("view", { types: [types.deal] });
    const confirm = await confirmOf(types.deal, types.contract);

    await server.setFault(HOLD.claimed);
    const first = await start(types.deal, types.contract, confirm);
    await server.waitForHold(HOLD.claimed, signal);
    const second = await start(types.deal, types.contract, confirm);
    const late = await setting("view", { types: [types.deal] });
    const third = await working.moveType(types.deal, {
      to: types.contract,
      confirm,
    });
    expect(third.status, JSON.stringify(third.data)).toBe(409);
    expect(third.error?.error.code).toBe("confirmation_stale");
    await server.clearFault();

    for (const id of [first, second]) {
      const ended = await working.pollBulkActionToTerminal(id, signal);
      expect(ended.status, ended.error).toBe("completed");
      expect(named(ended.result?.settings_left)).toEqual([
        `${late} query.types`,
      ]);
    }
    expect((await settingsOf(shown)).query).toEqual({
      types: [types.contract],
    });
    expect((await settingsOf(late)).query).toEqual({ types: [types.deal] });
  });
});

describe("a purge whose items take their parts with them", () => {
  const HOSTS = 100;
  const PARTS = 5;
  const BODY = "x".repeat(1_024);

  async function trashedHosts(
    tag: string,
    parts: number,
    signal: AbortSignal,
  ): Promise<void> {
    const hosts = await working.bulkItems({
      atomic: true,
      items: Array.from({ length: HOSTS }, (_, at) => ({
        type: "core.note",
        properties: { body: `${tag}-${String(at)}` },
        tags: [tag],
      })),
    });
    expect(hosts.ok, JSON.stringify(hosts.error)).toBe(true);
    const ids = hosts.data.results.map((entry) => entry.id as string);
    for (let from = 0; from < ids.length; from += 50) {
      const page = await working.bulkItems({
        atomic: true,
        items: ids.slice(from, from + 50).flatMap((host) =>
          Array.from({ length: parts }, () => ({
            type: "core.note",
            properties: { body: BODY },
            tags: [`${tag}-part`],
            edges: { "attached-to": [host] },
          })),
        ),
      });
      expect(page.ok, JSON.stringify(page.error)).toBe(true);
    }
    const binned = await working.pollBulkActionToTerminal(
      await queue(working, {
        action: "transition",
        state: "trashed",
        filter: { tags: [tag] },
      }),
      signal,
    );
    expect(binned.status, binned.error).toBe("completed");
  }

  async function chunksOf(id: string): Promise<number[]> {
    const entries = await working.listAudit({
      action: "items.bulk_action.chunk",
      limit: 200,
    });
    expect(entries.ok, JSON.stringify(entries.error)).toBe(true);
    return entries.data.data
      .filter((entry) => entry.resource_id === id)
      .map((entry) => entry.details.to_offset as number)
      .sort((a, b) => a - b);
  }

  async function partsBinned(tag: string): Promise<boolean> {
    const listed = await working.listItems({
      state: "trashed",
      tags: [`${tag}-part`],
      limit: 1,
    });
    expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
    return listed.data.data.length > 0;
  }

  async function purged(
    tag: string,
    signal: AbortSignal,
  ): Promise<BulkActionJob> {
    const ended = await working.pollBulkActionToTerminal(
      await queue(working, {
        action: "purge",
        confirm: "PURGE",
        filter: { tags: [tag], state: "trashed" },
      }),
      signal,
    );
    expect(ended.status, ended.error).toBe("completed");
    expect(ended).toMatchObject({ matched: HOSTS, succeeded: HOSTS });
    return ended;
  }

  it("purges the hosts and their parts over more than one transaction", async ({
    signal,
  }) => {
    const bare = fresh("hosts-bare");
    await trashedHosts(bare, 0, signal);
    // The witness: the same hosts without parts are purged in one chunk.
    expect(await chunksOf((await purged(bare, signal)).id)).toEqual([HOSTS]);

    const tag = fresh("hosts-with-parts");
    await trashedHosts(tag, PARTS, signal);
    expect(await partsBinned(tag)).toBe(true);
    const chunks = await chunksOf((await purged(tag, signal)).id);
    expect(chunks.length).toBeGreaterThan(1);
    expect(chunks.at(-1)).toBe(HOSTS);
    expect(await partsBinned(tag)).toBe(false);
  });
});
