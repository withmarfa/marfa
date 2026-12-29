use std::convert::Infallible;
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::Extensions;
use axum::http::request::Parts;
use marfa_rules::filter::Today;
use marfa_rules::recurrence::Zone;

use super::items::invalid_field;
use crate::app::App;
use crate::app::refusal::Result;

/// The time a request's relative dates count from: now, or when the transfer that sends it was asked for.
#[derive(Clone, Copy)]
pub struct Taken(i64);

impl Taken {
    pub fn now(app: &App) -> Taken {
        Taken(app.clock.now_ms())
    }

    pub fn carry(ms: i64, extensions: &mut Extensions) {
        extensions.insert(Taken(ms));
    }

    /// Today in the zone named at `path`, UTC where none is. An unknown name is refused.
    pub fn today(self, path: &str, time_zone: Option<&str>) -> Result<Today> {
        let zone = Zone::asked(time_zone).map_err(|message| invalid_field(path, message))?;
        Ok(Today::at(self.0, zone))
    }
}

impl FromRequestParts<Arc<App>> for Taken {
    type Rejection = Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        app: &Arc<App>,
    ) -> std::result::Result<Taken, Infallible> {
        let carried = parts.extensions.get::<Taken>().copied();
        Ok(carried.unwrap_or_else(|| Taken::now(app)))
    }
}
