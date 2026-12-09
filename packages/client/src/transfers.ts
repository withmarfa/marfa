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

const FILE_MOST = 64 * 1024 * 1024;
const FIRST_WAIT_MS = 100;
const LONGEST_WAIT_MS = 1500;
const RETRY_STATUSES: readonly number[] = [408, 429, 502, 503, 504];

/**
 * The server, or this client, refused a request.
 *
 * `status` is `0` for a refusal made here before anything was sent, or for a download whose size is not `size_bytes`. `transferId` is set on every refusal after a transfer started.
 */
export class TransferRefusedError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
    /** Seconds the server asked the caller to wait, from `Retry-After`. */
    readonly retryAfter?: number,
    /** The transfer the request was about, absent when the start itself was refused. */
    readonly transferId?: string,
  ) {
    super(message);
    this.name = "TransferRefusedError";
  }
}

/** A request about a started transfer failed with no answer, or was aborted. The transfer goes on in Marfa: read it or cancel it with `transferId`. */
export class TransferInterruptedError extends Error {
  constructor(
    readonly transferId: string,
    /** The network error, abort reason or other error that stopped the request. */
    override readonly cause: unknown,
  ) {
    super(
      `The request for transfer ${transferId} stopped: ${
        cause instanceof Error ? cause.message : String(cause)
      }. The transfer goes on in Marfa.`,
    );
    this.name = "TransferInterruptedError";
  }
}

/** A transfer ended in a phase the caller was not waiting for. */
export class TransferEndedError extends Error {
  readonly transferId: string;

  constructor(readonly transfer: Transfer) {
    super(
      transfer.error
        ? `The transfer ${transfer.phase}: ${transfer.error.message ?? transfer.error.code}`
        : `The transfer ended ${transfer.phase}.`,
    );
    this.name = "TransferEndedError";
    this.transferId = transfer.id;
  }
}

/** What an import takes: the format, and any option left out keeps its default. */
export type ImportOptions = Partial<TransferImport> &
  Pick<TransferImport, "format">;

export interface RequestOptions {
  /** Aborting stops the request and throws {@link TransferInterruptedError} with the signal's reason as its `cause`. */
  signal?: AbortSignal;
  /** How long a request that keeps failing is sent again, counted from its first failure. Defaults to 120000. */
  retryForMs?: number;
}

export interface WaitOptions extends RequestOptions {
  /** The phases to stop at. An ended phase always stops the wait, and throws {@link TransferEndedError} when not listed. Defaults to every ended phase. */
  until?: readonly TransferPhase[];
  /** Aborting stops the wait. It does not cancel the transfer. */
  signal?: AbortSignal;
  /** The first pause between reads, doubled after each read. Defaults to 250. */
  initialDelayMs?: number;
  /** The longest pause between reads. Defaults to 5000. */
  maxDelayMs?: number;
}

export interface StartOptions {
  /** Aborting stops the request with the signal's reason. */
  signal?: AbortSignal;
  /** How long a start that keeps failing is sent again, counted from its first failure. Defaults to 120000. */
  retryForMs?: number;
  /** The `Idempotency-Key` every send of this start carries. Defaults to a random one. */
  idempotencyKey?: string;
}

export type DownloadOptions = Omit<WaitOptions, "until"> &
  Pick<StartOptions, "idempotencyKey">;

interface Refusal {
  error?: { code?: string; message?: string };
}

