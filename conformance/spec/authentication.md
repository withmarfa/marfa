# Authentication

## Owner passkeys

### `authentication/passkey-register`

When the owner submits a valid WebAuthn registration with user verification from the instance's origin with a browser session authenticated within fifteen minutes, the server MUST register the passkey for that owner.

**Tests:** `compliance/passkeys.test.ts › registers and lists independent owner credentials`.

### `authentication/passkey-options-post`

The server MUST serve passkey options only to `POST /auth/passkeys/registration/options` and `POST /auth/passkeys/sign-in/options`.

**Reason:** Asking for options replaces the browser's challenge cookie.

**Tests:** `compliance/passkeys.test.ts › gives passkey options only to a POST, answers a registration 201 with the passkey, and a passkey sign-in with only ok and its session cookie`.

### `authentication/passkey-register-answer`

When `POST /auth/passkeys/registration` registers a passkey, the server MUST answer `201` with only the passkey's `id`, `name`, `created_at` and `last_used_at`.

**Tests:** `compliance/passkeys.test.ts › gives passkey options only to a POST, answers a registration 201 with the passkey, and a passkey sign-in with only ok and its session cookie`.

### `authentication/passkey-sign-in-answer`

When `POST /auth/passkeys/sign-in` signs the owner in, the server MUST answer `200` with only `{"ok": true}`.

**Tests:** `compliance/passkeys.test.ts › gives passkey options only to a POST, answers a registration 201 with the passkey, and a passkey sign-in with only ok and its session cookie`.

### `authentication/passkey-list`

When the owner's browser session, a caller holding `sign_ins.manage` or the private local command lists `GET /owner/passkeys`, the server MUST return every registered owner passkey with only `id`, nullable `name`, UTC `created_at` and nullable UTC `last_used_at`, oldest first, with `next_cursor: null`.

**Tests:** `compliance/passkeys.test.ts › registers and lists independent owner credentials`.

### `authentication/passkey-session`

When a registered owner passkey verifies a fresh challenge for the configured origin and relying party with user verification, the server MUST issue an owner browser session.

**Tests:** `compliance/passkeys.test.ts › registers and lists independent owner credentials`.

### `authentication/passkey-sign-in-offered`

When the owner has a passkey for the instance's sign-in address, the server MUST offer sign-in with a passkey in the sign-in form that `GET /auth/sign-in` renders.

**Tests:** `compliance/passkeys.test.ts › offers a passkey on the sign-in page, and names one when an owner is told to wait, once the owner has one for this address`.

### `authentication/passkey-sign-in-not-offered`

While the owner has no passkey for the instance's sign-in address, the server MUST NOT offer sign-in with a passkey in the sign-in form that `GET /auth/sign-in` renders.

**Reason:** A button that cannot work sends a person down a path that ends in an error. A passkey belongs to the address it was made for, so one made for another address does not count.

**Tests:** `compliance/passkeys.test.ts › offers no passkey on the sign-in page, nor names one when an owner is told to wait, until the owner has one`, `› offers no passkey once the sign-in address has moved to a host the passkey was not made for`.

### `authentication/passkey-wait-line`

When the sign-in page says the owner has made too many attempts and the owner has a passkey for the instance's sign-in address, the server MUST end the line with "or use a passkey".

**Tests:** `compliance/passkeys.test.ts › offers a passkey on the sign-in page, and names one when an owner is told to wait, once the owner has one for this address`.

### `authentication/passkey-wait-line-none`

When the sign-in page says the owner has made too many attempts and the owner has no passkey for the instance's sign-in address, the server MUST NOT name a passkey in the line.

**Tests:** `compliance/passkeys.test.ts › offers no passkey on the sign-in page, nor names one when an owner is told to wait, until the owner has one`, `› offers no passkey once the sign-in address has moved to a host the passkey was not made for`, `compliance/sign-in-surface.test.ts › tells a locked-out person how long to wait, in whole minutes rounded up, and names no passkey when the owner has none`.

### `authentication/passkey-wait-line-hidden`

When the sign-in page ends its too-many-attempts line with "or use a passkey", the server MUST send those words in an element marked `hidden`.

**Reason:** The passkey button's group is hidden the same way, and the page's script shows both together, so a browser that cannot use a passkey, or has no script, never reads advice for a button it does not show.

**Tests:** `compliance/passkeys.test.ts › offers a passkey on the sign-in page, and names one when an owner is told to wait, once the owner has one for this address`.

### `authentication/passkey-last-used`

When a registered owner passkey signs the owner in, the server MUST set that passkey's `last_used_at` to the time of the sign-in.

**Tests:** `compliance/passkeys.test.ts › records the last use of only the passkey that signed in, and only when it signed in`.

### `authentication/passkey-last-used-refused`

