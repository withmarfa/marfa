use super::words;
use crate::app::oauth::naming::Mark;

pub(super) struct MarkShown {
    pub icon: &'static str,
    pub words: String,
    pub line: Option<String>,
}

impl MarkShown {
    pub fn of(mark: &Mark) -> MarkShown {
        let (icon, line) = match mark {
            Mark::Verified { .. } => ("link", None),
            Mark::Unverified { sends_back } => {
                ("person", sends_back.as_ref().map(words::sends_back))
            }
        };
        MarkShown {
            icon,
            words: words::mark(mark),
            line,
        }
    }

    pub fn explained(mark: &Mark) -> MarkShown {
        let shown = MarkShown::of(mark);
        match mark {
            Mark::Verified { .. } => MarkShown {
                line: Some(words::NOT_REVIEWED.to_string()),
                ..shown
            },
            Mark::Unverified { .. } => shown,
        }
    }
}
