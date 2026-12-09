import { afterEach, describe, expect, it, vi } from "vitest";
import {
  CONTRACT_HEADER,
  CONTRACT_VERSION,
  TransferEndedError,
  TransferInterruptedError,
  TransferRefusedError,
  cancelTransfer,
  confirmTransfer,
  createClient,
  exportAndDownload,
  getTransfer,
  startImport,
  uploadAndImport,
  waitForTransfer,
  type Transfer,
} from "./index.js";

afterEach(() => {
  vi.useRealTimers();
});

const transfer = (phase: string, extra: object = {}): Transfer =>
  ({
    id: "01a10123-8ec2-756e-a756-a708a7aea702",
    kind: "import",
    phase,
    created_at: "2026-10-03T09:30:00.000Z",
    updated_at: "2026-10-03T09:30:00.000Z",
    progress: {},
    ...extra,
  }) as unknown as Transfer;

interface Reply {
  status?: number;
  body?: unknown;
  headers?: Record<string, string>;
}

function server(replies: (request: Request, at: number) => Reply) {
  const seen: {
    method: string;
    path: string;
    body: string;
    contentType: string | null;
    key: string | null;
  }[] = [];
  const fetch = async (input: string | URL | Request, init?: RequestInit) => {
    const request = new Request(input, init);
    // As fetch does: a request whose signal has aborted never reaches the server.
    if (request.signal.aborted) throw request.signal.reason;
    const body = await request.text();
    seen.push({
      method: request.method,
      path: new URL(request.url).pathname,
      body,
      contentType: request.headers.get("Content-Type"),
      key: request.headers.get("Idempotency-Key"),
    });
    const {
      status = 200,
      body: out = {},
      headers,
    } = replies(request, seen.length);
    const answer = new Headers(headers);
    answer.set(CONTRACT_HEADER, String(CONTRACT_VERSION));
    if (typeof out === "string") {
      return new Response(out, { status, headers: answer });
    }
    answer.set("Content-Type", "application/json");
    return new Response(JSON.stringify(out), { status, headers: answer });
  };
  const client = createClient({
    baseUrl: "https://marfa.example",
    credential: "k",
    fetch,
  });
  return { client, seen };
}

const id = "01a10123-8ec2-756e-a756-a708a7aea702";

describe("waitForTransfer", () => {
  it("pauses longer after each read, up to the cap", async () => {
    vi.useFakeTimers();
    const times: number[] = [];
    const { client } = server(() => {
      times.push(Date.now());
      return { body: transfer(times.length < 5 ? "reading" : "previewed") };
    });
    const waiting = waitForTransfer(client, id, {
      until: ["previewed"],
      initialDelayMs: 100,
      maxDelayMs: 300,
    });
    await vi.advanceTimersByTimeAsync(2000);
    expect((await waiting).phase).toBe("previewed");
    const gaps = times.slice(1).map((time, at) => time - times[at]!);
    expect(gaps).toEqual([100, 200, 300, 300]);
  });

  it("stops waiting when aborted and cancels nothing", async () => {
    vi.useFakeTimers();
    const { client, seen } = server(() => ({ body: transfer("reading") }));
    const controller = new AbortController();
    const waiting = waitForTransfer(client, id, {
      signal: controller.signal,
      initialDelayMs: 1000,
    });
    const caught = waiting.catch((error: unknown) => error);
    await vi.advanceTimersByTimeAsync(10);
    controller.abort(new Error("enough"));
    const error = (await caught) as TransferInterruptedError;
    expect(error).toBeInstanceOf(TransferInterruptedError);
    expect(error.cause).toEqual(new Error("enough"));
    expect(error.transferId).toBe(id);
    expect(seen.map((call) => call.method)).toEqual(["GET"]);
  });

  it("throws the transfer's error when it ends in a phase not asked for", async () => {
    const failed = transfer("failed", {
      error: { code: "sheet_needed", message: "Name the sheet." },
    });
    const { client } = server(() => ({ body: failed }));
    const error = await waitForTransfer(client, id, {
      until: ["previewed"],
    }).catch((caught: unknown) => caught);
    expect(error).toBeInstanceOf(TransferEndedError);
    expect((error as TransferEndedError).transfer.error?.code).toBe(
      "sheet_needed",
    );
    // The witness: asked for the end, the same transfer is handed back.
    expect((await waitForTransfer(client, id)).phase).toBe("failed");
  });

  it("waits out a 429 for the seconds Retry-After names", async () => {
    vi.useFakeTimers();
    const { client, seen } = server((_, at) =>
      at === 1
        ? {
            status: 429,
            headers: { "Retry-After": "3" },
            body: { error: { code: "rate_limited", message: "Slow down." } },
          }
        : { body: transfer("completed") },
    );
    const waiting = waitForTransfer(client, id, { initialDelayMs: 100 });
    await vi.advanceTimersByTimeAsync(2900);
    expect(seen).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(200);
    expect((await waiting).phase).toBe("completed");
    expect(seen).toHaveLength(2);
  });

  it("throws any other refusal with its status and code", async () => {
    const { client } = server(() => ({
      status: 404,
      body: { error: { code: "transfer_not_found", message: "No transfer." } },
    }));
    const error = await waitForTransfer(client, id).catch(
      (caught: unknown) => caught,
    );
    expect(error).toBeInstanceOf(TransferRefusedError);
    expect(error).toMatchObject({ status: 404, code: "transfer_not_found" });
    expect((error as TransferRefusedError).retryAfter).toBeUndefined();
  });
});