If a passkey assertion is refused, then the server MUST leave the `last_used_at` of every passkey unchanged.

**Tests:** `compliance/passkeys.test.ts › records the last use of only the passkey that signed in, and only when it signed in`.

### `authentication/passkey-refused`

When a passkey assertion has an invalid signature or names an unregistered credential, the server MUST refuse it without issuing a browser session.

**Tests:** `compliance/passkeys.test.ts › refuses wrong credentials and keeps password attempts independent`.

### `authentication/passkey-challenge-once`

When a passkey authentication challenge has already been consumed by an accepted or refused assertion, the server MUST refuse another assertion using that challenge.

**Tests:** `compliance/passkeys.test.ts › refuses wrong credentials and keeps password attempts independent`, `compliance/passkeys.test.ts › signs in on an unanswered challenge however many others are asked for, and only once`.

### `authentication/passkey-no-live-challenge`

If `POST /auth/passkeys/sign-in` receives an assertion whose challenge is missing, unreadable, ended or already answered, then the server MUST refuse it without waiting for the store's write lock.

**Reason:** Only an answer to a live challenge has something to record, so only that answer waits its turn to write.

**Tests:** `compliance/passkeys.test.ts › refuses an assertion with no live challenge while writes wait for the lock, as one on a live challenge does`.

### `authentication/passkey-challenge-kept`

While a passkey challenge is unanswered and has not expired, the server MUST accept a valid assertion on it, however many challenges other callers have asked for since.

**Reason:** The challenge door takes no credential, so no caller may end a ceremony another caller has under way.

**Tests:** `compliance/passkeys.test.ts › signs in on an unanswered challenge however many others are asked for, and only once`.

### `authentication/passkey-challenge-limit`

Where `rate_limit_enabled` is `true`, if one address has sent thirty `POST /auth/passkeys/sign-in/options` requests in a minute, then the server MUST answer its next one `429` with `Retry-After`.

**Reason:** A challenge needs no credential, and each one answered is recorded for a challenge's life after it would have ended.

**Tests:** `compliance/sign-in-door-limits.test.ts › answers the thirty-first passkey sign-in challenge from one address in a minute 429`.

### `authentication/passkey-password-counters`

When a caller attempts passkey authentication, the server MUST leave password-attempt counters unchanged.

**Tests:** `compliance/passkeys.test.ts › refuses wrong credentials and keeps password attempts independent`.

### `authentication/passkey-password-lock`

While password attempts are locked, the server MUST accept valid owner passkey authentication independently of that lock.

**Tests:** `compliance/passkeys.test.ts › refuses wrong credentials and keeps password attempts independent`.

### `authentication/passkey-removal`

When the owner removes an individual passkey, the server MUST refuse subsequent authentication with that passkey while preserving the owner's other passkeys.

**Tests:** `compliance/passkeys.test.ts › preserves individual removal and other passkeys across restart`.

### `authentication/passkey-restart`

When the server restarts, the server MUST preserve registered passkeys and their removal state.

**Tests:** `compliance/passkeys.test.ts › preserves individual removal and other passkeys across restart`.

### `authentication/passkey-address`

When the server renders the owner's Password and passkeys page, the server MUST explain the secure HTTPS address requirement and the localhost development exception.

**Tests:** `compliance/passkeys.test.ts › registers and lists independent owner credentials`.

### `authentication/passkey-page-rename`

When the server renders the owner's Password and passkeys page, the server MUST give each passkey listed on it a control that renames the passkey through `PATCH /owner/passkeys/{id}`.

**Reason:** a name chosen at registration, or left to the device, is the only way to tell two passkeys apart, and renaming is the repair when it is wrong.

**Tests:** `compliance/passkeys.test.ts › registers and lists independent owner credentials`.

### `authentication/passkey-duplicate`

When a registration names a credential ID already registered on the instance, the server MUST refuse it with `409`.

**Tests:** `compliance/passkeys.test.ts › registers and lists independent owner credentials`.

### `authentication/passkey-permission`

If a request to `GET /owner/passkeys`, `PATCH /owner/passkeys/{id}`, `DELETE /owner/passkeys/{id}` or `GET /owner/passkeys/add-url` carries a key or an app's access token that does not hold `sign_ins.manage`, then the server MUST answer `403 forbidden` with `details.required_scope` `sign_ins.manage`.

**Tests:** `compliance/owner-sign-ins.test.ts › refuses a key and an app's token without sign_ins.manage 403 on every passkey door, and no credential 401`, `compliance/owner-tasks.test.ts › refuses each owner task to a key that lacks its permission, naming the permission`.

### `authentication/passkey-unauthenticated`

If a request to `GET /owner/passkeys`, `PATCH /owner/passkeys/{id}` or `DELETE /owner/passkeys/{id}` carries no credential and no owner browser session, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/passkeys.test.ts › requires owner authority and the instance origin for passkey management`, `compliance/owner-sign-ins.test.ts › refuses a key and an app's token without sign_ins.manage 403 on every passkey door, and no credential 401`.

