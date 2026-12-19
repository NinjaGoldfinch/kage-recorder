//! Endpoint capture: the microphone, and the desktop by render loopback.
//! Ported from `spikes/p0c-video/src/win/audio.rs`, which captured both on
//! the box for #8, and whose loopback figures are §16's drift row.
//!
//! Two differences from the spike:
//!
//! - **No mix format to act on, no resampler.** The spike asked `GetMixFormat`
//!   and refused a device that was not at 44.1 or 48 kHz. Here the format is
//!   read for the log only (`mix_format`) and nothing is refused: it is the
//!   engine's shared-mode format, which is not necessarily the hardware's
//!   rate. The client is
//!   initialised with `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM` and
//!   `AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY` for 48 kHz stereo float, the
//!   format every source uses, so the audio engine converts whatever the
//!   device runs at and this crate writes no resampler. The same format is
//!   what process loopback asserts (`loopback.rs`).
//! - **The default microphone is the communications one.** `eCapture` with
//!   `eCommunications`, as the picker's "Windows default" entry resolves it
//!   (`recorder/devices.rs`), so the picker and the recording mean the same
//!   microphone. A configured
//!   device is opened by the id the picker stored, through `GetDevice`.
//!
//! **The desktop needs a keep-alive.** A render endpoint in loopback
//! delivers no packets at all while nothing is playing, so the thread also
//! plays a stream of silence to the same endpoint, which keeps the engine
//! running and the packets coming at the device's own rate. A capture
//! endpoint needs none: it delivers continuously.
//!
//! Both are polled every few milliseconds, as the spike polled them, rather
//! than event-driven: the keep-alive has to be topped up on the same cadence
//! anyway.
//!
//! **A chosen microphone is resolved, not just opened** (`own::mic`). The
//! saved endpoint id is looked up with `GetDevice`, which returns an endpoint
//! in any state, so its state is read too. An endpoint that is not active is
//! replaced by the one active capture endpoint with the same container id or
//! friendly name, else by "Windows default" as a stand-in, else the source
//! waits for it. The same resolution runs at every open: the first, each retry
//! after a loss, and the check a stand-in makes.
//!
//! **A stand-in follows what is better** (`Capture::moved`). About once a
//! second an endpoint standing in for the chosen microphone, and a "Windows
//! default" source, ask which device is right now, and say so when it is
//! another one, so the source thread can move to it: the microphone active
//! again, one found by container or name, or a new default. A microphone that
//! was found again *is* the microphone, so it does not check; if it is lost,
//! the reopen resolves again.

use std::cell::Cell;
use std::time::{Duration, Instant};

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE,
    EDataFlow, ERole, IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCapture, eCommunications, eConsole,
    eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::core::{PCWSTR, PWSTR};

use super::{Capture, Failure, Raw, float_format, read_packet};
use crate::info;
use crate::recorder::audio::MicIdentity;
use crate::recorder::devices::identity_of;
use crate::recorder::own::mic::{self, ActiveInput, Choice, Saved};
use crate::recorder::own::problem::SourceError;
use crate::recorder::own::reattach;

/// 100 ms of endpoint buffer, polled every 5 ms: generous enough that a slow
/// poll never overflows it, which would be a discontinuity we caused.
const BUFFER_HNS: i64 = 1_000_000;
const POLL: Duration = Duration::from_millis(5);

/// The engine converts to the format asked for, at its default quality.
const CONVERT: u32 = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

/// A microphone as the setting saved it: the endpoint id, and the friendly
/// name and container id Windows gave it then, when they were read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Configured {
    pub id: String,
    pub name: Option<String>,
    pub container_id: Option<String>,
}

/// Another device recorded in place of the chosen microphone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StandIn {
    pub saved_name: Option<String>,
    pub saved_id: String,
    pub used_name: String,
    pub used_id: String,
    /// What was wrong with the chosen endpoint: `disabled`, `not present`.
    pub why: String,
}

/// Which endpoint.
pub enum Kind {
    /// An input: `None` for Windows' default communications device, or the
    /// microphone the picker stored.
    Microphone(Option<Configured>),
    /// The default output device, in loopback.
    Desktop,
}

