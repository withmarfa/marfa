import type { components } from "./generated/schema.js";
import type { MarfaClient } from "./index.js";

export type Transfer = components["schemas"]["Transfer"];
export type TransferPhase = components["schemas"]["TransferPhase"];
export type TransferImport = components["schemas"]["TransferImport"];
export type TransferExport = components["schemas"]["TransferExport"];
export type TransferStatus = components["schemas"]["TransferStatus"];

const ENDED: readonly TransferPhase[] = [
  "completed",
  "failed",
  "canceled",
  "expired",
];

/** The server refused a request, with the refusal's `status` and `code`. */
export class TransferRefusedError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
    /** Seconds the server asked the caller to wait, from `Retry-After`. */
    readonly retryAfter?: number,
  ) {
    super(message);
    this.name = "TransferRefusedError";
  }
}

/** A transfer ended in a phase the caller was not waiting for. */
export class TransferEndedError extends Error {
  constructor(readonly transfer: Transfer) {
    super(
      transfer.error
        ? `The transfer ${transfer.phase}: ${transfer.error.message ?? transfer.error.code}`
        : `The transfer ended ${transfer.phase}.`,
    );
    this.name = "TransferEndedError";
  }
}

/** What an import takes: the format, and any option left out keeps its default. */
export type ImportOptions = Partial<TransferImport> &
  Pick<TransferImport, "format">;

export interface WaitOptions {
  /** The phases to stop at. An ended phase always stops the wait, and throws {@link TransferEndedError} when not listed. Defaults to every ended phase. */
  until?: readonly TransferPhase[];
  /** Aborting stops the wait with the signal's reason. It does not cancel the transfer. */
  signal?: AbortSignal;
  /** The first pause between reads, doubled after each read. Defaults to 250. */
  initialDelayMs?: number;
  /** The longest pause between reads. Defaults to 5000. */
  maxDelayMs?: number;
  /** The longest pause a `Retry-After` may ask for. Defaults to 60000. */
  maxRetryAfterMs?: number;
}

export interface StartOptions {
  /** Aborting stops the request with the signal's reason. */
  signal?: AbortSignal;
}

interface Refusal {
  error?: { code?: string; message?: string };
}

function refusal(response: Response, body: unknown): TransferRefusedError {
  const held = (body as Refusal | undefined)?.error;
  const header = response.headers.get("Retry-After")?.trim();
  const asked = header ? Number(header) : Number.NaN;
  return new TransferRefusedError(
    response.status,
    held?.code ?? "unknown",
    held?.message ?? `The server answered ${String(response.status)}.`,
    Number.isFinite(asked) && asked >= 0 ? asked : undefined,
  );
}

function answered<T>(result: {
  data?: T;
  error?: unknown;
  response: Response;
}): T {
  if (result.data === undefined) throw refusal(result.response, result.error);
  return result.data;
}

function abortError(signal?: AbortSignal): Error {
  const reason: unknown = signal?.reason;
  return reason instanceof Error ? reason : new Error("Aborted");
}

function sleep(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(abortError(signal));
      return;
    }
    const done = () => {
      signal?.removeEventListener("abort", stop);
      resolve();
    };
    const timer = setTimeout(done, ms);
    const stop = () => {
      clearTimeout(timer);
      reject(abortError(signal));
    };
    signal?.addEventListener("abort", stop, { once: true });
  });
}

/** Starts an import of an uploaded file and returns the transfer. It stops at `previewed` unless `confirm` is `true`. */
export async function startImport(
  client: MarfaClient,
  options: ImportOptions,
  start: StartOptions = {},
): Promise<Transfer> {
  return answered(
    await client.POST("/transfers", {
      body: { import: options as TransferImport },
      signal: start.signal,
    }),
  );
}

/** Uploads a file with `POST /blobs`, then starts an import of it. */
export async function uploadAndImport(
  client: MarfaClient,
  file: Blob | ArrayBuffer | ArrayBufferView,
  options: Omit<ImportOptions, "blob" | "content"> & { contentType?: string },
  start: StartOptions = {},
): Promise<Transfer> {
  const { contentType, ...rest } = options;
  const stored = answered(
    await client.POST("/blobs", {
      body: file as Blob,
      ...(contentType && { headers: { "Content-Type": contentType } }),
      signal: start.signal,
    }),
  );
  return startImport(client, { ...rest, blob: stored.hash }, start);
}

/** Reads a transfer. */
export async function getTransfer(
  client: MarfaClient,
  id: string,
  signal?: AbortSignal,
): Promise<Transfer> {
  return answered(
    await client.GET("/transfers/{id}", {
      params: { path: { id } },
      signal,
    }),
  );
}

/** Reads a transfer until it reaches a phase, pausing longer after each read and honoring `Retry-After`. */
export async function waitForTransfer(
  client: MarfaClient,
  id: string,
  options: WaitOptions = {},
): Promise<Transfer> {
  const until = options.until ?? ENDED;
  const maxDelay = options.maxDelayMs ?? 5000;
  const maxRetryAfter = options.maxRetryAfterMs ?? 60_000;
  let delay = options.initialDelayMs ?? 250;
  for (;;) {
    let pause = delay;
    try {
      const transfer = await getTransfer(client, id, options.signal);
      if (until.includes(transfer.phase)) return transfer;
      if (ENDED.includes(transfer.phase))
        throw new TransferEndedError(transfer);
    } catch (error) {
      if (
        !(error instanceof TransferRefusedError) ||
        error.status !== 429 ||
        options.signal?.aborted
      ) {
        throw error;
      }
      pause = Math.min((error.retryAfter ?? 0) * 1000, maxRetryAfter);
      pause = Math.max(pause, delay);
    }
    await sleep(pause, options.signal);
    delay = Math.min(delay * 2, maxDelay);
  }
}

/** Writes what a previewed import showed. Returns the transfer, queued. */
export async function confirmTransfer(
  client: MarfaClient,
  id: string,
  signal?: AbortSignal,
): Promise<Transfer> {
  return answered(
    await client.POST("/transfers/{id}/confirm", {
      params: { path: { id } },
      signal,
    }),
  );
}

/** Stops a transfer. What it saved stands. Returns the transfer, or only its status when the caller maintains the instance and did not start it. */
export async function cancelTransfer(
  client: MarfaClient,
  id: string,
  signal?: AbortSignal,
): Promise<Transfer | TransferStatus> {
  return answered(
    await client.POST("/transfers/{id}/cancel", {
      params: { path: { id } },
      signal,
    }),
  );
}

/** Starts an export, waits for it to end and downloads its file. Throws {@link TransferEndedError} when it does not complete. */
export async function exportAndDownload(
  client: MarfaClient,
  options: TransferExport,
  wait: WaitOptions = {},
): Promise<{ transfer: Transfer; file: Blob; name: string }> {
  const started = answered(
    await client.POST("/transfers", {
      body: { export: options },
      signal: wait.signal,
    }),
  );
  const transfer = await waitForTransfer(client, started.id, {
    ...wait,
    until: ["completed"],
  });
  const downloaded = await client.GET("/transfers/{id}/file", {
    params: { path: { id: transfer.id } },
    parseAs: "blob",
    signal: wait.signal,
  });
  if (downloaded.data === undefined) {
    throw refusal(downloaded.response, downloaded.error);
  }
  const report = transfer.report as { file_name?: string } | undefined;
  return {
    transfer,
    file: downloaded.data,
    name: report?.file_name ?? "export",
  };
}
