use std::fmt;

use serde::{Deserialize, Serialize};

use super::{HOLDS_NUL, NOT_UTF8};
use crate::error::CoreError;
use crate::model::{OVER_REQUEST_LIMIT, OVER_REQUEST_LIMIT_WRITE};

pub(super) const BASE_UNPROVEN: &str = "Marfa can't tell which version of the item this file shows, so it compares the file with each version it holds and keeps the file as a conflicted copy if none matches";
pub(super) const BASE_GONE: &str = "the version it was edited from is no longer on the server";
pub(super) const COPY_WITHDRAWN: &str = "the conflicted copy asked for it was withdrawn";
pub(super) const SAME_AS_COPY: &str =
    "it holds the text of a conflicted copy another file here is bound to";

pub(super) const LOOKED_UP: &str = "is looked up once the server can be asked";
pub(super) const LOCAL_REFUSAL: &str = "local item validation: ";
pub(super) const OVER_LIMIT_SAID: &str = "This file is ";

/// Why the folder holds a file back: the folder decides by the kind, and the words are made from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hold {
    /// The file's change cannot be sent, for the reason given.
    Refused(String),
    /// The copy's own checks refused the file's item, with the refusal.
    RefusedLocally(String),
    /// The file's write is larger than the server takes, with the words that say by how much.
    OverLimit(String),
    /// folder-documents/version-buffer-identified
    BaseUnproven,
    /// folder-documents/version-ancestor-unproven: kept from the pull until it is judged.
    BaseGone,
    CopyWithdrawn,
    SameAsCopy,
    /// Judging kept the file held because its conflicted copy could not be made, for the reason given.
    CopyRefused(String),
    NotUtf8,
    HoldsNul,
    /// The file cannot be read as a document, for the reason given.
    Unreadable(String),
    /// Its edge lines cannot be settled, for the reasons given.
    Edges(String),
    /// Its edge lines wait to be looked up, for the reasons given.
    EdgesWaiting(String),
    /// Its edge lines wait on a trash or a purge of an item they name.
    EdgesRemoving(String),
}

impl Hold {
    /// The edge hold of a failure to settle the file's edge lines.
    pub(super) fn edges_failed(error: &CoreError) -> Hold {
        let detail = error.to_string();
        match error {
            CoreError::Validation { code, .. } if code == crate::store::ITEM_BEING_REMOVED => {
                Hold::EdgesRemoving(detail)
            }
            _ => Hold::EdgesWaiting(detail),
        }
    }

    pub(super) fn unreadable(reason: &str) -> Hold {
        match reason {
            NOT_UTF8 => Hold::NotUtf8,
            HOLDS_NUL => Hold::HoldsNul,
            _ => Hold::Unreadable(reason.into()),
        }
    }

    /// A refusal by the copy's own checks.
    pub(super) fn refused_locally(error: &CoreError) -> Hold {
        match error {
            CoreError::Validation { code, message, .. } if code == OVER_REQUEST_LIMIT => {
                match message.strip_prefix(OVER_REQUEST_LIMIT_WRITE) {
                    Some(words) => Hold::OverLimit(words.into()),
                    None => Hold::RefusedLocally(error.to_string()),
                }
            }
            _ => Hold::RefusedLocally(error.to_string()),
        }
    }

    /// The hold of a write refused before it was sent as larger than the server takes, given the refusal's reason.
    pub(super) fn over_limit(reason: &str) -> Hold {
        match reason.strip_prefix(OVER_REQUEST_LIMIT_WRITE) {
            Some(words) => Hold::OverLimit(words.into()),
            None => Hold::RefusedLocally(format!("validation ({OVER_REQUEST_LIMIT}): {reason}")),
        }
    }

    /// folder-files/unproven-held: never deleted, moved or renamed for its file.
    pub fn unproven(&self) -> bool {
        matches!(
            self,
            Hold::BaseUnproven
                | Hold::BaseGone
                | Hold::CopyWithdrawn
                | Hold::SameAsCopy
                | Hold::CopyRefused(_)
        )
    }

    pub(super) fn links(&self) -> bool {
        matches!(self, Hold::Edges(_) | Hold::EdgesWaiting(_))
    }

    /// The hold of links whose names the next scan looks up.
    pub(super) fn links_to_look_up(links: &[String]) -> Option<Hold> {
        let reasons: Vec<String> = links
            .iter()
            .map(|raw| format!("[[{raw}]] in its body {LOOKED_UP}"))
            .collect();
        (!reasons.is_empty()).then(|| Hold::EdgesWaiting(reasons.join("; ")))
    }

    pub(super) fn local_refusal(&self) -> bool {
        matches!(self, Hold::RefusedLocally(_) | Hold::OverLimit(_))
    }

