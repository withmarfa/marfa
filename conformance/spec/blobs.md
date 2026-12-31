# Blobs

Content-addressed binary storage beside the items that reference it. A blob is bytes stored under the digest of their content, and an item references one by naming that digest. Where the bytes live, and the rules that keep them, are `stores.md`'s.

A blob is read through `GET /blobs/{hash}`, `HEAD /blobs/{hash}`, `GET /blobs/{hash}/url` and `GET /blobs/{hash}/copies`, and is uploaded through `POST /blobs` or fetched from a web address through `POST /blobs/fetch`.

## Download lifetime

### `blobs/read-idle-lifetime`

If a client downloading a blob takes none of it for 30 seconds while the server has more of it to send, then the server MUST end the download's connection before the whole body is sent.

**Reason:** a caller that abandons a download cannot hold the server's resources open or bring the server down.

**Tests:** `compliance/blob-read-lifetime.test.ts › ends a download whose client takes no more of it`, `compliance/unread-response.test.ts › is given up and its connection ended once the client has taken nothing for 30 seconds`.

### `blobs/read-disconnect`

When a caller disconnects during a blob download, the server MUST remain available to answer other requests.

**Tests:** `compliance/blob-read-lifetime.test.ts › finishes an active download and stays up after a client disconnects`.

## Uploading a blob

### `blobs/upload-created`

When a credential that may upload sends `POST /blobs` with a body of one byte or more under any `Content-Type` but `multipart/form-data`, the server MUST answer `201`.

**Tests:** `correctness/blob-correctness.test.ts › upload returns the sha256 hash, the mime type sent and the byte length`, `› stores a body of any non-multipart type as the bytes it is`.

### `blobs/upload-hash`

When a credential that may upload sends `POST /blobs` with a body, the server MUST answer the `hash` as `sha256:` and the 64 lowercase hexadecimal characters of the SHA-256 digest of the whole body.

**Tests:** `correctness/blob-correctness.test.ts › upload returns the sha256 hash, the mime type sent and the byte length`, `› stores a body far larger than the JSON cap, whole`.

### `blobs/upload-size`

When a credential that may upload sends `POST /blobs` with a body, the server MUST answer `size_bytes` as the length of the body in bytes.

**Tests:** `correctness/blob-correctness.test.ts › upload returns the sha256 hash, the mime type sent and the byte length`, `› stores a body far larger than the JSON cap, whole`.

### `blobs/upload-unlimited`

When a credential that may upload sends `POST /blobs` with a body larger than the cap on the body of a JSON write, the server MUST store the whole body.

**Reason:** an upload has no size cap, so the cap on a JSON write does not apply to it. The room on the volume is its only bound (`blobs/upload-reserve`). The hash of every byte, and a download at the full length, are what show the body arrived whole.

**Tests:** `correctness/blob-correctness.test.ts › stores a body far larger than the JSON cap, whole`.

### `blobs/upload-type`

When a credential that may upload sends `POST /blobs` with bytes the server does not yet hold, the server MUST record, and answer as `mime_type`, the media type of the `Content-Type` it sent without its parameters.

**Tests:** `correctness/blob-correctness.test.ts › records the media type without its parameters, keeps its case and takes octet-stream where none is sent`, `› upload returns the sha256 hash, the mime type sent and the byte length`.

### `blobs/upload-type-case`

When a credential that may upload sends `POST /blobs` with bytes the server does not yet hold, the server MUST record the media type in the case it was sent in.

**Tests:** `correctness/blob-correctness.test.ts › records the media type without its parameters, keeps its case and takes octet-stream where none is sent`.

### `blobs/upload-type-default`

When a credential that may upload sends `POST /blobs` with bytes the server does not yet hold and no `Content-Type`, the server MUST record the type `application/octet-stream`.

**Tests:** `correctness/blob-correctness.test.ts › records the media type without its parameters, keeps its case and takes octet-stream where none is sent`.

### `blobs/upload-type-fixed`

When a credential that may upload sends `POST /blobs` with bytes the server already holds under another media type, the server MUST answer `201` with the `mime_type` recorded first.

**Reason:** the type is the uploader's word, so the first upload fixes it and no later upload changes what the bytes are served as. An uploader that sends a type other than the one it expects to be recorded therefore sees from the answer whether the instance already held those bytes (`blobs/read-unreadable`).

**Tests:** `compliance/blob-served.test.ts › answers a second upload under another type with the type the first fixed, on every link`, `› answers a HEAD, a ranged read and a link with the type the first upload fixed`.

### `blobs/upload-repeat`

When a credential that may upload sends `POST /blobs` with bytes the server already holds, the server MUST answer `201` with the hash it answered before.

**Tests:** `correctness/blob-correctness.test.ts › duplicate upload returns same hash without error`, `compliance/blob-served.test.ts › answers a second upload under another type with the type the first fixed, on every link`.

### `blobs/upload-concurrent`

While several uploads of the same bytes, each from a credential that may upload, are in flight together, the server MUST answer each with `201`, the one hash and the one recorded `mime_type`.

**Tests:** `correctness/blob-correctness.test.ts › answers every upload of the same bytes sent together with the one hash and the one type`.

### `blobs/upload-multipart`

If a credential that may upload sends `POST /blobs` with a `Content-Type` of `multipart/form-data`, then the server MUST answer `400 validation_error`.

**Reason:** the raw body is the only form an upload takes, and the same bytes sent raw are stored.

**Tests:** `correctness/blob-correctness.test.ts › refuses a multipart body and takes the same bytes raw`.

### `blobs/upload-empty`

If a credential that may upload sends `POST /blobs` with an empty body, then the server MUST answer `400 validation_error`.

**Tests:** `correctness/blob-correctness.test.ts › refuses a malformed hash and an empty upload`.

### `blobs/type-served`

The server MUST serve a blob's bytes under the media type recorded first, on `GET /blobs/{hash}`, `HEAD /blobs/{hash}`, a ranged read and the blob's links.

**Tests:** `compliance/blob-served.test.ts › answers a second upload under another type with the type the first fixed, on every link`, `› answers a HEAD, a ranged read and a link with the type the first upload fixed`, `› serves an image as a download and never inline, on every instance door`, `correctness/blob-correctness.test.ts › stores a body of any non-multipart type as the bytes it is`, `› content-type is preserved on download`.

### `blobs/upload-reserve`

Where an instance keeps a reserve of free space, if a `POST /blobs` declares a body that would leave less free on the volume that holds the disk store's folder than the reserve, then the server MUST answer `507 insufficient_storage`.

**Reason:** an upload has no size cap, and the shipped image puts the database on the same volume, so one body can take the room every other write needs. Every write then meets `errors/storage-full`. The reserve is that room, and the instance's `disk_reserve_bytes` sets it.

**Tests:** `compliance/disk-reserve.test.ts › refuses an upload 507 insufficient_storage, naming the reserve and the room, and stores nothing`, `› takes the same upload and the same restore once the instance holds no reserve`.

### `blobs/upload-reserve-streamed`

Where an instance keeps a reserve of free space, if a `POST /blobs` body that declares no length takes the volume that holds the disk store's folder below the reserve as it arrives, then the server MUST answer `507 insufficient_storage`.

**Reason:** a chunked body declares no length, so only the room it takes as it arrives can refuse it.

**Tests:** `compliance/disk-space-faults.test.ts › is answered 507 insufficient_storage and leaves nothing when the volume falls inside the reserve as the bytes arrive`, `› is stored while the room holds, which is the witness for the refusal below`.

### `blobs/upload-reserve-nothing-kept`

When the server answers `POST /blobs` with `507 insufficient_storage`, the server MUST NOT serve the blob on `GET /blobs/{hash}`.

**Tests:** `compliance/disk-reserve.test.ts › refuses an upload 507 insufficient_storage, naming the reserve and the room, and stores nothing`, `› takes the same upload and the same restore once the instance holds no reserve`.

### `blobs/upload-refused-read`

When the server refuses `POST /blobs` after it has started to read the body, the server MUST read the rest of the body, until it ends or no byte arrives for 60 seconds, before it answers.

**Reason:** a client that is still sending reads no answer until its body is sent, and a server that closed the connection with bytes unread would reset it, which can drop the refusal before the client reads it.

**Tests:** `compliance/disk-space-faults.test.ts › is answered 507 insufficient_storage and leaves nothing when the volume falls inside the reserve as the bytes arrive`.

## How long an upload takes

### `blobs/upload-duration`

While a part of the body of `POST /blobs` arrives at least once in every 60 seconds, the server MUST NOT end the request for the time the body takes.

**Reason:** an upload has no size cap (`blobs/upload-unlimited`), so a large one over a slow link outlasts any fixed request deadline. The limit on a body that stops arriving is `blobs/upload-idle`.

**Tests:** `compliance/upload-timing.test.ts › stores a blob whose body takes 66 seconds to arrive, a part at a time`.

### `blobs/upload-idle`

If no byte of the body of `POST /blobs` arrives for 60 seconds, then the server MUST answer `408 request_timeout`.

**Reason:** a sender that has gone quiet would otherwise hold its request, the bytes it has sent and its share of the disk reserve for ever. The time counts the server's wait for the sender, not the time it takes to write what has arrived.

**Tests:** `compliance/upload-timing.test.ts › ends a blob upload with 408 request_timeout and stores no blob, neither whole nor as far as it got`.

### `blobs/upload-idle-nothing-kept`

When the server answers `POST /blobs` with `408 request_timeout`, the server MUST NOT serve the bytes that arrived as a blob on `GET /blobs/{hash}`.

**Tests:** `compliance/upload-timing.test.ts › ends a blob upload with 408 request_timeout and stores no blob, neither whole nor as far as it got`.

## Who may upload a blob

### `blobs/upload-needs-write`

If a working key or an app's access token lacking `blobs.manage` that holds write on no registered type outside `system.*` sends `POST /blobs`, then the server MUST answer `403 type_not_permitted`.

**Reason:** a grant on a pattern that no registered type falls under writes nothing, and neither does a grant on a `system.*` type alone.

**Tests:** `compliance/blob-reach.test.ts › refuses an upload to a key that may write no registered type, and takes one from a key that writes one`, `› refuses an upload under a grant that names no registered type, and takes one once a type is registered under it`, `› answers a key whose type map names only an unregistered type as it answers an unknown blob, and refuses it the upload`, `› refuses every blob door to a key whose type map reaches no type, and stores nothing it sends`, `compliance/blob-reach-app.test.ts › is held to its granted type scopes: it reads a note's blob, not a file's, and uploads nothing`.

### `blobs/upload-grant-registered-later`

When a type is registered under a pattern that a working key holds write on, the server MUST take that key's uploads from then on.

**Tests:** `compliance/blob-reach.test.ts › refuses an upload under a grant that names no registered type, and takes one once a type is registered under it`.

### `blobs/upload-refused-stores-nothing`

If a credential that may not upload sends `POST /blobs`, then the server MUST store none of the bytes it sent.

