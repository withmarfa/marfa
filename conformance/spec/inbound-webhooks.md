# Inbound webhooks

An inbound endpoint is an address a sender such as GitHub posts to without a credential: the address is the credential. The server stores a delivery it accepts and answers at once. It holds no sender's secret of its own. Where the plugin that owns the endpoint's source declares an inbound check and the owner has stored its secret for that connector, the server verifies the delivery with that secret, and refuses one that does not verify, before it stores the delivery or declines it. While that secret is stored but does not read, the server holds each delivery: it keeps it but does not offer it to the connector until the secret reads again and the server checks it. The connector reads each delivery the server stored, checks it, and marks it handled.

The webhooks the instance sends are outbound ones, `events.md`'s. The error envelope and the codes are `errors.md`'s, and the settings named here are `instance.md`'s.

## Endpoints

An endpoint belongs to one source. The source's current registration exposes its endpoints and retained deliveries. A source holds at most ten live endpoints. A retired endpoint stays listed.

### `inbound-webhooks/endpoint-created`

When the connector's own key or a caller authorized by `connectors.manage` or local authority sends `POST /connectors/{id}/endpoints`, the server MUST answer `201` with the endpoint's `id`, `connector_id`, `label`, `duplicate_header`, `path`, `created_at` and `retired_at`.

**Tests:** `compliance/inbound-webhooks.test.ts › makes an endpoint for the connector's own key and the manager, answering its address once`.

### `inbound-webhooks/endpoint-live`

When the server answers a new endpoint, the server MUST give its `retired_at` as `null`.

**Tests:** `compliance/inbound-webhooks.test.ts › makes an endpoint for the connector's own key and the manager, answering its address once`.

### `inbound-webhooks/endpoint-path-form`

When the server answers a new endpoint, the server MUST give its `path` as `/inbound/` and 43 characters of base64url.

**Tests:** `compliance/inbound-webhooks.test.ts › makes an endpoint for the connector's own key and the manager, answering its address once`.

### `inbound-webhooks/endpoint-path-redacted`

When the server answers an endpoint, other than in the answer to the `POST /connectors/{id}/endpoints` that made it, the server MUST give its `path` as `/inbound/****` and its last four characters.

**Reason:** the address is the credential.

**Tests:** `compliance/inbound-webhooks.test.ts › makes an endpoint for the connector's own key and the manager, answering its address once`, `› retires an endpoint, after which its address is not served`.

### `inbound-webhooks/endpoint-header-lowercased`

When `POST /connectors/{id}/endpoints` names a `duplicate_header`, the server MUST answer it lowercased.

**Tests:** `compliance/inbound-webhooks.test.ts › makes an endpoint for the connector's own key and the manager, answering its address once`.

### `inbound-webhooks/endpoint-label-bounds`

If `POST /connectors/{id}/endpoints` names a `label` outside 1 to 200 characters, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses another key, an unknown registration and a header that is no header name`.

### `inbound-webhooks/endpoint-header-name`

If `POST /connectors/{id}/endpoints` names a `duplicate_header` that is not an HTTP header name of 1 to 100 characters, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses another key, an unknown registration and a header that is no header name`.

### `inbound-webhooks/endpoint-other-refused`

If a key or app token that is not the connector's own and lacks `connectors.manage` sends `POST /connectors/{id}/endpoints`, `GET /connectors/{id}/endpoints` or `DELETE /connectors/{id}/endpoints/{endpoint_id}`, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses another key, an unknown registration and a header that is no header name`.

### `inbound-webhooks/owner-session-ignored`

If a request to an operation under `/connectors/{id}/endpoints` or `/connectors/{id}/deliveries` presents an owner's browser session cookie and no other credential, then the server MUST answer `401 unauthorized` and leave the registration's endpoints and deliveries as they were.

**Reason:** the owner acts on connectors through the private control socket, so a cookie, which a web page can send without the owner's knowing which door it reaches, is ignored on every inbound door this chapter states, as `connectors/owner-session-ignored` says of the connector doors.

**Tests:** `compliance/connectors.test.ts › answers an owner session cookie 401 on every connector door, where the private socket keeps the owner's reach`.

### `inbound-webhooks/endpoint-unknown-registration`

If `POST /connectors/{id}/endpoints`, `GET /connectors/{id}/endpoints` or `DELETE /connectors/{id}/endpoints/{endpoint_id}` names an id no registration carries, then the server MUST answer `404 connector_not_found`.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses another key, an unknown registration and a header that is no header name`, `compliance/connector-check-order.test.ts › answers a registration that is not there 404 before the key's 403, on every door the key reaches`.

### `inbound-webhooks/endpoint-list`

When the connector's own key or a caller authorized by `connectors.manage` or local authority sends `GET /connectors/{id}/endpoints`, the server MUST list every endpoint of the registration, the retired ones included.

**Tests:** `compliance/inbound-webhooks.test.ts › makes an endpoint for the connector's own key and the manager, answering its address once`, `› retires an endpoint, after which its address is not served`.

### `inbound-webhooks/endpoint-list-newest-first`

When the server lists endpoints, the server MUST list the newest endpoint first.

**Tests:** `compliance/inbound-webhooks.test.ts › makes an endpoint for the connector's own key and the manager, answering its address once`.

### `inbound-webhooks/endpoint-list-whole`

When the connector's own key or a caller authorized by `connectors.manage` or local authority sends `GET /connectors/{id}/endpoints`, the server MUST answer the whole list with `next_cursor` `null`.

**Reason:** the operation takes no `limit` and no `cursor`.

**Tests:** `compliance/envelope.test.ts › answers a null cursor from every door that takes none`.

### `inbound-webhooks/endpoint-limit`

If a registration holds ten live endpoints and the server would otherwise take a `POST /connectors/{id}/endpoints` for another, then the server MUST answer `409 conflict`.

**Tests:** `compliance/inbound-webhooks.test.ts › holds a registration to ten live endpoints, and a retired one frees a place`.

### `inbound-webhooks/order-body-before-endpoint-limit`

If the connector's own key or a caller authorized by `connectors.manage` or local authority sends `POST /connectors/{id}/endpoints` with a body the operation refuses `400` to a registration that holds ten live endpoints, then the server MUST answer the `400` and not `409 conflict`.

**Tests:** `compliance/connector-check-order.test.ts › answers a body the door refuses 400 before the limit of ten live endpoints' 409`.

### `inbound-webhooks/endpoint-limit-frees`

When an endpoint of a registration that holds ten live endpoints is retired, the server MUST take `POST /connectors/{id}/endpoints` for another.

**Tests:** `compliance/inbound-webhooks.test.ts › holds a registration to ten live endpoints, and a retired one frees a place`.

### `inbound-webhooks/endpoint-limit-concurrent`

When twenty requests to `POST /connectors/{id}/endpoints` arrive at once for a registration that holds none, the server MUST answer ten `201` and ten `409 conflict`.

**Tests:** `compliance/connector-races.test.ts › makes ten live endpoints and refuses the rest when twenty are asked for at once`.

### `inbound-webhooks/endpoint-key-dead`

If the key of a registration is revoked or past its `expires_at` when a caller authorized by `connectors.manage` or local authority sends `POST /connectors/{id}/endpoints`, then the server MUST answer `409 conflict` with `details.key_id` naming the key, and make no endpoint.

**Reason:** an address answers `404` while its source has no live key (`inbound-webhooks/address-key-revoked`), so a `201` on a registration whose key is already dead would hand out an address that does not work until another key holds the source.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses an endpoint on a registration whose key is revoked or has expired, naming the key, and makes none`.

### `inbound-webhooks/endpoint-retire`

When the connector's own key or a caller authorized by `connectors.manage` or local authority sends `DELETE /connectors/{id}/endpoints/{endpoint_id}` for an endpoint the registration holds, the server MUST answer `200` with the endpoint and its `retired_at` set.

**Tests:** `compliance/inbound-webhooks.test.ts › retires an endpoint, after which its address is not served`.

### `inbound-webhooks/endpoint-retire-listed`

When the server retires an endpoint, the server MUST keep it in the list of the registration's endpoints.

**Tests:** `compliance/inbound-webhooks.test.ts › retires an endpoint, after which its address is not served`.

### `inbound-webhooks/endpoint-retire-again`

When `DELETE /connectors/{id}/endpoints/{endpoint_id}` names an endpoint that is retired already, the server MUST answer `200` with the `retired_at` it already had.

**Tests:** `compliance/inbound-webhooks.test.ts › retires an endpoint, after which its address is not served`.

### `inbound-webhooks/endpoint-retire-unknown`

If the connector's own key or a caller authorized by `connectors.manage` or local authority sends `DELETE /connectors/{id}/endpoints/{endpoint_id}` naming an endpoint the registration does not hold, another registration's endpoint included, then the server MUST answer `404 endpoint_not_found`.

**Tests:** `compliance/inbound-webhooks.test.ts › retires an endpoint, after which its address is not served`, `compliance/connector-codes.test.ts › answers another connector's delivery, endpoint and registration with the code of each, and marks and retires nothing`.

### `inbound-webhooks/endpoint-retire-other-keeps`

If the server refuses `DELETE /connectors/{id}/endpoints/{endpoint_id}` for an endpoint of another registration, then the server MUST NOT retire that endpoint.

**Tests:** `compliance/connector-codes.test.ts › answers another connector's delivery, endpoint and registration with the code of each, and marks and retires nothing`.

### `inbound-webhooks/endpoint-retire-keeps-deliveries`

When the server retires an endpoint, the server MUST keep the deliveries it stored readable to the registration's key.

**Tests:** `compliance/inbound-webhooks.test.ts › retires an endpoint, after which its address is not served`.

### `inbound-webhooks/endpoint-audit-create`

When the server creates an endpoint, the server MUST record an `inbound_endpoint.create` audit entry against the endpoint's id.

**Tests:** `compliance/inbound-webhooks.test.ts › audits a creation and a retirement once each, and neither a receipt nor a handled mark`.

### `inbound-webhooks/endpoint-audit-retire`

When the server retires an endpoint, the server MUST record an `inbound_endpoint.retire` audit entry against the endpoint's id.

**Tests:** `compliance/inbound-webhooks.test.ts › audits a creation and a retirement once each, and neither a receipt nor a handled mark`.

### `inbound-webhooks/endpoint-audit-retire-again`

When `DELETE /connectors/{id}/endpoints/{endpoint_id}` names an endpoint that is retired already, the server MUST NOT record an audit entry for it.

**Tests:** `compliance/inbound-webhooks.test.ts › audits a creation and a retirement once each, and neither a receipt nor a handled mark`.

