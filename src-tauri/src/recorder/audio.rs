//! What gets captured, and which mp4 audio track it lands on.
//!
//! Deliberately backend-free, like the rest of this module's public surface
//! (see the header of `recorder/mod.rs`): these types cross the Tauri command
//! boundary to the settings UI, get persisted into `settings_kv` and
//! `recordings.audio_tracks_json`, and are unit-tested on macOS where no
//! capture backend exists at all.
//!
//! **Track 0 is always the combined mix**, and every track after it is an
//! isolated stem. That ordering is the whole point: a VOD recorded today can
//! have the microphone cut out of it by a clip exporter written later, and a
//! player that knows nothing about any of this still plays the right thing by
//! picking the first track. See DEVELOPMENT.md §2.5.

use serde::{Deserialize, Serialize};

/// Discord's main executable. Process audio capture matches on the executable
/// rather than the window title because Discord retitles itself to whatever
/// channel you're looking at — see `AudioSourceKind::Application`.
pub const DISCORD_EXE: &str = "Discord.exe";

/// The most audio tracks a layout may ask for. This is a product limit, not
/// a format one: a fragmented MP4 numbers its tracks with a 32-bit
/// `track_ID` (ISO/IEC 14496-12, `tkhd`), and `mp4/write.rs`'s own ceiling
/// is 255, from the one-byte traf number it writes in `tfra`. What this
/// bounds is how many stems a preset offers. No built-in preset comes close
/// (the largest is four: the mix and three stems), but a `Custom` layout
/// arrives from a settings row and has to be bounded somewhere, since every
/// track costs an encoder and a mix for the whole recording. Six leaves room
/// for a custom layout with a stem per source kind and then some.
pub const MAX_TRACKS: usize = 6;

/// One capturable audio source. Each maps to exactly one capture in the
/// Windows backend; the mapping lives there, not here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AudioSourceKind {
    /// The League process' own audio, captured per-application.
    Game,
    /// The default output device, i.e. everything the machine is playing.
    Desktop,
    /// An input device. `None` means "whatever Windows calls default" —
    /// resolved by the capture backend, not here, because the answer can
    /// change between the settings screen and the game.
    Microphone {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_id: Option<String>,
        /// The friendly name the device had when it was chosen, for finding it
        /// again when its endpoint id has changed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// The physical device's container id when it was chosen.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        container_id: Option<String>,
    },
    /// Another application's audio, matched by executable name. Generic
    /// rather than a `Discord` variant so the eventual `Custom` preset can
    /// name Spotify or anything else without a new variant and a migration.
    Application { exe: String },
}

impl AudioSourceKind {
    /// Whether this source records the user's voice. Used to keep the
    /// promise that a preset which doesn't name a microphone never captures
    /// one — asserted in the tests below rather than left to review.
    ///
    /// Test-only: nothing in the capture path branches on it, because the
    /// backend treats every source the same way.
    #[cfg(test)]
    pub fn is_microphone(&self) -> bool {
        matches!(self, Self::Microphone { .. })
    }
}

/// One mp4 audio track: a label for the UI and the set of sources mixed into
/// it, as indices into [`AudioLayout::sources`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct AudioTrackSpec {
    pub label: String,
    pub sources: Vec<usize>,
}

/// A resolved capture plan. This is what gets persisted per recording, so it
/// carries `sources` alongside `tracks` — the indices in `AudioTrackSpec` are
/// meaningless without them, and a VOD has to stay readable long after the
/// preset that produced it was changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct AudioLayout {
    pub sources: Vec<AudioSourceKind>,
    pub tracks: Vec<AudioTrackSpec>,
}

