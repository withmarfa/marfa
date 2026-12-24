import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import { fresh, mint } from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  DAY_MS,
  movedClock,
  QUIET_SCHEDULE,
  runJob,
} from "../../utils/moved-clock.js";
import { history, item, thin, update } from "../../utils/version-history.js";

// A server of its own: the cases move the clock and run the housekeeping jobs.
const BOOT_HOOK_MS = 2 * FRESH_SERVER_TIMEOUT_MS;

type Policies = {
  version_policy?: Record<string, number>;
  retention_policy?: { feed_days?: number | null };
};

let server: FreshServer;
let owner: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("plugin-windows", QUIET_SCHEDULE);
  owner = (
    await mint(
      server,
      `plugin-windows-${fresh()}`,
      ["schema.write", "instance.maintain"],
      { "*": "write" },
    )
  ).client;
}, BOOT_HOOK_MS);

afterAll(stopFreshServers, BOOT_HOOK_MS);

const thing = (name: string) => `${name}.thing`;
const part = (name: string) => `${name}.thing.part`;

// `JSON.stringify` writes `30.0` as `30`, so the fraction goes into the text.
const withFractions = (body: string) =>
  body.replace(/("(?:\w+_days|max_versions)":\d+)/g, "$1.0");

function send(
  name: string,
  minor: number,
  top: Policies,
  below: Policies = {},
  written = (body: string) => body,
) {
  const fields = { title: { type: "string" } };
  const bundle = {
    format: 1,
    name,
    title: "Things",
    description: "Things to keep.",
    mark: "lucide:box",
    maker: "Marfa",
    marfa: "0.0.1",
    version: `1.${String(minor)}.0`,
    types: [
      { id: thing(name), description: "A thing.", fields, ...top },
      {
        id: part(name),
        parent: thing(name),
        description: "A part of a thing.",
        fields: {},
        ...below,
      },
    ],
    edge_types: [],
  };
  return owner.rawRequest("/plugins", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: written(JSON.stringify(bundle)),
  });
}

async function takes(
  name: string,
  minor: number,
  top: Policies,
  below?: Policies,
  written?: (body: string) => string,
): Promise<void> {
  const sent = await send(name, minor, top, below, written);
  expect(sent.status, JSON.stringify(sent.error)).toBe(minor === 0 ? 201 : 200);
}

async function refuses(
  name: string,
  minor: number,
  [top, below]: [Policies, Policies?],
  changes: [string, string][],
): Promise<void> {
  const refused = await send(name, minor, top, below);
  expect(refused.status, JSON.stringify(changes)).toBe(409);
  expect(refused.error?.error.code).toBe("plugin_narrows");
  expect(refused.error?.error.details?.changes).toEqual(
    changes.map(([type, path]) => expect.objectContaining({ type, path })),
  );
}

async function ownerSets(
  id: string,
  policies: Policies,
  fields: Record<string, unknown> = { title: { type: "string" } },
): Promise<void> {
  const read = await owner.getType(id);
  const replaced = await owner.replaceType(id, {
    id,
    fields,
    revision: read.data.revision,
    ...(read.data.parent !== undefined && { parent: read.data.parent }),
    ...policies,
  } as never);
  expect(replaced.status, JSON.stringify(replaced.error)).toBe(200);
}

async function policies(id: string): Promise<Policies> {
  const read = await owner.getType(id);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  const { version_policy, retention_policy } = read.data as Policies;
  return {
    ...(version_policy !== undefined && { version_policy }),
    ...(retention_policy !== undefined && { retention_policy }),
  };
}