### `inbound-webhooks/endpoints-go-with-it`

When the current registration for a source is removed, the server MUST answer a request to the address of each of that source's endpoints with `404`.

**Reason:** removing the current registration leaves no live endpoint at the address, as `inbound-webhooks/address-unknown` says.

**Tests:** `compliance/inbound-webhooks.test.ts › goes with its registration, and its deliveries with it`.

### `inbound-webhooks/deliveries-go-with-it`

When the current registration for a source is removed and its key registers again, the server MUST list none of that source's removed deliveries under the new registration.

**Tests:** `compliance/inbound-webhooks.test.ts › lists none of a removed registration's deliveries under the next one its key makes`.

### `inbound-webhooks/receipt-accepted`

When the server stores a delivery for a request posted to the address of a live endpoint, whether or not the request carries a credential, the server MUST answer `202` with `id`, the id of the delivery it stored.

**Reason:** the answer names the delivery the connector reads.

**Tests:** `compliance/inbound-webhooks.test.ts › stores the body byte for byte, the headers as they arrived and the query as sent`, `› stores a signed delivery whose signature verifies over the stored bytes`, `› reads no key on a receipt, never stamping one used, and stores the header like any other`, `› announces nothing on the event stream`, `compliance/inbound-receipt.test.ts › stores a delivery while the successor key is minted and not yet registered, and that registration lists it once`.

### `inbound-webhooks/receipt-declined`

When a verified delivery carries its event header once, that one value is one the plugin's inbound declaration names for kinds that are all off, and the event is not one the declaration stores while any kind is on, the server MUST answer `202` with no `id`.

**Tests:** `compliance/inbound-receipt.test.ts › declines a verified delivery whose event only a kind that is off reads, and leaves the backlog and the retained count unchanged`.

### `inbound-webhooks/unread-declined`

When a verified delivery carries its event header once and that one value is one the plugin's inbound declaration lists in `unread`, the server MUST answer `202` with no `id`, whatever kinds are on.

**Reason:** the plugin says no kind reads the event, so storing it would only spend the connector's backlog and retained limits.

**Tests:** `compliance/inbound-receipt.test.ts › declines a verified delivery whose event no kind reads whether its kinds are on or off, and stores the next once a newer version has a kind read it`.

### `inbound-webhooks/declined-not-stored`

When the server declines a delivery, the server MUST NOT store it.

**Tests:** `compliance/inbound-receipt.test.ts › declines a verified delivery whose event only a kind that is off reads, and leaves the backlog and the retained count unchanged`, `› stores a delivery whose kind is turned on while the request is held, and declines one whose kind is turned off while it is held`, `› declines a delivery whose event only a kind that is off reads, or that no kind reads, while the signing secret does not read, and holds one whose kind is on`, `› declines a verified delivery whose event no kind reads whether its kinds are on or off, and stores the next once a newer version has a kind read it`.

### `inbound-webhooks/declined-not-counted`

When the server declines a delivery, the server MUST leave that registration's backlog count, backlog bytes, retained count and retained bytes unchanged.

**Tests:** `compliance/inbound-receipt.test.ts › declines a verified delivery whose event only a kind that is off reads, and leaves the backlog and the retained count unchanged`, `› counts no byte of a declined delivery toward the retained bytes`, `› declines a verified delivery whose event no kind reads whether its kinds are on or off, and stores the next once a newer version has a kind read it`.

### `inbound-webhooks/undeclared-event-stored`

When a verified delivery's event header value is not one the plugin's inbound declaration lists in `events`, `when_any_kind` or `unread`, the server MUST store the delivery.

**Reason:** a missing line in the declaration is not a silent loss: the owner finds the delivery in the list.

**Tests:** `compliance/inbound-receipt.test.ts › stores a verified delivery whose event the declaration does not name while the kind that would read it is on`, `› stores a verified delivery whose event header value is not a declared event`.

### `inbound-webhooks/absent-event-stored`

When a verified delivery carries no header the plugin's inbound declaration names as its event header, the server MUST store the delivery.

**Tests:** `compliance/inbound-receipt.test.ts › stores a verified delivery that carries no event header`.

### `inbound-webhooks/signature-invalid`

If a plugin's connector declares an inbound signature check, the owner has stored a secret for it that the server reads, and no value of the delivery's signature header verifies against that secret, then the server MUST answer `400 signature_invalid`.

**Reason:** `unauthorized` is a Marfa credential, and this check is the sender's signature.

**Tests:** `compliance/inbound-receipt.test.ts › answers signature_invalid for a missing signature, a wrong signature and trailing junk, and stores nothing`, `› stores a delivery whose signature header arrives twice when either value verifies, and refuses one when neither does`.

### `inbound-webhooks/signature-any-value`

When a delivery carries its signature header more than once and any one of the values verifies against the secret, the server MUST NOT answer `400 signature_invalid`.

**Reason:** a proxy or a sender can repeat a header, and refusing a delivery whose signature verifies would lose it.

**Tests:** `compliance/inbound-receipt.test.ts › stores a delivery whose signature header arrives twice when either value verifies, and refuses one when neither does`.

### `inbound-webhooks/secret-unset-stores`

Where a plugin's connector declares an inbound signature check and the owner has stored no secret for it, the server MUST store a delivery posted to the connector's endpoint, whatever its signature and its event.

**Reason:** without a secret the server cannot tell a sender's delivery from another, so it keeps every delivery as it does for a plugin that declares no check, and the connector checks each.

**Tests:** `compliance/inbound-receipt.test.ts › stores every delivery and declines none while the signing secret is unset`.

### `inbound-webhooks/secret-unreadable-held`

Where a plugin's connector declares an inbound signature check and the secret the owner stored for it does not read, the server MUST store a delivery posted to the connector's endpoint that `inbound-webhooks/held-declined` does not decline with `signature` `held`, whatever its signature.

**Reason:** a secret that does not read is a fault of the instance, not of the sender. A sender does not retry a delivery that was refused, so refusing it would lose it, and offering it to the connector would trust a body nobody checked.

**Tests:** `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`, `compliance/inbound-receipt.test.ts › declines a delivery whose event only a kind that is off reads, or that no kind reads, while the signing secret does not read, and holds one whose kind is on`.

### `inbound-webhooks/held-declined`

While a plugin's connector declares an inbound signature check and the secret the owner stored for it does not read, when a delivery carries its event header once and `inbound-webhooks/receipt-declined` or `inbound-webhooks/unread-declined` would decline it were it verified, the server MUST answer `202` with no `id`.

**Reason:** a decline depends only on the request's own headers, so it loses nothing a verified delivery would keep. Holding such deliveries would spend the connector's backlog and retained limits, and a full limit refuses deliveries a kind that is on reads.

**Tests:** `compliance/inbound-receipt.test.ts › declines a delivery whose event only a kind that is off reads, or that no kind reads, while the signing secret does not read, and holds one whose kind is on`.

### `inbound-webhooks/secret-unreadable-logged`

When the server holds a delivery because the signing secret of its connector does not read, the server MUST write a line at level `error` to its log that names the plugin and the setting.

**Tests:** `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`.

### `inbound-webhooks/held-not-pending`

While a delivery's `signature` is `held`, the server MUST leave it out of the answer to `GET /connectors/{id}/deliveries` that names `state=pending` or no `state`.

**Reason:** the connector reads the pending deliveries as the ones to act on.

**Tests:** `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`.

### `inbound-webhooks/held-listed`

While a delivery's `signature` is `held`, the server MUST list it for `GET /connectors/{id}/deliveries` that names `state=any`, with `handled_at` and `outcome` `null`.

**Reason:** a held delivery is unhandled, so it counts toward the backlog and the retained limits and ages by the retention of unhandled deliveries like any other.

**Tests:** `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`.

### `inbound-webhooks/held-body-refused`

If the connector's own key sends `GET /connectors/{id}/deliveries/{delivery_id}/body` naming a delivery whose `signature` is `held`, then the server MUST answer `409 conflict`.

**Tests:** `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`.

### `inbound-webhooks/held-mark-refused`

If `POST /connectors/{id}/deliveries/handled` names a delivery whose `signature` is `held`, then the server MUST answer `409 conflict` and mark none of the deliveries it named.

**Reason:** a held delivery is the server's to check, not the connector's to settle.

**Tests:** `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`.

### `inbound-webhooks/held-attention`

While a plugin's connector declares an inbound signature check and the secret stored for it does not read, when `GET /attention` completes its checks, the server MUST include one entry of kind `setting` whose `reference` is the plugin's name, `/`, and the setting's name, and whose `description` names the connector's source, however many deliveries it holds.

**Reason:** the condition is one, so the owner is told once, not once per delivery.

**Tests:** `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`.

### `inbound-webhooks/held-attention-clears`

When the signing secret of a plugin's connector reads again, the server MUST leave the entry of `inbound-webhooks/held-attention` out of `GET /attention`.

**Tests:** `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`.

### `inbound-webhooks/held-released`

When a run of `inbound-delivery-cleanup` finds a held delivery whose connector's signing secret reads and whose signature verifies against it, the server MUST give the delivery `signature` `null` and list it as pending.

**Reason:** the server checks a held delivery as it would have at receipt, and offers it to the connector. It makes no decline decision for it: the connector reads it like any other stored delivery.

**Tests:** `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`.

### `inbound-webhooks/held-rejected`

When a run of `inbound-delivery-cleanup` finds a held delivery whose connector's signing secret reads and whose signature does not verify against it, the server MUST give the delivery `signature` `failed`, `outcome` `rejected` and a `handled_at`.

**Reason:** the server would have refused it at receipt, and it stays where it can be seen until the retention of handled deliveries removes it.

**Tests:** `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`.

### `inbound-webhooks/held-damaged-rejected`

If a run of `inbound-delivery-cleanup` finds a held delivery whose connector's signing secret reads and whose stored headers or body do not read, then the server MUST give the delivery `signature` `failed`, `outcome` `rejected` and a `handled_at`.

**Reason:** the server cannot check a delivery it cannot read, and rejecting it keeps the delivery listed where the owner can see it.

**Tests:** `compliance/inbound-receipt.test.ts › rejects a held delivery whose stored headers or body do not read, names it in the log, still offers the others and lists every one`.

### `inbound-webhooks/held-damaged-contained`

When a run of `inbound-delivery-cleanup` finds a held delivery whose stored headers or body do not read, the server MUST check the other held deliveries in that run and end the run with the outcome `succeeded`.

**Reason:** one damaged row is contained, so it never keeps the connector from the deliveries that verify.