/// The silent stream that keeps a loopback endpoint delivering.
struct KeepAlive {
    client: IAudioClient,
    render: IAudioRenderClient,
    /// The render buffer's size in frames.
    size: u32,
}

impl KeepAlive {
    /// Fills whatever the engine has played since the last call with
    /// silence. Failure is ignored: the worst it costs is a quiet stretch
    /// with no packets, which the mixer covers anyway.
    fn top_up(&self) {
        // SAFETY: the client is initialised and started.
        let Ok(padding) = (unsafe { self.client.GetCurrentPadding() }) else {
            return;
        };
        let free = self.size.saturating_sub(padding);
        // SAFETY: `free` frames are available by the padding just read.
        if free > 0 && unsafe { self.render.GetBuffer(free) }.is_ok() {
            // SAFETY: releases exactly the frames just obtained, as silence,
            // so their contents are never read.
            let _ = unsafe {
                self.render
                    .ReleaseBuffer(free, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
            };
        }
    }
}

/// An initialised, polled endpoint capture.
pub struct Endpoint {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    keep_alive: Option<KeepAlive>,
    /// What was opened, for the log: which device, by name and id, and how
    /// it was chosen.
    description: String,
    /// The device's friendly name, for the line that says it came back.
    name: String,
    /// For a "Windows default" source, or a stand-in for the chosen
    /// microphone: the enumerator, the role it asks the default for, the
    /// endpoint id it opened, and when it last asked (`Capture::moved`).
    /// `None` for the microphone itself, found again or not, and for a default
    /// whose id could not be read, which then stays where it is.
    follow: Option<Follow>,
    /// Another device recorded in place of the chosen microphone.
    stand_in: Option<StandIn>,
    /// The microphone, when it was found again under another endpoint id.
    found: Option<MicIdentity>,
    /// Where a move to this endpoint went, for the log.
    arrival: &'static str,
}

/// What an endpoint that may move needs to notice it should.
struct Follow {
    enumerator: IMMDeviceEnumerator,
    flow: EDataFlow,
    role: ERole,
    opened: String,
    checked: Cell<Instant>,
    /// The chosen microphone a stand-in is for, which is resolved again at
    /// each check; `None` for a plain default.
    chosen: Option<Configured>,
}

/// Copies a COM-allocated wide string out, then frees it.
///
/// # Safety
///
/// `ptr` must be null, or a `CoTaskMemAlloc`-ed, null-terminated wide string
/// whose ownership passes to this function. It is freed here.
unsafe fn take_pwstr(ptr: PWSTR) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: non-null, and null-terminated by the caller's contract.
    let out = unsafe { PCWSTR(ptr.0).to_string() }.ok();
    // SAFETY: allocated with CoTaskMemAlloc and ours, per the contract; the
    // string is already copied out.
    unsafe { CoTaskMemFree(Some(ptr.0 as *const core::ffi::c_void)) };
    out
}

/// The device's endpoint id, if it can be read.
fn endpoint_id(device: &IMMDevice) -> Option<String> {
    // SAFETY: `device` is live; `GetId` hands over a CoTaskMemAlloc-ed
    // string, which `take_pwstr` frees.
    unsafe { device.GetId() }
        .ok()
        .and_then(|id| unsafe { take_pwstr(id) })
}

/// The device's endpoint id and friendly name, for the log.
fn identify(device: &IMMDevice) -> (String, String) {
    let id = endpoint_id(device).unwrap_or_else(|| "(no id)".to_string());
    // SAFETY: `device` is live, and so is the store it opens. The
    // `PROPVARIANT` is ours and windows-rs clears it on drop; the string
    // `PropVariantToStringAlloc` returns is CoTaskMemAlloc-ed and ours.
    let name = unsafe { device.OpenPropertyStore(STGM_READ) }
        .ok()
        .and_then(|store| unsafe { store.GetValue(&PKEY_Device_FriendlyName) }.ok())
        .and_then(|value| unsafe { PropVariantToStringAlloc(&value) }.ok())
        .and_then(|name| unsafe { take_pwstr(name) })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "(unnamed)".to_string());
    (id, name)
}