describe("uploadAndImport", () => {
  it("uploads the file, then starts an import of its hash", async () => {
    const { client, seen } = server((request) =>
      request.url.endsWith("/blobs")
        ? { status: 201, body: { hash: "sha256:abc", size_bytes: 3 } }
        : { status: 202, body: transfer("queued") },
    );
    const started = await uploadAndImport(client, new Blob(["a,b"]), {
      format: "csv",
      type: "acme.deal",
      name: "deals",
      contentType: "text/csv",
    });
    expect(started.phase).toBe("queued");
    expect(seen.map((call) => call.path)).toEqual(["/blobs", "/transfers"]);
    expect(seen[0]!.body).toBe("a,b");
    expect(seen[0]!.contentType).toBe("text/csv");
    expect(JSON.parse(seen[1]!.body)).toEqual({
      import: {
        format: "csv",
        type: "acme.deal",
        name: "deals",
        blob: "sha256:abc",
      },
    });
  });
});

describe("confirmTransfer and cancelTransfer", () => {
  it("send the confirm and the cancel to the transfer", async () => {
    const { client, seen } = server(() => ({
      status: 202,
      body: transfer("queued"),
    }));
    await confirmTransfer(client, id);
    await cancelTransfer(client, id);
    expect(seen.map((call) => `${call.method} ${call.path}`)).toEqual([
      `POST /transfers/${id}/confirm`,
      `POST /transfers/${id}/cancel`,
    ]);
  });
});

describe("exportAndDownload", () => {
  it("waits for the export to complete and returns its file", async () => {
    const { client, seen } = server((request) => {
      const path = new URL(request.url).pathname;
      if (request.method === "POST") {
        return { status: 202, body: transfer("queued", { kind: "export" }) };
      }
      if (path.endsWith("/file")) {
        return { body: "a,b\n1,2\n", headers: { "Content-Type": "text/csv" } };
      }
      return {
        body: transfer("completed", {
          kind: "export",
          report: { file_name: "deals.csv" },
        }),
      };
    });
    const done = await exportAndDownload(client, {
      format: "csv",
      type: "acme.deal",
    });
    expect(await done.file.text()).toBe("a,b\n1,2\n");
    expect(done.name).toBe("deals.csv");
    expect(seen.map((call) => call.method)).toEqual(["POST", "GET", "GET"]);
  });

  it("throws, and downloads nothing, when the export fails", async () => {
    const { client, seen } = server((request) =>
      request.method === "POST"
        ? { status: 202, body: transfer("queued", { kind: "export" }) }
        : {
            body: transfer("failed", {
              kind: "export",
              error: { code: "invalid_export", message: "No items match." },
            }),
          },
    );
    await expect(
      exportAndDownload(client, { format: "csv", type: "acme.deal" }),
    ).rejects.toBeInstanceOf(TransferEndedError);
    expect(seen.some((call) => call.path.endsWith("/file"))).toBe(false);
  });
});

