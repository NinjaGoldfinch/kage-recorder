//! The automatic upload policy and the pure decision it feeds.
//! docs/cloud.md ("What triggers an upload", "Settings").
//!
//! [`decide`] reads no clock and does no I/O: the queue gathers the facts and
//! carries out the answer. A recording is decided once, when it settles or when
//! it is pinned. Choosing a policy queues nothing already recorded; under
//! "pinned only" a later pin queues its recording, whenever it was recorded. A
//! recording that already has an upload row (in any state) is never queued by
//! the policy, so a cancelled or refused row stays so.

use crate::lcu::ranked::queue_type_for;
use serde::{Deserialize, Serialize};

/// What the Live Client Data `gameMode` says for the Practice Tool.
const PRACTICE_TOOL: &str = "PRACTICETOOL";

/// The longest "shortest game" accepted, in seconds. A chosen bound, not a
/// measurement: an hour is longer than any game worth filtering by length.
pub const MAX_MIN_DURATION_S: u32 = 3600;

/// The default "shortest game": five minutes, which is longer than a remake
/// and shorter than any game played to the end.
pub const DEFAULT_MIN_DURATION_S: u32 = 300;

/// Which recordings are uploaded without being asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum UploadTrigger {
    /// Only what the person uploads by hand.
    #[default]
    Off,
    /// A recording that is pinned.
    Pinned,
    /// A ranked solo/duo or flex game, when it settles.
    Ranked,
    /// Every recording, when it settles.
    Everything,
}

impl UploadTrigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Pinned => "pinned",
            Self::Ranked => "ranked",
            Self::Everything => "everything",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "off" => Self::Off,
            "pinned" => Self::Pinned,
            "ranked" => Self::Ranked,
            "everything" => Self::Everything,
            _ => return None,
        })
    }
}

/// The slowest and fastest upload limit accepted, in kilobits a second (1 and
/// 1000 Mbit/s). Chosen, not measured: the floor keeps four 16 MiB parts
/// sharing it inside the part timeout.
pub const MIN_UPLOAD_KBPS: u32 = 1_000;
pub const MAX_UPLOAD_KBPS: u32 = 1_000_000;

/// What the queue does on a connection Windows marks as metered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum MeteredChoice {
    /// Uploads wait until the connection is not metered.
    #[default]
    Pause,
    /// Uploads carry on as if it were not metered.
    Upload,
}

impl MeteredChoice {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Upload => "upload",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pause" => Self::Pause,
            "upload" => Self::Upload,
            _ => return None,
        })
    }
}

/// Which audio tracks of a recording an upload carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum AudioChoice {
    /// The first track, the mix of everything recorded.
    #[default]
    Mix,
    /// The game's own track alone; no microphone and no voice chat.
    Game,
    /// Every track in the file.
    All,
}

impl AudioChoice {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mix => "mix",
            Self::Game => "game",
            Self::All => "all",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "mix" => Self::Mix,
            "game" => Self::Game,
            "all" => Self::All,
            _ => return None,
        })
    }
}

/// The automatic upload settings. The window sends the whole struct back with
/// every change, so a field added later travels with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct CloudPolicy {
    pub trigger: UploadTrigger,
    /// Recordings shorter than this are not uploaded automatically. 0 turns
    /// the filter off.
    pub min_duration_s: u32,
    /// Whether custom games may be uploaded automatically.
    pub include_custom: bool,
    /// The most an upload sends, in kilobits a second; none sends as fast as
    /// the connection allows. It applies to every upload, manual included.
    pub max_upload_kbps: Option<u32>,
    /// What to do on a metered connection.
    pub metered: MeteredChoice,
    /// Which audio tracks an upload carries.
    pub audio: AudioChoice,
}

impl Default for CloudPolicy {
    fn default() -> Self {
        Self {
            trigger: UploadTrigger::Off,
            min_duration_s: DEFAULT_MIN_DURATION_S,
            include_custom: false,
            max_upload_kbps: None,
            metered: MeteredChoice::Pause,
            audio: AudioChoice::Mix,
        }
    }
}

impl CloudPolicy {
    /// Refuses what the daemon will not store, in words for the window.
    pub fn validate(&self) -> Result<(), String> {
        if self.min_duration_s > MAX_MIN_DURATION_S {
            return Err(format!(
                "the shortest game can be at most {} minutes",
                MAX_MIN_DURATION_S / 60
            ));
        }
        if let Some(kbps) = self.max_upload_kbps
            && !(MIN_UPLOAD_KBPS..=MAX_UPLOAD_KBPS).contains(&kbps)
        {
            return Err("the upload limit must be between 1 and 1000 Mbit/s".to_string());
        }
        Ok(())
    }
}

/// What made the queue ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// The recording finished settling.
    Settled,
    /// The person pinned it.
    Pinned,
}

impl Trigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Settled => "settled",
            Self::Pinned => "pinned",
        }
    }
}

