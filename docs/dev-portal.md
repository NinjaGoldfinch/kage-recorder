# Dev portal

A second window (`dev.html`) that exercises the whole backend: every command,
every table, the retention decision, and the state machine: none of which the
app's own UI can reach.

Most of the backend can only be driven through it. If you are working on the
supervisor, the DB, retention or the review player, this is your loop.

```bash
npm run tauri:dev   # note the colon; plain `tauri dev` omits the feature
```

`tauri:dev` passes `--features devtools` and layers `tauri.devtools.conf.json`
over the config, exactly as the CI bundle does. Without the feature the
portal's window and every `dev_*` command are absent, and the main window hides
its own "Dev portal" button accordingly. Without the config the library still
opens in the right folder, but the player cannot load a recording (see below).

---

## It is compiled out of shipped builds

Two independent gates, both off by default:

```mermaid
flowchart TB
    subgraph Rust
        F["Cargo feature `devtools`"] --> D1["src-tauri/src/dev/*"]
        F --> D2["dev_* commands in generate_handler!"]
    end
    subgraph Frontend
        E["env KAGE_DEVTOOLS"] --> D3["vite.config.ts second rollup input"]
        D3 --> D4["dist/dev.html"]
    end
    N["npm run tauri:dev"] --> F
    N --> E
    B["npm run build"] -.->|"cannot emit"| D4
    C["cargo build (default)"] -.->|"cannot register"| D2
    style B fill:#ffebee,stroke:#c62828
    style C fill:#ffebee,stroke:#c62828
```

**Availability is detected, not configured.** The main window calls
`dev_open_portal` and hides its button when the command isn't registered, so
there is no second frontend flag that could drift from the Rust side.

**It is never attached to a release.** It carries raw SQL execution, arbitrary
row writes, a database wipe and state-machine injection: none of which has
any business in a public download. It was once attached to the release with a
note reminding whoever published it to delete the asset first; a reminder is
one forgotten click from shipping all of that, so the asset is now simply
never there. CI uploads it as a workflow artifact instead, which
expires on its own and cannot be published by accident.

## How a panel is rendered

A panel is a Svelte component under `src/lib/components/dev/panels/`.
`DevApp.svelte` reads the hash, picks the component out of a registry, and
renders it inside a `{#key}` whose value is the panel id and a generation
counter. Navigating changes the id; pressing `r` or receiving a
`library-changed` bumps the counter. Either way the old component is destroyed
and a new one is created, which is what a panel's load effect keys off.

Panels get their arguments two ways, and the distinction is load-bearing:

- **`route.payload`** is the one path segment after the panel id. `#/library/12`
  is what lets the main window's rows open the portal *on* a recording. It is
  small by construction and it is in the URL, so the link can be shared and
  reopened. Only the Library panel takes one.
- **`ctx.takeHandoff()`** is a value one panel passes to another in memory,
  consumed on read. The only caller is Fixtures sending a fixture body to
  Simulate, and the captured `eog-stats-block` is 99 KB of nested JSON, which
  is not something to put in a URL.

### The parts that are not components

Pure decisions live in `src/lib/dev/` and are unit-tested: the panel registry
and hash route (`panels.ts`), value formatting (`format.ts`), command argument
coercion (`args.ts`), the seed presets (`seed.ts`), log filtering (`log.ts`),
the SQL console's snippets and cell parsing (`sql.ts`), the diagnostics
concerns (`diagnostics.ts`) and the scripted simulate input (`simulate.ts`).
`src/dev/` keeps what talks to the backend: `ipc.ts`, `types.ts` and the
generated `commands.generated.ts`, plus a `main.ts` that finds the root and
mounts.

## Panels and what each one exists to solve

