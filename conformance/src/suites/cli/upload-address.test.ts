import { afterAll, beforeAll, expect, it } from "vitest";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { pollUntil } from "../../utils/wait.js";
import { Cli, requireBinary } from "./harness.js";

// A server of its own, since the fetch time is a setting every file's fetches share.
const USUAL_ANSWER_BUDGET_MS = 90_000;
const BODY = "the minutes of the meeting";
const HASH = `sha256:${createHash("sha256").update(BODY).digest("hex")}`;

let server: FreshServer | undefined;
let cli: Cli;
let url: string;
let held: ServerResponse | undefined;
const dir = tempFolder("marfa-cli-upload-address-");
const asked: string[] = [];

const host = createServer((req, res) => {
  asked.push(req.url ?? "");
  res.setHeader("Content-Type", "application/pdf");
  res.setHeader("Content-Disposition", 'attachment; filename="minutes.pdf"');
  if (req.url === "/slow") held = res;
  else res.end(BODY);
});

beforeAll(async () => {
  server = await bootFreshServer("cli-upload-address");
  cli = new Cli(requireBinary(), server.apiUrl, server.workingKey);
  host.listen(0, "127.0.0.1");
  await once(host, "listening");
  const { port } = host.address() as AddressInfo;
  url = `http://files.test:${String(port)}`;
  await server.setFault("resolve:files.test=93.184.216.34>127.0.0.1");
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  host.closeAllConnections();
  host.close();
  rmSync(dir, { recursive: true, force: true });
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

it("has the server fetch a web address, and prints the answer an upload prints", async () => {
  const stored = await cli.json<Record<string, unknown>>([
    "blobs",
    "upload",
    `${url}/file`,
  ]);
  expect(stored).toEqual({
    hash: HASH,
    mime_type: "application/pdf",
    size_bytes: BODY.length,
    filename: "minutes.pdf",
  });
  const said = await cli.run(["blobs", "upload", `${url}/file`]);
  expect(said.code, said.stderr).toBe(0);
  expect(said.stdout).toContain(
    `stored ${HASH} (${String(BODY.length)} bytes, application/pdf)`,
  );
});

it("uploads a file whose name starts like a web address when its path starts with ./", async () => {
  mkdirSync(join(dir, "http:", "files.test"), { recursive: true });
  writeFileSync(join(dir, "http:", "files.test", "a.txt"), "a file on disk");
  const before = asked.length;
  const outcome = await cli.run(
    ["--json", "blobs", "upload", "./http://files.test/a.txt"],
    { cwd: dir },
  );
  expect(outcome.code, outcome.stderr).toBe(0);
  expect(JSON.parse(outcome.stdout)).toMatchObject({
    size_bytes: "a file on disk".length,
    mime_type: "text/plain",
  });
  expect(asked).toHaveLength(before);
});

it("refuses --mime-type beside a web address with usage, and sends nothing", async () => {
  const before = asked.length;
  const refused = await cli.refused([
    "blobs",
    "upload",
    `${url}/file`,
    "--mime-type",
    "text/plain",
  ]);
  expect(refused.code).toBe(2);
  expect(refused.envelope.error.code).toBe("usage");
  expect(asked).toHaveLength(before);
});

it("reports the reason a file was not fetched", async () => {
  const refused = await cli.refused([
    "blobs",
    "upload",
    "http://169.254.169.254/latest/meta-data",
  ]);
  expect(refused.code).toBe(1);
  expect(refused.envelope.error.server).toMatchObject({
    status: 409,
    code: "file_not_fetched",
    details: { reason: "not_public" },
  });
});

it("waits past its usual answer budget for a host the server is still waiting on", async ({
  signal,
}) => {
  const owner = new MarfaClient({
    baseUrl: server!.apiUrl,
    apiKey: server!.managementKey,
  });
  const set = await owner.patchConfig({ file_fetch_timeout_seconds: 600 });
  expect(set.status, JSON.stringify(set.error)).toBe(200);
  held = undefined;
  let ended = false;
  const pending = cli
    .run(["--json", "blobs", "upload", `${url}/slow`])
    .finally(() => {
      ended = true;
    });
  const answer = await pollUntil(
    "the fetch to reach the host",
    () => held,
    signal,
  );
  await new Promise((resolve) =>
    setTimeout(resolve, USUAL_ANSWER_BUDGET_MS + 5_000),
  );
  // The witness: a request that keeps to the usual budget has ended by now.
  expect(ended).toBe(false);
  answer.end(BODY);
  const outcome = await pending;
  expect(outcome.code, outcome.stderr).toBe(0);
  expect(JSON.parse(outcome.stdout)).toMatchObject({ hash: HASH });
}, 180_000);