**Tests:** `compliance/blob-reach.test.ts › refuses every blob door to a key whose type map reaches no type, and stores nothing it sends`, `› refuses an upload under a grant that names no registered type, and takes one once a type is registered under it`.

### `blobs/upload-refused-first`

If a credential that may not upload sends `POST /blobs`, then the server MUST answer `403 type_not_permitted` whatever the body is, a `multipart/form-data` body and an empty body included.

**Reason:** the refusal comes before the body is judged, so a credential that may not upload learns nothing about the body it sent.

**Tests:** `compliance/blob-reach.test.ts › refuses a key that may not upload before it reads the body it sent`.

### `blobs/upload-app-grant`

When an app's access token sends `POST /blobs` and the server takes the upload, the server MUST credit the upload to the app for the person who approved it, so that every access token the app holds for that person holds the proof of the bytes.

**Reason:** a refresh replaces the token, and a digest the app names after one would otherwise stop lending.

**Tests:** `compliance/blob-reach-app.test.ts › are credited to its app for its owner, so a digest it names after a refresh lends`.

### `blobs/upload-blobs-manage-or-local`

When a caller authorized by `blobs.manage` or local authority sends `POST /blobs` with a body the server takes, the server MUST answer `201`.

**Tests:** `compliance/blob-reach.test.ts › serves the management key every blob and takes its uploads`, `compliance/management-grants.test.ts › blobs.manage grants unreferenced bytes to keys and apps while preserving copy and restore boundaries`.

## Fetching a blob from an address

`POST /blobs/fetch` has the server fetch a file from a web address and store its bytes. `marfa_create` saves a file through the same fetch (`mcp.md`, "Saving a file"), so a rule here that names no operation holds at both.

### `blobs/fetch-created`

When a credential that may upload sends `POST /blobs/fetch` with the `url` of a file at a public address, the server MUST answer `201` with the `hash`, `mime_type` and `size_bytes` that `POST /blobs` answers for the file's bytes.

**Tests:** `compliance/blob-fetch.test.ts › stores the file at a public address, and answers the hash, type and size an upload of the same bytes gets`.

### `blobs/fetch-proof`

When the server stores a file a credential asked it to fetch, the server MUST take the credential to have uploaded the bytes, as `blobs/proof-item` reads it.

**Reason:** the caller asks for the file to save it in an item, which needs that proof.

**Tests:** `compliance/blob-fetch.test.ts › lets the credential that asked name the bytes in an item, and no other credential`.

### `blobs/fetch-type`

When the server fetches bytes it does not yet hold, the server MUST record the media type of the host's `Content-Type` in lower case and without its parameters, or `application/octet-stream` where the host sends none.

**Tests:** `compliance/blob-fetch.test.ts › records the host's media type without its parameters and in lower case, and octet-stream where the host names none`.

### `blobs/fetch-filename`

When the host names a file in its `Content-Disposition`, the server MUST answer `POST /blobs/fetch` with a `filename` that is the part of that name after its last `/` or `\`, without control or bidirectional formatting characters and cut to 200 characters.

**Reason:** only the server sees the host's headers. A client may use the name for a file on disk, so it never holds a path, and it reads as it is written.

**Tests:** `compliance/blob-fetch.test.ts › answers the last part of the name the host gives the file, and no filename where it gives none`.

### `blobs/fetch-filename-read`

When the server reads the name in the `filename` parameter of a `Content-Disposition`, the server MUST read that parameter alone, as RFC 6266 writes it, from bytes that are UTF-8 or, where they are not, Latin-1.

**Reason:** another parameter can end in the same word or quote it. A `\` in a quoted string escapes only a `"` or another `\`, because some hosts send a Windows path as it is.

**Tests:** `compliance/blob-fetch.test.ts › reads the filename parameter alone, quoted or not, in UTF-8 or Latin-1`, `› answers the last part of the name the host gives the file, and no filename where it gives none`.

### `blobs/fetch-filename-extended`

When a `Content-Disposition` names a file in a `filename*` parameter that RFC 8187 reads as UTF-8, and `blobs/fetch-filename` leaves a name of it that is not empty, `.` or `..`, the server MUST take the name from that parameter, whatever `filename` holds.

**Reason:** a host sends the exact name in `filename*` and, for old clients, a plainer one in `filename`.

**Tests:** `compliance/blob-fetch.test.ts › prefers a filename* it can read to filename, wherever each stands`.

### `blobs/fetch-filename-none`

When the host names no file in the `filename*` or the `filename` parameter of a `Content-Disposition`, or what `blobs/fetch-filename` leaves of the name is empty, `.` or `..`, the server MUST answer `POST /blobs/fetch` with no `filename`.

**Tests:** `compliance/blob-fetch.test.ts › answers the last part of the name the host gives the file, and no filename where it gives none`.

### `blobs/fetch-address`

When the server fetches from an address that names a port, an internationalized host or a path of 8,192 bytes, the server MUST ask that host, at that port, for that whole path and query, without the address's fragment.

**Tests:** `compliance/blob-fetch.test.ts › fetches from a port, an internationalized name and a path of eight kilobytes, and sends the host no fragment`.

### `blobs/fetch-compressed`

When the host sends the file with `gzip` or `x-gzip`, in upper or lower case, as its one `Content-Encoding`, the server MUST store the decompressed bytes.

**Reason:** `Content-Encoding` says how the bytes travel, not what the file is.

**Tests:** `compliance/blob-fetch.test.ts › stores what the host compressed as the file it is, and counts the size after it is decompressed`.

### `blobs/fetch-caller-gone`

If the caller goes away while a fetch is running, then the server MUST finish the fetch and record it as `blobs/fetch-audited` states.

**Reason:** the server has already connected to the host, and the owner can see each host it was asked to reach.

**Tests:** `compliance/blob-fetch.test.ts › finishes and records a fetch whose caller went away, and keeps no part of a file that ends early`.

## When a fetch is redirected

### `blobs/fetch-redirect-followed`

When the host answers `301`, `302`, `303`, `307` or `308` with a `Location`, up to five times in one fetch, the server MUST ask for the file at the address the `Location` names, read against the address that answered.

**Reason:** the address a person has for a file often redirects to where the file is, such as from `http` to `https` or from a release page to a file store.

**Tests:** `compliance/blob-fetch.test.ts › follows a redirect of each kind to the file, on the same host or another`, `› follows five redirects, and refuses a sixth with reason redirect`.

### `blobs/fetch-redirect-judged`

When the server follows a redirect, the server MUST look up and judge the host it leads to as `blobs/fetch-not-public`, `blobs/fetch-name-not-public` and `blobs/fetch-judged-address` have it judge the host of the address the caller gave.

**Reason:** a host at a public address can redirect to a private one.

**Tests:** `compliance/blob-fetch.test.ts › refuses a redirect to an address that is not public with reason not_public, without connecting`, `› looks a host up and judges it again for each redirect to it`, `› fetches from a name, and follows a redirect to one, only at an address outside the machine's own IPv6 network`.

### `blobs/fetch-redirect-bare`

When the server follows a redirect, the server MUST send the host it leads to no cookie, no credential and no `Referer`.

**Reason:** an address can carry a secret that is meant for its own host alone.

**Tests:** `compliance/blob-fetch.test.ts › asks the host a redirect leads to with no cookie, no credential and no address it came from`.

### `blobs/fetch-redirect-counted`

When a fetch is redirected, the server MUST count it and its redirects as one fetch in `blobs/fetch-rate-limited`, `blobs/fetch-busy` and `blobs/fetch-busy-credential`.

**Tests:** `compliance/blob-fetch.test.ts › refuses a credential's 31st fetch in a window at both doors, and not another credential's`, `› refuses a fifth fetch at once at both doors, whichever door the four came through`.

## Who may ask for a fetch, and with what

### `blobs/fetch-needs-write`

If a credential that may not upload (`blobs/upload-needs-write`) sends `POST /blobs/fetch`, then the server MUST answer `403 type_not_permitted`, whatever address the body names, without connecting to it.

**Tests:** `compliance/blob-fetch.test.ts › refuses a credential that may not upload 403, whatever it sends, without connecting`.

### `blobs/fetch-no-cookie`

If a request to `POST /blobs/fetch` carries the owner's browser session cookie and no credential, then the server MUST answer `401 unauthorized`, whatever origin it names, without connecting to the address.

**Reason:** a page the owner visits can have their browser send the cookie along, and must not choose what the server fetches.

**Tests:** `compliance/blob-fetch.test.ts › takes no session cookie for a credential, from the instance's own origin or another`.

### `blobs/fetch-body`

If a credential that may upload sends `POST /blobs/fetch` with a body that is not a JSON object holding `url`, a string, and no other member, then the server MUST answer `400`.

**Tests:** `compliance/blob-fetch.test.ts › refuses a body that is not an object holding url alone`.

### `blobs/fetch-address-form`

If the `url` of `POST /blobs/fetch` is not an absolute `http` or `https` URL, or holds a user name or a password, or a host longer than 253 characters, or is longer than 65,000 characters once the characters a URL can't hold are percent-encoded, then the server MUST answer `400 validation_error` with `details.field` `url`, without connecting to it.

**Reason:** what stands before an `@` can make an address look as if it names another host, DNS holds no longer name, and few hosts read an address that long.

**Tests:** `compliance/blob-fetch.test.ts › refuses an address that is not a plain http or https one 400, naming url, without connecting`, `› refuses an address longer than 65,000 characters 400, saying that it is too long, without connecting`.

### `blobs/fetch-order`

If a request to `POST /blobs/fetch` meets more than one refusal, then the server MUST answer the first in this order: no credential, or one it does not hold, `401 unauthorized`; a credential that may not upload, `403 type_not_permitted`; a query key the operation does not declare, `400 validation_error`; a body `blobs/fetch-body` refuses, `400`; an address `blobs/fetch-address-form` refuses, `400 validation_error`; fetching that is off, `409 file_not_fetched`; a spent allowance, `429 rate_limited`; four fetches already running, or two that the credential asked for, `409 file_not_fetched`; an address that is not public, `409 file_not_fetched`.

**Tests:** `compliance/blob-fetch.test.ts › answers the first of two refusals`, `› refuses a fifth fetch at once at both doors, whichever door the four came through`, `› refuses a credential's 31st fetch in a window at both doors, and not another credential's`.

## When a file is not fetched

### `blobs/fetch-refused-answer`

If the server refuses a fetch that `POST /blobs/fetch` asked for with a reason a `blobs/fetch-` statement names, then the server MUST answer `409 file_not_fetched` with that reason in `details.reason`.

**Tests:** `compliance/blob-fetch.test.ts › refuses an address that is not public, however it is written, without connecting`, `› answers unreachable for a name with no address, a closed port and a file that ends early`, `› refuses a file of no bytes with reason empty at both doors`, `› gives up on a host that sends headers and then nothing, once the time is spent`.

### `blobs/fetch-not-public`

If the host of the address is an IP address that is not public, one that `events/address-own-network` counts included, in any notation a URL takes, then the server MUST refuse the fetch with reason `not_public`, without connecting to it.

