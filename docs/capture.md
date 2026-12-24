# Capture

How the own backend records: the session thread, the encoders, the audio sources and the clock they share. The *why* of the large choices is in [decisions/](decisions/README.md); the trait it sits behind is in [architecture.md](architecture.md#the-recorder-trait-boundary). The recorder never injects into the game ([0001](decisions/0001-capture-without-injection.md)).

## The session thread

The own backend holds no COM object; a session thread does.
Every D3D11, Media Foundation and WinRT object lives on one thread
(`own/win/session.rs`), initialised for the MTA, and every `Recorder` call is a
command sent there and an answer waited on. The supervisor holds the recorder in
a `Mutex<Box<dyn Recorder>>` and calls it from whatever thread it is on, which a
`Send` handle survives and an apartment-bound COM pointer does not. That thread runs in the **capture worker**, a separate process spawned only
while League runs, or for a capture check ([below](#the-capture-check)), so a driver fault in an encoder ends the worker and not the
daemon; `OwnRecorder` is the worker's client, and the channel's far end is the
worker's pipe loop ([daemon.md](daemon.md#the-capture-worker)). `prepare` is the same
pre-warm ([0009](decisions/0009-capture-worker-only-while-league-runs.md)): COM, `MFStartup`, the adapters and encoders,
`select::rank`, the D3D11 device. `start` finds the game window by class, waits
about three seconds at most for a real size and WGC's first frame, and brings
the encoders up ([how the encoders are driven](#how-the-encoders-are-driven)); a game window that is
not ready in that time is answered as not ready, and the daemon tries again
([below](#a-game-window-that-is-not-ready)); `stop` drains them, writes
the file's `mfra`, and runs the shared faststart remux; `release` ends the
worker, or, during a recording, does so after `stop`.

## A game window that is not ready

The game window can be there and not be one to record: League minimised or
alt-tabbed through the loading screen has been seen reporting a 2x2 window.
On the owner's PC (AMD Radeon RX 9070 XT, `AMDh264Encoder`, 2026-12-19) an
encoder sized from it refused every output type (`SetOutputType`, `0xC00D36B4`)
and two ranked games were not recorded.

**Decided.** The owner treats the 2x2 refusal as AMD-specific; the fix does not
depend on the vendor and nothing branches on it. For the game window (not the
capture check's own), `Recording::begin` answers *not ready*
(`StartFailure::NotReady`, `RecorderError::NotReady`) in four cases, and every
other failure stays final:

1. No window with a real size within the three seconds (`window::client_size`
   only says the window has a size at all).
2. No area to capture after the title bar is cropped and the size rounded to
   even (`status::even_size`).
3. A picture below the floor, `status::READY_FLOOR`: 640x360. This is asked
   before the first frame, the slots, the audio and the encoder, so a 2x2
   window is answered at once and not after a second.
4. No first frame from WGC.

**A choice, not a measurement.** 640x360 is the capture check's own window, the
smallest picture this backend is known to encode, including on that machine's
AMD encoder. 2x2 is known to fail there. Nothing between them was measured, and
League's smallest window size was not measured either: a game played in a window
smaller than the floor would be waited for to its end and not recorded. The
floor is applied to WGC's picture, which is real pixels, and not to
`GetClientRect`, which can be DPI-scaled in the worker.

**Unknown.** Why League's window is 2x2 without being iconic, and whether
another encoder accepts 2x2.

The supervisor retries a not-ready start every 5 s, counted from the end of the
last attempt, while the game is in progress, with no cap (`state_machine::start_retry`).
The 5 s is a choice: an attempt can hold the recorder lock and the Live Client
poll for up to three seconds, so this leaves the poll at least two in five, and
a recording starts within about six seconds of the window being ready. The retry
is driven from the Live Client poll, so it ends with the game. The window is told
once, as one `waitingForWindow` problem, with no toast; a late start records from
that point, so its markers and graph line up with its own video. If the game
ends first, nothing is stopped: it is said once, as `notStarted` ("the game
window was never ready to record"), with one notification, replacing the waiting
notice.

## Video time zero

The tick grid's origin is a
QPC read `OwnRecorder::start` takes after the session thread has said
everything is up, and hands over as the last thing before it returns. The
supervisor stamps `record_started_at` the moment `start` returns, so the file's
t = 0 and the clock every marker is placed against agree to within a return,
and the own backend needs no marker offset of its own. The doc comment on
`start` pins it.

## When the window changes size

A resize scales and does not crop ([0007](decisions/0007-a-resize-scales.md)). The video processor is a separate `Processor` type because it is also used for BGRA → NV12 (`own/win/convert.rs`). The common case, a window that never changes size,
stays a plain GPU copy: a window of the recording's own size (give or take the
odd pixel it was rounded down by) is never scaled.

**With no video processor a resize crops, and does not scale.** `scale::Fitter`
looks for the processor at the first resize. If the device has none (a machine
with no GPU, or a device made without asking for video support, below), the
log says why and the recording crops for the rest of it: a window larger than
the recording shows its top-left part, cut off at the right and bottom, and a
smaller one sits at the top-left over black. Neither is scaled or letterboxed.
This is the one case where [0007](decisions/0007-a-resize-scales.md) does not
hold, and it was already the fallback in `scale.rs`; a device without a video
processor is what reaches it.

The game window closing does not end the recording ([0008](decisions/0008-window-close-does-not-end-recording.md)).

## The faststart remux and ffmpeg

A fragmented MP4 is crash-safe but has no upfront seek index, so no player, including the review player's `<video>`, can reliably scrub it until it has an `mfra`. After every clean stop, and after a repair, the recorder runs a stream-copy remux (`ffmpeg -c copy -movflags +faststart`, lossless, it rewrites only the container index) before handing the path back. The remux maps every stream explicitly and marks track 0 as the default disposition: ffmpeg's default stream selection would keep a single audio stream and delete every stem, permanently, because the remux renames over the original.

`ffmpeg.exe` is bundled in the install's `ffmpeg\` folder beside its licence texts, downloaded as a static build, pinned and checksummed in `scripts/ffmpeg-pin.json` ([ci-and-releases.md](ci-and-releases.md#bumping-ffmpeg)). It is optional at runtime (`lib.rs` resolves it with `.ok()`), so a missing binary degrades to unseekable but still playable recordings; a download that does not match its pin fails the build. ffmpeg is a separate LGPL program: it only copies streams or reads headers, and nothing links it.

**Every ffmpeg spawn goes through `lib.rs::ffmpeg_command`**, which sets `CREATE_NO_WINDOW`. ffmpeg is a console-subsystem binary, so a GUI process spawning one would make Windows allocate an empty terminal window over the game for the length of every remux, and again each time the review player extracts a stem.

Startup recovery runs the same remux on a recovered file, after `mp4::write::repair` has cut a torn tail ([data-model.md](data-model.md#a-recording-row-outlives-the-process-that-opened-it)). A kill that lands inside a `moof` leaves a file ffmpeg refuses to open at all, so recovery cuts that half box off first.

## Encoders and defaults

- **Order.** NVENC, then AMF, then QSV, by adapter vendor. With none, the own backend falls back to Microsoft's software H.264 encoder, visibly ([0005](decisions/0005-visible-software-encoder-fallback.md)). `recorder::own::select::rank` returns it as a `SoftwareFallback` carrying the reason, and every caller puts the reason in `daemon.log` and the recording's `diagnostics_json` and shows the UI a notice about the extra CPU. `OwnRecorder` writes a `warn` line naming the encoder and the reason, and its `backend_name` (what `RecordingDiagnostics::backend` records) reads `own (software encoding: <encoder>, because <reason>)`.
- **The notice has its own field.** `Recorder::software_encoding` (the reason, or `None`; only `OwnRecorder` overrides it) reaches the UI as `CaptureStatus::software_encoding`, and carries the same reason `backend_name` gives after "because", so the notice cannot blame a missing hardware encoder under a line that says software was forced. The `warn` line is written once per decision, not once per answer, because the supervisor pre-warms on every dispatch and a warm worker answers with the status it already has. It is sticky across the client closing (`own::status::Status::software_encoding`), because Settings is usually opened after a game; only a new encoder bring-up changes it. The UI re-reads the status on each game-state edge.
- **Checked twice.** Once on the ranking and again on what was activated (`own::status::check_loaded`), so the diagnostics name the encoder the file was really made with.
- **Forcing it.** A devtools build started with `KAGE_FORCE_SOFTWARE_ENCODER=1` picks the software encoder as a `SoftwareFallback` whose reason is "forced by KAGE_FORCE_SOFTWARE_ENCODER (devtools)" (`select::choose`), so the log line, `backend_name`, the stop summary and the diagnostics are exactly a real fallback's. The daemon decides (`select::software_forced`: devtools, and exactly `1`) and hands the answer to the worker explicitly, setting the variable or removing it, so a release build neither reads it nor lets its worker inherit it. It is a way to test a path, never a setting.
- **A smaller starting pool.** A devtools build started with `KAGE_SLOT_POOL_START=<n>`, a whole number from 2 to 8, starts each recording with `n` slots instead of 8, so [the pool's growth](#frames-dropped-and-the-slot-pool) can be exercised on a machine whose encoder never falls behind. Anything else is ignored (`slots::start_override`). The daemon decides, logs a warning naming the variable when it is in force, and hands the answer to the worker explicitly, setting the variable or removing it, so a release build neither reads it nor lets its worker inherit it. A test path, never a setting.
- **The second GPU vendor is unverified.** Only NVIDIA hardware and software-only have been tried, so the AMD and Intel orderings are untested ([measurement.md](measurement.md#62-the-capture-gate)). The software path's CPU cost on the gameplay machine is in [measurement.md](measurement.md#63-the-exit-run).
- **The floor.** Build 19041 or newer (`recorder::own::select::MIN_BUILD`, pinned by a test) ([0006](decisions/0006-windows-build-19041-floor.md)). A devtools build started with `KAGE_IGNORE_OS_FLOOR=1` offers the backend below the floor, logging a warning each time (`select::floor_ignored`); a release build never reads the variable.
- **Defaults.** 1080p60, H.264 CBR at the chosen quality, 8 Mbps by default; resolution follows the game window. The quality is a setting with three levels, Smaller 5 Mbps, Standard 8 Mbps and Sharper 12 Mbps (`recorder::video`), read from `settings_kv` when each recording starts and sent to the worker in `Start`, so it applies from the next recording and never to one in progress. Only the bitrate differs between levels. The sizes Settings shows for a thirty-minute game are worked out, not measured: the video plus one 160 kbps audio track, in decimal GB, 1.2, 1.8 and 2.7.
- **H.264 and AAC specifically**, because WebView2's `<video>` decodes them natively ([0004](decisions/0004-h264-aac-fragmented-mp4.md)). Audio is one AAC track per captured source at 160 kbps, track 0 being the combined mix.

## Audio tracks

The user picks *what* to capture; the recorder writes each source to its own
MP4 audio track.

| Preset | Track 0 | Track 1 | Track 2 | Track 3 |
|---|---|---|---|---|
| Game | Game | none | none | none |
| Game + mic | Everything | Game | Mic | none |
| Game + mic + Discord | Everything | Game | Mic | Discord |
| Desktop | System audio | Game | none | none |

**Track 0 is always the combined mix.** This is the decision the rest of the
design follows from. It means a player that knows nothing about any of this,
including our own review player's `<video>` element and whatever the user
drags the file into, plays the right thing by default. Everything after
track 0 is an isolated stem, so a clip exporter written later can cut the
microphone out of a VOD recorded today. That is the whole reason the stems
exist; without it the tracks would only be a settings screen.

**Only the sources a preset names are captured.** "Game audio only" writes one
track and never opens the microphone. Recording the mic anyway "just in case"
would be cheap (~160 kbps) and useful, and it is still the wrong default: the
preset names would stop being true, and a recorder that captures your voice
when you told it not to is a bug regardless of what it does with the result.

**Game-only is one track, not two.** With a single source the combined mix and
the stem are the same signal, so the second track would be a byte-identical
duplicate. Desktop is the only two-track preset, because system audio already
contains the game, so track 1 isolates the game back out of it.

**Discord is captured as a named application, not a Discord-shaped special
case.** `AudioSourceKind::Application { exe }` takes any executable, matched by
`WINDOW_PRIORITY_EXE` rather than window title, since Discord retitles itself
to whatever channel is open, so title matching would break constantly. The same
mechanism is what a future "custom" preset needs for Spotify or anything else.


**Track switching in the review player uses ffmpeg, not the browser.**
WebView2 offers no way to select among the audio tracks of one `<video>`:
`HTMLMediaElement.audioTracks` sits behind Chromium's `AudioVideoTracks`
Blink flag, which has been at status "test" for roughly a decade with no
standards track, on an Evergreen runtime whose version we don't control.
Enabling it via `additionalBrowserArgs` would also silently replace wry's
default `--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection`.
Selecting a stem instead extracts it to a cached sidecar (`-c copy`, so tens
of megabytes rather than the multi-gigabyte video) which a hidden `<audio>`
plays against the muted video, with drift correction in the playhead loop the
player already runs. Track 0, the common case, needs none of it.

This means the review player owns a small amount of playback A/V sync. It is recoverable by reloading, over a file that already exists, rather than capture sync that would corrupt a recording, and it is confined to the review player and touches nothing on the recording path.

**Preferences.** The preset is one `settings_kv` row (`audio_preset`) holding
JSON, which is a zero-migration change ([data-model.md](data-model.md#what-lives-in-settings_kv)). Unlike `theme` it is
read and validated backend-side: a bad theme value looks wrong, a bad audio
preset changes what gets recorded, and an unreadable one falls back to
game-audio-only rather than to whatever parses. The per-recording layout is a
separate, nullable column (`recordings.audio_tracks_json`), because NULL is the
honest answer for the VODs that predate this and for anything a rescan
imported.

### The own MP4 writer

Media Foundation's MP4 sinks take one video and one audio stream, so the backend encodes with Media Foundation and **muxes with its own code**: `src-tauri/src/mp4/write.rs`, a fragmented-MP4 writer for one H.264 track and any number of AAC tracks ([0004](decisions/0004-h264-aac-fragmented-mp4.md)). It is pure Rust with no Windows calls, so it is built and tested on Linux, where the tests write files with one, two and four audio tracks and check each with ffprobe and a full ffmpeg decode.

**Every stem is in one file.** Each source is captured once and
feeds every track that sums it (`own::mix::TrackMix`): Game + mic + Discord
opens three sources and writes four AAC tracks, the mix and three stems, each
from its own mixer and its own AAC encoder, so a stem goes through exactly the
alignment and watermark its share of the mix does and is sample for sample
what that source put into it. The tracks are in the table's order above, `a:0` the
mix and the only default; `stop` reports the realised layout, every track with
its label, less any source that did not open and any stem it alone fed, and
`daemon.log`'s start line names each (`a:0 "Everything" (game + microphone)`,
`own::plan::describe`). The file is created at the first keyframe, because the
`moov` carries the SPS and PPS, and a fragment is closed before every keyframe
after it (`own::mux`), so a kill costs at most one two-second GOP.
`mp4::write::repair` finishes a killed file in Rust, cutting a torn last
fragment and writing the `mfra`: startup recovery runs it before anything
else, and so does `stop` when the capture worker died mid-recording. It refuses files it did not write.
**The faststart remux stays on a clean stop, and after a repair, for now**:
the file already has an `mfra`, but whether WebView2's `<video>` seeks such a
file has not been shown, and until it has, the review player gets the layout it
is known to scrub.

- **The file is fragmented**: a `moof` + `mdat` per keyframe
  interval, so a killed process loses at most one GOP, and an `mfra` at the
  end. `repair` truncates a killed file to its last complete fragment and
  appends the `mfra`, which is recovery with no ffmpeg in it.

### Each source is captured by the backend itself

The backend has no mixer to hand sources to, so it **captures every source itself, one thread per source**, and places each
source's packets on the video's clock with its own `clock::Aligner`
(`own::feed`). The first source is the game, which is all the **Game** preset needs:

- **Process loopback, include mode, on the game's process tree.** The capture asks for 48 kHz
  stereo float, event-driven, and goes to one AAC track at 160 kbps.
- **The root comes from `own::root`, not from a guess.** A wrong root records
  silence, not an error, so the choice is a pure function of a process
  snapshot, unit-tested against the process tree measured in [measurement.md](measurement.md#62-the-capture-gate). `game_root` prefers the
  process that owns the game window being recorded, cross-checked against the
  name `League of Legends.exe`, and falls back to the name alone (the newest,
  if a stale game is still running). `application_root` is the top of an
  application's own tree, which is what Discord needs: its audio plays
  in a helper process under the one the user started. Both keep a creation-time check, so a parent PID Windows has since reused is not taken
  for a parent.
- **A capture that cannot start costs the track, not the recording.** If the
  root cannot be found or the activation is refused, the file is video only,
  `daemon.log` says why, and `stop` reports no audio tracks, so the library
  row describes the file that exists. Losing per-app audio is preferred to losing the recording.
- **Every preset records, with every track of it.** The layout `stop` reports is the file's (`own::plan::realised_layout`): a
  source that cannot open (no microphone, Discord not running) is logged,
  dropped from every track with its stem, and the recording goes ahead
  without it; only when nothing opens is the file video only.

The other three kinds of source are mixed:

- **The microphone and the desktop come from their WASAPI endpoints**, The microphone is `eCapture`, and "Windows
  default" is `eCommunications`, exactly as the picker resolves it; a chosen microphone is resolved from the
  endpoint id the picker stored, starting with `GetDevice` ([A chosen microphone](#a-chosen-microphone)). The desktop is the
  default output in loopback, with a silent keep-alive stream so a
  quiet machine still delivers packets. Both are initialised with
  `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY`
  for 48 kHz stereo float, the format process loopback already asserts, so the
  audio engine does every rate conversion and this code has no resampler.
- **An application is process loopback on its own tree**, rooted by
  `own::root::application_root`: for Discord, the process the user started,
  not the helper that plays the sound.
- **Every source gets the same clock decision, separately.** Each has its own
  `clock::Stamper`, so its own answer to the QPC question (below), and its own
  `clock::Aligner`, so its own slips, spread through each packet. A source's
  packets are on the video's timeline before they meet any other source's.
- **The mix is `own::mix`, and it is pure.** Fixed 10 ms blocks on that
  timeline, summed, clamped to full scale, then quantised to i16 once. A block
  is mixed when every source has delivered it, or once a watermark 150 ms
  behind now has passed its end; a source with nothing for it contributes
  silence. That one rule covers a silent game (process loopback may send
  nothing), Discord's tree with nobody speaking, and a microphone unplugged
  mid-game, whose thread waits for it to come back and sends nothing
  meanwhile. No source can hold the mix,
  or the video, back, and nothing is mixed past the video written so far.
- **The Desktop preset's mix is the desktop alone.** Desktop capture already
  contains the game, so summing the game in too would play it twice; the
  game source feeds only its stem, `a:1` (`own::plan`).

Every packet is placed by its QPC stamp, the clock the video's ticks are laid on, not by a sample count that drifts away from it, and each source is held there by its own slips, spread through each packet. The sync is decided at capture, per source and per packet, in pure code with unit tests, rather than repaired in a mux afterwards. [measurement.md](measurement.md#62-the-capture-gate) has the drift measured over ten minutes. What stays unmeasured is the microphone's own drift and stamps; the log line each source writes at stop carries both.

## Capture problems

A source that fails to open or dies part-way is told to the user, and a source that was never there is not ([0011](decisions/0011-failure-shown-absence-not.md)). A chosen microphone is the exception: it is found again, stood in for or waited for, and the last two are told ([0029](decisions/0029-chosen-microphone-found-stood-in-or-waited-for.md)). The classification is `own::problem`, pure and tested; `own::problem::explain` recognises failures that are not bugs by their HRESULT (`AUDCLNT_E_DEVICE_INVALIDATED` on any source, `E_ACCESSDENIED` on the microphone only) and words them plainly. A device that comes back mid-recording is reattached by the recovery Microsoft documents, and the gap is still reported. What the user is shown, and where, is in [recording-pipeline.md](recording-pipeline.md#what-the-recording-lost-and-who-is-told).

## A chosen microphone

The setting keeps the microphone's endpoint id, and since the daemon stores it, the friendly name and container id Windows gave it then (`PKEY_Device_FriendlyName`, `PKEY_Device_ContainerId`). The daemon reads both itself and ignores any the window sent; a setting saved before this has the id alone, and the recorder reads the name and container from the endpoint's own property store when it can. `GetDevice` returns an endpoint in any state, so a stale id passes it and fails later at `Activate`; the recorder reads `IMMDevice::GetState` first.

Every open resolves the microphone the same way (`own::mic::choose`, pure): at the start, at each retry after a loss, and at each check a stand-in makes.

1. The saved endpoint, if it is active.
2. The one active capture endpoint with the same container id. The container every on-board device shares is skipped.
3. The one active capture endpoint with the same friendly name.
4. Windows default (`eCapture`, `eCommunications`) as a stand-in.
5. Waiting, when there is no default either.

Two endpoints with the same container or name are no match. A microphone found again at the start is saved as the microphone, if the setting still names the id the recording started with; one found mid-game waits for the next start. A stand-in checks every second for something better (the microphone active again, a match by container or name, or a new default) and moves to it; a microphone found again does not check, and if it is lost the reopen resolves again.

A recoverable failure at the first open (`AUDCLNT_E_DEVICE_INVALIDATED` as a device resets, say) is waited out on the schedule a loss mid-game is, and so is a chosen microphone with nothing to use. Such a source counts as opened: its track is in the file from tick 0, silent until it joins, and the start line says `waiting for <name> (<id>)`.

What the user is told: a stand-in is a `sourceSubstituted` problem, "your saved microphone <name> was not connected, so Windows default (<device>) was recorded", with the fix "Pick your microphone again in Settings → Audio.", no report request, and at most one per recording (one that begins mid-game says from when). A microphone that was not there at the start and joined, or never did, is a `sourceEnded` that says it "was not connected when the recording started" and the span it was silent from 0:00. None of them is worded "disconnected"; that word is kept for a device that went away mid-game with nothing standing in. Settings shows a saved microphone that is not among the active ones as `<name> (not connected)`. See [decision 0029](decisions/0029-chosen-microphone-found-stood-in-or-waited-for.md).

## The clock

A render endpoint in loopback carries a QPC stamp on its packets (`GetBuffer`'s `pu64QPCPosition`). **Whether a process-loopback stream's packets carry real QPC stamps is not assumed**, and it cannot be settled on a Linux box or a CI runner. **Each recording answers it for itself, from
its first packet**, and says which way it went:

- The capture asks `GetBuffer` for both positions. `clock::check_stamp` judges
  the QPC one against the counter read the moment `GetBuffer` returned: zero is
  no stamp; one more than a second old, or further in the future than the
  source allows, is not this process's counter; anything else is QPC. A
  microphone's or a process-loopback stream's stamp is in the past, so it may
  be at most 1 ms ahead, which is rounding. **The desktop's render-loopback
  stamp may be up to 50 ms ahead** (`clock::LOOPBACK_MAX_LEAD`): `GetBuffer`
  documents it as the time the device position was recorded, and a rendering
  stream's device position as the frame "currently playing through the
  speakers", while loopback copies the engine's output into the capture
  buffer alongside the render pin, before the device plays it. A box run measured it 7.5 ms ahead, which a 1 ms limit sent to device time on every recording. The device-time warning names the limit that failed and
  its value. A packet the engine itself flags
  `AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR` (WASAPI documents it for the first
  packet after a start) is placed from its arrival and does not get to
  decide: the first unflagged packet does.
- **A real stamp puts the source on QPC**, the video's clock, and the aligner
  holds it there by slipping frames. One bad stamp
  later on costs that packet's placement, stamped from its arrival instead,
  and is counted, not the recording's clock.
- **Slips are for drift, and only drift.** Each QPC packet steers by the mean
  of its last 16 errors (how far the audio written stands from where the
  packet's stamp puts it): one frame is dropped or written twice per 16
  samples of that mean, at most one frame in 48 of a packet, and the frames
  are spread through the packet, not written together. The tests hold a
  device 10,000 ppm off in either direction with no jump, gap or overlap, and
  the worst residual they leave is 86 samples (1.8 ms). The cap is about
  20,800 ppm; nothing above 10,000 ppm is claimed, because none is tested.
  Averaging is what lets a device whose stamps jitter be steered by its drift
  and not chased packet by packet.
  Audio more than 5 ms off its stamps is a step in them, not drift. A step of
  5 to 50 ms, flagged or not, **waits half a second**
  (`clock::STEP_HOLD_MS`), and is filled with silence or cut at once, and
  counted as a **jump**, only if it is still there. One that comes back first
  is counted as a step that came back, and nothing is written for it. Drift is
  still corrected while a step waits, by the error less the step. Past 50 ms
  nothing waits: the hole is filled or cut at once, as before.
  Only the recorder's own re-anchors place a packet exactly (a restarted
  source's first real stamp, the first packet after a hole in device time, a
  reopened device), as a source that joins late is. WASAPI's
  `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY` does not: it is counted, and its
  stamp is judged like any other.
  The box showed process loopback losing 10 to 50 ms of samples with nothing flagged (−600 and −1546 ppm "drift" from one step each, while the microphone in the same recordings read a few ppm), and a reconnected game's new source starting 49 ms off the old one's line (−2446 ppm and 2354 slips): real steps, filled or cut after the wait and left out of the raw figure. It also showed a headset microphone about 2000 ppm slow, which one frame per 480-frame packet cannot hold, flagged about four times a second with stamps that stepped 5 to 7 ms off the sample count and came back: placing each flagged packet exactly turned that into thousands of gaps and cuts a game.
  Waiting is safe because a packet is written only once the video has passed
  its stamped end, so a lane up to 50 ms short of its stamps still ends ahead
  of the mixer's watermark, 150 ms behind now: nothing is mixed as missing and
  nothing dropped late, and a hold writes nothing while a packet is queued.
- **What the figures mean.** `raw=` is the samples the device delivered
  against the QPC span they arrived in, plus the holes the aligner filled and
  less the frames it cut, carried across a re-anchor: it is the clock, not
  what was done to the audio, and slips do not enter it. A packet waiting out a
  step, or still being realigned, is not a sample. Slips count frames. The
  residual is measured after the whole packet is placed against where its end
  belongs, and includes packets that waited: a worst residual about the size
  of the largest step that came back is expected and is not a fault. The
  detailed stop line counts the steps past 5 ms that came back, how many began
  at a flagged packet, and the longest; if the longest is close to 500 ms, the
  wait is too short. Every endpoint's open line logs the engine's shared-mode
  mix format (`GetMixFormat`), for example `16000 Hz, 1 channel(s)`. That is
  the engine's format, not necessarily the hardware's rate.
- **Otherwise the source goes to device time** for the rest of the recording
  (`clock::DeviceTimeline`): anchored once, at the first packet's arrival less
  its own length, and then stamped from the sample count. Nothing is slipped,
  so the file carries the device's raw drift, which for the endpoint measured
  above was −0.2 ppm, a quarter of a millisecond over ten minutes. A packet
  arriving more than 100 ms after the count says it should is a stream that
  stopped, not drift: the timeline re-anchors there and the gap is silence.
- `daemon.log` has one line at the first packet, `game audio clock qpc` or
  `game audio clock device` with both raw positions, and one at stop with the
  raw ppm (QPC mode only, since device mode has nothing to measure against),
  the slips, the gaps and the holds. Those two lines are what the box reads
  ([measurement.md](measurement.md#63-the-exit-run)).
- **Every source answers it for itself**, the same way: the
  microphone and the desktop from their endpoints, an application by process
  loopback. Each writes its own pair of lines, named for the source
  (`microphone audio clock …`, `desktop audio clock …`,
  `Discord.exe audio clock …`), and a mix of a QPC source and a device-time
  one is fine: each is on the video's timeline before the two are summed.

**A silent target may send nothing.** A render endpoint in loopback delivers continuously once something keeps it running; a process-loopback stream is not guaranteed to be fed while the game is quiet. The mixer holds every source with silence (`own::mix`): a block no packet has come for is mixed as silence once a
watermark 150 ms behind now has passed it, and each source's feed is held
with silence to the same point, so the muxer is never left waiting on the
audio, and a packet that resumes after it lands where its stamp says, with
the gap filled.


## How the encoders are driven

Media Foundation's sink writer holds one audio stream, so the backend does not use it. It chooses the encoder, converts BGRA to NV12, feeds the encoders and writes the file itself (`own/win/output.rs` holds them together):

- **BGRA → NV12 on the GPU**, by the D3D11 video processor used for scaling (`scale::Processor`), told the input is full-range RGB and the output
  **BT.709 studio range** (`ID3D11VideoContext1`'s DXGI colour spaces, or the
  older bitfield). Left to the driver, the range is its choice, and the wrong
  one is a picture that is washed out or crushed. Once per new frame, not per
  tick: a repeated frame is the same NV12 again.
- **The H.264 MFT, activated directly**: enumerated with `MFTEnumEx` and
  chosen by `select::rank` exactly as before, then found again and activated
  for each recording (an activation object hands out the same transform until
  it is shut down, which a hardware encoder's is after every recording, to
  free its session).
- **Asynchronous or synchronous, as the transform declares.** A hardware MFT
  (`MF_TRANSFORM_ASYNC`) is unlocked with `MF_TRANSFORM_ASYNC_UNLOCK`, given
  the session's device with `MFT_MESSAGE_SET_D3D_MANAGER` when it is
  D3D11-aware, and fed the NV12 texture itself, wrapped by
  `MFCreateDXGISurfaceBuffer` in a tracked sample so the slot knows when the
  encoder lets go of it. It is driven by its events: the cadence loop polls
  them without blocking on every pass, and `own::mft::AsyncPump` spends one
  `METransformNeedInput` per frame and makes one `ProcessOutput` per
  `METransformHaveOutput`, queueing frames that arrive with no request (two
  seconds' worth at most; beyond that the encoder has stopped, and the
  recording ends with what it has). Microsoft's software MFT is synchronous:
  `ProcessInput`, then `ProcessOutput` until it wants more, fed NV12 in system
  memory.
- **`ICodecAPI`**: CBR at the chosen bitrate (5, 8 or 12 Mbps), a GOP of 120, low-latency mode and **no
  B-frames**, so the output order is the presentation order. A property an
  encoder refuses is logged in the start line, not fatal. Keyframes are read
  from `MFSampleExtension_CleanPoint`; the SPS and PPS from the first keyframe,
  or from `MF_MT_MPEG_SEQUENCE_HEADER` for an encoder that does not put them
  in-band. The media types carry BT.709 studio range too, so the stream's VUI
  says what the conversion did.
- **One AAC MFT per written track**, synchronous, 160 kbps, 48 kHz stereo,
  `MF_MT_AAC_PAYLOAD_TYPE` 0 (raw frames, which is what `mp4a` carries).
- **`status::check_loaded` still checks what was activated** against the ranking ([Encoders and defaults](#encoders-and-defaults)), from the transform's own attributes.

**A device the adapter refused with video support is asked for again without
it, for the software encoder only.** `session::bring_up` asks for devices in
the order `select::next_device` gives: the chosen adapter with video support,
then the same adapter without it, then WARP without it. The hardware path asks
once, with video support, and fails with the adapter's error as before. The
first request is the one a GPU with a video processor keeps, so it still scales
and converts on the GPU. What was asked is not what the device has: whether
there is a video processor is found on the device, by `convert.rs` (which falls
back to the CPU conversion) and `scale.rs` (which falls back to the crop). The
capture worker's log (`worker.log`) has the line, "own backend warm: capture on
<device>", which names a device made without asking for video support and gives
each refusal with its error, followed by a warning saying what then happens. The
start line, which `daemon.log` has a copy of, ends the device name with
"(video support not asked for)". The backend's name and the recording's
diagnostics do not change.

**Where there is no video processor, the CPU converts.** The hosted CI runner
has WARP and the Basic Render Driver, neither of which offers the D3D11 video
DDI, and the software MFT reads system memory anyway, so `convert.rs` reads
the BGRA slot back and converts it with `own::nv12` (the same matrix and range,
unit-tested on Linux). That is what a GPU-less machine does for real, and it is
what lets CI run the whole software path end to end: a WARP device, a
synthetic frame, the synchronous H.264 MFT and three AAC MFTs into a
four-track file, read back with `mp4::summarize` (`own/win/tests.rs`). The
four-track file is left for the CI job, which uploads a frame from it, and the
tests also decode every stream of each encoder test's file, with the staged
ffmpeg that the gate step puts on `PATH`. The window test,
`own_backend_records_a_window`, records a real window through a worker. It stays
`#[ignore]`d, because a developer's machine may have no desktop, and CI's
`test` job runs it in a step after the gate, through
`scripts/window-capture-runs.ps1`, with the software encoder forced
([ci-and-releases.md](ci-and-releases.md#the-window-test-runs-in-ci)). On the
runner the backend comes up on a Basic Render Driver device made without asking
for video support, and converts on the CPU. The test never changes its window's
size, so it shows the CPU conversion on the backend's own device and does not
show the crop.
The asynchronous hardware path cannot run on a runner; its test is `#[ignore]`d
and runs on the box.

**Not yet measured**: whether NVENC's MFT honours every `ICodecAPI` property (the start line says which it refused), and the AAC encoder's priming delay, which the file does not compensate with an edit list.


## The summary lines

The own backend (`recorder/own/`) logs a great deal as it goes: the
warm-up, the WGC border, each source's root and clock, and at stop each
source's clock stats and the mix. Those detailed lines stay, because they are
what the verification rows ask to have pasted. But judging a run from them
means reading a dozen lines, so the session also writes **one line at start
and one at stop** that sum it up, and a third for the remux. The rendering is pure (`own::stats`), and the session only fills its
structs with counters it already had, plus two it did not.

**Which log holds which line.** The session runs in the capture worker, so the
start and stop lines are logged there, in `worker.log`, beside the detailed
lines they sum up. The worker also sends each line back to the daemon, in the
`Started` and `Stopped` replies (`summary`, an optional field, so no protocol
version bump: each side reads the other's messages with or without it), and
`OwnRecorder` logs a copy in `daemon.log`, which is where people look first.
The remux line is the daemon's alone, because the daemon does the remux. A
worker that dies before it answers `Stop` leaves its stop line nowhere;
`daemon.log` then has the death, with the exit code, instead.

The values below show the shape and are not a measurement:

```text
[recorder] own: recording 2026-09-26_12-00-00.mp4: 1920x1080 from NVIDIA GeForce RTX 3070, encoder NVIDIA H.264 Encoder MFT [VEN_10DE] (hardware), sources: game=PID 4242 (the game window's owner, named League of Legends.exe), microphone=default, Discord.exe=left out (no Discord.exe process is running); tracks: Everything
[recorder] own: stopped 2026-09-26_12-00-00.mp4: 1800.000 s, 108000 ticks, 0.41% repeated, worst tick 0.62 f late, 432700 frames from WGC, 0 dropped (no free slot), 0 skipped, pool 8 slots (at most 5 busy); per source: game clock=qpc raw=-12.35 ppm slips=7 gaps=0 holds=3, microphone clock=device slips=0 gaps=1 holds=0; mix clipped 0; 1836.0 MB; 900 fragments; finalize ok
[recorder] own: remux 2026-09-26_12-00-00.mp4: ok in 812 ms
```

**Start.** The file, the encoded size, the adapter the capture runs on, the
encoder actually activated (after `status::check_loaded`, so a
substitution shows) and whether it is hardware or the **software fallback,
with the reason**. Then every source the plan named: what it opened
(`PID <n> (<how the root was chosen>)` for a process-loopback source,
the device and its endpoint id for the microphone (`the configured microphone, <name> (<id>)`, a device found again, `Windows default, <name> (<id>), in place of the configured <name> (<id>)`, or `waiting for <name> (<id>)`), `default output`
for the desktop), `left out (<why>)` for one that was not there to capture
(Discord not running, no microphone plugged in), or `failed (<why>)` for one
that was there and would not open; and the labels of the tracks the file
holds, or `none (video only)`. The split is failure against absence ([0011](decisions/0011-failure-shown-absence-not.md)): an absence is logged at `INFO`.

**Stop.** The video first: its length (ticks over 60 fps), the ticks written,
the share that **repeated** the tick before because no new picture had arrived
(a static or minimised window, or capture falling behind), and the **worst
lateness** of any tick, in frames: how long after its own time it was written.
Those two are counted for this line (`stats::Cadence`); nothing counted them
before. Then the frame totals (`own::pacing`): the **frames WGC delivered**,
those **dropped because no slot was free**, those the fitter **skipped**, the
**pool** the recording ended on and the **most slots busy** at once. What each
means, and how to read them, is [below](#frames-dropped-and-the-slot-pool).
Then per source, from its aligner: the clock it ran on, the raw drift
in ppm (QPC clock only: on the device clock the audio is stamped from its own
sample count, so there is nothing to compare, and it is left out rather than
printed as a meaningless number), slips (frames dropped or repeated, spread through
their packets, to hold it on QPC), gaps (holes filled with silence at once: over
50 ms, at a re-anchor, or a step that held), `jumps=N` when there were any
(steps that held half a second, flagged or not), holds (silence
written because the source was quiet), and `ended early` for one whose capture
died before the recording did. Then the samples the mix clipped, the file's
size after the finalize, the **fragments** the file was closed with, and
whether the finalize succeeded. A video-only recording says `no audio`; one
that wrote nothing says `no ticks written`.

**The fragment count** is the number the writer made: `own::mux` closes one per GOP and counts them. The line leaves it out only when the finalize failed before the file was closed.

**The remux is its own line** because it happens in a different process. The
worker finalizes the file and logs the stop line before it answers; the daemon
remuxes afterwards, once the answer is in. Holding the stop line back until
the remux was done would mean the worker's copy could not have it, and the
two logs would disagree. The remux line says `ok in <ms> ms`,
`failed in <ms> ms, kept unseekable` (the existing warning beside it carries
ffmpeg's error), or `skipped` when there is no ffmpeg to run. When the worker
did not close the file itself (it died, or its finalize failed), the daemon
runs `mp4::write::repair` first, and the same line says so before the
remux result: `repaired first (<n> whole fragments kept, <b> torn bytes
cut), then ok in <ms> ms`, or `not repaired (<why>), then …`.

## Frames dropped and the slot pool

A tick that finds no new picture repeats the one before, which the stop line counts as `repeated`. That is a symptom with more than one cause, and the session counts what tells them apart (`own::pacing`, plain counters, tested on every host).

**What is counted.** Per window of 10 s, from the recording's origin:

| Figure | What it is |
|---|---|
| `WGC delivered` | Frames WGC handed over, **including** ones a newer frame replaced in the same pass. |
| `longest gap` | The longest time between two delivered frames' `SystemRelativeTime`. Not printed for a window with fewer than two frames; a window with none says `WGC delivered no frame`. |
| `placed` | Frames copied into a slot. |
| `no free slot` | Frames dropped because every slot was held. |
| `skipped` | Frames the fitter did not place (a window too small to place). |
| `ticks`, `repeated` | Ticks written, and those that repeated the tick before **while the game window was there**. Ticks written while it was gone are named apart (`ticks with the game window gone, not counted`) and never judged: every game ends with seconds of black. |
| `worst tick` | The most any tick was written after its own time, in frames. A growth that cost the cadence something shows here. |
| `slots busy at most`, `of` | The most slots the encoder held at once, and the pool's size. |
| `encoder queue at most` | The deepest the hardware encoder's frame queue was. |

**When a line is logged.** A window whose `repeated` is more than 5% of its ticks gets one line; the first window after a run of them gets one `frames back to normal` line; a run the stop cut short says `the recording ended during a run` instead. A recording with none logs nothing new. The background measured so far is 1.35 to 3.1% ([measurement.md](measurement.md#62-the-capture-gate)). At most 360 window lines are logged in a recording (an hour of windows), and the last says so. The 5% and the 360 are proposals, not measurements. A line at the very end of a recording whose window was gone for part of it is the game closing.

**How to read them.** Delivered is **not** placed + no free slot + skipped: the rest are frames a newer one replaced in the same pass, which lose nothing. Several frames arrive per tick (a game at 240 fps against 60 ticks), so a frame without a slot is **not** a repeated tick either.

- *The game, WGC or the compositor sent fewer*: repeated ticks with `delivered` low (below the tick rate) and `no free slot` 0. A low delivered figure cannot tell which of the three it was. Whether a cursor-only change produces a frame is unverified, and WGC's own two-buffer pool can drop frames before the recorder sees them.
- *The recorder dropped them*: repeated ticks while `delivered` stays high and `no free slot` is above zero. The pool is exhausted when **one slot fewer than its size** is busy, because the slot the next tick shows is not busy until it is written.
- *The encoder was slow*: a deep `encoder queue`, with or without free slots. The pool cannot help an encoder that has stalled; it reaches its cap and stops there.
- *The session thread was late*: `worst tick` above a frame.

**The delivered rate is a floor on the game's own rate.** The recorder never injects into the game, so League's frame rate is read from outside it: by WGC's frames and their `SystemRelativeTime`. Windows composites at most what the monitor refreshes, and the game's rate can be higher. It is a floor also because it assumes every frame carries a new picture, and a cursor-only change may produce one.

**How the pool grows.** A recording starts with 8 slots (`slots::START`). A frame that finds none free is dropped and counted, and **after the due tick has been written** the pool grows by 4 (`slots::STEP`): the BGRA slot textures and the hardware encoder's per-slot NV12 textures together, or neither. Each growth logs `slot pool grown from 8 to 12 (cap 26) in 0.4 ms`; the time is that of the create calls. Whether a driver commits the memory at creation or at first use is unverified, so that time may not be the whole cost, and the window line's `worst tick` is what shows whether the cadence paid for it. Nothing is logged for a dropped frame once the pool is at its cap. A growth that fails sets the cap to the pool's size, logs one warning and leaves the recording going.

**Where it stops.** At `clamp(dedicated video memory / 32 / bytes per slot, 8, 32)`, where a slot costs its BGRA texture (width x height x 4) plus, with texture input, its NV12 texture (width x height x 3/2), and the dedicated memory is DXGI's `DedicatedVideoMemory` for the adapter the device is on (0 on WARP). The start line gives the real figures: `slot pool 8, may grow to N (dedicated video memory X MB, Y MB a slot)`. A card reports somewhat less than its nominal size, so no card's cap is stated here. An adapter with little dedicated memory, which includes integrated graphics, stays at 8. Only a hardware encoder's texture input can grow the pool: with system-memory input (the software encoder) no slot is ever held, and the start line says the pool stays at 8.

**It never shrinks** during a recording, and the next recording starts at 8 again. The step, the cap and the 1/32 share are proposals; what a growth costs mid-game is unknown until it is measured on a machine with a hardware encoder.

## The capture check

Settings → Capture → "Capture check" runs `capture_check`: about ten seconds of
a test window recorded with the encoder, the video level and the audio sources
the current settings would use for a game, with no game running. It is what the
release checklist's first step runs ([windows-verification.md](windows-verification.md)).

**Who opens the window.** The capture worker, not the window process and not
the daemon: the daemon owns capture, the window never links it. `Request::Check`
(protocol 3) gives the worker the file's path, the audio plan, the video
parameters and the seconds; `win/host.rs::check` opens the window
(`win/check_window.rs`, class `KageCaptureCheck`, a 640 x 360 overlapped window shown
without activation, repainted at about 30 Hz so WGC keeps sending frames),
starts a recording with `Target::Check(hwnd)`, reads the performance counter for
the origin itself, sleeps, stops, and answers `Reply::Checked` with what it
counted. Nothing looks for a game in a check: a window that is lost is a video
problem, and the audio is never restarted on another process. The check's
"game" audio source captures the worker's own process, which is what
`process_loopback_activates` does.

**The worker's lifetime.** With no client open the daemon brings a worker up for
the check and, if the state is `Idle` afterwards, releases it, by the
supervisor's own rule (`Supervisor::with_recorder_and_state`); with the League
client open the worker is left warm for the next game. `OwnRecorder::capture_check`
never ends a worker itself, except through `Worker::ask`'s failure path, which
kills and reaps one that did not answer.

**What waits.** The command holds the recorder lock for its whole length, about
fifteen seconds. A game whose start lands in that time starts when the check
ends. `sync_capture_backend` takes the recorder at the end of every dispatch, so
the lockfile watch, the gameflow watch and the Live Client poll each park on
their first event; `is_recording`, `get_capture_status`, the dev health view, the
update gate, `quit_recorder` and the release at exit wait too, so a quit or an
install during a check waits for it. The daemon's RPC serves one connection's
requests in order and forwards no event while one is answered, so the window's
other calls and events wait as they do for `backfill_match_metadata`.

**The refusal.** `capture_check::admit` decides it while the recorder is held:
allowed only in `Idle` and `ClientRunning` with nothing recording. A game that is
starting or being recorded is refused as an answer (`Refused { reason }`), not an
error, and nothing is touched.

**What "signal" means.** An endpoint source (the microphone, the desktop) with no
packets in the ten seconds is a problem; with a peak of at least 0.001 of full
scale (-60 dBFS) it is "signal present"; anything else is **Quiet**, working but
nothing was playing or said, and never a problem. The −60 dBFS figure is a
choice, not a measurement. A process-loopback source (the game, an application)
that opened is OK on activation alone: nothing in a check plays sound. A source
that is not there (the application is not running, no microphone is connected)
and a chosen microphone that is waited for are **Absent**, not a problem. A
microphone that another device stood in for is a note.

**The file.** `%TEMP%/<identifier>-capture-check/check-<ms>-<n>/check-<ms>-<n>.mp4`, a
folder of each check's own inside this build's own folder (`kage` and `kage-dev` differ), never under the recordings folder, so
reconcile, adoption, retention and uploads never see it. A guard removes the
file and then the folder on every path, a panic included, after the recorder's
call has returned (a worker killed on a timeout is reaped by then). The daemon
also clears the folder's `check-*` files and folders (their `.mp4` files only) once at start, which covers a
daemon killed mid-check. The summary of the file is read with `mp4::read`, then
the file is deleted, then `judge` reports it. A check adds no recording row, no
upload row and no retention entry, and changes no setting: a microphone found
again under another id is reported and not saved.

**What is stored.** The last report, as JSON in `settings_kv` under `captureCheck`,
written by the daemon only, with the app version, the level and bitrate and the
audio preset; `get_capture_check` reads it, the card shows it on every visit and
the daemon writes a summary to `daemon.log`. No table changes.

**What it does not prove.** The game's own window and its size, the recordings
folder, and that a game is recorded. A real game is still the release check's
second step. On the hosted runner it also cannot show any audio source opening
or the hardware encoder; `the_capture_check_records_its_own_window` runs in its
own CI step with the software encoder forced.
