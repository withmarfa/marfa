import { randomUUID } from "node:crypto";
import { expect } from "vitest";
import { MarfaClient } from "../client/api.js";
import type {
  ApiKeyRequest,
  ConnectorRow,
  TestContext,
} from "../client/types.js";
import type { FreshServer } from "./fresh-server.js";
import { getOwnerClient, requireApiUrl, trackKey, trackType } from "./setup.js";

/**
 * A connector registers only with the key a connector host minted for an
 * installed plugin's connector. This is the one way a fixture gets such a
 * key: it installs a plugin of its own whose connector writes one type, links
 * a connector host, assigns the connector to it and has the host mint the
 * key. Every name holds a part no earlier run used, so a file runs again on
 * the same server.
 */

export interface RegisteredConnectorOptions {
  /** What the plugin and its types are named after; the registration's name unless `register` says. */
  label?: string;
  /**
   * What to register with. `false` leaves the key unregistered. Omitted, the
   * key registers under the label.
   */
  register?:
    false | { name?: string; description?: string; read_only_types?: string[] };
  /**
   * Applied to the minted key by the owner, for a fixture that needs a reach
   * or an expiry the mint does not give. A permission map named here is added
   * to the one the mint gave, so the key keeps the connector's own types.
   */
  keyChanges?: Partial<ApiKeyRequest>;
  /** Added to the connector section of the plugin's bundle. */
  connector?: Record<string, unknown>;
  /** The `source` of the connector, which every item the key writes carries. */
  source?: string;
}

export interface RegisteredConnector {
  /** Bears the key the connector host minted. */
  client: MarfaClient;
  key: string;
  keyId: string;
  /** The connector's source: the key's own, and the root of the plugin's types. */
  source: string;
  plugin: string;
  /** The one type the plugin's connector writes. */
  type: string;
  readonly host: MarfaClient;
  hostId: string;
  /** The registration, or `null` while the key holds none. */
  registration: ConnectorRow | null;
  /** The registration's `id`; empty while the key holds none. */
  id: string;
  /** Registers the key, answering `201` for the first time and `200` after. */
  register(input?: {
    name?: string;
    description?: string;
    read_only_types?: string[];
  }): Promise<ConnectorRow>;
  /**
   * Has the host mint the plugin's key again, which revokes this one, and
   * gives the new key what `keyChanges` gave the first, or `changes` where
   * named. The new key holds no registration.
   */
  remint(
    changes?: Partial<ApiKeyRequest>,
  ): Promise<{ client: MarfaClient; key: string; keyId: string }>;
  /** Removes the plugin, which revokes the key and removes its registration, then the host. */
  remove(): Promise<void>;
}

export interface ConnectorTarget {
  /** Read at each call, since a server that restarts may answer at another address. */
  apiUrl: () => string;
  /** Local authority: installs the plugin, links the host and assigns the connector. */
  owner: () => MarfaClient;
}

function part(): string {
  return randomUUID().replaceAll("-", "").slice(0, 10);
}

const MAPS = [
  "type_permissions",
  "edge_permissions",
  "extension_permissions",
  "metadata_permissions",
  "profile_permissions",
] as const;

async function widen(
  owner: MarfaClient,
  keyed: MarfaClient,
  keyId: string,
  changes: Partial<ApiKeyRequest> | undefined,
): Promise<void> {
  if (!changes || Object.keys(changes).length === 0) return;
  const held = await keyed.getCurrentKey();
  expect(held.status, JSON.stringify(held.error)).toBe(200);
  const body: Partial<ApiKeyRequest> = { ...changes };
  for (const map of MAPS) {
    const named = changes[map];
    if (named) body[map] = { ...(held.data[map] ?? {}), ...named };
  }
  const changed = await owner.updateKey(keyId, body);
  expect(changed.status, JSON.stringify(changed.error)).toBe(200);
}