**Tests:** `compliance/inbound-receipt.test.ts › rejects a held delivery whose stored headers or body do not read, names it in the log, still offers the others and lists every one`.

### `inbound-webhooks/held-damaged-logged`

When the server rejects a held delivery because its stored headers or body do not read, the server MUST write a line at level `warn` to its log that names the delivery's id.

**Tests:** `compliance/inbound-receipt.test.ts › rejects a held delivery whose stored headers or body do not read, names it in the log, still offers the others and lists every one`.

### `inbound-webhooks/held-released-unset`

When a run of `inbound-delivery-cleanup` finds a held delivery whose connector's signing secret is unset, the server MUST give the delivery `signature` `null` and list it as pending.

**Reason:** with no secret the owner chose no check, as for `inbound-webhooks/secret-unset-stores`.

**Tests:** `compliance/inbound-receipt.test.ts › offers every held delivery unchecked once the owner clears the signing secret`.

### `inbound-webhooks/held-settings-run`

When the owner changes a setting of a plugin's connector while the instance holds a delivery whose `signature` is `held`, the server MUST start a run of `inbound-delivery-cleanup` without waiting for its interval.

**Reason:** setting the secret again is what lets the server check the held deliveries, so they reach the connector without waiting for the next scheduled run.

**Tests:** `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`, `compliance/inbound-receipt.test.ts › offers every held delivery unchecked once the owner clears the signing secret`.

### `inbound-webhooks/signature-not-stored`

If the server answers `400 signature_invalid` for a delivery, then the server MUST NOT store that delivery.

**Tests:** `compliance/inbound-receipt.test.ts › answers signature_invalid for a missing signature, a wrong signature and trailing junk, and stores nothing`, `› answers signature_invalid, not 202, for a wrong signature when the event header arrives twice, and stores nothing`.

### `inbound-webhooks/signature-before-decline`

If a delivery does not verify and its event is one the server would otherwise decline, then the server MUST answer `400 signature_invalid`.

**Tests:** `compliance/inbound-receipt.test.ts › answers signature_invalid, not 202, for a wrong signature on an event that would have been declined`, `› declines a verified delivery whose event no kind reads whether its kinds are on or off, and stores the next once a newer version has a kind read it`.

### `inbound-webhooks/repeated-same-stored`

When a verified delivery carries its event header more than once and every value is the same, the server MUST store the delivery.

**Reason:** two copies of an event a kind that is off reads are stored, and each counts toward the retained limit.

**Tests:** `compliance/inbound-receipt.test.ts › stores a verified delivery that carries the same off-kind event twice`, `› stores two copies of the same off-kind event and the next is refused once they fill the retained limit`.

### `inbound-webhooks/repeated-mixed-stored`

When a verified delivery carries its event header more than once and the values differ, the server MUST store the delivery.

**Reason:** a second value can make the server store a delivery the first value would have declined, and the signature still has to verify.

**Tests:** `compliance/inbound-receipt.test.ts › stores a verified delivery whose event header arrives twice when one value is a kind that is on`.

### `inbound-webhooks/repeated-bad-signature`

If a delivery carries its event header more than once and its signature does not verify, then the server MUST answer `400 signature_invalid`.

**Tests:** `compliance/inbound-receipt.test.ts › answers signature_invalid, not 202, for a wrong signature when the event header arrives twice, and stores nothing`.

### `inbound-webhooks/kind-on-stores-next`

When a kind that reads an event is turned on, the server MUST store the next verified delivery of that event.

**Tests:** `compliance/inbound-receipt.test.ts › stores the next delivery after its kind is turned on, keeps the earlier one when the kind is turned off, and declines the next`.

### `inbound-webhooks/kind-off-declines-next`

When every kind that reads an event is turned off, and the event is not one the declaration stores while any kind is on, the server MUST answer `202` with no `id` to the next verified delivery of that event that carries the event header once.

**Tests:** `compliance/inbound-receipt.test.ts › stores the next delivery after its kind is turned on, keeps the earlier one when the kind is turned off, and declines the next`.

### `inbound-webhooks/stored-stays-when-off`

When a kind that reads a stored delivery's event is turned off, the server MUST keep that delivery listed.

**Tests:** `compliance/inbound-receipt.test.ts › stores the next delivery after its kind is turned on, keeps the earlier one when the kind is turned off, and declines the next`.

### `inbound-webhooks/kind-on-while-held`

When a kind that reads a delivery's event is turned on while the server holds that delivery before storing it, the server MUST store the delivery.

**Tests:** `compliance/inbound-receipt.test.ts › stores a delivery whose kind is turned on while the request is held, and declines one whose kind is turned off while it is held`, `› decides store or decline on the mapping at the write, when it changes while the write waits`.

### `inbound-webhooks/kind-off-while-held`

When every kind that reads a delivery's event is turned off while the server holds that delivery before storing it, the delivery carries its event header once, and the event is not one the declaration stores while any kind is on, the server MUST answer `202` with no `id`.

**Tests:** `compliance/inbound-receipt.test.ts › stores a delivery whose kind is turned on while the request is held, and declines one whose kind is turned off while it is held`, `› decides store or decline on the mapping at the write, when it changes while the write waits`.

### `inbound-webhooks/enabled-kind-stores`

Where a plugin's inbound declaration names events for more than one kind and only one kind is on, the server MUST store a verified delivery of an event that kind reads.

**Tests:** `compliance/inbound-receipt.test.ts › stores the enabled kind's event and an event kept while any kind is on, and declines another kind's event`.

### `inbound-webhooks/disabled-kind-declines`

Where only one of a plugin's kinds is on, the server MUST answer `202` with no `id` to a verified delivery that carries its event header once of an event that only a kind that is off reads.

**Tests:** `compliance/inbound-receipt.test.ts › stores the enabled kind's event and an event kept while any kind is on, and declines another kind's event`.

### `inbound-webhooks/shared-event-stores`

Where a plugin's inbound declaration names an event for a kind that is on and for a kind that is off, the server MUST store a verified delivery of that event.

**Tests:** `compliance/inbound-receipt.test.ts › stores an event that a kind that is on and a kind that is off both read, and declines it once both are off`.

### `inbound-webhooks/any-kind-on-stores`

Where at least one of a plugin's kinds is on, the server MUST store a verified delivery of an event the inbound declaration stores while any kind is on.

**Tests:** `compliance/inbound-receipt.test.ts › stores the enabled kind's event and an event kept while any kind is on, and declines another kind's event`.

### `inbound-webhooks/any-kind-off-declines`

Where every kind of a plugin is off, the server MUST answer `202` with no `id` to a verified delivery that carries its event header once of an event the inbound declaration stores while any kind is on.

**Tests:** `compliance/inbound-receipt.test.ts › declines an event kept while any kind is on when every kind is off, and still stores an undeclared event`.

### `inbound-webhooks/undeclared-while-off`

Where every kind of a plugin is off, the server MUST store a verified delivery whose event the inbound declaration does not list.

**Tests:** `compliance/inbound-receipt.test.ts › declines an event kept while any kind is on when every kind is off, and still stores an undeclared event`.

### `inbound-webhooks/no-inbound-stores`

Where the plugin that owns an endpoint's source declares no inbound object, the server MUST store a delivery posted to that endpoint.

**Tests:** `compliance/inbound-receipt.test.ts › stores a delivery and does not refuse a bad signature when the plugin declares no inbound object`.

### `inbound-webhooks/no-inbound-signature`

Where the plugin that owns an endpoint's source declares no inbound object, the server MUST NOT answer `400 signature_invalid` for a delivery whose signature does not verify.

**Tests:** `compliance/inbound-receipt.test.ts › stores a delivery and does not refuse a bad signature when the plugin declares no inbound object`.

### `inbound-webhooks/empty-body-stored`

When a verified delivery has an empty body and a kind that reads its event is on, the server MUST store the delivery.

**Tests:** `compliance/inbound-receipt.test.ts › stores and declines an empty body that verifies by the same rules as any other body`.

### `inbound-webhooks/empty-body-declined`

When a verified delivery has an empty body and carries its event header once and every kind that reads its event is off, and the event is not one the declaration stores while any kind is on, the server MUST answer `202` with no `id`.

**Tests:** `compliance/inbound-receipt.test.ts › stores and declines an empty body that verifies by the same rules as any other body`.

### `inbound-webhooks/declined-not-original`

When the server declines a delivery, the server MUST NOT record it as the original of a later delivery that repeats its duplicate header.

**Tests:** `compliance/inbound-receipt.test.ts › does not record a declined delivery as the original of a later one`.

### `inbound-webhooks/receipt-pending`

When the server stores a delivery, the server MUST give its `handled_at` and its `outcome` as `null`.

**Tests:** `compliance/inbound-webhooks.test.ts › stores the body byte for byte, the headers as they arrived and the query as sent`.

### `inbound-webhooks/receipt-method`

When the server stores a delivery, the server MUST give its `method` as `POST`.

**Tests:** `compliance/inbound-webhooks.test.ts › stores the body byte for byte, the headers as they arrived and the query as sent`.

### `inbound-webhooks/receipt-query`

When the server stores a delivery, the server MUST store the query string as the sender sent it, without the `?`.

**Tests:** `compliance/inbound-webhooks.test.ts › stores the body byte for byte, the headers as they arrived and the query as sent`.

### `inbound-webhooks/receipt-headers`

When the server stores a delivery, the server MUST store every header the request carried, except one `inbound-webhooks/receipt-no-tailscale` names, as a `[name, value]` pair with its name in lower case, repeats kept, the repeats of one name in the order they arrived.

**Reason:** header names are case-insensitive, and only the order of one name's repeats changes what a header says. A connector reads a header by its name without regard to case.

**Tests:** `compliance/inbound-webhooks.test.ts › stores the body byte for byte, the headers as they arrived and the query as sent`, `› leaves out the identity headers a Tailscale proxy adds, and stores every other header`.

### `inbound-webhooks/receipt-no-tailscale`

When the server stores a delivery, the server MUST NOT store a header whose name begins with `Tailscale-`, in any case.

**Reason:** an instance served through Tailscale receives the identity of whoever on the tailnet sent the request, in `Tailscale-User-Login`, `Tailscale-User-Name`, `Tailscale-User-Profile-Pic` and `Tailscale-App-Capabilities`. A sender outside the tailnet carries none, so what a stored header would hold is the owner's own login and name, which the connector's key can read.

**Tests:** `compliance/inbound-webhooks.test.ts › leaves out the identity headers a Tailscale proxy adds, and stores every other header`.

### `inbound-webhooks/receipt-body`

