//! Which input endpoint a chosen microphone is, when it is asked for. Pure,
//! so the order is proved here once; `own/win/audio/endpoint.rs` reads the
//! endpoints and asks.
//!
//! **Every open resolves the same way**: the first open of a recording, each
//! retry after a loss, and the check a stand-in makes for something better.
//! The order is
//!
//! 1. the saved endpoint id, if that endpoint is active;
//! 2. the one active capture endpoint with the saved container id (the
//!    physical device, which usually outlives a new endpoint id);
//! 3. the one active capture endpoint with the saved friendly name;
//! 4. "Windows default" (the communications capture device) as a stand-in;
//! 5. waiting, when there is no default either.
//!
//! A container or a name that more than one endpoint has is no answer, so it
//! falls to the next step: guessing between two microphones is worse than
//! saying so. The container every on-board device shares is skipped for the
//! same reason: a disabled "Line In" would otherwise resolve to the on-board
//! "Microphone".

/// The container id Windows gives every device that is part of the computer
/// itself (`{00000000-0000-0000-FFFF-FFFFFFFFFFFF}`).
const COMPUTER_CONTAINER: &str = "{00000000-0000-0000-ffff-ffffffffffff}";

/// What the setting saved about the microphone. An old setting has an id only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Saved<'a> {
    pub id: &'a str,
    pub name: Option<&'a str>,
    pub container_id: Option<&'a str>,
}

/// An active capture endpoint, as enumerated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveInput {
    pub id: String,
    pub name: Option<String>,
    pub container_id: Option<String>,
}

/// How a microphone was found again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Container,
    Name,
}