/// What the recording's row says, read when the decision is made.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AutoFacts {
    pub finished: bool,
    pub pinned: bool,
    pub duration_s: Option<f64>,
    pub queue: Option<i64>,
    pub game_mode: Option<String>,
    /// From the recording's diagnostics; false when they are missing.
    pub is_custom: bool,
    /// An upload row exists, in any state.
    pub has_upload_row: bool,
}

/// Whether the queue should queue this recording itself, with reason `auto`.
pub fn decide(policy: &CloudPolicy, trigger: Trigger, facts: &AutoFacts, linked: bool) -> bool {
    if !linked || facts.has_upload_row || !facts.finished {
        return false;
    }
    if policy.trigger == UploadTrigger::Off {
        return false;
    }
    // The Practice Tool is never uploaded by a policy. `game_mode` is only
    // written from Live Client Data, so a recording with none is caught by the
    // custom flag alone.
    if facts.game_mode.as_deref() == Some(PRACTICE_TOOL) {
        return false;
    }
    if policy.min_duration_s > 0 {
        match facts.duration_s {
            Some(d) if d >= f64::from(policy.min_duration_s) => {}
            _ => return false,
        }
    }
    let custom = facts.is_custom || facts.queue == Some(0);
    if custom && !policy.include_custom {
        return false;
    }
    match (policy.trigger, trigger) {
        (UploadTrigger::Off, _) => false,
        (UploadTrigger::Pinned, Trigger::Pinned) => true,
        (UploadTrigger::Pinned, Trigger::Settled) => facts.pinned,
        (UploadTrigger::Ranked, Trigger::Settled) => facts.queue.and_then(queue_type_for).is_some(),
        (UploadTrigger::Everything, Trigger::Settled) => true,
        // A pin is not a trigger for these: the recording was decided when it
        // settled.
        (UploadTrigger::Ranked | UploadTrigger::Everything, Trigger::Pinned) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(trigger: UploadTrigger) -> CloudPolicy {
        CloudPolicy {
            trigger,
            min_duration_s: 300,
            include_custom: false,
            ..CloudPolicy::default()
        }
    }

    fn facts() -> AutoFacts {
        AutoFacts {
            finished: true,
            pinned: false,
            duration_s: Some(1800.0),
            queue: Some(420),
            game_mode: Some("CLASSIC".into()),
            is_custom: false,
            has_upload_row: false,
        }
    }

    const ALL: [UploadTrigger; 4] = [
        UploadTrigger::Off,
        UploadTrigger::Pinned,
        UploadTrigger::Ranked,
        UploadTrigger::Everything,
    ];

    #[test]
    fn each_policy_and_trigger() {
        use Trigger::{Pinned as OnPin, Settled};
        use UploadTrigger::*;
        let f = facts();
        let pinned = AutoFacts {
            pinned: true,
            ..facts()
        };
        for (p, t, f, want) in [
            (Off, Settled, &pinned, false),
            (Off, OnPin, &pinned, false),
            (Pinned, OnPin, &pinned, true),
            (Pinned, Settled, &f, false),
            (Pinned, Settled, &pinned, true),
            (Ranked, Settled, &f, true),
            (Ranked, OnPin, &pinned, false),
            (Everything, Settled, &f, true),
            (Everything, OnPin, &pinned, false),
        ] {
            assert_eq!(
                decide(&policy(p), t, f, true),
                want,
                "{p:?} {t:?} pinned={}",
                f.pinned
            );
        }
    }

    #[test]
    fn ranked_is_solo_and_flex_only_and_an_unknown_queue_is_not_ranked() {
        let p = policy(UploadTrigger::Ranked);
        for (queue, want) in [
            (Some(420), true),
            (Some(440), true),
            (Some(450), false),
            (Some(400), false),
            (None, false),
        ] {
            let f = AutoFacts { queue, ..facts() };
            assert_eq!(decide(&p, Trigger::Settled, &f, true), want, "{queue:?}");
        }
        // Everything does not need a queue.
        let f = AutoFacts {
            queue: None,
            ..facts()
        };
        assert!(decide(
            &policy(UploadTrigger::Everything),
            Trigger::Settled,
            &f,
            true
        ));
    }

    #[test]
    fn the_shortest_game_at_its_edges() {
        let p = policy(UploadTrigger::Everything);
        for (d, want) in [
            (Some(299.9), false),
            (Some(300.0), true),
            (Some(0.0), false),
            (None, false),
        ] {
            let f = AutoFacts {
                duration_s: d,
                ..facts()
            };
            assert_eq!(decide(&p, Trigger::Settled, &f, true), want, "{d:?}");
        }
        let off = CloudPolicy {
            min_duration_s: 0,
            ..p
        };
        for d in [None, Some(0.0), Some(5.0)] {
            let f = AutoFacts {
                duration_s: d,
                ..facts()
            };
            assert!(decide(&off, Trigger::Settled, &f, true), "{d:?}");
        }
    }

    #[test]
    fn the_filters_also_hold_a_pin_back() {
        let p = policy(UploadTrigger::Pinned);
        let short = AutoFacts {
            pinned: true,
            duration_s: Some(100.0),
            ..facts()
        };
        assert!(!decide(&p, Trigger::Pinned, &short, true));
    }

    #[test]
    fn custom_games_follow_include_custom() {
        for custom_facts in [
            AutoFacts {
                queue: Some(0),
                ..facts()
            },
            AutoFacts {
                is_custom: true,
                ..facts()
            },
        ] {
            for t in [
                UploadTrigger::Pinned,
                UploadTrigger::Ranked,
                UploadTrigger::Everything,
            ] {
                let f = AutoFacts {
                    pinned: true,
                    ..custom_facts.clone()
                };
                let trigger = if t == UploadTrigger::Pinned {
                    Trigger::Pinned
                } else {
                    Trigger::Settled
                };
                let mut p = policy(t);
                assert!(!decide(&p, trigger, &f, true), "{t:?} excluded");
                p.include_custom = true;
                // Ranked still needs a ranked queue, and a custom game has none.
                let want =
                    t != UploadTrigger::Ranked || queue_type_for(f.queue.unwrap_or(-1)).is_some();
                assert_eq!(decide(&p, trigger, &f, true), want, "{t:?} included");
            }
        }
    }

    #[test]
    fn the_practice_tool_is_never_queued_by_a_policy() {
        for t in [
            UploadTrigger::Pinned,
            UploadTrigger::Ranked,
            UploadTrigger::Everything,
        ] {
            let f = AutoFacts {
                pinned: true,
                game_mode: Some("PRACTICETOOL".into()),
                is_custom: true,
                ..facts()
            };
            let p = CloudPolicy {
                include_custom: true,
                ..policy(t)
            };
            for trigger in [Trigger::Settled, Trigger::Pinned] {
                assert!(!decide(&p, trigger, &f, true), "{t:?} {trigger:?}");
            }
        }
    }

    #[test]
    fn a_practice_tool_game_with_no_live_data_is_caught_only_by_the_custom_flag() {
        let f = AutoFacts {
            pinned: true,
            game_mode: None,
            is_custom: true,
            queue: Some(0),
            ..facts()
        };
        for t in ALL {
            for include_custom in [false, true] {
                let p = CloudPolicy {
                    include_custom,
                    ..policy(t)
                };
                for trigger in [Trigger::Settled, Trigger::Pinned] {
                    let want = include_custom
                        && matches!(
                            (t, trigger),
                            (UploadTrigger::Pinned, _)
                                | (UploadTrigger::Everything, Trigger::Settled)
                        );
                    assert_eq!(
                        decide(&p, trigger, &f, true),
                        want,
                        "{t:?} {trigger:?} custom={include_custom}"
                    );
                }
            }
        }
    }

    #[test]
    fn an_existing_row_in_any_state_is_never_queued_again() {
        for t in [
            UploadTrigger::Pinned,
            UploadTrigger::Ranked,
            UploadTrigger::Everything,
        ] {
            let f = AutoFacts {
                pinned: true,
                has_upload_row: true,
                ..facts()
            };
            for trigger in [Trigger::Settled, Trigger::Pinned] {
                assert!(!decide(&policy(t), trigger, &f, true));
            }
        }
    }

    #[test]
    fn nothing_is_queued_unlinked_or_unfinished() {
        let p = policy(UploadTrigger::Everything);
        assert!(!decide(&p, Trigger::Settled, &facts(), false));
        let f = AutoFacts {
            finished: false,
            ..facts()
        };
        assert!(!decide(&p, Trigger::Settled, &f, true));
    }

    #[test]
    fn the_words_round_trip_and_the_bound_is_enforced() {
        for t in ALL {
            assert_eq!(UploadTrigger::parse(t.as_str()), Some(t));
        }
        assert_eq!(UploadTrigger::parse("Everything"), None);
        let mut p = CloudPolicy::default();
        assert!(p.validate().is_ok());
        p.min_duration_s = 3600;
        assert!(p.validate().is_ok());
        p.min_duration_s = 3601;
        assert!(p.validate().is_err());
        let json = serde_json::to_value(CloudPolicy::default()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"trigger": "off", "min_duration_s": 300, "include_custom": false,
                "max_upload_kbps": null, "metered": "pause", "audio": "mix"})
        );
        for a in [AudioChoice::Mix, AudioChoice::Game, AudioChoice::All] {
            assert_eq!(AudioChoice::parse(a.as_str()), Some(a));
        }
        assert_eq!(AudioChoice::parse("Mix"), None);
        for m in [MeteredChoice::Pause, MeteredChoice::Upload] {
            assert_eq!(MeteredChoice::parse(m.as_str()), Some(m));
        }
        assert_eq!(MeteredChoice::parse("Pause"), None);
        // The upload limit is none, or 1 to 1000 Mbit/s.
        let mut p = CloudPolicy::default();
        for (kbps, ok) in [
            (0, false),
            (999, false),
            (1000, true),
            (1_000_000, true),
            (1_000_001, false),
        ] {
            p.max_upload_kbps = Some(kbps);
            assert_eq!(p.validate().is_ok(), ok, "{kbps}");
        }
        assert_eq!(
            p.validate().unwrap_err(),
            "the upload limit must be between 1 and 1000 Mbit/s"
        );
    }
}
