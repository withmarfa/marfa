import { afterEach, describe, expect, it, vi } from "vitest";
import {
  CONTRACT_HEADER,
  CONTRACT_VERSION,
  TransferEndedError,
  TransferRefusedError,
  cancelTransfer,
  confirmTransfer,
  createClient,
  exportAndDownload,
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
  }[] = [];
  const fetch = async (input: string | URL | Request, init?: RequestInit) => {
    const request = new Request(input, init);
    const body = await request.text();
    seen.push({
      method: request.method,
      path: new URL(request.url).pathname,
      body,
      contentType: request.headers.get("Content-Type"),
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
    expect(await caught).toEqual(new Error("enough"));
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
