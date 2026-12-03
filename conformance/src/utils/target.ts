/** Actions reads a workflow command to the end of its line and unescapes `%`, so each value is escaped and each of its lines registered too: a log prints a value with a line break one line at a time. */
export function maskInActions(...values: string[]): void {
  if (process.env.GITHUB_ACTIONS !== "true") return;
  const masks = new Set<string>();
  for (const value of values) {
    masks.add(value);
    for (const line of value.split(/\r\n|\r|\n/)) masks.add(line);
  }
  for (const mask of masks) {
    if (mask.length > 0) console.log(`::add-mask::${escapeCommandData(mask)}`);
  }
}

function escapeCommandData(value: string): string {
  return value
    .replaceAll("%", "%25")
    .replaceAll("\r", "%0D")
    .replaceAll("\n", "%0A");
}

export const TEST_OWNER = {
  username: "conformance-owner",
  password: "conformance owner password",
};

export function redactSetupProof(log: string): string {
  return log
    .replace(/(setup|recovery) code: [A-Z2-7-]+/g, "$1 code: [redacted]")
    .replace(/handoff=[0-9a-f]+/g, "handoff=[redacted]");
}

export interface TargetCredentials {
  apiKey: string;
  managementKey: string;
  controlSocket: string;
  ownerCookie?: string;
  authSecret?: string;
}

export function renderEnvFile(
  apiUrl: string,
  credentials: TargetCredentials,
  blobPath?: string,
  statusLogs?: string,
): string {
  return [
    `MARFA_API_URL=${apiUrl}`,
    `MARFA_API_KEY=${credentials.apiKey}`,
    `MARFA_MANAGEMENT_KEY=${credentials.managementKey}`,
    `MARFA_CONTROL_SOCKET=${credentials.controlSocket}`,
    ...(credentials.ownerCookie === undefined
      ? []
      : [`MARFA_OWNER_COOKIE=${credentials.ownerCookie}`]),
    ...(credentials.authSecret === undefined
      ? []
      : [`MARFA_FIXTURE_AUTH_SECRET=${credentials.authSecret}`]),
    ...(blobPath === undefined ? [] : [`MARFA_BLOB_PATH=${blobPath}`]),
    ...(statusLogs === undefined ? [] : [`MARFA_STATUS_LOGS=${statusLogs}`]),
    "",
  ].join("\n");
}

export function parseEnvFile(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of text.split("\n")) {
    const eq = line.indexOf("=");
    if (eq <= 0) continue;
    out[line.slice(0, eq)] = line.slice(eq + 1);
  }
  return out;
}
