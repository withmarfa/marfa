# Errors

What every refusal looks like, and the refusals no other chapter owns. A refusal that belongs to one operation is stated with that operation, under its code. This chapter states the envelope, the closed set of codes, the headers a refusal carries, the answers to a request that is not read as JSON, to a path no operation serves, to a write that meets contention, to a volume with no room, to a fault and to an `Idempotency-Key` that cannot be served, what a refusal names of a missing grant or of an item in the bin, the limits a stream and a housekeeping job meet, a type whose parent chain cannot be resolved, and what the server reports of a failed database statement. The `409` envelopes of a stale write are `versions.md`'s, the answer to a reach that has changed is `reach.md`'s, and the answer to a write naming another instance is `instance.md`'s.

## The envelope

### `errors/envelope`

When the server refuses a request other than `HEAD`, the server MUST answer a JSON body whose `error` object carries `code` and `message`, both strings, unless the answer is the page of `errors/html-page`, a page under `/auth/*` that refuses in plain text or as an HTML page, or an error an OAuth protocol endpoint under `/oauth/` answers in the shape of RFC 6749, RFC 6750, RFC 7009, RFC 7591 or RFC 8628.

**Reason:** a client reads every refusal of the server's own from one shape, whichever operation answered it.

**Tests:** `compliance/instance.test.ts › answers 404 not_found in the standard envelope for a path it does not serve`, `compliance/unmatched-paths.test.ts › answers a GET to a path no door serves 404 not_found in the envelope, to a caller with a credential and to one without`, `compliance/internal-error.test.ts › answers 500 internal_error with the code and a fixed message and nothing else, and the instance answers again once it is gone`.

### `errors/details-object`

When the server carries `details` in the `error` object of a refusal, the server MUST give `details` as an object.

**Tests:** `compliance/write-refusal-details.test.ts › answers 404 with details.trashed to a key that may read the type, and nothing to one that may not`, `compliance/stream-capacity.test.ts › answers 503 stream_capacity_exhausted to the viewer past the cap, on either stream, and admits one again once a viewer leaves`.

### `errors/entry-path`