const dropped = () => new TypeError("fetch failed");
const unavailable = (headers?: Record<string, string>): Reply => ({
  status: 503,
  headers,
  body: { error: { code: "unavailable", message: "Try again." } },
});
const inFlight: Reply = {
  status: 409,
  headers: { "Retry-After": "1" },
  body: {
    error: { code: "idempotency_key_in_flight", message: "Still starting." },
  },
};
const caught = (run: Promise<unknown>) =>
  run.then(
    () => undefined,
    (error: unknown) => error,
  );

describe("starting a transfer", () => {
  it("sends the same Idempotency-Key again after a dropped answer", async () => {
    vi.useFakeTimers();
    const { client, seen } = server((_, at) => {
      if (at === 1) throw dropped();
      return { status: 202, body: transfer("previewed") };
    });
    const starting = startImport(client, { format: "csv", type: "acme.deal" });
    await vi.advanceTimersByTimeAsync(1000);
    expect((await starting).id).toBe(id);
    expect(seen.map((call) => call.path)).toEqual(["/transfers", "/transfers"]);
    expect(seen[0]!.key).toMatch(/\S/);
    expect(seen[1]!.key).toBe(seen[0]!.key);
    expect(seen[1]!.body).toBe(seen[0]!.body);
  });

  it("sends the same key again after a 409 while the first start is in flight", async () => {
    vi.useFakeTimers();
    const { client, seen } = server((_, at) =>
      at === 1 ? inFlight : { status: 202, body: transfer("queued") },
    );
    const starting = startImport(client, { format: "csv", type: "acme.deal" });
    await vi.advanceTimersByTimeAsync(1100);
    expect((await starting).phase).toBe("queued");
    expect(seen).toHaveLength(2);
    expect(seen[1]!.key).toBe(seen[0]!.key);
  });

  it("sends a 409 in flight again only for a start", async () => {
    const { client, seen } = server(() => inFlight);
    const error = await caught(confirmTransfer(client, id));
    expect(error).toMatchObject({ status: 409, transferId: id });
    expect(seen).toHaveLength(1);
  });

  it("sends the caller's own key, and a different random one for each start", async () => {
    const { client, seen } = server(() => ({
      status: 202,
      body: transfer("queued"),
    }));
    const options = { format: "csv", type: "acme.deal" } as const;
    await startImport(client, options, { idempotencyKey: "mine" });
    await startImport(client, options);
    await startImport(client, options);
    expect(seen[0]!.key).toBe("mine");
    expect(seen[1]!.key).not.toBe(seen[2]!.key);
  });

  it("sends the key of an upload helper's start, and the export's", async () => {
    const { client, seen } = server((request) =>
      request.url.endsWith("/blobs")
        ? { status: 201, body: { hash: "sha256:abc", size_bytes: 3 } }
        : { status: 400, body: { error: { code: "bad", message: "No." } } },
    );
    await caught(uploadAndImport(client, new Blob(["abc"]), { format: "csv" }));
    await caught(
      exportAndDownload(client, { format: "csv", type: "acme.deal" }),
    );
    expect(seen.map((call) => call.path)).toEqual([
      "/blobs",
      "/transfers",
      "/transfers",
    ]);
    expect(seen[0]!.key).toBeNull();
    expect(seen[1]!.key).toMatch(/\S/);
    expect(seen[2]!.key).toMatch(/\S/);
  });

  it("does not send a refusal again", async () => {
    const { client, seen } = server(() => ({
      status: 409,
      body: { error: { code: "transfer_limit_reached", message: "Full." } },
    }));
    const error = await caught(
      startImport(client, { format: "csv", type: "acme.deal" }),
    );
    expect(error).toMatchObject({
      status: 409,
      code: "transfer_limit_reached",
    });
    expect((error as TransferRefusedError).transferId).toBeUndefined();
    expect(seen).toHaveLength(1);
  });
});

