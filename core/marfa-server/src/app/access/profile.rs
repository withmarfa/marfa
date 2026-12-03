use super::{Axis, Caller, Level};
use crate::app::refusal::{Code, Refusal, Result};

impl Caller {
    pub fn reads_profile(&self, field: &str) -> bool {
        self.level_on(Axis::Profile, field) >= Level::Read
    }

    pub fn require_profile(&self, field: &str, level: Level) -> Result<()> {
        if self.level_on(Axis::Profile, field) >= level {
            return Ok(());
        }
        Err(Refusal::new(
            Code::Forbidden,
            format!("Missing profile.{field}:{} permission", level.word()),
        )
        .with_detail("profile_field", field)
        .with_detail("required", level.word()))
    }
}