When the server stores a delivery, the server MUST store the body byte for byte.

**Reason:** a signature a sender made over the body is only checked against the bytes it was made over.

**Tests:** `compliance/inbound-webhooks.test.ts › stores the body byte for byte, the headers as they arrived and the query as sent`, `› stores a signed delivery whose signature verifies over the stored bytes`.

### `inbound-webhooks/receipt-size-hash`

When the server stores a delivery, the server MUST give its `size` as the length of the body in bytes and its `sha256` as the SHA-256 hash of the body in hexadecimal.

**Tests:** `compliance/inbound-webhooks.test.ts › stores the body byte for byte, the headers as they arrived and the query as sent`.

### `inbound-webhooks/receipt-received-at`

When the server stores a delivery, the server MUST give its `received_at` as the time on its own clock.

**Tests:** `compliance/connector-codes.test.ts › stamps a heartbeat, a run's report and a receipt with its own clock`.

### `inbound-webhooks/receipt-authorization-stored`

When a request to an inbound address carries an `Authorization` header, the server MUST store the header as it stores any other.

**Tests:** `compliance/inbound-webhooks.test.ts › reads no key on a receipt, never stamping one used, and stores the header like any other`.

### `inbound-webhooks/receipt-key-unused`

When a request to an inbound address carries a key in an `Authorization` header, the server MUST NOT set that key's `last_used_at`.

**Reason:** the operation reads no credential, so a key presented there is not used.

**Tests:** `compliance/inbound-webhooks.test.ts › reads no key on a receipt, never stamping one used, and stores the header like any other`.

### `inbound-webhooks/receipt-no-event`

When the server stores a delivery, the server MUST NOT announce it on the event stream.

**Tests:** `compliance/inbound-webhooks.test.ts › announces nothing on the event stream`.

### `inbound-webhooks/receipt-no-audit`

When the server stores a delivery, the server MUST NOT record an audit entry for it.

**Tests:** `compliance/inbound-webhooks.test.ts › audits a creation and a retirement once each, and neither a receipt nor a handled mark`.

## Addresses that answer nothing

### `inbound-webhooks/address-unknown`

If a request posts to an address no live endpoint holds, then the server MUST answer `404 not_found` in the envelope it gives a path it does not serve.

**Reason:** an address that is not live answers as a path that is not there, so a sender learns nothing of which addresses were ever made.

**Tests:** `compliance/inbound-webhooks.test.ts › answers an address no endpoint holds as a path the server does not serve`.

### `inbound-webhooks/address-unknown-stores-nothing`

If a request posts to an address no live endpoint holds, then the server MUST NOT store a delivery.

**Tests:** `compliance/inbound-webhooks.test.ts › answers an address no endpoint holds as a path the server does not serve`, `› retires an endpoint, after which its address is not served`.

### `inbound-webhooks/address-retired`

When a request posts to the address of a retired endpoint, the server MUST answer `404 not_found`.

**Tests:** `compliance/inbound-webhooks.test.ts › retires an endpoint, after which its address is not served`.

### `inbound-webhooks/address-key-revoked`

While the key of an endpoint's current registration is revoked or past its `expires_at`, and no live unexpired key holds that endpoint's source as its own, the server MUST answer a request to the endpoint's address with `404 not_found`.

**Tests:** `compliance/inbound-webhooks.test.ts › stops answering once the registration's key is revoked`, `› answers 404 at an address whose key has expired, as at a revoked key's`.

### `inbound-webhooks/address-successor-open`

When the key of an endpoint's current registration is revoked or past its `expires_at` and a live unexpired key holds that endpoint's source as its own but has not registered, the server MUST store a delivery posted to the endpoint's address.

**Reason:** the new key already holds the source when it is minted, and the address stays open until that key registers.

**Tests:** `compliance/inbound-receipt.test.ts › stores a delivery while the successor key is minted and not yet registered, and that registration lists it once`, `› stores a delivery after the registration's key is purged while a successor holds the source, and answers 404 with nothing stored when none does`.

### `inbound-webhooks/purged-successor-open`

When the key of an endpoint's current registration has been removed and a live unexpired key holds that endpoint's source as its own but has not registered, the server MUST store a delivery posted to the endpoint's address.

**Reason:** removing a revoked or expired key after its retention window leaves the registration, and the address stays open while a successor holds the source.

**Tests:** `compliance/inbound-receipt.test.ts › stores a delivery after the registration's key is purged while a successor holds the source, and answers 404 with nothing stored when none does`.

### `inbound-webhooks/purged-key-closed`

While the key of an endpoint's current registration has been removed, and no live unexpired key holds that endpoint's source as its own, the server MUST answer a request to the endpoint's address with `404 not_found`.

**Tests:** `compliance/inbound-receipt.test.ts › stores a delivery after the registration's key is purged while a successor holds the source, and answers 404 with nothing stored when none does`.

### `inbound-webhooks/purged-stores-nothing`

While the key of an endpoint's current registration has been removed, and no live unexpired key holds that endpoint's source as its own, the server MUST NOT store a delivery posted to the endpoint's address.

**Tests:** `compliance/inbound-receipt.test.ts › stores a delivery after the registration's key is purged while a successor holds the source, and answers 404 with nothing stored when none does`.

### `inbound-webhooks/successor-lists-once`

When the live key that held the source while a delivery was stored registers, the server MUST list that delivery once under the registration that key makes.

**Tests:** `compliance/inbound-receipt.test.ts › stores a delivery while the successor key is minted and not yet registered, and that registration lists it once`, `› stores a delivery after the registration's key is purged while a successor holds the source, and answers 404 with nothing stored when none does`.

## Size and time

### `inbound-webhooks/body-over-limit`

If a request to an inbound address carries a body larger than the limit, 26214400 bytes unless `inbound_max_bytes` names another, then the server MUST answer `413 request_too_large`.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses a body over the limit, and stores one at it`, `compliance/inbound-bounds.test.ts › stores a body of exactly MARFA_INBOUND_MAX_BYTES and refuses one byte more`.

### `inbound-webhooks/body-at-limit`

When a request to an inbound address carries a body of exactly the limit, the server MUST store it.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses a body over the limit, and stores one at it`, `compliance/inbound-bounds.test.ts › stores a body of exactly MARFA_INBOUND_MAX_BYTES and refuses one byte more`.

### `inbound-webhooks/body-over-stores-nothing`

If the server refuses a body with `413 request_too_large`, then the server MUST NOT store a delivery for it.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses a body over the limit, and stores one at it`, `compliance/inbound-bounds.test.ts › stores a body of exactly MARFA_INBOUND_MAX_BYTES and refuses one byte more`.

### `inbound-webhooks/body-declared-over`

If a request to an inbound address declares a `Content-Length` over the limit, then the server MUST answer `413 request_too_large` before the body arrives.

**Tests:** `compliance/inbound-bounds.test.ts › refuses a declared length over the limit before it reads the body`, `compliance/inbound-check-order.test.ts › answers a declared length over the limit 413 before the body's 408`.

### `inbound-webhooks/body-chunked-over`

If a body sent without a `Content-Length` passes the limit across its chunks, then the server MUST answer `413 request_too_large`.

**Tests:** `compliance/inbound-bounds.test.ts › stores a body of exactly MARFA_INBOUND_MAX_BYTES and refuses one byte more`.

### `inbound-webhooks/body-idle`

If no byte of the body of a delivery arrives for 30 seconds, then the server MUST answer `408 request_timeout`.

**Reason:** a sender that has gone quiet would otherwise hold its request and the bytes it has sent. The time counts the server's wait for the sender.

**Tests:** `compliance/inbound-webhooks.test.ts › answers request_timeout to a body that does not arrive in time, and stores nothing`, `compliance/inbound-check-order.test.ts › answers a declared length over the limit 413 before the body's 408`.

### `inbound-webhooks/body-duration`

While a part of the body of a delivery arrives at least once in every 30 seconds, the server MUST NOT end the request for the time the body takes.

**Reason:** the limit on a body is its size (`inbound_max_bytes`, which the owner may raise), so a large one over a slow link outlasts any fixed deadline for the whole body. The limit on a body that stops arriving is `inbound-webhooks/body-idle`.

**Tests:** `compliance/inbound-webhooks.test.ts › takes a body that arrives slowly, a part at a time, for longer than the idle limit in all`.

### `inbound-webhooks/body-timeout-stores-nothing`

If the server answers `408 request_timeout`, then the server MUST NOT store a delivery for it.

**Reason:** a sender that stalls holds none of the instance's bytes for longer than the timeout.

**Tests:** `compliance/inbound-webhooks.test.ts › answers request_timeout to a body that does not arrive in time, and stores nothing`.

## The rate window

Each endpoint has a window of its own, so a busy sender of one endpoint does not slow another. The limiter is on unless `rate_limit_enabled` says otherwise.

### `inbound-webhooks/rate-limit`

While the limiter is on, if an endpoint's address receives more requests in one window than `rate_limit_inbound_requests`, 600 unless named, then the server MUST answer the request past the count `429 rate_limited`.

**Tests:** `compliance/inbound-rate-limit.test.ts › holds each endpoint to its own rate window`, `compliance/inbound-rate-limit.test.ts › counts every request to a live address in its window, whatever answer it got`, `› ends a window after rate_limit_window_seconds, and tells a refused sender how long is left`.

### `inbound-webhooks/rate-counts-every-request`

While the limiter is on, the server MUST count every request to the address of a live endpoint in that endpoint's window, whatever answer the request gets.

**Tests:** `compliance/inbound-rate-limit.test.ts › counts every request to a live address in its window, whatever answer it got`.

### `inbound-webhooks/rate-unknown-free`

While the limiter is on, the server MUST NOT count a request to an address no live endpoint holds.

**Tests:** `compliance/inbound-rate-limit.test.ts › spends no window on an address nothing holds`.

### `inbound-webhooks/rate-window-length`

While the limiter is on, the server MUST end an endpoint's window after `rate_limit_window_seconds`, 60 seconds unless named, and take the full count again in the next.

**Tests:** `compliance/inbound-rate-limit.test.ts › ends a window after rate_limit_window_seconds, and tells a refused sender how long is left`.

### `inbound-webhooks/rate-retry-after`

When the server answers `429 rate_limited` to a request to an inbound address, the server MUST carry a `Retry-After` of the seconds left in the endpoint's window.

**Tests:** `compliance/inbound-rate-limit.test.ts › ends a window after rate_limit_window_seconds, and tells a refused sender how long is left`, `compliance/inbound-rate-limit.test.ts › holds each endpoint to its own rate window`.

