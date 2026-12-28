//! WebView2's remote debugging port on the main window, so that CI can drive
//! the window a person would use (`scripts/player-webview2.mjs`).
//!
//! The usual switch, `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`, is ignored by an
//! elevated process, and GitHub's Windows runners are elevated. So the app
//! passes the argument itself.

use crate::{info, warn};

/// Names the port to open. Unset, the window is built as it always was.
pub(crate) const DEBUG_PORT_ENV: &str = "KAGE_WEBVIEW2_DEBUG_PORT";

/// What wry 0.55.1 passes to WebView2 when the builder is given nothing.
/// `additional_browser_args` **replaces** these, so they are passed again or
/// the window under test would not be the one that ships. Check this against
/// wry's `webview2/mod.rs` whenever wry moves.
const WRY_DEFAULT_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required";

/// The port the variable's value names, or `None` if it names none.
fn port(value: Option<&str>) -> Option<u16> {
    value?.trim().parse::<u16>().ok().filter(|port| *port != 0)
}

/// The whole argument string for a value of the variable.
fn browser_args(value: Option<&str>) -> Option<String> {
    port(value).map(|port| format!("{WRY_DEFAULT_ARGS} --remote-debugging-port={port}"))
}

/// Adds the debugging port to the window being built, if the variable asks.
pub(crate) fn with_debug_port<'a, R: tauri::Runtime, M: tauri::Manager<R>>(
    builder: tauri::WebviewWindowBuilder<'a, R, M>,
) -> tauri::WebviewWindowBuilder<'a, R, M> {
    let Some(value) = std::env::var_os(DEBUG_PORT_ENV) else {
        return builder;
    };
    let value = value.to_string_lossy();
    match browser_args(Some(&value)) {
        Some(args) => {
            info!(
                "webview",
                "{DEBUG_PORT_ENV}={value}: opening WebView2's debugging port on the main window"
            );
            builder.additional_browser_args(&args)
        }
        None => {
            if !value.is_empty() {
                warn!("webview", "{DEBUG_PORT_ENV}={value:?} is not a port");
            }
            builder
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_port_leaves_the_window_alone() {
        for value in [
            None,
            Some(""),
            Some("  "),
            Some("0"),
            Some("port"),
            Some("-1"),
            Some("65536"),
        ] {
            assert_eq!(browser_args(value), None, "{value:?}");
        }
    }

    #[test]
    fn a_port_is_added_to_wrys_own_arguments() {
        assert_eq!(
            browser_args(Some("9222")).as_deref(),
            Some(
                "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
                 --autoplay-policy=no-user-gesture-required --remote-debugging-port=9222"
            )
        );
    }
}
