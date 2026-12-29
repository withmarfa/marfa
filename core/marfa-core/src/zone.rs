//! The zone a local read counts its days in.

use marfa_rules::filter::{Today, parse};
use marfa_rules::recurrence::Zone;

use crate::{Core, CoreError, Result, store};

/// The zone a caller names, which the copy's reads take as an IANA name.
pub(crate) fn named(time_zone: Option<&str>) -> Result<Option<Zone>> {
    time_zone
        .map(|name| {
            Zone::named(name)
                .ok_or_else(|| CoreError::Invalid(format!("unknown time zone {name:?}")))
        })
        .transpose()
}

pub(crate) fn device_zone() -> Zone {
    jiff::tz::reset_system_time_zone_cache();
    let system = jiff::tz::TimeZone::try_system()
        .ok()
        .map(Zone::from_time_zone);
    // `/etc/localtime` can be a copy that names no zone, which the platform may still name. A rule in `TZ` names none, and stands.
    let settled = system
        .as_ref()
        .is_some_and(|zone| zone.name().is_some() || std::env::var_os("TZ").is_some());
    let platform = || {
        iana_time_zone::get_timezone()
            .ok()
            .and_then(|name| Zone::named(&name))
    };
    (!settled)
        .then(platform)
        .flatten()
        .or(system)
        .unwrap_or(Zone::UTC)
}

/// Today by the device's clock, in `zone` or else the device's own.
pub(crate) fn today(zone: Option<&Zone>) -> Today {
    Today::at(
        store::now_millis(),
        zone.cloned().unwrap_or_else(device_zone),
    )
}

impl Core {
    /// When a list or a search with this filter next answers differently by the date alone: the next start of a day in `time_zone`, or in the device's zone where none is named. None where the filter holds no date relative to today. An unknown zone is refused `Invalid`.
    pub fn filter_changes_at(
        &self,
        filter: &str,
        time_zone: Option<&str>,
    ) -> Result<Option<String>> {
        let zone = named(time_zone)?;
        if !parse(filter)?.is_relative() {
            return Ok(None);
        }
        let next = zone
            .unwrap_or_else(device_zone)
            .next_day(store::now_millis());
        Ok(Some(marfa_rules::time::written(next)))
    }

    /// As [`Core::filter_changes_at`], for the items and groups of a held view.
    pub fn view_changes_at(&self, id: &str, time_zone: Option<&str>) -> Result<Option<String>> {
        let view = self.view(id)?.ok_or_else(|| crate::views::not_held(id))?;
        match view
            .settings
            .get("query")
            .and_then(|query| query.get("filter"))
            .and_then(|filter| filter.as_str())
        {
            Some(filter) => self.filter_changes_at(filter, time_zone),
            None => named(time_zone).map(|_| None),
        }
    }
}
