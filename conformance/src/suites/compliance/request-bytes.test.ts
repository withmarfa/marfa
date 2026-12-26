import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { controlRequest } from "../../utils/control-request.js";
import { operatorOf } from "../../utils/moved-clock.js";
import { clientsFor, DISK_ONLY } from "../../utils/own-blob-server.js";
import { heldRequest, pause, type HeldRequest } from "../../utils/slow-body.js";
import { tuning } from "../../utils/tuning.js";

const DEADLINE_MS = 4000;
const CREDENTIAL_BYTES = 64 * 1024 * 1024;
const BULK_CAP = 16 * 1024 * 1024;
const FILLS = CREDENTIAL_BYTES / BULK_CAP;

let server: FreshServer;

beforeAll(async () => {
  server = await bootFreshServer("request-bytes", {
    ...DISK_ONLY,
    ...tuning(`body_deadline_ms=${String(DEADLINE_MS)}`),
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
      source: `request-bytes-${label}`,
      type_permissions: { "core.note": "write" },
    },
  });
  expect(minted.status, JSON.stringify(minted.body)).toBe(201);
  return minted.body.key as string;
}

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

  it("are refused 429 rate_limited with Retry-After once they have waited as long as a body may take", async () => {
    const mine = await keyOf("refused");
    await filled(mine);
    // These have the room next, so it is taken again as soon as the first are given up.
    await pause(DEADLINE_MS / 4);
    const second = Array.from({ length: FILLS }, () => bulk(mine));
    await pause(DEADLINE_MS / 4);
    const started = performance.now();
    const waits = bulk(mine);
    const refused = await waits.answered;
    expect(performance.now() - started).toBeGreaterThan(DEADLINE_MS - 100);
    expect(refused.status, refused.body).toBe(429);
    expect(refused.headers["retry-after"]).toBe("5");
    expect(JSON.parse(refused.body)).toMatchObject({
      error: { code: "rate_limited", details: { retry_after_seconds: 5 } },
    });
    for (const request of second) request.breakOff();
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
    const small = sending(mine, "/items", JSON.stringify(note));
    const asked = watched(small);
    await pause(DEADLINE_MS / 8);
    expect(asked()).toBe(false);
    large.send();
    const taken = await large.answered;
    expect(taken.status, taken.body).toBe(201);
    expect(await small.asked).toBe(true);
    small.send();
    expect((await small.answered).status).toBe(201);
  }, 30_000);
});