export async function registeredConnector(
  target: ConnectorTarget,
  options: RegisteredConnectorOptions = {},
): Promise<RegisteredConnector> {
  const owner = target.owner();
  const label = options.label ?? "connector";
  const unique = part();
  const plugin = `cx-${unique}`;
  const root = `cx${unique}`;
  const source = options.source ?? `cx-${unique}`;
  const type = `${root}.entry`;

  const installed = await owner.installPlugin({
    format: 1,
    name: plugin,
    title: "Entries",
    description: `Entries for the ${label} fixture.`,
    mark: "lucide:rss",
    maker: "Marfa",
    marfa: "0.0.1",
    version: "1.0.0",
    types: [
      {
        id: type,
        description: "An entry a service holds.",
        fields: { note: { type: "string" } },
      },
    ],
    edge_types: [],
    connector: {
      source,
      source_name: "Example service",
      source_mark: "lucide:rss",
      kinds: [{ name: "entry", type, direction: "in" }],
      runs: { on: "host" },
      ...options.connector,
    },
  });
  expect(installed.status, JSON.stringify(installed.error)).toBe(201);

  const made = await owner.createConnectorHost(`host-${unique}`);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  const hostId = made.data.host.id as string;
  const redeemed = await owner.redeemConnectorLink({ code: made.data.code });
  expect(redeemed.status, JSON.stringify(redeemed.error)).toBe(201);
  const hostKey = redeemed.data.key as string;
  const hostClient = () =>
    new MarfaClient({ baseUrl: target.apiUrl(), apiKey: hostKey });
  const assigned = await owner.assignConnector(plugin, hostId);
  expect(assigned.status, JSON.stringify(assigned.error)).toBe(200);
  const minted = await hostClient().mintConnectorKey(plugin);
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  const keyId = minted.data.key_id as string;
  const client = new MarfaClient({
    baseUrl: target.apiUrl(),
    apiKey: minted.data.key,
  });
  await widen(owner, client, keyId, options.keyChanges);

  const connector: RegisteredConnector = {
    client,
    key: minted.data.key,
    keyId,
    source: minted.data.source,
    plugin,
    type,
    get host() {
      return hostClient();
    },
    hostId,
    registration: null,
    id: "",
    async register(input = {}) {
      const answer = await client.registerConnector({
        name: input.name ?? label,
        description: input.description,
        read_only_types: input.read_only_types,
      });
      expect([200, 201], JSON.stringify(answer.error)).toContain(answer.status);
      connector.registration = answer.data;
      connector.id = answer.data.id;
      return answer.data;
    },
    async remint(changes = options.keyChanges) {
      const again = await hostClient().mintConnectorKey(plugin);
      expect(again.status, JSON.stringify(again.error)).toBe(201);
      const id = again.data.key_id as string;
      const next = new MarfaClient({
        baseUrl: target.apiUrl(),
        apiKey: again.data.key,
      });
      await widen(target.owner(), next, id, changes);
      return {
        client: next,
        key: again.data.key as string,
        keyId: id,
      };
    },
    async remove() {
      await target.owner().removePlugin(plugin);
      await target.owner().removeConnectorHost(hostId);
    },
  };
  if (options.register !== false) {
    await connector.register(options.register ?? {});
  }
  return connector;
}

/**
 * A connector for a fixture on the shared server. The key and the plugin are
 * tracked, so `cleanup` removes the registration, the plugin and its host and
 * revokes the key, and the plugin's type is deleted with the file's own.
 */
export async function connectorFor(
  ctx: TestContext,
  label: string,
  options: RegisteredConnectorOptions = {},
): Promise<RegisteredConnector> {
  const owner = getOwnerClient();
  const connector = await registeredConnector(
    { apiUrl: requireApiUrl, owner: () => owner },
    { ...options, label },
  );
  trackKey(ctx, connector.keyId);
  trackType(ctx, connector.type, owner);
  (ctx.trackedConnectors ??= []).push({
    plugin: connector.plugin,
    host: connector.hostId,
  });
  return connector;
}

/** A connector for a fixture that boots a server of its own, which it stops at the end. */
export async function connectorOn(
  server: Pick<FreshServer, "apiUrl" | "controlSocket">,
  label: string,
  options: RegisteredConnectorOptions = {},
): Promise<RegisteredConnector> {
  return registeredConnector(
    {
      apiUrl: () => server.apiUrl,
      owner: () =>
        new MarfaClient({
          baseUrl: server.apiUrl,
          controlSocket: server.controlSocket,
        }),
    },
    { ...options, label },
  );
}

/**
 * Keys for sources, for a fixture that hands a source from one key to the
 * next: the first key for a source is its plugin's first mint, and each later
 * one is the connector host's next mint, which revokes the one before.
 */
export function connectorKeys(
  server: Pick<FreshServer, "apiUrl" | "controlSocket">,
  label: string,
): (
  source: string,
  changes?: Partial<ApiKeyRequest>,
) => Promise<{ id: string; key: string; client: MarfaClient }> {
  const held = new Map<string, RegisteredConnector>();
  return async (source, changes = {}) => {
    const earlier = held.get(source);
    if (earlier === undefined) {
      const made = await connectorOn(server, label, {
        register: false,
        source,
        keyChanges: changes,
      });
      held.set(source, made);
      return { id: made.keyId, key: made.key, client: made.client };
    }
    const next = await earlier.remint(changes);
    return { id: next.keyId, key: next.key, client: next.client };
  };
}
