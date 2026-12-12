//! A receiver for the `log` crate, so what our dependencies log is kept (#221).
//!
//! This app does not log through `log`: `crate::log` is its own file, and
//! DEVELOPMENT.md §13 says why. But crates it depends on do (the HTTP, TLS and
//! WebSocket stacks among them), and with no logger installed to receive it,
//! every record they make is dropped at the facade.
//!
//! ## Where a record goes
//!
//! `route` decides; `BridgeLogger` only carries the answer out.
//!
//! - A warning or an error comes to `daemon.log`, tagged with the crate that
//!   logged it.
//! - Everything quieter is dropped. Info from an HTTP or TLS stack is the kind
//!   of line that rotates a session's real errors out of the file.

use crate::log::Level;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Route<'a> {
    /// A line for `daemon.log`.
    App {
        level: Level,
        tag: &'a str,
        message: &'a str,
    },
    Drop,
}

/// Where one record goes. Pure, so the whole policy is tested here rather
/// than by reading a file back.
pub(super) fn route<'a>(target: &'a str, level: ::log::Level, message: &'a str) -> Route<'a> {
    // `log::Level` orders Error < Warn < Info, so `>` reads as "more verbose
    // than".
    if level > ::log::Level::Warn {
        return Route::Drop;
    }
    // The first segment of a record's target is its crate.
    let crate_name = target.split("::").next().unwrap_or(target);
    Route::App {
        level: to_level(level),
        tag: crate_name,
        message,
    }
}

fn to_level(level: ::log::Level) -> Level {
    match level {
        ::log::Level::Error => Level::Error,
        ::log::Level::Warn => Level::Warn,
        ::log::Level::Info => Level::Info,
        ::log::Level::Debug | ::log::Level::Trace => Level::Debug,
    }
}

struct BridgeLogger;

impl ::log::Log for BridgeLogger {
    fn enabled(&self, metadata: &::log::Metadata) -> bool {
        // The level alone decides, so a route for an empty message answers
        // the question exactly.
        route(metadata.target(), metadata.level(), "") != Route::Drop
    }

    fn log(&self, record: &::log::Record) {
        // Formatted only for a record that survives the level check.
        if !self.enabled(record.metadata()) {
            return;
        }
        let message = record.args().to_string();
        if let Route::App {
            level,
            tag,
            message,
        } = route(record.target(), record.level(), &message)
        {
            crate::log::write(level, tag, message);
        }
    }

    fn flush(&self) {}
}

/// Installs the receiver. Once per process; a second call is a no-op, which
/// is what a test that starts a daemon twice needs.
pub(super) fn install() {
    if ::log::set_boxed_logger(Box::new(BridgeLogger)).is_ok() {
        // A warning is the most any route lets through, so records below it
        // are skipped at the macro rather than formatted and then dropped.
        ::log::set_max_level(::log::LevelFilter::Warn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::log::Level as L;

    #[test]
    fn warnings_and_errors_come_to_our_log_tagged_with_their_crate() {
        assert_eq!(
            route("rustls::conn", L::Warn, "bad cert"),
            Route::App {
                level: Level::Warn,
                tag: "rustls",
                message: "bad cert"
            }
        );
        assert_eq!(
            route("reqwest", L::Error, "boom"),
            Route::App {
                level: Level::Error,
                tag: "reqwest",
                message: "boom"
            }
        );
    }

    #[test]
    fn everything_quieter_is_dropped() {
        assert_eq!(route("hyper::client", L::Info, "connected"), Route::Drop);
        assert_eq!(
            route("tungstenite::protocol", L::Debug, "frame"),
            Route::Drop
        );
        assert_eq!(route("tauri", L::Trace, "x"), Route::Drop);
    }

    #[test]
    fn levels_map_one_to_one_and_trace_folds_into_debug() {
        assert_eq!(to_level(L::Error), Level::Error);
        assert_eq!(to_level(L::Warn), Level::Warn);
        assert_eq!(to_level(L::Info), Level::Info);
        assert_eq!(to_level(L::Debug), Level::Debug);
        assert_eq!(to_level(L::Trace), Level::Debug);
    }
}
