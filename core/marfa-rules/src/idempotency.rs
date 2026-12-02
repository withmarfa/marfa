//! What a client and the server both hold of an `Idempotency-Key`.

/// How long the server's claim on a key stands, in milliseconds, before a
/// request that repeats the key takes the claim over.
pub const CLAIM_MILLIS: i64 = 60_000;
