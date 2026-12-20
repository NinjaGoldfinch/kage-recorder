//! What a capture session decides that needs no Windows to decide: the frame
//! size it encodes at, whether the encoder Media Foundation loaded is the one
//! [`select::rank`] chose, and how the backend describes itself.
//!
//! `own/win/` asks these questions with real COM objects in hand and passes
//! plain values here, so every answer is a unit test on any host.

use super::select::{self, Adapter, Choice, Encoder};

/// The size a `width` x `height` capture is encoded at: each dimension
/// rounded **down** to even, because H.264's 4:2:0 chroma is subsampled by
/// two in both directions and a window can be any size. `None` when either
/// is zero afterwards, which is a minimised window or one with no client
/// area yet: nothing to encode.
///
/// Down rather than up, so the encoded frame never asks for a column or row
/// the capture does not have. The one it drops is at the right or bottom edge.
pub fn even_size(width: i32, height: i32) -> Option<(u32, u32)> {
    let even = |v: i32| (v.max(0) as u32) & !1;
    let (w, h) = (even(width), even(height));
    (w > 0 && h > 0).then_some((w, h))
}

/// The smallest picture a game recording starts from, in pixels:
/// 640 x 360.
///
/// A choice with one known data point on each side, not a measurement of what
/// any encoder needs. 640 x 360 is the capture check's own window
/// (`own/win/check_window.rs`), the smallest picture this backend is known to
/// encode, including on the reporting machine's AMDh264Encoder on 2026-12-19.
/// A 2 x 2 game window is known to fail there (`SetOutputType`, 0xC00D36B4).
/// Nothing between the two was measured, and neither was League's smallest
/// window size.
pub const READY_FLOOR: (u32, u32) = (640, 360);

/// Whether a captured picture of `width` x `height` is big enough to start a
/// game recording from: at least [`READY_FLOOR`] in both directions.
pub fn ready_to_record(width: u32, height: u32) -> bool {
    width >= READY_FLOOR.0 && height >= READY_FLOOR.1
}

/// What was actually activated as the video encoder, read back from the
/// transform's own attributes (and its activation object's, for what the
/// transform does not say) once it is created.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Loaded {
    /// `MFT_FRIENDLY_NAME_Attribute`.
    pub name: Option<String>,
    /// `MFT_ENUM_HARDWARE_VENDOR_ID_Attribute`, `VEN_xxxx`.
    pub vendor: Option<String>,
    /// `MFT_ENUM_HARDWARE_URL_Attribute`.
    pub url: Option<String>,
}

impl Loaded {
    /// A hardware MFT carries a vendor id or a hardware URL; the software
    /// one carries neither. The same test the spike (`p0c-video`) used.
    pub fn hardware(&self) -> bool {
        self.vendor.is_some() || self.url.is_some()
    }

    /// The loaded encoder's name, with its vendor id when it has one.
    ///
    /// Microsoft's software H.264 MFT carries no friendly name once loaded
    /// (the CI test on `windows-latest` shows it), so a nameless encoder with
    /// no hardware attributes is named for what it is.
    fn describe(&self) -> String {
        let name = match (&self.name, self.hardware()) {
            (Some(name), _) => name.as_str(),
            (None, false) => "the software H.264 MFT",
            (None, true) => "a hardware encoder that reports no name",
        };
        match &self.vendor {
            Some(vendor) => format!("{name} [{vendor}]"),
            None => name.to_string(),
        }
    }
}

/// Where the own backend stands, which is what `backend_name` says and so
/// what `RecordingDiagnostics::backend` records for every file.
///
/// Serialized because the capture worker reports it over its pipe
/// (`worker::protocol`). That pipe is not the UI contract, so no `TS`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Status {
    /// Nothing brought up yet, or released.
    Idle,
    /// Hardware encoding, on the named encoder.
    Ready { encoder: String },
    /// The software MFT, and why. Allowed, never silent (DEVELOPMENT.md §2.4).
    Software { encoder: String, reason: String },
    /// Cannot record, and why.
    Unavailable { reason: String },
}

impl Status {
    /// What [`select::rank`] chose, before anything is loaded: the pre-warm's
    /// answer. `encoders` is the list `rank` indexed into.
    pub fn from_choice(choice: &Choice, encoders: &[Encoder]) -> Status {
        let name = |i: usize| {
            encoders
                .get(i)
                .map_or_else(|| "an unnamed encoder".to_string(), |e| e.name.clone())
        };
        match choice {
            Choice::Hardware { encoder, .. } => Status::Ready {
                encoder: name(*encoder),
            },
            Choice::SoftwareFallback { encoder, reason } => Status::Software {
                encoder: name(*encoder),
                reason: reason.clone(),
            },
            Choice::Unavailable { reason } => Status::Unavailable {
                reason: reason.clone(),
            },
        }
    }

