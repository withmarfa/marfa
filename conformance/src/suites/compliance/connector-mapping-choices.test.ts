import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import { archiveLines, editLineFile } from "../../utils/archive.js";
import {
  type ConnectorPlugin,
  connectorBundle,
  connectorKey,
  fresh,
  local,
  mint,
  paths,
} from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { expectMatchesSchema } from "../../utils/openapi.js";

// `plugins/mapping-default-*`, `plugins/mapping-tags-*`, `plugins/mapping-save-tags-*`, `plugins/connector-kind-flags`, `plugins/connector-default-mapping`, `plugins/restore-default-enabled`, `archive/restore-connector-mapping-current`, `plugins/rewrite-default-off`. Own server: a plugin is the instance's.
let server: FreshServer;
let owner: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("connector-mapping-choices");
  owner = (
    await mint(
      server,
      "choices-owner",
      ["schema.write", "connectors.manage", "backups.manage"],
      { "*": "write" },
    )
  ).client;
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

type Flags = Record<string, unknown>;
interface Declared {
  issue?: Flags;
  comment?: Flags;
  extra?: Flags;
}

interface Tagged extends ConnectorPlugin {
  extra: string;
  card: string;
}

function plugin(): Tagged {
  const part = fresh();
  return {
    name: `choices-${part}`,
    source: `chc${part}`,
    issue: `chc${part}.issue`,
    comment: `chc${part}.comment`,
    extra: `chc${part}.extra`,
    ticket: `user.ticket${part}`,
    card: `user.card${part}`,
  };
}

function bundleOf(
  held: Tagged,
  declared: Declared,
  version = "1.0.0",
): Record<string, any> {
  const bundle = connectorBundle(held, {
    source: held.source,
    kinds: [
      { name: "issue", type: held.issue, direction: "in", ...declared.issue },
      {
        name: "comment",
        type: held.comment,
        direction: "in",
        ...declared.comment,
      },
      { name: "extra", type: held.extra, direction: "in", ...declared.extra },
    ],
  }) as Record<string, any>;
  bundle.version = version;
  bundle.types[0].fields.keywords = { type: "array", items_type: "string" };
  bundle.types[0].fields.label = { type: "string" };
  bundle.types.push({
    id: held.extra,
    parent: "core.note",
    description: "Something else the tracker brings.",
    fields: {},
  });
  return bundle;
}

async function installedWith(
  declared: Declared,
): Promise<{ held: Tagged; bundle: Record<string, any> }> {
  const held = plugin();
  const card = await owner.registerType({
    id: held.card,
    parent: "core.task",
    fields: {
      keywords: { type: "array", items_type: "string" },
      label: { type: "string" },
      scores: { type: "array", items_type: "integer" },
    },
  } as never);
  expect(card.status, JSON.stringify(card.error)).toBe(201);
  const ticket = await owner.registerType({
    id: held.ticket,
    parent: "core.task",
    fields: { label: { type: "string" } },
  } as never);
  expect(ticket.status, JSON.stringify(ticket.error)).toBe(201);
  const bundle = bundleOf(held, declared);
  const made = await owner.installPlugin(bundle);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return { held, bundle };
}

async function mapping(held: Tagged, client: MarfaClient = owner) {
  const read = await client.getConnectorMapping(held.name);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return read.data;
}

async function save(
  held: Tagged,
  version: number,
  kinds: Record<string, unknown>,
) {
  return owner.saveConnectorMapping(held.name, { version, kinds });
}

async function saved(
  held: Tagged,
  version: number,
  kinds: Record<string, unknown>,
) {
  const answer = await save(held, version, kinds);
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  return answer.data;
}

async function refusedAt(
  held: Tagged,
  version: number,
  kinds: Record<string, unknown>,
): Promise<string[]> {
  const answer = await save(held, version, kinds);
  expect(answer.status, JSON.stringify(kinds)).toBe(400);
  expect(answer.error?.error.code).toBe("validation_error");
  return paths(answer.error);
}