**Reason:** a caller must not reach the instance's own machine or network through the server, a cloud host's metadata service included.

**Tests:** `compliance/blob-fetch.test.ts › refuses an address that is not public, however it is written, without connecting`.

### `blobs/fetch-name-not-public`

If any address the host's name resolves to is not public, once `events/address-own-left-out` has left out those it does, then the server MUST refuse the fetch with reason `not_public`, without connecting to any of them.

**Reason:** a name that answers one public and one private address would otherwise reach the private one on some attempts.

**Tests:** `compliance/blob-fetch.test.ts › refuses a name when any address it resolves to is not public, without connecting`, `› fetches from a name, and follows a redirect to one, only at an address outside the machine's own IPv6 network`.

### `blobs/fetch-judged-address`

When the server fetches from a name, the server MUST connect only to the addresses it judged, whatever a later lookup of the name answers.

**Reason:** a name can answer a public address when it is judged and a private one a moment later.

**Tests:** `compliance/blob-fetch.test.ts › connects to the address it judged when a second lookup of the name would answer another`.

### `blobs/fetch-redirect-refused`

If the host answers `301`, `302`, `303`, `307` or `308` for the sixth time in a fetch, with no `Location`, or with one that leads to an address `blobs/fetch-address-form` refuses, then the server MUST refuse the fetch with reason `redirect`, without following it.

**Tests:** `compliance/blob-fetch.test.ts › follows five redirects, and refuses a sixth with reason redirect`, `› refuses a redirect that names no address, or one a caller could not give, with reason redirect`.

### `blobs/fetch-status`

If the host answers `206`, or a status that is neither a success nor `301`, `302`, `303`, `307` or `308`, then the server MUST refuse the fetch with reason `status` and give the status, in `details.status` from `POST /blobs/fetch`.

**Reason:** a `206` carries a part of the file, and the server asks for the whole of it.

**Tests:** `compliance/blob-fetch.test.ts › answers the status of a host that answers neither a success nor a redirect it follows`, `› refuses a part of a file, which it did not ask for, with reason status, and stores nothing`.

### `blobs/fetch-timeout`

If the whole file has not arrived `file_fetch_timeout_seconds` after the fetch began, its lookups and its redirects included, then the server MUST refuse the fetch with reason `timeout`.

**Tests:** `compliance/blob-fetch.test.ts › gives up on a host that sends headers and then nothing, once the time is spent`, `› bounds the redirects, their lookups and the file by one time limit and one size limit`.

### `blobs/fetch-unreachable`

If a host's name resolves to no address in the time a lookup may take, the host takes no connection, its certificate does not verify, its answer ends before the length or the last chunk it declares, or the connection breaks before the answer ends, then the server MUST refuse the fetch with reason `unreachable`.

**Reason:** a host that declares no length ends the file by closing the connection, so a file it cuts short and then closes properly can't be told from a whole one.

**Tests:** `compliance/blob-fetch.test.ts › answers unreachable for a name with no address, a closed port and a file that ends early`, `› answers unreachable for a host whose certificate does not verify, without asking it for the file`, `› refuses a file whose connection breaks with reason unreachable, where the host declared no length`.

### `blobs/fetch-unreadable`

If the host's answer is not HTTP, has more than 128 headers or more than 16,384 bytes of them, or holds a `gzip` body that does not decompress, then the server MUST refuse the fetch with reason `unreachable`.

**Tests:** `compliance/blob-fetch.test.ts › answers unreachable for an answer that is not HTTP, has too many headers or too long ones, or does not decompress`.

### `blobs/fetch-too-large`

If the file is larger than `file_fetch_max_bytes`, by the length the host declares or by the bytes that arrive once they are decompressed, then the server MUST refuse the fetch with reason `too_large`.

**Reason:** a host can declare no length, or send a small file that decompresses into a large one.

**Tests:** `compliance/blob-fetch.test.ts › refuses a file over the limit, whether or not the host declares its length, and stores nothing`, `› stores what the host compressed as the file it is, and counts the size after it is decompressed`.

### `blobs/fetch-encoded`

If the host sends the file in a `Content-Encoding` other than `identity`, one `gzip` or one `x-gzip`, in upper or lower case, then the server MUST refuse the fetch with reason `encoded`.

**Reason:** the bytes that arrive are not the file, and nothing would say so once they were stored.

**Tests:** `compliance/blob-fetch.test.ts › refuses a file in an encoding it does not undo with reason encoded, and stores one sent as identity`.

### `blobs/fetch-empty`

If the host answers a success other than `206` with no bytes, then the server MUST refuse the fetch with reason `empty`.

**Reason:** an upload of no bytes is refused too (`blobs/upload-empty`).

**Tests:** `compliance/blob-fetch.test.ts › refuses a file of no bytes with reason empty at both doors`.

### `blobs/fetch-disabled`

While `file_fetch_enabled` is false, if a caller asks for a fetch, then the server MUST refuse it with reason `disabled`, without connecting to the address.

**Tests:** `compliance/blob-fetch.test.ts › refuses at both doors while fetching is off, without connecting`.

### `blobs/fetch-busy`

If a caller asks for a fetch while the server is running four, whichever operation asked for them, then the server MUST refuse it with reason `busy`, without connecting to the address.

**Reason:** a fetch holds a connection and a file being written, so the instance bounds how many run at once.

**Tests:** `compliance/blob-fetch.test.ts › refuses a fifth fetch at once at both doors, whichever door the four came through`.

### `blobs/fetch-busy-credential`

If a credential asks for a fetch while the server is running two that the same credential asked for, through either operation, then the server MUST refuse it with reason `busy`, without connecting to the address.

**Reason:** one credential leaves the others a place.

**Tests:** `compliance/blob-fetch.test.ts › refuses a credential's third fetch at once at both doors, and makes another credential's`.

### `blobs/fetch-busy-lookup`

If a fetch has a name to look up while two lookups that its credential's fetches started, or four that any fetches started, have not ended, and none of them ends in the time a lookup may take, then the server MUST refuse the fetch with reason `busy`.

**Reason:** a lookup that a name server leaves unanswered can outlast the fetch that started it, and a host the server never asked is not unreachable.

**Tests:** `compliance/blob-fetch.test.ts › refuses a credential's fetch with reason busy while two of its lookups have not ended, and looks another's up`.

### `blobs/fetch-stopped`

If the server stops while a fetch is running, then the server MUST refuse the fetch with reason `stopped`.

**Reason:** the caller learns that it can ask again, and the record shows a host the server had already asked.

**Tests:** `compliance/blob-fetch.test.ts › answers and records a fetch the server's stop ended with reason stopped, whether or not its caller waits`.

### `blobs/fetch-rate-limited`

Where rate limiting is on, if a credential that has asked for 30 fetches within `rate_limit_window_seconds` sends `POST /blobs/fetch` in that window, then the server MUST answer `429 rate_limited` with `Retry-After`, without connecting to the address.

**Tests:** `compliance/blob-fetch.test.ts › refuses a credential's 31st fetch in a window at both doors, and not another credential's`.

### `blobs/fetch-allowance-shared`

The server MUST count a credential's fetches through `POST /blobs/fetch` and through `marfa_create` in one count.

**Reason:** a credential that used both would otherwise fetch twice as many.

**Tests:** `compliance/blob-fetch.test.ts › refuses a credential's 31st fetch in a window at both doors, and not another credential's`.

### `blobs/fetch-upload-refusals`

If the server refuses to store the bytes of a fetched file as it would refuse them on `POST /blobs`, then the server MUST answer the refusal `POST /blobs` answers.

**Tests:** `compliance/blob-fetch.test.ts › answers the refusals an upload of the bytes would meet`.

### `blobs/fetch-refused-stores-nothing`

When the server refuses a fetch, the server MUST keep none of the bytes that arrived.

**Tests:** `compliance/blob-fetch.test.ts › refuses a file over the limit, whether or not the host declares its length, and stores nothing`, `› finishes and records a fetch whose caller went away, and keeps no part of a file that ends early`.

## The settings and the record of a fetch

### `blobs/fetch-settings`

When an authorized caller replaces or updates the configuration, the server MUST accept `file_fetch_enabled` as true or false, `file_fetch_max_bytes` as a whole number of bytes from 1 to 1099511627776, and `file_fetch_timeout_seconds` as a whole number of seconds from 1 to 3600.

**Reason:** the owner decides whether the server fetches files, how large a file it fetches and how long it waits for one. Raising the largest file also needs a longer wait for it, so the time is a setting beside the size. They are stored in the instance and have no environment setting.

**Tests:** `compliance/blob-fetch.test.ts › applies a changed setting to the next fetch without a restart, and refuses a value outside its rule`.

### `blobs/fetch-settings-live`

When a stored `file_fetch_enabled`, `file_fetch_max_bytes` or `file_fetch_timeout_seconds` changes, the server MUST apply the stored value to the next fetch without a restart.

**Reason:** a fetch already running keeps the limits it started with, and the next one follows the owner's change.

**Tests:** `compliance/blob-fetch.test.ts › applies a changed setting to the next fetch without a restart, and refuses a value outside its rule`.

### `blobs/fetch-audited`

When a fetch that a credential that may upload asked for succeeds or is refused, the server MUST record a `blob.fetch` audit entry naming the credential as `key_id`, whose `details` carry the outcome as `outcome`, which is `fetched`, the reason of the refusal, `bad_url`, `rate_limited` or, for another refusal, `error`, and, for an address `blobs/fetch-address-form` takes, its `scheme` and `host`, the length of its path as `path_length`, the SHA-256 hash of its path in hex as `path_sha256` and the length of its query as `query_length`.

**Reason:** the instance connects to an address its caller chose, so the owner can see each host it was asked to reach, and match a path they know against its hash.

**Tests:** `compliance/blob-fetch.test.ts › records a fetch the same way at both doors, with nothing of its path, query or user information`, `compliance/mcp-scripted.test.ts › records each fetch with its scheme, host and outcome, and its path and query only as lengths and a hash`.

### `blobs/fetch-audited-redirects`

When a fetch is redirected, the server MUST list in its `blob.fetch` audit entry, as `redirects` and in order, the `scheme`, `host`, `path_length`, `path_sha256` and `query_length` of each address a redirect led it to, except one `blobs/fetch-redirect-refused` names.

**Reason:** the owner can see every host the instance was led to, and not only the one the caller named.

**Tests:** `compliance/blob-fetch.test.ts › records each address a redirect led to as it records the first`.

### `blobs/fetch-audit-secret`

When the server records a `blob.fetch` audit entry, the server MUST NOT record the text of the path or query of any address the fetch asked, or its user information.

**Reason:** a link to a file can carry a token that grants access to the file, in its query or in its path.

**Tests:** `compliance/blob-fetch.test.ts › records a fetch the same way at both doors, with nothing of its path, query or user information`, `› records each address a redirect led to as it records the first`, `compliance/mcp-scripted.test.ts › records each fetch with its scheme, host and outcome, and its path and query only as lengths and a hash`.