/// What a resolution decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The saved endpoint, which is active.
    Saved,
    /// Another endpoint that is the same device.
    Found {
        id: String,
        name: Option<String>,
        by: By,
    },
    /// "Windows default" stands in for it.
    Default,
    /// Nothing to use: the source waits for the microphone to appear.
    Wait,
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The one input matching `matches`, or `None` for no match or several.
fn only(active: &[ActiveInput], matches: impl Fn(&ActiveInput) -> bool) -> Option<&ActiveInput> {
    let mut found = active.iter().filter(|input| matches(input));
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// Decides which endpoint a chosen microphone is. `active` is every active
/// capture endpoint; `has_default` is whether Windows has a default
/// communications capture device.
pub fn choose(
    saved: &Saved,
    saved_active: bool,
    active: &[ActiveInput],
    has_default: bool,
) -> Choice {
    if saved_active {
        return Choice::Saved;
    }
    let found = |input: &ActiveInput, by| Choice::Found {
        id: input.id.clone(),
        name: input.name.clone(),
        by,
    };
    if let Some(container) = saved.container_id.filter(|c| !same(c, COMPUTER_CONTAINER)) {
        let hit = only(active, |i| {
            i.container_id
                .as_deref()
                .is_some_and(|c| same(c, container))
        });
        if let Some(input) = hit {
            return found(input, By::Container);
        }
    }
    if let Some(name) = saved.name.filter(|n| !n.is_empty())
        && let Some(input) = only(active, |i| i.name.as_deref() == Some(name))
    {
        return found(input, By::Name);
    }
    if has_default {
        Choice::Default
    } else {
        Choice::Wait
    }
}

/// Whether a source that Windows default stands in for (`opened` is the
/// endpoint it opened) should move now: the resolution says another endpoint
/// is the microphone, or the default itself has moved.
pub fn leaves_stand_in(opened: &str, choice: &Choice, default_id: Option<&str>) -> bool {
    match choice {
        Choice::Saved | Choice::Found { .. } => true,
        Choice::Default => super::reattach::follows_default(opened, default_id),
        Choice::Wait => false,
    }
}

/// What an endpoint's `IMMDevice::GetState` said, in words: `None` when the
/// endpoint could not be looked up at all. The bits are the SDK's
/// `DEVICE_STATE_*`.
pub fn state_phrase(state: Option<u32>) -> String {
    match state {
        None => "no such endpoint".to_string(),
        Some(0x1) => "active".to_string(),
        Some(0x2) => "disabled".to_string(),
        Some(0x4) => "not present".to_string(),
        Some(0x8) => "unplugged".to_string(),
        Some(other) => format!("state {other:#x}"),
    }
}

/// `name (id)`, or the id alone when there is no name.
pub fn label(name: Option<&str>, id: &str) -> String {
    match name.filter(|n| !n.is_empty()) {
        Some(name) => format!("{name} ({id})"),
        None => id.to_string(),
    }
}

/// How the log says the configured microphone was opened.
pub fn configured(name: &str, id: &str) -> String {
    format!("the configured microphone, {name} ({id})")
}

/// How the log says a microphone was found again.
pub fn found_again(by: By, saved: &str, name: &str, id: &str) -> String {
    let how = match by {
        By::Container => "container",
        By::Name => "friendly name",
    };
    format!("{name} ({id}), found again by {how} in place of the configured {saved}")
}

/// How the log says Windows default stands in for a microphone.
pub fn stand_in(saved: &str, name: &str, id: &str) -> String {
    format!("Windows default, {name} ({id}), in place of the configured {saved}")
}

/// How the log says a microphone with nothing to use is waited for.
#[cfg(test)]
pub fn waiting(saved: &str) -> String {
    format!("waiting for {saved}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(id: &str, name: &str, container: &str) -> ActiveInput {
        ActiveInput {
            id: id.into(),
            name: Some(name.into()),
            container_id: Some(container.into()),
        }
    }

    const SAVED: Saved = Saved {
        id: "old",
        name: Some("Blue Yeti"),
        container_id: Some("{c1}"),
    };

    #[test]
    fn the_saved_endpoint_wins_when_it_is_active() {
        let active = [input("new", "Blue Yeti", "{c1}")];
        assert_eq!(choose(&SAVED, true, &active, true), Choice::Saved);
    }

    /// The order of the whole resolution, in one place.
    #[test]
    fn the_order_is_saved_then_container_then_name_then_default_then_wait() {
        let by_container = input("a", "Renamed", "{C1}");
        let by_name = input("b", "Blue Yeti", "{other}");
        let both = [by_container.clone(), by_name.clone()];
        assert_eq!(
            choose(&SAVED, false, &both, true),
            Choice::Found {
                id: "a".into(),
                name: Some("Renamed".into()),
                by: By::Container
            }
        );
        assert_eq!(
            choose(&SAVED, false, &[by_name], true),
            Choice::Found {
                id: "b".into(),
                name: Some("Blue Yeti".into()),
                by: By::Name
            }
        );
        assert_eq!(
            choose(&SAVED, false, &[input("c", "Other", "{x}")], true),
            Choice::Default
        );
        assert_eq!(choose(&SAVED, false, &[], false), Choice::Wait);
    }

    #[test]
    fn an_ambiguous_container_falls_to_the_name() {
        let active = [
            input("a", "Headset", "{c1}"),
            input("b", "Blue Yeti", "{c1}"),
        ];
        assert_eq!(
            choose(&SAVED, false, &active, true),
            Choice::Found {
                id: "b".into(),
                name: Some("Blue Yeti".into()),
                by: By::Name
            }
        );
    }

    #[test]
    fn an_ambiguous_name_falls_to_the_default() {
        let active = [
            input("a", "Blue Yeti", "{x}"),
            input("b", "Blue Yeti", "{y}"),
        ];
        assert_eq!(choose(&SAVED, false, &active, true), Choice::Default);
        assert_eq!(choose(&SAVED, false, &active, false), Choice::Wait);
    }

    #[test]
    fn the_computers_shared_container_is_never_a_match() {
        let saved = Saved {
            id: "line",
            name: Some("Line In"),
            container_id: Some(COMPUTER_CONTAINER),
        };
        let active = [input(
            "mic",
            "Microphone",
            "{00000000-0000-0000-FFFF-FFFFFFFFFFFF}",
        )];
        assert_eq!(choose(&saved, false, &active, true), Choice::Default);
    }

    #[test]
    fn an_old_setting_with_an_id_only_goes_to_the_default() {
        let saved = Saved {
            id: "old",
            name: None,
            container_id: None,
        };
        let active = [input("a", "Blue Yeti", "{c1}")];
        assert_eq!(choose(&saved, false, &active, true), Choice::Default);
        assert_eq!(choose(&saved, false, &active, false), Choice::Wait);
    }

    #[test]
    fn nothing_active_uses_the_default_or_waits() {
        assert_eq!(choose(&SAVED, false, &[], true), Choice::Default);
        assert_eq!(choose(&SAVED, false, &[], false), Choice::Wait);
    }

    #[test]
    fn a_stand_in_moves_to_the_microphone_or_a_new_default_only() {
        let found = Choice::Found {
            id: "n".into(),
            name: None,
            by: By::Name,
        };
        assert!(leaves_stand_in("d", &Choice::Saved, Some("d")));
        assert!(leaves_stand_in("d", &found, Some("d")));
        assert!(!leaves_stand_in("d", &Choice::Default, Some("d")));
        assert!(leaves_stand_in("d", &Choice::Default, Some("e")));
        assert!(!leaves_stand_in("d", &Choice::Default, None));
        assert!(!leaves_stand_in("d", &Choice::Wait, None));
    }

    #[test]
    fn an_endpoint_state_is_said_in_words() {
        assert_eq!(state_phrase(None), "no such endpoint");
        assert_eq!(state_phrase(Some(2)), "disabled");
        assert_eq!(state_phrase(Some(4)), "not present");
        assert_eq!(state_phrase(Some(8)), "unplugged");
        assert_eq!(state_phrase(Some(0x1000_0000)), "state 0x10000000");
    }

    #[test]
    fn descriptions_name_the_device() {
        assert_eq!(label(Some("Yeti"), "id1"), "Yeti (id1)");
        assert_eq!(label(None, "id1"), "id1");
        assert_eq!(
            configured("Yeti", "id1"),
            "the configured microphone, Yeti (id1)"
        );
        assert_eq!(
            stand_in("Yeti (id1)", "Realtek", "id2"),
            "Windows default, Realtek (id2), in place of the configured Yeti (id1)"
        );
        assert!(found_again(By::Container, "Yeti (id1)", "Yeti", "id3").contains("by container"));
        assert_eq!(waiting("Yeti (id1)"), "waiting for Yeti (id1)");
    }
}
