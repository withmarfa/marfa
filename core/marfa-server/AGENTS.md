# The server

These rules add to the root `AGENTS.md` and `core/AGENTS.md` for work under `core/marfa-server/`.

- Put a rule that the core and the command line also apply in `core/marfa-rules/`, which the server shares with them.
- **Never edit a migration that has been released.** By default, a schema change adds a new numbered migration in `src/db/migrations/`, listed in `MIGRATIONS` (`src/db/migrate.rs`), so the last release's databases upgrade in place. A migration that cannot run twice, such as one that adds a column, sets `done`. `src/db/pinned.rs` holds each version to what it makes.
- The `test-hooks` feature gives the contract fixtures their hooks. They need a server built with `--features test-hooks`, and a release build leaves it out.

## Code Review Rules

- **One write path.** Every item, edge and type write goes through its area's one write function, inside `Db::write` (`src/db/mod.rs`).
- **Access on the committed state.** Every permission is decided in `app/access`, on the state the write commits. An operation that checks a permission only before the write is a finding.
- **SQL stays private.** SQL stays inside its area's module.
- **No panics.** Server code never panics on a request or a stored value: no `unwrap`, `expect` or unchecked index on either.
- **Stored values are read, not assumed.** A stored value that does not read is refused or reported, never quietly defaulted.
- **Blocking work off the runtime.** Password hashing, file reading and SQLite outside the writer thread run off the async runtime.
- **Nothing kept for compatibility.** A setting, column, name or shape kept only for compatibility with something that no longer exists is a finding.
- **No stand-ins.** Code in the server that exists only to make a fixture pass is a finding.
- **No weakened tests.** A test of the server weakened, skipped, retried or removed so that something passes is a finding.
