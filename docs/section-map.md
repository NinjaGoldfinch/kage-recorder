# Section map

The old `DEVELOPMENT.md` is gone. About 190 comments in the code still cite it as `DEVELOPMENT.md §N`; they are left as they are and are trimmed when a later task touches the file. This table is where to look instead. The base commit is `7ccf53b`: a row that says "deleted" can be read with `git show 7ccf53b:DEVELOPMENT.md` (or `git show 7ccf53b:docs/windows-verification.md`, and so on for the other deleted documents).

One row for every heading line of the old `DEVELOPMENT.md` below its title (levels 2 to 4).

## DEVELOPMENT.md

| Old reference | Old heading | Now |
|---|---|---|
| §1 | 1. Hard constraints | [decision 0001](decisions/0001-capture-without-injection.md), [decision 0002](decisions/0002-tauri-and-a-lightweight-budget.md) (heading only) |
| §1.1 | 1.1 Riot Vanguard (the constraint that shapes everything) | [decision 0001](decisions/0001-capture-without-injection.md) |
| §1.2 | 1.2 Lightweight is a tracked requirement | [decision 0002](decisions/0002-tauri-and-a-lightweight-budget.md); targets in [measurement.md](measurement.md#5-targets); lockfile cadence in [league-client.md](league-client.md#finding-the-client) |
| §2 | 2. Capture design | [capture.md](capture.md) |
| §2.1 | 2.1 Decision: embed libobs | deleted |
| §2.2 | 2.2 The `Recorder` trait | [architecture.md](architecture.md#the-recorder-trait-boundary); [capture.md](capture.md#the-session-thread), [video time zero](capture.md#video-time-zero), [the faststart remux](capture.md#the-faststart-remux-and-ffmpeg); [decision 0007](decisions/0007-a-resize-scales.md), [decision 0008](decisions/0008-window-close-does-not-end-recording.md), [decision 0009](decisions/0009-capture-worker-only-while-league-runs.md), [decision 0010](decisions/0010-media-foundation-delay-loaded.md). The libobs runtime staging, lifecycle and "Not verified" list are deleted |
| §2.3 | 2.3 Alternatives considered (and why not) | [decision 0003](decisions/0003-our-own-capture-backend.md) |
| §2.4 | 2.4 Encoding defaults | [capture.md](capture.md#encoders-and-defaults); [decision 0004](decisions/0004-h264-aac-fragmented-mp4.md), [decision 0005](decisions/0005-visible-software-encoder-fallback.md), [decision 0006](decisions/0006-windows-build-19041-floor.md) |
| §2.5 | 2.5 Multi-track audio | [capture.md](capture.md#audio-tracks) |
| §2, “Decision: the own backend writes its own MP4” | Decision: the own backend writes its own MP4 | [decision 0004](decisions/0004-h264-aac-fragmented-mp4.md); [capture.md](capture.md#the-own-mp4-writer) |
| §2, “The own backend captures each source itself” | The own backend captures each source itself | [capture.md](capture.md#each-source-is-captured-by-the-backend-itself) |
| §2.6 | 2.6 Decision: a capture failure is shown in the app; an absence is not (#10) | [decision 0011](decisions/0011-failure-shown-absence-not.md); [capture.md](capture.md#capture-problems) |
| §3 | 3. League integration | [league-client.md](league-client.md) |
| §3.1 | 3.1 LCU API (the client) | [league-client.md](league-client.md#the-league-client-lcu); [decision 0012](decisions/0012-end-of-game-block-and-account-key.md), [decision 0013](decisions/0013-champion-names-from-the-client.md), [decision 0014](decisions/0014-rank-captured-lp-as-value.md) |
| §3.2 | 3.2 Live Client Data API (in-game) | [league-client.md](league-client.md#live-client-data); [recording-pipeline.md](recording-pipeline.md#a-marker-is-a-seek-target-so-it-has-to-be-about-the-player); [decision 0015](decisions/0015-markers-only-for-the-player.md) |
| §3.3 | 3.3 Fixtures | [league-client.md](league-client.md#fixtures) |
| §3.4 | 3.4 Game state machine | [recording-pipeline.md](recording-pipeline.md#2-the-state-machine); [known gaps](recording-pipeline.md#known-gaps) |
| §4 | 4. Data model | [data-model.md](data-model.md#who-writes-the-match-metadata-columns-and-when) |
| §4.1 | 4.1 Decision: imported files get their duration from ffmpeg, not ffprobe | [decision 0016](decisions/0016-import-duration-from-ffmpeg.md); [data-model.md](data-model.md#reconciliation) |
| §4.2 | 4.2 Decision: the backfill matches on the clock, and refuses ties | [decision 0017](decisions/0017-backfill-matches-on-the-clock.md) |
| §4.3 | 4.3 Decision: a recording row exists before the recording finishes | [decision 0018](decisions/0018-row-before-recording-finishes.md); [data-model.md](data-model.md#a-recording-row-outlives-the-process-that-opened-it) |
| §4.4 | 4.4 Decision: the library is the first view to cross, and it crosses whole | deleted |
| §4.5 | 4.5 Decision: a view's markup can have more owners than its module | deleted |
| §4.6 | 4.6 Decision: the player migrated last, and stayed imperative | [frontend.md](frontend.md#the-player-is-an-island-and-the-island-has-a-coastline) |
| §4.7 | 4.7 A frontend that boots is not something any gate was checking | [frontend.md](frontend.md#the-root-and-how-it-mounts) |
| §4.8 | 4.8 Decision: the stylesheet moved, and did not scatter | deleted |
| §4.9 | 4.9 Two bugs the shell migration turned up, both in `<dialog>` | deleted |
| §5 | 5. Review player | [frontend.md](frontend.md#review-player) |
| §5.1 | 5.1 App shell, theming and settings | [frontend.md](frontend.md#theming), [settings](frontend.md#settings-and-the-three-things-that-outlived-it) |
| §5.2 | 5.2 Decision: the gold curve is Riot's number, not ours | [decision 0019](decisions/0019-gold-curve-is-riots-number.md) |
| §5.3 | 5.3 Decision: art comes from a CDN, names do not | [decision 0020](decisions/0020-art-from-a-cdn-nothing-bundled.md); [frontend.md](frontend.md#where-each-kind-of-art-comes-from) |
| §5.4 | 5.4 Decision: the dead ends are skipped, not cut | [decision 0021](decisions/0021-dead-ends-skipped-not-cut.md); [frontend.md](frontend.md#the-player-clips-both-ends) |
| §5, “The same argument at the other end” | The same argument at the other end | [frontend.md](frontend.md#the-player-clips-both-ends) |
| §5.5 | 5.5 Decision: the window draws its own title bar | [decision 0022](decisions/0022-window-draws-its-title-bar.md); [frontend.md](frontend.md#the-title-bar) |
| §6 | 6. Disk management (launch feature, not a later one) | [data-model.md](data-model.md#retention); [decision 0023](decisions/0023-retention-on-by-default.md) |
| §7 | 7. YouTube upload (designed, not built) | deleted (designed, not built) |
| §8 | 8. ROFL replays (designed, not built) | deleted (designed, not built) |
| §9 | 9. Development workflow | [ci-and-releases.md](ci-and-releases.md#the-development-loop) |
| §10 | 10. Dev portal | [dev-portal.md](dev-portal.md) |
| §11 | 11. Risks | [architecture.md](architecture.md#risks) |
| §12 | 12. Process model: a recorder daemon and a UI that can leave | [daemon.md](daemon.md#process-model); [decision 0024](decisions/0024-one-binary-three-processes.md), [decision 0009](decisions/0009-capture-worker-only-while-league-runs.md) |
| §12, “The `core` module is the precondition” | The `core` module is the precondition | [daemon.md](daemon.md#the-core-module-is-the-precondition) |
| §12, “The `rpc` passthrough” | The `rpc` passthrough | [daemon.md](daemon.md#the-rpc-passthrough) |
| §12, “Launch modes and the window” | Launch modes and the window | [daemon.md](daemon.md#launch-modes-and-the-window) |
| §12, “The tray, and what the close button does” | The tray, and what the close button does | [daemon.md](daemon.md#the-tray-and-what-the-close-button-does) |
| §12, “Start on login” | Start on login | [daemon.md](daemon.md#start-on-login) |
| §12, “Notifications” | Notifications | [daemon.md](daemon.md#notifications) |
| §12, “One notifier, one seam” | One notifier, one seam | [daemon.md](daemon.md#one-notifier-one-seam) |
| §12, “The split, as it actually stands” | The split, as it actually stands | [daemon.md](daemon.md#the-window-is-a-client-of-the-daemon) |
| §12, “Moving execution moved the seams, and three of them were left behind” | Moving execution moved the seams, and three of them were left behind | [daemon.md](daemon.md#the-seams-the-daemon-has-to-set) |
| §12, “The check moved because the refusal has to” | The check moved because the refusal has to | [daemon.md](daemon.md#the-check-runs-in-the-daemon) |
| §12, “Installing one” | Installing one | [daemon.md](daemon.md#installing-one) |
| §12, “The tray owns the main thread” | The tray owns the main thread | [daemon.md](daemon.md#the-tray-owns-the-main-thread) |
| §12, “Login starts the daemon, and `--hidden` is gone” | Login starts the daemon, and `--hidden` is gone | [daemon.md](daemon.md#start-on-login) (the `--hidden` history is deleted) |
| §12, “The tray icon is the daemon's, and only the daemon's” | The tray icon is the daemon's, and only the daemon's | [daemon.md](daemon.md#the-tray-icon-is-the-daemons-and-only-the-daemons) |
| §12, “The capture worker: a third mode, and only while League runs (#241)” | The capture worker: a third mode, and only while League runs (#241) | [daemon.md](daemon.md#the-capture-worker); [decision 0009](decisions/0009-capture-worker-only-while-league-runs.md) |
| §13 | 13. Logging | [daemon.md](daemon.md#logging) |
| §13, “Reading it back” | Reading it back | [daemon.md](daemon.md#reading-it-back) |
| §13, “The libobs worker's log” | The libobs worker's log | deleted |
| §13, “The own backend's summary lines” | The own backend's summary lines | [capture.md](capture.md#the-summary-lines) |
| §13, “Why not `tracing`” | Why not `tracing` | [daemon.md](daemon.md#why-not-tracing) |
| §13, “The three things that deliberately do not go through it” | The three things that deliberately do not go through it | [daemon.md](daemon.md#the-three-things-that-deliberately-do-not-go-through-it) |
| §14 | 14. Updates | [daemon.md](daemon.md#updates); [decision 0025](decisions/0025-updates-notify-not-auto-install.md) |
| §14, “It notifies; it does not auto-install” | It notifies; it does not auto-install | [daemon.md](daemon.md#it-notifies-it-does-not-auto-install); [decision 0025](decisions/0025-updates-notify-not-auto-install.md) |
| §14, “Quiet about interrupting, not about telling” | Quiet about interrupting, not about telling | [daemon.md](daemon.md#quiet-about-interrupting-not-about-telling) |
| §14, “Windows only” | Windows only | [daemon.md](daemon.md#windows-only) |
| §14, “The capture backend has to be shut down first” | The capture backend has to be shut down first | [daemon.md](daemon.md#the-capture-worker-and-the-installer) (the libobs text is deleted) |
| §14, “The devtools bundle must never update itself” | The devtools bundle must never update itself | [daemon.md](daemon.md#the-devtools-bundle-must-never-update-itself) |
| §14, “Where the code is, and why it is split there” | Where the code is, and why it is split there | [daemon.md](daemon.md#where-the-code-is-and-why-it-is-split-there) |
| §14, “The signing key is permanent” | The signing key is permanent | [ci-and-releases.md](ci-and-releases.md#signing) |
| §14, “Update signing is not code signing” | Update signing is not code signing | [ci-and-releases.md](ci-and-releases.md#signing) |
| §15 | 15. Release channels and what a version number means | [ci-and-releases.md](ci-and-releases.md#version-and-channels); [decision 0026](decisions/0026-alphas-are-prereleases.md) |
| §15, “The number a human moves, and the number CI counts” | The number a human moves, and the number CI counts | [ci-and-releases.md](ci-and-releases.md#version-and-channels) |
| §15, “Alphas are prereleases, and that does the channel separation for free” | Alphas are prereleases, and that does the channel separation for free | [decision 0026](decisions/0026-alphas-are-prereleases.md) |
| §15, “The guard that will actually fire” | The guard that will actually fire | [ci-and-releases.md](ci-and-releases.md#version-and-channels) |
| §15, “The one-time reset, and what it costs” | The one-time reset, and what it costs | deleted |
| §15, “The channel picker” | The channel picker | [ci-and-releases.md](ci-and-releases.md#version-and-channels) |
| §15, “The installer's shortcut names a binary, and this crate builds two” | The installer's shortcut names a binary, and this crate builds two | [ci-and-releases.md](ci-and-releases.md#the-installers-shortcut-is-checked-against-what-was-built) |
| §16 | 16. The capture gate, and what it is allowed to decide | [decision 0003](decisions/0003-our-own-capture-backend.md); [capture.md](capture.md); [measurement.md](measurement.md#6-results) |
| §16, “The three arms” | The three arms | deleted |
| §16, “The premise Q1a was written on is false” | The premise Q1a was written on is false | deleted |
| §16, “Stage 1 can be answered by the shipping build” | Stage 1 can be answered by the shipping build | deleted |
| §16, “What "root PID documented" is asking” | What "root PID documented" is asking | deleted (the measured row is in [measurement.md](measurement.md#62-the-capture-gate)) |
| §16, “What the drift row is measuring” | What the drift row is measuring | [measurement.md](measurement.md#62-the-capture-gate) (the three figures, in the closing paragraph) |
| §16, “What the spikes are allowed to decide” | What the spikes are allowed to decide | deleted |
| §16, “P0a's keep-list, and where a trimmed backend may go” | P0a's keep-list, and where a trimmed backend may go | deleted |
| §16, “The measurements” | The measurements | [measurement.md](measurement.md#62-the-capture-gate) (the P0c-1 and P0c-2 rows, verbatim; the P0a and P0b rows are deleted) |
| §16, “The outcome” | The outcome | [decision 0003](decisions/0003-our-own-capture-backend.md) |
| §16, “The QPC question, and how a recording answers it” | The QPC question, and how a recording answers it | [capture.md](capture.md#the-clock) |
| §16, “The sink writer retired, and how the encoders are driven” | The sink writer retired, and how the encoders are driven | [capture.md](capture.md#how-the-encoders-are-driven) |
| §16, “The switch, and when it applies” | The switch, and when it applies | deleted |
| §17 | 17. Contract and transport | [daemon.md](daemon.md#the-pipe) |
| §17, “Newline-delimited JSON, not a length prefix” | Newline-delimited JSON, not a length prefix | [daemon.md](daemon.md#newline-delimited-json-not-a-length-prefix) |
| §17, “Requests carry ids because replies overtake each other” | Requests carry ids because replies overtake each other | [daemon.md](daemon.md#requests-carry-ids-because-replies-overtake-each-other) |
| §17, “Events are a bounded broadcast, and lag is a frame” | Events are a bounded broadcast, and lag is a frame | [daemon.md](daemon.md#events-are-a-bounded-broadcast-and-lag-is-a-frame) |
| §17, “A skewed protocol refuses rather than adapts” | A skewed protocol refuses rather than adapts | [daemon.md](daemon.md#a-skewed-protocol-refuses-rather-than-adapts) |
| §17, “The server is generic over the stream, and that is load-bearing” | The server is generic over the stream, and that is load-bearing | [daemon.md](daemon.md#the-server-is-generic-over-the-stream-and-that-is-load-bearing) |
| §17, “The endpoint is the single-instance lock, and there is no separate mutex” | The endpoint is the single-instance lock, and there is no separate mutex | [daemon.md](daemon.md#the-endpoint-is-the-single-instance-lock-and-there-is-no-separate-mutex) |
| §17, “The name is scoped by build identity” | The name is scoped by build identity | [daemon.md](daemon.md#the-name-is-scoped-by-build-identity) |
| §17, “The pipe's ACL is explicit, not inherited” | The pipe's ACL is explicit, not inherited | [daemon.md](daemon.md#the-pipes-acl-is-explicit-not-inherited) |
| §17, “Paths without an `AppHandle`” | Paths without an `AppHandle` | [daemon.md](daemon.md#paths-without-an-apphandle) |
| §17, “One log file per process” | One log file per process | [daemon.md](daemon.md#one-log-file-per-process) |
| §17, “Each build has its own data folder” | Each build has its own data folder | [daemon.md](daemon.md#each-build-has-its-own-data-folder) |
| §17, “Startup and shutdown order” | Startup and shutdown order | [daemon.md](daemon.md#startup-and-shutdown-order) |
| §17, “The UI opens its log before the builder, for the same reason” | The UI opens its log before the builder, for the same reason | [daemon.md](daemon.md#the-ui-opens-its-log-before-the-builder-for-the-same-reason) |
| §17, “A setting the daemon acts on gets its own command” | A setting the daemon acts on gets its own command | [daemon.md](daemon.md#a-setting-the-daemon-acts-on-gets-its-own-command) |
| §18 | 18. The licensing exit | [licensing.md](licensing.md); [history.md](history.md#libobs) |
| §18, “Deletion first, and the licence in one commit” | Deletion first, and the licence in one commit | [history.md](history.md#libobs) |
| §18, “Written from Microsoft's documentation, never from the fork” | Written from Microsoft's documentation, never from the fork | [licensing.md](licensing.md#2-derived-code-audit-50) |
| §18, “Notices are generated from what ships, and checked” | Notices are generated from what ships, and checked | [licensing.md](licensing.md#5-third-party-notices-85) |
| §18, “What survives, and what does not change” | What survives, and what does not change | [history.md](history.md#libobs) |
| §19 | 19. The Svelte migration: what WS4.1 decided | [frontend.md](frontend.md#the-root-and-how-it-mounts), [two type gates](frontend.md#two-type-gates-not-one) |
| §19, “The root mounts beside the views, not around them” | The root mounts beside the views, not around them | [frontend.md](frontend.md#the-root-and-how-it-mounts) |
| §19, “`router.ts` owns the join” | `router.ts` owns the join | [frontend.md](frontend.md#the-root-and-how-it-mounts) |
| §19, “Mount once, and do not tie it to view changes” | Mount once, and do not tie it to view changes | [frontend.md](frontend.md#the-root-and-how-it-mounts) |
| §19, “The tokens moved, and nothing else did” | The tokens moved, and nothing else did | deleted |
| §19, “Two type-checkers, on purpose” | Two type-checkers, on purpose | [frontend.md](frontend.md#two-type-gates-not-one) |
| §19.1 | 19.1 The dev portal was reworked, not retired | [dev-portal.md](dev-portal.md#how-a-panel-is-rendered) |
| §19, “The stylesheet moved; it did not scatter” | The stylesheet moved; it did not scatter | deleted |
| §20 | 20. VOD review (WS9): the provisional P0 defaults | [decision 0027](decisions/0027-review-belongs-to-a-game.md); [frontend.md](frontend.md#the-review-form-ws9); [data-model.md](data-model.md#the-review-tables-outlive-the-recording) |
| §21 | 21. Derived data: keep the documents, re-derive the rest (#349) | [decision 0028](decisions/0028-keep-raw-league-documents.md); [data-model.md](data-model.md#derived-data-is-re-derived-from-the-archive) |

## docs/windows-verification.md

The sections code cites by number. All other sections are deleted.

| Old reference | Old heading | Now |
|---|---|---|
| §4.1 | 4.1 The daemon dying under the UI | deleted |
| §5, §5.0 to §5.0.6 | 5. Resource measurements, and the launch, tray, login, notification, update, daemon and client checks | deleted (the memory table header is in [measurement.md](measurement.md#61-the-memory-table)) |
| §5.1 | 5.1 Capture-backend lifecycle | deleted |
| §5.2 | 5.2 Memory, by the v2 method | [measurement.md](measurement.md#61-the-memory-table) (the table header and the `measure.ps1` command, without the empty rows) |
| §6 | 6. Open questions specific to the capture backend | deleted |
| §9 | 9. The capture backend switch | deleted |
| §10 | 10. Installing over a running app | deleted |
| §10.1 | 10.1 Updating over a release that had libobs | [windows-verification.md](windows-verification.md#the-first-build-only) (four of its eight checks) |
| §11, §11.1 to §11.7, §11.9 | 11. The own backend | deleted |
| §11.8 | 11.8 The exit run | [measurement.md](measurement.md#63-the-exit-run) (the rows for the current backend, as recorded) |
| windows-verification.md (plain mentions) | the document as a whole | [windows-verification.md](windows-verification.md), now a one-page release checklist |
| measure.ps1: "docs/windows-verification.md section 5" | (printed text) | [measurement.md](measurement.md#6-results) |

## Other documents

| Old document | Now |
|---|---|
| `docs/product-design.md` | deleted; one paragraph in [history.md](history.md) |
| `docs/provenance.md` | deleted; [history.md](history.md#where-kage-came-from) |
| `docs/workstreams.md` | deleted; [history.md](history.md#the-v1-to-v2-rewrite-and-its-workstreams) keeps its permalinks |
| `docs/licensing.md` §1 to §5, `docs/measurement.md` §1 to §4 | unchanged numbers and headings |
| `docs/frontend.md` "The Svelte seam", cited at `src/lib/index.ts:7` | the heading never existed; [frontend.md, "The root, and how it mounts"](frontend.md#the-root-and-how-it-mounts) is what the citation means |