impl AudioLayout {
    /// Rejects a layout that would produce a file the rest of the app can't
    /// describe. Only `Custom` can fail this — the built-in presets are
    /// covered by the tests below — but `Custom` is deserialized from a
    /// settings row a user could hand-edit.
    pub fn validate(&self) -> Result<(), String> {
        if self.tracks.is_empty() {
            return Err("an audio layout needs at least one track".into());
        }
        if self.tracks.len() > MAX_TRACKS {
            return Err(format!(
                "{} audio tracks requested, and a recording can have at most {MAX_TRACKS}",
                self.tracks.len()
            ));
        }
        for (i, track) in self.tracks.iter().enumerate() {
            if track.sources.is_empty() {
                return Err(format!("audio track {i} ({}) has no sources", track.label));
            }
            for &source_idx in &track.sources {
                if source_idx >= self.sources.len() {
                    return Err(format!(
                        "audio track {i} ({}) references source {source_idx}, but only {} are defined",
                        track.label,
                        self.sources.len()
                    ));
                }
            }
        }
        Ok(())
    }
}

/// A microphone as the daemon read it from Windows: its endpoint id, friendly
/// name and container id (the physical device, which usually outlives a new
/// endpoint id). The name and container are `None` when they could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct MicIdentity {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub container_id: Option<String>,
}

/// What the user picked in Settings. Persisted as JSON in `settings_kv` under
/// `audio_preset`; see `db::Db::get_audio_preset`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, ts_rs::TS)]
#[serde(tag = "preset", rename_all = "snake_case")]
pub enum AudioPreset {
    /// Game audio only. One track, not two: with a single source the
    /// combined mix and the stem are the same signal, so a second track
    /// would be a byte-identical duplicate.
    #[default]
    Game,
    GameMic {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mic_device_id: Option<String>,
        /// The microphone's friendly name, written by the daemon when it
        /// stores the preset; whatever the window sends is ignored.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mic_name: Option<String>,
        /// The microphone's container id, written the same way.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mic_container_id: Option<String>,
    },
    GameMicDiscord {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mic_device_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mic_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mic_container_id: Option<String>,
    },
    /// Everything the machine is playing, with the game isolated onto track 1
    /// in case the mix turns out to contain something unwanted.
    Desktop,
    /// Not yet reachable from the UI — the settings screen writes only the
    /// four presets above. Representable so the storage format doesn't need
    /// to change when it is.
    Custom {
        sources: Vec<AudioSourceKind>,
        tracks: Vec<AudioTrackSpec>,
    },
    /// A preset written by a newer build. Without this, downgrading turns an
    /// unrecognised value into a hard deserialize error at startup instead of
    /// a quiet fall back to `Game`.
    #[serde(other)]
    Unknown,
}

impl AudioPreset {
    /// The microphone this preset names, with what is saved about it.
    fn mic(&self) -> Option<(&Option<String>, &Option<String>, &Option<String>)> {
        match self {
            Self::GameMic {
                mic_device_id,
                mic_name,
                mic_container_id,
            }
            | Self::GameMicDiscord {
                mic_device_id,
                mic_name,
                mic_container_id,
            } => Some((mic_device_id, mic_name, mic_container_id)),
            _ => None,
        }
    }

    /// The endpoint id of the microphone this preset names, if it names one.
    pub fn mic_device_id(&self) -> Option<&str> {
        self.mic().and_then(|(id, ..)| id.as_deref())
    }

    /// The same preset with the microphone's name and container set from the
    /// daemon's own lookup of its id, never from what the window sent.
    ///
    /// Whatever the lookup could not read (all of it when `looked_up` is `None`
    /// or names another id; one field when an endpoint that is not active
    /// keeps its property store shut) is kept from `previous`, if that saved
    /// the same microphone id: saving the preset while the microphone is
    /// unplugged must not erase it. Any other case leaves it empty. A preset without a
    /// microphone is returned as it is.
    pub fn remember_mic(
        self,
        looked_up: Option<MicIdentity>,
        previous: &AudioPreset,
    ) -> AudioPreset {
        let Some((Some(id), ..)) = self.mic() else {
            return self.without_mic_details();
        };
        let (kept_name, kept_container) = match previous.mic() {
            Some((Some(old), name, container)) if old == id => (name.clone(), container.clone()),
            _ => (None, None),
        };
        let (name, container) = match looked_up.filter(|found| &found.id == id) {
            Some(found) => (
                found.name.or(kept_name),
                found.container_id.or(kept_container),
            ),
            None => (kept_name, kept_container),
        };
        self.with_mic_details(name, container)
    }