### `inbound-webhooks/rate-own-window`

While the limiter is on, the server MUST hold each endpoint to a window of its own, another endpoint of the same registration included.

**Tests:** `compliance/inbound-rate-limit.test.ts › holds each endpoint to its own rate window`.

### `inbound-webhooks/declined-counts-rate`

While the limiter is on, when the server declines a delivery, the server MUST count that request toward the endpoint's rate window.

**Tests:** `compliance/inbound-receipt.test.ts › counts a declined delivery toward the address rate limit`.

## What a registration may hold

Three things bound what a registration holds: what it has not handled, what it retains whether handled or not, and the bytes of bodies the instance holds while they arrive.

### `inbound-webhooks/backlog-count`

If a receipt would take the unhandled deliveries of a registration, across all its endpoints, live and retired, past `inbound_backlog_deliveries`, 10000 unless named, then the server MUST answer `503 inbound_unavailable`.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses while the backlog is full, and takes again once it drains`, `compliance/inbound-receipt.test.ts › answers 503 to a delivery that would be stored when the backlog or the retained limit is full, and 202 with nothing stored to one that would be declined`.

### `inbound-webhooks/backlog-count-retired`

When the server counts a registration's unhandled deliveries against `inbound_backlog_deliveries`, the server MUST count those that a retired endpoint stored.

**Tests:** `compliance/inbound-webhooks.test.ts › counts the unhandled deliveries a retired endpoint stored toward the backlog, until they are handled`.

### `inbound-webhooks/backlog-bytes`

If a receipt would take the bytes of a registration's unhandled bodies past `inbound_backlog_bytes`, 1073741824 unless named, then the server MUST answer `503 inbound_unavailable`.

**Reason:** the server adds the receipt's own body to the bytes already held, so a body that would pass the limit is refused before it is stored.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses while the backlog's bytes are full`, `› checks prospective bytes and accepts a zero body at exactly full pending bytes`.

### `inbound-webhooks/backlog-zero-body`

When a registration's unhandled bodies hold exactly `inbound_backlog_bytes` bytes and its count has room, the server MUST take a receipt with an empty body.

**Tests:** `compliance/inbound-webhooks.test.ts › checks prospective bytes and accepts a zero body at exactly full pending bytes`.

### `inbound-webhooks/backlog-handled-frees`

When a delivery is marked handled, the server MUST stop counting it toward its registration's backlog of deliveries and bytes.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses while the backlog is full, and takes again once it drains`, `› refuses while the backlog's bytes are full`, `› counts the unhandled deliveries a retired endpoint stored toward the backlog, until they are handled`.

### `inbound-webhooks/backlog-refused-stores-nothing`

If the server answers `503 inbound_unavailable`, then the server MUST NOT store a delivery for the request.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses while the backlog's bytes are full`, `› refuses a body that would pass the bytes the instance holds in flight`.

### `inbound-webhooks/backlog-concurrent-count`

When three receipts complete together at a registration whose backlog has room for two deliveries, the server MUST answer two `202` and one `503 inbound_unavailable`.

**Reason:** the limit holds however the bodies interleave, so no combination of receipts passes it.

**Tests:** `compliance/connector-races.test.ts › takes no more receipts than the backlog holds in deliveries when three complete together`.

### `inbound-webhooks/backlog-concurrent-bytes`

When three receipts of three bytes complete together at a registration whose backlog has room for four bytes, the server MUST answer one `202` and two `503 inbound_unavailable`.

**Tests:** `compliance/connector-races.test.ts › takes no more receipts than the backlog holds in bytes when three complete together`.

### `inbound-webhooks/unavailable-retry-after`

When the server answers `503 inbound_unavailable`, the server MUST carry a `Retry-After` in seconds.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses while the backlog is full, and takes again once it drains`, `compliance/inbound-bounds.test.ts › refuses a body that would pass the bytes in flight summed across bodies, takes one that fills them, and gives back what a body held when it ended or broke off`, `compliance/inbound-webhooks.test.ts › bounds handled zero-body receipts across live and retired endpoints of a registration`.

### `inbound-webhooks/capacity-keeps-deliveries`

If the server refuses a receipt for capacity, then the server MUST NOT remove a delivery it has stored.

**Reason:** only age removes a delivery, as `inbound-webhooks/retention-pending` and `inbound-webhooks/retention-handled` say.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses while the backlog's bytes are full`, `› checks prospective bytes and accepts a zero body at exactly full pending bytes`, `› bounds handled zero-body receipts across live and retired endpoints of a registration`.

### `inbound-webhooks/in-flight-limit`

If a request would take the bytes of all the requests the instance is receiving past `inbound_in_flight_bytes`, 104857600 unless named, then the server MUST answer `503 inbound_unavailable`.

**Reason:** a request holds the bytes of its headers, its query and its body, and a declared `Content-Length` is held whole before the body is read, so the server refuses a request that does not fit without reading it.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses a body that would pass the bytes the instance holds in flight`, `compliance/inbound-bounds.test.ts › refuses a body that would pass the bytes in flight summed across bodies, takes one that fills them, and gives back what a body held when it ended or broke off`.

### `inbound-webhooks/in-flight-summed`

When several requests are arriving at once, the server MUST count their bytes together against `inbound_in_flight_bytes`.

**Tests:** `compliance/inbound-bounds.test.ts › refuses a body that would pass the bytes in flight summed across bodies, takes one that fills them, and gives back what a body held when it ended or broke off`.

### `inbound-webhooks/in-flight-per-source`

If a request would take the bytes that the requests arriving for one source hold past half of `inbound_in_flight_bytes`, then the server MUST answer `503 inbound_unavailable`.

**Reason:** a leaked token for one source must not refuse every other source's receipts.

**Tests:** `compliance/inbound-bounds.test.ts › refuses a source's receipt that would pass half the bytes in flight, and takes another source's`.

### `inbound-webhooks/in-flight-returned`

When a request ends, whether its body arrived whole, was refused or broke off, the server MUST stop counting its bytes toward the bytes in flight.

**Tests:** `compliance/inbound-bounds.test.ts › refuses a body that would pass the bytes in flight summed across bodies, takes one that fills them, and gives back what a body held when it ended or broke off`, `› refuses a body whose endpoint was retired while it arrived, and stores nothing`, `› refuses a body whose key was revoked while it arrived`.

### `inbound-webhooks/arriving-retired`

If an endpoint is retired while a body is arriving at its address, then the server MUST answer `404 not_found`.

**Tests:** `compliance/inbound-bounds.test.ts › refuses a body whose endpoint was retired while it arrived, and stores nothing`.

### `inbound-webhooks/arriving-retired-stores-nothing`

If an endpoint is retired while a body is arriving at its address, then the server MUST NOT store a delivery for the body.

**Tests:** `compliance/inbound-bounds.test.ts › refuses a body whose endpoint was retired while it arrived, and stores nothing`.

### `inbound-webhooks/arriving-revoked`

If the key of an endpoint's registration is revoked while a body is arriving at its address, and no live unexpired key holds that endpoint's source as its own, then the server MUST answer `404 not_found`.

**Tests:** `compliance/inbound-bounds.test.ts › refuses a body whose key was revoked while it arrived`.

### `inbound-webhooks/retained-count`

If a receipt would take the deliveries a registration retains, handled or unhandled, across its live and retired endpoints, past `inbound_retained_deliveries`, 10000 unless named, then the server MUST answer `503 inbound_unavailable`.

**Tests:** `compliance/inbound-webhooks.test.ts › bounds handled zero-body receipts across live and retired endpoints of a registration`, `compliance/inbound-receipt.test.ts › answers 503 to a delivery that would be stored when the backlog or the retained limit is full, and 202 with nothing stored to one that would be declined`, `› stores two copies of the same off-kind event and the next is refused once they fill the retained limit`.

### `inbound-webhooks/full-declines`

Where a registration's unhandled deliveries are at `inbound_backlog_deliveries` or its retained deliveries are at `inbound_retained_deliveries`, if a verified delivery is one the server declines, then the server MUST answer `202` with no `id`.

**Tests:** `compliance/inbound-receipt.test.ts › answers 503 to a delivery that would be stored when the backlog or the retained limit is full, and 202 with nothing stored to one that would be declined`.

### `inbound-webhooks/retained-bytes`

If a receipt's charge would take the bytes a registration retains past `inbound_retained_bytes`, 1073741824 unless named, then the server MUST answer `503 inbound_unavailable`.

**Tests:** `compliance/inbound-bounds.test.ts › takes a second receipt at exactly twice the charge of the first and refuses it one byte under`, `compliance/inbound-webhooks.test.ts › counts query metadata when every retained body has zero bytes`.

### `inbound-webhooks/retained-charge`

When the server charges a receipt against the bytes a source retains, the server MUST charge the length of its body, plus the UTF-8 length of its query string, plus the UTF-8 lengths of the name and the value of each header it stores.

**Reason:** the charge counts the retained body, query and header bytes. Handling changes none of those fields, so it needs no additional capacity. The charge does not measure the database file or server memory.

**Tests:** `compliance/inbound-bounds.test.ts › takes a second receipt at exactly twice the charge of the first and refuses it one byte under`, `compliance/inbound-webhooks.test.ts › counts query metadata when every retained body has zero bytes`.

### `inbound-webhooks/retained-handling-no-free`

When a delivery is marked handled, the server MUST NOT stop counting it toward the deliveries and bytes its registration retains.

**Tests:** `compliance/inbound-webhooks.test.ts › bounds handled zero-body receipts across live and retired endpoints of a registration`.

### `inbound-webhooks/retained-registrations-apart`

When a registration has reached a retained limit, the server MUST take receipts for another registration.

**Tests:** `compliance/inbound-webhooks.test.ts › bounds handled zero-body receipts across live and retired endpoints of a registration`.

### `inbound-webhooks/retained-limit-holds-without-expiry`

Where both retentions are 0, the server MUST still answer `503 inbound_unavailable` to a receipt that would pass a retained limit.

**Tests:** `compliance/inbound-webhooks.test.ts › bounds handled zero-body receipts across live and retired endpoints of a registration`, `› counts query metadata when every retained body has zero bytes`.

### `inbound-webhooks/retained-charge-hidden`

When the server lists deliveries, the server MUST NOT give a delivery's charge.

**Tests:** `compliance/inbound-webhooks.test.ts › bounds handled zero-body receipts across live and retired endpoints of a registration`.

## Reading deliveries

A delivery is read from the list, its body from an operation of its own, and marked handled in a batch.

### `inbound-webhooks/deliveries-list`

When the connector's own key sends `GET /connectors/{id}/deliveries`, the server MUST list the registration's deliveries, each with its `id`, `endpoint_id`, `received_at`, `method`, `query`, `headers`, `size`, `sha256`, `duplicate_of`, `handled_at`, `outcome` and `signature` and without its body.

**Tests:** `compliance/inbound-webhooks.test.ts › stores the body byte for byte, the headers as they arrived and the query as sent`, `› lists oldest first by cursor, narrowed by state and endpoint`, `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`.

### `inbound-webhooks/deliveries-oldest-first`

When the server lists deliveries, the server MUST list the delivery received earliest first.

**Tests:** `compliance/inbound-webhooks.test.ts › lists oldest first by cursor, narrowed by state and endpoint`.

### `inbound-webhooks/deliveries-pending-default`

When `GET /connectors/{id}/deliveries` names no `state`, the server MUST list only the unhandled deliveries whose `signature` is not `held`.

**Tests:** `compliance/inbound-webhooks.test.ts › lists oldest first by cursor, narrowed by state and endpoint`, `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`.

### `inbound-webhooks/deliveries-state-handled`

When `GET /connectors/{id}/deliveries` names `state=handled`, the server MUST list only the handled deliveries.

**Tests:** `compliance/inbound-webhooks.test.ts › lists oldest first by cursor, narrowed by state and endpoint`.

### `inbound-webhooks/deliveries-state-any`

When `GET /connectors/{id}/deliveries` names `state=any`, the server MUST list the handled and the unhandled deliveries.

**Tests:** `compliance/inbound-webhooks.test.ts › lists oldest first by cursor, narrowed by state and endpoint`.

### `inbound-webhooks/deliveries-state-invalid`

If `GET /connectors/{id}/deliveries` names a `state` other than `pending`, `handled` or `any`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses a state it does not know, rather than answering the unhandled deliveries`.