### `authentication/passkey-origin`

When a foreign origin asks to remove an owner passkey, the server MUST refuse it with `403`.

**Tests:** `compliance/passkeys.test.ts › requires owner authority and the instance origin for passkey management`, `compliance/owner-sign-ins.test.ts › refuses a key and an app's token without sign_ins.manage 403 on every passkey door, and no credential 401`.

### `authentication/passkey-recent-management`

When an owner browser session renames or removes a passkey through `PATCH` or `DELETE /owner/passkeys/{id}`, the server MUST require that the session signed in within fifteen minutes.

**Tests:** `compliance/passkeys.test.ts › requires owner authority and the instance origin for passkey management`, `compliance/confirm-sign-in.test.ts › refuses a rename and a removal from a session created more than fifteen minutes ago, and a recent session makes both`, `› lets a rename ten minutes after the sign-in pass without asking to sign in again`, `› lets a rename through at exactly fifteen minutes after the sign-in and refuses it one millisecond later`.

### `authentication/passkey-rename`

When an authorized caller submits a passkey name, the server MUST trim its ends and accept it only when it is nonempty, at most 200 characters, and free of control and bidirectional formatting characters, with no other body fields.

**Tests:** `compliance/passkeys.test.ts › renames safely through owner and private local authority`.

### `authentication/passkey-registration-name`

When an authorized caller registers a passkey with a name that `authentication/passkey-rename` would refuse, the server MUST return `400` with `validation_error` before it stores the passkey.

**Tests:** `compliance/passkeys.test.ts › refuses a passkey name at registration by the rename rule`.

### `authentication/passkey-management-not-found`

When an authorized caller renames or removes a missing, foreign, or removed passkey ID, the server MUST return `404` with `passkey_not_found`.

**Tests:** `compliance/passkeys.test.ts › renames safely through owner and private local authority`.

### `authentication/passkey-management-atomic`

When the owner renames or removes a passkey, the server MUST leave every other passkey as it was.

**Tests:** `compliance/passkeys.test.ts › renames safely through owner and private local authority`.

### `authentication/passkey-add-url`

When a caller holding `sign_ins.manage` requests `GET /owner/passkeys/add-url`, the server MUST return the configured-origin sign-in URL with `prompt=login` and `return_to=/auth/owner/passkeys` without issuing credentials or setup proof.

**Tests:** `compliance/passkeys.test.ts › renames safely through owner and private local authority`, `compliance/owner-tasks.test.ts › lets a key holding each permission do each owner task`.

## Confirming a stale sign-in

A change that needs a sign-in from the last fifteen minutes is refused to an older browser session, and the page asks the owner to confirm it's them in a dialog and then sends the change once more. `POST /auth/confirm` is the one door that answers the dialog. It takes the owner's password or a passkey assertion and nothing else, because the account is the signed-in session's owner. It renews recency by replacing the session: the new session is created now, so a session is recent exactly when it was created in the last fifteen minutes.

### `authentication/recent-refusal`

If a change that needs a sign-in from the last fifteen minutes comes from an owner browser session created more than fifteen minutes ago, or dated later than the server's clock, then the server MUST answer `403 forbidden` with `needs` set to `recent_sign_in` in the `error` object's `details`.

**Reason:** A page recognizes this refusal by its detail to open the dialog, so every door that needs a recent sign-in refuses alike, and its message is free to change. A session dated later than the clock, which a clock set back leaves, is no evidence that the owner signed in within fifteen minutes, and `POST /auth/confirm` gives the owner a session dated now.

**Tests:** `compliance/confirm-sign-in.test.ts › replaces a stale session with a new one, so the change that was refused runs`, `› refuses a passkey registration from a stale session`, `› refuses a session dated later than the clock until the owner confirms, and then lets the change run`.

### `authentication/confirm-replaces`

When a signed-in owner's browser session sends `POST /auth/confirm` with the owner's password or with a passkey assertion of the owner, the server MUST answer `200` and set a browser session created at the moment of the confirmation.

**Reason:** Recency is the age of the session, so renewing it is making a new one. There is no second timestamp to disagree with the first.

**Tests:** `compliance/confirm-sign-in.test.ts › replaces a stale session with a new one, so the change that was refused runs`, `› dates the new session from the confirmation, so it goes stale fifteen minutes after it`, `› replaces a stale session when the owner's passkey signs`.

### `authentication/confirm-ends-old`

When the server sets the session a confirmation made, the server MUST end the session that sent the confirmation in the same step.

**Tests:** `compliance/confirm-sign-in.test.ts › replaces a stale session with a new one, so the change that was refused runs`.

