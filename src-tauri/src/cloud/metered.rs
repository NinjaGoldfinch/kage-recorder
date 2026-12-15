//! Whether the connection is metered: docs/cloud.md ("The upload cap and
//! metered connections").
//!
//! [`is_metered_cost`] is the rule, pure and tested on any host. Windows is
//! asked through `Windows.Networking.Connectivity`; off Windows a connection
//! is never metered. The queue reads [`connection_is_metered`] on every pass
//! and again each minute while an upload is live, and [`watch`] tells it
//! sooner when Windows says the network changed.

/// What `NetworkCostType` says, less the numbers. Only the Windows reader
/// builds one outside the tests.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostKind {
    Unknown,
    Unrestricted,
    Fixed,
    Variable,
}

/// A connection with a fixed or variable cost is metered, and so is one that
/// is roaming or over its data limit, whatever it costs otherwise. An unknown
/// cost is not: Windows has not said it is.
pub fn is_metered_cost(kind: CostKind, roaming: bool, over_data_limit: bool) -> bool {
    roaming || over_data_limit || matches!(kind, CostKind::Fixed | CostKind::Variable)
}

/// Whether the connection to the internet is metered now. Off Windows, never.
/// No connection profile, or any error from Windows, is not metered.
pub fn connection_is_metered() -> bool {
    cost().is_some_and(|(kind, roaming, over_data_limit)| {
        is_metered_cost(kind, roaming, over_data_limit)
    })
}

/// What Windows says the internet connection costs, when it says anything.
fn cost() -> Option<(CostKind, bool, bool)> {
    #[cfg(target_os = "windows")]
    {
        win::cost()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Keeps a registration for network changes; dropping it removes it.
#[cfg(target_os = "windows")]
pub struct Watch {
    token: i64,
}

/// Keeps a registration for network changes; there is none off Windows.
#[cfg(not(target_os = "windows"))]
pub struct Watch;

/// Calls `on_change` whenever Windows says the network changed (a connection
/// came, went or changed its cost). It runs on a thread of Windows' own, so it
/// must only hand the news on. `None` when nothing can be registered, which is
/// every host but Windows.
pub fn watch(on_change: impl Fn() + Send + Sync + 'static) -> Option<Watch> {
    #[cfg(target_os = "windows")]
    {
        win::watch(on_change)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = on_change;
        None
    }
}

#[cfg(target_os = "windows")]
mod win {
    use super::{CostKind, Watch};
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Networking::Connectivity::{
        NetworkCostType, NetworkInformation, NetworkStatusChangedEventHandler,
    };

    /// Windows' errors are logged once, so a machine that always fails does
    /// not fill the log.
    static LOGGED: AtomicBool = AtomicBool::new(false);

    fn note(what: &str, error: &windows::core::Error) {
        if !LOGGED.swap(true, Ordering::SeqCst) {
            crate::debug!("cloud", "metered connection check: {what}: {error}");
        }
    }

    fn read() -> windows::core::Result<Option<(CostKind, bool, bool)>> {
        // No profile is no connection to the internet.
        let Some(profile) = NetworkInformation::GetInternetConnectionProfile().ok() else {
            return Ok(None);
        };
        let cost = profile.GetConnectionCost()?;
        let kind = match cost.NetworkCostType()? {
            NetworkCostType::Unrestricted => CostKind::Unrestricted,
            NetworkCostType::Fixed => CostKind::Fixed,
            NetworkCostType::Variable => CostKind::Variable,
            _ => CostKind::Unknown,
        };
        Ok(Some((kind, cost.Roaming()?, cost.OverDataLimit()?)))
    }

    pub fn cost() -> Option<(CostKind, bool, bool)> {
        match read() {
            Ok(cost) => cost,
            Err(e) => {
                note("reading the cost", &e);
                None
            }
        }
    }

    pub fn watch(on_change: impl Fn() + Send + Sync + 'static) -> Option<Watch> {
        let handler = NetworkStatusChangedEventHandler::new(move |_| {
            on_change();
            Ok(())
        });
        match NetworkInformation::NetworkStatusChanged(&handler) {
            Ok(token) => Some(Watch { token }),
            Err(e) => {
                note("watching for changes", &e);
                None
            }
        }
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            if let Err(e) = NetworkInformation::RemoveNetworkStatusChanged(self.token) {
                note("ending the watch", &e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cost_rule() {
        use CostKind::*;
        for (kind, roaming, over, metered) in [
            (Unrestricted, false, false, false),
            (Unknown, false, false, false),
            (Fixed, false, false, true),
            (Variable, false, false, true),
            (Unrestricted, true, false, true),
            (Unknown, false, true, true),
            (Fixed, true, true, true),
        ] {
            assert_eq!(is_metered_cost(kind, roaming, over), metered, "{kind:?}");
        }
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn off_windows_nothing_is_metered_and_nothing_is_watched() {
        assert!(!connection_is_metered());
        assert!(watch(|| {}).is_none());
    }
}
