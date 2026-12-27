use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::model::Subject;

/// folder-documents/version-record-bound: pull-written generations kept past the last answer.
pub const PULLED_KEPT: usize = 64;

/// The versions a file's buffer can have been read from: what the folder wrote into the file, sent from it, and had answered.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bases {
    pub held: Vec<Generation>,
    /// Lines that stood for two generations of different content.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub twice: Vec<i64>,
    /// folder-documents/version-dead-consumed: lines a dead edit was sent with.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dead: Vec<i64>,
    /// False only on a binding the upgrade has not read yet.
    pub seeded: bool,
    pub next: i64,
    /// The generation found for the buffer a held binding keeps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identified: Option<Box<Generation>>,
    /// folder-files/unproven-copy-bound: the original a file bound to its conflicted copy still names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy_of: Option<String>,
    /// folder-files/copy-new-item: the other item's ID the file carried when its item was made from it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub made_from: Option<String>,
    /// folder-files/unproven-copy-edges: the file's edge lines wait to be added to its copy once it lands.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub edges_due: bool,
    /// folder-files/unproven-copy-placed-held: the copy's placement is not yet shown to name the file's path.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub placement_due: bool,
    /// folder-files/unproven-executable-baseline: the permission a file had on disk when it was bound with no record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executable: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Generation {
    pub seq: i64,
    pub version: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// The `marfa_version` line the file carries for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
    pub how: How,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<String>,
    #[serde(default)]
    pub read_back: bool,
    /// A pull wrote `line` over the send while it waited, so every buffer of that line holds it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lifted: bool,
    #[serde(default)]
    pub since: Since,
    /// The fields the file shows otherwise than the item holds them at `version`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub apart: BTreeMap<String, Apart>,
    /// The `seq` of the generation a send was based on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<i64>,
    /// folder-files/write-retained-put-back-kinds: the file holds what a program wrote to a file moved out at this generation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub put_back: bool,
}

/// Where a save of a field the file shows apart from the item is based.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Apart {
    /// The newest version whose value of the field the file showed.
    pub version: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// The hash of the value the item held of the field at `version`, where that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    /// The edit that carried the person's change of it was refused, so the next save carries it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owed: bool,
    /// Where a conflicted copy holds what the file shows of the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<InCopy>,
}

/// The version of a conflicted copy that holds what the file shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InCopy {
    pub item: String,
    pub version: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// The edit of the copy that carries what the file shows now, until it is answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<String>,
    /// The copy was in the bin or purged when a scan last looked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lost: bool,
}

impl InCopy {
    pub fn at(item: String, version: i64, fingerprint: Option<String>) -> InCopy {
        InCopy {
            item,
            version,
            fingerprint,
            sent: None,
            lost: false,
        }
    }
}

/// What a file a device moved back holds the buffer of.
#[derive(Debug, Clone, PartialEq)]
pub enum PutBack {
    /// A write from the file not yet answered.
    Waiting,
    From(Box<Generation>),
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum How {
    Written,
    Sent {
        write: String,
        #[serde(default)]
        outside: bool,
    },
    Answered {
        write: String,
        #[serde(default)]
        outside: bool,
    },
}

/// What the folder has written into the file since a generation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Since {
    #[default]
    Nothing,
    Line,
    Content,
}

/// What a buffer's version line says it was read from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mapped<'a> {
    /// The line is on a write from the file not yet answered.
    Waiting,
    Identified(&'a Generation),
    /// No generation can be told for the line.
    Unknown,
}

/// The item's fingerprint at `version`, where the copy or a receipt holds it.
pub fn print_at(
    conn: &rusqlite::Connection,
    item_id: &str,
    version: i64,
) -> Result<Option<String>, CoreError> {
    crate::store::restored::fingerprint_at(conn, Subject::Item, item_id, version)
}

