import {
  Client,
  StreamableHTTPClientTransport,
  type CallToolResult,
} from "@modelcontextprotocol/client";

export type McpRevision = "2026-07-28" | "2025-11-25";

export interface McpConnection {
  client: Client;
  methods: string[];
  close(): Promise<void>;
}

export async function connectMcp(
  apiUrl: string,
  credential: string,
  revision: McpRevision = "2026-07-28",
  path = "/mcp",
): Promise<McpConnection> {
  const methods: string[] = [];
  const client = new Client(
    { name: "marfa-conformance", version: "0.0.0" },
    {
      versionNegotiation: {
        mode: revision === "2025-11-25" ? "legacy" : { pin: revision },
      },
    },
  );
  const transport = new StreamableHTTPClientTransport(new URL(path, apiUrl), {
    requestInit: { headers: { Authorization: `Bearer ${credential}` } },
    fetch: async (url, init) => {
      if (typeof init?.body === "string") {
        const sent = JSON.parse(init.body) as { method?: string };
        if (typeof sent.method === "string") methods.push(sent.method);
      }
      return fetch(url, init);
    },
  });
  await client.connect(transport);
  return { client, methods, close: () => client.close() };
}

export async function toolNames(connection: McpConnection): Promise<string[]> {
  const { tools } = await connection.client.listTools();
  return tools.map((tool) => tool.name).sort();
}

export interface ToolAnswer {
  isError: boolean;
  body: Record<string, unknown>;
  text: string;
}

export async function callTool(
  connection: McpConnection,
  name: string,
  args: Record<string, unknown>,
): Promise<ToolAnswer> {
  const result = (await connection.client.callTool({
    name,
    arguments: args,
  })) as CallToolResult;
  const block = result.content[0];
  const text = block?.type === "text" ? block.text : "";
  let body: Record<string, unknown> = {};
  try {
    body = JSON.parse(text) as Record<string, unknown>;
  } catch {}
  return { isError: result.isError === true, body, text };
}

export function toolError(answer: ToolAnswer): Record<string, unknown> {
  if (!answer.isError) {
    throw new Error(`the tool succeeded: ${JSON.stringify(answer.body)}`);
  }
  return answer.body.error as Record<string, unknown>;
}

export function toolResult(answer: ToolAnswer): Record<string, unknown> {
  if (answer.isError) {
    throw new Error(`the tool failed: ${JSON.stringify(answer.body)}`);
  }
  return answer.body;
}

export const ALL_TOOLS = [
  "marfa_create",
  "marfa_delete",
  "marfa_find",
  "marfa_get",
  "marfa_overview",
  "marfa_read_rows",
  "marfa_update",
  "marfa_write_rows",
];

export const READ_TOOLS = [
  "marfa_find",
  "marfa_get",
  "marfa_overview",
  "marfa_read_rows",
];

export const SCHEMA_TOOLS = [
  "marfa_bulk_save",
  "marfa_export",
  "marfa_import",
  "marfa_move_items",
  "marfa_name_source",
  "marfa_save_type",
  "marfa_save_view",
  "marfa_search_docs",
  "marfa_sources",
  "marfa_transfer",
];

export const TRANSFER_READ_TOOLS = ["marfa_export", "marfa_transfer"];

export const EVERY_CREDENTIAL_SCHEMA_TOOLS = [
  "marfa_name_source",
  "marfa_search_docs",
  "marfa_sources",
];

const KEY_TOOLS = ["marfa_keys", "marfa_manage_key", "marfa_revoke_key"];

export const ADMIN_TOOLS_BY_PERMISSION: Readonly<Record<string, string[]>> = {
  "audit.read": ["marfa_audit"],
  "backups.manage": [
    "marfa_adopt_backup_folder",
    "marfa_backups",
    "marfa_restore_backup",
    "marfa_take_backup",
  ],
  "blobs.manage": ["marfa_files", "marfa_remove_file_copy"],
  "config.manage": ["marfa_change_settings", "marfa_settings"],
  "connectors.manage": [
    "marfa_connectors",
    "marfa_delete_connector",
    "marfa_health",
    "marfa_make_endpoint",
    "marfa_retire_endpoint",
  ],
  "grants.manage": [
    "marfa_app_data",
    "marfa_apps",
    "marfa_end_sign_in",
    "marfa_narrow_app",
  ],
  "instance.maintain": ["marfa_maintain", "marfa_update_server"],
  "instance.read": ["marfa_health"],
  "items.purge": ["marfa_purge", "marfa_trash"],
  "keys.manage": KEY_TOOLS,
  "keys.mint": KEY_TOOLS,
  "sign_ins.manage": [
    "marfa_end_sign_in",
    "marfa_rename_sign_in",
    "marfa_sign_ins",
  ],
  "webhooks.manage": ["marfa_manage_webhook", "marfa_webhooks"],
};

export const ADMIN_TOOLS = [
  ...new Set(Object.values(ADMIN_TOOLS_BY_PERMISSION).flat()),
].sort();

export function adminToolsFor(permissions: readonly string[]): string[] {
  return [
    ...new Set(
      permissions.flatMap(
        (permission) => ADMIN_TOOLS_BY_PERMISSION[permission] ?? [],
      ),
    ),
  ].sort();
}