describe("the windows of a plugin's types through a newer version", () => {
  it("keeps each window the owner changed or added through newer versions, with the versions and feed items it keeps", async ({
    signal,
  }) => {
    const name = `kept${fresh()}`;
    const shipped = {
      version_policy: { recent_days: 5, max_versions: 3 },
      retention_policy: { feed_days: 30 },
    };
    await takes(name, 0, shipped);
    const own = {
      version_policy: {
        recent_days: 0,
        daily_snapshot_days: 0,
        weekly_snapshot_days: 0,
        max_versions: 100,
      },
      retention_policy: { feed_days: null },
    };
    await ownerSets(thing(name), own);
    const edited = await item(owner, part(name));
    await update(owner, edited, 6);
    const fed = await owner.createItem({
      type: part(name),
      tier: "feed",
      properties: { title: "kept" },
    });
    expect(fed.status, JSON.stringify(fed.error)).toBe(201);

    await takes(name, 1, shipped);
    await takes(name, 2, {
      ...shipped,
      version_policy: { recent_days: 5, max_versions: 20 },
    });
    expect(await policies(thing(name))).toEqual(own);

    await movedClock(server).advance(40 * DAY_MS);
    // The witness: the same item goes under the shipped window.
    const witness = `witness${fresh()}`;
    await takes(witness, 0, shipped);
    const lost = await owner.createItem({
      type: part(witness),
      tier: "feed",
      properties: { title: "expires" },
    });
    expect(lost.status, JSON.stringify(lost.error)).toBe(201);
    await movedClock(server).advance(40 * DAY_MS);
    await thin(server, signal);
    await runJob(server, "feed-expiry", signal);
    expect(
      (await owner.getItem(lost.data.item.id, "any")).data.item.state,
    ).toBe("trashed");
    expect((await owner.getItem(fed.data.item.id)).data.item.state).toBe(
      "active",
    );
    expect(await history(owner, edited)).toHaveLength(6);
  });

  it("gives a window the owner did not change the newer version's beside one they removed", async () => {
    const name = `beside${fresh()}`;
    await takes(name, 0, {
      version_policy: { recent_days: 40, max_versions: 600 },
      retention_policy: { feed_days: 30 },
    });
    await ownerSets(thing(name), {
      version_policy: { recent_days: 40 },
      retention_policy: { feed_days: 30 },
    });
    await takes(name, 1, {
      version_policy: { recent_days: 50, max_versions: 700 },
      retention_policy: { feed_days: null },
    });
    expect(await policies(thing(name))).toEqual({
      version_policy: { recent_days: 50 },
      retention_policy: { feed_days: null },
    });
  });

  it("keeps the owner's whole version_policy where the newer version's windows and the owner's would end out of order", async () => {
    const name = `order${fresh()}`;
    await takes(name, 0, {
      version_policy: { recent_days: 30, daily_snapshot_days: 90 },
    });
    const own = { recent_days: 30, daily_snapshot_days: 40 };
    await ownerSets(thing(name), { version_policy: own });
    await takes(name, 1, {
      version_policy: { recent_days: 60, daily_snapshot_days: 90 },
    });
    expect(await policies(thing(name))).toEqual({ version_policy: own });
  });

  it("keeps every window of the types it finds when a removed plugin is installed again", async () => {
    const name = `again${fresh()}`;
    await takes(name, 0, { retention_policy: { feed_days: 30 } });
    const own = { retention_policy: { feed_days: 90 } };
    await ownerSets(thing(name), own);
    const removed = await owner.removePlugin(name);
    expect(removed.status, JSON.stringify(removed.error)).toBe(200);
    const again = await send(name, 1, {
      version_policy: { max_versions: 1 },
      retention_policy: { feed_days: 30 },
    });
    expect(again.status, JSON.stringify(again.error)).toBe(201);
    expect(await policies(thing(name))).toEqual(own);
  });

  it("refuses 409 plugin_narrows a version whose windows would keep less than the type's do, naming each member on the type that changes it, and writes nothing", async () => {
    const name = `less${fresh()}`;
    const top = {
      version_policy: { recent_days: 60, max_versions: 1000 },
      retention_policy: { feed_days: 30 },
    };
    const below = { version_policy: { weekly_snapshot_days: 0 } };
    await takes(name, 0, top, below);
    const cases: [[Policies, Policies?], [string, string][]][] = [
      [
        [{ ...top, retention_policy: { feed_days: 29 } }, below],
        [[thing(name), "retention_policy.feed_days"]],
      ],
      [
        [{ ...top, version_policy: { recent_days: 60 } }, below],
        [[thing(name), "version_policy.max_versions"]],
      ],
      [
        [top, { version_policy: { weekly_snapshot_days: 36500 } }],
        [[part(name), "version_policy.weekly_snapshot_days"]],
      ],
      [
        [top, { ...below, retention_policy: { feed_days: 7 } }],
        [[part(name), "retention_policy.feed_days"]],
      ],
      [
        [{ retention_policy: top.retention_policy }, below],
        [
          [thing(name), "version_policy.max_versions"],
          [thing(name), "version_policy.recent_days"],
        ],
      ],
    ];
    for (const [sent, changes] of cases) await refuses(name, 1, sent, changes);
    expect((await owner.getPlugin(name)).data.version).toBe("1.0.0");

    // The owner keeps the feed for good, so a window the newer version names below it keeps less than the type does.
    await ownerSets(thing(name), {
      ...top,
      retention_policy: { feed_days: null },
    });
    await refuses(
      name,
      1,
      [top, { ...below, retention_policy: { feed_days: 30 } }],
      [[part(name), "retention_policy.feed_days"]],
    );
  });

  it("takes a version that shortens a window the owner set, and refuses it where they did not", async () => {
    const shipped = {
      version_policy: { max_versions: 1000 },
      retention_policy: { feed_days: 30 },
    };
    const shorter = {
      version_policy: { max_versions: 600 },
      retention_policy: { feed_days: 7 },
    };
    const untouched = `untouched${fresh()}`;
    await takes(untouched, 0, shipped);
    await refuses(
      untouched,
      1,
      [shorter],
      [
        [thing(untouched), "retention_policy.feed_days"],
        [thing(untouched), "version_policy.max_versions"],
      ],
    );

    const name = `set${fresh()}`;
    await takes(name, 0, shipped);
    const own = {
      version_policy: { max_versions: 5000 },
      retention_policy: { feed_days: null },
    };
    await ownerSets(thing(name), own);
    await takes(name, 1, shorter);
    expect(await policies(thing(name))).toEqual(own);
  });

  it("refuses a version that makes the owner's own type below keep less, naming that type in the message where only it would", async () => {
    const daily = (days: number) => ({
      version_policy: { daily_snapshot_days: days },
    });
    // The witness: the same version lands where no type below keeps less.
    const alone = `alone${fresh()}`;
    await takes(alone, 0, daily(90));
    await takes(alone, 1, daily(120));

    // Sorts after the type below it.
    const name = `within${fresh()}`;
    await takes(name, 0, daily(90));
    const child = `user.${name}`;
    const made = await owner.registerType({
      id: child,
      parent: thing(name),
      fields: {},
      version_policy: { weekly_snapshot_days: 0 },
    } as never);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const refusedAs = async (sent: Policies, path: string, message: string) => {
      const refused = await send(name, 1, sent);
      expect(refused.status).toBe(409);
      expect(refused.error?.error.details?.changes).toEqual([
        { type: thing(name), path, message },
      ]);
    };
    await refusedAs(
      daily(120),
      "version_policy.daily_snapshot_days",
      `version_policy.daily_snapshot_days makes ${child} keep less, which a newer version cannot do`,
    );
    await refusedAs(
      { version_policy: { daily_snapshot_days: 90, max_versions: 100 } },
      "version_policy.max_versions",
      "version_policy.max_versions keeps less, which a newer version cannot do",
    );
  });

  it("takes a version whose windows keep as much or more, by what they keep and not by their numbers", async () => {
    const name = `more${fresh()}`;
    await takes(name, 0, { retention_policy: { feed_days: 30 } });
    const wider: Policies[] = [
      // The instance's own defaults, named for the first time.
      {
        version_policy: {
          recent_days: 30,
          daily_snapshot_days: 90,
          weekly_snapshot_days: 365,
          max_versions: 500,
        },
        retention_policy: { feed_days: 31 },
      },
      {
        version_policy: { weekly_snapshot_days: 0 },
        retention_policy: { feed_days: null },
      },
    ];
    for (const [at, next] of wider.entries()) {
      await takes(name, at + 1, next);
      expect(await policies(thing(name))).toEqual(next);
    }
  });

  it("takes a window written with a fraction of zero as the whole number it is, in an update and in the jobs", async ({
    signal,
  }) => {
    const name = `fraction${fresh()}`;
    const top = {
      version_policy: { recent_days: 365, max_versions: 600 },
      retention_policy: { feed_days: 30 },
    };
    const below = { version_policy: { max_versions: 3 } };
    await takes(name, 0, top, below, withFractions);
    await takes(name, 1, top, below);
    await takes(name, 2, top, below, withFractions);

    const recent = await item(owner, thing(name));
    await update(owner, recent, 5);
    const capped = await item(owner, part(name));
    await update(owner, capped, 5);
    const fed = await owner.createItem({
      type: thing(name),
      tier: "feed",
      properties: { title: "expires" },
    });
    expect(fed.status, JSON.stringify(fed.error)).toBe(201);

    await movedClock(server).advance(40 * DAY_MS);
    await thin(server, signal);
    await runJob(server, "feed-expiry", signal);
    expect(await history(owner, recent)).toHaveLength(5);
    expect(await history(owner, capped)).toHaveLength(3);
    expect((await owner.getItem(fed.data.item.id, "any")).data.item.state).toBe(
      "trashed",
    );
  });
});