impl Generation {
    pub fn written(version: i64, fingerprint: Option<String>, line: Option<i64>) -> Generation {
        Generation {
            seq: 0,
            version,
            fingerprint,
            line,
            how: How::Written,
            bytes: None,
            read_back: false,
            lifted: false,
            since: Since::Nothing,
            apart: BTreeMap::new(),
            on: None,
            put_back: false,
        }
    }

    pub fn sent(write: &str, version: i64, line: Option<i64>, outside: bool) -> Generation {
        Generation {
            how: How::Sent {
                write: write.into(),
                outside,
            },
            ..Generation::written(version, None, line)
        }
    }

    pub fn is_sent(&self) -> bool {
        matches!(self.how, How::Sent { .. })
    }

    pub fn write(&self) -> Option<&str> {
        match &self.how {
            How::Written => None,
            How::Sent { write, .. } | How::Answered { write, .. } => Some(write),
        }
    }
}

impl Bases {
    /// The record of a binding made after the upgrade.
    pub fn fresh() -> Bases {
        Bases {
            seeded: true,
            ..Bases::default()
        }
    }

    /// folder-files/id-line-names-other-note: a buffer naming `id` is this file's own until a pull writes the item's ID.
    pub fn still_names(&self, id: &str) -> bool {
        self.copy_of.as_deref() == Some(id) || self.made_from.as_deref() == Some(id)
    }

    /// A new record that starts from one generation written to the file.
    pub fn of(generation: Generation) -> Bases {
        let mut bases = Bases::fresh();
        bases.add_written(generation, Since::Nothing);
        bases
    }

    pub fn latest(&self) -> Option<&Generation> {
        self.held.iter().max_by_key(|generation| generation.seq)
    }

    /// The latest generation not waiting on an answer.
    pub fn last_known(&self) -> Option<&Generation> {
        self.held
            .iter()
            .filter(|generation| !generation.is_sent())
            .max_by_key(|generation| generation.seq)
    }

    /// Whether the last answered write from the file left the item at `version` with `fingerprint`.
    pub fn answered_as(&self, version: i64, fingerprint: Option<&str>) -> bool {
        self.held
            .iter()
            .filter(|generation| matches!(generation.how, How::Answered { .. }))
            .max_by_key(|generation| generation.seq)
            .is_some_and(|answered| {
                answered.version == version
                    && fingerprint.is_some()
                    && answered.fingerprint.as_deref() == fingerprint
            })
    }

    fn latest_mut(&mut self) -> Option<&mut Generation> {
        self.held.iter_mut().max_by_key(|generation| generation.seq)
    }

    /// Marks fields the latest generation shows as changes the next save carries again.
    pub fn owe(&mut self, fields: BTreeMap<String, Apart>) {
        if let Some(latest) = self.latest_mut() {
            latest.apart.extend(fields);
        }
    }

    /// What the next save carries again.
    pub fn owed(&self) -> BTreeMap<String, Apart> {
        self.latest()
            .into_iter()
            .flat_map(|latest| &latest.apart)
            .filter(|(_, apart)| apart.owed)
            .map(|(field, apart)| (field.clone(), apart.clone()))
            .collect()
    }

    /// Records what the file shows apart since a save that sent the item nothing.
    pub fn set_apart(&mut self, fields: BTreeMap<String, Apart>) {
        if let Some(latest) = self.latest_mut() {
            latest.apart = fields;
        }
    }

    /// The conflicted copies that hold, or held, what the file shows.
    pub fn copies(&self) -> impl Iterator<Item = &InCopy> {
        self.latest()
            .into_iter()
            .flat_map(|latest| latest.apart.values())
            .filter_map(|apart| apart.copy.as_ref())
    }

    pub fn copies_mut(&mut self) -> impl Iterator<Item = &mut InCopy> {
        self.latest_mut()
            .into_iter()
            .flat_map(|latest| latest.apart.values_mut())
            .filter_map(|apart| apart.copy.as_mut())
    }