### `authentication/sign-in-ends-held`

When a sign-in with a password or a passkey opens a browser session and its request carries the cookie of an earlier live session, the server MUST end the earlier session in the same step.

**Reason:** The new session's cookie takes the place of the earlier one, so no browser holds the earlier session, which would otherwise stay in the owner's list of sign-ins and accept a copy of its cookie for a week after its last use.

**Tests:** `compliance/confirm-sign-in.test.ts › ends the session a browser held when it signs in again with the password, and no other browser's`, `› ends the session a browser held when it signs in again with a passkey, and no other browser's`.

### `authentication/confirm-wrong-password`

If the password sent to `POST /auth/confirm` is wrong, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/confirm-sign-in.test.ts › answers a wrong password 401 and leaves the session as it was`.

### `authentication/confirm-wrong-password-field`

If the server judges the password sent to `POST /auth/confirm` and finds it wrong, then the server MUST answer with a JSON error envelope whose `details.field` is `password`.

**Reason:** A page tells a wrong password apart from an ended session, which is also `401 unauthorized`, and asks for the password again only for the first.

**Tests:** `compliance/confirm-sign-in.test.ts › answers a wrong password 401 and leaves the session as it was`.

### `authentication/confirm-lanes`

When a request to `POST /auth/confirm` carries a password, the server MUST count it against the attempt windows of a password sign-in to the owner's account from the same address.

**Reason:** The dialog would otherwise be a way round the lockout.

**Tests:** `compliance/confirm-sign-in.test.ts › counts a confirmation in the lane a password sign-in counts in, and answers the lockout with the wait`.

### `authentication/confirm-locked`

If the attempt windows `authentication/confirm-lanes` names are spent, then the server MUST answer `429 rate_limited` with a `Retry-After` of the whole seconds that `retry_after_seconds` holds when the sign-in form is refused by the same windows, without judging the password.

**Tests:** `compliance/confirm-sign-in.test.ts › counts a confirmation in the lane a password sign-in counts in, and answers the lockout with the wait`.

### `authentication/password-credential-limit`

If a hundred passwords for the owner without a known device cookie have been counted in an hour, counting password sign-in attempts at the owner's username and passwords sent to `POST /auth/confirm`, `POST /auth/owner/password` and `PUT /owner/password`, then the server MUST answer the next password sent to one of those three doors without a known device cookie `429 rate_limited` with `Retry-After`, without judging the password.

**Reason:** Every password tried for the owner from a browser the server does not know stays within one hundred an hour, whichever door it comes by, so a wrong current password spends the count a wrong password at sign-in spends. A right password that acts is taken back, so the owner's own confirmations and changes spend nothing while the count has room. While it is spent, a known device and a passkey still confirm the owner.

**Tests:** `compliance/owner-password.test.ts › counts the passwords the doors that need the owner's credential judge in the hundred an hour at the owner's username`.

### `authentication/confirm-wrong-password-audit`

When the server refuses `POST /auth/confirm` because the password is wrong, the server MUST already hold an `auth.sign_in.failed` audit record of the refusal with `resource_type` `owner`, `details.method` `password` and `details.reason` `invalid_credentials`, readable at `GET /audit`.

**Reason:** A wrong password at the confirmation is a password attempt, and the audit log records it as it records a refused password sign-in.

**Tests:** `compliance/confirm-sign-in.test.ts › records a refused confirmation in the audit log as a refused password sign-in, with its reason`.

### `authentication/confirm-locked-audit`

When the server refuses `POST /auth/confirm` because the attempt windows `authentication/confirm-lanes` names are spent, and is not writing the record of another such refusal, has not finished a write of the record of a confirmation it answered `429` in the fifteen minutes before that committed or whose outcome it could not tell, and has not had such a write fail in the minute before, the server MUST already hold an `auth.sign_in.failed` audit record of the refusal with `resource_type` `owner`, `details.method` `password` and `details.reason` `too_many_attempts`, readable at `GET /audit`.

**Tests:** `compliance/confirm-sign-in.test.ts › records a refused confirmation in the audit log as a refused password sign-in, with its reason`.

### `authentication/confirm-locked-audit-once`

While fewer than fifteen minutes have passed since the server, in its current run, finished a write of the record of a `POST /auth/confirm` it answered `429`, and that write committed or its outcome could not be told, the server MUST NOT write an audit record of another confirmation it answers `429`.

**Reason:** A refusal by a limit judges no password, so one record in fifteen minutes tells the owner the limit is refusing, and a wrong password is still recorded each time by `authentication/confirm-wrong-password-audit`.

**Tests:** `compliance/confirm-sign-in.test.ts › records a refused confirmation in the audit log as a refused password sign-in, with its reason`.

### `authentication/confirm-passkey-audit`

When the server refuses a passkey assertion sent to `POST /auth/confirm` for a passkey registered to the owner, the server MUST already hold an `auth.sign_in.failed` audit record of the refusal with `resource_type` `passkey`, the passkey's ID as `resource_id` and `details.method` `passkey`, readable at `GET /audit`.

**Reason:** The audit log records a refused passkey at the confirmation as it records a refused passkey sign-in.

**Tests:** `compliance/confirm-sign-in.test.ts › records a refused passkey confirmation in the audit log as a refused passkey sign-in`.

### `authentication/confirm-audit-actor`

When the server records a refused confirmation in the audit log, the server MUST record the browser session that sent it as the entry's `actor`.

**Reason:** Unlike a sign-in, a confirmation comes from a signed-in session, and `events/audit-actor-snapshot` names the sign-in that acted.

**Tests:** `compliance/confirm-sign-in.test.ts › records a refused confirmation in the audit log as a refused password sign-in, with its reason`, `› records a refused passkey confirmation in the audit log as a refused passkey sign-in`.

### `authentication/confirm-audit-no-password`

When the server records a refused confirmation in the audit log, the server MUST NOT write the password the request sent into the entry.

**Tests:** `compliance/confirm-sign-in.test.ts › records a refused confirmation in the audit log as a refused password sign-in, with its reason`.

### `authentication/confirm-refused-keeps`

If the server refuses a confirmation, then the server MUST leave the session that sent it live with its sign-in time unchanged.

**Reason:** Using a session renews its idle expiry and may send its own cookie again, but a refusal never makes a newer session, so a stale session stays stale.

**Tests:** `compliance/confirm-sign-in.test.ts › answers a wrong password 401 and leaves the session as it was`, `› counts a confirmation in the lane a password sign-in counts in, and answers the lockout with the wait`, `› refuses a passkey that is not registered to the signed-in owner, and leaves the session as it was`.

### `authentication/confirm-names-no-account`

If a request carrying a live owner browser session sends `POST /auth/confirm` with a body that names a username, holds both a password and a passkey assertion, or holds neither, then the server MUST answer `400 validation_error` without replacing that session.

**Reason:** The account is the signed-in session's owner. A body cannot name another.

**Tests:** `compliance/confirm-sign-in.test.ts › refuses a body that names a username, both proofs, or neither, and replaces nothing`.

### `authentication/confirm-passkey-owner`

If a passkey assertion sent to `POST /auth/confirm` is not for a passkey registered to the signed-in session's user, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/confirm-sign-in.test.ts › refuses a passkey that is not registered to the signed-in owner, and leaves the session as it was`.