    /// The preset after its microphone `old_id` was found again as `found`:
    /// `None` unless the preset still names `old_id`, so a setting changed
    /// while the recording started is not overwritten.
    pub fn rebind_mic(&self, old_id: &str, found: &MicIdentity) -> Option<AudioPreset> {
        let (Some(id), ..) = self.mic()? else {
            return None;
        };
        if id != old_id || found.id == old_id {
            return None;
        }
        Some(
            self.clone()
                .with_mic_id(found.id.clone())
                .with_mic_details(found.name.clone(), found.container_id.clone()),
        )
    }

    fn with_mic_id(mut self, id: String) -> AudioPreset {
        if let Self::GameMic { mic_device_id, .. } | Self::GameMicDiscord { mic_device_id, .. } =
            &mut self
        {
            *mic_device_id = Some(id);
        }
        self
    }

    fn with_mic_details(mut self, name: Option<String>, container: Option<String>) -> AudioPreset {
        if let Self::GameMic {
            mic_name,
            mic_container_id,
            ..
        }
        | Self::GameMicDiscord {
            mic_name,
            mic_container_id,
            ..
        } = &mut self
        {
            *mic_name = name;
            *mic_container_id = container;
        }
        self
    }

    fn without_mic_details(self) -> AudioPreset {
        self.with_mic_details(None, None)
    }

    /// Expands a preset into the capture plan. Pure — no device enumeration,
    /// no clock, no I/O — so every preset's track layout is directly
    /// unit-tested below rather than only observable on a Windows box.
    pub fn layout(&self) -> AudioLayout {
        let track = |label: &str, sources: &[usize]| AudioTrackSpec {
            label: label.to_string(),
            sources: sources.to_vec(),
        };
        let mic = |id: &Option<String>, name: &Option<String>, container: &Option<String>| {
            AudioSourceKind::Microphone {
                device_id: id.clone(),
                name: name.clone(),
                container_id: container.clone(),
            }
        };

        match self {
            // `Unknown` deliberately shares the default's layout: a preset
            // this build can't read must still record something sensible.
            Self::Game | Self::Unknown => AudioLayout {
                sources: vec![AudioSourceKind::Game],
                tracks: vec![track("Game", &[0])],
            },
            Self::GameMic {
                mic_device_id,
                mic_name,
                mic_container_id,
            } => AudioLayout {
                sources: vec![
                    AudioSourceKind::Game,
                    mic(mic_device_id, mic_name, mic_container_id),
                ],
                tracks: vec![
                    track("Everything", &[0, 1]),
                    track("Game", &[0]),
                    track("Mic", &[1]),
                ],
            },
            Self::GameMicDiscord {
                mic_device_id,
                mic_name,
                mic_container_id,
            } => AudioLayout {
                sources: vec![
                    AudioSourceKind::Game,
                    mic(mic_device_id, mic_name, mic_container_id),
                    AudioSourceKind::Application {
                        exe: DISCORD_EXE.to_string(),
                    },
                ],
                tracks: vec![
                    track("Everything", &[0, 1, 2]),
                    track("Game", &[0]),
                    track("Mic", &[1]),
                    track("Discord", &[2]),
                ],
            },
            // Desktop capture already contains the game, so the game source
            // feeds *only* its stem — adding it to track 0 as well would
            // mix the same audio in twice.
            Self::Desktop => AudioLayout {
                sources: vec![AudioSourceKind::Desktop, AudioSourceKind::Game],
                tracks: vec![track("System audio", &[0]), track("Game", &[1])],
            },
            Self::Custom { sources, tracks } => AudioLayout {
                sources: sources.clone(),
                tracks: tracks.clone(),
            },
        }
    }
}

/// An audio input device offered in the microphone picker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
pub struct AudioInputDevice {
    /// The endpoint id the capture backend wants, verbatim.
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(layout: &AudioLayout) -> Vec<&str> {
        layout.tracks.iter().map(|t| t.label.as_str()).collect()
    }

    #[test]
    fn game_is_a_single_track() {
        let layout = AudioPreset::Game.layout();
        assert_eq!(labels(&layout), ["Game"]);
        assert_eq!(layout.sources, vec![AudioSourceKind::Game]);
    }