/// The role a "Windows default" `kind` asks the default for, or `None` for a
/// configured device.
fn default_role(kind: &Kind) -> Option<(EDataFlow, ERole)> {
    match kind {
        Kind::Microphone(None) => Some((eCapture, eCommunications)),
        Kind::Microphone(Some(_)) => None,
        Kind::Desktop => Some((eRender, eConsole)),
    }
}

/// An endpoint chosen to open, and how.
struct Picked {
    enumerator: IMMDeviceEnumerator,
    device: IMMDevice,
    how: String,
    stand_in: Option<StandIn>,
    found: Option<MicIdentity>,
    arrival: &'static str,
}

fn enumerator() -> Result<IMMDeviceEnumerator, SourceError> {
    // SAFETY: COM is initialised (MTA) on this thread, and the CLSID and the
    // interface are a matching pair.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .map_err(|e| failed("could not create the device enumerator".to_string(), &e))
}

/// An open failure that keeps the call's HRESULT, which decides whether the
/// source waits for its device.
fn failed(what: String, e: &windows::core::Error) -> SourceError {
    SourceError::open(format!("{what}: {e}")).with_hresult(e.code().0 as u32)
}

/// The endpoint's state, or `None` if there is no such endpoint.
fn state_of(device: &IMMDevice) -> Option<u32> {
    // SAFETY: `device` is live.
    unsafe { device.GetState() }.ok().map(|state| state.0)
}

/// Every active capture endpoint, with what `mic::choose` matches on.
fn active_inputs(enumerator: &IMMDeviceEnumerator) -> Vec<(IMMDevice, ActiveInput)> {
    // SAFETY: `enumerator` is live, on the thread that made it.
    let Ok(collection) = (unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) })
    else {
        return Vec::new();
    };
    // SAFETY: `collection` is live.
    let count = unsafe { collection.GetCount() }.unwrap_or(0);
    let mut inputs = Vec::new();
    for i in 0..count {
        // SAFETY: `i` is below the count just read.
        let Ok(device) = (unsafe { collection.Item(i) }) else {
            continue;
        };
        let Some(id) = endpoint_id(&device) else {
            continue;
        };
        let (name, container_id) = identity_of(&device);
        inputs.push((
            device,
            ActiveInput {
                id,
                name,
                container_id,
            },
        ));
    }
    inputs
}

/// What [`resolve`] decided, and what it learnt on the way.
struct Resolved {
    choice: Choice,
    /// The endpoint the saved id names, in whatever state, if there is one.
    saved_device: Option<IMMDevice>,
    /// The active capture endpoints, listed only when the saved one is not.
    active: Vec<(IMMDevice, ActiveInput)>,
    /// The saved endpoint's `DEVICE_STATE`.
    state: Option<u32>,
    /// What was saved, with the name and container read from the endpoint
    /// when the setting had neither.
    chosen: Configured,
}

/// Resolves a chosen microphone to the endpoint to open, by `mic::choose`.
/// The one place the order is applied, so a first open, a retry and a
/// stand-in's check all agree.
///
/// A setting saved before the name and container were kept has an id only;
/// if its endpoint can still be found, they are read from that endpoint's own
/// property store. A store that will not open for an endpoint that is not
/// active leaves them `None`, and `choose` goes on with the id alone.
fn resolve(enumerator: &IMMDeviceEnumerator, chosen: &Configured) -> Resolved {
    let wide: Vec<u16> = chosen.id.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `enumerator` is live, and `wide` is a null-terminated wide
    // string that outlives the call.
    let saved_device = unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) }.ok();
    let state = saved_device.as_ref().and_then(state_of);
    let mut chosen = chosen.clone();
    if chosen.name.is_none()
        && chosen.container_id.is_none()
        && let Some(device) = &saved_device
    {
        let (name, container_id) = identity_of(device);
        chosen.name = name;
        chosen.container_id = container_id;
    }
    let saved_active = state == Some(DEVICE_STATE_ACTIVE.0);
    let active = if saved_active {
        Vec::new()
    } else {
        active_inputs(enumerator)
    };
    // SAFETY: `enumerator` is live.
    let has_default =
        unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eCommunications) }.is_ok();
    let saved = Saved {
        id: &chosen.id,
        name: chosen.name.as_deref(),
        container_id: chosen.container_id.as_deref(),
    };
    let listed: Vec<ActiveInput> = active.iter().map(|(_, input)| input.clone()).collect();
    let choice = mic::choose(&saved, saved_active, &listed, has_default);
    Resolved {
        choice,
        saved_device,
        active,
        state,
        chosen,
    }
}