    /// The edits of conflicted copies the file waits on.
    pub fn sent_to_copies(&self) -> BTreeSet<String> {
        self.held
            .iter()
            .flat_map(|generation| generation.apart.values())
            .filter_map(|apart| apart.copy.as_ref()?.sent.clone())
            .collect()
    }

    /// Records where a conflicted copy holds what the file shows, once an edit of the copy is settled. Where `holds` answers none, the next save carries it again.
    pub fn settle_in_copy(&mut self, write: &str, holds: impl Fn(&InCopy) -> Option<InCopy>) {
        for apart in self
            .held
            .iter_mut()
            .flat_map(|generation| generation.apart.values_mut())
        {
            if let Some(copy) = &apart.copy
                && copy.sent.as_deref() == Some(write)
            {
                apart.copy = holds(copy);
                apart.owed |= apart.copy.is_none();
            }
        }
    }

    /// Has the next save carry again what a lost conflicted copy held.
    pub fn owe_lost(&mut self) {
        for apart in self
            .latest_mut()
            .into_iter()
            .flat_map(|latest| latest.apart.values_mut())
        {
            if apart.copy.as_ref().is_some_and(|copy| copy.lost) {
                apart.copy = None;
                apart.owed = true;
            }
        }
    }

    pub fn waiting(&self) -> bool {
        self.held.iter().any(Generation::is_sent)
    }

    /// The latest generation whose bytes hash to `hash`.
    pub fn read_as(&self, hash: &str) -> Option<&Generation> {
        self.held
            .iter()
            .filter(|generation| generation.bytes.as_deref() == Some(hash))
            .max_by_key(|generation| generation.seq)
    }

    /// What a file moved out at `base` holds now, by what became of `base`'s write since.
    pub fn put_back_from(&self, base: Option<&Generation>) -> PutBack {
        let Some(base) = base else {
            return PutBack::Unknown;
        };
        let How::Sent { write, .. } = &base.how else {
            return PutBack::From(Box::new(base.clone()));
        };
        match self
            .held
            .iter()
            .find(|generation| generation.write() == Some(write.as_str()))
        {
            Some(generation) if generation.is_sent() => PutBack::Waiting,
            Some(generation) => PutBack::From(Box::new(generation.clone())),
            None => PutBack::Unknown,
        }
    }

    /// folder-files/write-retained-put-back-kinds: records `base` as the generation the file's buffer was read from, after what a pull wrote in its place.
    pub fn add_put_back(&mut self, base: Generation) {
        self.add_written(
            Generation {
                how: How::Written,
                read_back: true,
                lifted: false,
                since: Since::Nothing,
                on: None,
                put_back: true,
                ..base
            },
            Since::Content,
        );
    }

    /// folder-files/write-retained-put-back-bytes: whether a put-back file item's bytes meet bytes another writer gave the item since `base`, which its last-writer-wins policy would drop.
    pub fn put_back_collides(&self, base: &Generation, version: i64, print: Option<&str>) -> bool {
        if !base.put_back {
            return false;
        }
        let mut pulled = self.held.iter().filter(|generation| {
            generation.how == How::Written
                && !generation.put_back
                && generation.version == version
                && print.is_some()
                && generation.fingerprint.as_deref() == print
                && generation.bytes.is_some()
        });
        if let Some(first) = pulled.next() {
            return std::iter::once(first)
                .chain(pulled)
                .all(|generation| generation.bytes != base.bytes);
        }
        // An answer that merged another change does not prove the item kept the bytes the edit sent.
        !(base.apart.is_empty() && base.version == version && base.fingerprint.as_deref() == print)
    }