## Downloading a blob

### `blobs/download-bytes`

When a credential that may read a blob sends `GET /blobs/{hash}`, the server MUST answer `200` with the bytes the blob was uploaded as, unchanged.

**Tests:** `correctness/blob-correctness.test.ts › download returns byte-for-byte identical content`, `› stores a body far larger than the JSON cap, whole`.

### `blobs/download-headers`

When a credential that may read a blob sends `GET /blobs/{hash}`, the server MUST answer with the `Content-Type` the blob is served under, a `Content-Length` of its size, `Accept-Ranges: bytes` and an `ETag` of its hash in quotes.

**Tests:** `compliance/blob-served.test.ts › answers a plain GET with every header of the bytes`.

### `blobs/head`

When a credential that may read a blob sends `HEAD /blobs/{hash}`, the server MUST answer `200` with the headers `GET /blobs/{hash}` carries for it and no body.

**Tests:** `correctness/blob-correctness.test.ts › answers HEAD with the headers of the bytes`, `compliance/blob-served.test.ts › serves an image as a download and never inline, on every instance door`.

### `blobs/download-attachment`

The server MUST send every answer that carries a blob's bytes, on `GET` and `HEAD /blobs/{hash}` and on the link the instance serves, with `Content-Disposition: attachment; filename="<hex>"`, the hex being the hash's 64 characters, whatever the blob's type.

**Reason:** the type is the uploader's word, so an HTML or SVG blob shown inline would run as a page of the origin that served it. No type is shown inline, images included, because an image embedded in a page is drawn whatever the disposition says and one rule for every type leaves none to get wrong. The name holds nothing an uploader chose.

**Tests:** `compliance/blob-served.test.ts › serves an HTML blob as a sandboxed download on every instance door`, `› serves an image as a download and never inline, on every instance door`, `› serves a ranged answer as the same sandboxed download, on every instance door`, `› answers a plain GET with every header of the bytes`.

### `blobs/download-sandbox`

The server MUST send every answer that carries a blob's bytes, on `GET` and `HEAD /blobs/{hash}` and on the link the instance serves, with `Content-Security-Policy: sandbox; default-src 'none'`.

**Reason:** bytes a browser renders anyway run in an opaque origin with nothing loaded.

**Tests:** `compliance/blob-served.test.ts › serves an HTML blob as a sandboxed download on every instance door`, `› serves an image as a download and never inline, on every instance door`, `› serves a ranged answer as the same sandboxed download, on every instance door`.

### `blobs/download-nosniff`

The server MUST send every answer that carries a blob's bytes, on `GET` and `HEAD /blobs/{hash}` and on the link the instance serves, with `X-Content-Type-Options: nosniff`.

**Tests:** `compliance/blob-served.test.ts › serves an HTML blob as a sandboxed download on every instance door`, `› serves an image as a download and never inline, on every instance door`, `› serves a ranged answer as the same sandboxed download, on every instance door`.

### `blobs/store-link-attachment`

Where an object store holds a blob, when a credential that may read it asks for its link, the server MUST give a link that serves the bytes under the recorded type and `Content-Disposition: attachment; filename="<hex>"`.

**Reason:** a signed link cannot carry the policy or `nosniff`, so it is safe only because the store serves it from its own origin, which `deploy/README.md` tells an operator to put on a different site from the instance.

**Tests:** `compliance/blob-served.test.ts › answers a second upload under another type with the type the first fixed, on every link`.

## Ranges

In these rules, a read of a blob is `GET` or `HEAD /blobs/{hash}`, or a `GET` or `HEAD` of the link the instance serves.

### `blobs/range-closed`

When a read of a blob carries `Range: bytes=<first>-<last>` with `<first>` inside the blob, the server MUST answer `206` with exactly the bytes from `<first>` through `<last>`.

**Tests:** `correctness/blob-correctness.test.ts › serves one byte range with 206, and 416 outside the blob`, `› serves a range open at the end or running past it, and refuses one that starts past the end or ends before it starts`, `compliance/blob-served.test.ts › applies the range rules to an instance link`.

### `blobs/range-open`

When a read of a blob carries `Range: bytes=<first>-` with `<first>` inside the blob, the server MUST answer `206` with the bytes from `<first>` through the last byte.

**Tests:** `correctness/blob-correctness.test.ts › serves a range open at the end or running past it, and refuses one that starts past the end or ends before it starts`, `compliance/blob-served.test.ts › applies the range rules to an instance link`.

### `blobs/range-clamped`

When a read of a blob carries a range whose `<last>` lies at or past the end of the blob, the server MUST answer `206` through the last byte.

**Tests:** `correctness/blob-correctness.test.ts › serves a range open at the end or running past it, and refuses one that starts past the end or ends before it starts`, `compliance/blob-served.test.ts › applies the range rules to an instance link`.

### `blobs/range-content-range`

When the server answers a read of a blob with `206`, the server MUST send `Content-Range: bytes <first>-<last>/<size>` naming the bytes it answered and the blob's size.

**Tests:** `correctness/blob-correctness.test.ts › serves one byte range with 206, and 416 outside the blob`, `› serves a range open at the end or running past it, and refuses one that starts past the end or ends before it starts`, `compliance/blob-served.test.ts › applies the range rules to an instance link`.

### `blobs/range-unsatisfiable`

If a read of a blob carries a range that starts at or past the end of the blob or ends before it starts, then the server MUST answer `416 range_not_satisfiable`.

**Tests:** `correctness/blob-correctness.test.ts › serves one byte range with 206, and 416 outside the blob`, `› serves a range open at the end or running past it, and refuses one that starts past the end or ends before it starts`, `compliance/blob-served.test.ts › applies the range rules to an instance link`.

### `blobs/range-unsatisfiable-header`

When the server answers a read of a blob with `416`, the server MUST send `Content-Range: bytes */<size>`.

**Tests:** `correctness/blob-correctness.test.ts › serves one byte range with 206, and 416 outside the blob`, `› serves a range open at the end or running past it, and refuses one that starts past the end or ends before it starts`, `compliance/blob-served.test.ts › applies the range rules to an instance link`.

### `blobs/range-unsatisfiable-size`

When the server answers `GET /blobs/{hash}` or a `GET` of the link the instance serves with `416`, the server MUST name the blob's size in `details.size_bytes`.

**Tests:** `correctness/blob-correctness.test.ts › serves a range open at the end or running past it, and refuses one that starts past the end or ends before it starts`, `compliance/blob-served.test.ts › answers an unsatisfiable range on an instance link with the size in details`.

### `blobs/range-unread`

If a read of a blob carries a `Range` the server does not read, a suffix range, several ranges, another unit, a malformed range or a bound that does not fit an unsigned 64-bit integer, then the server MUST answer `200` with the whole blob and no `Content-Range`.

**Tests:** `correctness/blob-correctness.test.ts › serves the whole blob for a Range it does not read`, `compliance/blob-served.test.ts › applies the range rules to an instance link`.

### `blobs/range-head`

When a credential that may read a blob sends `HEAD /blobs/{hash}` with a `Range`, the server MUST answer with the status and headers `GET /blobs/{hash}` gives that range, and no body.

**Tests:** `correctness/blob-correctness.test.ts › answers HEAD with a Range as GET would, headers only`, `compliance/blob-served.test.ts › serves a ranged answer as the same sandboxed download, on every instance door`.

## Hashes

A hash is `sha256:` and the 64 lowercase hexadecimal characters of a digest. The hash operations are the four reads, and the link the instance serves.

### `blobs/hash-malformed`

If a credential names a blob on `GET /blobs/{hash}`, `HEAD /blobs/{hash}`, `GET /blobs/{hash}/url` or `GET /blobs/{hash}/copies` by anything but `sha256:` and the 64 lowercase hexadecimal characters of a digest, the bare 64 characters, a hash in capitals, another prefix and a hash of 63 or 65 characters among them, then the server MUST answer `400 validation_error`.

**Reason:** a blob has one name, the one every answer gives it, so a hash without its prefix is not a second name for it.

**Tests:** `correctness/blob-correctness.test.ts › refuses a hash without its prefix and every other malformed one on every hash operation`, `› refuses a malformed hash and an empty upload`, `› answers 404 for a link to an unknown hash and 400 for a malformed one`, `compliance/blob-stores.test.ts › answers 404 for the copies of an unknown hash and 400 for a malformed one`.

### `blobs/hash-malformed-link`

If a request to the instance's link names a blob by a malformed hash, the bare 64 characters without `sha256:` among them, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/blob-served.test.ts › refuses an instance link under a malformed hash or with a stray key on it`, `compliance/blob-order.test.ts › answers a hash without its prefix on an instance link as malformed, before its signature`.

### `blobs/hash-unknown`

If a caller authorized by `blobs.manage` or local authority, or a working key or an access token lacking `blobs.manage` whose type map reaches a type, names a well-formed hash that no blob holds on `GET /blobs/{hash}`, `HEAD /blobs/{hash}`, `GET /blobs/{hash}/url` or `GET /blobs/{hash}/copies`, then the server MUST answer `404 blob_not_found`.

**Tests:** `correctness/blob-correctness.test.ts › download with an unknown hash returns 404`, `› answers 404 for a link to an unknown hash and 400 for a malformed one`, `compliance/error-codes.test.ts › returns 404 for non-existent blob`, `compliance/blob-stores.test.ts › answers 404 for the copies of an unknown hash and 400 for a malformed one`, `compliance/blob-reach.test.ts › serves the management key the blob doors although it holds no type map`.

## Query keys

### `blobs/query-key-refused`

If a request to `POST /blobs`, `GET /blobs/{hash}`, `HEAD /blobs/{hash}`, `GET /blobs/{hash}/url`, `GET /blobs/{hash}/copies` or the instance's link carries a query key the operation does not declare and that does not start with an underscore, then the server MUST answer `400 validation_error`.

**Tests:** `correctness/blob-correctness.test.ts › refuses a query key a blob operation does not declare and ignores one that starts with an underscore`, `compliance/blob-served.test.ts › refuses an instance link under a malformed hash or with a stray key on it`, `compliance/declared-refusals.test.ts › is refused 400 and named on every published door but the OAuth protocol endpoints, the event stream included`.

### `blobs/query-key-named`

When the server refuses a query key on `POST /blobs`, `GET /blobs/{hash}`, `GET /blobs/{hash}/url`, `GET /blobs/{hash}/copies` or the instance's link, the server MUST name each such key in `details.unknown_parameters`.

**Reason:** a `HEAD` answer has no body to carry the names.

**Tests:** `correctness/blob-correctness.test.ts › refuses a query key a blob operation does not declare and ignores one that starts with an underscore`, `compliance/blob-served.test.ts › refuses an instance link under a malformed hash or with a stray key on it`.

### `blobs/query-key-stores-nothing`

If the server refuses an upload for a query key, then the server MUST store none of the bytes it sent.