/// Opens the device for `kind`, and says how it was chosen. The enumerator
/// comes back too, for an endpoint that may move to ask with later.
///
/// **A machine with no microphone is an absence, not a failure**
/// (`own::problem`): "Windows default" with no default input fails as `Find`.
/// A chosen microphone with nothing to use is a wait instead
/// (`SourceError::waiting`): it is in the file, silent, until it joins. The
/// enumerator, which every machine has, fails as `Open`.
fn device(kind: &Kind) -> Result<Picked, SourceError> {
    let enumerator = enumerator()?;
    let plain = |device: IMMDevice, how: &str, arrival| Picked {
        enumerator: enumerator.clone(),
        device,
        how: how.to_string(),
        stand_in: None,
        found: None,
        arrival,
    };
    match kind {
        Kind::Microphone(None) => {
            // SAFETY: `enumerator` is live.
            let device = unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eCommunications) }
                .map_err(|e| {
                SourceError::find(format!("there is no default microphone: {e}"))
            })?;
            let (id, name) = identify(&device);
            let how = format!("the default communications microphone, {name} ({id})");
            Ok(plain(device, &how, "to the new default device"))
        }
        Kind::Desktop => {
            // SAFETY: `enumerator` is live.
            let device =
                unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }.map_err(|e| {
                    SourceError::find(format!("there is no default output device: {e}"))
                })?;
            let (id, name) = identify(&device);
            let how = format!("the default output, in loopback, {name} ({id})");
            Ok(plain(device, &how, "to the new default device"))
        }
        Kind::Microphone(Some(chosen)) => {
            let Resolved {
                choice,
                saved_device,
                active,
                state,
                chosen,
            } = resolve(&enumerator, chosen);
            let label = mic::label(chosen.name.as_deref(), &chosen.id);
            match choice {
                Choice::Saved => {
                    let device = saved_device
                        .ok_or_else(|| SourceError::open("the chosen microphone vanished"))?;
                    let (_, name) = identify(&device);
                    let how = mic::configured(&name, &chosen.id);
                    Ok(Picked {
                        how,
                        ..plain(device, "", "back to the configured microphone")
                    })
                }
                Choice::Found { id, name, by } => {
                    let (device, input) = active
                        .into_iter()
                        .find(|(_, input)| input.id == id)
                        .ok_or_else(|| SourceError::open("the microphone found again vanished"))?;
                    let shown = name.clone().unwrap_or_else(|| "(unnamed)".to_string());
                    let how = mic::found_again(by, &label, &shown, &id);
                    info!(
                        "recorder",
                        "own backend: the chosen microphone {label} is not active ({}); found again: {how}",
                        mic::state_phrase(state)
                    );
                    let found = MicIdentity {
                        id,
                        name,
                        container_id: input.container_id,
                    };
                    Ok(Picked {
                        found: Some(found),
                        how,
                        ..plain(device, "", "to the microphone found again")
                    })
                }
                Choice::Default => {
                    // SAFETY: `enumerator` is live.
                    // The default can go between `resolve` and here; the
                    // chosen microphone then waits, as it does with none.
                    let device =
                        unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eCommunications) }
                            .map_err(|e| {
                                SourceError::waiting(format!(
                                    "{label} is {} and the default input went away: {e}",
                                    mic::state_phrase(state)
                                ))
                            })?;
                    let (used_id, used_name) = identify(&device);
                    let stand_in = StandIn {
                        saved_name: chosen.name.clone(),
                        saved_id: chosen.id.clone(),
                        used_name: used_name.clone(),
                        used_id: used_id.clone(),
                        why: mic::state_phrase(state),
                    };
                    let how = mic::stand_in(&label, &used_name, &used_id);
                    Ok(Picked {
                        stand_in: Some(stand_in),
                        how,
                        ..plain(device, "", "to the new default device")
                    })
                }
                Choice::Wait => Err(SourceError::waiting(format!(
                    "{label} is {} and there is no other input to use",
                    mic::state_phrase(state)
                ))),
            }
        }
    }
}