### `authentication/confirm-needs-session`

If a request to `POST /auth/confirm` carries no live owner browser session, whatever its body or origin, or carries a bearer key, then the server MUST answer `401 unauthorized` with no `details.field` and without making a session.

**Tests:** `compliance/confirm-sign-in.test.ts › is refused with no cookie, with an ended session, and with a key`.

### `authentication/confirm-origin`

If a request to `POST /auth/confirm` carries a live owner browser session and comes from an origin other than the instance's, then the server MUST answer `403 forbidden` without making a session.

**Tests:** `compliance/confirm-sign-in.test.ts › is refused from another origin, and sets no session`.

### `authentication/passkey-register-recent`

If a browser session created more than fifteen minutes ago asks for passkey registration options or submits a registration, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/confirm-sign-in.test.ts › refuses a passkey registration from a stale session`.

## Changing the password

The passkeys page changes the owner's password through `POST /auth/owner/password`, which takes the current password and the new one. The account is the signed-in session's owner. A wrong current password is a password attempt like any other. The page's form, sent without script, asks for HTML and is sent back to the page with what happened.

### `authentication/password-change`

When the server changes the owner's password through `POST /auth/owner/password`, the server MUST from then on accept the new password and refuse the replaced one at password sign-in.

**Tests:** `compliance/owner-pages.test.ts › changes the password, so the new one signs in and the old one does not`, `› sends the page's form back to the page, saying the password changed or what was wrong`.

### `authentication/password-change-json-status`

While the attempt windows `authentication/password-change-lanes` names have room, when a signed-in owner's browser session sends `POST /auth/owner/password` with no `Accept` that names `text/html` ahead of any `application/json`, with the owner's current password as `current_password` and a new password of 8 to 128 characters as `new_password`, the server MUST answer `200`.

**Reason:** The page's form, sent without script, asks for HTML and is answered `303` (`authentication/password-change-page`).

**Tests:** `compliance/owner-pages.test.ts › changes the password, so the new one signs in and the old one does not`.

### `authentication/password-change-form`

When a request to `POST /auth/owner/password` sends the fields `current_password` and `new_password` as `application/x-www-form-urlencoded`, with no `Accept` that names `text/html` ahead of any `application/json`, the server MUST answer it as it answers the same fields sent as JSON.