### `inbound-webhooks/deliveries-endpoint-filter`

When `GET /connectors/{id}/deliveries` names an `endpoint_id`, the server MUST list only the deliveries that endpoint received.

**Tests:** `compliance/inbound-webhooks.test.ts › lists oldest first by cursor, narrowed by state and endpoint`.

### `inbound-webhooks/deliveries-endpoint-unheld`

When `GET /connectors/{id}/deliveries` names an `endpoint_id` the registration does not hold, the server MUST list none.

**Tests:** `compliance/inbound-webhooks.test.ts › reads and marks to the connector's own key alone`.

### `inbound-webhooks/deliveries-limit-default`

When `GET /connectors/{id}/deliveries` names no `limit`, the server MUST list at most 50 deliveries.

**Tests:** `compliance/connector-codes.test.ts › lists 50 deliveries and 50 agreements unless a limit is named, and up to 200 when it is`.

### `inbound-webhooks/deliveries-limit-bounds`

If `GET /connectors/{id}/deliveries` names a `limit` that is not a whole number of 1 to 200, then the server MUST answer `400 validation_error` naming `limit`.

**Tests:** `compliance/connector-codes.test.ts › refuses a limit outside 1 to 200 with validation_error on the runs, agreements and deliveries listings, and takes both ends`, `compliance/inbound-webhooks.test.ts › lists oldest first by cursor, narrowed by state and endpoint`, `compliance/page-limits.test.ts › $door refuses a limit of 0, a negative and a non-number, naming limit`, `› $door takes its largest page and refuses a limit past it or a fraction`.

### `inbound-webhooks/deliveries-paged`

When a `limit` cuts the list of deliveries short, the server MUST answer a `next_cursor` that reaches the rest.

**Tests:** `compliance/inbound-webhooks.test.ts › lists oldest first by cursor, narrowed by state and endpoint`.

### `inbound-webhooks/deliveries-headers-unreadable`

If a delivery that `GET /connectors/{id}/deliveries` lists has stored headers that do not read, then the server MUST list it with `headers` empty and `headers_unreadable` `true`, and list the other deliveries of the page as it would otherwise.

**Reason:** a stored value that does not read is reported, never quietly defaulted, and one damaged row never keeps a connector from the rest of its deliveries.

**Tests:** `compliance/inbound-receipt.test.ts › rejects a held delivery whose stored headers or body do not read, names it in the log, still offers the others and lists every one`.

### `inbound-webhooks/deliveries-undeclared-key`

If `GET /connectors/{id}/deliveries` names a query key the operation does not declare, then the server MUST answer `400 validation_error` with the key in `details.unknown_parameters`.

**Reason:** a misspelled `state` would otherwise answer the unhandled deliveries, which reads as a filter that matched.

**Tests:** `compliance/inbound-webhooks.test.ts › refuses a query key the listing does not declare, rather than answering unfiltered`.

### `inbound-webhooks/deliveries-own-key-only`

If a caller other than the connector's own key, including an app token or a key holding `connectors.manage`, sends `GET /connectors/{id}/deliveries`, `GET /connectors/{id}/deliveries/{delivery_id}/body` or `POST /connectors/{id}/deliveries/handled`, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/inbound-webhooks.test.ts › reads and marks to the connector's own key alone`, `compliance/management-grants.test.ts › connectors.manage grants administration to keys and apps without connector identity`, `compliance/connector-direct-authority.test.ts › refuses private socket 403 on every own-key read and write`.

### `inbound-webhooks/deliveries-other-keeps`

If the server refuses a key that is not the connector's own on `POST /connectors/{id}/deliveries/handled`, then the server MUST NOT mark a delivery.

**Tests:** `compliance/inbound-webhooks.test.ts › reads and marks to the connector's own key alone`.

### `inbound-webhooks/body-read`

When the connector's own key sends `GET /connectors/{id}/deliveries/{delivery_id}/body` for a delivery the registration holds, the server MUST answer the body byte for byte as `application/octet-stream`, whatever the sender declared.

**Tests:** `compliance/inbound-webhooks.test.ts › stores the body byte for byte, the headers as they arrived and the query as sent`.

### `inbound-webhooks/body-unheld`

If the connector's own key sends `GET /connectors/{id}/deliveries/{delivery_id}/body` naming a delivery the registration does not hold, another registration's delivery included, then the server MUST answer `404 delivery_not_found`.

**Tests:** `compliance/inbound-webhooks.test.ts › stores the body byte for byte, the headers as they arrived and the query as sent`, `compliance/connector-codes.test.ts › answers another connector's delivery, endpoint and registration with the code of each, and marks and retires nothing`.

## Marking deliveries handled

A mark says how the connector handled a delivery. The server records it and acts on nothing.

### `inbound-webhooks/handled-mark`

When the connector's own key sends `POST /connectors/{id}/deliveries/handled` with `ids` and an `outcome` of `processed`, `duplicate` or `rejected`, the server MUST mark each named delivery with `handled_at` and the outcome.

**Tests:** `compliance/inbound-webhooks.test.ts › keeps the first mark, and marks nothing when an id is not the connector's`, `› answers each id of a handled mark once, in the order first named`.

### `inbound-webhooks/handled-answer`

When the server marks deliveries handled, the server MUST answer `200` with `data` holding the named deliveries.

**Tests:** `compliance/inbound-webhooks.test.ts › keeps the first mark, and marks nothing when an id is not the connector's`, `› answers each id of a handled mark once, in the order first named`.

### `inbound-webhooks/handled-once-in-order`

When `POST /connectors/{id}/deliveries/handled` names a delivery more than once, the server MUST answer it once, in the order it was first named.

**Tests:** `compliance/inbound-webhooks.test.ts › answers each id of a handled mark once, in the order first named`.

### `inbound-webhooks/handled-first-stands`

When `POST /connectors/{id}/deliveries/handled` names a delivery that is marked already, the server MUST answer it with the mark it had.

**Tests:** `compliance/inbound-webhooks.test.ts › keeps the first mark, and marks nothing when an id is not the connector's`, `› answers each id of a handled mark once, in the order first named`.

### `inbound-webhooks/handled-unheld`

If a `POST /connectors/{id}/deliveries/handled` the server would otherwise take names a delivery the registration does not hold, another registration's delivery included, then the server MUST answer `404 delivery_not_found`.

**Tests:** `compliance/inbound-webhooks.test.ts › keeps the first mark, and marks nothing when an id is not the connector's`, `compliance/connector-codes.test.ts › answers another connector's delivery, endpoint and registration with the code of each, and marks and retires nothing`.

### `inbound-webhooks/order-body-before-unheld`

If the connector's own key sends `POST /connectors/{id}/deliveries/handled` with a body that names a delivery the registration does not hold and that the operation refuses `400`, then the server MUST answer the `400` and not `404 delivery_not_found`.

**Tests:** `compliance/connector-check-order.test.ts › answers a handled mark the door refuses 400 before a delivery the registration does not hold's 404`.

### `inbound-webhooks/handled-unheld-keeps`

If the server answers `404 delivery_not_found` to `POST /connectors/{id}/deliveries/handled`, then the server MUST NOT mark any delivery it named.

**Tests:** `compliance/inbound-webhooks.test.ts › keeps the first mark, and marks nothing when an id is not the connector's`, `compliance/connector-codes.test.ts › answers another connector's delivery, endpoint and registration with the code of each, and marks and retires nothing`.

### `inbound-webhooks/handled-ids-bounds`

If `POST /connectors/{id}/deliveries/handled` names fewer than 1 or more than 200 `ids`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/inbound-webhooks.test.ts › takes 200 ids in a handled mark, and refuses 201, none and a body that names too little`.

### `inbound-webhooks/handled-ids-at-cap`

When `POST /connectors/{id}/deliveries/handled` names 200 `ids`, the server MUST take the request.

**Tests:** `compliance/inbound-webhooks.test.ts › takes 200 ids in a handled mark, and refuses 201, none and a body that names too little`.

### `inbound-webhooks/handled-ids-missing`

If `POST /connectors/{id}/deliveries/handled` names no `ids`, then the server MUST answer `400 missing_required_field`.

**Tests:** `compliance/inbound-webhooks.test.ts › takes 200 ids in a handled mark, and refuses 201, none and a body that names too little`, `compliance/declared-refusals.test.ts › is refused 400 missing_required_field, naming the field`.

### `inbound-webhooks/handled-outcome-values`

If `POST /connectors/{id}/deliveries/handled` names an `outcome` other than `processed`, `duplicate` or `rejected`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/inbound-webhooks.test.ts › takes 200 ids in a handled mark, and refuses 201, none and a body that names too little`, `› keeps the first mark, and marks nothing when an id is not the connector's`.