    #[test]
    fn desktop_puts_system_audio_first_and_isolates_the_game() {
        let layout = AudioPreset::Desktop.layout();
        assert_eq!(labels(&layout), ["System audio", "Game"]);
        // The game must not also feed track 0 — desktop capture already
        // contains it, and mixing it in twice would double the level.
        assert_eq!(layout.tracks[0].sources, vec![0]);
        assert_eq!(layout.sources[0], AudioSourceKind::Desktop);
        assert_eq!(layout.tracks[1].sources, vec![1]);
        assert_eq!(layout.sources[1], AudioSourceKind::Game);
    }

    #[test]
    fn game_mic_is_combined_then_stems() {
        let layout = AudioPreset::GameMic {
            mic_device_id: None,
            mic_name: None,
            mic_container_id: None,
        }
        .layout();
        assert_eq!(labels(&layout), ["Everything", "Game", "Mic"]);
        assert_eq!(layout.tracks[0].sources, vec![0, 1]);
    }

    #[test]
    fn game_mic_discord_mixes_every_source_into_track_zero() {
        let layout = AudioPreset::GameMicDiscord {
            mic_device_id: None,
            mic_name: None,
            mic_container_id: None,
        }
        .layout();
        assert_eq!(labels(&layout), ["Everything", "Game", "Mic", "Discord"]);

        let combined = &layout.tracks[0].sources;
        for source_idx in 0..layout.sources.len() {
            assert!(
                combined.contains(&source_idx),
                "source {source_idx} ({:?}) is missing from the combined track",
                layout.sources[source_idx]
            );
        }
    }

    /// The promise the settings screen makes to the user: a preset that
    /// doesn't name a microphone never captures one.
    #[test]
    fn only_presets_that_name_a_mic_capture_one() {
        for preset in [
            AudioPreset::Game,
            AudioPreset::Desktop,
            AudioPreset::Unknown,
        ] {
            let layout = preset.layout();
            assert!(
                !layout.sources.iter().any(AudioSourceKind::is_microphone),
                "{preset:?} captured a microphone"
            );
        }
        for preset in [
            AudioPreset::GameMic {
                mic_device_id: None,
                mic_name: None,
                mic_container_id: None,
            },
            AudioPreset::GameMicDiscord {
                mic_device_id: None,
                mic_name: None,
                mic_container_id: None,
            },
        ] {
            assert!(
                preset
                    .layout()
                    .sources
                    .iter()
                    .any(AudioSourceKind::is_microphone)
            );
        }
    }

    #[test]
    fn game_mic_discord_also_gives_each_source_its_own_stem() {
        let layout = AudioPreset::GameMicDiscord {
            mic_device_id: None,
            mic_name: None,
            mic_container_id: None,
        }
        .layout();
        // Track 0 is the combined mix (asserted above); tracks 1.. are the
        // stems, one per source and in source order. A source feeding both
        // is the point of the design — it costs a mixer bit, not a second
        // capture.
        assert_eq!(layout.tracks[1].sources, vec![0]); // game
        assert_eq!(layout.tracks[2].sources, vec![1]); // mic
        assert_eq!(layout.tracks[3].sources, vec![2]); // discord
    }

    #[test]
    fn every_preset_produces_a_valid_dense_layout() {
        for preset in [
            AudioPreset::Game,
            AudioPreset::GameMic {
                mic_device_id: None,
                mic_name: None,
                mic_container_id: None,
            },
            AudioPreset::GameMicDiscord {
                mic_device_id: None,
                mic_name: None,
                mic_container_id: None,
            },
            AudioPreset::Desktop,
            AudioPreset::Unknown,
        ] {
            let layout = preset.layout();
            layout
                .validate()
                .unwrap_or_else(|e| panic!("{preset:?}: {e}"));

            // A source that feeds no track is captured for nothing, and a
            // preset that names it would promise a stem the file lacks.
            for i in 0..layout.sources.len() {
                assert!(
                    layout.tracks.iter().any(|t| t.sources.contains(&i)),
                    "{preset:?}: source {i} feeds no track"
                );
            }
            for (track_idx, track) in layout.tracks.iter().enumerate() {
                assert!(
                    !track.sources.is_empty(),
                    "{preset:?}: track {track_idx} has no source"
                );
            }
        }
    }

