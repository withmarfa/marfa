//! Spans and events through `tracing`; the core installs no subscriber, and without the `telemetry` feature every macro here expands to nothing.
//! Only an operation's name, a count, an outcome word, a queued write's kind, an HTTP status and an error code (`CoreError::code`) may be recorded: never content, an id, a credential, an address, a path, a query or an error's message, which can echo any of them.

#[cfg(feature = "telemetry")]
pub(crate) mod live {
    use crate::error::CoreError;

    /// Only a `'static` `Copy` value gets through, so a borrowed string, which is where content would come from, does not compile.
    pub(crate) fn fixed<V: tracing::field::Value + Copy + 'static>(value: V) -> V {
        value
    }

    /// A stop the caller raised is not a failure: it leaves a word on the span and no event.
    pub(crate) fn failed(span: &tracing::Span, error: &CoreError) {
        if matches!(error, CoreError::Canceled) {
            span.record("outcome", "canceled");
            return;
        }
        span.record("outcome", "error");
        tracing::error!(code = error.code(), "the operation failed");
    }

    pub(crate) fn degraded(error: &CoreError) {
        tracing::warn!(code = error.code(), "a request to the server failed");
    }

    pub(crate) fn unsynced(error: &CoreError) {
        tracing::warn!(
            code = error.code(),
            "a folder holding fetched bytes could not be synced"
        );
    }

    pub(crate) fn unrelinked(error: &CoreError) {
        tracing::warn!(
            code = error.code(),
            "a document's links to a retitled item could not be rewritten"
        );
    }

    pub(crate) fn unemptied(error: &CoreError) {
        tracing::warn!(
            code = error.code(),
            "the log could not be emptied into the store"
        );
    }

    /// An error that ends the operation is recorded by the operation, once; one it carries on past is a warning here.
    pub(crate) fn unanswered(span: &tracing::Span, error: &CoreError, ends_operation: bool) {
        if matches!(error, CoreError::Canceled) {
            span.record("outcome", "canceled");
            return;
        }
        span.record("outcome", "error");
        if !ends_operation {
            degraded(error);
        }
    }
}

#[cfg(feature = "telemetry")]
macro_rules! operation {
    ($name:literal $(, $field:ident)* $(,)?) => {
        ::tracing::info_span!(
            $name,
            outcome = ::tracing::field::Empty
            $(, $field = ::tracing::field::Empty)*
        )
        .entered()
    };
}

#[cfg(not(feature = "telemetry"))]
macro_rules! operation {
    ($name:literal $(, $field:ident)* $(,)?) => {
        $crate::telemetry::Idle
    };
}

#[cfg(not(feature = "telemetry"))]
pub(crate) struct Idle;

#[cfg(feature = "telemetry")]
macro_rules! record {
    ($span:expr, $($field:ident = $value:expr),+ $(,)?) => {
        {
            $($span.record(stringify!($field), $crate::telemetry::live::fixed($value));)+
        }
    };
}

#[cfg(not(feature = "telemetry"))]
macro_rules! record {
    ($span:expr, $($field:ident = $value:expr),+ $(,)?) => {{
        let _ = &$span;
    }};
}

/// On failure the error's code goes out as an error event, or, with `unanswered` and a predicate on the error, as a warning for one request that got no answer; the predicate is the one the operation decides by.
#[cfg(feature = "telemetry")]
macro_rules! ended {
    ($span:expr, $result:expr, |$ok:ident| { $($field:ident = $value:expr),+ $(,)? }) => {
        match $result {
            Ok($ok) => {
                $crate::telemetry::record!($span, $($field = $value),+);
            }
            Err(error) => $crate::telemetry::live::failed(&$span, error),
        }
    };
    ($span:expr, $result:expr, |$ok:ident| { $($field:ident = $value:expr),+ $(,)? }, unanswered $ends:path) => {
        match $result {
            Ok($ok) => {
                $crate::telemetry::record!($span, $($field = $value),+);
            }
            Err(error) => $crate::telemetry::live::unanswered(&$span, error, $ends(error)),
        }
    };
}

#[cfg(not(feature = "telemetry"))]
macro_rules! ended {
    ($span:expr, $result:expr, |$ok:ident| { $($field:ident = $value:expr),+ $(,)? } $(, unanswered $ends:path)?) => {{
        let _ = (&$span, &$result);
    }};
}

#[cfg(feature = "telemetry")]
macro_rules! degraded {
    ($error:expr) => {
        $crate::telemetry::live::degraded($error)
    };
}

