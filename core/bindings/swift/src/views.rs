//! Local view reads and writes through the server's view door.

use crate::guard::guarded;
use crate::{Completeness, Core, Found, ItemState, JsonObject, JsonValue, Listing, MarfaError};

#[derive(Debug, Clone, uniffi::Record)]
pub struct ViewRow {
    pub id: String,
    pub version: i64,
    pub state: ItemState,
    pub settings: JsonObject,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct Views {
    pub views: Vec<ViewRow>,
    pub completeness: Completeness,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ViewGroup {
    pub key: JsonValue,
    pub count: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ViewGroups {
    pub groups: Vec<ViewGroup>,
    pub completeness: Completeness,
}

fn row(value: marfa_core::ViewRow) -> ViewRow {
    ViewRow {
        id: value.id,
        version: value.version,
        state: value.state.into(),
        settings: value.settings.into(),
    }
}

guarded! {
    #[uniffi::export]
    impl Core {
        pub fn create_view(
            &self,
            settings: JsonObject,
            idempotency_key: Option<String>,
        ) -> Result<ViewRow, MarfaError> {
            Ok(row(self.inner.create_view(
                &settings.into_map()?,
                idempotency_key.as_deref(),
            )?))
        }

        pub fn change_view(
            &self,
            id: String,
            changes: JsonObject,
            version: i64,
            idempotency_key: Option<String>,
        ) -> Result<ViewRow, MarfaError> {
            Ok(row(self.inner.change_view(
                &id,
                &changes.into_map()?,
                version,
                idempotency_key.as_deref(),
            )?))
        }

        pub fn delete_view(
            &self,
            id: String,
            idempotency_key: Option<String>,
        ) -> Result<(), MarfaError> {
            Ok(self.inner.delete_view(&id, idempotency_key.as_deref())?)
        }

        pub fn list_views(&self) -> Result<Views, MarfaError> {
            let rows = self.inner.list_views()?;
            Ok(Views {
                views: rows.rows.into_iter().map(row).collect(),
                completeness: rows.completeness.into(),
            })
        }

        pub fn view(&self, id: String) -> Result<Option<ViewRow>, MarfaError> {
            Ok(self.inner.view(&id)?.map(row))
        }

        pub fn list_in_view(
            &self,
            id: String,
            limit: Option<u32>,
            offset: Option<u32>,
            time_zone: Option<String>,
        ) -> Result<Listing, MarfaError> {
            Ok(crate::listing(self.inner.list_in_view_kept(
                &id,
                limit,
                offset,
                time_zone.as_deref(),
            )?))
        }

        pub fn search_in_view(
            &self,
            query: String,
            id: String,
            limit: u32,
            time_zone: Option<String>,
        ) -> Result<Found, MarfaError> {
            Ok(crate::found(self.inner.search_in_view_kept(
                &query,
                &id,
                limit as usize,
                time_zone.as_deref(),
            )?))
        }

        /// When a list or a search with this filter next answers differently by the date alone, as RFC 3339 in UTC: the next start of a day in `time_zone`, or in the device's zone where none is named.
        /// `nil` where the filter holds no date relative to today. Ask before you read the list, so that a midnight between the two is not missed.
        pub fn filter_changes_at(
            &self,
            filter: String,
            time_zone: Option<String>,
        ) -> Result<Option<String>, MarfaError> {
            Ok(self.inner.filter_changes_at(&filter, time_zone.as_deref())?)
        }

        /// As `filter_changes_at`, for the items and groups of a held view.
        pub fn view_changes_at(
            &self,
            id: String,
            time_zone: Option<String>,
        ) -> Result<Option<String>, MarfaError> {
            Ok(self.inner.view_changes_at(&id, time_zone.as_deref())?)
        }

        pub fn view_groups(
            &self,
            id: String,
            time_zone: Option<String>,
        ) -> Result<ViewGroups, MarfaError> {
            let rows = self.inner.view_groups(&id, time_zone.as_deref())?;
            Ok(ViewGroups {
                groups: rows
                    .rows
                    .into_iter()
                    .map(|group| ViewGroup {
                        key: group.key.into(),
                        count: group.count,
                    })
                    .collect(),
                completeness: rows.completeness.into(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn view_writes_cross_the_swift_boundary_and_keep_offline_errors() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(
            dir.path().join("copy.sqlite").display().to_string(),
            None,
            None,
            None,
        )
        .unwrap();
        let settings: JsonObject =
            json!({"title":"Notes","query":{},"sort":[{"by":"title","direction":"asc"}]})
                .as_object()
                .unwrap()
                .clone()
                .into();
        assert!(matches!(
            core.create_view(settings, Some("create-view".into())),
            Err(MarfaError::NoServer { .. })
        ));
        let changes: JsonObject = json!({"title":"Renamed"})
            .as_object()
            .unwrap()
            .clone()
            .into();
        assert!(matches!(
            core.change_view("view".into(), changes, 1, Some("change-view".into())),
            Err(MarfaError::NoServer { .. })
        ));
        assert!(matches!(
            core.delete_view("view".into(), Some("delete-view".into())),
            Err(MarfaError::NoServer { .. })
        ));
    }

    #[test]
    fn views_cross_the_swift_boundary_with_json_settings_and_scalar_group_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("copy.sqlite").display().to_string();
        let core = Core::open(path.clone(), None, None, None).unwrap();
        let db = rusqlite::Connection::open(path).unwrap();
        for (key, value) in [
            ("event_cursor", "10"),
            ("instance_id", "test-instance"),
            ("reach", &"a".repeat(64)),
            ("slice_types", r#"["core.note","system.view"]"#),
            ("slice_tier", "all"),
        ] {
            db.execute("INSERT OR REPLACE INTO meta VALUES (?1,?2)", [key, value])
                .unwrap();
        }
        let settings = json!({"title":"Notes","query":{"types":["core.note"]},"sort":[{"by":"properties.amount","direction":"asc"}],
            "group":{"by":"tags"}});
        for (id, kind, properties) in [
            ("view", "system.view", settings.clone()),
            ("a", "core.note", json!({"title":"Note a","amount":4})),
            ("b", "core.note", json!({"title":"Note b","amount":2})),
        ] {
            db.execute("INSERT INTO items (id,type,state,tier,version,schema_version,source,occurred_at,created_at,updated_at,properties) VALUES (?1,?2,'active','library',1,1,'test',?3,?3,?3,?4)", rusqlite::params![id,kind,"2026-01-01T00:00:00Z",properties.to_string()]).unwrap();
        }
        db.execute_batch("INSERT INTO tags VALUES ('a','work',0); INSERT INTO items_fts(rowid,title) SELECT seq,json_extract(properties,'$.title') FROM items WHERE type='core.note';").unwrap();
        let views = core.list_views().unwrap();
        assert_eq!(views.completeness, Completeness::Complete);
        assert_eq!(views.views.len(), 1);
        assert_eq!(
            serde_json::Value::Object(
                core.view("view".into())
                    .unwrap()
                    .unwrap()
                    .settings
                    .into_map()
                    .unwrap()
            ),
            settings
        );
        assert!(core.view("absent".into()).unwrap().is_none());
        let listed = core
            .list_in_view("view".into(), Some(1), Some(1), None)
            .unwrap();
        assert_eq!(listed.items()[0].id, "a");
        let groups = core
            .view_groups("view".into(), Some("Europe/London".into()))
            .unwrap();
        assert_eq!(groups.groups[0].key, JsonValue::String("work".into()));
        assert_eq!(groups.groups[0].count, 1);
        assert_eq!(groups.groups[1].key, JsonValue::Null);
        assert_eq!(
            core.search_in_view("Note".into(), "view".into(), 5, None)
                .unwrap()
                .hits
                .len(),
            2
        );
        db.execute(
            "UPDATE items SET properties=?1 WHERE id='view'",
            [
                json!({"title":"Refused","query":{"types":["core.file"]},"sort":settings["sort"]})
                    .to_string(),
            ],
        )
        .unwrap();
        assert!(matches!(
            core.list_in_view("view".into(), None, None, None),
            Err(MarfaError::Invalid { .. })
        ));
    }
}