**Tests:** `compliance/owner-pages.test.ts › changes the password, so the new one signs in and the old one does not`.

### `authentication/password-change-page`

When a request to `POST /auth/owner/password` sends `current_password`, `new_password` and `confirm_password` as `application/x-www-form-urlencoded`, with an `Accept` that names `text/html` and does not name `application/json` before it, and the server changes the password, the server MUST answer `303` with `Location` `/auth/owner/passkeys?changed=1`.

**Reason:** A browser without script follows the redirect back to the passkeys page, which says the password changed.

**Tests:** `compliance/owner-pages.test.ts › sends the page's form back to the page, saying the password changed or what was wrong`.

### `authentication/password-change-page-problem`

If a request to `POST /auth/owner/password` sends no field but `current_password`, `new_password` and `confirm_password`, as `application/x-www-form-urlencoded`, with an `Accept` that names `text/html` and does not name `application/json` before it, carries a live owner browser session from the instance's origin, and has one of six problems, then the server MUST answer `303` with a `Location` of `/auth/owner/passkeys` whose `problem` names the first of them in this order: `current_missing` for an empty current password or one longer than 1024 characters, `new_too_short` for a new password shorter than 8 characters, `new_too_long` for one longer than 128, `not_the_same` for a `confirm_password` that differs from `new_password`, `too_many_attempts`, with the wait in seconds as `retry_after_seconds`, for spent attempt windows, and `current_not_right` for a wrong current password.

**Reason:** The page names the problem under the field it is about, and a browser without script has no other way to be told.

**Tests:** `compliance/owner-pages.test.ts › sends the page's form back to the page, saying the password changed or what was wrong`.

### `authentication/password-change-keeps-session`

When the server changes the owner's password through `POST /auth/owner/password`, the server MUST keep the browser session that sent the change live.

**Reason:** The person who changed the password is the one in front of this browser, and the page they are on stays usable.

**Tests:** `compliance/owner-pages.test.ts › changes the password, so the new one signs in and the old one does not`.

### `authentication/password-change-ends-others`

When the server changes the owner's password through `POST /auth/owner/password`, the server MUST end every other browser session of the owner in the same step.

**Reason:** A password is changed when it may be known to someone else, and a browser they signed in with it would otherwise stay signed in.

**Tests:** `compliance/owner-pages.test.ts › changes the password, so the new one signs in and the old one does not`.

### `authentication/password-change-keeps-apps`

When the server changes the owner's password through `POST /auth/owner/password`, the server MUST preserve every key and every connected app's access tokens, refresh grants and consent.

**Tests:** `compliance/browser-sessions.test.ts › a password change ends the other browsers and keeps apps connected`.

### `authentication/password-change-rules`

If the new password sent to `POST /auth/owner/password` by a request with no `Accept` that names `text/html` ahead of any `application/json` is shorter than 8 or longer than 128 characters, then the server MUST answer `400 validation_error` and keep the current password.

**Reason:** A changed password is held to the rule the claim and the recovery hold a new password to.

**Tests:** `compliance/owner-pages.test.ts › refuses a new password the claim would refuse, and one with no current password, and keeps the password`.

### `authentication/password-change-wrong`

If the current password sent to `POST /auth/owner/password` by a request with no `Accept` that names `text/html` ahead of any `application/json` is wrong, then the server MUST answer `401 unauthorized` and keep the current password.

**Tests:** `compliance/owner-pages.test.ts › answers a wrong current password 401 and changes nothing`.

### `authentication/password-change-wrong-field`

If the server judges the current password sent to `POST /auth/owner/password` by a request with no `Accept` that names `text/html` ahead of any `application/json` and finds it wrong, then the server MUST answer with a JSON error envelope whose `details.field` is `current_password`.

**Reason:** A page tells a wrong current password apart from an ended session, which is also `401 unauthorized`, and asks for the current password again only for the first.

**Tests:** `compliance/owner-pages.test.ts › answers a wrong current password 401 and changes nothing`.

### `authentication/password-change-current-cap`

If the current password sent to `POST /auth/owner/password` is empty or longer than 1024 characters, then the server MUST NOT count it against the attempt windows of a password sign-in.

**Reason:** No password the server sets is that long, so judging one would spend an attempt, and the work of hashing it, on a guess that cannot be right.

**Tests:** `compliance/owner-pages.test.ts › refuses an empty current password and one longer than any the server sets without counting either, as JSON and from the page's form`.

### `authentication/password-change-wrong-audit`

When the server refuses `POST /auth/owner/password` because the current password is wrong, the server MUST already hold an `auth.sign_in.failed` audit record of the refusal with `resource_type` `owner`, `details.method` `password` and `details.reason` `invalid_credentials`, readable at `GET /audit`.