describe("what a kind's plugin declares", () => {
  it("answers tags marfa and favorite true for a kind that declares them, and neither for one that does not, before a mapping is saved", async () => {
    const { held } = await installedWith({
      issue: { tags: true, favorite: true },
      comment: { favorite: true },
    });
    const read = await owner.getConnectorMapping(held.name);
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    await expectMatchesSchema(
      "GET",
      "/plugins/{name}/connector/mapping",
      200,
      read.data,
    );
    expect(read.data.version).toBe(0);
    const kinds = read.data.kinds;
    expect(kinds.issue).toMatchObject({ tags: "marfa", favorite: true });
    expect(kinds.comment?.favorite).toBe(true);
    expect(kinds.comment).not.toHaveProperty("tags");
    expect(kinds.extra).not.toHaveProperty("tags");
    expect(kinds.extra).not.toHaveProperty("favorite");

    const own = await connectorKey(server, held);
    const asConnector = await own.client.getConnectorMapping(held.name);
    expect(asConnector.data).toEqual(read.data);
  });

  it("answers neither member for a kind whose plugin declares them false", async () => {
    const { held } = await installedWith({
      issue: { tags: false, favorite: false },
    });
    const kinds = (await mapping(held)).kinds;
    expect(kinds.issue).not.toHaveProperty("tags");
    expect(kinds.issue).not.toHaveProperty("favorite");
  });

  it("refuses at install a kind whose tags or favorite is not a boolean, naming each path", async () => {
    const held = plugin();
    const refused = await owner.installPlugin(
      bundleOf(held, {
        issue: { tags: "yes" },
        comment: { favorite: 1 },
      }),
    );
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect(paths(refused.error).sort()).toEqual([
      "/connector/kinds/0/tags",
      "/connector/kinds/1/favorite",
    ]);
    expect((await owner.getPlugin(held.name)).status).toBe(404);

    // The witness: the same kinds with booleans install.
    const made = await owner.installPlugin(
      bundleOf(held, { issue: { tags: true }, comment: { favorite: true } }),
    );
    expect(made.status, JSON.stringify(made.error)).toBe(201);
  });

  it("refuses at install a default_mapping holding tags, favorite or an enabled that is not a boolean, naming each path", async () => {
    const held = plugin();
    const refused = await owner.installPlugin(
      bundleOf(held, {
        issue: { tags: true },
        extra: {
          default_mapping: { tags: "marfa", favorite: true, enabled: "no" },
        },
      }),
    );
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect(paths(refused.error).sort()).toEqual([
      "/connector/kinds/2/default_mapping/enabled",
      "/connector/kinds/2/default_mapping/favorite",
      "/connector/kinds/2/default_mapping/tags",
    ]);
    expect((await owner.getPlugin(held.name)).status).toBe(404);

    // The witness: the same default with a boolean enabled and neither member installs.
    const made = await owner.installPlugin(
      bundleOf(held, {
        issue: { tags: true },
        extra: { default_mapping: { enabled: false } },
      }),
    );
    expect(made.status, JSON.stringify(made.error)).toBe(201);
  });
});

