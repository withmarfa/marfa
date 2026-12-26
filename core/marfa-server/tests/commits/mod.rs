use std::path::Path;

use rusqlite::Connection;

/// Its mark changes when another connection commits, and only then.
pub struct Commits(Connection);

impl Commits {
    pub fn beside(folder: &Path) -> Commits {
        Commits(Connection::open(folder.join("marfa.db")).unwrap())
    }

    pub fn mark(&self) -> i64 {
        self.0
            .pragma_query_value(None, "data_version", |row| row.get(0))
            .unwrap()
    }
}