    #[test]
    fn validate_rejects_an_out_of_range_source_index() {
        let layout = AudioLayout {
            sources: vec![AudioSourceKind::Game],
            tracks: vec![AudioTrackSpec {
                label: "Nope".into(),
                sources: vec![4],
            }],
        };
        assert!(layout.validate().is_err());
    }

    #[test]
    fn validate_rejects_more_tracks_than_the_limit() {
        let layout = AudioLayout {
            sources: vec![AudioSourceKind::Game],
            tracks: (0..MAX_TRACKS + 1)
                .map(|i| AudioTrackSpec {
                    label: format!("t{i}"),
                    sources: vec![0],
                })
                .collect(),
        };
        assert!(layout.validate().is_err());
    }

    #[test]
    fn preset_round_trips_through_json() {
        let preset = AudioPreset::GameMic {
            mic_device_id: Some("{0.0.1.00000000}.{abc}".into()),
            mic_name: None,
            mic_container_id: None,
        };
        let json = serde_json::to_string(&preset).unwrap();
        assert_eq!(
            serde_json::from_str::<AudioPreset>(&json).unwrap(),
            preset,
            "{json}"
        );
    }

    #[test]
    fn a_mic_less_preset_serializes_without_a_null_device() {
        let json = serde_json::to_string(&AudioPreset::Game).unwrap();
        assert_eq!(json, r#"{"preset":"game"}"#);
    }

    /// The reason `Unknown` exists: installing an older build over a newer
    /// one must not fail to read its own settings row.
    #[test]
    fn an_unrecognised_preset_reads_back_as_unknown_not_an_error() {
        let parsed: AudioPreset = serde_json::from_str(r#"{"preset":"game_mic_spotify"}"#).unwrap();
        assert_eq!(parsed, AudioPreset::Unknown);
        assert_eq!(parsed.layout(), AudioPreset::Game.layout());
    }

    #[test]
    fn a_custom_layout_round_trips() {
        let preset = AudioPreset::Custom {
            sources: vec![
                AudioSourceKind::Game,
                AudioSourceKind::Application {
                    exe: "Spotify.exe".into(),
                },
            ],
            tracks: vec![
                AudioTrackSpec {
                    label: "Everything".into(),
                    sources: vec![0, 1],
                },
                AudioTrackSpec {
                    label: "Game".into(),
                    sources: vec![0],
                },
            ],
        };
        let json = serde_json::to_string(&preset).unwrap();
        assert_eq!(serde_json::from_str::<AudioPreset>(&json).unwrap(), preset);
        preset.layout().validate().unwrap();
    }

    fn mic(id: &str) -> AudioPreset {
        AudioPreset::GameMic {
            mic_device_id: Some(id.into()),
            mic_name: Some("sent by the window".into()),
            mic_container_id: Some("{sent}".into()),
        }
    }

    fn yeti(id: &str) -> MicIdentity {
        MicIdentity {
            id: id.into(),
            name: Some("Blue Yeti".into()),
            container_id: Some("{c1}".into()),
        }
    }

    fn saved(preset: &AudioPreset) -> (Option<&str>, Option<&str>, Option<&str>) {
        let (id, name, container) = preset.mic().unwrap();
        (id.as_deref(), name.as_deref(), container.as_deref())
    }

    #[test]
    fn a_setting_saved_with_an_id_only_reads_back_with_no_name() {
        let old = r#"{"preset":"game_mic","mic_device_id":"{0.0.1}.{abc}"}"#;
        let preset: AudioPreset = serde_json::from_str(old).unwrap();
        assert_eq!(saved(&preset), (Some("{0.0.1}.{abc}"), None, None));
        // And is written back as it was, with nothing added.
        assert_eq!(serde_json::to_string(&preset).unwrap(), old);
    }

    #[test]
    fn a_name_and_container_round_trip() {
        let preset = mic("id").remember_mic(Some(yeti("id")), &AudioPreset::Game);
        let back: AudioPreset =
            serde_json::from_str(&serde_json::to_string(&preset).unwrap()).unwrap();
        assert_eq!(saved(&back), (Some("id"), Some("Blue Yeti"), Some("{c1}")));
        let AudioSourceKind::Microphone {
            name, container_id, ..
        } = &back.layout().sources[1]
        else {
            panic!()
        };
        assert_eq!(
            (name.as_deref(), container_id.as_deref()),
            (Some("Blue Yeti"), Some("{c1}"))
        );
    }

    #[test]
    fn the_daemons_lookup_replaces_what_the_window_sent() {
        let preset = mic("id").remember_mic(Some(yeti("id")), &AudioPreset::Game);
        assert_eq!(
            saved(&preset),
            (Some("id"), Some("Blue Yeti"), Some("{c1}"))
        );
        // A lookup that failed leaves nothing the window sent behind.
        let preset = mic("id").remember_mic(None, &AudioPreset::Game);
        assert_eq!(saved(&preset), (Some("id"), None, None));
        // A lookup of another id is no lookup of this one.
        let preset = mic("id").remember_mic(Some(yeti("other")), &AudioPreset::Game);
        assert_eq!(saved(&preset), (Some("id"), None, None));
    }

    #[test]
    fn saving_the_same_unplugged_microphone_keeps_what_was_saved() {
        let previous = mic("id").remember_mic(Some(yeti("id")), &AudioPreset::Game);
        let again = mic("id").remember_mic(None, &previous);
        assert_eq!(saved(&again), (Some("id"), Some("Blue Yeti"), Some("{c1}")));
        // Across the two presets that name a microphone.
        let discord = AudioPreset::GameMicDiscord {
            mic_device_id: Some("id".into()),
            mic_name: None,
            mic_container_id: None,
        }
        .remember_mic(None, &previous);
        assert_eq!(
            saved(&discord),
            (Some("id"), Some("Blue Yeti"), Some("{c1}"))
        );
        // The endpoint was found but its property store stayed shut, as it
        // may for one that is not active: each field it could not read is kept.
        let unread = MicIdentity {
            id: "id".into(),
            name: None,
            container_id: None,
        };
        let shut = mic("id").remember_mic(Some(unread), &previous);
        assert_eq!(saved(&shut), (Some("id"), Some("Blue Yeti"), Some("{c1}")));
        let renamed = MicIdentity {
            id: "id".into(),
            name: Some("Yeti X".into()),
            container_id: None,
        };
        let half = mic("id").remember_mic(Some(renamed), &previous);
        assert_eq!(saved(&half), (Some("id"), Some("Yeti X"), Some("{c1}")));
        // Another microphone does not inherit them.
        let other = mic("other").remember_mic(None, &previous);
        assert_eq!(saved(&other), (Some("other"), None, None));
        // Windows default has nothing to remember.
        let default = AudioPreset::GameMic {
            mic_device_id: None,
            mic_name: Some("x".into()),
            mic_container_id: None,
        }
        .remember_mic(None, &previous);
        assert_eq!(saved(&default), (None, None, None));
        assert_eq!(
            AudioPreset::Desktop.remember_mic(None, &previous),
            AudioPreset::Desktop
        );
    }

    #[test]
    fn a_found_microphone_replaces_the_saved_one_only_while_it_is_still_saved() {
        let preset = mic("old").remember_mic(Some(yeti("old")), &AudioPreset::Game);
        let found = MicIdentity {
            id: "new".into(),
            name: Some("Blue Yeti".into()),
            container_id: Some("{c1}".into()),
        };
        let rebound = preset.rebind_mic("old", &found).unwrap();
        assert_eq!(
            saved(&rebound),
            (Some("new"), Some("Blue Yeti"), Some("{c1}"))
        );
        // The setting changed since the recording started: left alone.
        assert_eq!(preset.rebind_mic("another", &found), None);
        // Nothing found under a new id.
        assert_eq!(preset.rebind_mic("old", &yeti("old")), None);
        assert_eq!(AudioPreset::Game.rebind_mic("old", &found), None);
    }
}
