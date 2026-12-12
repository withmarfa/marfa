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

export interface RegisteredConnectorOptions {
  label?: string;
  register?:
    false | { name?: string; description?: string; read_only_types?: string[] };
  keyChanges?: Partial<ApiKeyRequest>;
  connector?: Record<string, unknown>;
  source?: string;
  types?: Record<string, unknown>[];
}

export interface RegisteredConnector {
  client: MarfaClient;
  key: string;
  keyId: string;
  source: string;
  plugin: string;
  type: string;
  /** The bundle installed, for a test that sends a newer version of it. */
  bundle: Record<string, unknown>;
  readonly host: MarfaClient;
  hostId: string;
  registration: ConnectorRow | null;
  id: string;
  register(input?: {
    name?: string;
    description?: string;
    read_only_types?: string[];
  }): Promise<ConnectorRow>;
  remint(
    changes?: Partial<ApiKeyRequest>,
  ): Promise<{ client: MarfaClient; key: string; keyId: string }>;
  remove(): Promise<void>;
}

export interface ConnectorTarget {
  apiUrl: () => string;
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
  const types = options.types ?? [
    {
      id: type,
      description: "An entry a service holds.",
      fields: { note: { type: "string" } },
    },
  ];

  const bundle = {
    format: 1,
    name: plugin,
    title: "Entries",
    description: `Entries for the ${label} fixture.`,
    mark: "lucide:rss",
    maker: "Marfa",
    marfa: "0.0.1",
    version: "1.0.0",
    types,
    edge_types: [],
    connector: {
      source,
      source_name: "Example service",
      source_mark: "lucide:rss",
      kinds: [{ name: "entry", type, direction: "in" }],
      runs: { on: "host" },
      ...options.connector,
    },
  };
  const installed = await owner.installPlugin(bundle);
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
    bundle,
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
