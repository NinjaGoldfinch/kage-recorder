# Architecture

How the pieces fit together, what owns what, and where a given behaviour
lives in the tree. Start here; [recording-pipeline.md](recording-pipeline.md)
then walks the runtime path end to end.

For the *reasoning* behind these choices: why this capture path, why no injection, why
Tauri: read [decisions/](decisions/README.md). This file describes the
shape; those defend it.

---

## The whole system at a glance

One process, two windows, three external interfaces (two local HTTP APIs and
the filesystem).

```mermaid
flowchart TB
    subgraph League["League of Legends (external)"]
        LCU["LCU API<br/>127.0.0.1, port from lockfile<br/>HTTP Basic auth"]
        LIVE["Live Client Data API<br/>127.0.0.1:2999<br/>no auth, in-game only"]
    end

    subgraph App["Kage (single Tauri v2 process)"]
        direction TB
        subgraph Rust["Rust core"]
            SUP["state_machine::Supervisor<br/><small>async orchestration</small>"]
            SM["state_machine::StateMachine<br/><small>pure transitions</small>"]
            LCUC["lcu::<br/>lockfile · gameflow · match_data"]
            LC["live_client::<br/>client · poller · events"]
            REC["recorder::Recorder<br/><small>trait</small>"]
            DB["db::Db<br/><small>SQLite + migrations</small>"]
            RET["retention::<br/><small>size / age policy</small>"]
        end
        subgraph Web["WebView2 / WKWebView frontend"]
            MAIN["index.html<br/>library · review · settings"]
            DEV["dev.html<br/><small>dev portal, feature-gated</small>"]
        end
    end

    subgraph Disk["Disk"]
        MP4["recordings/*.mp4"]
        SQLITE["library.sqlite"]
    end

    LCU -->|"phase, match summary"| LCUC
    LIVE -->|"allgamedata @ 1 Hz"| LC
    LCUC --> SUP
    LC --> SUP
    SUP <--> SM
    SUP --> REC
    SUP --> DB
    SUP --> RET
    REC --> MP4
    DB --> SQLITE
    RET --> MP4
    RET --> SQLITE
    MAIN <-->|"Tauri invoke"| Rust
    DEV <-->|"dev_* invoke"| Rust
    MP4 -->|"asset protocol"| MAIN
```

## Rust module map