#[cfg(not(feature = "telemetry"))]
macro_rules! degraded {
    ($error:expr) => {{
        let _ = $error;
    }};
}

#[cfg(feature = "telemetry")]
macro_rules! unsynced {
    ($error:expr) => {
        $crate::telemetry::live::unsynced($error)
    };
}

#[cfg(not(feature = "telemetry"))]
macro_rules! unsynced {
    ($error:expr) => {{
        let _ = $error;
    }};
}

#[cfg(feature = "telemetry")]
macro_rules! unrelinked {
    ($error:expr) => {
        $crate::telemetry::live::unrelinked($error)
    };
}

#[cfg(not(feature = "telemetry"))]
macro_rules! unrelinked {
    ($error:expr) => {{
        let _ = $error;
    }};
}

#[cfg(feature = "telemetry")]
macro_rules! unemptied {
    ($error:expr) => {
        $crate::telemetry::live::unemptied($error)
    };
}

#[cfg(not(feature = "telemetry"))]
macro_rules! unemptied {
    ($error:expr) => {{
        let _ = $error;
    }};
}

pub(crate) use {degraded, ended, operation, record, unemptied, unrelinked, unsynced};

/// Numbers only, and the release: this list is the whole of what the report carries.
#[derive(Debug)]
#[cfg_attr(
    not(feature = "telemetry"),
    allow(dead_code, reason = "nothing reads the figures without the feature")
)]
pub(crate) struct WatchReport {
    pub(crate) cpu_millis: Option<u64>,
    pub(crate) resident_bytes: Option<u64>,
    pub(crate) peak_resident_bytes: Option<u64>,
    pub(crate) uptime_seconds: u64,
    pub(crate) folders: u64,
    pub(crate) files: Option<u64>,
    pub(crate) full_passes: u64,
    pub(crate) quick_passes: u64,
    pub(crate) release: &'static str,
}

#[cfg(feature = "telemetry")]
pub(crate) fn watch_report(report: &WatchReport) {
    let span = operation!(
        "watch_report",
        cpu_millis,
        resident_bytes,
        peak_resident_bytes,
        uptime_seconds,
        folders,
        files,
        full_passes,
        quick_passes,
        release
    );
    record!(
        span,
        uptime_seconds = report.uptime_seconds,
        folders = report.folders,
        full_passes = report.full_passes,
        quick_passes = report.quick_passes,
        release = report.release,
    );
    if let Some(files) = report.files {
        record!(span, files = files);
    }
    if let Some(cpu) = report.cpu_millis {
        record!(span, cpu_millis = cpu);
    }
    if let Some(resident) = report.resident_bytes {
        record!(span, resident_bytes = resident);
    }
    if let Some(peak) = report.peak_resident_bytes {
        record!(span, peak_resident_bytes = peak);
    }
}

#[cfg(not(feature = "telemetry"))]
pub(crate) fn watch_report(_: &WatchReport) {}

/// For work handed to a thread of its own: a host that installed a subscriber for one thread alone would otherwise hear nothing of it.
#[cfg(feature = "telemetry")]
pub(crate) struct Carried(tracing::Dispatch);

#[cfg(feature = "telemetry")]
impl Carried {
    pub(crate) fn here() -> Carried {
        Carried(tracing::dispatcher::get_default(Clone::clone))
    }

    pub(crate) fn run<T>(&self, work: impl FnOnce() -> T) -> T {
        tracing::dispatcher::with_default(&self.0, work)
    }
}

#[cfg(not(feature = "telemetry"))]
pub(crate) struct Carried;

#[cfg(not(feature = "telemetry"))]
impl Carried {
    pub(crate) fn here() -> Carried {
        Carried
    }

    pub(crate) fn run<T>(&self, work: impl FnOnce() -> T) -> T {
        work()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// One file names `tracing`, so a field can only be added where a reviewer will look; a default `#[instrument]` would record every argument, content included.
    #[test]
    fn only_this_file_names_tracing() {
        fn rust_files(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    rust_files(&path, found);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    found.push(path);
                }
            }
        }
        let mut files = Vec::new();
        rust_files(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let named: Vec<_> = files
            .iter()
            .filter(|path| !path.ends_with("telemetry.rs") && !path.ends_with("telemetry_tests.rs"))
            .filter(|path| {
                let source = std::fs::read_to_string(path).unwrap();
                source.contains("tracing::") || source.contains("#[instrument")
            })
            .collect();
        assert!(named.is_empty(), "{named:?}");
        assert!(files.iter().any(|path| path.ends_with("telemetry.rs")));
    }
}