### `inbound-webhooks/handled-outcome-missing`

If `POST /connectors/{id}/deliveries/handled` names no `outcome`, then the server MUST answer `400 missing_required_field` with `details.field` `outcome`.

**Tests:** `compliance/inbound-webhooks.test.ts › takes 200 ids in a handled mark, and refuses 201, none and a body that names too little`.

### `inbound-webhooks/handled-no-audit`

When the server marks a delivery handled, the server MUST NOT record an audit entry for it.

**Tests:** `compliance/inbound-webhooks.test.ts › audits a creation and a retirement once each, and neither a receipt nor a handled mark`.

## Repeated deliveries

A sender may send one delivery more than once. An endpoint made with a `duplicate_header` marks a repeat of that header's value, and the server stores both.

### `inbound-webhooks/duplicate-of`

When a delivery carries a value in its endpoint's duplicate header that an earlier delivery the endpoint still retains carried, the server MUST give its `duplicate_of` as the `id` and `outcome` of the earliest retained delivery on the same endpoint that carried the value and whose `signature` is `null`.

**Tests:** `compliance/inbound-webhooks.test.ts › marks a repeat of the duplicate header with the first delivery and how it was handled`, `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`.

### `inbound-webhooks/held-not-original`

The server MUST NOT give a delivery whose `signature` is `held` or `failed` as the `duplicate_of` of another delivery.

**Reason:** nobody has checked a held delivery, and a failed one did not verify, so either could be a forgery that carries a real delivery's value to make it look like a repeat.

**Tests:** `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`.

### `inbound-webhooks/duplicate-outcome`

When the server gives `duplicate_of`, the server MUST give its `outcome` as how that delivery was handled, or `null` while it is unhandled.

**Reason:** the outcome is read when the list is answered, so a mark made later shows on the repeat.

**Tests:** `compliance/inbound-webhooks.test.ts › marks a repeat of the duplicate header with the first delivery and how it was handled`.

### `inbound-webhooks/duplicate-both-stored`

When a delivery repeats a value, the server MUST store both deliveries.

**Tests:** `compliance/inbound-webhooks.test.ts › marks a repeat of the duplicate header with the first delivery and how it was handled`.

### `inbound-webhooks/duplicate-new-value`

When a delivery carries a value in its endpoint's duplicate header that no earlier delivery the endpoint still retains carried, the server MUST give its `duplicate_of` as `null`.

**Tests:** `compliance/inbound-webhooks.test.ts › marks a repeat of the duplicate header with the first delivery and how it was handled`.

### `inbound-webhooks/duplicate-no-header-named`

When a delivery arrives at an endpoint made with no `duplicate_header`, the server MUST give its `duplicate_of` as `null`.

**Tests:** `compliance/inbound-webhooks.test.ts › marks a repeat of the duplicate header with the first delivery and how it was handled`.

### `inbound-webhooks/duplicate-header-absent`

When a delivery arrives without the header its endpoint names as `duplicate_header`, the server MUST give its `duplicate_of` as `null`.

**Tests:** `compliance/inbound-webhooks.test.ts › gives no duplicate_of to a delivery that arrives without its endpoint's duplicate header`.

### `inbound-webhooks/duplicate-other-endpoint`

When a delivery carries a value that only another endpoint of the registration carried, the server MUST give its `duplicate_of` as `null`.

**Tests:** `compliance/inbound-webhooks.test.ts › gives no duplicate_of to a delivery whose value only another endpoint of the registration carried`.

### `inbound-webhooks/duplicate-earliest-remaining`

When the earliest delivery that carried a value was removed by age, the server MUST give the `duplicate_of` of a later repeat as the earliest delivery that remains.

**Tests:** `compliance/inbound-retention.test.ts › marks a repeat against the earliest delivery that remains once the first of its value is removed`.

## What the instance says of itself

### `inbound-webhooks/feature-named`

The server MUST name `inbound_webhooks` among the `features` that `GET /` answers.

**Tests:** `compliance/instance.test.ts › describes itself at the root`.

## How long deliveries are kept

The retention of a handled delivery and of an unhandled one is a setting that `PUT /config` overrides. The range of an override is `housekeeping/retention-days-range`, and how `GET /config` reads and clears it are `instance/config-read-set` and `instance/config-omitted-removed`.

### `inbound-webhooks/retention-handled`

Where `PUT /config` names no `inbound_handled_retention_days`, when the `inbound-delivery-cleanup` job runs, the server MUST remove each delivery that was handled more than `inbound_handled_retention_days` days before, 7 days unless named.

**Reason:** a handled delivery ages from the time it was handled, not from the time it arrived.

**Tests:** `compliance/inbound-retention.test.ts › removes handled deliveries seven days after they were handled and pending ones thirty days after they arrived, and keeps the rest`.

### `inbound-webhooks/retention-handled-override`

Where `PUT /config` names `inbound_handled_retention_days`, when the `inbound-delivery-cleanup` job runs, the server MUST remove each delivery that was handled more than that many days before.

**Tests:** `compliance/inbound-retention.test.ts › ages each class by the retention the instance names for it, and by the default for one it does not`, `› keeps a class whose retention is zero, whatever its age`.

### `inbound-webhooks/retention-pending`

Where `PUT /config` names no `inbound_pending_retention_days`, when the `inbound-delivery-cleanup` job runs, the server MUST remove each unhandled delivery that arrived more than `inbound_pending_retention_days` days before, 30 days unless named.

**Tests:** `compliance/inbound-retention.test.ts › removes handled deliveries seven days after they were handled and pending ones thirty days after they arrived, and keeps the rest`, `› ages each class by the retention the instance names for it, and by the default for one it does not`.

### `inbound-webhooks/retention-pending-override`

Where `PUT /config` names `inbound_pending_retention_days`, when the `inbound-delivery-cleanup` job runs, the server MUST remove each unhandled delivery that arrived more than that many days before.

**Tests:** `compliance/inbound-retention.test.ts › keeps a class whose retention is zero, whatever its age`.

### `inbound-webhooks/retention-config`

When `PUT /config` names `inbound_handled_retention_days` or `inbound_pending_retention_days` as an integer from 0 through 36500, the server MUST answer it at `GET /config` until a later `PUT /config` leaves it out.

**Reason:** any other value is refused as `housekeeping/retention-days-range` says.

**Tests:** `compliance/inbound-webhooks.test.ts › round trips retention overrides and refuses invalid values`.

### `inbound-webhooks/retention-within-kept`

When the `inbound-delivery-cleanup` job runs, the server MUST NOT remove a delivery that is within its retention.

**Tests:** `compliance/inbound-retention.test.ts › removes handled deliveries seven days after they were handled and pending ones thirty days after they arrived, and keeps the rest`, `› ages each class by the retention the instance names for it, and by the default for one it does not`.

### `inbound-webhooks/retention-zero-keeps`

Where the retention of handled deliveries or of unhandled ones is 0, when the `inbound-delivery-cleanup` job runs, the server MUST NOT remove a delivery of that kind by age.

**Reason:** a retention of 0 keeps a kind whatever its age, and it does not lift the retained limits of `inbound-webhooks/retained-limit-holds-without-expiry`.

**Tests:** `compliance/inbound-retention.test.ts › keeps a class whose retention is zero, whatever its age`.

## The cleanup job

`inbound-delivery-cleanup` is one of the jobs `housekeeping.md` lists, and a caller with `instance.maintain` runs it with `POST /housekeeping/inbound-delivery-cleanup/run`.

### `inbound-webhooks/cleanup-result`

When a run of `inbound-delivery-cleanup` finishes, the server MUST answer the run's `result` with `deleted`, the number of deliveries it removed, `remaining`, whether deliveries past their retention are left, `released`, the number of held deliveries it offered to their connector, and `rejected`, the number of held deliveries it marked rejected.

**Tests:** `compliance/inbound-retention.test.ts › removes handled deliveries seven days after they were handled and pending ones thirty days after they arrived, and keeps the rest`, `› removes at most 500 deliveries in a pass, the oldest first, and says that work remains`, `compliance/inbound-receipt.test.ts › holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest`.

### `inbound-webhooks/cleanup-batch`

When a run of `inbound-delivery-cleanup` finds more than 500 deliveries past their retention, the server MUST remove at most 500 of them.

**Reason:** a run is bounded so that a large backlog of expired deliveries is not drained in one unbroken write.

**Tests:** `compliance/inbound-retention.test.ts › removes at most 500 deliveries in a pass, the oldest first, and says that work remains`.

### `inbound-webhooks/cleanup-oldest-first`

When a run of `inbound-delivery-cleanup` removes deliveries, the server MUST remove the oldest first, by the time each one's age is counted from.

**Tests:** `compliance/inbound-retention.test.ts › removes at most 500 deliveries in a pass, the oldest first, and says that work remains`.

### `inbound-webhooks/cleanup-remaining`

When deliveries past their retention are left after a run of `inbound-delivery-cleanup`, the server MUST answer `remaining` `true`.

**Tests:** `compliance/inbound-retention.test.ts › removes at most 500 deliveries in a pass, the oldest first, and says that work remains`.

### `inbound-webhooks/cleanup-resumes`

When a later run of `inbound-delivery-cleanup` finds deliveries past their retention that an earlier run left, the server MUST remove them.

**Tests:** `compliance/inbound-retention.test.ts › removes at most 500 deliveries in a pass, the oldest first, and says that work remains`.

### `inbound-webhooks/cleanup-removes-body`

When the server removes a delivery by age, the server MUST remove its body, so that `GET /connectors/{id}/deliveries/{delivery_id}/body` answers `404`.

**Tests:** `compliance/inbound-retention.test.ts › removes handled deliveries seven days after they were handled and pending ones thirty days after they arrived, and keeps the rest`.

### `inbound-webhooks/cleanup-byte-target`

When the deliveries past their retention charge more than 33554432 bytes together, the server MUST remove in one run the oldest of them, in order, up to the last whose charge keeps the run's total at most 33554432 bytes.

**Tests:** `compliance/inbound-retention.test.ts › removes in one pass no more of the oldest than 32 MiB of their charges, taking a set of exactly 32 MiB`.

### `inbound-webhooks/cleanup-first-progresses`

When the oldest delivery past its retention alone charges more than 33554432 bytes, the server MUST remove it in a run.

**Reason:** a delivery larger than the byte target would otherwise never be removed.

**Tests:** `compliance/inbound-retention.test.ts › removes a delivery that alone charges more than 32 MiB, the oldest of those past their retention`.

### `inbound-webhooks/cleanup-rollback`

