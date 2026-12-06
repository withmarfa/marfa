//! The query of the two routes that end a sign-in, which preview what they end on `dry_run=true`.

use axum::http::Uri;

use crate::app::oauth::grants::Ending;
use crate::app::refusal::{Refusal, Result};
use crate::http::query;

pub enum Ask {
    Preview,
    End(Option<String>),
}

pub fn asked(uri: &Uri) -> Result<(Ending, Ask)> {
    query::only(uri, &["revoke_keys", "remove_data", "dry_run", "confirm"])?;
    let ending = Ending {
        revoke_keys: query::flag(uri, "revoke_keys")?.unwrap_or(false),
        remove_data: query::flag(uri, "remove_data")?.unwrap_or(false),
    };
    let dry_run = query::flag(uri, "dry_run")?.unwrap_or(false);
    let confirm = query::text(uri, "confirm")?;
    if confirm.as_deref() == Some("") {
        return Err(Refusal::validation("confirm is the text a dry run gave.")
            .with_detail("field", "confirm"));
    }
    if dry_run && confirm.is_some() {
        return Err(
            Refusal::validation("A dry run takes no confirm.").with_detail("field", "confirm")
        );
    }
    Ok((
        ending,
        if dry_run {
            Ask::Preview
        } else {
            Ask::End(confirm)
        },
    ))
}