describe("a request that keeps failing", () => {
  it("waits through a 503 and a dropped read", async () => {
    vi.useFakeTimers();
    const { client, seen } = server((_, at) => {
      if (at === 1) return unavailable();
      if (at === 2) throw dropped();
      return { body: transfer("completed") };
    });
    const waiting = waitForTransfer(client, id);
    await vi.advanceTimersByTimeAsync(2000);
    expect((await waiting).phase).toBe("completed");
    expect(seen).toHaveLength(3);
  });

  it.each([408, 429, 502, 503, 504])(
    "sends again after a %i",
    async (status) => {
      vi.useFakeTimers();
      const { client, seen } = server((_, at) =>
        at === 1
          ? { status, body: { error: { code: "later", message: "Later." } } }
          : { status: 202, body: transfer("queued") },
      );
      const sending = cancelTransfer(client, id);
      await vi.advanceTimersByTimeAsync(1000);
      expect(((await sending) as Transfer).phase).toBe("queued");
      expect(seen).toHaveLength(2);
    },
  );

  it("gives up after its budget with the last refusal and the ID", async () => {
    vi.useFakeTimers();
    const { client, seen } = server(() => unavailable());
    const waiting = caught(waitForTransfer(client, id, { retryForMs: 5000 }));
    await vi.advanceTimersByTimeAsync(10_000);
    const error = await waiting;
    expect(error).toBeInstanceOf(TransferRefusedError);
    expect(error).toMatchObject({ status: 503, transferId: id });
    const sent = seen.length;
    await vi.advanceTimersByTimeAsync(60_000);
    expect(seen).toHaveLength(sent);
  });

  it("holds a read to 120 seconds by default", async () => {
    vi.useFakeTimers();
    const begun = Date.now();
    let last = begun;
    const { client } = server(() => {
      last = Date.now();
      return unavailable();
    });
    const waiting = caught(waitForTransfer(client, id));
    await vi.advanceTimersByTimeAsync(130_000);
    await waiting;
    expect(last - begun).toBeGreaterThan(100_000);
    expect(last - begun).toBeLessThanOrEqual(120_000);
  });

  it("throws, sending nothing early, when Retry-After passes what is left of the budget", async () => {
    vi.useFakeTimers();
    const { client, seen } = server(() =>
      unavailable({ "Retry-After": "300" }),
    );
    const error = await caught(waitForTransfer(client, id));
    expect(error).toMatchObject({
      status: 503,
      retryAfter: 300,
      transferId: id,
    });
    await vi.advanceTimersByTimeAsync(400_000);
    expect(seen).toHaveLength(1);
  });

  it("honors a Retry-After inside the budget", async () => {
    vi.useFakeTimers();
    const { client, seen } = server((_, at) =>
      at === 1
        ? unavailable({ "Retry-After": "30" })
        : { body: transfer("completed") },
    );
    const waiting = waitForTransfer(client, id);
    await vi.advanceTimersByTimeAsync(29_000);
    expect(seen).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(2000);
    expect((await waiting).phase).toBe("completed");
  });

  it("does not send a refusal that would fare no better again", async () => {
    const { client, seen } = server(() => ({
      status: 404,
      body: { error: { code: "transfer_not_found", message: "No." } },
    }));
    const error = await caught(getTransfer(client, id));
    expect(error).toMatchObject({ status: 404, transferId: id });
    expect(seen).toHaveLength(1);
  });

  it("stops sending when aborted and throws the interruption", async () => {
    vi.useFakeTimers();
    const { client, seen } = server(() => unavailable());
    const controller = new AbortController();
    const cancelling = caught(
      cancelTransfer(client, id, { signal: controller.signal }),
    );
    await vi.advanceTimersByTimeAsync(300);
    controller.abort(new Error("enough"));
    const error = (await cancelling) as TransferInterruptedError;
    expect(error).toBeInstanceOf(TransferInterruptedError);
    expect(error.transferId).toBe(id);
    const sent = seen.length;
    await vi.advanceTimersByTimeAsync(10_000);
    expect(seen).toHaveLength(sent);
  });
});