**Tests:** `correctness/blob-correctness.test.ts › refuses a query key a blob operation does not declare and ignores one that starts with an underscore`.

### `blobs/query-key-underscore`

When a request to a blob operation carries a query key that starts with an underscore, the server MUST answer as it does without the key.

**Tests:** `correctness/blob-correctness.test.ts › refuses a query key a blob operation does not declare and ignores one that starts with an underscore`, `compliance/blob-served.test.ts › refuses an instance link under a malformed hash or with a stray key on it`.

## Links

`GET /blobs/{hash}/url` answers a link. When the instance serves the link, its target is `GET /blobs/{hash}/fetch` with the signature in the query, an operation the document does not publish (`coverage.md`). When an object store holds the blob, the target is that store's own signed link, and `stores/link-instance-until-stored` and `stores/link-store-once-held` say which is answered.

### `blobs/link-minted`

When a credential that may read a blob sends `GET /blobs/{hash}/url`, the server MUST answer `200` with a `url` and a `ttl_seconds`, whether or not an object store holds the blob.

**Tests:** `correctness/blob-correctness.test.ts › mints a link that fetches the bytes without a credential`, `compliance/blob-served.test.ts › refuses an instance link after its one second lifetime with 401`.

### `blobs/link-no-credential`

When a credential that may read a blob sends `GET /blobs/{hash}/url`, the server MUST answer a `url` that serves the blob's bytes to a request carrying no credential.

**Tests:** `correctness/blob-correctness.test.ts › mints a link that fetches the bytes without a credential`, `compliance/blob-reach.test.ts › keeps a minted link working after the key that minted it is revoked`.

### `blobs/link-range`

When a credential that may read a blob sends `GET /blobs/{hash}/url`, the server MUST answer a `url` that serves a `Range: bytes=<first>-<last>` inside the blob as `206` with exactly those bytes.

**Tests:** `correctness/blob-correctness.test.ts › mints a link that fetches the bytes without a credential`, `compliance/blob-served.test.ts › applies the range rules to an instance link`.

### `blobs/link-ttl`

When a credential that may read a blob sends `GET /blobs/{hash}/url` with a `ttl_seconds` that is a whole number of seconds from 1 through 604800, the server MUST answer `ttl_seconds` as that number.

**Tests:** `correctness/blob-correctness.test.ts › gives a link an hour when no ttl_seconds is asked for, takes every whole number of seconds up to the cap and refuses any other`, `› mints a link that fetches the bytes without a credential`.

### `blobs/link-ttl-default`

When a credential that may read a blob sends `GET /blobs/{hash}/url` with no `ttl_seconds`, the server MUST answer `ttl_seconds` as 3600.

**Tests:** `correctness/blob-correctness.test.ts › gives a link an hour when no ttl_seconds is asked for, takes every whole number of seconds up to the cap and refuses any other`.

### `blobs/link-ttl-cap`

When a credential that may read a blob sends `GET /blobs/{hash}/url` with a `ttl_seconds` above 604800, the server MUST answer `ttl_seconds` as 604800, the seven days that cap a lifetime, rather than the lifetime asked for.

**Tests:** `correctness/blob-correctness.test.ts › caps a link's lifetime at seven days`, `› gives a link an hour when no ttl_seconds is asked for, takes every whole number of seconds up to the cap and refuses any other`.

### `blobs/link-ttl-invalid`

If a credential that may read a blob sends `GET /blobs/{hash}/url` with a `ttl_seconds` that is not a whole number of at least 1, then the server MUST answer `400 validation_error`.

**Tests:** `correctness/blob-correctness.test.ts › gives a link an hour when no ttl_seconds is asked for, takes every whole number of seconds up to the cap and refuses any other`.

### `blobs/link-expired`

If a link is fetched after its lifetime has run out, then the server MUST answer a status outside 2xx and none of the blob's bytes, whichever signer signed the link.

**Reason:** a link as minted fetched the bytes while it lived. The status is the signer's own, so a caller reading the status alone learns which signer refused it, not which fault the link had.

**Tests:** `correctness/blob-correctness.test.ts › refuses a link that has expired or was altered`, `compliance/blob-s3-clock.test.ts › expires store-signed links on real time with a boot offset and later clock moves`.

### `blobs/link-altered`

If a link is fetched with its signature altered, then the server MUST answer a status outside 2xx and none of the blob's bytes, whichever signer signed the link.

**Tests:** `correctness/blob-correctness.test.ts › refuses a link that has expired or was altered`.

### `blobs/link-instance-altered`

Where the instance serves a link, if the link is fetched with its signature altered, then the server MUST answer `401 unauthorized`, on `GET` and on `HEAD`.

**Tests:** `compliance/blob-served.test.ts › refuses an instance link whose signature was altered with 401`.

### `blobs/link-instance-expired`

Where the instance serves a link, if the link is fetched after its lifetime has run out, then the server MUST answer `401 unauthorized`, on `GET` and on `HEAD`.

**Tests:** `compliance/blob-served.test.ts › refuses an instance link after its one second lifetime with 401`.

### `blobs/link-store-altered`

Where an object store holds a blob, the server MUST give a link that the store answers `403` when its signature is altered.

**Tests:** `compliance/blob-rules.test.ts › answers a dead store link with the store's own status, not the instance's`.

### `blobs/link-instance-lifetime`

Where the instance serves a link, the server MUST keep it working for at least its `ttl_seconds` seconds, except at the cap.

**Reason:** a signer counts a lifetime in whole seconds, so a store's own link, counted from the second it was signed in, may stop up to a second sooner.

**Tests:** `compliance/blob-link-clock.test.ts › works until its ttl_seconds seconds have passed on the server's clock, and not after`.

### `blobs/link-cap-from-answer`

The server MUST NOT give a link that works for more than seven days from the answer that gave it.

**Tests:** `compliance/blob-link-clock.test.ts › is seven days from the answer that gave it, whatever lifetime was asked for`.

### `blobs/link-outlives-key`

When the key that minted a link is revoked, the server MUST go on serving the bytes at the link for the rest of its lifetime.

**Reason:** a link is checked when it is minted, not when it is fetched.

**Tests:** `compliance/blob-reach.test.ts › keeps a minted link working after the key that minted it is revoked`.

### `blobs/link-outlives-narrowing`

When the key that minted a link is narrowed until it no longer reaches the blob, the server MUST go on serving the bytes at the link for the rest of its lifetime.

**Tests:** `compliance/blob-reach.test.ts › keeps a minted link working after its key is narrowed and after the items that referenced the bytes are gone`.

### `blobs/link-outlives-references`

When the items that referenced a blob are purged, the server MUST go on serving the bytes at a link minted before, for the rest of its lifetime, until the orphan sweep purges the blob.

**Tests:** `compliance/blob-reach.test.ts › keeps a minted link working after its key is narrowed and after the items that referenced the bytes are gone`.

### `blobs/link-purged-blob`

When a link the instance serves is fetched after the orphan sweep has purged its blob, the server MUST answer `404 blob_not_found`.

**Tests:** `compliance/blob-rules.test.ts › answers a link to a blob the sweep has purged as an unknown blob`.

## Who may read a blob

A reference is a digest anywhere in a string, as `stores/reference-digest-anywhere` counts one. Whether a reference lends its read is set when a write names the digest, under "How a write gives a reference its standing".

### `blobs/read-no-type`

If a working key or an app's access token lacking `blobs.manage` whose type map reaches no type sends `GET /blobs/{hash}`, `HEAD /blobs/{hash}`, `GET /blobs/{hash}/url` or `GET /blobs/{hash}/copies`, then the server MUST answer `403 type_not_permitted`, whether the hash names a held blob or an unknown one, or is malformed.

**Reason:** a credential that reaches no type is not one with nothing to see (`keys-and-oauth/permissions-no-content`), and the refusal comes before the hash is looked at. A `HEAD` answer has no body, so only its status shows.

**Tests:** `compliance/blob-reach.test.ts › refuses every blob door to a key whose type map reaches no type, and stores nothing it sends`, `› refuses a key reaching no type the code on every blob door and the status on HEAD, for an unknown and a malformed hash alike`, `compliance/blob-reach-app.test.ts › is refused every blob door as a key reaching no type is`.

### `blobs/read-blobs-manage-or-local`

When a caller authorized by `blobs.manage` or local authority sends `GET /blobs/{hash}`, `HEAD /blobs/{hash}`, `GET /blobs/{hash}/url` or `GET /blobs/{hash}/copies`, the server MUST serve every blob it holds, referenced or not, without requiring a type map.

**Tests:** `compliance/blob-reach.test.ts › serves the management key every blob and takes its uploads`, `› serves the management key the blob doors although it holds no type map`, `compliance/management-grants.test.ts › blobs.manage grants unreferenced bytes to keys and apps while preserving copy and restore boundaries`.

### `blobs/read-unregistered-map`

If a working key or an app's access token lacking `blobs.manage` whose type map names only a type nothing registers sends a blob read for a blob that no item it may read references, then the server MUST answer `404 blob_not_found`, as it does any credential that may not read the blob.

**Reason:** a pattern is a pattern whether or not a type matches it, so the key reaches a type and is not refused under `blobs/read-no-type`.

**Tests:** `compliance/blob-reach.test.ts › answers a key whose type map names only an unregistered type as it answers an unknown blob, and refuses it the upload`, `compliance/blob-reach-app.test.ts › answers a blob as unknown to an app whose scopes reach no registered type`.

### `blobs/read-unreferenced`

While no item references a blob, the server MUST answer `404 blob_not_found` to every working key and app's access token lacking `blobs.manage` that reads it on `GET /blobs/{hash}`, `HEAD /blobs/{hash}`, `GET /blobs/{hash}/url` and `GET /blobs/{hash}/copies`, the credential that uploaded it included.

**Reason:** an upload's answer carries the hash, the type and the size, and the uploader holds the bytes already, so the blob is read only once an item that lends names it.

**Tests:** `compliance/blob-reach.test.ts › answers a blob nothing references as an unknown one, to the key that uploaded it too`, `compliance/blob-reach-app.test.ts › answers a blob nothing references as an unknown one to the app that uploaded it`.

### `blobs/read-unreadable`

If a working key or an access token lacking `blobs.manage` reads a blob that only items it may not read reference, then the server MUST answer `404 blob_not_found` with the message an unknown hash gets.

**Reason:** the answer says nothing of whether the instance holds the bytes, as an item the credential may not read answers as a missing one (`keys-and-oauth/unreadable-as-missing`). A credential that may upload can still learn whether the instance holds bytes it supplies itself, because the bytes are stored once for the instance and an upload is answered with the type recorded first (`blobs/upload-type-fixed`). It learns no bytes it did not send, and this is accepted as the cost of storing each file once.

**Tests:** `compliance/blob-reach.test.ts › answers a blob only an item of a type the key may not read references as an unknown one`, `compliance/blob-reach-app.test.ts › is held to its granted type scopes: it reads a note's blob, not a file's, and uploads nothing`.

