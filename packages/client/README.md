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

An operation that takes raw bytes, such as `POST /blobs`, takes them as a `Blob`, an `ArrayBuffer`, a typed array or a `ReadableStream`, sent as they are, with the `Content-Type` the caller names, else a `Blob`'s own type, else the one the operation declares: `await marfa.POST("/blobs", { body: bytes, headers: { "Content-Type": "image/png" } })`. To have Marfa fetch the bytes from a public web address instead, send the address: `await marfa.POST("/blobs/fetch", { body: { url } })`.

## The contract

The client carries the contract version it was generated for as `CONTRACT_VERSION`, and every answer the server sends carries its own as the `X-Marfa-Contract` header. A client that `createClient` made checks that header on each answer before handing it on: one that names another contract, or a success that names none, is refused with `ContractMismatchError`. An error answer with no header is handed on as it came, since a proxy in front of the server answers without one and its status is still the truth. The credential is sent only under the `baseUrl` the client was made for, and never after a redirect. One that is empty, or holds a character a bearer token cannot (RFC 6750's `b64token`), is refused by `createClient` with a `TypeError` that never repeats it. Both happen inside the client's own `fetch`, so middleware added with `client.use` sees a request without the credential and an answer already checked.

The requests that sign an app in are the OAuth standards', and name no contract. `readAuthorizationServer` refuses an instance on another contract with `ContractMismatchError`, except in a web page, where a browser hides the header of that answer.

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

## Sign an app in

An app signs in with OAuth, once the owner approves it. The app opens the approval page, catches the address the browser comes back to and stores the tokens. The client makes the requests and checks the answers.

```ts
import {
  createClient,
  createSignIn,
  readAuthorizationServer,
} from "@withmarfa/client";

const redirectUri = "com.example.photoframe:/callback";
const scope = "core.file.image:read offline_access";

const server = await readAuthorizationServer("https://marfa.example.com");
const signIn = createSignIn({ server });
const { client_id: clientId } = await signIn.register({
  client_name: "Photo frame",
  software_id: "com.example.photoframe",
  application_type: "native",
  redirect_uris: [redirectUri],
  grant_types: ["authorization_code", "refresh_token"],
  scope,
});

// Ask for approval: open request.url in the owner's browser.
const request = await signIn.authorizationRequest({
  clientId,
  redirectUri,
  scope,
});
// `url` is the whole address that the browser came back to.
const tokens = await signIn.exchange(request, { url });

const marfa = createClient({
  baseUrl: server.issuer,
  credential: tokens.access_token,
});

if (tokens.refresh_token) {
  // When tokens.expires_at is near:
  const next = await signIn.refresh({
    clientId,
    refreshToken: tokens.refresh_token,
  });

  // To disconnect:
  await signIn.revoke({ clientId, token: next.refresh_token });
}
```

`server`, `request` and the tokens are plain JSON. Store `server`, `clientId` and the tokens together, to refresh and disconnect later without reading or registering again. To finish the exchange in another process or after a restart, store `request`, keep it secret, and delete it before you call `exchange`: a code sent twice, as when a callback page reloads, ends the tokens that it gave.

### Ask for approval again

Marfa removes an app that nobody approved, after an hour by default, and an owner can change the address that the instance signs people in at. In both cases, the approval stops on one of Marfa's own pages and never returns to the app. Before each approval that uses a stored `server` and `clientId`, do the following:

1. Read the metadata again with `readAuthorizationServer(server.issuer)`. If the address changed, it throws `SignInMismatchError` with the new `issuer`, or `SignInInterruptedError` when nothing answers at the old one.
2. Call `signIn.isRegistered(clientId)`. If it resolves to `false`, register again. A web page without an approval can't read this answer and gets `SignInInterruptedError`, so it also registers again.

### Handle errors

The sign-in helpers throw these errors:

- **`SignInRefusedError`**: Marfa refused. Its `code` says what to do next:
  - `invalid_grant`: Ask for approval again. From `refresh`, the sign-in is over. From `exchange`, the code can't be used, so keep any tokens the app already holds.
  - `invalid_client`: Marfa no longer knows the app. Register again, and then ask for approval.
  - Any other code: Keep the tokens. A `status` of `0` means that the refusal came back to the redirect address, such as `access_denied` when the owner doesn't allow the app.
- **`SignInInterruptedError`**: The request got no answer, or an answer from something other than Marfa, such as a proxy. What Marfa did is unknown, so keep the tokens and try again later.
- **`SignInMismatchError`**: What answered isn't what was asked, and nothing more was sent. When its `reason` is `another_issuer` after `readAuthorizationServer`, the instance signs apps in at `issuer`: confirm that address with the owner, and then read the metadata there.

A web page can read Marfa's answers to `exchange`, `refresh` and `revoke` only while the owner's approval covers its address or the `cors_origins` setting names it. After the owner disconnects the app, `refresh` therefore throws `SignInInterruptedError`, not `invalid_grant`, in a web page that `cors_origins` doesn't name. If `readAuthorizationServer` succeeds while `refresh` keeps throwing that error, offer to sign in again.

### Refresh from one place at a time

Marfa replaces the refresh token at each refresh, and ends the sign-in when a refresh token is used twice. Within one JavaScript context, the client sends each refresh token once and gives every caller the newest tokens. A browser extension's pages and its worker are separate contexts, and so are two tabs or two processes. Two loaded copies of this package, such as one through `import` and one through `require`, count as two contexts. An app with more than one takes a lock around the whole of these steps: read the stored tokens, check that they still need a refresh, refresh, and save.

```ts
const accessToken = () =>
  navigator.locks.request("marfa-refresh", async () => {
    const stored = await loadTokens();
    if (stored.expires_at > Date.now() + 60_000) return stored.access_token;
    const next = await signIn.refresh({
      clientId,
      refreshToken: stored.refresh_token,
    });
    await saveTokens(next);
    return next.access_token;
  });
```

- **Keep one stored copy that every context reads,** such as `localStorage`, or `chrome.storage.local` in an extension. `sessionStorage` isn't one: a browser can copy it into a tab that the page opens, and the lock can't protect two copies.
- **Take the same lock for every other change to the stored tokens:** when you save the tokens of an exchange and when you disconnect. Otherwise, a refresh that is under way can overwrite a new sign-in.
- **Separate processes use a file lock,** or leave refreshing to one process.
- **Save the new tokens before anything uses them.**

If a refresh gets no answer, you can send it again with the same token: if the first one went through, Marfa answers `invalid_grant`, and the owner approves the app again.

## What it does not do

It sends what the document declares and hands back what the server answered. Apart from the transfer helpers, it does not retry, poll a bulk job, read the event stream, verify a webhook's signature or resolve a conflict: a refusal comes back as the server's envelope, with `Retry-After` on the response where the server sent one. The sign-in helpers don't open the approval page, store tokens or refresh before a token expires.

## Generating

`src/generated/schema.ts` and `src/generated/byte-bodies.ts` come from `scripts/generate-schema.ts`, which runs [openapi-typescript](https://openapi-ts.dev) with a request body of `format: binary` typed as bytes rather than a string, and `src/generated/contract.ts` from `scripts/generate-contract.ts`, all read off `openapi.json` by `pnpm generate` at the repository root. They are committed and none is edited by hand; CI's "Generated clients are fresh" job regenerates them into an emptied `src/generated/` and refuses any difference, including a file there the generator did not write. Requests go through [openapi-fetch](https://openapi-ts.dev/openapi-fetch/).
