import { randomUUID } from "node:crypto";
import { afterEach, describe, expect, it } from "vitest";
import { ownerOf } from "../../utils/backups.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
  stopFreshServers,
} from "../../utils/fresh-server.js";
import {
  CAPTURE_V1,
  startFaultSinks,
  type FaultSinks,
} from "../../utils/fault-sinks.js";
import { clientsFor, everythingClient } from "../../utils/own-blob-server.js";
import { pause } from "../../utils/slow-body.js";
import { pollUntil } from "../../utils/wait.js";

// A server of its own for each case, with a receiver the fixture runs. A stop sends what the server holds, so each case reads what arrived once the server has stopped.
const receivers: { close(): Promise<void> }[] = [];

afterEach(async () => {
  await stopFreshServers();
  for (const sinks of receivers.splice(0)) await sinks.close();
}, 3 * FRESH_SERVER_TIMEOUT_MS);

const BUDGET = 3 * FRESH_SERVER_TIMEOUT_MS;

async function receiver(): Promise<FaultSinks> {
  const sinks = await startFaultSinks();
  receivers.push(sinks);
  return sinks;
}

function boot(
  name: string,
  env: Record<string, string> = {},
): Promise<FreshServer> {
  return bootFreshServer(name, {
    // Every trace, so a request that succeeds is exported too.
    MARFA_OTEL_SAMPLE_RATIO: "1",
    ...env,
  });
}

async function configure(
  server: FreshServer,
  changes: Record<string, unknown>,
): Promise<{ status: number; text: string }> {
  const answer = await fetch(`${server.apiUrl}/config`, {
    method: "PATCH",
    headers: {
      Authorization: `Bearer ${server.managementKey}`,
      "Content-Type": "application/json",
    },
    body: JSON.stringify(changes),
  });
  return { status: answer.status, text: await answer.text() };
}

async function configured(
  server: FreshServer,
  changes: Record<string, unknown>,
): Promise<void> {
  const answer = await configure(server, changes);
  expect(answer.status, answer.text).toBe(200);
}

async function write(server: FreshServer, requestId: string): Promise<void> {
  const answer = await fetch(`${server.apiUrl}/items`, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${server.workingKey}`,
      "Content-Type": "application/json",
      "X-Request-ID": requestId,
    },
    body: JSON.stringify({ type: "core.note", properties: { body: "x" } }),
  });
  expect(answer.status).toBe(201);
}

async function fault(server: FreshServer, requestId: string): Promise<void> {
  await server.setFault("fail:audit=item.create");
  const answer = await fetch(`${server.apiUrl}/items`, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${server.workingKey}`,
      "Content-Type": "application/json",
      "X-Request-ID": requestId,
    },
    body: JSON.stringify({ type: "core.note", properties: { body: "x" } }),
  });
  await server.clearFault();
  expect(answer.status).toBe(500);
}

function carried(
  sinks: FaultSinks,
  signal: "traces" | "logs",
  requestId: string,
  name: string,
): (string | undefined)[] {
  return sinks.exports
    .filter(
      (post) =>
        post.signal === signal &&
        JSON.stringify(post.body).includes(`"${requestId}"`),
    )
    .map((post) => {
      const value = post.headers[name];
      return Array.isArray(value) ? value.join(",") : value;
    });
}

function exceptionOf(sinks: FaultSinks, requestId: string): boolean {
  type Batch = { batch: { properties?: { request_id?: unknown } }[] };
  return (sinks.trackedErrors as Batch[])
    .flatMap((post) => post.batch)
    .some((event) => event.properties?.request_id === requestId);
}

const PATHS = {
  traces: "/v1/traces",
  logs: "/v1/logs",
  exceptions: CAPTURE_V1,
} as const;
const TRIES = 5;

/**
 * The request ids of a fault whose record of `kind` was sent before `to` was written, and of one whose record was held as it was.
 *
 * A sender posts one batch at a time, so what is queued while its post goes unanswered is held. It gives a post up after a time of its own, so a try counts only where the post still waited once the change was answered.
 */
