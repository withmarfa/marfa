# conformance

The contract (`spec/`) and the fixtures that hold a server and a device to it (`src/suites/`). Commands here run from `conformance/`, in a checkout where `pnpm install` has run at the root.

- To run fixtures against a server you built, use the `run-the-contract` skill (`.agents/skills/run-the-contract/SKILL.md`).
- For the adapter's commands, the faults, the clock, the device's binding and the request log, read `TARGET-INTERFACE.md`.
- Before writing or changing a contract statement, read `spec/README.md`. It sets one requirement per statement, in RFC 2119 keywords and the EARS pattern, with a permanent ID that every reference uses.

## Rules

- Import no workspace package under `src/suites/`. A fixture reaches the server only over HTTP, the private control socket and the adapter, `scripts/marfa-server.ts`. No test enforces this; it holds by review.
- Isolate a fixture by credential. Each file mints its own key with a unique `source`, writes through it, and `cleanup` in `afterAll` deletes what it tracked and revokes the key. No state is shared between files.
- When an answer is the instance's whole history rather than items a key can isolate (such as the owner), or a fixture needs a setting `marfa:up` turns off (the rate limiter, enrichment, OCR, private addresses), boot a server of its own with `bootFreshServer` from `src/utils/fresh-server.ts` and stop it in `afterAll`.
- Reach past the target interface (open the database, the disk store or the log) only where no operation or fault can make the state. List the fixture in `TARGET-INTERFACE.md`, "Fixtures that reach past the target interface", with the reason. Reaching into `marfa.db` binds the contract to a column name.
- Make every temporary folder with `tempFolder` from `src/utils/temp-folder.ts`, never `mkdtemp` under `os.tmpdir()`. It unlocks and removes the folder after the file, at exit and on an interrupt, and the run fails when one is left behind. Register a disk image you attach with `detachImageAtCleanup`, and a process you start and hold with `stopChildAtCleanup`. Pass `{ short: true }` for a folder that holds a socket: a socket path is limited to 103 bytes on a Mac, which the environment's temporary folder can pass.
- Add an item to a keychain only with `keepInKeychain` from `src/utils/keychain.ts`, and give each item an account of its own. Never pass `-U` to `security add-generic-password`: when the item exists, macOS asks a person before `-A` changes who may read it, and the fixture waits on that dialog. Never end a `security` process that waits on a dialog, and give none a time limit, which ends it too: on macOS 27.2.1 that crashed `securityd`, which locked the login keychain.
- Give a fixture a title in a double- or single-quoted string. A statement cites a test by its exact title, and `spec-citations.test.ts` cannot read a title in a template literal.
- A new device wait that only time can end (the core's rename grace, or something a watch does without saying so) uses a helper in `src/utils/core-waits.ts`, not a bare `setTimeout`. Where a signal or a later file shows the same thing, wait on that instead. The gate and `MARFA_TEST_FAULT` helpers are in `src/utils/device-faults.ts`.

## What a new test owes

These hold for every fixture that asserts an absence or waits on a stream, in any project.

- **A witness first.** Show that the thing was producible: the same path with the condition removed produces it. A silence (a filter that matched everything, an event that never came, a stream that was not listening) has an innocent explanation, and a test that cannot rule it out asserts nothing. Write the control before the assertion.
- **Wait on the stream's own signal, never on a fixed time.** A write made after the opening `stream_cursor` frame is sent (`events/stream-sends-after-cursor`). Open a stream with `withStreamAtCursor` (or `awaitStreamCursor` on one you opened) from `src/utils/stream.ts`, write, drain what follows, then assert. Never sleep to "let the subscription settle": response headers arriving is not the signal. Waiting on a frame that may never arrive ends in the runner's `Test timed out` and says nothing else, so pass `context.signal`.
- **Settle an absence with a later frame.** A quiet window cannot tell "nothing more is coming" from "not yet". Write a sentinel after the thing under test and wait for the sentinel's own event (`writeSentinel` and `collectToSentinel` in `src/utils/sentinel.ts`).
- **No hand-rolled deadline.** A `while (cond && Date.now() < deadline)` loop followed by an assertion on `cond` turns the runner's timeout into a logic failure. Use the runner's budget, and pass `context.signal` to the stream helpers, or to `pollUntil` in `src/utils/wait.ts`, so an abort names what it waited for. A wait that a contract statement bounds in time uses `pollWithin` from the same file, which fails an answer that came late and sets no deadline of its own. A helper with no test context takes the test's `signal` as a parameter. A `beforeAll` hook, which vitest gives none, makes `AbortSignal.timeout` of its own hook timeout.
- **A retry is the shard's, not the fixture's.** CI runs every shard with `--retry=1`, so write each test to pass on a second run against the same server. Give every key a server dedupes (an `Idempotency-Key`, a natural key a test then expects to be new) a fresh part per run of the test body, such as `randomUUID()`, so the retry's first request is not already a replay.
- **A test that cannot run twice,** because its claim is an elapsed-time bound or a failed try leaves a held fault, a moved clock or its rows behind, sets `{ retry: 0 }` with a one-line reason above it. Set no other `retry` on a test.
- **No other skips.** The score counts every skip and todo as not passing except a test marked `ON_MACOS` (`src/utils/platform.ts`) off a Mac and a skip that sets `meta.unobservable` to its reason.

## What the score judges

`Rust contract score` judges every `*.test.ts` file under `src/suites/` in the five server projects (`correctness`, `compliance`, `sync`, `device`, `cli`), except `*.decision.test.ts`, and fails when one does not pass whole. A new fixture file is judged with no further step.

## Projects and lanes

`vitest.config.ts` decides which file lands in which project.

- `pnpm test:generators` is the offline lane and needs no server: the generators, everything under `src/utils/` but the harness tests, and the `*.decision.test.ts` verdicts. It runs `spec-form.test.ts` and `spec-citations.test.ts`; run both after any change under `spec/`.
- `pnpm test:harness` runs the `*.harness.test.ts` files, which boot the server `MARFA_SERVER_BIN` names to hold the adapter to `TARGET-INTERFACE.md`.
- `pnpm test:conformance` runs `correctness`, `compliance`, `sync` and `device` against the server `marfa:up` booted, but not `cli`. Each project also has its own script, such as `pnpm test:cli`.
- `pnpm test:performance`, `test:load` and `test:hydration` are measurements, run nightly by `.github/workflows/benchmarks.yml` against a release build with no test hooks.
- `pnpm test:changed` at the root runs `src/utils/` and the decision verdicts from this package, but not `src/generators/`; run `pnpm test:generators` yourself after changing a type definition.
- ESLint ignores `conformance/` (`eslint.config.js` says why), so only `tsc` and Prettier check it. Nothing catches an un-awaited promise in a fixture.

## Code Review Rules

- A test or fixture weakened, skipped, retried or removed so that something passes is a finding. The shard's own `--retry=1`, which the score lists, is not; a `retry` above 0 set on a test is.
- A fixture file of the five server projects that does not pass whole on the Rust server is a finding.
- A stand-in in server code that exists only to make a fixture pass is a finding.
- A fixture that reaches past the target interface without its entry and reason in `TARGET-INTERFACE.md` is a finding.