/// An `IAudioClient` on `device`, initialised shared for 48 kHz stereo float
/// with the engine converting, plus `flags`. `what` names the device and its
/// id, so a failure says which one failed.
fn open_client(device: &IMMDevice, flags: u32, what: &str) -> Result<IAudioClient, SourceError> {
    // SAFETY: `device` is live; no activation parameters.
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|e| failed(format!("could not activate {what}"), &e))?;
    let format = float_format();
    // SAFETY: `client` is live and `format` outlives the call.
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            CONVERT | flags,
            BUFFER_HNS,
            0,
            &format,
            None,
        )
    }
    .map_err(|e| failed(format!("IAudioClient::Initialize ({what}) failed"), &e))?;
    Ok(client)
}

/// The engine's shared-mode mix format for `client`, in words, for the log: a
/// 16 kHz device is visible as one. Read only; nothing acts on it.
fn mix_format(client: &IAudioClient) -> String {
    // SAFETY: `client` is live. On success the pointer is a
    // `CoTaskMemAlloc`-ed `WAVEFORMATEX` that is ours to free.
    let ptr = match unsafe { client.GetMixFormat() } {
        Ok(ptr) if !ptr.is_null() => ptr,
        Ok(_) => return "unknown (no format returned)".to_string(),
        Err(e) => return format!("unknown ({e})"),
    };
    // SAFETY: non-null and at least a `WAVEFORMATEX`; the struct is packed, so
    // it is copied out unaligned rather than read through a reference.
    let format: WAVEFORMATEX = unsafe { std::ptr::read_unaligned(ptr) };
    // SAFETY: allocated by `GetMixFormat` for us, and freed exactly once, after
    // the copy above.
    unsafe { CoTaskMemFree(Some(ptr as *const core::ffi::c_void)) };
    let (tag, rate, channels) = (format.wFormatTag, format.nSamplesPerSec, format.nChannels);
    let tag = match tag {
        1 => "1 (PCM)".to_string(),
        3 => "3 (IEEE float)".to_string(),
        0xFFFE => "0xfffe (extensible)".to_string(),
        other => format!("{other:#x}"),
    };
    format!("{rate} Hz, {channels} channel(s), format tag {tag}")
}

impl Endpoint {
    /// Opens `kind`'s endpoint for 48 kHz stereo float capture, with a
    /// keep-alive stream for the desktop. No device is a `Find` failure, a
    /// chosen microphone with nothing to use a waiting one; any other is an
    /// `Open` one ([`device`]).
    pub fn open(kind: Kind) -> Result<Endpoint, SourceError> {
        let Picked {
            enumerator,
            device,
            how,
            stand_in,
            found,
            arrival,
        } = device(&kind)?;
        let (id, name) = identify(&device);
        let loopback = matches!(kind, Kind::Desktop);
        let what = if loopback {
            format!("the output device in loopback, {name} ({id})")
        } else {
            format!("the microphone {name} ({id})")
        };
        let flags = if loopback {
            AUDCLNT_STREAMFLAGS_LOOPBACK
        } else {
            0
        };
        let client = open_client(&device, flags, &what)?;
        info!(
            "recorder",
            "own backend: {what}: the engine's shared-mode mix format is {}; captured as 48 kHz \
             stereo float, converted by the engine",
            mix_format(&client)
        );
        // SAFETY: `client` is initialised, which GetService requires.
        let capture: IAudioCaptureClient = unsafe { client.GetService() }
            .map_err(|e| failed(format!("could not get IAudioCaptureClient ({what})"), &e))?;

        let keep_alive = if loopback {
            let keep = open_client(
                &device,
                0,
                &format!("the keep-alive stream on {name} ({id})"),
            )?;
            // SAFETY: initialised.
            let size = unsafe { keep.GetBufferSize() }
                .map_err(|e| failed("GetBufferSize (keep-alive) failed".to_string(), &e))?;
            // SAFETY: initialised, which GetService requires.
            let render: IAudioRenderClient = unsafe { keep.GetService() }
                .map_err(|e| failed("could not get IAudioRenderClient".to_string(), &e))?;
            Some(KeepAlive {
                client: keep,
                render,
                size,
            })
        } else {
            None
        };
        let description = format!(
            "{how}{}",
            if keep_alive.is_some() {
                ", kept running by a silent stream"
            } else {
                ""
            }
        );
        let chosen = match &kind {
            Kind::Microphone(Some(chosen)) if stand_in.is_some() => Some(chosen.clone()),
            _ => None,
        };
        // The microphone itself, found again or not, never moves.
        let follows = default_role(&kind).is_some() || chosen.is_some();
        let (flow, role) = default_role(&kind).unwrap_or((eCapture, eCommunications));
        let follow = follows
            .then(|| endpoint_id(&device))
            .flatten()
            .map(|opened| Follow {
                enumerator,
                flow,
                role,
                opened,
                checked: Cell::new(Instant::now()),
                chosen,
            });
        Ok(Endpoint {
            client,
            capture,
            keep_alive,
            description,
            name,
            follow,
            stand_in,
            found,
            arrival,
        })
    }

