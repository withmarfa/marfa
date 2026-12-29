//! The zone a local read counts its days in.

use marfa_rules::filter::{Today, parse};
use marfa_rules::recurrence::Zone;

use crate::{Core, CoreError, Result, store};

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
    (!settled)
        .then(platform_zone)
        .flatten()
        .or(system)
        .unwrap_or(Zone::UTC)
}

fn platform_zone() -> Option<Zone> {
    iana_time_zone::get_timezone()
        .ok()
        .and_then(|name| Zone::named(&name))
}

/// The IANA name of the device's own zone, for a request to carry. Where `TZ` holds a rule, which has no name, it is the zone the platform names. None where the platform names none.
pub fn device_zone_name() -> Option<String> {
    let named = |zone: Zone| {
        let name = zone.name().filter(|name| Zone::named(name).is_some());
        name.map(str::to_string)
    };
    named(device_zone()).or_else(|| platform_zone().and_then(named))
}

pub(crate) fn today(zone: Option<&Zone>) -> Today {
    Today::at(
        store::now_millis(),
        zone.cloned().unwrap_or_else(device_zone),
    )
}

impl Core {
    /// When a list or a search with this filter next answers differently by the date alone: the next start of a day in `time_zone`, or in the device's zone where none is named. None where the filter holds no date relative to today. An unknown zone is refused `Invalid`. Ask before the list is read, so that a midnight between the two is not missed.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_in_tz_sets_the_days_and_leaves_the_name_to_the_platform() {
        // SAFETY: One process for each test, so nothing else reads the environment.
        unsafe { std::env::set_var("TZ", "CET-1CEST,M3.5.0,M10.5.0/3") };
        assert_eq!(device_zone().name(), None);
        let platform = platform_zone().and_then(|zone| zone.name().map(str::to_string));
        assert_eq!(device_zone_name(), platform);
        // SAFETY: One process for each test, so nothing else reads the environment.
        unsafe { std::env::set_var("TZ", "Asia/Kathmandu") };
        assert_eq!(device_zone_name().as_deref(), Some("Asia/Kathmandu"));
    }
}