| Panel | Exists because |
|---|---|
| **Overview** | The state machine diagram with the live state lit, the daemon's recorder (backend, capturing, current file, capture worker) from `dev_health`, plus `dev_session_snapshot`: markers and samples accumulating *during* a recording were previously invisible, since `game_state_status` only carries the last finalized one |
| **Seed** | There was no seed script anywhere, so the library, its filters and sort, retention and the entire review player could only be exercised by finishing a real game on Windows. Writes real files, rows, markers with the payload shapes `classify_event` produces, and a 1 Hz advantage curve |
| **Simulate** | The supervisor's async glue was only drivable by real League polling. Dispatches `StateEvent`s into the live supervisor (really starting and stopping the recorder; a gameflow phase is also published as `LcuPhase`, as the real watcher does, so the upload queue and the snapshot's League status hear it), injects Live Client Data payloads through the real `MarkerTracker` (a mid-game payload injected as a recording's first poll adds no markers, because a recording does not inherit the events from before it began, and the report says so), and replays a scripted game at a speed multiplier until it finalizes into a real row (a replay at a speed other than 1 is not a clock at real speed, so its recording reads "not measured" and gets no trim, no gold curve and a `null` offset). Its League API probes cover the paths that need a running client: `dev_lcu_get` for any raw endpoint, `dev_champion_name` for the asset-store lookup as the code actually performs it, `dev_fetch_match_summary` for one un-retried post-game fetch, and `dev_patch_match_summary` for the whole deferred patch: retry schedule, `UPDATE` and all: against a recording already in the library, without playing a game first |
| **Fake server** | The upload queue needs a server, and a developer has none to point it at. Starts a fake `kage-api` and object store on 127.0.0.1 (`dev::fake_server`, the devtools build only) and drives it from the panel. **Start** saves `cloud.api_base` (absent is saved as absent, not as an empty string), writes the fake's address, and links the token `kgd_devtools_fake_server` through `cloud_link_with_token`, so the queue is told. It is refused while this PC holds a link: the portal never revokes a token it did not make. The devtools build has its own identifier and so its own data folder, pipe and Credential Manager target, so a link made here never touches the release build's token. **Stop** unlinks, but only a link whose address is the fake's, puts `cloud.api_base` back (or removes it) and stops the listener; after a restart, when nothing is listening, it works from the address saved in `settings_kv`, and a link to anywhere else is left and said so. Four controls: **Stall** holds every store `PUT` of a part number (a re-sent one too) until **Release**, or the next `PUT` to arrive when no number is given; **Expire uploads** makes every upload in progress answer `410 UPLOAD_EXPIRED`; **Quota exceeded** answers `409 QUOTA_EXCEEDED` to a new upload; **Start a game** and **End the game** send `lockfile_present` (from Idle) then `gameflow_phase ChampSelect`, and `gameflow_phase EndOfGame`, through `dev_dispatch_state_event`, the same state events Simulate sends, so there is no second way to move the supervisor. Champion select counts as a game to the queue and does not start the recorder; a game that does is Simulate's `InProgress`. The panel polls `dev_fake_server_status` once a second and lists the fake's uploads, VODs and held parts. Uploads need a recording that passes pre-flight: a real one, or `fixtures/preflight/good.mp4` in the recordings folder (Seed's `sample.mp4` has no audio and is refused). Rows queued against the fake keep its upload ids: cancel them before linking a real server. To try linking by code, unlink in Settings while the fake runs, press Link this PC, and use **Approve**, **Refuse** or **Expire** (`dev_fake_server_link_code`). |
| **Retention** | `set_retention_policy` saves *and* enforces, with no preview. `select_for_deletion` is pure and takes an injected clock, so this panel dry-runs it: including at a fabricated "now", to test an age rule without waiting days |
| **Database** | Schema browse, paged table reads, row insert/update/delete, raw SQL, full reset |
| **Commands** | Every registered command, invocable by hand, with a drift banner (below). Also the only home of `dev_trim_lead_in` (below), which is a one-off per recording rather than a workflow worth a panel |
| **Recorder** | The **daemon's** capture backend, which nothing else in the portal named: its `backend_name()` (`own (ready: <encoder>)`, or why it is unavailable), whether it is capturing, the file it is writing, and whether its capture worker process is up. All of it from `dev_health`, answered by the daemon (#282). No manual start or stop; see below |
| **Fixtures** | Read/write `fixtures/`, toggle live capture at runtime: the replay mode the fixture strategy always called for. Capture is **on by default until v1.0** ([league-client.md](league-client.md#fixtures)), so this panel is now mostly for turning it *off*. Also home to the **LCU event recorder**: `dev_event_capture_start` writes every WebSocket frame the client emits to a JSONL file, unfiltered, and `dev_event_uris` says which endpoints appeared so a capture can be searched rather than read. Unfiltered is the point \u2014 a URI filter presupposes knowing which endpoint carries what you are hunting, and it was built for the opposite case: #149 needs an LP change that the end-of-game block does not carry and neither ranked endpoint reports, while the client plainly knows it. A listed fixture opens into a textarea, and from there into the OS's own editor \u2014 the captured `eog-stats-block` is 99 KB of nested JSON and a 16-row textarea is not a way to read it. Also home to `dev_shape_report`, which reads those captures back and says what the parser did *not* understand: event names with no `classify_event` arm, events it could not deserialize at all: reported with the JSON that broke them, which is the thing the `debug!` line used to throw away: fields that arrived as the wrong JSON type, keys on events that nothing reads, and files that are not JSON at all. The mistyped-field check earned itself on the first real capture: `Stolen` arrives as the string `"False"` six times, absorbed by `flexible_bool` and reported nowhere until now. Those first two are the whole diagnosis between them: an event that parsed and classified to nothing and an event that never parsed both show up as a missing marker and want opposite fixes. Capture had been write-only: every shape bug so far (`HordeKill`, the payload behind #74) was sitting in a captured file before anyone knew, because nothing ever looked. A **report, not a validator**: the parser's leniency is deliberate and nothing here changes what it accepts |
| **Library** | One recording from every source that knows something about it (#99). The row including columns the UI never renders, **where each value came from**, marker and sample counts with gold counted apart, the alignment offset, and the scoreboard and diagnostics parsed. Also asks the client, on demand: `dev_recording_vs_lcu` runs the same one-shot `fetch_match_summary` the deferred patch uses and lays its answer beside the row, field by field, leading with a count of what disagrees. Two views of one match should never differ, so a disagreement almost always means the wrong `game_id` was matched: the thing that silently mislabels a library. It is fetched on demand rather than with the report because it needs a running client, and a panel that would not open without one is useless for the offline half of what it shows. **And it acts.** An Act-on-it block runs the deferred patch, the backfill against this row alone, the loading-screen trim, and opens the file or shows it in the file manager: every one an existing command pointed at the row in front of you, which is why #99 could describe this half as wiring. The report itself stays a pure read and lives in a separate module from the actions, so opening the inspector still cannot change what it describes; only a press can. Every action re-reads the report when it finishes, because an inspector showing pre-write values would be worse than one showing nothing. Also carries the ranked probes for #149: `dev_ranked_stats` for one player's standing and `dev_lobby_rank` for a whole lobby's median, both reading the same document the two ranked endpoints return. Reachable two ways: from the panel's own list, and from the 🔎 on any row in the main window, which opens the portal *on* that recording via `#/library/<id>`. That affordance is revealed by the same probe as the portal button (asked for, never configured) and re-applied after every grid render, since the library rebuilds on `library-changed` and the probe resolves once |
| **Diagnostics** | A recording's card tells you what it contains; nothing told you what the finalize *observed*. Reads `recordings.diagnostics_json` (migration 7) for the 25 most recent and leads with what is wrong or missing, never matched in `allPlayers`, no game id, an alignment that was never proven, or polling that stopped well before the recorder did (the #74 fingerprint). A row of eleven numbers is not an answer |
| **Cloud commands** | The device account and the upload queue are in the Commands panel's `Cloud` group: `cloud_status`, `cloud_link_start`, `cloud_link_status`, `cloud_link_cancel`, `cloud_link_with_token` and `cloud_unlink`, `cloud_get_policy` and `cloud_set_policy` (the automatic upload policy; the set is marked dangerous), and `upload_enqueue`, `upload_retry`, `upload_pause_all`, `upload_resume_all`, `upload_list`, `upload_cancel` and `cloud_delete_vod`, each an RPC to the daemon. `upload_cancel` and `cloud_delete_vod`, with the link and unlink, are marked dangerous: a cancel aborts an upload and a delete removes the cloud copy. Each id-taking one has one `recordingId` argument. The log shows the `token` of `cloud_link_with_token` redacted |
| **Log** | Two logs: the backend's own file (the one a release build writes too, since a shipped app has no console) and the portal's IPC calls (the `token` of `cloud_link_with_token` is shown as `<redacted>`; the real one is still sent). Filter by level and tag, search, switch between rotated files. `live-poll` is hidden by default: at 1 Hz it buries everything else. Filtering runs in Rust because the file is capped at 5 MiB. It also lists any other file in the directory; the lines of one this app did not write carry no level, so the level filter lets level-less lines through rather than emptying the view |

## The Recorder panel has no manual controls

It used to have Start and Stop buttons that called `start_recording` and
`stop_recording`. Those reach the **daemon's** recorder, over `rpc`,
and they reach it **around the supervisor**: the state machine does not know
about either call. With the recorder in the UI process that was a way to watch
the stub write a file; with it in the daemon it is a way to break a recording:

- **With no game running** both real backends fail the start, because each
  records the game window and there is none. The stub is the only backend the
  button ever worked on.
- **During a game** the supervisor is already recording, so Start is refused
  with `AlreadyRecording`, and Stop ends the supervisor's recording under it:
  the finalize then finds nothing to stop, tells the user the recording could
  not be finished, and never finishes its row.
- **In between**, a manual start holds the recorder, so the game that follows
  is refused by it and goes unrecorded.

There is no path that starts a recording through the supervisor without the
state machine, and inventing one would be a second way to record that the
first does not know about. So the buttons are gone, and the panel sends you to
**Simulate**, whose state events drive the live supervisor: the daemon's
recorder is started and stopped by the path a real game takes, and the
recording is finalized into a row.

The two commands themselves are still production commands ([frontend.md](frontend.md#theming) says why they stay), so the Commands panel can still invoke them by hand,
with that panel's usual lack of guard rails.

## What the portal drove back into the app

Two changes leaked usefully out of it:

- **`library-changed`.** The supervisor now emits it after a finalize (and
  `set_retention_policy` after a deletion), and `src/main.ts` listens. This
  was the first backend→frontend push in the codebase, and it fixed the
  standing bug where a recording that just finished stayed invisible until the
  user pressed Refresh.
- **Runtime fixture toggling.** `fixtures::enabled()` is now an `AtomicBool`
  seeded from `KAGE_RECORD_FIXTURES` rather than a per-call env
  read, so capture can be flipped without relaunching.

## Getting a build with it, without building from source

CI bundles a second Windows installer with `--features devtools`, uploaded as
the workflow artifact `kage-devtools-windows-latest-<sha>`. A push to
`main` produces one, and so does a manual dispatch on any branch:

```bash
gh workflow run ci.yml --ref <branch>
```

Pull requests skip it: it is a second full Windows bundle and dispatching a
run is cheap.

`tauri.devtools.conf.json` renames the product and binary to
`kage-dev` so Windows treats it as a separate application. NSIS keys
the uninstall entry, default install directory and shortcut off `productName`,
so while the two shared one, this installer treated the real install as an
older version of *itself* and tried to uninstall it first: a step that aborts
the whole install with "Unable to uninstall!" if the old uninstaller returns
non-zero or leaves the binary behind (a still-running app is enough).
`mainBinaryName` splits the process name too, so neither build's "close the
running app" check reaches across at the other.

## It has its own library

**The devtools build does not see the release build's recordings** (#222).
`tauri.devtools.conf.json` sets `identifier` to `gg.kagerec.devtools`,
and `daemon::IDENTIFIER` follows it under `--features devtools`, so everything
under the app data folder is the devtools build's own:

| | Release | Devtools |
|---|---|---|
| Data folder | `%APPDATA%\gg.kagerec` | `%APPDATA%\gg.kagerec.devtools` |
| Library, recordings, fixtures, Data Dragon cache, logs | under it | under it |
| Pipe | `kage.gg.kagerec.release` | `kage.gg.kagerec.devtools` |

Sharing one folder would put two daemons recording every game into **one file**, one `recordings` table and one resume sweep, which corrupts both builds' copy of each game. Why the folder is split rather than given a per-build file name is in
[daemon.md](daemon.md#the-pipe), "Each build has its own data folder".

A devtools install therefore starts with an **empty library**. To get data into it:

- **Seed** writes rows, markers and samples; its Review-ready preset copies
  `fixtures/sample.mp4` so the player has a file that decodes.
- **Play a game** with the devtools build running. It records into its own
  folder whether or not the release build is running too.
- **Copy recordings in.** Drop `.mp4` files into the devtools build's
  `recordings\` folder (Overview has a button for it) and restart its daemon:
  the startup reconcile imports untracked files, as it does for the release
  build. Only the file comes across; markers, samples and match summaries stay
  in the release build's database.
- **Fixtures** captured by the release build are in its own `fixtures\`
  folder; copy them across to replay them here.

The portal's Overview shows `app_data_dir`, `db_path` and `recordings_dir` as
the running build resolved them, which is the quickest way to confirm which
library you are looking at.

## Driving the window from a test

A devtools build started with `KAGE_WEBVIEW2_DEBUG_PORT` set to a port opens
WebView2's remote debugging port there, on the main window only, keeping the
arguments wry passes by default (`dev/webview.rs`). Unset, empty or not a port,
nothing changes, and a release build has none of this code. It is Windows only
in effect. While the port is open, any local program can drive the window, and
a devtools build can run raw SQL. The portal is not expected to open while the
variable is set, because WebView2 windows sharing a data folder need the same
browser arguments; this has not been tried. The
[player check](ci-and-releases.md#the-player-is-checked-in-webview2) uses it.

## Cutting the loading screen off a file

`dev_trim_lead_in` rewrites one recording's video in place, cutting the loading
screen off the front and rebasing its markers and samples onto what is left.

**Finalize already does this** ([decision 0021](decisions/0021-dead-ends-skipped-not-cut.md)). The
command is for the recordings made before it did, and for re-running one by
hand where the finalize skipped it: a build with no ffmpeg, or a file still
being written when it reached for it. It is a no-op on anything already
trimmed: the rebase moved the samples with the file, so the measured loading
screen is then under the floor. The post-game tail follows the stored
diagnostics exactly as the finalize's trim does: it comes off only when
`unreadable_at_end` is `false`, so a recording from before that field existed
keeps its end (#305).

What keeps the shared path from being reckless:

- It **probes the trimmed file** instead of trusting the request. `-ss` with a
  stream copy lands on the nearest keyframe at or before the cut, so the amount
  actually removed is up to a GOP less than the amount asked for, and that
  real figure is what markers and samples shift by.
- It **refuses** when the measured removal is not close to the requested one.
  More coming off than asked by over 0.1 s is wrong for a keyframe cut (up to
  0.1 s is accepted as rounding in the two probes; the bound is proposed, not
  measured), and far less means something other than a stream copy happened;
  either way it stops rather than rebasing every marker onto a wrong number.
- It **moves the original aside** rather than overwriting it, and only deletes
  it once both the file and the database agree. A database write that failed
  after the file was replaced would otherwise leave every seek target out by a
  loading screen, which looks exactly like a working recording.

## Where a command runs

There are two processes, and the portal's commands are split
between them by what they need to reach.

| | Runs in | Reached by | Why |
|---|---|---|---|
| 47 `dev_*` commands | the daemon | `rpc` → `dev::dispatch` | They read the database, drive the state machine, ask the recorder, or read the log, and the daemon owns all four |
| `dev_open_portal`, `dev_show_window`, `dev_open_data_dir`, `dev_reveal_recording`, `dev_open_fixture` | the UI | a Tauri command | A window, or the OS file manager. An Explorer window opened by a background daemon can land behind the foreground app |
| `dev_env_info` | the UI | a Tauri command | It reports *this* process's paths and build, which is a different answer in each and is meant to be. It says nothing about the recorder, because the UI's records nothing: the daemon's is in `dev_health` (#282) |
| `dev_registered_commands` | the UI | a Tauri command | Its rejection in a shipped build is how the portal decides it exists |

The split lives in `contract::portal` as two tables, `dev_ui_command_table!`
and `dev_rpc_command_table!`, and which table a row is in is the whole of the
decision. `lib.rs` registers the first, `dev::dispatch` expands the second into
`match` arms, and the portal's generated catalogue reads both and marks each
entry `overRpc`.

**The portal drives the daemon.** Its `invoke('rpc', ...)` reaches `lib.rs`'s
`rpc`, which forwards over the pipe rather than dispatching in the
UI process. So Overview's counts and recorder, Recorder's backend, Database's tables, Simulate's state injection
and Log's files all describe the daemon: the process that owns the library, the
supervisor and the recorder. The Log panel's active file is
`daemon-devtools.log`, because the portal only exists in a devtools build and
that build names its logs after itself (#202). `ui-devtools.log` shows up in the
same list through the directory scan, and so do a release build's `daemon.log`
and `ui.log` when one is installed beside it, and any file an earlier release
left there: they share the directory, but no longer a file.

The seven UI-table commands are the exception and are meant to be: they report or
act on *this* process, which is the one with a window.

## Known limits

- **The TS command registry is hand-maintained.** This project has no type
  codegen, and `src/dev/registry.ts` carries help text and argument specs that
  no macro could generate, so it stays a manual list. The Commands panel shows
  a banner when it disagrees with the backend: that catches drift without
  preventing it.
- **The Rust half can no longer drift.** `dev_registered_commands` returns
  `core::command_names()`, generated by the same `dispatch_table!` invocation
  that generates the dispatch `match` arms, plus `open_recordings_folder`
  which is a real Tauri command rather than a table entry because it drives the
  desktop shell ([daemon.md](daemon.md#process-model)).
  `generate_handler!` still cannot host a `#[cfg]`, so `lib.rs` still has two
  lists, but they are `rpc` + `open_recordings_folder` and the `dev_*` set
  the production surface is no longer spelled out in them at all.
- **Almost every command is invoked through `rpc`, not by name.** The portal's
  invoke layer (`src/dev/ipc.ts`) routes through the passthrough, and since
  that includes forty-seven of the `dev_*` commands, which are reached by name
  through `dev::dispatch` rather than registered individually. The IPC log
  still records the logical command name rather than `rpc`, so the Commands
  panel reads the same as before.

  Which way a command goes is not a list in TypeScript: `COMMANDS` is generated
  from the two Rust tables and each entry carries `overRpc`, so `ipc.ts` reads
  the answer rather than deciding it. Seven `dev_*` commands are still registered
  directly, and `dev_ui_command_table!`'s header says why for each: five drive
  the desktop shell or a window, `dev_env_info` reports the process it runs in,
  and `dev_registered_commands` has to keep rejecting in a shipped build
  because that rejection is how `devportal.ts` decides the portal exists.
- **The three update commands always refuse here.** The portal only exists in
  a `--features devtools` build, and that is exactly the build where
  `updates_enabled()` is false: a dev bundle that updated itself would
  replace itself with the production app. So `get_update_status` reports
  `unsupported` and the other two return "updates are not available in this
  build". They are listed because they are production commands, not because
  the portal can drive them
  ([daemon.md](daemon.md#updates)).
- **Seeded placeholder files are sparse and will not decode.** The
  Review-ready preset copies `fixtures/sample.mp4` instead: a synthetic
  6-second clip checked in for this purpose (see `fixtures/README.md`). It has
  no audio track, so the player's mute and volume controls still cannot be
  exercised against it, and neither can stem playback. The Seed panel does
  write varied `audio_tracks_json` layouts across the seeded rows, so the stem
  *picker* renders (including the single-track case, where it must not appear
  at all); selecting a stem then fails at extraction, since there is no audio
  to extract.
- **Retention fixtures use sparse files**, so a 3 GiB recording costs a few
  hundred bytes of real disk.
