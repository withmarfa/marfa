use crate::{Attachments, FileBudget, FileCache, NotHeld, NotHeldReason};

impl From<marfa_core::FileBudget> for FileBudget {
    fn from(budget: marfa_core::FileBudget) -> Self {
        match budget {
            marfa_core::FileBudget::Default => FileBudget::Default,
            marfa_core::FileBudget::Bytes(bytes) => FileBudget::Bytes { bytes },
            marfa_core::FileBudget::KeepAll => FileBudget::KeepAll,
        }
    }
}

impl From<FileBudget> for marfa_core::FileBudget {
    fn from(budget: FileBudget) -> Self {
        match budget {
            FileBudget::Default => marfa_core::FileBudget::Default,
            FileBudget::Bytes { bytes } => marfa_core::FileBudget::Bytes(bytes),
            FileBudget::KeepAll => marfa_core::FileBudget::KeepAll,
        }
    }
}

impl From<marfa_core::FileCache> for FileCache {
    fn from(cache: marfa_core::FileCache) -> Self {
        FileCache {
            setting: cache.setting.into(),
            budget: cache.budget,
            held: cache.held,
            held_unreadable: cache.held_unreadable,
            removable: cache.removable,
            volume_unreadable: cache.volume_unreadable,
            backup_mark_failure: cache.backup_mark_failure,
            attachments: cache.attachments.map(Into::into),
        }
    }
}

impl From<marfa_core::NotHeldReason> for NotHeldReason {
    fn from(reason: marfa_core::NotHeldReason) -> Self {
        use marfa_core::NotHeldReason as Why;
        match reason {
            Why::NotFetched => NotHeldReason::NotFetched,
            Why::NoRoom => NotHeldReason::NoRoom,
            Why::Unreachable => NotHeldReason::Unreachable,
            Why::RateLimited => NotHeldReason::RateLimited,
            Why::Absent => NotHeldReason::Absent,
            Why::Failed => NotHeldReason::Failed,
            Why::NotInCopy => NotHeldReason::NotInCopy,
        }
    }
}

impl From<marfa_core::Attachments> for Attachments {
    fn from(found: marfa_core::Attachments) -> Self {
        Attachments {
            held: found.held,
            held_bytes: found.held_bytes,
            partial_bytes: found.partial_bytes,
            not_held: found.not_held,
            not_held_bytes: found.not_held_bytes,
            not_held_by_reason: found
                .not_held_by_reason
                .into_iter()
                .map(|group| NotHeld {
                    reason: group.reason.into(),
                    attachments: group.attachments,
                    bytes: group.bytes,
                    unstated: group.unstated,
                })
                .collect(),
        }
    }
}