If a run of `inbound-delivery-cleanup` fails while it removes deliveries, then the server MUST keep every delivery it was removing, with its body.

**Tests:** `compliance/inbound-faults.test.ts › keeps every delivery it was removing, with its body, and removes them on the run after`.

### `inbound-webhooks/cleanup-interval`

The server MUST list `inbound-delivery-cleanup` with an `interval_seconds` of 60.

**Tests:** `compliance/inbound-retention.test.ts › lists inbound-delivery-cleanup every 60000 milliseconds`.

## What the server writes to its log

An address is a credential, so a log that anyone can read must not hold one.

### `inbound-webhooks/log-address-redacted`

When the server logs a request to an inbound address, the server MUST write its path as `/inbound/****` and the last four characters of the address.

**Tests:** `compliance/inbound-logs.test.ts › writes no address, header, query or body of a receipt, where another door's path is written`, `compliance/inbound-rate-limit.test.ts › writes the address of a request the window refuses as it writes any other, redacted`.

### `inbound-webhooks/log-address-hidden`

When the server logs a request to an inbound address, the server MUST NOT write any character of the address but its last four, whatever the case of `/inbound/` in the request, whether a delivery was stored or refused.

**Tests:** `compliance/inbound-logs.test.ts › writes no address, header, query or body of a receipt, where another door's path is written`, `compliance/inbound-rate-limit.test.ts › writes the address of a request the window refuses as it writes any other, redacted`.

### `inbound-webhooks/log-no-content`

When the server logs a request to an inbound address, the server MUST NOT write a header, the query string or the body of the request.

**Tests:** `compliance/inbound-logs.test.ts › writes no address, header, query or body of a receipt, where another door's path is written`.

### `inbound-webhooks/request-id-own`

When a request to an inbound address carries an `X-Request-ID` header, the server MUST answer with an `X-Request-ID` of its own.

**Reason:** an inbound sender is not a Marfa client, and its headers are content (`inbound-webhooks/log-no-content`).

**Tests:** `compliance/inbound-logs.test.ts › writes no address, header, query or body of a receipt, where another door's path is written`, `compliance/inbound-faults.test.ts › keeps the address, headers, query and body out of every report when the statement storing its metadata fails`.

### `inbound-webhooks/trace-headers-not-written`

When a request to an inbound address carries an `X-Request-ID`, `traceparent`, `tracestate` or `baggage` header, the server MUST NOT write its value to its log, a span, a telemetry record or an error report.

**Reason:** a sender chooses these values, and they are as much its content as any other header.

**Tests:** `compliance/inbound-logs.test.ts › writes no address, header, query or body of a receipt, where another door's path is written`, `compliance/inbound-faults.test.ts › keeps the address, headers, query and body out of every report when the statement storing its metadata fails`, `› keeps the address, headers, query and body out of every report when the statement storing its body fails`.

### `inbound-webhooks/fault-keeps-content`

If storing a receipt fails on a database fault, then the server MUST NOT carry the address, a header, the query string or the body of the receipt in its log, in what needs the owner's attention, in telemetry, on a span or in error tracking.

**Reason:** `errors/report-log-values` keeps the values a failed statement was bound to out of a report, and a receipt's address and content are among them.

**Tests:** `compliance/inbound-faults.test.ts › keeps the address, headers, query and body out of every report when the statement storing its metadata fails`, `compliance/inbound-faults.test.ts › keeps the address, headers, query and body out of every report when the statement storing its body fails`.

### `inbound-webhooks/contention`

If a receipt cannot get the store's write lock within the instance's write wait, then the server MUST answer `503 write_contention`, as `errors/contention` says of a write.

**Reason:** a sender records the refusal as a failed delivery and sends it again.

**Tests:** `compliance/write-contention.test.ts › refuses an inbound receipt 503 write_contention and stores nothing, then takes the same receipt once the lock is gone`.

## The order of checks

Where one request meets two refusals, each rule below names the refusal the request is told first.

### `inbound-webhooks/order-address-first`

If a request posts to an address no live endpoint holds, then the server MUST answer `404 not_found`, whether the endpoint's window is spent, its registration's backlog is full or the request declares a length over the limit.

**Reason:** an address that is not live is told nothing about the instance's state.

**Tests:** `compliance/inbound-check-order.test.ts › answers an address no live endpoint holds 404 before the backlog and the declared length`, `compliance/inbound-rate-limit.test.ts › answers an address no live endpoint holds 404 before the rate window`.

### `inbound-webhooks/order-window-before-backlog`

While the limiter is on, if a request is past an endpoint's window and its registration's backlog of deliveries is full, then the server MUST answer `429 rate_limited`.

**Tests:** `compliance/inbound-rate-limit.test.ts › answers the rate window's 429 before the backlog's 503`.

### `inbound-webhooks/order-backlog-before-length`

If a request declares a `Content-Length` over the limit and its registration already holds `inbound_backlog_deliveries` unhandled deliveries, then the server MUST answer `503 inbound_unavailable`.

**Tests:** `compliance/inbound-check-order.test.ts › answers a full backlog 503 before a declared length over the limit`.

### `inbound-webhooks/order-length-before-capacity`

If a request declares a `Content-Length` over the limit while its registration's unhandled bodies hold `inbound_backlog_bytes` bytes or the registration retains `inbound_retained_deliveries` deliveries or `inbound_retained_bytes` bytes, then the server MUST answer `413 request_too_large`.

**Reason:** of the bounds on what a registration holds, a declared length over the limit is told its 413 after the count of unhandled deliveries only. For a declared length within the limit, the other bounds are judged before the body is read and again as it is stored; where the server checks the delivery's signature (`inbound-webhooks/signature-invalid`), they are judged only as it is stored, because only then does the server know whether it stores the delivery or declines it.

**Tests:** `compliance/inbound-check-order.test.ts › answers a declared length over the limit 413 before the backlog's bytes and the retained capacity's 503`.

### `inbound-webhooks/order-length-before-timeout`

If a request declares a `Content-Length` over the limit and sends none of the body, then the server MUST answer `413 request_too_large` and not `408 request_timeout`.

**Tests:** `compliance/inbound-check-order.test.ts › answers a declared length over the limit 413 before the body's 408`.

### `inbound-webhooks/order-limit-before-in-flight`

If the same part of a body takes it past the limit as it is read and would also take the bytes in flight past their limit, then the server MUST answer `413 request_too_large`.

**Tests:** `compliance/inbound-check-order.test.ts › answers a body read past the limit 413 before the bytes in flight's 503`.

## Source continuity

### `inbound-webhooks/source-binding`

When a key registers a connector, the server MUST expose all endpoints and retained deliveries for the key's own `source` through that registration.

**Reason:** claimed sources do not establish inbound ownership. Inbound queues are operational state, and an archive carries none of it (`archive/archive-no-inbound`).

**Tests:** `compliance/inbound-source-continuity.test.ts › survives an interrupted successor registration and a discarded committed reply on the same database`.

### `inbound-webhooks/source-takeover-preserves`

When a successor key registers for the same source, the server MUST preserve every retained endpoint and delivery, including retired endpoints and handled deliveries, with their IDs, address tokens, labels, timestamps, bodies, outcomes and duplicate history unchanged.

**Tests:** `compliance/inbound-source-continuity.test.ts › survives an interrupted successor registration and a discarded committed reply on the same database`.

### `inbound-webhooks/source-current-endpoint-id`

When an endpoint is returned through the current registration, the server MUST give its `connector_id` as that registration's ID.

**Tests:** `compliance/inbound-source-continuity.test.ts › survives an interrupted successor registration and a discarded committed reply on the same database`.

### `inbound-webhooks/source-old-registration-empty`

When a successor registration takes over a source, the server MUST expose none of that source's endpoints or deliveries through the old registration.

**Tests:** `compliance/inbound-source-continuity.test.ts › survives an interrupted successor registration and a discarded committed reply on the same database`.

### `inbound-webhooks/source-old-delete-keeps`

When an old registration is removed after source takeover, the server MUST preserve the source's endpoints and retained deliveries.

**Tests:** `compliance/inbound-source-continuity.test.ts › survives an interrupted successor registration and a discarded committed reply on the same database`.

### `inbound-webhooks/source-current-delete-clears`

When the current registration for a source is removed, the server MUST remove that source's endpoints and retained deliveries, including their bodies.

**Tests:** `compliance/inbound-source-continuity.test.ts › survives an interrupted successor registration and a discarded committed reply on the same database`.

### `inbound-webhooks/rebind-arriving-stored`

When another registration of an endpoint's source binds while a body is arriving at the endpoint's address, and a live unexpired key holds that source as its own when the server stores the delivery, the server MUST store the delivery.

**Reason:** a connector host mints its connector a new key on every update, and the new key registers when the connector starts. A sender does not retry a delivery the address refused, so refusing one that arrived meanwhile would lose it.

**Tests:** `compliance/inbound-source-continuity.test.ts › stores a body that arrives while the source is registered again, and refuses one only when no live key holds the source`, `compliance/inbound-receipt.test.ts › stores a delivery whose write waits while the successor registers, and lists it once`.

### `inbound-webhooks/rebind-listed-once`

When the server stores a delivery that arrived while another registration of its source bound, the server MUST list that delivery once to the registration that holds the source.

**Tests:** `compliance/inbound-source-continuity.test.ts › stores a body that arrives while the source is registered again, and refuses one only when no live key holds the source`, `compliance/inbound-receipt.test.ts › stores a delivery whose write waits while the successor registers, and lists it once`.

### `inbound-webhooks/arriving-unheld-not-found`

If no live unexpired key holds an endpoint's source as its own when the server would store a body that arrived at the endpoint's address, then the server MUST answer `404 not_found`.

**Tests:** `compliance/inbound-source-continuity.test.ts › stores a body that arrives while the source is registered again, and refuses one only when no live key holds the source`.

### `inbound-webhooks/arriving-unheld-no-receipt`

If no live unexpired key holds an endpoint's source as its own when the server would store a body that arrived at the endpoint's address, then the server MUST NOT store a delivery for that request.

**Tests:** `compliance/inbound-source-continuity.test.ts › stores a body that arrives while the source is registered again, and refuses one only when no live key holds the source`.

### `inbound-webhooks/source-limits-preserved`

When a source's registration changes, the server MUST keep its endpoint rate windows, source capacity accounting, stored receipt charges and retention ages unchanged.

**Tests:** `compliance/inbound-rate-limit.test.ts › keeps the endpoint's window when a successor key takes its source over`, `compliance/inbound-source-continuity.test.ts › keeps source endpoint and retained capacity across registration replacement`.
