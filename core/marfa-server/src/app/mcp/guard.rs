//! Holds a change an area makes to the confirmation its preview gave: judged in a read before
//! anything costly, then again in the write that makes the change and spends it.

use rusqlite::Transaction;

use super::confirm::{self, Bound, Opening, Signer};
use crate::app::access::Caller;
use crate::app::clock::Stamp;
use crate::app::refusal::Result;
use crate::app::unit::Unit;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Halt {
    Stale,
    Repeated { total: i64 },
    Changed,
}

#[derive(Clone)]
pub struct Guard {
    tool: &'static str,
    signer: Signer,
    credential: String,
    target: String,
    bound: Bound,
    opened_at: Option<Stamp>,
}

pub fn subject(target: &str, digest: &str) -> String {
    confirm::subject_digest(&[target.to_string()], digest)
}

pub fn issue(
    signer: &Signer,
    tool: &str,
    caller: &Caller,
    target: &str,
    digest: &str,
    now_ms: i64,
) -> Result<confirm::Token> {
    signer.issue_bound(
        tool,
        &caller.credential_handle(),
        target,
        &subject(target, digest),
        now_ms,
    )
}

impl Guard {
    pub fn new(
        tool: &'static str,
        signer: Signer,
        caller: &Caller,
        target: String,
        bound: Bound,
    ) -> Guard {
        Guard {
            tool,
            signer,
            credential: caller.credential_handle(),
            target,
            bound,
            opened_at: None,
        }
    }

    /// Judges the token's expiry at `at`, the instant of the call that sent it.
    pub fn opened_at(self, at: Stamp) -> Guard {
        Guard {
            opened_at: Some(at),
            ..self
        }
    }

    fn judged_at(&self, now: Stamp) -> Stamp {
        self.opened_at.unwrap_or(now)
    }

    fn judged(&self, opening: Opening, digest: Option<&str>) -> Result<Option<Halt>> {
        match opening {
            Opening::Stale => return Ok(Some(Halt::Stale)),
            Opening::Spent { total } => return Ok(Some(Halt::Repeated { total })),
            Opening::Open => {}
        }
        let Some(digest) = digest else {
            return Ok(Some(Halt::Changed));
        };
        let held = self.signer.holds_subject(
            self.tool,
            &self.credential,
            &subject(&self.target, digest),
            &self.bound,
        )?;
        Ok((!held).then_some(Halt::Changed))
    }

    /// The token alone, in a read: nothing of the target is read.
    pub fn peek(&self, tx: &Transaction<'_>, now: Stamp) -> Result<Option<Halt>> {
        let opening = self.signer.peek(
            tx,
            self.tool,
            &self.credential,
            &self.target,
            &self.bound,
            self.judged_at(now),
        )?;
        match opening {
            Opening::Open => Ok(None),
            opening => self.judged(opening, None),
        }
    }

    pub fn peek_at(
        &self,
        tx: &Transaction<'_>,
        now: Stamp,
        digest: Option<&str>,
    ) -> Result<Option<Halt>> {
        let opening = self.signer.peek(
            tx,
            self.tool,
            &self.credential,
            &self.target,
            &self.bound,
            self.judged_at(now),
        )?;
        self.judged(opening, digest)
    }

    /// The token, then the target as `digest` reads it, in the write that would spend it.
    pub fn check(&self, unit: &Unit<'_, '_>, digest: Option<&str>) -> Result<Option<Halt>> {
        let opening = self.signer.open(
            unit.tx(),
            self.tool,
            &self.credential,
            &self.target,
            &self.bound,
            self.judged_at(unit.instant),
        )?;
        self.judged(opening, digest)
    }

    pub fn spend(&self, unit: &Unit<'_, '_>, total: i64) -> Result<()> {
        confirm::spend_bound(
            unit.tx(),
            &self.bound,
            &self.credential,
            &self.target,
            total,
        )
    }
}