    /// The generation a buffer carrying `line` was read from.
    pub fn for_line(&self, line: i64) -> Mapped<'_> {
        self.for_line_among(line, true)
    }

    /// folder-files/unproven-copy-bound: for a buffer that still names the original, whose line counts the original's versions, never the copy's.
    pub fn for_original_line(&self, line: i64) -> Mapped<'_> {
        self.for_line_among(line, false)
    }

    fn for_line_among(&self, line: i64, written: bool) -> Mapped<'_> {
        let candidates: Vec<&Generation> = self
            .held
            .iter()
            .filter(|generation| generation.line == Some(line))
            .filter(|generation| written || generation.how != How::Written)
            .collect();
        if candidates.iter().any(|generation| generation.is_sent()) {
            return Mapped::Waiting;
        }
        if self.twice.contains(&line) {
            return Mapped::Unknown;
        }
        match candidates
            .into_iter()
            .max_by_key(|generation| generation.seq)
        {
            None => Mapped::Unknown,
            // The file has been written since, so nothing says what this buffer shows of the fields apart.
            Some(generation)
                if !generation.apart.is_empty()
                    && self.last_known().map(|last| last.seq) != Some(generation.seq) =>
            {
                Mapped::Unknown
            }
            Some(generation) => match generation.how {
                How::Answered { outside: false, .. }
                    if generation.since == Since::Content && !generation.lifted =>
                {
                    Mapped::Unknown
                }
                _ => Mapped::Identified(generation),
            },
        }
    }

    /// folder-documents/version-unknown-base: the last generation, for a buffer with no line.
    pub fn for_no_line(&self) -> Mapped<'_> {
        let last = self
            .held
            .iter()
            .filter(|generation| !generation.is_sent())
            .max_by_key(|generation| generation.seq);
        // folder-files/write-retained-put-back-kinds: a buffer moved back after every waiting send holds none of them.
        if let Some(put_back) = last.filter(|generation| generation.put_back)
            && self
                .held
                .iter()
                .all(|generation| !generation.is_sent() || generation.seq < put_back.seq)
        {
            return Mapped::Identified(put_back);
        }
        if self
            .held
            .iter()
            .any(|generation| generation.is_sent() && generation.line.is_none())
        {
            return Mapped::Waiting;
        }
        match last {
            Some(generation) if generation.read_back => Mapped::Identified(generation),
            _ => Mapped::Unknown,
        }
    }

    fn stamp(&mut self, mut generation: Generation) -> i64 {
        self.next += 1;
        generation.seq = self.next;
        self.held.push(generation);
        self.next
    }

    /// Records a version the file was found or written as, with what that write changed in the file.
    pub fn add_written(&mut self, generation: Generation, since: Since) {
        for earlier in &mut self.held {
            earlier.since = earlier.since.max(since);
        }
        if let Some(line) = generation.line
            && !self.twice.contains(&line)
            && self.held.iter().any(|other| {
                other.how == How::Written
                    && other.line == Some(line)
                    && other.version == generation.version
                    && other.fingerprint.is_some()
                    && generation.fingerprint.is_some()
                    && other.fingerprint != generation.fingerprint
            })
        {
            self.twice.push(line);
        }
        self.stamp(generation);
        self.bound();
    }

    /// Records a write sent from the file, on the generation `on` it was based on.
    pub fn add_sent(&mut self, mut generation: Generation, on: Option<i64>) {
        generation.on = on;
        self.stamp(generation);
    }

    /// The `seq` a send at `version` was based on: the latest known generation at that version, else the latest known.
    pub fn base_of(&self, version: Option<i64>) -> Option<i64> {
        let known = || self.held.iter().filter(|generation| !generation.is_sent());
        known()
            .filter(|generation| Some(generation.version) == version)
            .max_by_key(|generation| generation.seq)
            .or_else(|| known().max_by_key(|generation| generation.seq))
            .map(|generation| generation.seq)
    }

    /// Lifts the lines of the file's waiting sends to the line a pull wrote over them; false where none waits.
    ///
    /// A line an edit from the file is lifted from stands for both the generation written with it and that edit's buffer, so it identifies neither (folder-documents/version-consumed).
    pub fn lift_waiting(&mut self, line: Option<i64>) -> bool {
        let mut lifted = false;
        let mut left = Vec::new();
        for generation in self
            .held
            .iter_mut()
            .filter(|generation| generation.is_sent())
        {
            if line.is_some() && generation.line != line {
                if matches!(generation.how, How::Sent { outside: false, .. }) {
                    left.extend(generation.line);
                }
                generation.line = line;
                generation.lifted = true;
            }
            lifted = true;
        }
        for line in left {
            if !self.twice.contains(&line) {
                self.twice.push(line);
            }
        }
        lifted
    }

    pub fn answer(
        &mut self,
        write: &str,
        version: i64,
        fingerprint: Option<String>,
        apart: BTreeMap<String, Apart>,
    ) -> bool {
        let Some(at) = self.held.iter().position(
            |generation| matches!(&generation.how, How::Sent { write: sent, .. } if sent == write),
        ) else {
            return false;
        };
        let mut generation = self.held.remove(at);
        let How::Sent { outside, .. } = generation.how else {
            unreachable!()
        };
        generation.how = How::Answered {
            write: write.into(),
            outside,
        };
        generation.version = version;
        generation.fingerprint = fingerprint;
        generation.apart = apart;
        generation.since = Since::Nothing;
        generation.on = None;
        self.stamp(generation);
        self.bound();
        true
    }

    /// Removes a refused, dead or withdrawn write's send.
    pub fn remove_sent(&mut self, write: &str) -> bool {
        let on = self
            .held
            .iter()
            .find(|generation| matches!(&generation.how, How::Sent { write: sent, .. } if sent == write))
            .and_then(|generation| generation.on);
        let (before, owed) = (self.held.len(), self.owed());
        self.held.retain(
            |generation| !matches!(&generation.how, How::Sent { write: sent, .. } if sent == write),
        );
        let removed = self.held.len() != before;
        if removed {
            self.owe(owed);
            // The buffer that made the send still names its base, so the next save from it is judged on it.
            self.bound_keeping(on);
        }
        removed
    }

    /// Removes a dead write's send; its line no longer stands for a version the server is known to hold.
    pub fn mark_dead(&mut self, write: &str) -> bool {
        let line = self
            .held
            .iter()
            .find(|generation| matches!(&generation.how, How::Sent { write: sent, .. } if sent == write))
            .and_then(|generation| generation.line);
        if let Some(line) = line
            && !self.dead.contains(&line)
        {
            self.dead.push(line);
        }
        self.remove_sent(write)
    }

    pub fn sent_writes(&self) -> Vec<String> {
        self.held
            .iter()
            .filter(|generation| generation.is_sent())
            .filter_map(|generation| generation.write().map(str::to_string))
            .collect()
    }

    /// folder-documents/version-record-bound
    fn bound(&mut self) {
        self.bound_keeping(None);
    }

    fn bound_keeping(&mut self, kept: Option<i64>) {
        let bases: Vec<i64> = self
            .held
            .iter()
            .filter(|generation| generation.is_sent())
            .filter_map(|generation| generation.on)
            .chain(kept)
            .collect();
        let answered = self
            .held
            .iter()
            .filter(|generation| matches!(generation.how, How::Answered { .. }))
            .map(|generation| generation.seq)
            .max();
        let mut written: Vec<i64> = self
            .held
            .iter()
            .filter(|generation| generation.how == How::Written)
            .filter(|generation| answered.is_none_or(|answered| generation.seq > answered))
            .map(|generation| generation.seq)
            .collect();
        written.sort_unstable();
        let kept_written = &written[written.len().saturating_sub(PULLED_KEPT)..];
        self.held.retain(|generation| {
            generation.is_sent()
                || bases.contains(&generation.seq)
                || Some(generation.seq) == answered
                || kept_written.contains(&generation.seq)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn print(name: &str) -> Option<String> {
        Some(name.into())
    }

    fn written(version: i64, fingerprint: &str) -> Generation {
        Generation::written(version, print(fingerprint), Some(version))
    }

    #[test]
    fn a_send_keeps_its_base_past_the_cap_and_after_it_is_refused() {
        let run = |on_base: bool| {
            let mut bases = Bases::fresh();
            bases.add_written(written(1, "a"), Since::Content);
            let on = if on_base {
                bases.base_of(Some(1))
            } else {
                None
            };
            bases.add_sent(Generation::sent("w1", 1, Some(1), false), on);
            for version in 2..(PULLED_KEPT as i64 + 10) {
                bases.add_written(written(version, &format!("p{version}")), Since::Content);
            }
            assert!(bases.remove_sent("w1"));
            matches!(bases.for_line(1), Mapped::Identified(found) if found.version == 1)
        };
        assert!(
            run(true),
            "a refused send's buffer lost its base to the cap"
        );
        // The witness: a send naming no base leaves it to the cap.
        assert!(!run(false));
    }

    #[test]
    fn a_field_the_next_save_owes_outlasts_the_edits_sent_before_it() {
        let owed = |copy: Option<InCopy>| {
            let apart = Apart {
                version: 1,
                fingerprint: None,
                held: None,
                owed: true,
                copy,
            };
            BTreeMap::from([("body".to_string(), apart)])
        };
        let mut bases = Bases::fresh();
        bases.add_written(written(1, "a"), Since::Content);
        bases.add_sent(Generation::sent("w1", 1, Some(1), false), Some(1));
        bases.owe(owed(None));
        assert!(bases.remove_sent("w1"));
        assert_eq!(bases.owed(), owed(None));

        let copy = InCopy::at("copy".into(), 1, None);
        let sent = InCopy {
            sent: Some("w2".into()),
            ..copy.clone()
        };
        bases.owe(owed(Some(sent)));
        bases.settle_in_copy("w2", |_| Some(copy.clone()));
        assert_eq!(bases.owed(), owed(Some(copy)));
    }

    #[test]
    fn a_line_maps_to_the_latest_generation_written_with_it() {
        let mut bases = Bases::fresh();
        bases.add_written(written(3, "a"), Since::Content);
        bases.add_written(written(4, "b"), Since::Content);
        match bases.for_line(3) {
            Mapped::Identified(generation) => assert_eq!(generation.version, 3),
            other => panic!("{other:?}"),
        }
        assert_eq!(bases.for_line(9), Mapped::Unknown);
    }

    #[test]
    fn a_version_only_pull_keeps_the_old_line_and_is_the_latest_for_it() {
        let mut bases = Bases::fresh();
        bases.add_written(written(3, "a"), Since::Content);
        bases.add_written(Generation::written(4, print("b"), Some(3)), Since::Content);
        match bases.for_line(3) {
            Mapped::Identified(generation) => assert_eq!(generation.version, 4),
            other => panic!("{other:?}"),
        }
        assert!(bases.twice.is_empty());
    }

    #[test]
    fn a_line_written_twice_with_different_content_maps_to_nothing() {
        let mut bases = Bases::fresh();
        bases.add_written(written(5, "a"), Since::Content);
        bases.add_written(written(3, "r"), Since::Content);
        bases.add_written(written(5, "c"), Since::Content);
        assert_eq!(bases.twice, vec![5]);
        assert_eq!(bases.for_line(5), Mapped::Unknown);
        assert!(matches!(bases.for_line(3), Mapped::Identified(_)));
    }

    #[test]
    fn a_tag_only_rewrite_at_one_version_is_not_twice() {
        let mut bases = Bases::fresh();
        bases.add_written(written(5, "a"), Since::Content);
        bases.add_written(written(5, "a"), Since::Content);
        assert!(bases.twice.is_empty());
    }

    #[test]
    fn a_line_on_a_waiting_send_is_waiting_until_answered() {
        let mut bases = Bases::fresh();
        bases.add_written(written(3, "a"), Since::Content);
        let on = bases.latest().map(|generation| generation.seq);
        bases.add_sent(Generation::sent("w1", 3, Some(3), false), on);
        assert_eq!(bases.for_line(3), Mapped::Waiting);
        assert!(bases.answer("w1", 4, print("b"), BTreeMap::new()));
        match bases.for_line(3) {
            Mapped::Identified(generation) => {
                assert_eq!(
                    (generation.version, generation.fingerprint.as_deref()),
                    (4, Some("b"))
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_answered_edit_after_content_was_written_is_unknown_but_after_a_line_only_write_is_kept() {
        let mut bases = Bases::fresh();
        bases.add_sent(Generation::sent("w1", 3, Some(3), false), None);
        bases.answer("w1", 4, print("b"), BTreeMap::new());
        bases.add_written(written(4, "b"), Since::Line);
        assert!(matches!(bases.for_line(3), Mapped::Identified(g) if g.version == 4));
        bases.add_written(written(5, "c"), Since::Content);
        assert_eq!(bases.for_line(3), Mapped::Unknown);
    }

    #[test]
    fn an_outside_write_answered_is_identified_whatever_was_written_since() {
        let mut bases = Bases::fresh();
        bases.add_sent(Generation::sent("o1", 3, Some(3), true), None);
        bases.answer("o1", 4, print("b"), BTreeMap::new());
        bases.add_written(written(5, "c"), Since::Content);
        assert!(matches!(bases.for_line(3), Mapped::Identified(g) if g.version == 4));
    }

    #[test]
    fn a_pull_written_over_a_waiting_send_lifts_its_line() {
        let mut bases = Bases::of(written(3, "a"));
        bases.add_sent(Generation::sent("w1", 3, Some(3), false), None);
        bases.add_written(written(4, "x"), Since::Content);
        assert!(bases.lift_waiting(Some(4)));
        assert_eq!(bases.for_line(4), Mapped::Waiting);
        assert_eq!(
            bases.for_line(3),
            Mapped::Unknown,
            "the edit's own line, though a generation was written with it"
        );
        assert!(bases.answer("w1", 5, print("b"), BTreeMap::new()));
        assert_eq!(bases.for_line(3), Mapped::Unknown);
        bases.add_written(written(6, "c"), Since::Content);
        assert!(
            matches!(bases.for_line(4), Mapped::Identified(g) if g.version == 5),
            "a pull the buffer never took leaves the answer its base"
        );
    }

    #[test]
    fn a_pull_written_over_an_outside_write_leaves_the_line_before_it() {
        let mut bases = Bases::of(written(3, "a"));
        bases.add_sent(Generation::sent("o1", 3, Some(3), true), None);
        bases.add_written(written(4, "x"), Since::Content);
        assert!(bases.lift_waiting(Some(4)));
        assert!(matches!(bases.for_line(3), Mapped::Identified(g) if g.version == 3));
    }

    #[test]
    fn an_answer_with_fields_apart_is_a_base_until_the_file_is_written_again() {
        let apart = BTreeMap::from([(
            "body".to_string(),
            Apart {
                version: 3,
                fingerprint: print("a"),
                held: None,
                owed: false,
                copy: None,
            },
        )]);
        let after = |apart: BTreeMap<String, Apart>| {
            let mut bases = Bases::of(written(3, "a"));
            bases.add_sent(Generation::sent("w1", 3, Some(3), false), Some(1));
            bases.add_written(written(4, "b"), Since::Content);
            assert!(bases.lift_waiting(Some(4)));
            bases.answer("w1", 5, print("c"), apart);
            assert!(matches!(bases.for_line(4), Mapped::Identified(g) if g.version == 5));
            bases.add_written(written(6, "d"), Since::Content);
            matches!(bases.for_line(4), Mapped::Identified(_))
        };
        assert!(!after(apart));
        // The witness: with no field apart, the buffer of that line still names the answer.
        assert!(after(BTreeMap::new()));
    }

    #[test]
    fn a_removed_send_leaves_no_trace() {
        let mut bases = Bases::fresh();
        bases.add_written(written(3, "a"), Since::Content);
        bases.add_sent(Generation::sent("w1", 3, Some(3), false), Some(1));
        assert!(bases.remove_sent("w1"));
        assert!(!bases.waiting());
        assert!(matches!(bases.for_line(3), Mapped::Identified(g) if g.how == How::Written));
        assert!(!bases.remove_sent("w1"));
    }

    #[test]
    fn a_line_less_buffer_maps_to_the_last_generation_only_once_read_back() {
        let mut bases = Bases::fresh();
        let mut generation = Generation::written(3, print("a"), None);
        bases.add_written(generation.clone(), Since::Content);
        assert_eq!(bases.for_no_line(), Mapped::Unknown);
        generation.read_back = true;
        bases.add_written(generation, Since::Content);
        assert!(matches!(bases.for_no_line(), Mapped::Identified(g) if g.version == 3));
        bases.add_sent(Generation::sent("w1", 3, None, false), None);
        assert_eq!(bases.for_no_line(), Mapped::Waiting);
    }

    #[test]
    fn the_record_keeps_the_last_pulled_generations_and_never_a_send_or_its_base() {
        let mut bases = Bases::fresh();
        bases.add_written(written(1, "base"), Since::Content);
        bases.add_sent(Generation::sent("w1", 1, Some(1), false), Some(1));
        for version in 2..=1_000 {
            bases.add_written(written(version, &format!("f{version}")), Since::Content);
        }
        let written_kept = bases
            .held
            .iter()
            .filter(|generation| generation.how == How::Written)
            .count();
        assert_eq!(
            written_kept,
            PULLED_KEPT + 1,
            "the cap plus the send's base"
        );
        assert!(bases.held.iter().any(|generation| generation.seq == 1));
        assert!(bases.waiting());
        assert!(matches!(bases.for_line(1_000), Mapped::Identified(_)));
        assert_eq!(bases.for_line(900), Mapped::Unknown);
    }

    #[test]
    fn the_bound_reads_the_records_order_not_versions_across_a_restore() {
        let mut bases = Bases::fresh();
        for version in 10..=100 {
            bases.add_written(written(version, &format!("f{version}")), Since::Content);
        }
        for version in 1..=5 {
            bases.add_written(written(version, &format!("r{version}")), Since::Content);
        }
        assert!(
            matches!(bases.for_line(5), Mapped::Identified(g) if g.fingerprint.as_deref() == Some("r5"))
        );
        assert!(matches!(bases.for_line(100), Mapped::Identified(_)));
        assert_eq!(bases.for_line(10), Mapped::Unknown);
    }

    #[test]
    fn an_answer_drops_older_generations_but_keeps_the_last_answer() {
        let mut bases = Bases::fresh();
        bases.add_written(written(1, "a"), Since::Content);
        bases.add_sent(Generation::sent("w1", 1, Some(1), false), Some(1));
        bases.answer("w1", 2, print("b"), BTreeMap::new());
        bases.add_written(written(2, "b"), Since::Line);
        assert_eq!(bases.held.len(), 2);
        assert_eq!(bases.for_line(1), Mapped::Identified(&bases.held[0]));
    }

    #[test]
    fn a_record_reads_back_from_its_json() {
        let mut bases = Bases::fresh();
        bases.add_written(written(1, "a"), Since::Content);
        bases.add_sent(Generation::sent("w1", 1, Some(1), true), Some(1));
        let json = serde_json::to_string(&bases).unwrap();
        assert_eq!(serde_json::from_str::<Bases>(&json).unwrap(), bases);
        assert_eq!(
            serde_json::from_str::<Bases>("{}").unwrap(),
            Bases::default()
        );
    }
}