    /// The line `Recorder::backend_name` returns.
    pub fn backend_name(&self) -> String {
        match self {
            Status::Idle => "own (idle)".to_string(),
            Status::Ready { encoder } => format!("own (ready: {encoder})"),
            Status::Software { encoder, reason } => {
                format!("own (software encoding: {encoder}, because {reason})")
            }
            Status::Unavailable { reason } => format!("own (unavailable: {reason})"),
        }
    }

    /// Why the Settings notice about software encoding is up, or `None` when
    /// it is not, given what it was and this new status:
    /// `Recorder::software_encoding`. The reason is the one `backend_name`
    /// gives, so the notice and the "In use now" line cannot disagree about
    /// why (#296).
    ///
    /// Sticky across `Idle` and `Unavailable`, which say nothing about the
    /// encoder, so the notice outlives the League client closing (the worker
    /// ends then, and the status goes back to `Idle`): the machine is the same
    /// one next game, and Settings is usually opened after a game rather than
    /// during it. Only an encoder being brought up changes the answer.
    pub fn software_encoding(&self, was: Option<String>) -> Option<String> {
        match self {
            Status::Software { reason, .. } => Some(reason.clone()),
            Status::Ready { .. } => None,
            Status::Idle | Status::Unavailable { .. } => was,
        }
    }

    /// The log line for a software fallback, when `self` is one that `was`
    /// did not already announce: once per decision (#296). The supervisor
    /// pre-warms on every dispatch, and a warm worker answers each `Prepare`
    /// with the status it already has, so logging every answer wrote the same
    /// line twice in the same millisecond. A `start` after the pre-warm has
    /// nothing new to say either; its summary line names the encoder anyway.
    pub fn software_announcement(&self, was: &Status) -> Option<String> {
        match self {
            Status::Software { encoder, reason } if self != was => Some(format!(
                "own backend: software H.264 encoding with {encoder}: {reason}"
            )),
            _ => None,
        }
    }
}