    /// Starts the keep-alive, full of silence, and then the capture.
    pub fn start(&self) -> Result<(), SourceError> {
        if let Some(keep) = &self.keep_alive {
            keep.top_up();
            // SAFETY: the keep-alive client is initialised.
            unsafe { keep.client.Start() }
                .map_err(|e| failed("the keep-alive stream did not start".to_string(), &e))?;
        }
        // SAFETY: the client is initialised.
        unsafe { self.client.Start() }.map_err(|e| {
            failed(
                format!("IAudioClient::Start ({}) failed", self.description),
                &e,
            )
        })
    }
}

impl Capture for Endpoint {
    /// Tops the keep-alive up and sleeps one poll. Always `true`: the caller
    /// drains whatever has arrived, which may be nothing.
    fn wait(&self, _ms: u32) -> bool {
        if let Some(keep) = &self.keep_alive {
            keep.top_up();
        }
        std::thread::sleep(POLL);
        true
    }

    fn next(&self) -> Result<Option<Raw>, Failure> {
        read_packet(&self.capture)
    }

    fn describe(&self) -> Option<&str> {
        Some(&self.description)
    }

    fn device(&self) -> Option<&str> {
        Some(&self.name)
    }

    fn stand_in(&self) -> Option<&StandIn> {
        self.stand_in.as_ref()
    }

    fn found(&self) -> Option<&MicIdentity> {
        self.found.as_ref()
    }

    fn arrival(&self) -> &'static str {
        self.arrival
    }

    /// Asks which device is right for this source now, at most once every
    /// `reattach::DEFAULT_CHECK`, and whether it is another one: a default
    /// source asks for the default of its role; a stand-in resolves the
    /// chosen microphone again, which may now be active, or found by
    /// container or name.
    fn moved(&self) -> bool {
        let Some(follow) = &self.follow else {
            return false;
        };
        if follow.checked.get().elapsed() < reattach::DEFAULT_CHECK {
            return false;
        }
        follow.checked.set(Instant::now());
        // SAFETY: the enumerator is live, on the thread that made it.
        let current = unsafe {
            follow
                .enumerator
                .GetDefaultAudioEndpoint(follow.flow, follow.role)
        }
        .ok()
        .and_then(|device| endpoint_id(&device));
        match &follow.chosen {
            None => reattach::follows_default(&follow.opened, current.as_deref()),
            Some(chosen) => {
                let resolved = resolve(&follow.enumerator, chosen);
                mic::leaves_stand_in(&follow.opened, &resolved.choice, current.as_deref())
            }
        }
    }

    fn stop(&self) {
        // SAFETY: the clients are live; stopping has no other precondition.
        let _ = unsafe { self.client.Stop() };
        if let Some(keep) = &self.keep_alive {
            // SAFETY: as above.
            let _ = unsafe { keep.client.Stop() };
        }
    }
}