| Module | Owns | Key entry points |
|---|---|---|
| `lcu/lockfile.rs` | Finding the running client and its credentials | `discover`, `watch` |
| `lcu/gameflow.rs` | Phase changes (WebSocket, polling fallback), and which game is running | `watch`, `fetch_session` |
| `lcu/match_data.rs` | Post-game summary from the end-of-game block, then match history (win, KDA, champion id, queue, role, patch) | `fetch_match_summary` |
| `lcu/champions.rs` | Champion id → display name, from the client's asset store, cached per client session | `champion_name` |
| `lcu/client.rs` | HTTPS + Basic auth against the client's self-signed cert | `LcuHttpClient` |
| `live_client/client.rs` | Port 2999 HTTPS client | `fetch_all_game_data` |
| `live_client/poller.rs` | 1 Hz poll loop with exponential backoff (cap 10 s) | `watch` |
| `live_client/events.rs` | Snapshot → markers, team-advantage samples, the match summary, video-time alignment, and when the game's start is proven | `MarkerTracker`, `TimeAlignment`, `AlignmentTracker`, `team_diff`, `self_summary` |
| `game_start.rs` | Where the game starts in a recording: the first three readings of a clock running at about real speed. Pure ([recording-pipeline.md](recording-pipeline.md#timestamp-alignment)) | `measure`, `run_start`, `words` |
| `state_machine/machine.rs` | The pure `(state, event) → (state, actions)` function | `StateMachine::handle` |
| `state_machine/finalize.rs` | What a finalize writes, decided from what the stop produced: pure, no clock, file or lock | `decide` |
| `state_machine/supervisor.rs` | Spawning/aborting watchers, driving the recorder, finalizing | `Supervisor` |
| `recorder/mod.rs` | The `Recorder` trait and its config/error types | `Recorder`, `RecordConfig` |
| `recorder/mod.rs` (`CaptureStatus`) | What Settings and the client card show about capture: the live backend, why it is encoding in software, why it cannot run here | `CaptureStatus`, `Recorder::unavailable` |
| `recorder/window.rs` | Finding the League game window and its client size | `find_by_class`, `client_size` |
| `recorder/own/` | Option B (WGC → D3D11 → Media Foundation), **the only backend**, on Windows build 19041+: the game window's video and every source the audio preset names (the game by process loopback; the microphone, the desktop and applications), every track of the preset's layout, the mix and each stem, in one file: the encoder MFTs driven directly, the file written by `mp4::write` | `OwnRecorder` |
| `recorder/own/clock.rs` | The video tick grid on QPC, and placing audio packets on it: drift measured and corrected by slipping frames, a step the stamps show, flagged or not, filled or cut once it has held half a second, or trusted from the device count when a source has no QPC stamps. Which of the two a source gets is decided from its first packet's stamp | `tick_time`, `ticks_due`, `Aligner`, `check_stamp`, `Stamper`, `DeviceTimeline` |
| `recorder/own/feed.rs` | One audio source's packets through its own `Aligner` into the mixer: never past the video, held with silence to the mixer's watermark while the source is quiet, padded to the last tick at stop | `Feed`, `Packet` |
| `recorder/own/fit.rs` | Where a frame from a resized game window goes in the fixed-size output: scaled with its aspect kept, centred, black around it, even dimensions and offsets; which part of a frame is the picture (a Windowed game's title bar and borders measured as insets and cropped off, the whole frame otherwise); and whether a frame is copied, scaled or skipped | `letterbox`, `client_insets`, `source_rect`, `place`, `Placement` |
| `recorder/own/mft.rs` | The bookkeeping of an asynchronous (hardware) encoder MFT: a `NeedInput` is one credit for one `ProcessInput`, a `HaveOutput` one `ProcessOutput` owed, frames that arrive with no credit wait in a bounded queue, and the drain ends on `DrainComplete` | `AsyncPump`, `Event` |
| `recorder/own/mix.rs` | Each written track: its sources' aligned streams summed in fixed 10 ms blocks, clamped, then i16. A block is mixed once every source has delivered it or a watermark 150 ms behind now has passed it, so a silent, missing or unplugged source is silence and never a stall; never past the video, and ended on the last tick. `TrackMix` is every track of a layout, each source's packets copied to every track that sums it, so a stem is a mix of one (#239) | `Mixer`, `Mixdown`, `TrackMix`, `LATENCY` |
| `recorder/own/mux.rs` | Encoded samples into the file through `mp4::write`: created at the first keyframe (whose SPS and PPS the `moov` needs), 100 ns times to 90 kHz and to each AAC track's rate, a video frame held until the next gives its duration, and a fragment closed before every keyframe after the first | `Mux`, `to_timescale`, `flush_before` |
| `recorder/own/nv12.rs` | BGRA to NV12 on the CPU, BT.709 studio range, for a device with no video processor (the CI runner, a GPU-less VM) | `bgra_to_nv12`, `frame_len` |
| `recorder/own/pcm.rs` | Endpoint sample formats to stereo f32 for the mixer (or i16), and the mix back to i16 | `to_stereo_f32`, `f32_to_i16` |
| `recorder/own/problem.rs` | Which capture outcomes are failures to tell the user about (#10): a source lost while *finding* what to capture is an absence (Discord not running, no microphone), except the game; one lost while *opening* it, or that stops part-way, is a failure; so is an early end of the whole recording. `explain` recognises the failures that are the user's or the machine's doing (a device disconnected, the microphone blocked in privacy settings) and says them plainly, without a report request (#296). `SourceError` carries the stage from `own/win/audio`; `outages` names the spans a lost device was silent for | `is_failure`, `not_opened`, `ended`, `explain`, `outages`, `stop_problem`, `SourceError`, `Stage` |
| `recorder/own/reattach.rs` | What a microphone or desktop source does when its device goes away mid-recording (#298): which HRESULTs are waited out (`AUDCLNT_E_DEVICE_INVALIDATED`, `_SERVICE_NOT_RUNNING`, `_RESOURCES_INVALIDATED`), when the next reopen is due, whether a "Windows default" source moves to a new default, and how long each gap was | `recoverable`, `Retry`, `follows_default`, `Outage`, `silent_for` |
| `recorder/own/plan.rs` | A preset's `AudioLayout` to a `CapturePlan`: the sources to open, each once, and what each written track sums (every track since #239; the Desktop mix is the desktop alone, and the game feeds only its stem). `realised_layout` drops a source that failed to open with its stem and reindexes, so `stop` reports the file that exists; `describe` is how the log names each track (`a:0 "Everything" (game + microphone)`) | `plan`, `CapturePlan`, `realised_layout`, `describe`, `TRACKS_WRITTEN` |
| `recorder/own/root.rs` | Which process tree a process-loopback capture targets, from a process snapshot: the game (the window's owner, checked against `League of Legends.exe`), or the top of an application's tree (Discord, since #238). Reused parent PIDs are caught by creation time | `game_root`, `application_root` |
| `recorder/own/select.rs` | Which H.264 encoder: hardware by adapter vendor (NVIDIA → AMD → Intel), the software MFT only as a marked fallback; the Windows build floor (19041, OBS's, untested on Windows 10) and its devtools-only override; a preset's checked audio layout (every preset since #238) | `rank`, `Choice`, `availability`, `floor_ignored`, `audio_layout` |
| `recorder/own/stats.rs` | The session summary, logged by the worker in `worker.log` and copied into `daemon.log` from its `Started`/`Stopped` replies: one line at start (size, adapter, encoder and whether it is the software fallback, each source's root, or why it was left out or failed, the tracks), one at stop (ticks, repeated ticks, the worst late tick, each source's clock, raw ppm, slips, gaps and holds, clipping, size, fragments, finalize), and one for the repair and the remux, rendered from plain counters ([daemon.md](daemon.md#logging)) | `render_start`, `render_stop`, `render_remux`, `Cadence` |
| `recorder/own/status.rs` | The even frame size, whether the encoder that was activated is the one `rank` chose, and the backend's name (`own (ready: …)`, `own (software encoding: …)`, `own (unavailable: …)`) | `even_size`, `check_loaded`, `Status` |
| `recorder/own/win/` | Everything that calls Windows, and the only part of `own/` gated to it: the adapters and D3D11 device, the WGC capture with its border off, `scale` (frames into the fixed-size slots: a copy, or the D3D11 video processor when the window has been resized; the same processor, told BT.709 studio range, does `convert`'s BGRA → NV12), the process table, one thread per audio source (the game and applications by process loopback, include mode; the microphone and the desktop from their endpoints, the desktop with a silent keep-alive; all 48 kHz stereo float), every track's mix (`audio::AudioTracks`), the encoders driven directly (`h264`: the H.264 MFT, asynchronous or synchronous as it declares, CBR at the chosen level's bitrate (8 Mbps by default), GOP 120, low latency, no B-frames, textures in where it is D3D11-aware; `aac`: an AAC MFT per track, 160 kbps), `output` (frames, encoders and the `own::mux` file together), and the session thread that owns them, which runs in the capture worker (`host`: the session as the worker's `Host`). `OwnRecorder` is the daemon's thin client of that worker, and repairs the file of a worker that died | `OwnRecorder`, `session::run`, `host::SessionHost`, `audio::start`, `audio::AudioTracks`, `h264::VideoEncoder`, `aac::AacEncoder`, `convert::Frames`, `output::Output`, `scale::Processor`, `scale::Fitter` |
| `recorder/own/worker/` | The capture worker, `kage --capture-worker` (#241): the process the session thread runs in, spawned only while League runs, or for a capture check. The line protocol both sides share, the worker's loop (EOF is a shutdown), the pure lifetime rule, and the daemon's client with its timeouts, which puts the worker in a `recorder::job` | `run`, `protocol::{Request, Reply}`, `serve::serve`, `lifetime::Lifetime`, `client::Worker` |
| `recorder/job.rs` | The kill-on-close job object the backend puts its capture worker in, so a daemon that dies takes it along (#241, #307). The backend hands over its `Child` | `Job::contain` |
| `recorder/problem.rs` | What a recording lost to a capture failure, backend-agnostic: the `CaptureProblem` enum that crosses the worker's pipe, `RecordingOutput`, the `captureProblems` event and `diagnostics_json`, and the words of the daemon's notification for it ([decision 0011](decisions/0011-failure-shown-absence-not.md)) | `CaptureProblem`, `notification`, `refused_message`, `windows_build` |
| `recorder/stub.rs` | Non-Windows dev backend that copies a fixture MP4 | `StubRecorder` |
| `recorder/remux.rs` | The faststart remux, a `-c copy` through `ffmpeg_command` that moves the index to the front so a fragmented file scrubs. Shared by the backend's `stop` and startup recovery; the argument list is pure. Any failure, the final replace included, deletes `<stem>.faststart.tmp` (#307) | `faststart_args`, `remux_faststart` |
| `mp4/read.rs` | Reading an MP4's top-level boxes directly, no ffmpeg: fragmented or not, how many whole fragments, how many audio tracks, and what a kill cut short | `summarize`, `Summary` |
| `mp4/media.rs` | What the boxes say about the streams, read with every length bounded and never `mdat`: brands, `moov` and first `mdat` positions, fragmentation, durations, and for each track its handler, sample entry, frame size and sample count and bytes from `stsz`. Facts only; `cloud::preflight` judges | `read`, `Media`, `TrackFacts` |
| `mp4/write.rs` | The own backend's fragmented-MP4 muxer: one H.264 track and any number of AAC tracks, a `moof`+`mdat` per flush, an `mfra` at the end, and `repair` for a killed file. Pure Rust, no ffmpeg. Written through by the own backend's `own::mux` since #239, and `repair` is what startup recovery and a dead worker's `stop` run first ([capture.md](capture.md#audio-tracks)) | `Writer`, `Track`, `repair` |
| `ddragon.rs` | Champion, item, spell and rune art from Data Dragon, fetched on first use and cached on disk | `champion_icon`, `resolve_icons` |
| `cdragon.rs` | Position icons from Community Dragon, the one kind of art Data Dragon lacks: pinned to Data Dragon's patch, reduced to their lit shapes, cached on disk | `position_icon` |
| `cloud/account/` | The device account: `Account` (link with a code, in `code.rs` with its pure poll decision, device name and address rule, or with a pasted token in a devtools build; unlink, status, `status_without_asking` from the queue's cache, `delete_vod`, and the rule that a 401 unlinks once), the `TokenStore` trait with its in-memory store, and `credential_manager.rs`, the Windows Credential Manager store; and the account key (the linked address and the `user.id` of `/v1/me`, held in memory under the link it was read under) with `owner`, the pure decision of whose a row is ([daemon.md](daemon.md#the-device-account)) | `Account`, `CloudStatus`, `owner` |
| `db/mod.rs` | The database module's front door: `Db`, `DbError`, `init`, the pool wiring and the re-exports of the row types | `Db`, `DbError` |
| `db/migrations.rs` | The schema as an ordered list of migrations, appended to and never edited | `MIGRATIONS` |
| `db/recordings.rs` | Recordings: the row and input types, and the queries that insert, finish, patch, read and delete them | `NewRecording`, `RecordingRow`, `MatchMetadata`, `LiveMatch` |
| `db/markers_samples.rs` | Markers and the 1 Hz samples: the types and their queries | `NewMarker`, `NewSample`, `MarkerRow`, `SampleRow` |
| `db/backup.rs` | The copy made before a migration: whether to make one, which to delete, and making it | `before_migrating`, `prune`, `folder` |
| `db/settings.rs` | The `settings_kv` store: UI preferences and the audio preset | `get_ui_prefs`, `set_ui_pref`, `get_audio_preset` |
| `db/retention.rs` | The retention policy and the disk-usage total, over the single-row `settings` table | `RetentionPolicy` |
| `db/settle_states.rs` | The settle step states of a recording and the rule for a summary that has not fully landed | `SettleRow`, `settle_row`, `recordings_awaiting_summary` |
| `db/cloud.rs` | The cloud upload queue's states and reasons, as the `cloud_uploads` CHECKs spell them, and the queries `cloud::transfer` and `cloud::queue` make: the row and its parts, a new upload, a stored part, a failure, a refusal; and for the queue, every row with its recording's settle states, enqueue, begin preparing, done, paused, cancelled and retry | `UploadState`, `UploadReason`, `UploadRow`, `UploadPart`, `QueueRow`, `Enqueued` |
| `db/reconcile.rs` | Reconciling DB rows against files on disk, and finishing the recordings a dead daemon left open: an own-backend file repaired in Rust first (`mp4::write::repair`), then every file remuxed. A file still open elsewhere is left for a later start, and the scan sweeps stale remux temp files (#307) | `reconcile`, `recover_unfinished`, `recovery_action` |
| `db/start_repair.rs` | The repair, once for each recording, of rows stored with a wrong start: what moves, and the one transaction for each recording | `repair_starts`, `Repaired` |
| `db/finalize.rs` | The one write that finishes a recording: row, markers, samples and game in one transaction | `finalize_recording` |
| `db/in_use.rs` | Whether a file is still open in another process: an exclusive open (`share_mode(0)`) on Windows, retried for up to ten seconds by recovery; always free elsewhere | `is_free`, `wait_for_writer`, `wait_until_free` |
| `probe.rs` | Reading a container's duration back out with ffmpeg, for files `reconcile` imported | `duration_s` |
| `match_summary.rs` | Waiting out the LCU after a finalize, then patching the row with what it eventually says | `patch`, `next_delay` |
| `retention.rs` | Deletion policy and free-space preflight | `select_for_deletion`, `enforce_now`, `has_room_to_record` |
| `cloud/auto.rs` | The upload policy and the decision it feeds: `CloudPolicy` (trigger, shortest game, custom games, the upload limit `max_upload_kbps`, the metered choice and the audio choice), `UploadTrigger`, `MeteredChoice`, `AudioChoice`, and `decide`, pure, which says from the recording's row, the trigger (a settle or a pin) and whether the PC is linked whether the queue queues it ([cloud.md](cloud.md#what-triggers-an-upload)) | `decide`, `CloudPolicy`, `UploadTrigger` |
| `cloud/pace.rs` | The upload speed limit: `Bucket`, pure, which is given the time and the bytes and answers when they may be sent (so parts sent at once share one budget); `Pace`, the thin wrapper that reads the clock and sleeps; `paced`, a part body as a stream of 64 KiB chunks; and `part_timeout`, pure, which gives a capped part time for the cap ([cloud.md](cloud.md#the-upload-cap-and-metered-connections)) | `Bucket::reserve`, `Pace`, `paced`, `part_timeout` |
| `cloud/metered.rs` | Whether the connection is metered: `is_metered_cost`, pure; `connection_is_metered`, which asks `Windows.Networking.Connectivity` (never metered off Windows); and `watch`, which reports a network change (Windows only) | `is_metered_cost`, `connection_is_metered`, `watch` |
| `cloud/plan.rs` | What the upload queue does next, decided as data: which recording is prepared or resumed, which waits and why, when a done recording's review data goes, and the backoff schedule. Pure; the queue carries it out | `next`, `backoff_ms`, `retry_at` |
| `cloud/transfer/` | Sending one recording: create or resume the upload, send the missing parts to the signed addresses (at most four at once, each with `Content-MD5`, each ETag checked, each body streamed through the upload cap when one is set), complete, and write what a run learned to the row. One entry point per plan action; it never decides when to retry ([daemon.md](daemon.md#upload-transfer)) | `prepare`, `resume`, `start_over`, `abort` |
| `cloud/preflight.rs` | The shape check, pure: seven checks in order over what `mp4::media` read, the figures for the create request, and the refusal's text ([cloud.md](cloud.md#the-shape-check-run-first-by-the-recorder)) | `check`, `Figures`, `Refused` |
| `cloud/audio.rs` | Which audio an upload carries: the pure `select` (from the choice, `audio_tracks_json` and the file's track count: keep, copy these tracks, or no game stem), `copy_path` (`<stem>.upload.tmp`) and `copy_args` (ffmpeg stream copy), the `UploadCopy` seam and its `FfmpegCopy`, which spawns through `ffmpeg_command` and kills and cleans up when the run is dropped ([cloud.md](cloud.md#which-audio-is-uploaded)) | `select`, `copy_path`, `copy_args`, `UploadCopy` |
| `cloud/queue/` | The upload queue: one daemon task that reads the `cloud_uploads` rows, asks `plan::next` and carries out what it says through `cloud::transfer`, deciding nothing itself. It holds the inputs only it can know (what the server said about a row, the read-only and address-changed holds, pause all (kept in `settings_kv`), the game phase from the supervisor's events), gives the run in flight five seconds when a game starts and then drops it, and builds the create request from the recording row. `video` and `audio` come through the `Describe` seam, which `OwnReader` fills from `mp4::media` and `cloud::preflight`, so a file that fails the shape check is `failed` with the reason before anything is sent, and is not queued again until it changes. It makes the upload copy when the audio choice needs one (made, reused when whole, deleted on done, cancel or delete, and swept at start from the rows) and describes the copy instead of the recording. It also queues a recording itself, with reason `auto`, on a settle or a pin, as `cloud::auto::decide` says. It also sends the review data after `done` and again when a rewritten scoreboard or gold curve is reported, from due recordings it holds in memory only, and runs `cloud::sync`, holding the plan and usage it reads in memory. It publishes `uploadStateChanged` and `cloudAccountChanged` through `cloud::report`, and owns the timer that sends a held `uploadProgress`; the commands in `core/cloud.rs` are thin calls on its `Handle` ([cloud.md](cloud.md#where-it-sits)) | `spawn`, `Handle`, `Describe`, `UploadEntry`, `UploadWait` |
| `cloud/progress.rs` | How fast an upload goes and when to say so: `Meter`, pure and given the clock, which keeps the samples of finished parts, works out the rate over 60 seconds and lets a report through at most every 500 ms, holding the latest figure back otherwise ([cloud.md](cloud.md#contract-additions)) | `Meter`, `Progress` |
| `cloud/report.rs` | What the queue and transfer publish: `uploadStateChanged` after a row write, `uploadProgress` through the `Meter`, `cloudAccountChanged`, and the two daemon-internal notices (`Notice::UploadFinished` and `Notice::StorageFull`, which are not contract events). One `Report` is shared by the queue and every transfer call; `Report::silent` publishes nothing, for tests | `Report`, `Notice` |
| `cloud/review.rs` | The review data sent after an upload is `done`: the document built from a recording's markers, samples and scoreboard (the offset worked out from the samples that are not gold-only), its encoding with the 2 MiB limit, and the one `PUT /v1/vods/{id}/review`. `document` and `encode` are pure ([cloud.md](cloud.md#sending-the-review-data)) | `document`, `encode`, `send` |
| `cloud/sync/` | Keeping the cloud library and the upload rows in step: `reconcile` (pure: the listing, the rows and the time it began in, the changes out, one case per row of the design's table), `adopt` (pure: which recordings a listing's `ready` VODs belong to, by id or by recording time), `when` (pure: whether a sync starts, stops or waits) and `fetch` (`GET /v1/me` and every page of `GET /v1/vods`, reads only, whole or nothing). The queue runs `fetch` and applies each change itself; nothing here writes the database or names a file ([cloud.md](cloud.md#keeping-the-two-libraries-in-step)) | `reconcile`, `adopt`, `when`, `fetch` |
| `log.rs` | The log file under `app_data_dir()/logs/`, which is `ui.log` or `daemon.log` depending on which process is writing (`ui-devtools.log` and `daemon-devtools.log` in a devtools build, #202), kept in release builds too, and the `error!`/`warn!`/`info!`/`debug!` macros everything else writes through | `init`, `write`, `Process` |
| `fixtures.rs` | Capturing live API responses to `fixtures/` | `enabled`, `record` |
| `dev/` | Dev portal backend, compiled out without `--features devtools` | `dev_*` commands |
| `dev/dispatch.rs` | Name-and-JSON dispatch over the `dev_*` commands that run in the daemon | `dispatch_dev`, `is_async_dev_command` |
| `core/mod.rs` | Every command's logic, with no `tauri` types in any signature | `Ctx`, the command free functions |
| `launch.rs` | Which mode argv asked for (`--daemon`, or nothing), and the flag constant autostart registers | `Launch::from_env`, `DAEMON_FLAG` |
| `daemon/mod.rs` | The headless process: paths without an `AppHandle`, the startup and shutdown order, and everything the UI's `setup` does minus the window | `run`, `Paths`, `IDENTIFIER` |
| `daemon/rpc.rs` | The wire protocol, the endpoint's name, the listener that owns it, and the client's way in | `serve`, `endpoint`, `Listener`, `connect` |
| `daemon/library_problem.rs` | Why the library would not open: the exit code for each reason and the words a person reads | `LibraryProblem` |
| `daemon/snapshot.rs` | The event stream's position and the state a `hello` is answered with, and the one tap that shows every published event to a listener that must not be a subscriber (the upload queue) | `Stream`, `Stream::source`, `Stream::set_tap` |
| `daemon/spawn.rs` | Connecting to the daemon, and starting one when nothing answers; and the reverse, the daemon starting a UI | `connect_or_start`, `hold_starts`, `recorder_about`, `start_ui` |
| `daemon/pump.rs` | The tray and the Win32 message loop it needs | `run`, `should_confirm_quit` |
| `daemon/notify.rs` | Desktop notifications, from the process that noticed | `notify`, `on_supervisor_event`, `on_upload_done`, `on_storage_full`, `on_upload_finished` |
| `daemon/log_bridge.rs` | The receiver for the `log` facade our dependencies write through: their warnings and errors go to `daemon.log`, tagged with the crate, and anything quieter is dropped | `install`, `route` |
| `daemon/update.rs` | The update check, and the download-verify-install path | `spawn_checks`, `install` |
| `ui/client.rs` | The UI's side of the pipe: reply routing, reconnect, version-skew refusal | `spawn`, `Client` |
| `ui/link.rs` | That client hung off a Tauri app: the `rpc_call` proxy, and the daemon's pushes re-emitted to the webview | `attach`, `rpc_call`, `rpc_subscribe`, `quit_app` |
| `ui/quit.rs` | What Quit and the close button do, given what the recorder is doing: pure decisions and the Quit loop | `run`, `on_close`, `ends_unseen` |
| `tray.rs` | The tray icon and its Open / Settings / Quit menu. No tests, deliberately | `build`, `request_quit` |
| `notify.rs` | Desktop notifications, best-effort. No tests, deliberately | `notify`, `close_to_tray_notice` |
| `lib.rs` | Tauri setup, app state, the `rpc` command, and main-window creation | `run` |

`core` exists because Tauri v2 cannot invoke a registered command by name from
Rust, so a windowless recorder daemon could not reuse `#[tauri::command]`
functions at all ([daemon.md](daemon.md#process-model)).
`AppState` is a newtype that `Deref`s to `core::Ctx`. Two commands stay in
`lib.rs` rather than moving down: `open_recordings_folder` and
`dev_open_portal`: because they drive the desktop shell.

Anything `core` needs that only an `AppHandle` can do crosses the same way: a
trait object or a closure held by `Ctx` and installed from `lib.rs`'s `setup`.
There are two: `set_library_changed_notifier` (emitting the Tauri event) and
`set_autostart` (the `Autostart` trait over `tauri-plugin-autostart`). Both are
`None` in a unit test, which for autostart is load-bearing: `cargo test` has no
way to write a real login entry. The daemon fills the first with a publish onto
the wire instead of a Tauri emit, which is what those seams were shaped for, and
leaves the second unset until 3.5 moves autostart out of the UI.

The consistent shape across `state_machine`, `db::reconcile` and `retention`
is **a pure decision function plus a thin I/O wrapper**. The decision is unit
tested directly; the wrapper is deliberately kept too small to hide a bug.

```mermaid
flowchart LR
    A["Inputs<br/><small>rows, events, clock</small>"] --> B["Pure function<br/><small>select_for_deletion<br/>StateMachine::handle<br/>finalize::decide<br/>reconcile</small>"]
    B --> C["Decision<br/><small>Vec&lt;Action&gt;, delete list</small>"]
    C --> D["Thin I/O wrapper<br/><small>enforce_now, Supervisor::execute,<br/>Db::finalize_recording</small>"]
    D --> E["Filesystem / SQLite / Recorder"]
    style B fill:#ede7f6,stroke:#5e35b1
    style D fill:#fff3e0,stroke:#ef6c00
```

## The `Recorder` trait boundary

Capture is the only genuinely platform-specific part of the app, so it sits
behind a three-method trait and nothing above it knows what is behind it.

```mermaid
flowchart TB
    SUP["Supervisor"] --> T{"Recorder trait<br/>start · stop · is_recording<br/>prepare · release · collect_output<br/>watch_capture · capture_lost<br/>backend_name · software_encoding · unavailable<br/>current_file · current_audio · worker_running"}
    T -->|"Windows, build 19041+"| O["OwnRecorder<br/><small>WGC → D3D11 →<br/>Media Foundation MFTs, driven directly,<br/>every track (mix + stems) in one file<br/>by our own writer, + faststart remux</small>"]
    O -.->|"stdin / stdout,<br/>one JSON line each"| WK["capture worker process<br/><small>--capture-worker, only while<br/>League runs; kill-on-close job</small>"]
    WK -.->|"channel"| SES["session thread<br/><small>owns every COM object:<br/>device, WGC, encoder MFTs</small>"]
    AUD["audio source threads<br/><small>game, applications: process loopback<br/>microphone, desktop: WASAPI endpoints</small>"] -.->|"stamped packets"| MIX["own::mix::TrackMix<br/><small>per track, per source aligner,<br/>10 ms blocks, watermark</small>"]
    MIX -.->|"every track: mix, stems"| SES
    SES -.->|"H.264 + AAC samples"| MUX["own::mux → mp4::write<br/><small>one fragment per GOP, mfra</small>"]
    T -->|"every other OS"| S["StubRecorder<br/><small>copies fixtures/sample.mp4</small>"]
    T -->|"a Windows below the floor"| F["FailedRecorder<br/><small>refuses every start,<br/>with the reason</small>"]
    style T fill:#ede7f6,stroke:#5e35b1
```

The stub is not a mock: it writes a real, playable file into the real
recordings directory and takes a real amount of time to do it. That is what
keeps the library, retention, review player and the whole state machine
developable away from Windows, with no Windows box in the loop.

`prepare`/`release` exist because the Windows backend is expensive to hold:
bringing it up spawns the out-of-process worker, so a warm backend is a GPU
device and the encoders resident in another process. The
supervisor warms it when the League client appears and drops it when the client
goes away, off the resulting state rather than off individual actions
([architecture.md](architecture.md#the-recorder-trait-boundary)). Both default
to no-ops, so `StubRecorder` ignores them entirely.

`OwnRecorder` holds the capture worker's child process, its job object and its
pipes, and nothing else; the session thread runs in the worker
(`kage --capture-worker`, #241) and owns the D3D11 device, the WGC
capture and the encoders, so the recorder stays `Send` under the
supervisor's mutex and a driver fault in an encoder ends the worker rather than
the daemon. `prepare` spawns the worker and warms the thread (COM, Media
Foundation, `select::rank`, the device), `start` plans the sources the preset
names (`select::audio_layout`, `plan::plan`, sent to the worker with the path),
spawns the worker if `prepare` did not, waits at most about three seconds for
the game window's first frame (a window that is not ready in that time, or is
below 640x360, is answered as not ready and the supervisor tries again while the
game runs, [capture.md](capture.md#a-game-window-that-is-not-ready)), starts the audio sources, and then takes the
file's t = 0 as its last act, `stop` finalizes and
remuxes, and `release` ends the worker (after the `stop`, if a recording is in
flight). A worker that dies mid-recording is logged with its exit code, and
`stop` hands over what reached the disk, repaired by `mp4::write::repair` and
remuxed, rather than an error; the next `prepare` spawns a fresh one
([daemon.md](daemon.md#the-capture-worker)).

That death is noticed as it happens, not at the stop (#299). The worker's
reply thread sees EOF when its stdout closes and calls the `CaptureWatch` the
supervisor installed with `watch_capture` before the start; the supervisor, on
the async runtime's blocking pool (the finalize's settle request spawns tasks, and
would panic on a thread with no runtime), asks `capture_lost`, which reaps the worker and reports
the loss once, and sends `CaptureLost` through the state machine. The `stop`
that follows recovers the file from disk and reports its own length in
`RecordingOutput::duration_s`, which the row stores in place of the wall
clock. Both methods default to doing nothing, so the stub and
`FailedRecorder` are unchanged.

Every audio source has a thread of its own, started for each recording. The
game's finds the process tree to capture from the window being recorded
(`root::game_root` over a Toolhelp snapshot), captures it by process loopback,
stamps each packet (`clock::Stamper`: QPC if the first packet's stamp is real,
the sample count if not, logged either way), and sends it to the session
thread. There `mix::TrackMix` copies each packet to every track that sums its
source, and each track's `feed::Feed`s and mixer write that track's AAC
encoder no further than the video has got. A source that cannot start is left
out with any stem it alone fed; with none, the recording is video only, and
`stop` reports no audio track
([capture.md](capture.md#each-source-is-captured-by-the-backend-itself),
[capture.md](capture.md#the-clock)).

A microphone or desktop whose device goes away mid-recording (a wireless
headset switched off, a USB microphone unplugged) does not end its thread
(#298). The capture call fails with `AUDCLNT_E_DEVICE_INVALIDATED`; the thread
logs it, releases the stream, and opens the device again half a second later
and then every second (every two after a minute), as Microsoft's "Recovering
from an Invalid-Device Error" describes: a configured microphone by its
endpoint id, "Windows default" as whatever the default for its role is now.
Its channel stays open throughout, so the tracks see only a quiet stretch the
mixer's watermark has already filled with silence, and the reopened device's
first packet is marked a discontinuity, the mark a restarted game's gets, so
it is placed where its stamp says. A default source also polls the default
once a second and moves to a new one when Windows picks it, which is what
brings a replugged headset back after the source fell back to the webcam's
microphone. `own::reattach` makes those decisions; the gaps come back in the
thread's summary at stop, and a device that went away is reported with the
spans it was silent for (`from 0:08 to 0:21`, or `from 0:08 on` if it never
came back). Process-loopback sources are not reopened this way: they follow
their process.

```mermaid
sequenceDiagram
    participant S as Supervisor
    participant R as OwnRecorder
    participant W as capture worker
    participant T as session thread
    participant A as game audio thread
    S->>R: prepare() (the client opened)
    R->>W: spawn --capture-worker, into the job; hello
    W-->>R: hello (protocol, pid)
    R->>T: Prepare (a line on stdin, then the channel)
    T-->>R: status (ranked encoder)
    S->>R: start(config)
    Note over R: plan every track of the preset
    R->>T: Start { path, plan, video }
    Note over T: find window, WGC first frame
    T->>A: start each source (the game: root::game_root)
    A-->>T: captures running (or left out: a failure, or only absent)
    Note over T: H.264 MFT activated (async or sync),<br/>one AAC MFT per track,<br/>activated encoder checked
    T-->>R: status (activated encoder), realised layout,<br/>sources that failed to open
    R->>T: origin = QPC now (last act of start)
    R-->>S: Ok, record_started_at stamped
    loop every tick due on the 60 fps grid
        T->>T: newest WGC frame → slot → NV12 → H.264 MFT
        A-->>T: packets, stamped qpc or device
        T->>T: TrackMix: each track's mix up to the last tick → its AAC MFT
        T->>T: encoded samples → mux (a fragment per GOP)
    end
    S->>R: stop()
    R->>T: Stop
    T->>A: stop (after the last tick's packets, 200 ms at most)
    Note over T: every track padded to the last tick,<br/>encoders drained, mfra written
    T-->>R: finalized, sources that stopped part-way
    R->>R: faststart remux (every audio track)
    R-->>S: RecordingOutput (every track, labelled, or none;<br/>what it lost to a failure)
    S->>R: release() (the client closed)
    R->>W: Release
    W->>T: Release: finalize anything in flight, tear down
    W-->>R: exits 0
```

The output size is fixed at `start` and the game window is not (#240). WGC
captures the whole window, so a game in Windowed mode arrives with its title
bar and borders (#314): `capture::window_rects` reads the window's extended
frame bounds (`DwmGetWindowAttribute`) and its client area (`GetClientRect`,
`ClientToScreen`), with the thread per-monitor DPI aware for the three calls
so all are in physical pixels, and `fit::client_insets` turns them into how
far in the client area sits. `fit::source_rect` takes those insets off every
frame, so only the client area is copied or scaled, and the recording starts
at the client area's size. The insets are measured at `start`, whenever a
frame arrives at a new size, and on the 250 ms window poll below (a move to a
monitor of another scale changes them); a borderless or fullscreen window has
none and is recorded whole, as are rectangles that make no sense (a minimised
window's). Each WGC frame then goes through `scale::Fitter`, which asks
`fit::place` what to do with that picture: the recording's own size (give or
take the pixel an odd window was rounded down by) is a plain GPU copy, any
other size is scaled by the D3D11
video processor into `fit::letterbox`'s rectangle with black bars around it,
and a frame with no content is skipped. A minimised window sends no frames,
so the ticks repeat the last one; one being minimised or alt-tabbed out of
fullscreen can first send a few whose content is 1x1, and anything under
`fit::MIN_CONTENT` (64 px) on either side is skipped the same way rather than
scaled into a box (#301). A window that has gone (the game ended or
crashed) does not end the loop: it writes black until the supervisor's `stop`,
which comes when the Live Client API goes away, and the game audio carries on
under it, held with silence once the game has gone. The loop learns of it by
polling, every 250 ms, `IsWindow` and the window's owning process (a recycled
handle names someone else's), because WGC's `Closed` never fired on the box
(#302); `Closed` is kept as a second signal, and `own::watch` makes the
decisions. While black it looks for a game window every second, by the lookup
`start` used, and captures one that has a size and belongs to `League of
Legends.exe`: that is a crashed game the player reconnected to, which the state
machine keeps recording through. The picture comes back letterboxed if the new
window is another size, and the game's process-loopback source is restarted on
the new PID into the same tracks, which carried silence across the gap; each
track's aligner re-anchors on the new source's first real stamp rather than
slipping towards it (#313). A
normal game end finds no window, and the black runs to `stop`. A lost GPU device
(`DXGI_ERROR_DEVICE_REMOVED`, `_RESET`) does end it, with what was written
finalized, and `stop` waits at most 20 s for the capture worker whatever
happens: a worker wedged in a driver past that is killed and its file kept, so
it cannot hold the supervisor.

```mermaid
flowchart LR
    F["WGC frame"] --> C{"window gone?<br/><small>IsWindow + owner, 250 ms;<br/>or WGC Closed</small>"}
    C -->|yes| B["black slot<br/><small>every tick until stop,<br/>or a game window comes back</small>"]
    B -.->|"new game window<br/>(searched each second)"| R["new WGC capture;<br/>game audio restarted<br/>on the new PID"]
    R -.-> F
    C -->|no| S["fit::source_rect:<br/><small>client area only<br/>(Windowed: title bar off)</small>"]
    S --> P{"fit::place"}
    P -->|"content = output"| CP["copy into slot"]
    P -->|"other size"| VP["video processor:<br/>scale into letterbox,<br/>bars black"]
    P -->|"no content,<br/>or under 64 px"| SK["skip: tick repeats<br/>the last slot"]
    CP --> W["convert: NV12<br/><small>once per new frame</small>"]
    VP --> W
    B --> W
    SK --> W
    W --> E["H.264 MFT"]
```

`software_encoding` defaults to `None`, and only `OwnRecorder` overrides it:
the reason, once a bring-up chose Microsoft's software H.264 encoder, and kept
through `release` until one chooses hardware
(`own::status::Status::software_encoding`). `get_capture_status` carries it
to Settings as `CaptureStatus::software_encoding`, which shows a notice
about the extra CPU with that reason
([capture.md](capture.md#encoders-and-defaults)). A field rather
than a parse of `backend_name`, so that string's wording stays free to change;
the reason is the one `backend_name` gives, so the two agree (#296).

`collect_output` is the third default no-op, and the supervisor calls it every
fifth Live Client poll while a recording runs. It is for a backend whose
worker's output is only read while a command waits for a reply, which the
backend earlier releases recorded with was (#221). The own backend's worker
writes its own log, so nothing overrides it today. `try_lock`, so a recorder
busy starting or stopping is skipped rather than waited for.

`backend_name`, `current_file` and `worker_running` are read-only diagnostics,
and nothing decides anything from them. The dev portal's `dev_health` reads
all three in the daemon, under one recorder lock, so its Overview and Recorder
panels describe the recorder that is actually capturing rather than the UI's
`FailedRecorder` (#282). `current_file` is what `start` was told, not the fact
`stop` reports; `worker_running` is `None` for a backend with no worker, and
for the two that have one it is as of the last call the backend handled,
because a `&self` read once a second must not wait on a pipe.

`start` takes the user's audio preset and the video parameters, which the daemon
reads from the video quality setting at each recording's start (so a change
applies from the next recording), and `stop` reports the track layout it
actually wrote and the video bitrate the encoder was asked for: reported, not assumed, because a microphone can be unplugged
mid-game and the library row has to describe the file that exists
([capture.md](capture.md#audio-tracks)).
`current_audio` is the same layout as known once `start` returns (the sources
that opened, for the own backend), and unlike the diagnostics above it is
stored: the supervisor writes it with the row it opens, so a recording that
startup recovery finishes still has its stems (#311). The finalize overwrites
it with what `stop` reports. A backend that cannot say returns `None` and the
row's layout waits for the finalize, as it always did. Both types are
plain Rust in `recorder/audio.rs`, so nothing above the trait depends on a
backend's own types.

### Which backend is behind it

The daemon decides, once, at startup (`daemon::build_recorder`), and nothing above the trait can tell what it got. On Windows build 19041 or newer it builds the `OwnRecorder`; on a Windows below the floor it builds a `FailedRecorder` that refuses every start with the reason, and the app says so (`Recorder::unavailable` reaches `get_capture_status`, and Settings and the client card show it); on every other OS it builds the `StubRecorder`. The window never links a backend: it holds a `FailedRecorder` whose reason is that it does not record. There is one backend and no setting, and the log's `[recorder] backend:` line names what was built. A devtools build started with `KAGE_IGNORE_OS_FLOOR=1` builds the backend below the floor too, with a warning in `daemon.log`; a release build never reads the variable ([decision 0006](decisions/0006-windows-build-19041-floor.md)). History is in [history.md](history.md).

### The own backend's encoders and file writer

Media Foundation's MP4 sinks hold one audio stream, so the own backend writes
its files with `mp4::write` ([capture.md](capture.md#the-own-mp4-writer)),
and since #239 drives the encoders itself rather than through the sink
writer. `own/win/output.rs` holds them together for one recording:

```mermaid
flowchart LR
    SL["BGRA slot"] --> CV{"convert"}
    CV -->|"hardware encoder<br/>(D3D11-aware)"| TX["video processor →<br/>NV12 texture per slot<br/><small>BT.709 studio range</small>"]
    CV -->|"software, video processor"| RB["video processor → NV12,<br/>read back"]
    CV -->|"software, no video processor<br/>(CI runner, VM)"| CPU["read BGRA back,<br/>own::nv12 on the CPU"]
    TX --> AS["async MFT<br/><small>unlock, D3D manager;<br/>NeedInput / HaveOutput events<br/>through mft::AsyncPump</small>"]
    RB --> SY["sync MFT<br/><small>ProcessInput, then<br/>ProcessOutput until it wants more</small>"]
    CPU --> SY
    AS --> MX["own::mux"]
    SY --> MX
    PCM["each track's mix"] --> AAC["AAC MFT per track<br/><small>sync, 160 kbps, raw AAC</small>"]
    AAC --> MX
    MX --> WR["mp4::write::Writer"]
```

Both H.264 paths set CBR at the chosen bitrate (8 Mbps by default), a GOP of 120, low latency and no B-frames
through `ICodecAPI`, and read keyframes from `MFSampleExtension_CleanPoint`.
`own::mux` creates the file at the first keyframe, whose SPS and PPS the
`moov` needs (taken from `MF_MT_MPEG_SEQUENCE_HEADER` if an encoder does not
put them in-band), converts 100 ns times to each track's timescale, and
closes a fragment immediately before every keyframe after the first; each
flush leaves a playable file on disk.

Which H.264 encoder is `select::choose`'s answer: `select::rank`'s hardware
first order, or, in a **devtools** build whose daemon was started with
`KAGE_FORCE_SOFTWARE_ENCODER=1`, the software MFT as a marked fallback
([capture.md](capture.md#encoders-and-defaults)). The daemon
decides whether the override holds and passes that to the capture worker
explicitly, setting the variable or removing it from the worker's environment;
the worker applies the same devtools gate before acting on it.

```mermaid
flowchart LR
    ENC["H.264 MFT<br/><small>Annex B access units</small>"] -->|"write_sample(0, …)"| W["Writer<br/><small>buffers every track's<br/>samples for one fragment</small>"]
    AAC["AAC MFT per track<br/><small>raw access units</small>"] -->|"write_sample(1..n, …)"| W
    W -->|"flush_fragment()<br/><small>before each keyframe</small>"| F["moof + mdat<br/><small>one write_all</small>"]
    W -->|"finish()"| M["mfra, mehd,<br/>sync_all"]
    K["killed file"] -->|"repair()"| M
```

| On disk | When | Plays? |
|---|---|---|
| `ftyp` `moov` | after `Writer::create` | yes, empty |
| … `moof` `mdat` × n | after each `flush_fragment` | yes; seeks by scanning |
| … `mfra` | after `finish` or `repair` | yes; seeks by index |

- **Timescales**: video 90 kHz; audio its sample rate, so an AAC frame is
  exactly 1024 ticks; the movie (`mehd`) 1 kHz.
- **Track flags**: video and the first audio track are enabled, the stems are
  not, and all audio shares one alternate group, so a plain player picks
  track 0, the combined mix. This matches the default disposition the
  faststart remux sets.
- **B-frames** are written with signed composition offsets (`trun` version 1).
  Media Foundation's low-latency encoder emits none. The module header covers
  a one-frame presentation shift ffmpeg applies to such streams.
- **Durability**: a fragment reaches the OS before `flush_fragment` returns,
  so it survives the process being killed. There is no `fsync` per fragment;
  `finish` does one.

## Frontend

Vanilla TypeScript, no framework, split by **state ownership** rather than by
widget: see [frontend.md](frontend.md) for the module graph and the IPC
surface.

## Process and window model

```mermaid
flowchart LR
    subgraph U["kage.exe (UI)"]
        W1["Main window<br/>index.html"]
        W2["Dev portal window<br/>dev.html<br/><small>devtools feature only</small>"]
        LINK["ui::link<br/><small>rpc_call · snapshot · events</small>"]
    end
    subgraph D["kage.exe --daemon"]
        SUP["Supervisor · Recorder · SQLite writer"]
    end
    subgraph C["kage.exe --capture-worker<br/><small>own backend only; only while League runs, or for a capture check</small>"]
        SES["session thread<br/><small>WGC · D3D11 · Media Foundation</small>"]
    end
    W1 -. invoke rpc .-> LINK
    W2 -. invoke rpc .-> LINK
    LINK -- "pipe" --> SUP
    SUP -- "snapshot · events" --> LINK
    LINK -. snapshot / event / daemon-health .-> W1
    SUP -- "stdin / stdout<br/>(kill-on-close job)" --> SES
```

The daemon may have a third process under it. With the own capture backend
selected, it spawns `kage.exe --capture-worker` when the League client
opens and ends it when the client closes, so the session thread that holds the
capture's COM objects runs outside the daemon: a driver fault in an encoder
costs the worker and the recording keeps what reached the disk, but the daemon
carries on. It is a mode of the same binary, not a second bin target, and it
builds none of what the other two modes do: no lock, no tray, no database, no
pipe. The job object it sits in closes when the daemon does, so it cannot
outlive it
([daemon.md](daemon.md#the-capture-worker)),
and cannot go on writing a file after the daemon that started it is gone
(`recorder::job`, #307).

The window is a client. `invoke('rpc', ...)` reaches `ui::link`,
which forwards the name and arguments over the pipe and returns what the daemon
answered; nothing the frontend sends changed shape, which is what let every view
survive the move. In the other direction the daemon pushes: a snapshot on every
handshake and a stream of events after it, re-emitted to the webview as
`snapshot`, `event` and `daemon-health`.

**What the UI process no longer does.** It builds no capture backend, starts no
supervisor, runs no lockfile or gameflow watch, and performs no startup
reconcile or retention pass. Those all write or record, and both belong to the
process that outlives the window. Killing the UI now stops nothing.

It also cannot write to the library: `Db::open_read_only` gives it connections
with `query_only = ON`, including the one `write()` hands out, so a write path
that appeared in the wrong process would be refused by SQLite rather than
quietly racing the daemon. It runs no migrations either, for the same reason
and because migrations are a write.

The main window is built in `lib.rs`'s `setup` rather than declared in
`tauri.conf.json`, whose `app.windows` is empty. Tauri creates config windows
automatically before `setup`, so declaring one there would build it before the
code that decides its size and destination URL has run
([daemon.md](daemon.md#process-model)).
The tray's Open and the dev portal both build windows after startup, so the
seam is load-bearing.

### The daemon, and what of it exists

The daemon runs: `--daemon` opens the
library, brings up the supervisor and the capture backend, binds the endpoint
and serves clients until it is asked to stop. The tray, its message pump and the updater run in it, and start on login launches it.
[daemon.md](daemon.md#process-model)
says what has to be true before that changes.

**The tray runs on the daemon's own message loop.** A tray icon's
messages arrive on the thread that created it, so the daemon's main thread
belongs to Win32 and the tokio runtime lives beside it; that is the concrete
reason `daemon::run` is not a `#[tokio::main]`. Open and Settings have to reach
a window in another process, which they do by publishing `Event::ShowUi` when a
UI is connected and starting one when none is. Quit asks first if a recording is
in flight, because that is the one thing quitting can lose.

```mermaid
flowchart LR
    subgraph D["kage --daemon"]
        SUP["Supervisor · Recorder · SQLite writer"]
        ST["snapshot::Stream<br/><small>seq · last LCU status</small>"]
        EV["Events<br/><small>bounded broadcast, 512</small>"]
        LIS["rpc::Listener<br/><small>named pipe · Unix socket</small>"]
        RPC["rpc::serve<br/><small>one task per connection</small>"]
        SUP -- event sink --> ST
        ST -- publish --> EV
        EV --> RPC
        LIS -- accept --> RPC
    end
    UI["UI process"] -- "hello · subscribe · invoke" --> RPC
    RPC -- "ok · err · event" --> UI
    RPC -- dispatch --> SUP
    ST -- "snapshot on hello" --> RPC
```

**Startup order, and why it is that order.** The endpoint is bound before
anything else is opened, because binding it is also the single-instance check:
a second `--daemon` finds it owned and exits 0 without having touched the log
or the database. Only then does the daemon open `daemon.log`, adopt a
ninja-recorder library if this is the first start and there is one to adopt
([data-model.md](data-model.md#adopting-a-ninja-recorder-library)), open the
library, copying it first if it has migrations to run
([data-model.md](data-model.md#the-copy-made-before-a-migration)) and exiting if
that or the open fails ([daemon.md](daemon.md#a-library-that-cannot-be-opened)),
run the startup reconcile and retention passes, start the supervisor, and begin
accepting. Shutdown reverses it: stop accepting, publish `DaemonShuttingDown`,
then finalize whatever recording is in flight, because a game is worth more
than a fast exit, then release the capture backend. The release is what sends
a worker `Release` and waits for it to exit on its own, so a clean stop logs
`capture worker exiting (Released)` in `worker.log` and `exited cleanly
(code 0)` in `daemon.log`. The daemon gives it five seconds (`RELEASE_GRACE`)
and then exits anyway, and the kill-on-close job ends whatever is left, which
is also what happens to a worker when the daemon crashes (#293).

**One endpoint, no separate mutex.** `rpc::Listener::bind` returns
`Ok(None)` when a daemon already owns the address: `first_pipe_instance` says so
on Windows, and on Unix a failed `bind` followed by a probe distinguishes a live
daemon from a socket file its owner left behind. The address itself is
`rpc::endpoint`, scoped by build identity, because a devtools build and a
release build must not share a pipe. It is `kage.gg.kagerec.release`
or `...devtools`.

**No Tauri in the daemon.** It builds no `App`, so `daemon::Paths::resolve`
answers what the UI would ask an `AppHandle`: `dirs::data_dir()` joined with the
identifier, which is what Tauri's own `app_data_dir()` does, and the executable's
directory for bundled resources. **The UI resolves its data paths through the
same function**, not through `app.path()`, so one build's two processes cannot
disagree about where the library is.

**Each build has its own data folder** (#222). `daemon::IDENTIFIER` is
`gg.kagerec` in a release build and `gg.kagerec.devtools`
under `--features devtools`, matching `identifier` in `tauri.conf.json` and in
the `tauri.devtools.conf.json` overlay. A test pins both, because a mismatch
would not crash: the asset-protocol scope (`$APPDATA/recordings/*`) would name
a folder the library is not in, and the player could load nothing. Each build's
asset-protocol scope also names its own ninja-recorder folder
(`$DATA/com.ninjarecorder.app/recordings/*`, or the `.devtools` one), so recordings
adopted from there play where they are. Everything
under the folder is per build:

| Path, under `%APPDATA%\<identifier>\` | What |
|---|---|
| `library.sqlite3` | the database, and with it the resume sweep's rows |
| `backups/` | the copies of the database made before it was migrated |
| `recordings/` | every recording, and `recordings/audio-tracks/` |
| `fixtures/` | captured LCU / Live Client responses |
| `ddragon/` | the Data Dragon art cache |
| `cdragon/` | the Community Dragon position icons |
| `logs/` | `daemon.log` / `ui.log` (release), `daemon-devtools.log` / `ui-devtools.log` (devtools), the capture worker's `worker.log` / `worker-devtools.log` |
| `daemon.<build>.sock` | the endpoint, on Unix only |

The recordings folder is not configurable, so the two builds cannot be pointed
at one folder by a setting. Tauri also keys the WebView2 profile
(`%LOCALAPPDATA%\<identifier>`), the id toasts are attributed to and the
uninstaller's "delete app data" option off the identifier, so those split too.

| Frame | Direction | Carries |
|---|---|---|
| `hello` | in | protocol version; must come first |
| `subscribe` | in | the topics this session wants, replacing what it had |
| `invoke` | in | a command name and its args, with an id |
| `hello` | out | the daemon's protocol version |
| `ok` / `err` | out | the reply, echoing the request's id |
| `event` | out | a contract event, with no id because nothing asked for it |

**It is generic over the stream, and that is the point.** Production is a
Windows named pipe and a Unix socket on a dev box; the tests drive the same
`serve` over a loopback socket in milliseconds, and over the real endpoint on
whichever platform they run. A protocol exercised only on the Windows box is one that gets
tested once a week, and the transport is the one part of the daemon that can be
checked honestly without Windows. Loopback rather than a Unix socket so the
tests also run in CI, which is Windows-only; one Unix-socket test is kept to
prove `serve` really is generic.

The reasoning behind the framing, the per-request ids, the bounded broadcast and
the version refusal is in
[daemon.md](daemon.md#the-pipe).

Neither child process the app spawns shows a window of its own: the fork
builds `extprocess_recorder.exe` as a Windows-subsystem binary for release,
and every launch of the bundled ffmpeg goes through `lib.rs`'s
`ffmpeg_command`, which sets `CREATE_NO_WINDOW`
([architecture.md](architecture.md#the-recorder-trait-boundary)).

Both windows talk to the same Rust state and the same database. The dev
portal is a second Vite entry point gated on the `KAGE_DEVTOOLS` env var and
a second command set gated on the `devtools` Cargo feature: a plain
`npm run build` cannot emit it, and a default `cargo build` cannot register
its commands. See [dev-portal.md](dev-portal.md).

## Risks

| Risk | Mitigation |
|---|---|
| Riot changes the LCU or Live Client endpoints | They are unofficial but tolerated APIs. Fixtures and a thin client layer localise breakage ([league-client.md](league-client.md#fixtures)) |
| Vanguard behaviour changes about WGC | WGC is a core OS compositor API used by Xbox Game Bar itself, the lowest-risk capture path there is ([decision 0001](decisions/0001-capture-without-injection.md)). No fallback is planned beyond display capture |
| Stem playback drifts out of sync | The review player syncs a sidecar `<audio>` against the video by hand ([capture.md](capture.md#audio-tracks)). The blast radius is playback only, over a file that already exists, fixed by reopening the VOD. Track 0, the default, never uses this path |
| Disk fills during recording | A free-space preflight at record start refuses under one hour of recording at the chosen level (about 2.3 to 5.5 GB, [decision 0030](decisions/0030-free-space-floor-follows-video-level.md)) and fails open on a stat error; retention enforces limits ([decision 0023](decisions/0023-retention-on-by-default.md)) |
| Window mode edge cases | WGC needs a composited surface. Borderless, windowed and exclusive fullscreen all recorded and played on the exit run ([measurement.md](measurement.md#63-the-exit-run)); a windowed game's title bar is in the picture |
| The AMD and Intel encoder orderings are untested | Only NVIDIA and software-only hardware has been tried ([capture.md](capture.md#encoders-and-defaults)). A wrong match falls back to the software encoder visibly, not to no recording |
| Windows 10 below build 20348 | The floor is 19041, OBS's and not Microsoft's, and untested on Windows 10 hardware. A refusal costs the source, not the recording, and is shown in the app ([decision 0006](decisions/0006-windows-build-19041-floor.md)) |
