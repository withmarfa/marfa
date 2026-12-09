# @withmarfa/client

The TypeScript SDK for a Marfa instance, generated from the repository's `openapi.json`. Paths, parameters, bodies and answers are typed from the document: a path the document does not name, or a required parameter left out, does not compile. Ranges and formats the document states only in prose are the server's to refuse.

The package loads through `import` and through `require`, so it works in an ES module project and in a CommonJS one, including a TypeScript project compiled with `module` set to `node16` or `nodenext`.

```ts
import { createClient, pages } from "@withmarfa/client";

const marfa = createClient({
  baseUrl: "https://marfa.example.com",
  credential: process.env.MARFA_API_KEY ?? "",
});

const { data: detail, error } = await marfa.GET("/items/{id}", {
  params: { path: { id } },
});

const everyItem = pages(async (cursor) => {
  const { data } = await marfa.GET("/items", {
    params: { query: { cursor } },
  });
  if (!data) throw new Error("the listing was refused");
  return data;
});
for await (const item of everyItem) {
  // every row, page by page
}
```

An operation that takes raw bytes, such as `POST /blobs`, takes them as a `Blob`, an `ArrayBuffer`, a typed array or a `ReadableStream`, sent as they are, with the `Content-Type` the caller names, else a `Blob`'s own type, else the one the operation declares: `await marfa.POST("/blobs", { body: bytes, headers: { "Content-Type": "image/png" } })`.

## The contract

The client carries the contract version it was generated for as `CONTRACT_VERSION`, and every answer the server sends carries its own as the `X-Marfa-Contract` header. The client checks that header on each answer before handing it on: one that names another contract, or a success that names none, is refused with `ContractMismatchError`. An error answer with no header is handed on as it came, since a proxy in front of the server answers without one and its status is still the truth. The credential is sent only under the `baseUrl` the client was made for, and never after a redirect. One that is empty, or holds a character a bearer token cannot (RFC 6750's `b64token`), is refused by `createClient` with a `TypeError` that never repeats it. Both happen inside the client's own `fetch`, so middleware added with `client.use` sees a request without the credential and an answer already checked.

## Pages

Every list or search response, including a page of table rows, has the shape `{ data, next_cursor }`. `pages` walks one to the end, following `next_cursor` until it is `null`. A page can be short, or empty, with a cursor still to follow, so the walk never stops on a short page.

## Spreadsheet transfers

Helpers start, follow and end the server's spreadsheet transfers. `uploadAndImport` uploads a file of up to 64 MiB and starts an import that stops at `previewed`. `waitForTransfer` reads a transfer with growing pauses and stops when its `AbortSignal` aborts, which does not cancel the transfer. `confirmTransfer` and `cancelTransfer` act on one by ID, and `exportAndDownload` starts an export and returns its file, checked against the size the report names.

Every start sends an `Idempotency-Key`, random or `StartOptions.idempotencyKey`. A start, a read, a confirm, a cancel or a download that fails with a network error or a `408`, `429`, `502`, `503` or `504` is sent again, a start also after `409 idempotency_key_in_flight`, for up to `retryForMs` (120000 by default) from its first failure. A `Retry-After` longer than the time left throws the refusal rather than sending early. A confirm whose answer was lost is sent again only while the transfer still reads `previewed`.

A refusal throws `TransferRefusedError` with its `status` and `code`. A start that never receives its transfer throws that refusal, or the network error, with no id. After a transfer has started, a refusal carries `transferId`, and a request that got no answer, or was aborted, throws `TransferInterruptedError` with that id and its `cause`. `TransferEndedError` carries it too: a transfer that ends in a phase you did not wait for throws it with the transfer. A file over 64 MiB, or a download whose size stays different from `size_bytes`, throws `TransferRefusedError` with status `0`.

```ts
const started = await uploadAndImport(marfa, file, {
  format: "csv",
  type: "acme.deal",
  name: "deals-2026",
  contentType: "text/csv",
});
const preview = await waitForTransfer(marfa, started.id, {
  until: ["previewed"],
});
// Show preview.preview to the person, then:
await confirmTransfer(marfa, started.id);
const report = await waitForTransfer(marfa, started.id);
```

## What it does not do

It sends what the document declares and hands back what the server answered. Apart from the transfer helpers, it does not retry, poll a bulk job, read the event stream, verify a webhook's signature or resolve a conflict: a refusal comes back as the server's envelope, with `Retry-After` on the response where the server sent one.

## Generating

`src/generated/schema.ts` and `src/generated/byte-bodies.ts` come from `scripts/generate-schema.ts`, which runs [openapi-typescript](https://openapi-ts.dev) with a request body of `format: binary` typed as bytes rather than a string, and `src/generated/contract.ts` from `scripts/generate-contract.ts`, all read off `openapi.json` by `pnpm generate` at the repository root. They are committed and none is edited by hand; CI's "Generated clients are fresh" job regenerates them into an emptied `src/generated/` and refuses any difference, including a file there the generator did not write. Requests go through [openapi-fetch](https://openapi-ts.dev/openapi-fetch/).