**Reason:** A wrong current password is a password attempt, and the audit log records it as it records a refused password sign-in.

**Tests:** `compliance/owner-pages.test.ts › records a refused change in the audit log as a refused password sign-in, with its reason`.

### `authentication/password-change-lanes`

When the server judges the current password a request to `POST /auth/owner/password` carries, the server MUST count it against the attempt windows of a password sign-in to the owner's account from the same address.

**Reason:** The form would otherwise be a way round the lockout, with a stolen browser session to guess from.

**Tests:** `compliance/owner-pages.test.ts › counts a wrong current password where a password sign-in counts, and refuses a locked owner with the wait`.

### `authentication/password-change-locked`

If the attempt windows `authentication/password-change-lanes` names are spent, then the server MUST answer a request to `POST /auth/owner/password` with no `Accept` that names `text/html` ahead of any `application/json` with `429 rate_limited` and a `Retry-After` of the whole seconds that `retry_after_seconds` holds when the sign-in form is refused by the same windows, without judging the current password or changing the password.

**Tests:** `compliance/owner-pages.test.ts › counts a wrong current password where a password sign-in counts, and refuses a locked owner with the wait`.

### `authentication/password-change-locked-audit`

When the server refuses `POST /auth/owner/password` because the attempt windows `authentication/password-change-lanes` names are spent, and is not writing the record of another such refusal, has not finished a write of the record of a password change it answered `429` in the fifteen minutes before that committed or whose outcome it could not tell, and has not had such a write fail in the minute before, the server MUST already hold an `auth.sign_in.failed` audit record of the refusal with `resource_type` `owner`, `details.method` `password` and `details.reason` `too_many_attempts`, readable at `GET /audit`.

**Tests:** `compliance/owner-pages.test.ts › records a refused change in the audit log as a refused password sign-in, with its reason`.

### `authentication/password-change-locked-audit-once`

While fewer than fifteen minutes have passed since the server, in its current run, finished a write of the record of a `POST /auth/owner/password` it answered `429`, and that write committed or its outcome could not be told, the server MUST NOT write an audit record of another password change it answers `429`.

**Reason:** A refusal by a limit judges no password, so one record in fifteen minutes tells the owner the limit is refusing, and a wrong current password is still recorded each time by `authentication/password-change-wrong-audit`.

**Tests:** `compliance/owner-pages.test.ts › records a refused change in the audit log as a refused password sign-in, with its reason`.

### `authentication/password-change-audit`

When `POST /auth/owner/password` answers `200`, the server MUST already hold an `owner.password.changed` audit record with `resource_type` `owner`, readable at `GET /audit`.

**Tests:** `compliance/owner-pages.test.ts › records a change in the audit log`.

### `authentication/password-change-needs-session`

If a request to `POST /auth/owner/password` carries no live owner browser session, whatever its body or origin, or carries a bearer key, then the server MUST answer `401 unauthorized` with no `details.field` and keep the current password.

**Tests:** `compliance/owner-pages.test.ts › refuses a change with no session, an ended session and a key, 401`.

### `authentication/password-change-origin`

If a request to `POST /auth/owner/password` that carries the owner's browser session comes from an origin other than the instance's, or names no origin, then the server MUST answer `403 forbidden` and keep the current password.

**Tests:** `compliance/owner-pages.test.ts › refuses a change from another origin and from none, 403`.

## Replacing the password with a credential

`PUT /owner/password` makes the same change for a key or an app that holds `sign_ins.manage` and for the private local command, none of which has a browser session. It takes the same two fields and holds the new password to the same rules, and it checks the current password as `POST /auth/owner/password` does, in the same code.

### `authentication/password-replace`

When a request to `PUT /owner/password` carries a credential that holds `sign_ins.manage`, or comes over the private local command, and sends the owner's current password as `current_password` and a new password as `new_password`, the server MUST answer `200` with `{"ok": true}` and from then on accept the new password and refuse the replaced one at password sign-in.

**Tests:** `compliance/owner-password.test.ts › replaces the password through a key holding sign_ins.manage, so the new one signs in and the old one does not`, `compliance/owner-password.test.ts › replaces the password through the private local command with the current password`.

### `authentication/password-replace-ends-browsers`

When the server replaces the owner's password through `PUT /owner/password`, the server MUST end every browser session of the owner in the same step.

**Reason:** The request comes from no browser, so no session is the one in front of the person, and a browser signed in with the replaced password would otherwise stay signed in.

**Tests:** `compliance/owner-password.test.ts › ends every browser session when a key replaces the password, and keeps keys and apps`.

### `authentication/password-replace-keeps-apps`

When the server replaces the owner's password through `PUT /owner/password`, the server MUST preserve every key and every connected app's access tokens, refresh grants and consent.

**Tests:** `compliance/owner-password.test.ts › ends every browser session when a key replaces the password, and keeps keys and apps`.

