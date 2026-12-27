use serde_json::json;

use super::{Axis, Caller, Level, Permission};
use crate::app::refusal::{Code, Refusal, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Door {
    Register,
    Replace,
    Change,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchemaKind {
    Types,
    EdgeTypes,
}

impl SchemaKind {
    const fn subresource(self) -> &'static str {
        match self {
            SchemaKind::Types => "types",
            SchemaKind::EdgeTypes => "edge_types",
        }
    }
}

/// Each item names an app the owner approved and what it holds, so it is read as the grants are.
pub(super) const SIGN_IN_TYPE: &str = "system.connection";

pub(super) fn grant(axis: Axis, name: &str, level: Level) -> serde_json::Value {
    json!({ "kind": axis.kind(), "name": name, "level": level.word() })
}

/// The scope that would give a refusal's `details.grant`.
pub fn grant_scope(grant: &serde_json::Value) -> Option<String> {
    let text = |field| grant.get(field).and_then(serde_json::Value::as_str);
    let (kind, name) = (text("kind")?, text("name")?);
    let axis = Axis::ALL.into_iter().find(|axis| axis.kind() == kind)?;
    let level = [Level::Read, Level::Write]
        .into_iter()
        .find(|level| text("level") == Some(level.word()))?;
    Some(axis.scope(name, level))
}

impl Caller {
    pub(super) fn level_on(&self, axis: Axis, name: &str) -> Level {
        if self.withholds_sign_ins(axis, name) {
            return Level::None;
        }
        match self {
            Caller::Local(_) | Caller::Server => Level::Write,
            Caller::Owner(_) => Level::None,
            Caller::Key(key) | Caller::App { key, .. } => axis.level(key.grants.map(axis), name),
        }
    }

    fn withholds_sign_ins(&self, axis: Axis, name: &str) -> bool {
        axis == Axis::Type
            && name == SIGN_IN_TYPE
            && self
                .key()
                .is_some_and(|key| !key.grants.holds(Permission::GrantsManage))
    }

    pub fn require_metadata(&self, registry: SchemaKind, level: Level) -> Result<()> {
        let subresource = registry.subresource();
        if self.level_on(Axis::Metadata, subresource) >= level {
            return Ok(());
        }
        Err(Refusal::new(
            Code::Forbidden,
            format!("Missing metadata.{subresource}:{} permission", level.word()),
        )
        .with_detail("metadata_subresource", subresource)
        .with_detail("required", level.word()))
    }

    pub fn require_door(&self, registry: SchemaKind, door: Door) -> Result<()> {
        let by_map = match door {
            Door::Register => true,
            Door::Replace => {
                registry == SchemaKind::Types && !self.holds(Permission::SchemaWrite) && {
                    self.level_on(Axis::Metadata, registry.subresource()) >= Level::Write
                }
            }
            Door::Change => false,
        };
        if door == Door::Replace && by_map {
            return Ok(());
        }
        if by_map {
            self.require_metadata(registry, Level::Write)
        } else {
            self.require(Permission::SchemaWrite)
        }
    }

    pub fn require_guidance(
        &self,
        stored: Option<&str>,
        next: Option<&str>,
        at: &str,
    ) -> Result<()> {
        if stored == next {
            return Ok(());
        }
        if self.holds(Permission::SchemaWrite) {
            if matches!(self, Caller::App { .. }) {
                return self.require_step_up(Permission::SchemaWrite, at);
            }
            if !self.app_made() {
                return Ok(());
            }
            return Err(Refusal::new(
                Code::Forbidden,
                "Type guidance is written by the owner: through an app they signed in to recently, the local command or a key they made. A key an app made, or one no record names a maker for, cannot add, change or remove it.",
            )
            .with_detail("changes", vec!["guidance"]));
        }
        Err(Refusal::new(
            Code::Forbidden,
            "Adding, changing, or removing type guidance requires schema.write.",
        )
        .with_detail("required_scope", Permission::SchemaWrite.word())
        .with_detail("changes", vec!["guidance"]))
    }

    pub fn require_type(&self, name: &str, level: Level) -> Result<()> {
        if self.key().is_some() && level == Level::Write && name.split('.').next() == Some("system")
        {
            return Err(Refusal::new(
                Code::TypeNotPermitted,
                "Reserved namespace: platform-managed operations write system.* items; \
                 credentials cannot write them directly.",
            ));
        }
        self.require_type_map(name, level)
    }

    pub(super) fn require_type_map(&self, name: &str, level: Level) -> Result<()> {
        if self.withholds_sign_ins(Axis::Type, name) {
            return Err(super::requires(Permission::GrantsManage));
        }
        let held = self.level_on(Axis::Type, name);
        if held >= level {
            return Ok(());
        }
        let message = if held == Level::None {
            format!("No access to type \"{name}\"")
        } else {
            format!("Write access to type \"{name}\" denied")
        };
        Err(Refusal::new(Code::TypeNotPermitted, message)
            .with_detail("grant", grant(Axis::Type, name, level)))
    }

    pub fn require_edge(&self, name: &str, level: Level) -> Result<()> {
        if self.level_on(Axis::Edge, name) >= level {
            return Ok(());
        }
        Err(Refusal::new(
            Code::EdgeTypeNotPermitted,
            format!("Missing edge.{name}:{} permission", level.word()),
        )
        .with_detail("edge_type", name)
        .with_detail("required", level.word())
        .with_detail("grant", grant(Axis::Edge, name, level)))
    }

    pub fn require_dependency(&self, name: &str, shipped: bool) -> Result<()> {
        if shipped {
            Ok(())
        } else {
            self.require_type(name, Level::Write)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grant_a_refusal_names_reads_back_as_the_scope_that_gives_it() {
        for (axis, name, scope) in [
            (Axis::Type, "core.note", "core.note:write"),
            (Axis::Edge, "about", "edge.about:write"),
            (Axis::Extension, "app.cursor", "extension.app.cursor:write"),
            (Axis::Extension, "my notes", "extension.*:write"),
            (Axis::Metadata, "types", "metadata.types:write"),
            (Axis::Profile, "email", "profile.email:write"),
        ] {
            let named = grant(axis, name, Level::Write);
            assert_eq!(grant_scope(&named).as_deref(), Some(scope));
        }
        for unknown in [
            json!({ "kind": "table", "name": "x", "level": "read" }),
            json!({ "kind": "type", "name": "core.note", "level": "none" }),
            json!({ "kind": "type", "level": "read" }),
        ] {
            assert_eq!(grant_scope(&unknown), None, "{unknown}");
        }
    }
}