### `blobs/lend-item`

While an item of a type a working key or an access token may read references a blob through a reference that lends, in any lifecycle state, the server MUST serve the blob to that credential on `GET /blobs/{hash}`, `HEAD /blobs/{hash}`, `GET /blobs/{hash}/url` and `GET /blobs/{hash}/copies`.

**Tests:** `compliance/blob-reach.test.ts › serves a blob to a key that may read an item referencing it, in any lifecycle state`, `› lends through a digest written by a key that could read the blob`, `compliance/blob-reach-app.test.ts › is held to its granted type scopes: it reads a note's blob, not a file's, and uploads nothing`.

### `blobs/lend-earlier-version`

While only an earlier version of an item references a blob, the server MUST answer a working key or an app's access token lacking `blobs.manage` `404 blob_not_found` on `GET /blobs/{hash}`, `HEAD /blobs/{hash}`, `GET /blobs/{hash}/url` and `GET /blobs/{hash}/copies`.

**Reason:** the `blob-orphans` housekeeping job keeps such a blob (`stores/orphan-keeps-versions`), so only the read is withheld.

**Tests:** `compliance/blob-reach.test.ts › does not serve a blob through an earlier version`, `compliance/blob-reach-app.test.ts › is not served a blob only an earlier version of an item names`.

### `blobs/lend-withdrawn`

When an item stops naming a digest, because an item, an edge or an extension namespace was rewritten without it, the edge or the namespace was deleted, or the item was purged with its edges and namespaces, the server MUST stop serving the blob to a credential that read it only through that item.

**Tests:** `compliance/blob-reach.test.ts › does not serve a blob through an earlier version`, `› serves a blob named only in an edge's properties to a key that reads the edge, and to no other`, `› serves a blob named only in an extension to a key that reads the namespace, and to no other`, `› serves a blob an edge names through a from item in the bin, and stops once the from item is purged`, `› serves a blob an extension names through an item in the bin, and stops once the item is purged`.

### `blobs/lend-edge`

While a working key or an app's access token may read an edge's type by its edge map and may read the type of the edge's from item, in any lifecycle state, the server MUST serve it each blob the edge's properties reference through a reference that lends, on `GET /blobs/{hash}`, `HEAD /blobs/{hash}`, `GET /blobs/{hash}/url` and `GET /blobs/{hash}/copies`.

**Reason:** otherwise no working credential can read a blob named only in an edge's properties, and a working key's export archive would leave its bytes out. The to item's type is not asked.

**Tests:** `compliance/blob-reach.test.ts › serves a blob named only in an edge's properties to a key that reads the edge, and to no other`, `compliance/blob-reach-app.test.ts › serves a blob named only in an edge's properties to an app that reads the edge, and to no other`.

### `blobs/lend-edge-unread`

If a working key or an app's access token lacking `blobs.manage` may not read an edge's type by its edge map, or may not read the type of the edge's from item, then the server MUST answer `404 blob_not_found` for a blob that only that edge references.

**Tests:** `compliance/blob-reach.test.ts › serves a blob named only in an edge's properties to a key that reads the edge, and to no other`, `compliance/blob-reach-app.test.ts › serves a blob named only in an edge's properties to an app that reads the edge, and to no other`, `› does not serve a blob named only in an edge's properties to an app that holds no edge scope`.

### `blobs/lend-edge-bin`

While the from item of an edge is in the bin, the server MUST go on serving a working key that may read the edge the blobs its properties reference through a reference that lends.

**Tests:** `compliance/blob-reach.test.ts › serves a blob an edge names through a from item in the bin, and stops once the from item is purged`.

### `blobs/lend-extension`

While a working key or an app's access token may read an extension namespace by its extension map and may read the type of the item it sits on, in any lifecycle state, the server MUST serve it each blob the namespace references through a reference that lends, on `GET /blobs/{hash}`, `HEAD /blobs/{hash}`, `GET /blobs/{hash}/url` and `GET /blobs/{hash}/copies`.

**Reason:** otherwise no working credential can read a blob named only in an extension, and a working key's export archive would leave its bytes out.

**Tests:** `compliance/blob-reach.test.ts › serves a blob named only in an extension to a key that reads the namespace, and to no other`, `› serves a blob an extension names through an item in the bin, and stops once the item is purged`, `compliance/blob-reach-app.test.ts › serves a blob named only in an extension to an app that reads the namespace and the item, and to no other`.

### `blobs/lend-extension-unread`

If a working key or an app's access token lacking `blobs.manage` may not read an extension namespace by its extension map, or may not read the type of the item it sits on, then the server MUST answer `404 blob_not_found` for a blob that only that namespace references.

**Reason:** a key's label names no namespace, and an app reaches one only through a scope that names it or every namespace (`keys-and-oauth/extension-map-only` and `keys-and-oauth/extension-scope`).

**Tests:** `compliance/blob-reach.test.ts › serves a blob named only in an extension to a key that reads the namespace, and to no other`, `› does not serve a blob an extension names to a key whose label is the namespace and whose extension map does not reach it`, `compliance/blob-reach-app.test.ts › is not served a blob named only in an extension without a scope for the namespace`, `› serves a blob named only in an extension to an app that reads the namespace and the item, and to no other`.

### `blobs/lend-copy-edges`

When a stale write that keeps both copies of an item copies the item's edges, the server MUST give each digest in a copied edge's properties the standing it had on the edge copied.

**Reason:** the copy is written for no credential, so without this every digest that lent on the edge would stop lending on its copy, and a digest that did not would start.

**Tests:** `compliance/blob-reach.test.ts › gives each digest on a keep-both copy's edges the standing it had on the edge copied`.

## How a write gives a reference its standing

### `blobs/proof-item`

When a working key or an app's access token writes an item through `POST /items`, `POST /items/bulk`, `PATCH /items/{id}` as a plain update, a stale merge, a keep-both write or a retype, or `POST /items/bulk-actions` with `update_properties`, an upsert onto a natural key included, and the write names a digest the item did not name before and, for a write made against an earlier version, that version did not name, the server MUST make the reference lend if and only if the credential had uploaded the bytes or could read the blob as it wrote.

**Reason:** a credential that may write an item could otherwise read any blob whose hash it knows by naming it there, which is as good as downloading and uploading the bytes again.

**Tests:** `compliance/blob-reach.test.ts › lends a digest named by a new item only when its writer sent the bytes`, `› lends a digest named by an upsert onto a natural key only when its writer sent the bytes`, `› lends a digest named by a patch at the current version only when its writer sent the bytes`, `› lends a digest new to the base of a stale merge only when its writer sent the bytes`, `› lends a digest named by a keep-both write only when its writer sent the bytes`, `› lends a digest named by a retype only when its writer sent the bytes`, `› lends a digest named by a bulk create only when its writer sent the bytes`, `› lends a digest named by a bulk update only when its writer sent the bytes`, `› lends a digest named by a bulk action only when its writer sent the bytes`, `› lends no reach through a digest written by a key that never sent the bytes`, `› lends through a digest written by a key that could read the blob`, `compliance/blob-reach-app.test.ts › are credited to its app for its owner, so a digest it names after a refresh lends`.

### `blobs/proof-file-refused`

If a working key or an app's access token writes an item of `core.file`, or of a type that inherits from it, through `POST /items` or `PATCH /items/{id}` as a plain update, a stale merge, a keep-both write or a retype, an upsert onto a natural key included, and the write names as `blob_ref` a whole `sha256:` hash that the item did not name before and, for a write made against an earlier version, that version did not name, and the credential had neither uploaded the bytes nor could read the blob as it wrote, then the server MUST answer `404 blob_not_found`.

**Reason:** a file item stands for its bytes. Taken, the write would leave a file whose bytes no credential lacking `blobs.manage` may download, its writer and the bytes' uploader included, which its owner meets as a lost file, while the `201` told the writer that it worked. The way forward is to upload the bytes under the writing credential, which `blobs/upload-repeat` takes for bytes the instance already holds, and write again. A digest anywhere else in an item's properties, such as an embed in a note's body, is text: the write is taken and the digest lends nothing (`blobs/proof-item`).

**Tests:** `compliance/file-blob-proof.test.ts › is refused when another key uploaded the bytes, and taken once its writer uploads them too`, `› is refused once the uploader is revoked, while an item the uploader wrote keeps lending`, `› refuses a create`, `› refuses an upsert onto a natural key`, `› refuses a patch at the current version`, `› refuses a stale merge naming bytes its base lacked`, `› refuses a keep-both write`, `› refuses a retype into a file type`.

### `blobs/proof-file-refused-bulk`

If an entry of `POST /items/bulk`, or an item of `POST /items/bulk-actions` with `update_properties`, writes a file item's `blob_ref` as `blobs/proof-file-refused` describes, then the server MUST refuse that entry or item with `blob_not_found`.

**Tests:** `compliance/file-blob-proof.test.ts › refuses a bulk create's entry`, `› refuses a bulk update's entry`, `› refuses a bulk action's item`.

### `blobs/proof-file-refused-nothing`

When the server refuses a write under `blobs/proof-file-refused` or `blobs/proof-file-refused-bulk`, the server MUST NOT store the hash in any stored record, the item, a keep-both copy and a bulk entry's item included.

**Tests:** `compliance/file-blob-proof.test.ts › is refused when another key uploaded the bytes, and taken once its writer uploads them too`, `› answers bytes another key holds exactly as it answers a hash nothing holds`, `› refuses a create`, `› refuses a keep-both write`, `› refuses a bulk create's entry`, `› refuses a bulk action's item`.

### `blobs/proof-file-refused-as-unknown`

When the server refuses a write under `blobs/proof-file-refused`, the server MUST answer with the same body whether or not it holds the bytes the hash names.

**Reason:** a refusal that differed would tell a credential that may not read a blob whether the instance holds it, as `blobs/read-unreadable` keeps the reading doors from doing.

**Tests:** `compliance/file-blob-proof.test.ts › answers bytes another key holds exactly as it answers a hash nothing holds`.

### `blobs/proof-file-text`

When a working key or an app's access token writes a file item whose properties name, anywhere but `blob_ref`, a digest the credential had neither uploaded nor could read, the server MUST take the write as `blobs/proof-item` describes.

**Tests:** `compliance/file-blob-proof.test.ts › takes a hash in any other property, which lends nothing to a key that only knows it`.

### `blobs/proof-file-stale-base`

When a write made against an earlier version of a file item carries the `blob_ref` that version named, and the item names other bytes now, the server MUST NOT refuse the write under `blobs/proof-file-refused`, whoever makes it.

**Reason:** a client sends back the properties it read, and the digest its base held was put there by whoever wrote it, so it is not the writer's to prove (`blobs/proof-stale`).

**Tests:** `compliance/file-blob-proof.test.ts › takes a stale write from another key that carries back the blob_ref its base named`.

### `blobs/proof-folder`

When a working key or an app's access token writes a digest a folder's settings did not name before through `POST /folders` or `PATCH /folders/{id}`, the server MUST make the reference lend if and only if the credential had uploaded the bytes or could read the blob as it wrote.