async function heldAtChange(
  sinks: FaultSinks,
  server: FreshServer,
  kind: keyof typeof PATHS,
  from: Record<string, unknown>,
  to: Record<string, unknown>,
  signal: AbortSignal,
): Promise<{ sent: string; held: string }> {
  for (let tried = 0; tried < TRIES; tried += 1) {
    await configured(server, from);
    const { posts, release } = sinks.withhold();
    const [sent, held] = [`sent-${randomUUID()}`, `held-${randomUUID()}`];
    await fault(server, sent);
    const post = await pollUntil(
      `a post of ${kind}`,
      () =>
        posts().find(
          ({ path, text }) =>
            path.startsWith(PATHS[kind]) && text.includes(sent),
        ),
      signal,
      20,
    );
    await fault(server, held);
    await configured(server, to);
    // A connection closed before the answer is seen as closed only once the event loop has polled again.
    await pause(20);
    const waited = !post.left;
    release();
    if (waited) return { sent, held };
  }
  throw new Error(
    `no post of ${kind} was held through a change in ${String(TRIES)} tries: this machine is too slow for the time the server gives a post`,
  );
}

describe("the telemetry settings", () => {
  it(
    "send the next trace and log record with the endpoint and headers a write to /config just set, with no restart, and drop those queued before it",
    async ({ signal: aborted }) => {
      const sinks = await receiver();
      const origin = sinks.serverEnv().MARFA_OTEL_EXPORTER_OTLP_ENDPOINT!;
      const server = await boot("telemetry-settings-follow");
      const unset = `unset-${randomUUID()}`;
      await write(server, unset);
      await configured(server, {
        otel_exporter_otlp_endpoint: origin,
        otel_exporter_otlp_headers: "authorization=Bearer%20one,x-team=core",
        otel_exporter_otlp_logs_headers: "x-team=logs",
      });
      const token = (name: string) => ({
        otel_exporter_otlp_headers: `authorization=Bearer%20${name},x-team=core`,
      });
      const first = {
        traces: await heldAtChange(
          sinks,
          server,
          "traces",
          token("one"),
          token("two"),
          aborted,
        ),
        logs: await heldAtChange(
          sinks,
          server,
          "logs",
          token("one"),
          token("two"),
          aborted,
        ),
      };
      const second = `second-${randomUUID()}`;
      await write(server, second);
      await server.stop();

      // The witness: the write after the change, held until the stop, arrives.
      for (const signal of ["traces", "logs"] as const) {
        expect(carried(sinks, signal, second, "authorization")).toEqual([
          "Bearer two",
        ]);
      }
      expect(carried(sinks, "traces", second, "x-team")).toEqual(["core"]);
      expect(carried(sinks, "logs", second, "x-team")).toEqual(["logs"]);
      for (const signal of ["traces", "logs"] as const) {
        expect(carried(sinks, signal, unset, "authorization")).toEqual([]);
        const { sent, held } = first[signal];
        expect(carried(sinks, signal, held, "authorization")).toEqual([]);
        expect(new Set(carried(sinks, signal, sent, "authorization"))).toEqual(
          new Set(["Bearer one"]),
        );
      }
    },
    BUDGET,
  );

  it(
    "send nothing while telemetry_enabled is false, drop what was queued before it went off, and send again once it is true, with no setting written again",
    async ({ signal: aborted }) => {
      const sinks = await receiver();
      const server = await boot("telemetry-settings-switch", sinks.serverEnv());
      const queued: Record<string, string> = {};
      for (const kind of ["traces", "logs", "exceptions"] as const) {
        const { held } = await heldAtChange(
          sinks,
          server,
          kind,
          { telemetry_enabled: true },
          { telemetry_enabled: false },
          aborted,
        );
        queued[kind] = held;
      }
      const off = `switched-off-${randomUUID()}`;
      await fault(server, off);
      await configured(server, { telemetry_enabled: true });
      const on = `switched-on-${randomUUID()}`;
      await fault(server, on);
      await server.stop();

      // The witness: the same fault, once the switch is on, sends all three.
      expect(carried(sinks, "traces", on, "content-type")).not.toEqual([]);
      expect(carried(sinks, "logs", on, "content-type")).not.toEqual([]);
      expect(exceptionOf(sinks, on)).toBe(true);
      expect(carried(sinks, "traces", off, "content-type")).toEqual([]);
      expect(carried(sinks, "logs", off, "content-type")).toEqual([]);
      expect(exceptionOf(sinks, off)).toBe(false);
      for (const signal of ["traces", "logs"] as const) {
        expect(carried(sinks, signal, queued[signal]!, "content-type")).toEqual(
          [],
        );
      }
      expect(exceptionOf(sinks, queued.exceptions!)).toBe(false);
    },
    BUDGET,
  );

  it(
    "send as the stored settings say whatever OTEL_* variables the environment sets, and warn of each by name",
    async () => {
      const sinks = await receiver();
      const planted = await receiver();
      const plantedOrigin =
        planted.serverEnv().MARFA_OTEL_EXPORTER_OTLP_ENDPOINT!;
      const plantedValue = `planted-${randomUUID()}`;
      const variables: Record<string, string> = {
        OTEL_SDK_DISABLED: "true",
        OTEL_EXPORTER_OTLP_ENDPOINT: plantedOrigin,
        OTEL_EXPORTER_OTLP_HEADERS: `authorization=${plantedValue},content-type=application/x-planted`,
        OTEL_EXPORTER_OTLP_TRACES_HEADERS: `x-planted=${plantedValue},content-type=application/x-planted`,
        OTEL_TRACES_SAMPLER: "always_off",
        OTEL_SPAN_ATTRIBUTE_COUNT_LIMIT: "0",
        OTEL_SERVICE_NAME: plantedValue,
        OTEL_RESOURCE_ATTRIBUTES: `team=${plantedValue}`,
      };
      const server = await boot("telemetry-settings-environment", {
        ...sinks.serverEnv(),
        MARFA_OTEL_EXPORTER_OTLP_HEADERS: "authorization=stored",
        ...variables,
      });
      const requestId = `planted-around-${randomUUID()}`;
      await fault(server, requestId);
      const log = await server.output();
      await server.stop();

      // The witness: the stored settings send all three, so a planted one
      // that took their place would show.
      for (const signal of ["traces", "logs"] as const) {
        expect(carried(sinks, signal, requestId, "authorization")).toEqual([
          "stored",
        ]);
        expect(carried(sinks, signal, requestId, "x-planted")).toEqual([
          undefined,
        ]);
        expect(carried(sinks, signal, requestId, "content-type")).toEqual([
          "application/json",
        ]);
      }
      expect(exceptionOf(sinks, requestId)).toBe(true);
      const exported = JSON.stringify(sinks.exports.map((post) => post.body));
      expect(exported).toContain("marfa.request_id");
      expect(exported).not.toContain(plantedValue);
      expect(JSON.stringify(sinks.sentExceptions())).not.toContain(
        plantedValue,
      );
      expect(planted.exports).toEqual([]);
      expect(planted.trackedErrors).toEqual([]);

      const warned = log
        .split("\n")
        .filter((line) => line.startsWith("{"))
        .map((line) => JSON.parse(line) as Record<string, unknown>)
        .filter((line) => line.level === "warn");
      for (const name of Object.keys(variables)) {
        expect(
          warned.filter((line) => line.setting === name),
          name,
        ).toHaveLength(1);
      }
      expect(log).not.toContain(plantedValue);
    },
    BUDGET,
  );

  it(
    "refuse a signal endpoint without the base, and a value outside its rule, without repeating a secret",
    async () => {
      const server = await boot("telemetry-settings-refused");
      const alone = await configure(server, {
        otel_exporter_otlp_traces_endpoint: "https://hush.example.test/in",
      });
      expect(alone.status).toBe(400);
      expect(alone.text).toContain("validation_error");
      expect(alone.text).toContain("otel_exporter_otlp_traces_endpoint");
      expect(alone.text).not.toContain("hush");
      const metricsAlone = await configure(server, {
        otel_exporter_otlp_metrics_endpoint: "https://hush.example.test/in",
      });
      expect(metricsAlone.status).toBe(400);
      expect(metricsAlone.text).toContain(
        "otel_exporter_otlp_metrics_endpoint",
      );
      expect(metricsAlone.text).not.toContain("hush");

      for (const [key, value] of [
        ["otel_exporter_otlp_endpoint", "ftp://hush.example.test"],
        ["otel_exporter_otlp_endpoint", "hush.example.test:4318"],
        ["otel_exporter_otlp_logs_endpoint", "not a url hush"],
        ["otel_exporter_otlp_metrics_endpoint", "not a url hush"],
        ["otel_exporter_otlp_headers", "authorization=hush%zz"],
        ["otel_exporter_otlp_traces_headers", "hush"],
        ["otel_exporter_otlp_logs_headers", " authorization=hush"],
        ["otel_exporter_otlp_metrics_headers", "hush"],
        ["otel_resource_attributes", "team"],
        ["otel_sample_ratio", 1.0001],
        ["otel_sample_ratio", -0.5],
        ["otel_sample_ratio", "0.5"],
      ] as const) {
        const refused = await configure(server, { [key]: value });
        expect(refused.status, `${key} ${String(value)}`).toBe(400);
        expect(refused.text).toContain("validation_error");
        expect(refused.text).toContain(key);
        expect(refused.text).not.toContain("hush");
      }

      // The witness: the same settings, inside their rules and with the base,
      // are taken, and the signal's endpoint cannot outlive the base.
      await configured(server, {
        otel_exporter_otlp_endpoint: "https://collector.example.test/?t=hush",
        otel_exporter_otlp_traces_endpoint: "https://hush.example.test/in",
        otel_exporter_otlp_headers: "authorization=Bearer%20hush",
        otel_resource_attributes: "team=a%20b",
        otel_sample_ratio: 0.25,
      });
      const orphaned = await configure(server, {
        otel_exporter_otlp_endpoint: null,
      });
      expect(orphaned.status).toBe(400);
      expect(orphaned.text).toContain("otel_exporter_otlp_endpoint");
      expect(orphaned.text).not.toContain("hush");
      await configured(server, {
        otel_exporter_otlp_endpoint: null,
        otel_exporter_otlp_traces_endpoint: null,
      });
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "restore with telemetry off and say so, and send again once the settings are set again, with no restart",
    async () => {
      const sinks = await receiver();
      const origin = sinks.serverEnv().MARFA_OTEL_EXPORTER_OTLP_ENDPOINT!;
      const from = await boot("telemetry-settings-restore-origin");
      await configured(from, {
        otel_exporter_otlp_endpoint: origin,
        otel_exporter_otlp_headers: "authorization=Bearer%20archived",
      });
      const archive = await (
        await everythingClient(from)
      ).exportArchive({ state: "any", files: "false" });
      expect(archive.status).toBe(200);
      await from.stop();

      const target = await boot("telemetry-settings-restore-target");
      const restored = await ownerOf(target).restoreArchive(
        new Uint8Array(archive.data),
      );
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      const keys = [
        "otel_exporter_otlp_endpoint",
        "otel_exporter_otlp_headers",
      ];
      expect(restored.data.secrets_to_set).toEqual(keys);
      const note = restored.data.not_restored.at(-1);
      expect(note?.kind).toBe("telemetry");
      for (const key of keys) expect(note?.message).toContain(key);
      const unsent = `restored-${randomUUID()}`;
      await write(target, unsent);

      const set = await clientsFor(target).operator.patchConfig({
        otel_exporter_otlp_endpoint: origin,
        otel_exporter_otlp_headers: "authorization=Bearer%20again",
      });
      expect(set.status, JSON.stringify(set.error)).toBe(200);
      const sent = `set-again-${randomUUID()}`;
      await write(target, sent);
      await target.stop();

      // The witness: the write once the settings are set again arrives.
      expect(carried(sinks, "traces", sent, "authorization")).toEqual([
        "Bearer again",
      ]);
      expect(carried(sinks, "traces", unsent, "authorization")).toEqual([]);
      expect(carried(sinks, "logs", unsent, "authorization")).toEqual([]);
    },
    BUDGET,
  );
});

const HEADERS = {
  general: "otel_exporter_otlp_headers",
  traces: "otel_exporter_otlp_traces_headers",
  logs: "otel_exporter_otlp_logs_headers",
  metrics: "otel_exporter_otlp_metrics_headers",
} as const;

async function call(
  server: FreshServer,
  method: "PATCH" | "PUT",
  body: Record<string, unknown>,
): Promise<{ status: number; text: string; set: string[] }> {
  const answer = await fetch(`${server.apiUrl}/config`, {
    method,
    headers: {
      Authorization: `Bearer ${server.managementKey}`,
      "Content-Type": "application/json",
    },
    body: JSON.stringify(body),
  });
  const text = await answer.text();
  const { secrets_set } = JSON.parse(text) as { secrets_set?: string[] };
  return { status: answer.status, text, set: secrets_set ?? [] };
}

describe("the OTLP headers", () => {
  it(
    "reach the address they were set for and never one a later write moves an endpoint to, and that write's answer and audit entry say they were removed",
    async ({ signal }) => {
      const first = await receiver();
      const second = await receiver();
      const at = (sinks: FaultSinks) =>
        sinks.serverEnv().MARFA_OTEL_EXPORTER_OTLP_ENDPOINT!;
      const server = await boot("telemetry-settings-moved");
      const secret = `secret-${randomUUID()}`;
      await configured(server, {
        otel_exporter_otlp_endpoint: at(first),
        [HEADERS.general]: `authorization=${secret}-general`,
        [HEADERS.traces]: `x-key=${secret}-traces`,
        [HEADERS.logs]: `x-key=${secret}-logs`,
        [HEADERS.metrics]: `x-key=${secret}-metrics`,
      });
      const before = `before-${randomUUID()}`;
      await write(server, before);
      // The witness: the first receiver is sent the headers.
      for (const kind of ["traces", "logs"] as const) {
        await pollUntil(
          `the ${kind} of ${before}`,
          () => carried(first, kind, before, "x-key")[0],
          signal,
        );
        expect(carried(first, kind, before, "authorization")).toEqual([
          `${secret}-general`,
        ]);
        expect(carried(first, kind, before, "x-key")).toEqual([
          `${secret}-${kind}`,
        ]);
      }

      const moved = await call(server, "PATCH", {
        otel_exporter_otlp_endpoint: at(second),
      });
      expect(moved.status, moved.text).toBe(200);
      expect(moved.set).toContain("otel_exporter_otlp_endpoint");
      for (const key of Object.values(HEADERS)) {
        expect(moved.set).not.toContain(key);
      }
      const audit = await (
        await everythingClient(server)
      ).listAudit({ limit: 200 });
      expect(audit.status, JSON.stringify(audit.error)).toBe(200);
      const [entry] = (
        audit.data.data as unknown as Record<string, any>[]
      ).filter(({ action }) => action === "config.update");
      expect(entry!.details.fields).toEqual(
        ["otel_exporter_otlp_endpoint", ...Object.values(HEADERS)].sort(),
      );

      const after = `after-${randomUUID()}`;
      await write(server, after);
      await server.stop();
      for (const kind of ["traces", "logs"] as const) {
        expect(carried(second, kind, after, "content-type")).toEqual([
          "application/json",
        ]);
      }
      expect(second.metrics).not.toEqual([]);
      expect(
        JSON.stringify(second.exports.map((post) => post.headers)),
      ).not.toContain(secret);
    },
    BUDGET,
  );

  it(
    "are removed by a PATCH or a PUT that would send one to a scheme, host or port it was not sent to, whatever telemetry_enabled says, unless the write sets them, and kept through any other change",
    async () => {
      const server = await boot("telemetry-settings-origins");
      const base = "https://one.example.test/otlp";
      const start = {
        otel_exporter_otlp_endpoint: base,
        otel_exporter_otlp_traces_endpoint: null,
        otel_exporter_otlp_logs_endpoint: null,
        otel_exporter_otlp_metrics_endpoint: null,
        [HEADERS.general]: "authorization=general",
        [HEADERS.traces]: "x-key=traces",
        [HEADERS.logs]: "x-key=logs",
        [HEADERS.metrics]: "x-key=metrics",
      };
      const every = Object.values(HEADERS);
      const cases: [string, Record<string, string>, string[]][] = [
        ["restated", { otel_exporter_otlp_endpoint: base }, every],
        [
          "another path and query, the port spelled out",
          {
            otel_exporter_otlp_endpoint:
              "https://ONE.example.test:443/other?t=1",
          },
          every,
        ],
        [
          "a signal's own endpoint on the same origin",
          {
            otel_exporter_otlp_traces_endpoint:
              "https://one.example.test/traces",
          },
          every,
        ],
        [
          "another scheme",
          { otel_exporter_otlp_endpoint: "http://one.example.test/otlp" },
          [],
        ],
        [
          "another host",
          { otel_exporter_otlp_endpoint: "https://two.example.test/otlp" },
          [],
        ],
        [
          "another port",
          { otel_exporter_otlp_endpoint: "https://one.example.test:4318/otlp" },
          [],
        ],
        [
          "a signal's own endpoint elsewhere",
          { otel_exporter_otlp_logs_endpoint: "https://two.example.test/logs" },
          [HEADERS.traces, HEADERS.metrics],
        ],
        [
          "one of them set in the same write",
          {
            otel_exporter_otlp_endpoint: "https://two.example.test/otlp",
            [HEADERS.general]: "authorization=for-two",
          },
          [HEADERS.general],
        ],
      ];
      for (const method of ["PATCH", "PUT"] as const) {
        for (const [label, changes, kept] of cases) {
          await configured(server, start);
          const answer = await call(server, method, changes);
          expect(answer.status, `${method} ${label} ${answer.text}`).toBe(200);
          expect(
            answer.set.filter((key) => (every as string[]).includes(key)),
            `${method} ${label}`,
          ).toEqual(every.filter((key) => kept.includes(key)));
        }
      }

      // A signal's own endpoint gone, its headers would follow the base; a general header one of its own replaced would go to its endpoint.
      const apart = {
        ...start,
        otel_exporter_otlp_traces_endpoint: "https://two.example.test/traces",
        [HEADERS.traces]: "authorization=traces",
      };
      for (const [changes, gone] of [
        [{ otel_exporter_otlp_traces_endpoint: null }, HEADERS.traces],
        [{ [HEADERS.traces]: null }, HEADERS.general],
      ] as const) {
        await configured(server, apart);
        const answer = await call(server, "PATCH", changes);
        expect(answer.status, answer.text).toBe(200);
        const left = every.filter(
          (key) => key !== gone && !Object.keys(changes).includes(key),
        );
        expect(answer.set, gone).not.toContain(gone);
        expect(answer.set, gone).toEqual(expect.arrayContaining(left));
      }

      // Off, moved and on again sends nothing the move did not.
      await configured(server, start);
      await configured(server, { telemetry_enabled: false });
      const quiet = await call(server, "PATCH", {
        otel_exporter_otlp_endpoint: "https://two.example.test/otlp",
      });
      expect(quiet.set).not.toContain(HEADERS.general);
      await configured(server, { telemetry_enabled: true });

      // A removed endpoint keeps them, and the one set after it is an address they were not sent to.
      await configured(server, start);
      const unset = await call(server, "PATCH", {
        otel_exporter_otlp_endpoint: null,
      });
      expect(unset.set).toEqual(expect.arrayContaining(every));
      const again = await call(server, "PATCH", {
        otel_exporter_otlp_endpoint: base,
      });
      for (const key of every) expect(again.set).not.toContain(key);
    },
    BUDGET,
  );
});