    /// The name the store keeps.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Hold::Refused(_) => "refused",
            Hold::RefusedLocally(_) => "refused_locally",
            Hold::OverLimit(_) => "over_limit",
            Hold::BaseUnproven => "base_unproven",
            Hold::BaseGone => "base_gone",
            Hold::CopyWithdrawn => "copy_withdrawn",
            Hold::SameAsCopy => "same_as_copy",
            Hold::CopyRefused(_) => "copy_refused",
            Hold::NotUtf8 => "not_utf8",
            Hold::HoldsNul => "holds_nul",
            Hold::Unreadable(_) => "unreadable",
            Hold::Edges(_) => "edges",
            Hold::EdgesWaiting(_) => "edges_waiting",
            Hold::EdgesRemoving(_) => "edges_removing",
        }
    }

    pub(crate) fn detail(&self) -> Option<&str> {
        match self {
            Hold::Refused(detail)
            | Hold::RefusedLocally(detail)
            | Hold::OverLimit(detail)
            | Hold::CopyRefused(detail)
            | Hold::Unreadable(detail)
            | Hold::Edges(detail)
            | Hold::EdgesWaiting(detail)
            | Hold::EdgesRemoving(detail) => Some(detail),
            Hold::BaseUnproven
            | Hold::BaseGone
            | Hold::CopyWithdrawn
            | Hold::SameAsCopy
            | Hold::NotUtf8
            | Hold::HoldsNul => None,
        }
    }

    /// Read back from `kind` and `detail`; `None` where they are no hold this build makes.
    pub(crate) fn stored(kind: &str, detail: Option<String>) -> Option<Hold> {
        let hold = match (kind, detail) {
            ("refused", Some(detail)) => Hold::Refused(detail),
            ("refused_locally", Some(detail)) => Hold::RefusedLocally(detail),
            ("over_limit", Some(detail)) => Hold::OverLimit(detail),
            ("base_unproven", None) => Hold::BaseUnproven,
            ("base_gone", None) => Hold::BaseGone,
            ("copy_withdrawn", None) => Hold::CopyWithdrawn,
            ("same_as_copy", None) => Hold::SameAsCopy,
            ("copy_refused", Some(detail)) => Hold::CopyRefused(detail),
            ("not_utf8", None) => Hold::NotUtf8,
            ("holds_nul", None) => Hold::HoldsNul,
            ("unreadable", Some(detail)) => Hold::Unreadable(detail),
            ("edges", Some(detail)) => Hold::Edges(detail),
            ("edges_waiting", Some(detail)) => Hold::EdgesWaiting(detail),
            ("edges_removing", Some(detail)) => Hold::EdgesRemoving(detail),
            _ => return None,
        };
        Some(hold)
    }

    /// The flag and reason `folders status` shows.
    pub(super) fn shown(&self) -> (&'static str, String) {
        match self {
            Hold::Refused(detail) => ("refused", detail.clone()),
            Hold::RefusedLocally(detail) => ("refused", format!("{LOCAL_REFUSAL}{detail}")),
            Hold::OverLimit(words) => ("refused", format!("{OVER_LIMIT_SAID}{words}")),
            Hold::BaseUnproven => ("unproven", BASE_UNPROVEN.into()),
            Hold::BaseGone => ("judging", BASE_GONE.into()),
            Hold::CopyWithdrawn => ("unproven", COPY_WITHDRAWN.into()),
            Hold::SameAsCopy => ("unproven", SAME_AS_COPY.into()),
            Hold::CopyRefused(detail) => ("unproven", detail.clone()),
            Hold::NotUtf8 => ("encoding", NOT_UTF8.into()),
            Hold::HoldsNul => ("encoding", HOLDS_NUL.into()),
            Hold::Unreadable(detail) => ("unreadable", detail.clone()),
            Hold::Edges(detail) | Hold::EdgesWaiting(detail) => ("edges", detail.clone()),
            Hold::EdgesRemoving(detail) => ("waiting", detail.clone()),
        }
    }
}

/// The words `folders beneath` shows after "the folder holds the file back: ".
impl fmt::Display for Hold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Hold::Refused(detail) => write!(f, "refused: {detail}"),
            Hold::RefusedLocally(detail) => write!(f, "refused: {LOCAL_REFUSAL}{detail}"),
            Hold::OverLimit(words) => write!(
                f,
                "refused: {LOCAL_REFUSAL}validation ({OVER_REQUEST_LIMIT}): {OVER_REQUEST_LIMIT_WRITE}{words}"
            ),
            Hold::BaseUnproven => write!(f, "unproven: {BASE_UNPROVEN}"),
            Hold::BaseGone => write!(f, "judging: {BASE_GONE}"),
            Hold::CopyWithdrawn => write!(f, "unproven: {COPY_WITHDRAWN}"),
            Hold::SameAsCopy => write!(f, "unproven: {SAME_AS_COPY}"),
            Hold::CopyRefused(detail) => write!(f, "unproven: {detail}"),
            Hold::NotUtf8 => write!(f, "unreadable: {NOT_UTF8}"),
            Hold::HoldsNul => write!(f, "unreadable: {HOLDS_NUL}"),
            Hold::Unreadable(detail) => write!(f, "unreadable: {detail}"),
            Hold::Edges(detail) => write!(f, "edges: {detail}"),
            Hold::EdgesWaiting(detail) | Hold::EdgesRemoving(detail) => {
                write!(f, "edges, waiting: {detail}")
            }
        }
    }
}