**Reason:** folder settings are a `system.folder`'s properties and count like any other, but a key whose only write is `system.folder` cannot upload (`blobs/upload-needs-write`).

**Tests:** `compliance/blob-reach.test.ts › lends a digest named in a folder's settings only when its writer could read the blob`.

### `blobs/proof-edge`

When a working key or an app's access token writes an edge's properties through `POST /edges`, `POST /edges/bulk` or `PATCH /edges/{id}` and names a digest the edge did not name before, the server MUST make the reference lend if and only if the credential had uploaded the bytes or could read the blob as it wrote.

**Reason:** a credential that may write an edge could otherwise read any blob whose hash it knows by naming it there.

**Tests:** `compliance/blob-reach.test.ts › lends through an edge or an extension only a digest its writer proved`, `› lends a digest named by a bulk edge create only when its writer sent the bytes`, `› lends a digest named by a bulk edge update only when its writer sent the bytes`, `compliance/blob-reach-app.test.ts › lends through an edge only a digest the app proved`.

### `blobs/proof-extension`

When a working key or an app's access token writes an extension namespace through `PUT /items/{id}/extensions/{namespace}` and names a digest the namespace did not name before, the server MUST make the reference lend if and only if the credential had uploaded the bytes or could read the blob as it wrote.

**Tests:** `compliance/blob-reach.test.ts › lends through an edge or an extension only a digest its writer proved`, `compliance/blob-reach-app.test.ts › lends through an extension only a digest the app proved`.

### `blobs/proof-dead-stays`

While an item, an edge or an extension namespace keeps naming a digest that does not lend, the server MUST NOT make that reference lend by a later write, whoever makes it and whatever it holds.

**Reason:** a key that may read every blob would otherwise vouch for a hash someone else put there, by editing beside it or rewriting the whole item.

**Tests:** `compliance/blob-reach.test.ts › keeps a planted digest dead when a key holding every blob edits the note`, `› lends no reach through a digest written by a key that never sent the bytes`, `› lends through an edge or an extension only a digest its writer proved`, `› keeps a planted digest dead through an export, a purge and a restore`.

### `blobs/proof-lending-stays`

While an item, an edge or an extension namespace keeps naming a digest through a reference that lends, the server MUST keep that reference lending through every later write, whoever makes it.

**Reason:** a write that keeps a digest decides nothing about it, so no later write, one made for no credential included, withdraws what another proved.

**Tests:** `compliance/blob-reach.test.ts › keeps a lending digest lending through later writes by a key that never sent the bytes`, `› keeps a lending digest on an edge lending through later writes by a key that never sent the bytes`, `› keeps a lending digest in an extension lending through later writes by a key that never sent the bytes`, `compliance/enrichment-reach.test.ts › keeps a lending blob_ref lending after the sweep writes onto the file`.

### `blobs/proof-repair`

When an item that names a digest that does not lend is written without it, and a later write names it again with the proof, the server MUST make the reference lend.

**Reason:** this is the one repair for a reference that does not lend, a restored one included.

**Tests:** `compliance/blob-reach.test.ts › lends no reach through a digest written by a key that never sent the bytes`, `› lends through an edge or an extension only a digest its writer proved`, `› restores an item's reach only for the digests its archive line says lent`.

### `blobs/proof-stale`

When a write made against an earlier version names a digest that version already held, the server MUST NOT credit the writer's proof to that digest, whether the write lands on the item or in a keep-both copy.

**Reason:** a digest the base held was put there by whoever wrote it and may since have been removed, so sending it back is not sending it.

**Tests:** `compliance/blob-reach.test.ts › credits a stale write only for digests its base version lacked`.

### `blobs/proof-copy-as-stood`

When a stale write that keeps both copies of an item writes the copy, the server MUST give each digest the copy names that the item still names the standing it has on the item.

**Reason:** a digest the item holds was proved, or not, by whoever wrote it there, and copying it proves nothing. A digest the base version named that the item no longer names is held to `blobs/proof-stale`.

**Tests:** `compliance/blob-reach.test.ts › keeps each digest on a keep-both copy as it stood on the item`.

### `blobs/proof-retype-as-stood`

When an item is retyped through `PATCH /items/{id}` and the retype keeps a digest the item named before it, the server MUST keep that reference's standing.

**Tests:** `compliance/blob-reach.test.ts › keeps each digest on a retyped item as it stood before the retype`.

### `blobs/proof-sweep`

When the enrichment sweep writes onto a file item, the server MUST NOT make a digest the sweep writes lend.

**Reason:** a write made for no credential proves nothing.

**Tests:** `compliance/enrichment-reach.test.ts › keeps a digest the sweep wrote dead after a full key rewrites the file`.

## Order of refusals

### `blobs/read-order`

If a request to `GET /blobs/{hash}`, `HEAD /blobs/{hash}`, `GET /blobs/{hash}/url` or `GET /blobs/{hash}/copies` meets more than one refusal, then the server MUST answer the first in this order: no credential, or one it does not hold, `401 unauthorized`; a working key or an app's access token lacking `blobs.manage` whose type map reaches no type, `403 type_not_permitted`; a query key the operation does not declare, `400 validation_error`; on `GET /blobs/{hash}/url`, a `ttl_seconds` that is not a whole number of at least 1, `400 validation_error`; a malformed hash, `400 validation_error`; a blob the credential may not read, or an unknown one, `404 blob_not_found`.

**Reason:** a blob the credential may not read and an unknown one answer alike, so their order cannot be told.

**Tests:** `compliance/blob-order.test.ts › answers a missing credential before a stray query key`, `› refuses a key that reaches no type before a stray query key`, `› answers a stray query key before an unknown hash`, `› answers a stray query key before a malformed hash`, `› answers a stray query key before a malformed ttl`, `› answers a malformed ttl before an unknown hash`, `› answers a malformed ttl before a malformed hash`, `› answers a malformed ttl before a blob the key may not read`.

### `blobs/upload-order`

If a request to `POST /blobs` meets more than one refusal, then the server MUST answer the first in this order: no credential, or one it does not hold, `401 unauthorized`; a credential that may not upload, `403 type_not_permitted`; a query key the operation does not declare, `400 validation_error`; a `multipart/form-data` or empty body, `400 validation_error`.

**Tests:** `compliance/blob-order.test.ts › refuses an upload a key may not make before a stray query key`, `› answers a stray query key on an upload before the body it carries`, `compliance/blob-reach.test.ts › refuses a key that may not upload before it reads the body it sent`.

### `blobs/link-instance-order`

Where the instance serves a link, if a fetch of it meets more than one refusal, then the server MUST answer the first in this order: a query key the link does not declare, `400 validation_error`; a missing `expires` or `signature`, `400 missing_required_field`; a malformed hash, `400 validation_error`; a signature that does not verify or a lifetime that has run out, `401 unauthorized`; a blob the instance no longer holds, `404 blob_not_found`.

**Tests:** `compliance/blob-order.test.ts › answers a stray key on an instance link before a missing query value`, `› answers a missing query value on an instance link before a malformed hash`, `› answers a stray key on an instance link before a malformed hash`, `› answers a malformed hash on an instance link before its signature`, `› answers a stray key on an instance link before its signature`, `› answers an altered signature on an instance link before a blob the sweep has purged`.

## Export and restore

### `blobs/export-blobs-manage-no-map-refused`

If a key or app token with `blobs.manage` and no type map sends `GET /export`, then the server MUST answer `403 type_not_permitted`, whether it asks for `ndjson` or for the archive.

**Reason:** management permissions grant no content type reach.

**Tests:** `compliance/blob-reach.test.ts › refuses the management key an export and takes a working key's`.

### `blobs/export-carries-served`

When a working key sends `GET /export?format=archive`, the server MUST carry a blob's bytes in the archive, as `blobs/<hex>`, only where the blob reads would serve them to that key.

**Reason:** a digest in a reference that does not lend, in an edge or an extension namespace the key may not read, or only in an earlier version, carries no bytes unless another item the key reads lends it.

**Tests:** `compliance/blob-reach.test.ts › carries in an export archive only the bytes the blob doors would serve`, `› leaves out of an export archive a digest a property names without lending it, and one only an earlier version names`, `› leaves out of an export archive the bytes an edge or an extension lends to a key that may not read them`, `› carries the bytes an edge and an extension lend, and restores the same answers`.

### `blobs/export-manifest-served`

When a working key sends `GET /export?format=archive`, the server MUST name a blob in the archive's manifest only where the blob reads would serve it to that key.

**Tests:** `compliance/blob-reach.test.ts › carries in an export archive only the bytes the blob doors would serve`, `› leaves out of an export archive a digest a property names without lending it, and one only an earlier version names`.

### `blobs/export-download-name`

When a working key sends `GET /export?format=archive`, the server MUST answer as a download named `marfa-export-<date>.tar`, whatever blobs the archive carries.

**Reason:** the name is not a blob's hash, so a download of the archive is not taken for a download of a blob.

**Tests:** `compliance/blob-served.test.ts › sends an export archive as a download under its own name, whatever blobs it carries`.

### `blobs/export-line-lending`

When a working key sends `GET /export?format=archive`, the server MUST list on each item line, in `lending_blobs`, the digests in that item's properties that lend.

**Tests:** `compliance/blob-reach.test.ts › writes on each export line the digests that lend, and no namespace that lends none`.

### `blobs/export-line-extensions`

When a working key or an app's access token sends `GET /export?format=archive`, the server MUST list on each item line, in `lending_extensions`, each extension namespace of the line that holds a digest that lends, with those digests, and no namespace that lends none.

**Tests:** `compliance/blob-reach.test.ts › writes on each export line the digests that lend, and no namespace that lends none`, `compliance/blob-reach-app.test.ts › lists on an app's export line the digests that lend under the namespaces it reads`.

### `blobs/export-edge-line-lending`

When a working key sends `GET /export?format=archive`, the server MUST list on each edge line, in `lending_blobs`, the digests in that edge's properties that lend.

**Tests:** `compliance/blob-reach.test.ts › writes on each export line the digests that lend, and no namespace that lends none`.

### `blobs/restore-standing`

When a local caller, or an app's access token holding `blobs.manage`, sends `POST /restore`, the server MUST make each digest in a restored item, edge or extension lend exactly when its archive line lists it as lending.

**Reason:** every other digest the line names restores as one that does not lend, and `blobs/proof-repair` is how it is repaired.

**Tests:** `compliance/blob-reach.test.ts › restores an item's reach only for the digests its archive line says lent`, `› restores an edge's and an extension's reach only for the digests their archive lines say lent`, `› carries the bytes an edge and an extension lend, and restores the same answers`, `› keeps a planted digest dead through an export, a purge and a restore`, `compliance/restore-file-access.test.ts › stays as listed where nothing holds it, and lends for the local command and an app holding blobs.manage`.

### `blobs/restore-sent`