function refusal(
  response: Response,
  body: unknown,
  transferId?: string,
): TransferRefusedError {
  const held = (body as Refusal | undefined)?.error;
  const header = response.headers.get("Retry-After")?.trim();
  const asked = header ? Number(header) : Number.NaN;
  return new TransferRefusedError(
    response.status,
    held?.code ?? "unknown",
    held?.message ?? `The server answered ${String(response.status)}.`,
    Number.isFinite(asked) && asked >= 0 ? asked : undefined,
    transferId,
  );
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

function retryable(error: unknown, inFlight: boolean): number | undefined {
  if (error instanceof TransferRefusedError) {
    const again =
      RETRY_STATUSES.includes(error.status) ||
      (error.status === 0 && error.code === "file_incomplete") ||
      (inFlight &&
        error.status === 409 &&
        error.code === "idempotency_key_in_flight");
    return again ? (error.retryAfter ?? 0) * 1000 : undefined;
  }
  // Fetch rejects a network error with a TypeError: https://fetch.spec.whatwg.org/#dom-global-fetch
  return error instanceof TypeError ? 0 : undefined;
}

class Patience {
  private first: number | undefined;
  private backoff = FIRST_WAIT_MS;

  constructor(
    private readonly budgetMs: number,
    private readonly signal?: AbortSignal,
    private readonly inFlight = false,
  ) {}

  wait(error: unknown): number {
    const asked = this.signal?.aborted
      ? undefined
      : retryable(error, this.inFlight);
    if (asked === undefined) throw error;
    this.first ??= Date.now();
    const left = this.budgetMs - (Date.now() - this.first);
    if (left <= 0 || asked > left) throw error;
    const wait = asked > 0 ? asked : Math.min(this.backoff, left);
    this.backoff = Math.min(this.backoff * 2, LONGEST_WAIT_MS);
    return wait;
  }
}

interface Answer<T> {
  data?: T;
  error?: unknown;
  response: Response;
}

async function patiently<T>(
  send: (patience: Patience) => Promise<T>,
  options: RequestOptions & { inFlight?: boolean },
): Promise<T> {
  const patience = new Patience(
    options.retryForMs ?? 120_000,
    options.signal,
    options.inFlight,
  );
  for (;;) {
    try {
      return await send(patience);
    } catch (error) {
      await sleep(patience.wait(error), options.signal);
    }
  }
}

function taken<T>(result: Answer<T>, transferId?: string): T {
  if (result.data === undefined) {
    throw refusal(result.response, result.error, transferId);
  }
  return result.data;
}

async function carrying<T>(id: string, run: () => Promise<T>): Promise<T> {
  try {
    return await run();
  } catch (error) {
    if (
      error instanceof TransferRefusedError ||
      error instanceof TransferEndedError ||
      error instanceof TransferInterruptedError
    ) {
      throw error;
    }
    throw new TransferInterruptedError(id, error);
  }
}

function sizeOf(file: Blob | ArrayBuffer | ArrayBufferView): number {
  return file instanceof Blob ? file.size : file.byteLength;
}

async function startTransfer(
  client: MarfaClient,
  body: components["schemas"]["TransferRequest"],
  start: StartOptions,
): Promise<Transfer> {
  const key = start.idempotencyKey ?? crypto.randomUUID();
  return patiently(
    async () =>
      taken(
        await client.POST("/transfers", {
          body,
          params: { header: { "Idempotency-Key": key } },
          signal: start.signal,
        }),
      ),
    { ...start, inFlight: true },
  );
}

/**
 * Starts an import of an uploaded file and returns the transfer. It stops at `previewed` unless `confirm` is `true`.
 *
 * Every send carries one `Idempotency-Key`, random or `idempotencyKey`. A start whose answer was lost is sent again with it, after a network error, a `408`, `429`, `502`, `503` or `504`, or a `409` `idempotency_key_in_flight`, for up to `retryForMs`. A `Retry-After` longer than the time left throws the refusal instead.
 */
export async function startImport(
  client: MarfaClient,
  options: ImportOptions,
  start: StartOptions = {},
): Promise<Transfer> {
  return startTransfer(client, { import: options as TransferImport }, start);
}

/**
 * Uploads a file with `POST /blobs`, then starts an import of it as {@link startImport} does.
 *
 * Throws {@link TransferRefusedError} with code `file_too_large` and status `0`, before anything is sent, for a file over 64 MiB. The upload is not sent again.
 */
export async function uploadAndImport(
  client: MarfaClient,
  file: Blob | ArrayBuffer | ArrayBufferView,
  options: Omit<ImportOptions, "blob" | "content"> & { contentType?: string },
  start: StartOptions = {},
): Promise<Transfer> {
  refuseOversize(file);
  const { contentType, ...rest } = options;
  const stored = taken(
    await client.POST("/blobs", {
      body: file as Blob,
      ...(contentType && { headers: { "Content-Type": contentType } }),
      signal: start.signal,
    }),
  );
  return startImport(client, { ...rest, blob: stored.hash }, start);
}

function refuseOversize(file: Blob | ArrayBuffer | ArrayBufferView): void {
  const size = sizeOf(file);
  if (size > FILE_MOST) {
    throw new TransferRefusedError(
      0,
      "file_too_large",
      `The file is ${String(size)} bytes, more than the ${String(FILE_MOST)} bytes (64 MiB) a transfer reads. Nothing was sent.`,
    );
  }
}

/**
 * Reads a transfer.
 *
 * A read that fails with a network error, a `408`, `429`, `502`, `503` or `504` is sent again for up to `retryForMs`, after the `Retry-After` the server named or a growing pause. A `Retry-After` longer than the time left throws the refusal instead. Every error carries `transferId`.
 */
export async function getTransfer(
  client: MarfaClient,
  id: string,
  options: RequestOptions = {},
): Promise<Transfer> {
  return carrying(id, () =>
    patiently(
      async () =>
        taken(
          await client.GET("/transfers/{id}", {
            params: { path: { id } },
            signal: options.signal,
          }),
          id,
        ),
      options,
    ),
  );
}

/**
 * Reads a transfer until it reaches a phase, pausing longer after each read.
 *
 * Each read is sent again as {@link getTransfer} does, with its own `retryForMs`. Every error carries `transferId`, an abort included.
 */
export async function waitForTransfer(
  client: MarfaClient,
  id: string,
  options: WaitOptions = {},
): Promise<Transfer> {
  const until = options.until ?? ENDED;
  const maxDelay = options.maxDelayMs ?? 5000;
  let delay = options.initialDelayMs ?? 250;
  return carrying(id, async () => {
    for (;;) {
      const transfer = await getTransfer(client, id, options);
      if (until.includes(transfer.phase)) return transfer;
      if (ENDED.includes(transfer.phase))
        throw new TransferEndedError(transfer);
      await sleep(delay, options.signal);
      delay = Math.min(delay * 2, maxDelay);
    }
  });
}

/**
 * Writes what a previewed import showed and returns the transfer.
 *
 * A confirm whose answer was lost is sent again only while a read shows the transfer still `previewed`, so the write is never asked for twice. When the read shows another phase, that transfer is returned. Failures are retried as {@link getTransfer} does, and every error carries `transferId`.
 */
export async function confirmTransfer(
  client: MarfaClient,
  id: string,
  options: RequestOptions = {},
): Promise<Transfer> {
  return carrying(id, async () => {
    const patience = new Patience(
      options.retryForMs ?? 120_000,
      options.signal,
    );
    for (;;) {
      try {
        return taken(
          await client.POST("/transfers/{id}/confirm", {
            params: { path: { id } },
            signal: options.signal,
          }),
          id,
        );
      } catch (error) {
        await sleep(patience.wait(error), options.signal);
      }
      const reading = await getTransfer(client, id, options);
      if (reading.phase !== "previewed") return reading;
    }
  });
}

/**
 * Stops a transfer. What it saved stands. Returns the transfer, or only its status when the caller maintains the instance and did not start it.
 *
 * A cancel is sent again as {@link getTransfer} does, since a second cancel of an ended transfer changes nothing. Every error carries `transferId`.
 */
export async function cancelTransfer(
  client: MarfaClient,
  id: string,
  options: RequestOptions = {},
): Promise<Transfer | TransferStatus> {
  return carrying(id, () =>
    patiently(
      async () =>
        taken(
          await client.POST("/transfers/{id}/cancel", {
            params: { path: { id } },
            signal: options.signal,
          }),
          id,
        ),
      options,
    ),
  );
}

/**
 * Starts an export, waits for it to end and downloads its file. Throws {@link TransferEndedError} when it does not complete.
 *
 * The start, the reads and the download are retried as {@link startImport} and {@link getTransfer} do. A file whose size is not the report's `size_bytes` is fetched again, then refused with code `file_incomplete` and status `0`. Every error after the start carries `transferId`.
 */
export async function exportAndDownload(
  client: MarfaClient,
  options: TransferExport,
  wait: DownloadOptions = {},
): Promise<{ transfer: Transfer; file: Blob; name: string }> {
  const started = await startTransfer(client, { export: options }, wait);
  return carrying(started.id, async () => {
    const transfer = await waitForTransfer(client, started.id, {
      ...wait,
      until: ["completed"],
    });
    const report = transfer.report as
      { file_name?: string; size_bytes?: number | null } | undefined;
    const file = await patiently(async () => {
      const downloaded = await client.GET("/transfers/{id}/file", {
        params: { path: { id: transfer.id } },
        parseAs: "blob",
        signal: wait.signal,
      });
      // openapi-fetch 0.17 answers an empty 200 (Content-Length: 0) with no data.
      const blob =
        downloaded.response.ok && downloaded.data === undefined
          ? new Blob()
          : taken(downloaded, transfer.id);
      const expected = report?.size_bytes;
      if (typeof expected === "number" && blob.size !== expected) {
        throw new TransferRefusedError(
          0,
          "file_incomplete",
          `The file is ${String(blob.size)} bytes, but the export wrote ${String(expected)}.`,
          undefined,
          transfer.id,
        );
      }
      return blob;
    }, wait);
    return { transfer, file, name: report?.file_name ?? "export" };
  });
}