describe("confirmTransfer after a lost answer", () => {
  it("does not send the confirm again once the transfer reads queued", async () => {
    vi.useFakeTimers();
    const { client, seen } = server((request) => {
      if (request.method === "POST") throw dropped();
      return { body: transfer("queued") };
    });
    const confirming = confirmTransfer(client, id);
    await vi.advanceTimersByTimeAsync(1000);
    expect((await confirming).phase).toBe("queued");
    expect(seen.map((call) => call.method)).toEqual(["POST", "GET"]);
  });

  it("sends the confirm again while the transfer still reads previewed", async () => {
    vi.useFakeTimers();
    let posts = 0;
    const { client, seen } = server((request) => {
      if (request.method === "GET") return { body: transfer("previewed") };
      posts += 1;
      if (posts === 1) throw dropped();
      return { status: 202, body: transfer("queued") };
    });
    const confirming = confirmTransfer(client, id);
    await vi.advanceTimersByTimeAsync(1000);
    expect((await confirming).phase).toBe("queued");
    expect(seen.map((call) => call.method)).toEqual(["POST", "GET", "POST"]);
  });

  it("does not read or send again after a refusal", async () => {
    const { client, seen } = server(() => ({
      status: 409,
      body: { error: { code: "transfer_not_previewed", message: "No." } },
    }));
    const error = await caught(confirmTransfer(client, id));
    expect(error).toMatchObject({ status: 409, transferId: id });
    expect(seen).toHaveLength(1);
  });
});

describe("every error after a transfer started carries its ID", () => {
  const refuse = (status: number): Reply => ({
    status,
    body: { error: { code: "refused", message: "No." } },
  });

  it.each([
    [
      "getTransfer",
      (c: ReturnType<typeof server>["client"]) => getTransfer(c, id),
    ],
    [
      "confirmTransfer",
      (c: ReturnType<typeof server>["client"]) => confirmTransfer(c, id),
    ],
    [
      "cancelTransfer",
      (c: ReturnType<typeof server>["client"]) => cancelTransfer(c, id),
    ],
    [
      "waitForTransfer",
      (c: ReturnType<typeof server>["client"]) => waitForTransfer(c, id),
    ],
  ])("%s throws a refusal with it", async (_, run) => {
    const { client } = server(() => refuse(403));
    const error = await caught(run(client));
    expect(error).toBeInstanceOf(TransferRefusedError);
    expect((error as TransferRefusedError).transferId).toBe(id);
  });

  it("wraps a dropped connection that outlasts the budget", async () => {
    vi.useFakeTimers();
    const { client } = server(() => {
      throw dropped();
    });
    const running = caught(cancelTransfer(client, id, { retryForMs: 1000 }));
    await vi.advanceTimersByTimeAsync(5000);
    const error = (await running) as TransferInterruptedError;
    expect(error).toBeInstanceOf(TransferInterruptedError);
    expect(error.transferId).toBe(id);
    expect(error.cause).toEqual(dropped());
  });

  it("names the transfer when the export ends badly, is aborted, or is refused", async () => {
    const exported = (extra: object = {}) =>
      transfer("completed", { kind: "export", ...extra });
    const options = { format: "csv", type: "acme.deal" } as const;

    const refused = server((request) =>
      request.method === "POST"
        ? { status: 202, body: exported({ phase: "queued" }) }
        : refuse(403),
    );
    expect(
      await caught(exportAndDownload(refused.client, options)),
    ).toMatchObject({ transferId: id, status: 403 });

    const ended = server((request) =>
      request.method === "POST"
        ? { status: 202, body: exported({ phase: "queued" }) }
        : { body: exported({ phase: "failed", error: { code: "bad" } }) },
    );
    expect(
      await caught(exportAndDownload(ended.client, options)),
    ).toMatchObject({
      transferId: id,
    });

    const controller = new AbortController();
    const aborted = server((request) => {
      if (request.method === "POST")
        return { status: 202, body: exported({ phase: "queued" }) };
      controller.abort(new Error("enough"));
      return { body: exported() };
    });
    const interrupted = await caught(
      exportAndDownload(aborted.client, options, { signal: controller.signal }),
    );
    expect(interrupted).toBeInstanceOf(TransferInterruptedError);
    expect(interrupted).toMatchObject({ transferId: id });
  });

  it("names the transfer when the file cannot be downloaded", async () => {
    const { client } = server((request) => {
      const path = new URL(request.url).pathname;
      if (request.method === "POST")
        return { status: 202, body: transfer("queued", { kind: "export" }) };
      if (path.endsWith("/file")) return refuse(404);
      return { body: transfer("completed", { kind: "export" }) };
    });
    const error = await caught(
      exportAndDownload(client, { format: "csv", type: "acme.deal" }),
    );
    expect(error).toMatchObject({ status: 404, transferId: id });
  });
});