When the server carries `details.errors` in the `error` object of a refusal, whatever its code, the server MUST give each entry as an object whose `message` is a string that says what the fault is and whose `path` is a string that names where it is: an RFC 6901 JSON pointer from the root of the JSON the server judged (the request body for a write, the tool's arguments for a call of an MCP tool, the entry for a refusal a bulk page reports on one entry or inside its rollback, the write of the item for an item a job reports, the line for a line of an archive or a transfer, and the definition for a type), such as `/properties/title`, `/tags/1`, `/properties/roles/1` or `/occurred_at`, or, for a fault in a query parameter, a header or a path parameter, its bare name with no leading `/`, such as `limit`.

**Reason:** a client or a device reads every fault of every code from the same two members, and follows one pointer to what it sent, so none keeps a table of which code names its fault in which form.

**Tests:** `compliance/refusal-entries.test.ts › names a refused property in path, with its message, on an invalid_properties refusal`, `› names a refused type in path, with its message, on a validation_error refusal`, `› names a refused schema member in path, with its message, on an invalid_schema refusal`, `› names each fault by a JSON pointer into the body, whatever the code, and a query parameter by its name`, `› names a fault in a call of an MCP tool by a pointer into the tool's arguments`, `› points into what was sent, at every door that writes`.

### `errors/field-beside-entries`

When a refusal carries both `details.field` and `details.errors`, the server MUST name in `details.field` the field that the `path` of one entry points at, or a field that contains it: as a member of that `path`, such as `vendor_id` for `/properties/vendor_id` or `events` for `/events/1`, or as its members joined by `.`, such as `properties.recurrence` for `/properties/recurrence`.

**Reason:** `details.field` names the field a refusal is about, and each entry locates a fault and is what a client maps to a field, so a client that shows either shows the same field, or the list or object that holds it.

**Tests:** `compliance/links.test.ts › refuses a second item a link another holds, on a create and a natural-key upsert`, `compliance/restore-archive.test.ts › leaves no item, type, edge type, blob, event or audit record behind when a later item is refused`, `compliance/webhooks.test.ts › refuses a wildcard subscription while a named one on the same event is delivered`.

### `errors/write-field-entry`

When the server refuses a write to an item or an edge with `details.field`, the server MUST carry `details.errors` with an entry whose `path` points at that field or inside it, as `errors/field-beside-entries` reads it.

**Reason:** a device reads a refused field from `details.errors` alone, so a refusal that names its field only in `details.field` reaches an app with no field.

**Tests:** `compliance/links.test.ts › refuses a second item a link another holds, on a create and a natural-key upsert`, `compliance/refusal-entries.test.ts › names a missing member of an item or edge write in an entry beside details.field`, `› names a blob_ref the credential may not read in an entry, on a create and on a bulk page's entry`.

### `errors/entry-no-field`

The server MUST NOT carry a `field` member in an entry of `details.errors`.

**Reason:** an entry names its fault under `path` alone (`errors/entry-path`), so a reader finds one key, not two.

**Tests:** `compliance/refusal-entries.test.ts › names a refused property in path, with its message, on an invalid_properties refusal`, `› names a refused type in path, with its message, on a validation_error refusal`, `› names a refused schema member in path, with its message, on an invalid_schema refusal`.

### `errors/status-absent`

The server MUST NOT carry a `status` member in the `error` object of a refusal.

**Reason:** the HTTP status is the answer's own, so the `error` object has the same members at every door: `code`, `message` and, where there is one, `details`.

**Tests:** `compliance/instance.test.ts › answers 404 not_found in the standard envelope for a path it does not serve`, `compliance/unmatched-paths.test.ts › answers a GET to a path no door serves 404 not_found in the envelope, to a caller with a credential and to one without`, `compliance/internal-error.test.ts › answers 500 internal_error with the code and a fixed message and nothing else, and the instance answers again once it is gone`, `correctness/item-versioning.test.ts › a stale write answers version_conflict with a three-way envelope`, `› a version no client ever read answers ancestor_unavailable`.

### `errors/code-closed`

The server MUST give the `code` of every refusal it answers in the envelope as one of the codes in the table at the end of this chapter, in lowercase snake case.

**Reason:** a client branches on the code, so a code outside the table is one no client was told of. The OAuth protocol endpoints under `/oauth/` answer their own errors with the codes of their RFCs, and a page under `/auth/*` refuses in plain text.

**Tests:** `compliance/error-codes.test.ts › answers every refusal across the published operations with a code from the table`.

### `errors/html-page`

If a request's `Accept` header names `text/html` and does not name `application/json` before it, then the server MUST answer a refusal it would give in the envelope with an HTML page of the refusal's status in place of the JSON body, other than a `409 version_conflict`, a `409 ancestor_unavailable` or an answer replayed for an `Idempotency-Key`.

**Reason:** a person who follows a stale link is not handed a JSON body shown as raw text. A program that sends no such header is answered in the envelope.

**Tests:** `compliance/refusal-headers.test.ts › rides a page a browser is sent in place of the body, for a request that prefers HTML`.

## The headers of an answer

### `errors/code-header`

When the server answers a refusal in the envelope, the server MUST carry the body's `error.code` in the `X-Error-Code` header.

**Reason:** a client or a proxy reads the refusal without parsing the body.

**Tests:** `compliance/refusal-headers.test.ts › repeats the body's code on a refusal of each status 400, 401, 403, 404, 409, 413 and 422`, `› repeats the body's code on a 429 and on a 503, which a server booted for them answers`, `compliance/metadata-routes.test.ts › answers 404 for an unknown item on every metadata door`, `compliance/unmatched-paths.test.ts › answers a GET to a path no door serves 404 not_found in the envelope, to a caller with a credential and to one without`, `compliance/internal-error.test.ts › answers 500 internal_error with the code and a fixed message and nothing else, and the instance answers again once it is gone`.

### `errors/html-page-code-header`

When the server answers a refusal with the page of `errors/html-page`, the server MUST carry the refusal's code in the `X-Error-Code` header.

**Tests:** `compliance/refusal-headers.test.ts › rides a page a browser is sent in place of the body, for a request that prefers HTML`.

### `errors/request-id`

The server MUST carry an `X-Request-ID` header on every answer to a request it reads, a refusal included.

**Reason:** it is the value a caller quotes to find its request in the server's log.

**Tests:** `compliance/refusal-headers.test.ts › is on the answer to every published door, served or refused, to a caller with a credential and to one without`.

### `errors/request-id-echo`

When a request to a path outside `/inbound/` carries an `X-Request-ID` of 1 to 128 letters, digits, underscores and hyphens, the server MUST answer with that value in `X-Request-ID`, whether it serves the request or refuses it.

**Reason:** a request to `/inbound/` comes from a sender and not a Marfa client, and its headers are content (`inbound-webhooks/request-id-own`).

**Tests:** `compliance/refusal-headers.test.ts › is the caller's own, on a served answer and on a refusal, when the caller sent one of 1 to 128 letters, digits, underscores and hyphens`, `› answers a body that is not JSON with a 400 that carries X-Request-ID and no X-Error-Code, where Marfa's own doors carry both`.

### `errors/request-id-replaced`

If a request to a path outside `/inbound/` carries an `X-Request-ID` of more than 128 characters, or one with a character other than a letter, digit, underscore or hyphen, then the server MUST answer with an `X-Request-ID` of its own, of 1 to 128 letters, digits, underscores and hyphens.

**Tests:** `compliance/refusal-headers.test.ts › is one of the server's own, not the caller's, when the caller sent more than 128 characters or one outside letters, digits, underscore and hyphen`.

### `errors/request-id-fresh`

When a request to a path outside `/inbound/` carries no `X-Request-ID`, the server MUST answer with an `X-Request-ID` that differs from the one it gave every other request that sent none.

**Tests:** `compliance/refusal-headers.test.ts › is a different one of the server's own for each request that sent none`.

### `errors/request-id-replay`

When the server replays an answer for an `Idempotency-Key`, the server MUST carry the `X-Request-ID` of the retry and not that of the first request.

**Tests:** `compliance/refusal-headers.test.ts › is the retry's own on an answer replayed for an Idempotency-Key`.

## A body that is not read as JSON

### `errors/body-invalid-json`

If a request to an operation other than `POST /oauth/register` that takes a JSON body sends a body that is not valid JSON under a JSON `Content-Type`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/adversarial.test.ts › malformed JSON body returns 400 validation_error`.

### `errors/body-empty`

If a request to an operation other than `POST /oauth/register` that takes a JSON body sends an empty body under a JSON `Content-Type`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/adversarial.test.ts › empty body POST returns 400 validation_error`.

### `errors/body-not-object`

If a request to an operation other than `POST /oauth/register` that takes a JSON object sends a JSON array in its place, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/adversarial.test.ts › array instead of object returns 400 validation_error`.

### `errors/json-content-type`

When a request to an operation other than `POST /oauth/register` that takes a JSON body is not sent with a JSON `Content-Type`, because the header is missing or names another type, with a body or without one, the server MUST answer `400 validation_error`.

**Reason:** a body that is not read as JSON would reach the operation as an empty object, and an operation whose schema accepts `{}` would run a write the caller never sent, such as replacing an extension namespace's data with `{}`. A client that forgets the header is told, instead of losing data or learning nothing.

**Tests:** `compliance/json-body-doors.test.ts › refuses a body that is missing or not sent as JSON with 400 validation_error on every such door`.

### `errors/json-content-type-nothing`

If a request to an operation other than `POST /oauth/register` that takes a JSON body is not sent with a JSON `Content-Type`, then the server MUST NOT perform the operation's write.

**Tests:** `compliance/json-body-doors.test.ts › changes nothing on these doors when the body is not sent as JSON`.

### `errors/json-content-type-spelling`

When a request to an operation other than `POST /oauth/register` that takes a JSON body is sent with a `Content-Type` of `application/json` or `application/<name>+json`, in any case and with or without parameters, the server MUST read the body as JSON.

**Tests:** `compliance/json-body-doors.test.ts › still reads a body sent as JSON, whatever the case or parameters of its type`, `› writes each of these doors when the body is sent as JSON`.

### `errors/json-order`

When a request to an operation requiring a credential, other than `POST /oauth/register`, that takes a JSON body meets more than one of these refusals, the server MUST give the first in this order: no credential, `401 unauthorized`; a standing permission the operation checks before it reads the body, `403 forbidden`; a body not sent as JSON, `400 validation_error`; the grant the stored item's type asks for, `403 type_not_permitted`.

**Reason:** a caller that may not use the operation learns that first, whatever it sent. The grant on an item's type is checked against the stored item after the body is read, so a key without it is answered `400` for a body that is not JSON, which tells it nothing about the item.

**Tests:** `compliance/json-body-doors.test.ts › answers 401 on every JSON door to a request with no credential, whatever body it sent, where a credential reaches the body's refusal`, `› answers 403 forbidden to a key lacking the standing permission a door checks, where a key holding it is answered 400 for the same body`, `› answers 400 to a key that holds no grant on an item's type, since that grant is checked after the body, and 403 once the body is JSON`.

## A body key the operation does not declare

A request body that names a key its operation does not declare is refused where every operation refuses it. The keys are named in `details.unknown_body_fields`, which holds each key's path from the root of the body: a top-level key by its name, and a key inside an object the operation fixes the keys of by its dotted path, such as `filter.since`.

### `errors/undeclared-body-key`

If a request to an operation that takes a JSON body carries a top-level key the operation does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields`, except on `PUT /items/{id}/extensions/{namespace}`, `POST /oauth/register`, `POST /types`, `PUT /types/{id}`, `POST /types/normalize` and `POST /edge-types`.

**Reason:** a key the server dropped answers a request half performed as success. A caller who misspells `dry_run`, or sends `data` where `properties` belongs, is told the whole of it landed. The two bodies left open are open by design, and the four that define a schema refuse the key as `invalid_schema`, which `types/unknown-key` and `edges/types-register-unknown-key` state.

**Tests:** `compliance/undeclared-body-keys.test.ts › refuses %j as undeclared, naming each key, and writes nothing`, `compliance/owner.test.ts › refuses a key the claim does not declare without consuming valid setup proof`.

### `errors/undeclared-body-key-underscore`

If a request to an operation that takes a JSON body carries a top-level key the operation does not declare and that starts with an underscore, then the server MUST answer `400 validation_error` naming the key in `details.unknown_body_fields`, except on the operations `errors/undeclared-body-key` excepts.

**Reason:** the query string reserves the underscore for the client (`search-and-filters/undeclared-key`) because a client that appends a cache-buster to a URL has no other place to put it. A body has no such need: its client writes every key, and what it keeps for itself has a declared place in `properties`, a tag or an extension. A prefix that the server ignored in a body would be a second way for a dropped field to look like success.

**Tests:** `compliance/undeclared-body-keys.test.ts › refuses %j as undeclared, naming each key, and writes nothing`, `compliance/connector-codes.test.ts › refuses a body field it does not declare, on every connector and inbound operation that takes a body`, `compliance/bulk-limits.test.ts › refuses a body key the bulk-action operation does not declare, naming it`.

### `errors/undeclared-body-key-order`

The server MUST list the keys in `details.unknown_body_fields` in ascending order, whichever order the body sent them in.

**Tests:** `compliance/undeclared-body-keys.test.ts › come in ascending order, whatever order the body sent them in`.

### `errors/undeclared-body-key-nothing`

If the server refuses a request under `errors/undeclared-body-key`, then the server MUST NOT perform the operation's write.

**Tests:** `compliance/undeclared-body-keys.test.ts › refuses %j as undeclared, naming each key, and writes nothing`.

### `errors/undeclared-body-key-open`

The server MUST NOT refuse a top-level key of the body of `PUT /items/{id}/extensions/{namespace}` or of `POST /oauth/register` as undeclared.

**Reason:** the first body is the extension's own document, whose keys its namespace decides. The second follows RFC 7591, under which a server ignores client metadata it does not understand.

**Tests:** `compliance/undeclared-body-keys.test.ts › PUT /items/{id}/extensions/{namespace} stores the extension's own document, whatever its keys`, `› POST /oauth/register ignores client metadata it does not understand`.

## Registration

### `errors/register-wrong-content-type`

When `POST /oauth/register` carries a body under a `Content-Type` other than `application/json`, in any case and with or without parameters, the server MUST answer `400` with a body of only `error`, set to `invalid_client_metadata`, and `error_description`.

**Reason:** RFC 7591 refuses client metadata the server cannot read as `invalid_client_metadata`, so a client reads every refusal of registration in that one shape.

**Tests:** `compliance/json-body-doors.test.ts › refuses a registration that is not sent as JSON 400 invalid_client_metadata in the shape of RFC 7591`, `compliance/declared-refusals.test.ts › is refused 400 in the shape the document declares for a body that is not JSON`.

### `errors/register-bearer-refused`

When `POST /oauth/register` sends, as JSON, a registration the server accepts from a caller with no credential, and carries an `Authorization` bearer, an API key included, the server MUST answer `401` with a body whose `error` is `invalid_token`.

**Reason:** registration takes no credential, so a bearer it is sent is read as an initial access token.

**Tests:** `compliance/declared-refusals.test.ts › is refused 401 invalid_token in the RFC's shape, and registers with no credential`.

### `errors/register-wrong-content-type-headers`

When the server answers `POST /oauth/register` with `400 invalid_client_metadata` for a body that is not JSON, the server MUST NOT carry `X-Error-Code` on the answer.

**Reason:** the answer is in the registration standard's shape and not the envelope, where a refusal carries the header.

**Tests:** `compliance/refusal-headers.test.ts › answers a body that is not JSON with a 400 that carries X-Request-ID and no X-Error-Code, where Marfa's own doors carry both`.

## An `Idempotency-Key` that cannot be served

### `errors/idem-reused-json`

If a credential repeats an `Idempotency-Key` whose first answer the server kept, with a request that differs from the first only in whether its body is sent with a JSON `Content-Type`, then the server MUST answer `422 idempotency_key_reused`.

**Reason:** the first request was refused by `errors/json-content-type` or read as JSON, so the two are different requests, and replaying a refusal would tell the caller to do what it just did.

**Tests:** `compliance/json-body-doors.test.ts › answers 422 idempotency_key_reused to a retry sent as JSON after a first request that was not, and writes nothing`, `› answers 422 idempotency_key_reused to a retry not sent as JSON after a first request that was, and replays nothing`.

### `errors/idem-json-spelling`

When a credential repeats an `Idempotency-Key` whose first answer the server kept, with a request that differs from the first only in how it spells the JSON `Content-Type`, the server MUST replay the first answer.

**Reason:** two spellings of one type, such as with and without `charset=utf-8`, are the same request.

**Tests:** `compliance/json-body-doors.test.ts › replays to a retry that spells the JSON type another way`.

### `errors/idem-in-flight`

When a credential repeats, under one `Idempotency-Key`, a request whose first sending claimed the key less than 60 seconds earlier and has not been answered, the server MUST answer `409 idempotency_key_in_flight`.

**Reason:** the claim is what stops two arrivals of one key both writing, so the one that did not take it is told to ask again. The status is `409` because something else did get there first.

**Tests:** `compliance/idempotency-refusals.test.ts › answers 409 idempotency_key_in_flight and writes nothing, until the claim is past its lease`.

### `errors/idem-in-flight-nothing`

When the server answers `409 idempotency_key_in_flight`, the server MUST NOT run the write.

**Tests:** `compliance/idempotency-refusals.test.ts › answers 409 idempotency_key_in_flight and writes nothing, until the claim is past its lease`.

### `errors/idem-lease`

If the first request under an `Idempotency-Key` ended without recording an answer, then the server MUST run the write for a retry of the same request once the claim is older than 60 seconds.

**Reason:** a writer that dies between claiming and answering leaves a claim nothing completes, and without a lease the one failure the key exists for would refuse its retry for good.

**Tests:** `compliance/idempotency-refusals.test.ts › answers 409 idempotency_key_in_flight and writes nothing, until the claim is past its lease`.

### `errors/idem-not-retained`

When a credential repeats, under one `Idempotency-Key`, a request whose first answer was larger than 1,048,576 bytes, and `items/replay-reauthorized` would let it replay that answer, the server MUST answer `422 idempotency_result_not_retained`.

**Reason:** a record keeps the first answer's status and drops its body above that size, because the alternative is a record of unbounded size per key or a second write. The status is `422` and not `409` because nothing got there first.

**Tests:** `compliance/idempotency-refusals.test.ts › answers 422 idempotency_result_not_retained, naming the first status, and writes nothing again`, `› replays an answer within the bound, so the refusal belongs to the size`.

### `errors/idem-not-retained-status`

When the server answers `422 idempotency_result_not_retained`, the server MUST carry the status the first answer carried in `details.original_status`.

**Reason:** the repeat learns what the first attempt returned and that it was not repeated.

**Tests:** `compliance/idempotency-refusals.test.ts › answers 422 idempotency_result_not_retained, naming the first status, and writes nothing again`.

### `errors/idem-not-retained-nothing`

When the server answers `422 idempotency_result_not_retained`, the server MUST NOT run the write again.

**Tests:** `compliance/idempotency-refusals.test.ts › answers 422 idempotency_result_not_retained, naming the first status, and writes nothing again`.

### `errors/idem-contract-changed-status`

When the server answers `422 idempotency_contract_changed`, the server MUST carry the status the first answer carried in `details.original_status`.

**Reason:** a device learns whether the first attempt took effect, so it neither takes a write that applied for one that did not nor sends it again under a fresh key.

**Tests:** `compliance/idempotency-refusals.test.ts › answers 422 idempotency_contract_changed, naming the first status, and writes nothing again`.

### `errors/idem-contract-changed-nothing`

When the server answers `422 idempotency_contract_changed`, the server MUST NOT run the write again.

**Tests:** `compliance/idempotency-refusals.test.ts › answers 422 idempotency_contract_changed, naming the first status, and writes nothing again`.

## A path or method no operation serves

### `errors/unmatched-path`

When a request other than `OPTIONS` names a path no operation serves, and is not a `GET` that carries `X-Marfa-Reach`, the server MUST answer `404 not_found`, to a caller with a credential and to one without.

**Tests:** `compliance/unmatched-paths.test.ts › answers a GET to a path no door serves 404 not_found in the envelope, to a caller with a credential and to one without`, `› answers a method other than GET to a path no door serves 404 not_found even when it carries X-Marfa-Reach`, `› answers a GET or POST under /auth/ that no door serves 404 not_found, and a method no door serves there`, `compliance/instance.test.ts › answers 404 not_found in the standard envelope for a path it does not serve`.

### `errors/unmatched-method`

When a request other than `OPTIONS` names a method no operation serves on a path that another method serves, and is not a `GET` or `DELETE` to an MCP endpoint (`mcp/post-only`), the server MUST answer `404 not_found` and not `405`.

**Tests:** `compliance/unmatched-paths.test.ts › answers a method no door serves on a path another method serves 404 not_found, not 405`, `› answers a PATCH to an item's metadata 404 not_found, under an Idempotency-Key it then keeps no record of, and writes nothing`, `› answers a method no door serves 404 not_found whatever instance it names`, `› answers a GET or POST under /auth/ that no door serves 404 not_found, and a method no door serves there`.

### `errors/unmatched-options`

When an `OPTIONS` request is not a preflight that `keys-and-oauth/preflight-takes` or `keys-and-oauth/register-preflight` answers, the server MUST answer `404 not_found`.

**Reason:** no operation takes `OPTIONS`, so a `204` to any other would say one does. A browser reads a preflight without `Access-Control-Allow-Origin` as a refusal whatever its status.

**Tests:** `compliance/unmatched-paths.test.ts › answers an OPTIONS that no preflight rule answers 404 not_found, whether it names an origin nobody approved or none`, `compliance/web-page-origin.test.ts › refuses a preflight for a method no operation at its path takes, for a path none serves, and for a header that is no name`, `compliance/web-page-register.test.ts › answers an OPTIONS to registration that is no preflight for POST 404 not_found`.

### `errors/unmatched-reach`

When a `GET` that names a path no operation serves carries `X-Marfa-Reach`, the server MUST answer `400 validation_error`, whether or not the request carries a credential.

**Reason:** the header is refused where no conditional read exists, before the credential is asked for. It is the first step of `reach/conditional-order`.

**Tests:** `compliance/unmatched-paths.test.ts › answers a GET to a path no door serves 400 validation_error when it carries X-Marfa-Reach, to a caller with a credential and to one without`.

## Contention on the write lock

### `errors/contention`

If a write cannot get the store's write lock within the instance's write wait of five seconds, and the lock is not held by a bulk page that `errors/contention-bulk-wait` describes, then the server MUST answer `503 write_contention`.

**Reason:** a device retries a `5xx` without counting it against the write (`queue-and-verdicts/environmental-uncounted`), and contention is the case that retry exists for. A `500` would name the wrong cause, and a `409` would stop a write that the next attempt would land. The budget is the instance's write wait.

**Tests:** `compliance/write-contention.test.ts › answers 503 write_contention, never 500`, `compliance/bulk-page-answers-others.test.ts › is still refused 503 write_contention behind a lock held for longer than the budget`.

### `errors/contention-declared`

The server MUST declare `503 write_contention` in its OpenAPI document on every operation that takes a credential and on `POST /oauth/register`.

**Reason:** a client generated from the document then knows the refusal it must retry.

**Tests:** `compliance/declared-refusals.test.ts › is declared 503 write_contention on every operation that takes a credential, and on registration`.

### `errors/contention-budget`

When the server answers `503 write_contention` after a write waited for the write lock, the server MUST carry the write wait it spent, in milliseconds, in `details.budget_ms`.

**Tests:** `compliance/write-contention.test.ts › names the write wait it spent in details.budget_ms`.

### `errors/contention-wait`

When a write meets a write lock that is released inside the instance's write wait, the server MUST land the write.

**Tests:** `compliance/write-contention.test.ts › waits out a briefly held lock on the default budget`.

### `errors/contention-bulk-wait`

While a `POST /items/bulk` or `POST /edges/bulk` page holds the write lock and writes an entry within every write wait, whatever its `atomic` says, the server MUST hold a write that waits for the lock until the page ends, rather than answer it `503 write_contention`.

**Reason:** the server answers other requests while a page is written (`items/bulk-answers-reads`), so a write can arrive behind a page that holds the lock for longer than the budget. The wait ends when the page does; a refusal would turn an ordinary wait into a retry. A holder that writes nothing for the budget still meets `errors/contention`.

**Tests:** `compliance/bulk-page-answers-others.test.ts › lands after an atomic page that holds the lock longer than the write wait`, `compliance/bulk-page-answers-others.test.ts › lands after a best-effort page that holds the lock longer than the write wait`, `compliance/bulk-page-answers-others.test.ts › counts a sign-in attempt after an atomic page that holds the lock longer than the write wait`.

### `errors/contention-read`

While writes are held up behind another writer, when an otherwise permitted read uses a valid API key, the server MUST serve the read without waiting for the writes to proceed.

**Reason:** Recording a key's use does not establish authority; waiting for it would make a long restore deny reads to every key whose use is due to be recorded.

**Tests:** `compliance/write-contention.test.ts › serves cold and warm key reads promptly while another writer is held (%s)`.

### `errors/contention-stamp-retry`

When writes proceed again and an API key is used more than one second after a use of it went unrecorded because writes were held up, the server MUST set the key's `last_used_at`.

**Tests:** `compliance/write-contention.test.ts › serves cold and warm key reads promptly while another writer is held (%s)`.

### `errors/contention-stamp-once`

When a key's `last_used_at` was set less than an hour ago, the server MUST serve the key's reads while writes are held up behind another writer.

**Reason:** A key's use is recorded at most once an hour; neither a key never used nor one used recently has its read decided by whether its use can be recorded.

**Tests:** `compliance/write-contention.test.ts › serves cold and warm key reads promptly while another writer is held (%s)`.

### `errors/contention-session-use`

While writes are held up behind another writer, when an otherwise permitted read uses a live browser session, the server MUST serve the read without waiting for the writes to proceed.

**Reason:** Contention cannot extend a session's authority, and a readable request does not depend on recording the session's use.

**Tests:** `compliance/write-contention.test.ts › serves a session read without waiting for renewal and keeps its durable idle expiry`.

### `errors/contention-housekeeping`

If `POST /housekeeping/{name}/run` cannot get the write lock within the write wait, then the server MUST answer `503 write_contention`.

**Tests:** `compliance/write-contention.test.ts › refuses a housekeeping run, which writes outside a request's transaction`.

### `errors/contention-registration`

If `POST /oauth/register` cannot get the write lock within the write wait, then the server MUST answer `503 write_contention` in the envelope.

**Reason:** registration takes no credential, but it writes.

**Tests:** `compliance/write-contention.test.ts › refuses a client registration, which writes with no credential`.

### `errors/contention-bulk-page`

If a `POST /items/bulk` or `POST /edges/bulk` page meets the write lock, then the server MUST answer the page `503 write_contention`, whatever its `atomic` says.

**Reason:** nothing was written and the next attempt would land, and a `200` that carried the refusal would tell a device there is nothing to retry.

**Tests:** `compliance/write-contention.test.ts › refuses a non-atomic bulk page rather than reporting it entry by entry`.

## A volume with no room

An instance keeps a reserve of free space on the volume that holds its disk store, set by `disk_reserve_bytes`. `blobs.md` states the uploads and restores that are held to it, and `search-and-filters.md` the archive exports.

### `errors/storage-full`

If a write meets a volume with no room left for it, then the server MUST answer `507 insufficient_storage`.

**Reason:** a `500` names no cause, so a full disk reads as a fault in the server. A device retries a `5xx` without counting it against the write (`queue-and-verdicts/environmental-uncounted`) and keeps the write queued, which is what a write that only freed space can land needs. A `503` would read as a busy instance that a retry a moment later clears, and only someone freeing space does.

**Tests:** `compliance/write-faults.test.ts › answers 507 insufficient_storage with write_outcome unknown, and the write that follows lands`, `compliance/disk-space-faults.test.ts › is answered 507 insufficient_storage when the disk store has no room for the bytes of an upload, which are not kept, and the next upload lands`, `› is answered 507 insufficient_storage when the disk store has no room for the bytes of a restore, which writes no item`.

### `errors/storage-full-unknown`

If a volume turns away the commit of a write, then the server MUST carry `write_outcome` of `unknown` in the `details` of the `507 insufficient_storage` it answers.

**Reason:** a commit that fails may have landed before it failed, so the answer cannot promise that nothing was kept.

**Tests:** `compliance/write-faults.test.ts › answers 507 insufficient_storage with write_outcome unknown, and the write that follows lands`.

### `errors/storage-full-kept-nothing`

If the server answers `507 insufficient_storage` with no `details.write_outcome`, then the server MUST NOT have kept any part of the write.

**Reason:** a client drops nothing on this answer and sends the write again once there is room, so a write half kept would land twice. A refusal before the commit begins writes nothing; only a commit the volume turns away can leave its outcome unknown (`errors/storage-full-unknown`).

**Tests:** `compliance/disk-space-faults.test.ts › is answered 507 insufficient_storage when the disk store has no room for the bytes of an upload, which are not kept, and the next upload lands`, `› is answered 507 insufficient_storage when the disk store has no room for the bytes of a restore, which writes no item`, `compliance/disk-reserve.test.ts › refuses an upload 507 insufficient_storage, naming the reserve and the room, and stores nothing`.

### `errors/storage-full-declared`

The server MUST declare `507 insufficient_storage` in its OpenAPI document on every operation that takes a credential.

**Reason:** a client generated from the document then knows the refusal it must not treat as a fault in its request.

**Tests:** `compliance/declared-refusals.test.ts › is declared 507 insufficient_storage on every operation that takes a credential`.

### `errors/storage-reserve-details`

When the server answers `507 insufficient_storage` because a request would take the volume below the reserve, the server MUST carry the reserve in `details.reserve_bytes` and the free space it found in `details.available_bytes`, both in bytes.

**Tests:** `compliance/disk-reserve.test.ts › refuses an upload 507 insufficient_storage, naming the reserve and the room, and stores nothing`, `compliance/export-reserve.test.ts › is refused 507 insufficient_storage before any archive byte, naming the reserve and the room, and leaves nothing on disk`.

### `errors/storage-reserve-message`

When the server answers `507 insufficient_storage` because a request would take the volume below the reserve, the server MUST word `error.message` to state the reserve and the free space it found, and to name the setting `disk_reserve_bytes`.

**Reason:** a refusal that names no reserve reads as a full disk while the volume has room, and the person who meets it cannot tell what to change.

**Tests:** `compliance/disk-reserve.test.ts › words the refusal to state the reserve and the room, and to name the setting that changes it`.

### `errors/storage-reserve-unfit`

Where `disk_reserve_bytes` is not less than the size of the volume that holds the disk store's folder, when the server answers `507 insufficient_storage` because a request would take the volume below the reserve, the server MUST say in `error.message` that the reserve is not less than the volume.

**Reason:** no request can leave a reserve that is as large as the volume, so telling the person to free space sends them to a task that cannot succeed.

**Tests:** `compliance/disk-reserve.test.ts › says in the refusal that the reserve is not less than the volume, where it is not`.

## What a refusal names of a missing grant

### `errors/grant-type`

When the server answers `403 type_not_permitted` because a key holds no grant, or too low a grant, on a type at the level the operation asks, the server MUST carry `details.grant` with a `kind` of `type` and a `name` that is the type's identifier.

**Reason:** a client holding a write that the refusal stopped can tell a narrowed key from a write that will never land, and send it again once the grant is back. A folder operation names `system.folder`, and a view operation `system.view`.

**Tests:** `compliance/write-refusal-details.test.ts › names the type, edge type or extension namespace and the level the key lacks`, `› names the level read where the key may not read the type, on a list, its counts and an export`.

### `errors/grant-type-unregistered`

When a credential holding no grant on an identifier sends `POST /items` naming it as the type, the server MUST answer `403 type_not_permitted` with the same message and `details` whether or not a type registers the identifier, apart from the identifier itself.

**Reason:** The refusal says the credential may not reach the type, never that the type exists, so a credential cannot use a write to learn which types an instance registers.

**Tests:** `compliance/write-refusal-details.test.ts › answers a type nothing registers as it answers a registered type the key holds no grant on, on a write`.

### `errors/grant-edge-type`

When the server answers `403 edge_type_not_permitted`, the server MUST carry `details.grant` with a `kind` of `edge_type` and a `name` that is the edge type's identifier.

**Tests:** `compliance/write-refusal-details.test.ts › names the type, edge type or extension namespace and the level the key lacks`, `› names the edge type and the level the key lacks beside the grant, on every door that writes an edge`.

### `errors/grant-extension`

When the server answers `403 forbidden` to an extension operation because a credential holds no grant, or too low a grant, on the namespace at the level the operation asks, the server MUST carry `details.grant` with a `kind` of `extension` and a `name` that is the namespace.

**Tests:** `compliance/write-refusal-details.test.ts › names the type, edge type or extension namespace and the level the key lacks`.

### `errors/grant-ceiling`

When the server refuses a mint or an update of a key `403 forbidden` because it reaches past the caller in one of the five maps, the server MUST carry `details.grant` with a `kind` of `type`, `edge_type`, `extension`, `metadata` or `profile` for the map, and a `name` that is the first name in that map the caller does not hold at that level.

**Reason:** a client can tell which of the five maps was refused without reading the message, and learns the exact name where `details.required_scope` can name only a wildcard (`keys-and-oauth/namespace-ceiling-unnamed`).

**Tests:** `compliance/write-refusal-details.test.ts › names the map, the entry and the level a mint or an update reaches past, and no grant for a permission`.

### `errors/grant-ceiling-permission`

If the server refuses a mint or an update of a key `403 forbidden` because it names a permission the caller does not hold, then the server MUST NOT carry `details.grant`.

**Reason:** a permission is in no map, and `details.required_scope` is the permission itself.

**Tests:** `compliance/write-refusal-details.test.ts › names the map, the entry and the level a mint or an update reaches past, and no grant for a permission`.

### `errors/read-type-unregistered`

If a read names a type that nothing registers and the credential's type map does not let it read the name, then the server MUST answer as it answers a registered type the credential may not read: `403 type_not_permitted` with the same message and `details`, apart from the identifier, on the `type` of `GET /items`, `GET /items/stats`, `GET /search`, `GET /export` and `GET /occurrences`, each entry of the `type` list of `GET /events`, the `type` of `POST /items/lookup` and the `filter.type` of `POST /items/bulk-actions`.

**Reason:** the credential's type map is asked before the registry, so one rule decides a read the map refuses at every door, whether or not the type exists. A credential whose map reads the name is answered `400 unknown_type` (`search-and-filters/type-unknown`).

**Tests:** `compliance/unreadable-type-filter.test.ts › $name answers a type nothing registers as it answers a registered type the key may not read`.

### `errors/grant-level`

When the server carries `details.grant`, the server MUST give its `level` as the level the operation asked for, `read` or `write`.

**Tests:** `compliance/write-refusal-details.test.ts › names the type, edge type or extension namespace and the level the key lacks`, `› names the level read where the key may not read the type, on a list, its counts and an export`.

### `errors/edge-denied-details`

When the server answers `403 edge_type_not_permitted`, the server MUST carry `details.edge_type`, naming the edge type, and `details.required`, naming the level the key lacks.

**Tests:** `compliance/write-refusal-details.test.ts › names the edge type and the level the key lacks beside the grant, on every door that writes an edge`.

### `errors/grant-bulk-entry`

When a `POST /items/bulk` or `POST /edges/bulk` page under `atomic: false` reports an entry `errored` for a grant the key lacks, the server MUST carry `details.grant` in the entry's `error.details`.

**Tests:** `compliance/write-refusal-details.test.ts › names the grant on a bulk page, inside the rollback or on the entry`.

### `errors/grant-bulk-rollback`

When a `POST /items/bulk` or `POST /edges/bulk` page under `atomic: true` is rolled back for a grant the key lacks, the server MUST carry `details.grant` in `error.details.details` of the `bulk_atomic_rollback`.

**Tests:** `compliance/write-refusal-details.test.ts › names the grant on a bulk page, inside the rollback or on the entry`.

### `errors/grant-absent`

If a `403` is not caused by a grant that the key could be given, such as the reserved `system.*` fence, a key whose type map reaches no type, a reserved extension namespace, an update that may only narrow a key (`keys-and-oauth/manage-narrows-says-why`) or a blob upload by a key whose map grants write on no type, or is the refusal of a natural key that resolves an item of a type the key may not read (`items/natural-key-unreadable`) or of a row write that names a value the key may not see (`tables/rows-withheld-write`), then the server MUST NOT carry `details.grant`.

**Reason:** where no grant could let the request through, a grant named would send the client to ask for one that cannot be had. Where the natural key resolves an item the key may not read, or a row names one, a grant named would disclose the item's type.

**Tests:** `compliance/write-refusal-details.test.ts › names no grant where no grant would open the door`, `compliance/keys-update.test.ts › only narrows a key for a caller acting through keys.manage`, `compliance/claimed-sources.test.ts › tells a key its natural key is taken, and nothing of an item it may not read`, `compliance/table-rows.test.ts › refuses a put or patch naming a column whose value the key may not read, and writes nothing of its batch`.

## An item in the bin, or no item at all

### `errors/bin-trashed`

When `PATCH /items/{id}`, `DELETE /items/{id}`, `PUT /items/{id}/tags`, `POST /items/{id}/tags`, `DELETE /items/{id}/tags/{tag}`, or `PUT` or `DELETE /items/{id}/extensions/{namespace}` names an item in the bin and the key may read the item's type, the server MUST carry `details` of exactly `{ "trashed": true }` in the `404 item_not_found`.

**Reason:** a client holding a write to the item can tell an item someone deleted from one that never existed. `items/write-in-bin` states the refusal itself.

**Tests:** `compliance/write-refusal-details.test.ts › answers 404 with details.trashed to a key that may read the type, and nothing to one that may not`, `› answers a delete of an extension namespace on an item in the bin 404 with details.trashed, and nothing to a key that may not read the type`.

### `errors/bin-unreadable`

If a key may not read the type of an item in the bin, then the server MUST answer a read or a write that names the item by its id `404 item_not_found` with no `details`.

**Reason:** the answer says nothing of whether the item exists or what type it is.

**Tests:** `compliance/write-refusal-details.test.ts › answers 404 with details.trashed to a key that may read the type, and nothing to one that may not`, `› answers a delete of an extension namespace on an item in the bin 404 with details.trashed, and nothing to a key that may not read the type`.

### `errors/bin-read`

When `GET /items/{id}` with no `state` or a `state` that leaves out `trashed`, `GET /items/{id}/versions`, `GET /items/{id}/extensions` or `GET /items/{id}/extensions/{namespace}` names an item in the bin and the key may read the item's type, the server MUST carry `details` of exactly `{ "trashed": true }` in the `404 item_not_found`.

**Reason:** a client holding the id of an item someone deleted can tell it from one that never existed, and read it with `items/get-state`, as a write to it already can under `errors/bin-trashed`.

**Tests:** `compliance/write-refusal-details.test.ts › answers 404 with details.trashed to a key that may read the type, and nothing to one that may not`.

### `errors/item-missing-bare`

When the server answers `404 item_not_found` for an id that no item holds, the server MUST carry no `details`.

**Tests:** `compliance/metadata-routes.test.ts › answers 404 for an unknown item on every metadata door`.

## A fault

### `errors/internal-error`

If a request meets a fault for which the server holds no refusal, and the fault is not the request body ending early because the client closed its connection, then the server MUST answer `500 internal_error`.

**Reason:** a fault is not the caller's to act on. What a caller can do is read what it changed before it repeats a write. A fault that meets a request whose client has already gone is still a fault and is answered and reported as one. `errors/client-closed-request` states the one case that is not.

**Tests:** `compliance/internal-error.test.ts › answers 500 internal_error with the code and a fixed message and nothing else, and the instance answers again once it is gone`.

### `errors/stored-time-unreadable`

If the server needs a stored time as an instant to answer a request, such as to judge an expiry, a lease or a retention window, and that time is not RFC 3339 UTC text with milliseconds, as `YYYY-MM-DDTHH:mm:ss.sssZ`, then the server MUST answer `500 internal_error`.

**Reason:** the server stores every time in that one form (`instance/stored-time-form`), so a time in any other form was not written by it. Read as some other time, an expiry could keep a key or a sign-in open past its end, or end it early.

**Tests:** `compliance/stored-times.test.ts › answers 500 internal_error to a key whose stored expiry does not read, and answers again once it reads`, `› answers 500 internal_error to an update that widens a key whose stored expiry does not read, and leaves the key as it was`, `› answers 500 internal_error to a browser session whose stored end does not read, and answers again once it reads`.

### `errors/client-closed-request`

When a client closes its connection while the server is still reading the request body, the server MUST NOT report the request as an unhandled fault.

**Reason:** the client gave up and nothing failed on the server, so a report would bury the faults that need a person. A report of an unhandled fault is its log line `Unhandled error`, its entry in what needs the owner's attention (`instance/attention-fault`) and its exception in error tracking; the request is still logged, with status `499`.

**Tests:** `compliance/client-closed-request.test.ts › is not logged as an unhandled fault, listed in attention or reported to error tracking`.

### `errors/internal-error-body`

When the server answers `500 internal_error`, the server MUST send exactly the body `{"error":{"code":"internal_error","message":"Internal server error"}}`.

**Reason:** a caller cannot act on a table name, a query or a stack, and the instance's internals are not the caller's to learn.

**Tests:** `compliance/internal-error.test.ts › answers 500 internal_error with the code and a fixed message and nothing else, and the instance answers again once it is gone`, `› answers an atomic page 500 internal_error in the envelope, with no entry to name`.

### `errors/answer-cut-short`

If the server cannot finish an answer it has begun to send, because a read failed, the credential may no longer read what is left, its reach changed, or an item or event the answer still needs was changed or purged, then the server MUST end the connection before the answer is whole.

**Reason:** the status went with the first bytes, so a client can learn of the failure only from an answer that breaks off. One that ended early and still parsed would be taken for the whole. The server reads an answer of more than 4 MiB in parts as it sends it, and judges the credential again before each.

**Tests:** `compliance/large-answers.test.ts › ends with its connection, unfinished, when its key is revoked while it is sent`, `› ends with its connection, unfinished, when its key can read less than when it began`, `› ends with its connection, unfinished, when an item it holds is purged before its metadata is read`, `› ends with its connection, unfinished, when an event it has yet to answer is changed`, `compliance/attention-faults.test.ts › lists a fault met once an answer has begun, and logs it with its request's ID and route`.

### `errors/internal-error-entry`

If a fault for which the server holds no refusal meets an entry of a `POST /items/bulk` or `POST /edges/bulk` page under `atomic: false` after the page has written an earlier entry, then the server MUST report that entry `errored` with an `error` of exactly `{ "code": "internal_error", "message": "The entry could not be written, and nothing of it was" }`.

**Reason:** the page answers `200` for the entries that landed, and the entry's `error` names nothing of what failed, as `errors/internal-error-body` names nothing.

**Tests:** `compliance/internal-error.test.ts › is reported on that entry as internal_error with the entry's own message and no details, while the entries around it land`, `› is reported the same way on an entry of an edge page`.

### `errors/internal-error-atomic`

If a fault for which the server holds no refusal meets an entry of a `POST /items/bulk` or `POST /edges/bulk` page under `atomic: true`, then the server MUST answer the page `500 internal_error`.

**Reason:** the fault is not a verdict on the entry, so the page is not answered `bulk_atomic_rollback`, which names an entry and its refusal.

**Tests:** `compliance/internal-error.test.ts › answers an atomic page 500 internal_error in the envelope, with no entry to name`, `› is reported the same way on an entry of an edge page`.

### `errors/internal-error-unknown`

If the server cannot confirm whether a `POST /items/bulk` or `POST /edges/bulk` page under `atomic: false` committed, then the server MUST give each entry it reports `errored` for that the code `internal_error`.

**Reason:** `items/bulk-outcome-unknown` and `edges/bulk-outcome-unknown` state the rest of the entry's answer, which the caller reads to reconcile that entry before it retries it.

**Tests:** `compliance/write-faults.test.ts › reports each entry it wrote errored with write_outcome unknown and the code internal_error, counted under errored alone, and a refused entry as refused`, `› reports each entry of an edge page the same way`.

## The limits of a stream and of a job

### `errors/stream-capacity`

Where an instance sets a cap on live viewers, if a `GET /events` request, plain or copy, would pass the cap, then the server MUST answer `503 stream_capacity_exhausted`.

**Reason:** a viewer holds a connection for as long as it reads, so a cap is the one way an instance bounds them.

**Tests:** `compliance/stream-capacity.test.ts › answers 503 stream_capacity_exhausted to the viewer past the cap, on either stream, and admits one again once a viewer leaves`, `compliance/declared-refusals.test.ts › refuses a viewer past the cap 503`.

### `errors/stream-capacity-reason`

When the server answers `503 stream_capacity_exhausted`, the server MUST carry `viewer_cap` in `details.reason`.

**Tests:** `compliance/stream-capacity.test.ts › answers 503 stream_capacity_exhausted to the viewer past the cap, on either stream, and admits one again once a viewer leaves`.

### `errors/stream-capacity-frees`

Where an instance sets a cap on live viewers, when a viewer leaves, the server MUST admit a `GET /events` request again.

**Reason:** a slot frees as streams end, so the refusal is one to ask again after.

**Tests:** `compliance/stream-capacity.test.ts › answers 503 stream_capacity_exhausted to the viewer past the cap, on either stream, and admits one again once a viewer leaves`, `compliance/stream-bytes.test.ts › leave a stream that waits its place among the viewers, which it gives up when its client leaves`.

### `errors/job-running`

If `POST /housekeeping/{name}/run` names a job that is in the middle of a run that has not outlived its deadline, whether the scheduler or an earlier request started it, then the server MUST answer `409 housekeeping_job_running`.

**Reason:** a job never overlaps itself, and a run the scheduler started on its own is a run like one asked for. A caller who gets the refusal asks again when the run has ended. `housekeeping/deadline-frees-job` states a run past its deadline.

**Tests:** `compliance/housekeeping-job-running.test.ts › answers 409 housekeeping_job_running, and runs once the earlier run has ended`.

### `errors/job-running-no-run`

When the server answers `409 housekeeping_job_running`, the server MUST NOT start a second run of the job.

**Tests:** `compliance/housekeeping-job-running.test.ts › answers 409 housekeeping_job_running, and runs once the earlier run has ended`.

## A type whose stored definition cannot be read

### `errors/type-chain`

When a request reads a type whose stored definition does not read, the server MUST answer `409 type_chain_unresolvable` with `details.type_id` naming that type.

**Reason:** the caller did nothing wrong, and every operation that writes a type judges what it stores, so meeting such a definition means the registry already held it.

**Tests:** `compliance/type-chain-unresolvable.test.ts › answers 409 type_chain_unresolvable naming the type, and is corrected by PUT /types/{id}`.

### `errors/type-chain-correctable`

While a type's stored definition does not read, the server MUST accept `PUT /types/{id}` for the type with a corrected schema.

**Reason:** that operation does not read the stored definition to resolve it, so a `500` there would leave nothing to correct it with.

**Tests:** `compliance/type-chain-unresolvable.test.ts › answers 409 type_chain_unresolvable naming the type, and is corrected by PUT /types/{id}`.

## What a report of a failed database statement carries

### `errors/report-log`

When the server logs an unhandled fault in which a database statement failed, the server MUST carry in the fault's log line `Database operation failed` and the SQLite result code the statement failed with.

**Reason:** the code is what an operator needs to tell one fault from another, such as a full disk from a violated constraint, and everything else the database was given or said can be content.

**Tests:** `compliance/fault-reports.test.ts › is logged as a database failure with its SQLite code, and none of the statement, the driver's message or the values`.

### `errors/report-log-values`

When the server logs an unhandled fault in which a database statement failed, the server MUST NOT carry the statement, the driver's own message or any value the statement was bound to anywhere in its log.

**Reason:** the values of a failed write are what was being written, its properties, tags and hashes, the statement's text and the driver's message can quote them, and a log is read by people and services that the instance's data does not otherwise reach.

**Tests:** `compliance/fault-reports.test.ts › is logged as a database failure with its SQLite code, and none of the statement, the driver's message or the values`.

### `errors/report-telemetry`

When the server sends a telemetry collector the log record of an unhandled fault in which a database statement failed, the server MUST carry in it `Database operation failed` and the SQLite result code, and none of the statement, the driver's own message or the values the statement was bound to.

**Tests:** `compliance/fault-reports.test.ts › is carried by the log record sent to the telemetry collector as a database failure with its SQLite code, and none of the statement, the driver's message or the values`.

### `errors/report-span`

When the server records on a request's span the exception of an unhandled fault in which a database statement failed, the server MUST carry in the exception event `Database operation failed` and the SQLite result code, and none of the statement, the driver's own message or the values the statement was bound to.

**Tests:** `compliance/fault-reports.test.ts › is carried by the exception event on the request's span as a database failure with its SQLite code, and none of the statement, the driver's message or the values`.

### `errors/report-tracking`

When the server sends error tracking the exception of an unhandled fault in which a database statement failed, the server MUST carry in it `Database operation failed` and the SQLite result code, and none of the statement, the driver's own message or the values the statement was bound to.

**Tests:** `compliance/fault-reports.test.ts › is sent to error tracking as a database failure with its SQLite code, and none of the statement, the driver's message or the values`.

### `errors/report-stream-warning`

When an event stream logs a warning because a database statement failed while it read the head of the log, a catch-up or the credential, the server MUST carry in the warning `Database operation failed` and the SQLite result code, and none of the statement or any value taken from the credential.

**Tests:** `compliance/fault-reports.test.ts › names a database failure with its SQLite code and none of the statement or the credential's values, for the head of the log, a catch-up and the credential`.

### `errors/report-response-began`

When the server logs a fault in which a database statement failed and that ended a response body after the response began, the server MUST carry in its log `Database operation failed` and the SQLite result code, and none of the statement, the driver's own message or the values the statement was bound to.

**Tests:** `compliance/fault-reports-detached.test.ts › logs a database failure after the response began with its SQLite code, and none of the statement, the driver's message or the values`.

### `errors/report-background`

When the server logs a fault in which a database statement failed in work no request was waiting on, the server MUST carry in its log `Database operation failed` and the SQLite result code, and none of the statement, the driver's own message or the values the statement was bound to.

**Tests:** `compliance/fault-reports-detached.test.ts › logs a database failure in a scheduled run with its SQLite code, and none of the statement, the driver's message or the values`.

### `errors/report-health`

While the write probe of `GET /health` fails on a database statement, when a credential with `instance.read` sends `GET /health`, the server MUST give the `database_write` component an `error` that carries `Database operation failed` and the SQLite result code, and none of the statement, the driver's own message or the values the probe write was bound to.

**Reason:** the answer has room for one line, and the code is the part its reader needs.

**Tests:** `compliance/failed-statement-reports.test.ts › names a database failure with its SQLite code, and none of the statement, the driver's message or the values the probe write was bound to`.

### `errors/report-housekeeping`

When a run of a housekeeping job fails on a database statement, the server MUST record `Database operation failed` and the SQLite result code, and none of the statement, the driver's own message or the values it was bound to, as the run's `error` and as the job's `last_error` in the listing.

**Reason:** the record has room for one line, and the code is the part its reader needs.

**Tests:** `compliance/failed-statement-reports.test.ts › records a database failure with its SQLite code and none of the statement, the driver's message or the values, in the run's answer and in the list`.

### `errors/report-bulk-action`

When a database statement fails for an item that a `POST /items/bulk-actions` job writes, the server MUST give that item's entry in the job's `result.errors` a `message` that carries `Database operation failed` and the SQLite result code, and none of the statement, the driver's own message or the values the statement was bound to.

**Reason:** the job's messages have room for one line, and the code is the part each reader needs.

**Tests:** `compliance/failed-statement-reports.test.ts › names a database failure with its SQLite code in each entry's error, and none of the statement, the driver's message or the values its write was bound to`.

## A boolean in the query

### `errors/query-boolean`

If a request names a boolean query parameter with a value other than `true` or `false`, or names it more than once, then the server MUST answer `400 validation_error`.

**Reason:** one spelling for every door, so a client never learns that `1` works on one and not on another.

**Tests:** `compliance/query-booleans.test.ts › takes true, and refuses every other spelling, for force on DELETE /types/{id}`, `› takes true, and refuses every other spelling, for force on PUT /types/{id}`, `› takes true, and refuses every other spelling, for force on DELETE /edge-types/{id}`, `› takes true, and refuses every other spelling, for files on GET /export`, `› takes true, and refuses every other spelling, for copy on GET /events`.

## Codes

Every code the server answers over HTTP is a row of the table below, and a server answers no code the table does not hold. The codes only a tool error on the MCP endpoint carries are in `mcp.md`, not in this table.

<!-- errors-table:start -->

| Code                                 | Status              | Meaning                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| ------------------------------------ | ------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `bulk_cap_exceeded`                  | 400                 | A bulk action matched more items than its `max_items` allows.                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `bulk_confirmation_required`         | 400                 | A destructive bulk action was sent without its confirmation literal.                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `edge_constraint_violation`          | 400                 | An edge write breaks a constraint of its edge type or of the link graph, such as cardinality, endpoint types or a duplicate.                                                                                                                                                                                                                                                                                                                                                                                             |
| `edge_cycle`                         | 400                 | An edge would close a cycle: a self-loop on any edge type, a loop on an edge type that must stay acyclic, or a chain of `with-hosts` edges that would make an item a part of its own part.                                                                                                                                                                                                                                                                                                                               |
| `inheritance_violation`              | 400                 | A type changes the shape of a field it inherits, or a change to a parent clashes with a field a child declares.                                                                                                                                                                                                                                                                                                                                                                                                          |
| `invalid_client`                     | 400                 | The device sign-in page names a client that is not registered.                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `invalid_id`                         | 400                 | An item, edge or folder id is not a well-formed identifier.                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `invalid_properties`                 | 400                 | An item's properties break the schema of its type, or an edge's break the property schema of its edge type, including the `path` of an `in-folder` edge.                                                                                                                                                                                                                                                                                                                                                                 |
| `invalid_schema`                     | 400                 | A type or edge type carries a schema the server cannot accept.                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `invalid_transition`                 | 400                 | The move is not one the current state of the item or folder allows.                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `missing_required_field`             | 400                 | A field the operation requires is absent. `details.field` names it.                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `property_shadows_field`             | 400                 | A type declares a field with the name of a first-class item field.                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `signature_invalid`                  | 400                 | No value of a delivery's signature header verifies against the secret the owner stored for the connector, which the server reads. Nothing was stored.                                                                                                                                                                                                                                                                                                                                                                    |
| `unknown_type`                       | 400                 | A well-formed type identifier names a type nobody registered.                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `validation_error`                   | 400                 | The request is malformed or breaks a rule that no other code names, such as a bad body, parameter, cursor or limit.                                                                                                                                                                                                                                                                                                                                                                                                      |
| `insufficient_user_authentication`   | 401                 | An app's owner signed in longer ago than an act allows. `details.max_age` gives the seconds allowed; sign the owner in again with `max_age`.                                                                                                                                                                                                                                                                                                                                                                             |
| `setup_proof_invalid`                | 401                 | The setup code, handoff link or setup session is wrong, spent, expired or replaced. Ask for a new setup code or link.                                                                                                                                                                                                                                                                                                                                                                                                    |
| `unauthorized`                       | 401                 | The request carries no credential the server accepts: none, an unknown or revoked one, or an expired or altered link.                                                                                                                                                                                                                                                                                                                                                                                                    |
| `app_sign_in_required`               | 403                 | An API key asks for an act only a person signed in to an app, or the private local command, may make.                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `core_type_immutable`                | 403                 | The type ships with the platform, so it cannot be replaced, deleted or moved out of.                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `edge_type_not_permitted`            | 403                 | The credential lacks the edge-type permission the operation needs.                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `forbidden`                          | 403                 | The credential is valid but lacks a standing permission, reach or origin the operation needs.                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `plugin_install_required`            | 403                 | A key that no connector host minted for an installed plugin's connector asks to register a connector. Install a plugin with a connector and run it under a connector host.                                                                                                                                                                                                                                                                                                                                               |
| `type_not_permitted`                 | 403                 | The credential holds no grant on the type at the level the operation asks for.                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `backup_not_found`                   | 404                 | The backup destination holds no backup by this name from this instance id.                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `batch_not_found`                    | 404                 | The change log of the item's table holds no batch with this id: it belongs to another table, never existed or is older than `row_log_retention_days`.                                                                                                                                                                                                                                                                                                                                                                    |
| `blob_copy_not_found`                | 404                 | The named store holds no copy of the blob, or is not attached.                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `blob_not_found`                     | 404                 | No blob the caller may read has this hash, or no attached store holds its bytes. On a write of a file item, no blob the caller uploaded or may read has the hash its `blob_ref` names.                                                                                                                                                                                                                                                                                                                                   |
| `bulk_job_not_found`                 | 404                 | No bulk action job the caller can see has this id.                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `connector_host_not_found`           | 404                 | No connector host has this id.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `connector_link_not_found`           | 404                 | The code redeems no one-time link: it was used or replaced, it ended, its host was removed, or the server never made it.                                                                                                                                                                                                                                                                                                                                                                                                 |
| `connector_not_found`                | 404                 | No connector registration the credential may read has this id, or the plugin named has no connector.                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `connector_preview_not_found`        | 404                 | The plugin holds no mapping preview with this id, or the preview has expired.                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `delivery_not_found`                 | 404                 | The connector's registration has no delivery with this id.                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `edge_not_found`                     | 404                 | No edge the caller may read has this id.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `edge_type_not_found`                | 404                 | No edge type is registered under this identifier.                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `endpoint_not_found`                 | 404                 | The connector's registration has no endpoint with this id.                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `folder_copy_not_found`              | 404                 | The folder holds no report of the named copy.                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `grant_not_found`                    | 404                 | No app grant has this id.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `housekeeping_job_not_found`         | 404                 | The instance runs no housekeeping job of this name, or has switched it off.                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `item_not_found`                     | 404                 | No item the caller may read has this id: it does not exist, is in the bin, or is of a type the caller may not read.                                                                                                                                                                                                                                                                                                                                                                                                      |
| `key_not_found`                      | 404                 | No key the caller can reach has this id, or the key was already revoked.                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `not_found`                          | 404                 | The request names a path or address the server does not serve.                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `owner_not_found`                    | 404                 | The instance has no owner yet.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `passkey_not_found`                  | 404                 | No passkey of the owner has this id.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `plugin_connector_not_found`         | 404                 | The installed plugin has no connector whose source and kinds can be read.                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `plugin_not_found`                   | 404                 | No plugin of this name is installed.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `row_not_found`                      | 404                 | The item's table holds no row with this id.                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `sign_in_not_found`                  | 404                 | No live sign-in of the owner has this id: it never existed, has ended or has expired.                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `source_not_found`                   | 404                 | The caller can't see a source with this code, or the source to clear keeps no state document, agreements or purged links.                                                                                                                                                                                                                                                                                                                                                                                                |
| `table_not_found`                    | 404                 | The item's type declares no table of this name.                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `transfer_file_not_found`            | 404                 | The transfer has no file for this credential. It is an import, still running, canceled or failed, its report names no file, or its stored format is not one Marfa writes. A completed export also has none when the report names no type the transfer may still read or, for a table, when the item is gone or the transfer may not read it.                                                                                                                                                                             |
| `transfer_not_found`                 | 404                 | No transfer this credential or its refresh chain started has this id, another credential started it and this one lacks `instance.maintain`, or a start repeats an `Idempotency-Key` another refresh chain of the same app first sent.                                                                                                                                                                                                                                                                                    |
| `type_not_found`                     | 404                 | No registered type has this identifier.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `webhook_not_found`                  | 404                 | No webhook subscription the caller can reach has this id.                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `request_timeout`                    | 408                 | A body did not arrive in time: a body read whole was not whole by its deadline, or a delivery, a restore, a blob upload or an avatar received no bytes for its idle limit.                                                                                                                                                                                                                                                                                                                                               |
| `ancestor_unavailable`               | 409                 | The write names a version that has no snapshot the caller may merge against.                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `backup_files_missing`               | 409                 | A restore of a backup names files that neither the backup destination nor the instance holds whole or can read, and that the backup does not record as lost. Nothing is restored. `details.missing_blobs` names them, and `details.archived_blobs` names those the object store keeps archived.                                                                                                                                                                                                                          |
| `backup_parts_missing`               | 409                 | A restore of a backup names parts that are missing where backups go, or whose size or SHA-256 differs from what the backup recorded. Nothing is restored. `details.missing_parts` names them.                                                                                                                                                                                                                                                                                                                            |
| `cloud_link_exists`                  | 409                 | A link to Marfa Cloud is linking or linked, so `POST /cloud/link` started nothing. Unlink it first.                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `confirmation_stale`                 | 409                 | A type move names a `confirm` that is not for what the move now finds. Nothing moved. Dry run the move again.                                                                                                                                                                                                                                                                                                                                                                                                            |
| `conflict`                           | 409                 | The request collides with the current state in a way that no other code names.                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `connector_held`                     | 409                 | Another process holds the connector's registration until `details.expires_at`.                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `connector_mapping_stale`            | 409                 | The mapping named is no longer the current one; `details.version` holds the current version.                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `connector_not_signed_in`            | 409                 | The owner has not signed in to the plugin's connector, so the server holds no refresh token.                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `connector_paused`                   | 409                 | The plugin's connector is paused, so it takes no run request until it is resumed.                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `connector_preview_answered`         | 409                 | The connector has already answered the mapping preview.                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `connector_previews_full`            | 409                 | The plugin already holds as many mapping previews as it may, none of them answered; `details.limit` holds the limit.                                                                                                                                                                                                                                                                                                                                                                                                     |
| `connector_sign_in_not_declared`     | 409                 | The plugin's connector declares no `sign_in`, so it has no sign-in to start or read, or its `client_id_setting` names a secret setting, so it has none to start.                                                                                                                                                                                                                                                                                                                                                         |
| `connector_sign_in_required`         | 409                 | The provider refused the stored sign-in, so the owner must sign in again; `details.reason` names why. The server does not ask the provider again until a new sign-in finishes or an update of the plugin clears the refusal.                                                                                                                                                                                                                                                                                             |
| `connector_sign_in_settings_missing` | 409                 | A setting a connector's sign-in needs, its client ID or client secret, holds no value the server can read; `details.settings` names each.                                                                                                                                                                                                                                                                                                                                                                                |
| `connector_source_held`              | 409                 | A plugin's connector, a live key or a connector's registration holds the source; `details.plugin`, `details.key_id` or `details.connector_id` names the holder.                                                                                                                                                                                                                                                                                                                                                          |
| `copies_below_minimum`               | 409                 | Dropping the copy would leave fewer live copies than the instance's minimum.                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `copy_held_by_backup`                | 409                 | A backup kept where the named store holds the files of backups names the blob.                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `edge_type_in_use`                   | 409                 | Edges of the edge type still exist, and the delete did not ask to force.                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `enforcement_unreadable`             | 409                 | An archive export was asked for while the instance's stored enforcement settings do not read. No archive bytes were sent. Set the settings again, then export again.                                                                                                                                                                                                                                                                                                                                                     |
| `export_entry_unrestorable`          | 409                 | An archive export selected an item or edge that a restore would refuse or skip, or whose line is longer than a restore reads. No archive bytes were sent. `details.entry` names it. The message says what lets the archive through; where raising a setting does, `details.setting` names the setting and `details.least_value` the least value that lets the entry through.                                                                                                                                             |
| `file_not_fetched`                   | 409                 | The server did not get the file at the address it was asked to fetch, and keeps none of it. `details.reason` says why: `not_public`, `redirect`, `timeout`, `unreachable`, `too_large`, `encoded`, `empty`, `status` with the host's status in `details.status`, `busy`, `disabled` or `stopped`.                                                                                                                                                                                                                        |
| `housekeeping_job_running`           | 409                 | The housekeeping job is in the middle of a run.                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `id_reused`                          | 409                 | A caller-minted id already names a different item or edge, or an item the caller cannot read.                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `idempotency_key_in_flight`          | 409                 | An `Idempotency-Key` is held by another request, or kept changing hands. Retry.                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `instance_changed`                   | 409                 | A request names another instance in `X-Marfa-Instance-Id`. Nothing is written. Rebuild the working copy from the instance at this address.                                                                                                                                                                                                                                                                                                                                                                               |
| `item_exists`                        | 409                 | A create that asked not to overwrite names a source and source id, or an id, that an item already holds. Nothing is written. `details.existing_id` names the item.                                                                                                                                                                                                                                                                                                                                                       |
| `link_taken`                         | 409                 | A write would give an item a link that another item of its type holds.                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `log_went_back`                      | 409                 | A stream resumed with `X-Marfa-Cursor-Fingerprint` names a cursor the log holds another event at, or none yet: the server was put back to an earlier copy of its data. `details.head` is the id of the log's last event. Read the state again from the API.                                                                                                                                                                                                                                                              |
| `no_backup_destination`              | 409                 | The instance has nowhere to put backups: neither `backup_path` nor `object_store_bucket` is set, so it keeps none.                                                                                                                                                                                                                                                                                                                                                                                                       |
| `no_public_listener`                 | 409                 | The server runs with only its control socket, so `POST /cloud/link` started nothing.                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `owner_exists`                       | 409                 | The instance already has an owner.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `plugin_child_conflict`              | 409                 | A newer version of a plugin gives a type a field or status word that a type below it declares in another shape; `details.conflicts` names each.                                                                                                                                                                                                                                                                                                                                                                          |
| `plugin_narrows`                     | 409                 | A newer version of a plugin removes or narrows what the installed version holds; `details.changes` names each type and path.                                                                                                                                                                                                                                                                                                                                                                                             |
| `plugin_needs_newer_server`          | 409                 | The plugin's `marfa` is a later release than the server runs.                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `plugin_version_installed`           | 409                 | The version of the plugin sent is installed with other contents; `details.installed`, `details.fingerprint` and `details.sent` name the version and both digests.                                                                                                                                                                                                                                                                                                                                                        |
| `plugin_version_older`               | 409                 | A later version of the plugin is installed.                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `reach_changed`                      | 409                 | A conditional copy read or copy stream carries a proof for a reach that has since changed. Rebuild the working copy.                                                                                                                                                                                                                                                                                                                                                                                                     |
| `row_changed`                        | 409                 | A row operation's `expect` names a value the row no longer holds, or its `version` or `fingerprint` is not the row's, so nothing of the batch was written. `details.operation` names the first such operation, and `details.rows` holds each such operation refused before the pass stopped with the row's `id`, `version` and `fingerprint` before the batch. When the first such operation is the one whose `expect` failed, `details.row` also holds the row's `id` and its values now of the columns `expect` named. |
| `sign_in_address_change_unconfirmed` | 409                 | A write moves the sign-in address without `confirm_sign_in_address_change`. Nothing is changed; `details.consequences` names what the move would do.                                                                                                                                                                                                                                                                                                                                                                     |
| `sign_in_address_check_failed`       | 409                 | A write moves the sign-in address to one that does not answer as this instance. Nothing is changed; `details.reason` says why: `unreachable`, `timed_out` or `not_this_instance`.                                                                                                                                                                                                                                                                                                                                        |
| `source_id_conflict`                 | 409                 | A change to `source_id` names a natural key that another item already holds under the same source.                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `state_conflict`                     | 409                 | A transition, or an entry of `POST /items/trash-named`, names as `from` a state the item is no longer in. Nothing moves; `details.actual` is its state now.                                                                                                                                                                                                                                                                                                                                                              |
| `transfer_holder_limit_reached`      | 409                 | The key or app that starts a transfer already has two open. Confirm or cancel one, or wait for a preview to expire.                                                                                                                                                                                                                                                                                                                                                                                                      |
| `transfer_limit_reached`             | 409                 | Four transfers are already open, or their files and this one would pass 128 MiB. Confirm or cancel one, or wait for a preview to expire.                                                                                                                                                                                                                                                                                                                                                                                 |
| `transfer_not_previewed`             | 409                 | A confirm names a transfer that is not `previewed`. `details.phase` names where it is.                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `trash_plan_changed`                 | 409                 | A trash names a `digest` that no longer matches what it would move to the trash. Nothing is trashed; preview it again.                                                                                                                                                                                                                                                                                                                                                                                                   |
| `type_chain_unresolvable`            | 409                 | The stored definition of a type does not read. `PUT /types/{id}` still accepts a corrected schema.                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `type_exists`                        | 409                 | A type is already registered under this identifier.                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `type_has_subtypes`                  | 409                 | Another type declares this type as its parent. Forcing the delete does not override this.                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `type_in_use`                        | 409                 | Items of the type still exist, the bin included, or a folder, view, webhook setting or table column names it, or rows hold a table or column a replacement removes, and the request did not ask to force.                                                                                                                                                                                                                                                                                                                |
| `type_mismatch`                      | 409                 | The request declares a type other than the type of the item it resolved.                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `type_move_blocked`                  | 409                 | A folder, view or webhook setting names the type, and the move can't rewrite it, or an item holds rows in a table the target type does not declare. `details` names each.                                                                                                                                                                                                                                                                                                                                                |
| `undo_conflict`                      | 409                 | A row the batch changed has been changed by a later batch, so an undo would drop that work. `details.rows` names the rows.                                                                                                                                                                                                                                                                                                                                                                                               |
| `update_not_ready`                   | 409                 | No release newer than the running one has been found, or the release check is off.                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `update_unavailable`                 | 409                 | The server cannot update itself, or keeps the record of an earlier update, so `POST /update` changed nothing. `details.step` says what to do on its host.                                                                                                                                                                                                                                                                                                                                                                |
| `version_conflict`                   | 409                 | The write names a version, a type `revision`, an `enforcement_revision` or tags or edges read that are no longer current. The answer carries the current state, or `details.version` for a webhook, `details.revision` for a type and `details.enforcement_revision` for the configuration.                                                                                                                                                                                                                              |
| `contract_mismatch`                  | 412                 | A request names another contract version in `X-Marfa-Contract` than the server speaks, or names a value that is not a whole number. Nothing is done. Build the client for the version the server speaks.                                                                                                                                                                                                                                                                                                                 |
| `request_too_large`                  | 413                 | The request body is over the cap for its operation, or holds more JSON values than the server reads (`instance/request-values-cap`), or the item or edge it writes would hold longer properties than one can (`items/properties-limit`, `edges/properties-limit`).                                                                                                                                                                                                                                                       |
| `range_not_satisfiable`              | 416                 | A `Range` request asks for bytes the blob does not have. `Content-Range` names its size.                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `idempotency_contract_changed`       | 422                 | An `Idempotency-Key` repeats a request whose first answer was made under another contract version. `details.original_status` is the status it carried.                                                                                                                                                                                                                                                                                                                                                                   |
| `idempotency_key_reused`             | 422                 | An `Idempotency-Key` is sent with a different request than the one it first named.                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `idempotency_result_not_retained`    | 422                 | An `Idempotency-Key` repeats a request whose first answer was too large to keep. `details.original_status` is the status it carried.                                                                                                                                                                                                                                                                                                                                                                                     |
| `rate_limited`                       | 429                 | A credential, an address or an inbound endpoint is past a limit for its current window, or a credential's other requests, or the answers it has yet to read, take all the memory the server gives it. `Retry-After` names the wait.                                                                                                                                                                                                                                                                                      |
| `internal_error`                     | 500                 | A fault that nothing else names a refusal for. The answer says nothing of what failed.                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `blob_store_unavailable`             | 503                 | A blob store failed, or did not answer in time, while Marfa checked, read, wrote or deleted a blob's copy. Nothing was written. Retry later.                                                                                                                                                                                                                                                                                                                                                                             |
| `cloud_unavailable`                  | 503                 | Marfa Cloud could not be reached, did not answer in time or refused the request, so no link was started. `details.reason` says which. Retry later.                                                                                                                                                                                                                                                                                                                                                                       |
| `connector_sign_in_unavailable`      | 503                 | The provider did not answer in time or gave no access token. `details.reason` is an outcome word. Retry after `details.retry_after_seconds`.                                                                                                                                                                                                                                                                                                                                                                             |
| `inbound_unavailable`                | 503                 | An inbound endpoint cannot take a delivery now, because its connector's backlog is full or the instance holds as many bodies in flight as it allows. Retry later.                                                                                                                                                                                                                                                                                                                                                        |
| `stream_capacity_exhausted`          | 503                 | The instance is serving as many live event streams as it allows. `details.reason` is `viewer_cap`.                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `too_many_connections`               | 503                 | The public listener holds as many open connections as it allows, or the caller's address does. Answered before any request is read; retry later.                                                                                                                                                                                                                                                                                                                                                                         |
| `write_contention`                   | 503                 | A write could not get the store's write lock within the busy budget, or a restore is running (`details.reason` `restore_running`). Retry it unchanged.                                                                                                                                                                                                                                                                                                                                                                   |
| `insufficient_storage`               | 507                 | The volume the instance writes to has no room for the request, or the request would leave less free than the instance's reserve. Nothing was kept unless `details.write_outcome` is `unknown`.                                                                                                                                                                                                                                                                                                                           |
| `bulk_atomic_rollback`               | The inner refusal's | An atomic bulk page failed on one entry, so nothing was written. `details` names the entry and the refusal.                                                                                                                                                                                                                                                                                                                                                                                                              |

<!-- errors-table:end -->
