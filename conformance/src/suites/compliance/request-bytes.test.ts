import { randomUUID } from "node:crypto";
import {
  afterAll,
  beforeAll,
  describe,
  expect,
  it,
  onTestFinished,
} from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { controlRequest } from "../../utils/control-request.js";
import { operatorOf } from "../../utils/moved-clock.js";
import { clientsFor, DISK_ONLY } from "../../utils/own-blob-server.js";
import {
  heldRequest,
  pause,
  slowPost,
  type HeldRequest,
} from "../../utils/slow-body.js";
import { tuning } from "../../utils/tuning.js";

const DEADLINE_MS = 4000;
const ROOM_WAIT_MS = 3000;
const CREDENTIAL_BYTES = 64 * 1024 * 1024;
const BULK_CAP = 16 * 1024 * 1024;
const FILLS = CREDENTIAL_BYTES / BULK_CAP;
const MOST_VALUES = 4 * 1024 * 1024;

let server: FreshServer;

beforeAll(async () => {
  server = await bootFreshServer("request-bytes", {
    ...DISK_ONLY,
    ...tuning(
      `body_deadline_ms=${String(DEADLINE_MS)}`,
      `room_wait_ms=${String(ROOM_WAIT_MS)}`,
    ),
  });
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

function padded(body: unknown, bytes: number): string {
  const text = JSON.stringify(body);
  return `${text}${" ".repeat(bytes - text.length)}`;
}

const LARGEST = padded({ items: [] }, BULK_CAP);

function sending(key: string, path: string, body: string): HeldRequest {
  return heldRequest(
    server.apiUrl,
    "POST",
    path,
    {
      authorization: `Bearer ${key}`,
      "content-type": "application/json",
    },
    body,
  );
}

const bulk = (key: string) => sending(key, "/items/bulk", LARGEST);

/** Whether the server has asked for the body yet. */
function watched(held: HeldRequest): () => boolean {
  let asked = false;
  void held.asked.then((answer) => (asked = answer));
  return () => asked;
}

async function filled(key: string): Promise<HeldRequest[]> {
  const held = Array.from({ length: FILLS }, () => bulk(key));
  for (const request of held) expect(await request.asked).toBe(true);
  return held;
}

async function keyOf(label: string): Promise<string> {
  const minted = await controlRequest(server.controlSocket, "/keys", {
    method: "POST",
    body: {
      label,
      source: `request-bytes-${label}-${randomUUID()}`,
      type_permissions: { "core.note": "write" },
    },
  });
  expect(minted.status, JSON.stringify(minted.body)).toBe(201);
  return minted.body.key as string;
}

const NOTE = { type: "core.note", properties: { body: "queued" } };

/** Has one write hold the others up behind it, until what this returns is called. */
async function writesHeld(
  label: string,
  signal: AbortSignal,
): Promise<() => Promise<void>> {
  const other = await keyOf(label);
  await server.setFault("hold:bulk-page=1");
  onTestFinished(() => server.clearFault("hold:bulk-page"));
  const first = sending(
    other,
    "/items/bulk",
    JSON.stringify({ items: [NOTE] }),
  );
  first.send();
  await server.waitForHold("hold:bulk-page", signal);
  return async () => {
    await server.clearFault("hold:bulk-page");
    expect((await first.answered).status).toBe(200);
  };
}

/** The object, its two lists and the numbers. A body that names no such field is refused. */
const holding = (values: number) =>
  `{"items":[],"numbers":[${"1,".repeat(values - 4)}1]}`;

describe("the bodies of one credential's requests", () => {
  it("wait past 64 MiB for the earlier ones to be answered, with all of their time still to arrive, while another credential is answered", async () => {
    const [mine, other] = [await keyOf("waits"), await keyOf("other")];
    const [first, ...rest] = await filled(mine);
    const next = bulk(mine);
    const asked = watched(next);

    const others = bulk(other);
    expect(await others.asked).toBe(true);
    others.send();
    expect((await others.answered).status).toBe(200);
    await pause(DEADLINE_MS / 2);
    expect(asked()).toBe(false);

    first!.send();
    expect((await first!.answered).status).toBe(200);
    expect(await next.asked).toBe(true);
    // Longer after its head than the deadline, and not after its wait.
    await pause(DEADLINE_MS * 0.7);
    next.send();
    const taken = await next.answered;
    expect(taken.status, taken.body).toBe(200);
    for (const request of rest) request.breakOff();
  }, 30_000);

  it("are refused 429 rate_limited with Retry-After when they have waited too long for room", async () => {
    const mine = await keyOf("refused");
    const held = await filled(mine);
    const started = performance.now();
    const waits = bulk(mine);
    const refused = await waits.answered;
    expect(performance.now() - started).toBeGreaterThan(ROOM_WAIT_MS - 100);
    expect(refused.status, refused.body).toBe(429);
    expect(refused.headers["retry-after"]).toBe("5");
    expect(JSON.parse(refused.body)).toMatchObject({
      error: { code: "rate_limited", details: { retry_after_seconds: 5 } },
    });
    for (const request of held) request.breakOff();
  }, 30_000);

  it("give their bytes back when a request breaks off or is refused", async () => {
    const mine = await keyOf("returned");
    for (const request of await filled(mine)) request.breakOff();
    const again = await filled(mine);
    for (const request of again) {
      expect((await request.answered).status).toBe(408);
    }
    const last = await filled(mine);
    for (const request of last) request.breakOff();
  }, 30_000);

  it("keep their bytes while the write they ask for is still to run, though their clients have left", async ({
    signal,
  }) => {
    const mine = await keyOf("queued");
    const page = padded({ items: [NOTE] }, BULK_CAP);
    const letGo = await writesHeld("queued-first", signal);
    const queued = Array.from({ length: FILLS }, () =>
      sending(mine, "/items/bulk", page),
    );
    for (const request of queued) request.send();
    await server.waitForQueuedWrite("items.bulk", signal, FILLS);
    for (const request of queued) request.breakOff();

    const next = bulk(mine);
    const asked = watched(next);
    await pause(ROOM_WAIT_MS / 3);
    expect(asked()).toBe(false);
    await letGo();
    expect(await next.asked).toBe(true);
    next.breakOff();
  }, 30_000);

  it("do not count or wait when they are 64 KiB or less, declared or not", async () => {
    const mine = await keyOf("small");
    const held = await filled(mine);
    const waits = bulk(mine);
    const asked = watched(waits);
    const body = padded(
      { type: "core.note", properties: { body: "small" } },
      64 * 1024,
    );
    const declared = sending(mine, "/items", body);
    expect(await declared.asked).toBe(true);
    declared.send();
    expect((await declared.answered).status).toBe(201);
    const streamed = slowPost({ apiUrl: server.apiUrl }, "/items", {
      authorization: `Bearer ${mine}`,
      "content-type": "application/json",
    });
    await streamed.write(Buffer.from(body));
    streamed.end();
    expect((await streamed.answered).status).toBe(201);
    expect(asked()).toBe(false);
    for (const request of [...held, waits]) request.breakOff();
  }, 30_000);

  it("count from their first 64 KiB when they declare no length, at all their operation takes", async () => {
    const mine = await keyOf("undeclared");
    const open = () =>
      slowPost({ apiUrl: server.apiUrl }, "/items/bulk", {
        authorization: `Bearer ${mine}`,
        "content-type": "application/json",
      });
    const slow = Array.from({ length: FILLS }, open);
    for (const request of slow) await request.write(Buffer.from('{"items'));
    // The witness: while they are small, there is room for all the bodies that fill it.
    for (const request of await filled(mine)) request.breakOff();
    for (const request of slow) {
      await request.write(Buffer.from(`":[]${" ".repeat(65 * 1024)}`));
    }
    await pause(ROOM_WAIT_MS / 3);
    const next = bulk(mine);
    const asked = watched(next);
    await pause(ROOM_WAIT_MS / 3);
    expect(asked()).toBe(false);
    for (const request of slow) {
      await request.write(Buffer.from("}"));
      request.end();
      expect((await request.answered).status).toBe(200);
    }
    expect(await next.asked).toBe(true);
    next.breakOff();
  }, 30_000);

  it("are refused 413 request_too_large when one holds more than 4194304 values", async () => {
    const mine = await keyOf("values");
    for (const [values, status, code] of [
      [MOST_VALUES, 400, "validation_error"],
      [MOST_VALUES + 1, 413, "request_too_large"],
    ] as const) {
      const request = sending(mine, "/items/bulk", holding(values));
      request.send();
      const answered = await request.answered;
      expect(answered.status, answered.body).toBe(status);
      expect(JSON.parse(answered.body)).toMatchObject({ error: { code } });
    }
  }, 30_000);

  it("wait for the earlier ones to be answered when they would hold more than 4194304 values together", async ({
    signal,
  }) => {
    const mine = await keyOf("values-queued");
    const letGo = await writesHeld("values-first", signal);
    const numbers = `[${"1,".repeat(MOST_VALUES / 2)}1]`;
    // Of a type the key may not write, so it is refused as soon as it runs: storing the numbers can take longer than the wait.
    const queued = sending(
      mine,
      "/items/bulk",
      `{"items":[{"type":"core.task","properties":{"numbers":${numbers}}}]}`,
    );
    queued.send();
    await server.waitForQueuedWrite("items.bulk", signal);

    const fits = sending(mine, "/items/bulk", holding(MOST_VALUES / 4));
    fits.send();
    expect((await fits.answered).status).toBe(400);
    const waits = sending(mine, "/items/bulk", holding(MOST_VALUES / 2));
    let answered = false;
    void waits.answered.then(() => (answered = true));
    waits.send();
    await pause(ROOM_WAIT_MS / 6);
    expect(answered).toBe(false);
    await letGo();
    expect((await queued.answered).status).toBe(403);
    expect((await waits.answered).status).toBe(400);
  }, 30_000);

  it("leave a blob upload of the same credential to be taken at once", async () => {
    const held = await filled(server.workingKey);
    const note = bulk(server.workingKey);
    const asked = watched(note);
    const upload = await clientsFor(server).working.uploadBlob(
      Buffer.from("streamed to disk"),
      "text/plain",
    );
    expect(upload.status).toBe(201);
    expect(asked()).toBe(false);
    for (const request of [...held, note]) request.breakOff();
  }, 30_000);

  it("are taken one at a time when one alone is larger than 64 MiB and its operation allows it", async () => {
    const set = await operatorOf(server).patchConfig({
      max_request_bytes: 2 * CREDENTIAL_BYTES,
    });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    const mine = await keyOf("alone");
    const note = { type: "core.note", properties: { body: "padded" } };
    const large = sending(
      mine,
      "/items",
      padded(note, CREDENTIAL_BYTES + BULK_CAP),
    );
    expect(await large.asked).toBe(true);
    const next = sending(mine, "/items", padded(note, BULK_CAP));
    const asked = watched(next);
    await pause(DEADLINE_MS / 8);
    expect(asked()).toBe(false);
    large.send();
    const taken = await large.answered;
    expect(taken.status, taken.body).toBe(201);
    expect(await next.asked).toBe(true);
    next.send();
    expect((await next.answered).status).toBe(201);
  }, 30_000);
});