When an app's access token that does not hold `blobs.manage` sends `POST /restore`, the server MUST make a digest that an archive line lists as lending lend if and only if an entry of the archive carries its bytes, the app had uploaded the bytes or could read the blob before the restore, or `files.ndjson.gz` lists the blob and neither the instance nor its object store held it before the restore.

**Reason:** the app writes the archive, so what a line lists is held to the proof `blobs/proof-item` asks of a write, with the bytes the archive carries counting as sent. A listed blob that nothing held has no bytes to read, and stays lent for the day they are uploaded. The restore asks the object store only for the blobs that `files.ndjson.gz` lists, and one the store keeps archived counts as held.

**Tests:** `compliance/restore-file-access.test.ts › lends nothing where the instance holds it, the archive does not carry it and the app could not read it, and is counted once`, `› lends nothing where only an earlier version of an item names it, and nothing where no item does`, `› lends where the archive carries its bytes, the app had uploaded it or the app could read it`, `› stays as listed where nothing holds it, and lends for the local command and an app holding blobs.manage`, `› gives a file item no size where it does not lend, and the size where it does`, `› holds an edge and an extension to the same rule`, `› lends nothing for an app, listed among the archive's files or only on an item's line, nor once a later archive finds it`, `› lends nothing where the store keeps it archived, nor once the store gives it again`.

### `blobs/restore-sent-count`

When a restore answers, the server MUST answer in `blobs_not_lent` how many blobs `blobs/restore-sent` kept from lending that a restored item, edge or extension lists as lending, each counted once.

**Reason:** those items restore without a file their reader could open, and `blobs/proof-repair` is how each is repaired.

**Tests:** `compliance/restore-file-access.test.ts › lends nothing where the instance holds it, the archive does not carry it and the app could not read it, and is counted once`, `› lends nothing where only an earlier version of an item names it, and nothing where no item does`, `› lends where the archive carries its bytes, the app had uploaded it or the app could read it`, `› holds an edge and an extension to the same rule`, `› lends whatever the caller reads, where the same archive sent lends nothing`, `› is counted where an app restores its own archive onto a new instance, and lends from a backup`.

### `blobs/restore-backup`

When a caller the operation admits sends `POST /backups/{instance_id}/{name}/restore`, the server MUST make each digest in a restored item, edge or extension lend exactly when its line in the backup lists it as lending.

**Reason:** the server reads the backup from the destination its settings name and checks each part against the backup's manifest, so the caller chooses a backup and sends no list. A backup need not carry a file the instance or the destination holds, so an app would otherwise restore a note without its picture.

**Tests:** `compliance/restore-file-access.test.ts › lends whatever the caller reads, where the same archive sent lends nothing`, `› comes back over the same instance after a purge and onto a new one, for the command line's scopes and for an app that reads only notes`, `› is counted where an app restores its own archive onto a new instance, and lends from a backup`.

### `blobs/restore-unlisted`

When a caller the operation admits sends `POST /restore` with a line that lists no lending digests, or lists them as anything but a list, the server MUST make no digest of that line lend.

**Tests:** `compliance/blob-reach.test.ts › restores an item's reach only for the digests its archive line says lent`, `› restores an edge's and an extension's reach only for the digests their archive lines say lent`.

### `blobs/restore-reserve`

Where an instance keeps a reserve of free space, if a local caller sends `POST /restore` with a body that would leave less free on the volume that holds the disk store's folder than the reserve, then the server MUST answer `507 insufficient_storage`.

**Tests:** `compliance/disk-reserve.test.ts › refuses a restore 507 insufficient_storage, and writes no item, no type and no blob`, `› takes the same upload and the same restore once the instance holds no reserve`.

### `blobs/restore-reserve-inflated`

Where an instance keeps a reserve of free space, if an entry of the archive in a `POST /restore` takes the volume that holds the disk store's folder below the reserve as it is read, then the server MUST answer `507 insufficient_storage`.

**Reason:** a body need not say how long it is, and the volume can fill while it arrives, so the room is judged as each part is written as well as before the first.

**Tests:** `compliance/disk-space-faults.test.ts › is answered 507 insufficient_storage and writes no item and no blob when an entry would take the volume inside the reserve`, `› is taken once the volume has the room, which is the witness for the refusal above`.

### `blobs/restore-reserve-nothing-written`

When the server answers `POST /restore` with `507 insufficient_storage`, the server MUST NOT write any item, type registration or blob of the archive.

**Tests:** `compliance/disk-reserve.test.ts › refuses a restore 507 insufficient_storage, and writes no item, no type and no blob`, `› takes the same upload and the same restore once the instance holds no reserve`.

## The enrichment sweep

### `blobs/enrichment-lent-only`

Where enrichment is on, the server MUST NOT write `extracted_text`, `width`, `height` or `duration` onto a file item from bytes its own `blob_ref` names through a reference that does not lend.

**Reason:** a file naming a hash its writer never proved it holds would otherwise gain what the bytes say, which tells that writer what the blob holds.

**Tests:** `compliance/enrichment-reach.test.ts › extracts only from bytes the file's own reference lends`, `› reads the width, height and duration only of bytes the file's own reference lends`.

## A file's reading follows its bytes

A file item is an item of `core.file` or of a type that inherits from it. Its reading is the `extracted_text`, `width`, `height` and `duration` the enrichment sweep wrote from its bytes.

### `blobs/file-bytes-replaced`

When a write changes the `blob_ref` of a file item that holds one to a different value, the server MUST remove from the item the `extracted_text`, `width`, `height` and `duration` it holds and the write does not set, whichever door the write came through, including the conflicted copy of a write that keeps both copies of the `blob_ref` (`versions/auto-keep-both`).

**Reason:** the sweep fills only what an item lacks, so a value read from the old bytes would otherwise stay, and a search would match the words of a file the item no longer names.

**Tests:** `compliance/enrichment-new-bytes.test.ts › has the text of the new bytes after $name replaces the old`, `› has the size and length of the new bytes, not of the old`, `› has no text of the old bytes on the copy a write that keeps both makes`.

### `blobs/file-bytes-replaced-set`

When a write changes the `blob_ref` of a file item and names `extracted_text`, `width`, `height` or `duration`, including at the value the item already holds, the server MUST store the value the write names.

**Reason:** a writer that sets a value in the write that moves the bytes knows what the new bytes hold, and the sweep never overwrites it. A value the write sends back as the item holds it counts as set, so the write names it and the server keeps it.

**Tests:** `compliance/enrichment-new-bytes.test.ts › keeps a value the write that replaces the bytes sets`, `› keeps a value the write that replaces the bytes sends back as it holds it`.

### `blobs/file-bytes-same`

When a write to a file item leaves its `blob_ref` as it is, or sets it to the value it holds, the server MUST NOT remove the item's `extracted_text`, `width`, `height` or `duration`.

**Tests:** `compliance/enrichment-new-bytes.test.ts › keeps what was read when a write leaves the bytes as they are`.

## A file item's size

A file item is an item of `core.file` or of a type that inherits from it.

### `blobs/file-size-set`

When an item of `core.file`, or of a type that inherits from it, is created or updated through `POST /items`, `PATCH /items/{id}` in either properties mode, `POST /items/bulk`, `POST /items/bulk-actions` with `update_properties`, a retype into a file type, a stale write and the keep-both copy it makes, or `POST /restore`, and its `blob_ref` is a whole `sha256:` hash whose reference lends, the server MUST store `size_bytes` as the stored length of that blob in bytes, whatever size the write carried and none included.

**Reason:** an app lists files from the items it holds, offline included, and cannot ask the server about each blob to show how big it is. The server measured the bytes when they were uploaded, so every writer, a connector over HTTP included, gets the size with no code of its own, and no write can store a size that disagrees with the bytes. A lending reference means the writer uploaded the bytes or could read them, so the instance holds them whenever a size is set.

**Tests:** `compliance/file-size.test.ts › is set on a create that names none, and on one that names another`, `› follows an update that names other bytes, and survives one that clears it`, `› holds for every file type`, `› is set on a bulk upsert's create and on its update`, `› follows an update that replaces the properties, and is gone once they name no blob`, `› is set by a bulk action's property patch, whatever size the patch carried`, `› is set on a restore from an archive that carries another size, and none where the line lent nothing`, `› is set on a retype into a file type`, `› is set on a stale write and on the keep-both copy it makes`.

### `blobs/file-size-none`

When an item of `core.file`, or of a type that inherits from it, is created or updated and its `blob_ref` is not a whole `sha256:` hash whose reference lends, the server MUST store no `size_bytes`, whatever size the write carried.

**Reason:** a size set from the bytes would tell a writer that never proved it holds them that the instance does, and a size kept from the write would be a number nobody measured. A hash the instance does not hold lends nothing, and the size is read only from a whole hash, so a `blob_ref` written without its prefix gets none even where its reference lends the read.

**Tests:** `compliance/file-size.test.ts › carries none for bytes its writer never sent, where the writer that sent them is told`, `› carries none for bytes not yet uploaded, and has it once the digest is written again with them`, `› carries none for a reference that names no blob the instance could lend, on a create and an update`, `› carries none for bytes its writer never sent, whatever an update of the file says`, `› is set on a restore from an archive that carries another size, and none where the line lent nothing`, `› follows an update that replaces the properties, and is gone once they name no blob`.

### `blobs/file-size-repair`

When a file item whose `blob_ref` did not lend is written again with the digest and the writer's proof, the server MUST store `size_bytes` as the stored length of that blob.

**Tests:** `compliance/file-size.test.ts › carries none for bytes not yet uploaded, and has it once the digest is written again with them`.

### `blobs/file-size-wrong-shape`

If a write to a file item names `size_bytes` as anything but an integer or null, then the server MUST answer `400 invalid_properties`, on a create, on an update and on a stale write that meets no collision.

**Tests:** `compliance/file-size.test.ts › refuses a size of another shape on a create, an update and a stale write`.

### `blobs/file-size-stale-no-collision`

When a write made against an earlier version of a file item carries `size_bytes` as an integer or null, the server MUST NOT name a conflict on `size_bytes`.

**Reason:** the size is the server's to set, so a value the write sent is not the writer's edit. Counted as one, a write built from the writer's own fields would be refused whenever another writer had replaced the bytes since, though the writer changed nothing the other did.

**Tests:** `compliance/file-size.test.ts › does not collide on a size it carries as a whole number or null, and merges the rest`.

### `blobs/file-size-stale-replace`

When a write made against an earlier version of a file item replaces the properties and leaves out `size_bytes`, the server MUST NOT count it as a cleared property.

**Tests:** `compliance/file-size.test.ts › does not count a size it leaves out of a whole replacement as a cleared property`.

### `blobs/file-size-stale-merges`

When a write made against an earlier version of a file item carries `size_bytes` as an integer or null, the server MUST merge the rest of the write as it would without the size.

**Tests:** `compliance/file-size.test.ts › does not collide on a size it carries as a whole number or null, and merges the rest`, `› does not count a size it leaves out of a whole replacement as a cleared property`.
