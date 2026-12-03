fn clock() -> std::time::SystemTime {
    let now = std::time::SystemTime::now();
    match crate::fault::named("clock-offset").and_then(|ms| ms.parse::<i64>().ok()) {
        Some(ms) if ms >= 0 => now + std::time::Duration::from_millis(ms.unsigned_abs()),
        Some(ms) => now - std::time::Duration::from_millis(ms.unsigned_abs()),
        None => now,
    }
}

pub fn now_iso() -> String {
    iso_at(clock())
}

pub fn now_millis() -> i64 {
    millis_at(clock())
}

pub(crate) fn millis_at(at: std::time::SystemTime) -> i64 {
    at.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

pub(crate) fn iso_at(at: std::time::SystemTime) -> String {
    marfa_rules::time::written(millis_at(at))
}
