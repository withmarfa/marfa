use super::compile::Sql;
use super::reach::Reach;
use crate::app::items::Reader;
use crate::app::refusal::Result;

const PRESENT_SOURCES: &str = "WITH RECURSIVE present(name) AS (
        SELECT MIN(source) FROM items WHERE source > ?1
        UNION ALL
        SELECT (SELECT MIN(source) FROM items WHERE source > present.name)
        FROM present WHERE present.name IS NOT NULL
    ) SELECT name FROM present WHERE name IS NOT NULL";

fn any_row(read: &Reader<'_, '_>, reach: &Reach, source: &str) -> Result<bool> {
    let mut sql = Sql::new("SELECT EXISTS (SELECT 1 FROM items i WHERE i.source = ");
    sql.bind(source.to_string());
    sql.push(" AND ");
    reach.clause(&mut sql, "i", false);
    sql.push(")");
    let mut statement = read.tx.prepare_cached(&sql.text)?;
    Ok(statement.query_row(rusqlite::params_from_iter(&sql.values), |row| row.get(0))?)
}

pub(crate) fn carries(read: &Reader<'_, '_>, source: &str) -> Result<bool> {
    any_row(read, &Reach::held(read)?, source)
}

/// Gives `take` each source after `after` that an item the caller lists carries, in order, until it
/// answers `false`.
pub(crate) fn carried(
    read: &Reader<'_, '_>,
    after: &str,
    mut take: impl FnMut(String) -> Result<bool>,
) -> Result<()> {
    let reach = Reach::held(read)?;
    let every = read.caller.manages_keys();
    let mut statement = read.tx.prepare_cached(PRESENT_SOURCES)?;
    for source in statement.query_map([after], |row| row.get::<_, String>(0))? {
        let source = source?;
        if (every || any_row(read, &reach, &source)?) && !take(source)? {
            break;
        }
    }
    Ok(())
}