describe("the file of an export", () => {
  const exporting = (size: number | null, files: string[]) => {
    let fetched = 0;
    const made = server((request) => {
      const path = new URL(request.url).pathname;
      if (request.method === "POST")
        return { status: 202, body: transfer("queued", { kind: "export" }) };
      if (path.endsWith("/file")) {
        const body = files[Math.min(fetched, files.length - 1)]!;
        fetched += 1;
        // A real server names the length; openapi-fetch reads an empty body only by it.
        return {
          body,
          headers: { "Content-Length": String(new Blob([body]).size) },
        };
      }
      return {
        body: transfer("completed", {
          kind: "export",
          report: { file_name: "deals.csv", size_bytes: size },
        }),
      };
    });
    return { ...made, fetched: () => fetched };
  };
  const options = { format: "csv", type: "acme.deal" } as const;

  it("is fetched again when it arrives short, and returned once whole", async () => {
    vi.useFakeTimers();
    const { client, fetched } = exporting(8, ["a,b", "a,b\n1,2\n"]);
    const done = exportAndDownload(client, options);
    await vi.advanceTimersByTimeAsync(2000);
    expect(await (await done).file.text()).toBe("a,b\n1,2\n");
    expect(fetched()).toBe(2);
  });

  it("is refused with the ID when it stays short for the whole budget", async () => {
    vi.useFakeTimers();
    const { client } = exporting(8, ["a,b"]);
    const running = caught(
      exportAndDownload(client, options, { retryForMs: 3000 }),
    );
    await vi.advanceTimersByTimeAsync(10_000);
    const error = await running;
    expect(error).toBeInstanceOf(TransferRefusedError);
    expect(error).toMatchObject({
      status: 0,
      code: "file_incomplete",
      transferId: id,
    });
  });

  it("is fetched again when it arrives empty, and returned once whole", async () => {
    vi.useFakeTimers();
    const { client, fetched } = exporting(8, ["", "a,b\n1,2\n"]);
    const done = exportAndDownload(client, options);
    await vi.advanceTimersByTimeAsync(2000);
    expect(await (await done).file.text()).toBe("a,b\n1,2\n");
    expect(fetched()).toBe(2);
  });

  it("returns an empty file when the export wrote none", async () => {
    const { client, fetched } = exporting(0, [""]);
    expect((await exportAndDownload(client, options)).file.size).toBe(0);
    expect(fetched()).toBe(1);
  });

  it("is not checked when the report holds no size", async () => {
    const { client } = exporting(null, ["a,b"]);
    expect(await (await exportAndDownload(client, options)).file.text()).toBe(
      "a,b",
    );
  });
});

describe("the upload helpers", () => {
  const LIMIT = 64 * 1024 * 1024;
  const sized = (size: number) =>
    Object.defineProperty(new Blob(["x"]), "size", { value: size });
  const upload = (file: Blob | ArrayBufferView) => {
    const made = server((request) =>
      request.url.endsWith("/blobs")
        ? { status: 201, body: { hash: "sha256:abc", size_bytes: 1 } }
        : { status: 202, body: transfer("queued") },
    );
    return {
      ...made,
      run: () => uploadAndImport(made.client, file, { format: "csv" }),
    };
  };

  it("refuses a file over 64 MiB and sends nothing", async () => {
    const { run, seen } = upload(sized(LIMIT + 1));
    const error = await caught(run());
    expect(error).toBeInstanceOf(TransferRefusedError);
    expect(error).toMatchObject({ status: 0, code: "file_too_large" });
    expect(seen).toHaveLength(0);
  });

  it("refuses bytes over 64 MiB the same way", async () => {
    const { run, seen } = upload(new Uint8Array(LIMIT + 1));
    expect(await caught(run())).toMatchObject({ code: "file_too_large" });
    expect(seen).toHaveLength(0);
  });

  it("sends a file of exactly 64 MiB", async () => {
    const { run, seen } = upload(sized(LIMIT));
    expect((await run()).phase).toBe("queued");
    expect(seen).toHaveLength(2);
  });
});