/// Checks what was activated against what [`select::rank`] chose.
///
/// Since #239 the backend activates the ranked encoder itself, found again by
/// its description, rather than leaving the choice to the sink writer, so a
/// substitution is far less likely than it was. The check stays, because what
/// was activated is what the file is made with, and that is what the status
/// has to name:
///
/// - hardware ranked, a hardware encoder of that adapter's vendor loaded:
///   ready;
/// - hardware ranked, the software MFT loaded: a software fallback, with the
///   substitution as its reason, because a silent one is exactly what §2.4
///   rules out;
/// - hardware ranked, another vendor's hardware encoder loaded: ready, with
///   a warning for the log, because it is hardware and still records;
/// - software ranked: the fallback with `rank`'s own reason (or ready, should
///   the activated transform turn out to be hardware after all).
///
/// Returns the status and, separately, a warning the caller logs. `Err` for
/// [`Choice::Unavailable`], which never reaches an encoder.
pub fn check_loaded(
    choice: &Choice,
    adapters: &[Adapter],
    encoders: &[Encoder],
    loaded: &Loaded,
) -> Result<(Status, Option<String>), String> {
    let name = loaded.describe();
    match choice {
        Choice::Unavailable { reason } => Err(reason.clone()),
        Choice::Hardware { encoder, adapter } => {
            let ranked = encoders
                .get(*encoder)
                .map_or("the ranked encoder", |e| e.name.as_str());
            if !loaded.hardware() {
                return Ok((
                    Status::Software {
                        encoder: name.clone(),
                        reason: format!(
                            "Media Foundation loaded {name} instead of the hardware encoder \
                             {ranked}"
                        ),
                    },
                    None,
                ));
            }
            let expected = adapters.get(*adapter).map(|a| a.vendor);
            let got = loaded.vendor.as_deref().and_then(select::vendor_id);
            let warning = (got != expected).then(|| {
                format!(
                    "Media Foundation loaded {name}, not {ranked} on {}: still hardware \
                     encoding, but not on the adapter that was ranked",
                    expected.map_or("an unknown vendor", select::vendor_name)
                )
            });
            Ok((Status::Ready { encoder: name }, warning))
        }
        Choice::SoftwareFallback { reason, .. } => {
            if loaded.hardware() {
                Ok((Status::Ready { encoder: name }, None))
            } else {
                Ok((
                    Status::Software {
                        encoder: name,
                        reason: reason.clone(),
                    },
                    None,
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorder::own::select::VENDOR_NVIDIA;

    #[test]
    fn the_floor_is_the_capture_checks_window_and_nothing_smaller() {
        assert!(!ready_to_record(2, 2));
        assert!(!ready_to_record(639, 360));
        assert!(!ready_to_record(640, 359));
        assert!(ready_to_record(640, 360));
        assert!(ready_to_record(800, 600));
        assert!(ready_to_record(1920, 1080));
    }

    #[test]
    fn dimensions_round_down_to_even() {
        assert_eq!(even_size(1920, 1080), Some((1920, 1080)));
        assert_eq!(even_size(1919, 1081), Some((1918, 1080)));
        assert_eq!(even_size(3, 3), Some((2, 2)));
    }

    #[test]
    fn nothing_to_encode_is_none() {
        assert_eq!(even_size(0, 1080), None);
        assert_eq!(even_size(1920, 0), None);
        // A 1x1 client rect is a window not ready yet, and rounds to zero.
        assert_eq!(even_size(1, 1), None);
        assert_eq!(even_size(-5, 720), None);
    }

    fn nvidia() -> (Vec<Adapter>, Vec<Encoder>) {
        (
            vec![Adapter {
                name: "RTX".into(),
                vendor: VENDOR_NVIDIA,
                software: false,
            }],
            vec![
                Encoder {
                    name: "NVIDIA H.264 Encoder MFT".into(),
                    vendor: Some("VEN_10DE".into()),
                    hardware: true,
                },
                Encoder {
                    name: "H264 Encoder MFT".into(),
                    vendor: None,
                    hardware: false,
                },
            ],
        )
    }

    fn loaded(name: &str, vendor: Option<&str>) -> Loaded {
        Loaded {
            name: Some(name.into()),
            vendor: vendor.map(Into::into),
            url: None,
        }
    }

    #[test]
    fn the_ranked_hardware_encoder_loaded_is_ready() {
        let (adapters, encoders) = nvidia();
        let choice = select::rank(&adapters, &encoders);
        let (status, warning) = check_loaded(
            &choice,
            &adapters,
            &encoders,
            &loaded("NVIDIA H.264 Encoder MFT", Some("VEN_10DE")),
        )
        .unwrap();
        assert_eq!(
            status.backend_name(),
            "own (ready: NVIDIA H.264 Encoder MFT [VEN_10DE])"
        );
        assert_eq!(warning, None);
    }

    /// The case §2.4 is about: software quietly in place of the hardware
    /// that was ranked.
    #[test]
    fn software_loaded_in_place_of_hardware_is_surfaced_as_a_fallback() {
        let (adapters, encoders) = nvidia();
        let choice = select::rank(&adapters, &encoders);
        let (status, _) = check_loaded(
            &choice,
            &adapters,
            &encoders,
            &loaded("H264 Encoder MFT", None),
        )
        .unwrap();
        let Status::Software { encoder, reason } = &status else {
            panic!("{status:?}")
        };
        assert_eq!(encoder, "H264 Encoder MFT");
        assert!(
            reason.contains("instead of the hardware encoder NVIDIA H.264"),
            "{reason}"
        );
        assert!(
            status
                .backend_name()
                .starts_with("own (software encoding: H264 Encoder MFT")
        );
    }

    #[test]
    fn another_vendors_hardware_is_ready_with_a_warning() {
        let (adapters, encoders) = nvidia();
        let choice = select::rank(&adapters, &encoders);
        let (status, warning) = check_loaded(
            &choice,
            &adapters,
            &encoders,
            &loaded("Intel Quick Sync H.264 Encoder MFT", Some("VEN_8086")),
        )
        .unwrap();
        assert!(matches!(status, Status::Ready { .. }), "{status:?}");
        let warning = warning.expect("a warning");
        assert!(warning.contains("NVIDIA"), "{warning}");
    }

    /// What `windows-latest` loads: the software MFT, with no name at all.
    #[test]
    fn a_nameless_software_encoder_is_named_for_what_it_is() {
        let (adapters, encoders) = nvidia();
        let choice = select::rank(&adapters, &encoders);
        let (status, _) = check_loaded(&choice, &adapters, &encoders, &Loaded::default()).unwrap();
        assert!(
            status
                .backend_name()
                .starts_with("own (software encoding: the software H.264 MFT"),
            "{status:?}"
        );
    }

    #[test]
    fn a_hardware_url_alone_counts_as_hardware() {
        let found = Loaded {
            name: None,
            vendor: None,
            url: Some("AMDh264Encoder".into()),
        };
        assert!(found.hardware());
        assert!(!Loaded::default().hardware());
    }

    #[test]
    fn the_ranked_fallback_keeps_its_reason() {
        let adapters = vec![Adapter {
            name: "Basic".into(),
            vendor: 0x1414,
            software: true,
        }];
        let encoders = vec![Encoder {
            name: "H264 Encoder MFT".into(),
            vendor: None,
            hardware: false,
        }];
        let choice = select::rank(&adapters, &encoders);
        assert_eq!(
            Status::from_choice(&choice, &encoders),
            Status::Software {
                encoder: "H264 Encoder MFT".into(),
                reason: "no hardware GPU was found".into()
            }
        );
        let (status, warning) = check_loaded(
            &choice,
            &adapters,
            &encoders,
            &loaded("H264 Encoder MFT", None),
        )
        .unwrap();
        assert_eq!(
            status.backend_name(),
            "own (software encoding: H264 Encoder MFT, because no hardware GPU was found)"
        );
        assert_eq!(warning, None);
    }

    #[test]
    fn unavailable_refuses_with_its_reason() {
        let choice = Choice::Unavailable {
            reason: "nothing".into(),
        };
        assert_eq!(
            check_loaded(&choice, &[], &[], &Loaded::default()),
            Err("nothing".into())
        );
        assert_eq!(
            Status::from_choice(&choice, &[]).backend_name(),
            "own (unavailable: nothing)"
        );
    }

    /// DEVELOPMENT.md §2.4: the software fallback is shown in the UI, and
    /// the notice lasts until an encoder bring-up says otherwise.
    #[test]
    fn the_software_notice_follows_the_encoder_and_ignores_idle() {
        let software = Status::Software {
            encoder: "x".into(),
            reason: "y".into(),
        };
        let ready = Status::Ready {
            encoder: "x".into(),
        };
        let unavailable = Status::Unavailable { reason: "z".into() };
        assert_eq!(software.software_encoding(None), Some("y".into()));
        assert_eq!(
            software.software_encoding(Some("old".into())),
            Some("y".into())
        );
        assert_eq!(ready.software_encoding(Some("y".into())), None);
        for was in [None, Some("y".to_string())] {
            assert_eq!(Status::Idle.software_encoding(was.clone()), was);
            assert_eq!(unavailable.software_encoding(was.clone()), was);
        }
    }

    /// #296: forced software encoding said its reason; the notice must say
    /// the same one, not "no usable hardware encoder".
    #[test]
    fn the_software_notice_carries_the_reason_the_status_names() {
        let forced = Status::Software {
            encoder: "H264 Encoder MFT".into(),
            reason: crate::recorder::own::select::FORCED_SOFTWARE_REASON.into(),
        };
        let reason = forced.software_encoding(None).unwrap();
        assert!(
            forced
                .backend_name()
                .ends_with(&format!("because {reason})")),
            "{reason}"
        );
    }

    /// #296: one line per decision, not one per answer to the same question.
    #[test]
    fn a_software_fallback_is_announced_once_per_decision() {
        let software = Status::Software {
            encoder: "MS".into(),
            reason: "forced".into(),
        };
        assert_eq!(
            software.software_announcement(&Status::Idle).as_deref(),
            Some("own backend: software H.264 encoding with MS: forced")
        );
        // The second pre-warm, and the start after it: nothing new.
        assert_eq!(software.software_announcement(&software), None);
        // A different decision is announced.
        let other = Status::Software {
            encoder: "MS".into(),
            reason: "no hardware GPU".into(),
        };
        assert!(other.software_announcement(&software).is_some());
        assert!(
            software
                .software_announcement(&Status::Ready {
                    encoder: "NV".into()
                })
                .is_some()
        );
        // Hardware is never announced as software.
        assert_eq!(
            Status::Ready {
                encoder: "NV".into()
            }
            .software_announcement(&Status::Idle),
            None
        );
    }

    #[test]
    fn the_names_the_diagnostics_record() {
        assert_eq!(Status::Idle.backend_name(), "own (idle)");
        let (_, encoders) = nvidia();
        let choice = Choice::Hardware {
            encoder: 0,
            adapter: 0,
        };
        assert_eq!(
            Status::from_choice(&choice, &encoders).backend_name(),
            "own (ready: NVIDIA H.264 Encoder MFT)"
        );
    }
}
