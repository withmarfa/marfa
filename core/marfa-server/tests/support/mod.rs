use marfa_server::app::{App, stored};
use marfa_server::db::Write;

pub async fn commit_unpublished(app: &App, key: &str, value: &str) {
    let rows = vec![(key.to_string(), Some(value.to_string()))];
    let clock = app.clock.clone();
    app.db
        .write(Write::own(), move |tx| {
            stored::write_rows(tx, &rows, &clock)
        })
        .await
        .unwrap();
}

pub async fn remove_unpublished(app: &App, key: &str) {
    let rows = vec![(key.to_string(), None)];
    let clock = app.clock.clone();
    app.db
        .write(Write::own(), move |tx| {
            stored::write_rows(tx, &rows, &clock)
        })
        .await
        .unwrap();
}