describe("a kind's plugin that turns it off by default", () => {
  it("answers the kind off at version 0, judges its default by shape alone, and stores the default for an enabled a save leaves out", async () => {
    const held = plugin();
    const card = await owner.registerType({
      id: held.card,
      parent: "core.task",
      fields: {},
    } as never);
    expect(card.status, JSON.stringify(card.error)).toBe(201);
    const off = bundleOf(held, {
      issue: {
        default_mapping: {
          enabled: false,
          fields: { title: { from: "title" }, label: { from: "nothing" } },
        },
      },
    });
    const made = await owner.installPlugin(off);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const read = await owner.getConnectorMapping(held.name);
    await expectMatchesSchema(
      "GET",
      "/plugins/{name}/connector/mapping",
      200,
      read.data,
    );
    expect(read.data.version).toBe(0);
    expect(read.data.kinds.issue?.enabled).toBe(false);
    expect(read.data.kinds.comment?.enabled).toBe(true);
    expect(read.data.kinds.extra?.enabled).toBe(true);

    // The witness: the same default turned on is refused for the field it names that the type lacks.
    const held2 = plugin();
    const on = await owner.installPlugin(
      bundleOf(held2, {
        issue: {
          default_mapping: {
            enabled: true,
            fields: { title: { from: "title" }, label: { from: "nothing" } },
          },
        },
      }),
    );
    expect(on.status).toBe(400);
    expect(paths(on.error)).toEqual([
      "/connector/kinds/0/default_mapping/fields/label/from",
    ]);

    const left = await saved(held, 0, {
      issue: { target_type: held.card },
      comment: { tier: "library" },
    });
    expect(left.kinds.issue?.enabled).toBe(false);
    expect(left.kinds.comment?.enabled).toBe(true);

    const own = await connectorKey(server, held);
    const refused = await own.client.createItem({
      type: held.card,
      properties: { title: "still off" },
    });
    expect(refused.status).toBe(403);
    expect(refused.error?.error.code).toBe("type_not_permitted");

    const turnedOn = await saved(held, 1, {
      issue: { target_type: held.card, enabled: true },
    });
    expect(turnedOn.kinds.issue?.enabled).toBe(true);
    const taken = await own.client.createItem({
      type: held.card,
      properties: { title: "now on" },
    });
    expect(taken.status, JSON.stringify(taken.error)).toBe(201);
  });

  it("counts a kind its plugin turns off as it counts one the owner saved off: left out with no kind named, and nothing to move", async () => {
    const { held } = await installedWith({
      issue: { default_mapping: { enabled: false } },
    });
    const all = await owner.rewriteConnectorItems(held.name, {
      dry_run: true,
    });
    expect(all.status, JSON.stringify(all.error)).toBe(200);
    expect(Object.keys(all.data.kinds).sort()).toEqual(["comment", "extra"]);

    const named = await owner.rewriteConnectorItems(held.name, {
      dry_run: true,
      kinds: ["issue"],
    });
    expect(named.status, JSON.stringify(named.error)).toBe(200);
    expect(named.data.kinds.issue?.count).toBe(0);
    const asked = await owner.rewriteConnectorItems(held.name, {
      kinds: ["issue"],
    });
    expect(asked.status, JSON.stringify(asked.error)).toBe(200);
    expect((await mapping(held)).rewrites).toEqual([
      expect.objectContaining({ kinds: ["issue"], from: { issue: [] } }),
    ]);

    // The witness: the same kind saved on is counted with the rest.
    await saved(held, 0, { issue: { enabled: true } });
    const counted = await owner.rewriteConnectorItems(held.name, {
      dry_run: true,
    });
    expect(Object.keys(counted.data.kinds).sort()).toEqual([
      "comment",
      "extra",
      "issue",
    ]);
  });

  it(
    "accepts a restore of a plugin whose default_mapping holds enabled, and answers that kind off on the instance it lands on",
    async () => {
      const { held } = await installedWith({
        issue: { default_mapping: { enabled: false } },
      });
      const archive = await owner.exportArchive({ state: "any" });
      expect(archive.status).toBe(200);
      const target = await bootFreshServer("connector-mapping-choices-restore");
      try {
        const restored = await local(target).restoreArchive(archive.data);
        expect(restored.status, JSON.stringify(restored.error)).toBe(200);
        const read = await local(target).getConnectorMapping(held.name);
        expect(read.status, JSON.stringify(read.error)).toBe(200);
        expect(read.data.version).toBe(0);
        expect(read.data.kinds.issue?.enabled).toBe(false);
        expect(read.data.kinds.comment?.enabled).toBe(true);

        // The witness: the same default holding a member a default may not hold is refused.
        const refused = editLineFile(archive.data, "instance", (text) =>
          text
            .split("\n")
            .map((line) => {
              if (!line.startsWith('{"plugin"')) return line;
              const parsed = JSON.parse(line) as {
                plugin: {
                  name: string;
                  bundle: { connector: { kinds: Record<string, unknown>[] } };
                };
              };
              if (parsed.plugin.name !== held.name) return line;
              parsed.plugin.bundle.connector.kinds[0]!.default_mapping = {
                enabled: false,
                tags: "marfa",
              };
              return JSON.stringify(parsed);
            })
            .join("\n"),
        );
        const other = await bootFreshServer(
          "connector-mapping-choices-refused",
        );
        try {
          const judged = await local(other).restoreArchive(refused);
          expect(judged.status).toBe(400);
          expect(judged.error?.error.code).toBe("validation_error");
          expect(judged.error?.error.details).toMatchObject({
            entry: "instance.ndjson.gz",
          });
        } finally {
          await other.stop();
        }
      } finally {
        await target.stop();
      }
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("a newer version of the plugin that changes a kind's default", () => {
  it("keeps the entry the owner saved as it was, and changes the answer where no mapping was saved", async () => {
    const on = { default_mapping: { enabled: true } };
    const off = { default_mapping: { enabled: false } };
    const saved1 = await installedWith({ issue: on });
    const unsaved = await installedWith({ issue: on });
    const mapped = await saved(saved1.held, 0, { issue: { tier: "library" } });
    expect(mapped.kinds.issue?.enabled).toBe(true);

    for (const { held } of [saved1, unsaved]) {
      const newer = await owner.installPlugin(
        bundleOf(held, { issue: off }, "1.0.1"),
      );
      expect(newer.status, JSON.stringify(newer.error)).toBe(200);
    }

    const kept = await mapping(saved1.held);
    expect(kept.version).toBe(1);
    expect(kept.kinds.issue).toEqual(mapped.kinds.issue);
    // The witness: the same change turns the kind off where no mapping was saved.
    const changed = await mapping(unsaved.held);
    expect(changed.version).toBe(0);
    expect(changed.kinds.issue?.enabled).toBe(false);
  });
});

describe("saving where tags land and whether favorites carry", () => {
  it("stores a tags field and a favorite choice, fills fields without the field tags names, and stores the defaults for a save that leaves each out", async () => {
    const { held } = await installedWith({
      issue: { tags: true, favorite: true },
    });
    const first = await saved(held, 0, {
      issue: {
        target_type: held.card,
        tags: { field: "keywords" },
        favorite: false,
      },
    });
    await expectMatchesSchema(
      "PUT",
      "/plugins/{name}/connector/mapping",
      200,
      first,
    );
    expect(first.kinds.issue?.tags).toEqual({ field: "keywords" });
    expect(first.kinds.issue?.favorite).toBe(false);
    expect(first.kinds.issue?.fields).toHaveProperty("title");
    expect(first.kinds.issue?.fields).toHaveProperty("label");
    expect(first.kinds.issue?.fields).not.toHaveProperty("keywords");
    expect((await mapping(held)).kinds.issue).toEqual(first.kinds.issue);

    // The witness: the same kinds with tags kept as Marfa tags carry the field like any other.
    const second = await saved(held, 1, { issue: { target_type: held.card } });
    expect(second.kinds.issue?.tags).toBe("marfa");
    expect(second.kinds.issue?.favorite).toBe(true);
    expect(second.kinds.issue?.fields?.keywords).toEqual({ from: "keywords" });

    const third = await saved(held, 2, { issue: { tags: "none" } });
    expect(third.kinds.issue?.tags).toBe("none");
    expect(third.kinds.issue?.favorite).toBe(true);
    const fourth = await saved(held, 3, { issue: { favorite: false } });
    expect(fourth.kinds.issue?.tags).toBe("marfa");
    expect(fourth.kinds.issue?.favorite).toBe(false);
  });

  it("leaves the tags field out of the fields a save that sends none gets, a plugin's own default fields included, and still refuses a save that names it", async () => {
    const held = plugin();
    const made = await owner.installPlugin(
      bundleOf(held, {
        issue: {
          tags: true,
          default_mapping: {
            fields: {
              title: { from: "title" },
              keywords: { from: "keywords" },
            },
          },
        },
      }),
    );
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const fieldsOf = (answer: Record<string, any>) =>
      Object.keys(answer.kinds.issue?.fields ?? {}).sort();
    expect(fieldsOf(await mapping(held))).toEqual(["keywords", "title"]);

    const taken = await saved(held, 0, {
      issue: { tags: { field: "keywords" } },
    });
    expect(fieldsOf(taken)).toEqual(["title"]);
    expect(taken.kinds.issue?.tags).toEqual({ field: "keywords" });

    expect(
      await refusedAt(held, 1, {
        issue: {
          tags: { field: "keywords" },
          fields: {
            title: { from: "title" },
            keywords: { from: "keywords" },
          },
        },
      }),
    ).toEqual(["/kinds/issue/fields/keywords"]);

    // The witness: the same save with the tags kept as Marfa tags gets the plugin's fields whole.
    const whole = await saved(held, 1, { issue: { tags: "marfa" } });
    expect(fieldsOf(whole)).toEqual(["keywords", "title"]);
  });

  it("refuses tags or favorite on a kind that does not declare it, and a favorite or tags of the wrong shape, naming each path", async () => {
    const { held } = await installedWith({
      issue: { tags: true, favorite: true },
      comment: { favorite: true },
    });
    expect(await refusedAt(held, 0, { comment: { tags: "marfa" } })).toEqual([
      "/kinds/comment/tags",
    ]);
    expect(await refusedAt(held, 0, { extra: { favorite: true } })).toEqual([
      "/kinds/extra/favorite",
    ]);
    expect(await refusedAt(held, 0, { extra: { tags: "none" } })).toEqual([
      "/kinds/extra/tags",
    ]);
    expect(await refusedAt(held, 0, { issue: { favorite: "yes" } })).toEqual([
      "/kinds/issue/favorite",
    ]);
    for (const tags of [
      true,
      "elsewhere",
      {},
      { field: 4 },
      { field: "keywords", also: "label" },
    ]) {
      expect(
        await refusedAt(held, 0, { issue: { tags } }),
        JSON.stringify(tags),
      ).toEqual(["/kinds/issue/tags"]);
    }
    expect((await mapping(held)).version).toBe(0);

    // The witness: each member on a kind that declares it is taken.
    await saved(held, 0, {
      issue: { tags: "none", favorite: false },
      comment: { favorite: false },
    });
  });

  it("refuses a tags field that is not a list of text, that the target type does not declare, or that fields also fills, naming the path", async () => {
    const { held } = await installedWith({ issue: { tags: true } });
    const onCard = (issue: Record<string, unknown>) => ({
      issue: { target_type: held.card, ...issue },
    });
    for (const field of ["label", "scores", "nothing", "status"]) {
      expect(
        await refusedAt(held, 0, onCard({ tags: { field } })),
        field,
      ).toEqual(["/kinds/issue/tags/field"]);
    }
    expect(
      await refusedAt(
        held,
        0,
        onCard({
          tags: { field: "keywords" },
          fields: {
            title: { from: "title" },
            keywords: { from: "keywords" },
          },
        }),
      ),
    ).toEqual(["/kinds/issue/fields/keywords"]);
    expect((await mapping(held)).version).toBe(0);

    // The witness: the same save naming a list of text that fields leaves alone is taken.
    const taken = await saved(
      held,
      0,
      onCard({
        tags: { field: "keywords" },
        fields: { title: { from: "title" } },
      }),
    );
    expect(taken.kinds.issue?.tags).toEqual({ field: "keywords" });
  });

  it("refuses a target type without the tags field when the kind is on, and takes it when the kind is off", async () => {
    const { held } = await installedWith({ issue: { tags: true } });
    await saved(held, 0, {
      issue: { target_type: held.card, tags: { field: "keywords" } },
    });
    expect(
      await refusedAt(held, 1, {
        issue: { target_type: held.ticket, tags: { field: "keywords" } },
      }),
    ).toEqual(["/kinds/issue/tags/field"]);
    const off = await saved(held, 1, {
      issue: {
        target_type: held.ticket,
        tags: { field: "keywords" },
        enabled: false,
      },
    });
    expect(off.kinds.issue?.enabled).toBe(false);
    expect(off.kinds.issue?.tags).toEqual({ field: "keywords" });
    expect(
      await refusedAt(held, 2, {
        issue: { target_type: held.ticket, tags: { field: "keywords" } },
      }),
    ).toEqual(["/kinds/issue/tags/field"]);
  });
});

describe("a newer version of the plugin", () => {
  it("stops answering a choice for a member it no longer declares, refuses a save that names it, and takes a save that leaves it out", async () => {
    const { held } = await installedWith({
      issue: { tags: true, favorite: true },
    });
    const first = await saved(held, 0, {
      issue: { tags: "none", favorite: false },
    });
    expect(first.kinds.issue).toMatchObject({ tags: "none", favorite: false });

    const newer = await owner.installPlugin(
      bundleOf(held, { issue: { favorite: true } }, "1.0.1"),
    );
    expect(newer.status, JSON.stringify(newer.error)).toBe(200);
    const read = await mapping(held);
    expect(read.kinds.issue).not.toHaveProperty("tags");
    expect(read.kinds.issue?.favorite).toBe(false);

    expect(await refusedAt(held, 1, { issue: { tags: "marfa" } })).toEqual([
      "/kinds/issue/tags",
    ]);
    const later = await saved(held, 1, { issue: { tier: "library" } });
    expect(later.kinds.issue).not.toHaveProperty("tags");
    expect(later.kinds.issue?.favorite).toBe(true);

    const back = await owner.installPlugin(
      bundleOf(held, { issue: { tags: true, favorite: true } }, "1.0.2"),
    );
    expect(back.status, JSON.stringify(back.error)).toBe(200);
    expect((await mapping(held)).kinds.issue).toMatchObject({
      tags: "marfa",
      favorite: true,
    });
  });

  it(
    "restores the mapping of a plugin whose newer version no longer declares a stored member or kind, leaving those out and keeping the rest",
    async () => {
      const { held } = await installedWith({
        issue: { tags: true, favorite: true },
        comment: { favorite: true },
      });
      const choices = {
        issue: { tags: "none", favorite: false },
        comment: { favorite: false, tier: "library" },
      };
      await saved(held, 0, { ...choices, extra: { target_type: held.card } });
      const stored = await saved(held, 1, {
        ...choices,
        extra: { tier: "library" },
      });
      expect(stored.version).toBe(2);
      const asked = await owner.rewriteConnectorItems(held.name, {
        kinds: ["extra"],
      });
      expect(asked.status, JSON.stringify(asked.error)).toBe(200);

      const newer = bundleOf(
        held,
        { issue: { favorite: true }, comment: { favorite: true } },
        "1.0.1",
      );
      newer.connector.kinds = newer.connector.kinds.filter(
        (kind: { name: string }) => kind.name !== "extra",
      );
      const upgraded = await owner.installPlugin(newer);
      expect(upgraded.status, JSON.stringify(upgraded.error)).toBe(200);
      const read = await mapping(held);
      expect(read.kinds.issue).not.toHaveProperty("tags");
      expect(read.kinds).not.toHaveProperty("extra");

      const archive = await owner.exportArchive({ state: "any" });
      expect(archive.status).toBe(200);
      // The witness: the export holds the stored member, the stored kind and the former target the dropped kind was mapped onto.
      const line = archiveLines<{
        connector_mapping?: {
          plugin: string;
          kinds: Record<string, any>;
          former_targets: Record<string, string[]>;
        };
      }>(archive.data, "instance").find(
        (entry) => entry.connector_mapping?.plugin === held.name,
      );
      expect(line?.connector_mapping?.kinds.issue?.tags).toBe("none");
      expect(line?.connector_mapping?.kinds).toHaveProperty("extra");
      expect(line?.connector_mapping?.former_targets).toEqual({
        extra: [held.card],
      });

      const target = await bootFreshServer("connector-mapping-choices-newer");
      try {
        const restored = await local(target).restoreArchive(archive.data);
        expect(restored.status, JSON.stringify(restored.error)).toBe(200);
        const after = await local(target).getConnectorMapping(held.name);
        expect(after.status, JSON.stringify(after.error)).toBe(200);
        expect(after.data.version).toBe(2);
        expect(after.data.kinds.issue).not.toHaveProperty("tags");
        expect(after.data.kinds.issue?.favorite).toBe(false);
        expect(after.data.kinds.comment).toMatchObject({
          favorite: false,
          tier: "library",
        });
        expect(after.data.kinds).not.toHaveProperty("extra");
        expect(after.data.rewrites).toEqual([
          expect.objectContaining({ kinds: ["extra"] }),
        ]);

        // The member is left out of the stored mapping: declaring it again answers its default.
        const back = await local(target).installPlugin(
          bundleOf(held, { issue: { tags: true, favorite: true } }, "1.0.2"),
        );
        expect(back.status, JSON.stringify(back.error)).toBe(200);
        const again = await local(target).getConnectorMapping(held.name);
        expect(again.data.kinds.issue?.tags).toBe("marfa");
      } finally {
        await target.stop();
      }
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );
});