### `authentication/password-replace-rules`

If the new password sent to `PUT /owner/password` is shorter than 8 or longer than 128 characters, then the server MUST answer `400 validation_error` and keep the current password.

**Reason:** A replaced password is held to the rule the claim, the recovery and the passkeys page hold a new password to.

**Tests:** `compliance/owner-password.test.ts › refuses a new password the claim would refuse, and a body without both passwords, and keeps the password`.

### `authentication/password-replace-fields`

If the body of a request to `PUT /owner/password` lacks `current_password` or `new_password`, then the server MUST answer `400 missing_required_field` and keep the current password.

**Tests:** `compliance/owner-password.test.ts › refuses a new password the claim would refuse, and a body without both passwords, and keeps the password`.

### `authentication/password-replace-wrong`

If the current password sent to `PUT /owner/password` is wrong, then the server MUST answer `401 unauthorized` and keep the current password.

**Tests:** `compliance/owner-password.test.ts › answers a wrong current password 401, records it as a refused password sign-in and changes nothing`.

### `authentication/password-replace-wrong-audit`

When the server refuses `PUT /owner/password` because the current password is wrong, the server MUST already hold an `auth.sign_in.failed` audit record of the refusal with `resource_type` `owner`, `details.method` `password` and `details.reason` `invalid_credentials`, readable at `GET /audit`.

**Reason:** A wrong current password is a password attempt, whichever door it came by.

**Tests:** `compliance/owner-password.test.ts › answers a wrong current password 401, records it as a refused password sign-in and changes nothing`.

### `authentication/password-replace-lanes`

When a request to `PUT /owner/password` carries a current password, the server MUST count it against the attempt windows `authentication/password-change-lanes` names, as a password sign-in to the owner's account from the same address.

**Reason:** A key that holds `sign_ins.manage` would otherwise be a way round the lockout.

**Tests:** `compliance/owner-password.test.ts › counts a wrong current password where a password sign-in counts, and refuses a locked owner with the wait`.

### `authentication/password-replace-locked`

If the attempt windows `authentication/password-replace-lanes` names are spent, then the server MUST answer `429 rate_limited` to `PUT /owner/password` with a `Retry-After` of the whole seconds that `retry_after_seconds` holds when the sign-in form is refused by the same windows, without judging the current password or changing the password.

**Tests:** `compliance/owner-password.test.ts › counts a wrong current password where a password sign-in counts, and refuses a locked owner with the wait`.

### `authentication/password-replace-audit`

When `PUT /owner/password` answers `200`, the server MUST already hold an `owner.password.changed` audit record with `resource_type` `owner`, readable at `GET /audit`.

**Tests:** `compliance/owner-password.test.ts › records a replacement in the audit log`.

### `authentication/password-replace-permission`

If a request to `PUT /owner/password` carries a key or an app's token that does not hold `sign_ins.manage`, then the server MUST answer `403 forbidden` with `details.required_scope` `sign_ins.manage` and keep the current password.

**Tests:** `compliance/owner-password.test.ts › refuses a key without sign_ins.manage, naming the permission, and keeps the password`.

## Where a browser session counts

The owner's browser session is the caller of the sign-in pages and of what they post: setup and its claim (`/setup`, `/setup/exchange` and `/setup/claim`), the root asked for as a page (`GET /`), sign-in (`/auth/sign-in`), `POST /auth/sign-out`, the confirmation dialog's `POST /auth/confirm`, the authorization request and the consent screen (`/oauth/authorize` and `/auth/consent`), device approval (`/auth/device`, `/auth/device/check` and `/auth/device/consent`), the passkey page (`/auth/owner/passkeys`, its password change `POST /auth/owner/password`, the doors under `/auth/passkeys/` and `/owner/passkeys`), and the vendor doors (`/app-vendors` and the doors under it). Every other operation is reached with a key, an app's access token or the private local command.

### `authentication/session-pages-only`

When a request to an operation other than those of the sign-in pages carries the owner's live browser session and no other credential, the server MUST answer it as a request that carries no credential.

**Reason:** Marfa has no owner console, so a session is good only for signing in, approving and the few owner doors named above, and on its own a browser left signed in or a copied cookie reads no items. It can still sign an app in again where that app's standing consent covers the request (`keys-and-oauth/consent-standing`, `keys-and-oauth/device-recent-held`). Approving anything that consent does not cover, such as a vendor the approval would share or a redirect URI it would approve, moving a vendor, and listing or removing a vendor's data need a sign-in from the last fifteen minutes (`authentication/recent-refusal`).

**Tests:** `compliance/browser-sessions.test.ts › answers the owner's live session on every door but the sign-in pages' own as a request with no credential`, `compliance/folder-status.test.ts › ignores an owner's browser session on every folder door`.
