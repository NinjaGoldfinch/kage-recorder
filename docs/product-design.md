# Product design and implementation history

What this product is, the decisions that shaped it, and how it was actually
built: in what order, and why that order.

This document is also where the project's **phase vocabulary** lives. The
build was planned and executed as eleven numbered phases, and for a while
those numbers were scattered through source comments (`Phase 6`, `pending
Phase 8`). That was useful while the plan was the main artifact and confusing
once the code was. The numbers are collected here instead; the code now
describes what it does, not which phase produced it.

- The *why* behind individual technical decisions: [DEVELOPMENT.md](../DEVELOPMENT.md)
- The *what and how* of the code as it stands today: [docs/](README.md)

---

## 1. The product

### The problem

Improving at League means reviewing your own games, and the tools for that are
all bad in the same way: they make you do work before you get any value.

- **OBS** records anything, which means configuring scenes, sources, hotkeys
  and output settings, then remembering to press record. Miss the start of
  the game and the VOD is worthless.
- **Riot's own replays** (`.rofl`) give full camera control but only play on
  the exact patch they were recorded on, and require launching the game
  client to watch anything.
- **Third-party recorders** that solve the automation problem tend to be
  Electron apps that cost 400 MB of disk and 300 MB of RAM to sit idle, or
  they capture via injection, which is not survivable under a kernel
  anti-cheat.

And every recorder shares one problem: a 35-minute VOD is an undifferentiated
block. Finding the fight you died in means scrubbing.

### The product

A recorder that you install, and then never interact with until you want to
review something.

1. **It knows when you are playing.** The League Client exposes a local API
   with the current gameflow phase. That is the entire trigger: no button, no
   hotkey, no scene.
2. **It knows what happened.** The Live Client Data API reports kills, deaths,
   objectives and per-player state once a second while a game runs. Those
   become markers on the VOD timeline, so "show me my deaths" is a click, not
   a scrub.
3. **It stays out of the way.** Small install, near-zero idle cost, and a
   retention policy that ships on, so a week of ranked doesn't quietly consume
   the disk.

### What it must never do

These are constraints, not preferences. Anything violating them is out of
scope rather than a trade-off to weigh, and the reasoning is in
[DEVELOPMENT.md §1](../DEVELOPMENT.md#1-hard-constraints).

- **Never inject into the game process.** League runs under Riot Vanguard, a
  kernel anti-cheat. OBS-style "Game Capture" hooking is exactly the behaviour
  it exists to detect. Capture is Windows Graphics Capture only.
- **Never read memory or inspect packets.** Two official local HTTP APIs
  provide everything needed.
- **Never treat "lightweight" as a vibe.** Install size and idle RAM are
  numbers with targets.

## 2. The five product decisions that shaped the build

| Decision | Consequence for the implementation |
|---|---|
| **Zero-config recording** | The trigger has to come from the client, so LCU integration is core infrastructure, not an integration nicety. It also means the state machine must handle every way a game can end badly (crashes, dodges, reconnects) because there is no user to press stop. |
| **Event-tagged timeline** | A second data source (Live Client Data) polled during play, its own time base, and an alignment problem: recording starts on the loading screen, before game time zero. |
| **Retention is a launch feature** | 1080p60 at 8 Mbps is ~3.5 GB/hour. Shipping without retention means uninstalls in week two, so the policy ships **on** (50 GiB / 30 days) rather than waiting for the user to find a settings screen. |
| **Lightweight** | Tauri over Electron: an OS webview and a ~10 MB shell instead of a bundled Chromium. It also rules out the most proven architecture in this space (Electron + obs-studio-node) on footprint alone. |
| **No injection, ever** | Rules out the best-supported capture path, forces a patched fork of the libobs binding crate, and makes real-hardware Vanguard verification a gate on calling the project done. |

## 3. How it was built

### The strategy: one risky piece, isolated behind a trait

The project has exactly one part that is genuinely hard to develop: the
capture backend. It is Windows-only, it links a large C library, it cannot be
tested in a VM (Vanguard refuses hypervisors), and it needs a real GPU.

Everything else, from client integration and the state machine to the library,
the review player and retention, is ordinary application code that happens to
sit on top of it.

So the very first thing built was the boundary between them:

```mermaid
flowchart TB
    subgraph Slow["Slow loop: needs Windows hardware"]
        L["LibObsRecorder<br/><small>WGC + hardware encode</small>"]
    end
    subgraph Fast["Fast loop: develops anywhere"]
        A["State machine"]
        B["LCU + Live Client Data"]
        C["SQLite library"]
        D["Review player"]
        E["Retention"]
    end
    T{{"Recorder trait<br/>start · stop · is_recording"}}
    A --> T
    T --> L
    T --> S["StubRecorder<br/><small>copies a fixture MP4</small>"]
    style T fill:#ede7f6,stroke:#5e35b1
    style Slow fill:#ffebee,stroke:#c62828
    style Fast fill:#e8f5e9,stroke:#2e7d32
```

The stub is not a mock. It takes real time, writes a real playable file into
the real recordings directory, and returns a real path. That is what let every
phase after the first develop away from Windows in seconds-long loops, with
the Windows-only work deferred until it was the only thing left.

The same idea shows up again inside the app, in a pattern that repeats three
times: **a pure decision function plus a thin I/O wrapper.**
`StateMachine::handle`, `retention::select_for_deletion` and `db::reconcile`
are all pure, directly unit-tested, and wrapped by glue kept deliberately too
small to hide a bug. It is the trait boundary trick applied at function scale.

### The phases

| # | What it delivered | Where it lives now | Status |
|---|---|---|---|
| 1 | Tauri v2 scaffold, the `Recorder` trait, the stub backend | `recorder/` | done |
| 2 | LCU client: lockfile discovery, gameflow watching, match metadata | `lcu/` | done |
| 3 | Live Client Data poller, event → marker pipeline, the game state machine | `live_client/`, `state_machine/` | done |
| 4 | SQLite VOD library, the data model, folder reconciliation | `db/` | done |
| 5 | Review UI: player, marker timeline, VOD browser | `src/review.ts`, `src/library.ts` | done |
| 6 | libobs capture backend: WGC window capture + hardware encode | `recorder/libobs/` | done, **verified against real Vanguard-protected games** |
| 7 | CI: tests on every push and PR, installers and a published release per commit on `main` | `.github/workflows/ci.yml` | done |
| 8 | Integration test on real hardware, Vanguard verification | [windows-verification.md](windows-verification.md) | **done**, across many live games, capture and markers confirmed |
| 9 | Disk retention: max size, max age, pinning, free-space preflight | `retention.rs` | done |
| 10 | YouTube upload (OAuth desktop flow, resumable upload) | [DEVELOPMENT.md §7](../DEVELOPMENT.md#7-youtube-upload-designed-not-built) | not started |
| 11 | `.rofl` replay download alongside video | [DEVELOPMENT.md §8](../DEVELOPMENT.md#8-rofl-replays-designed-not-built) | not started |
| 12 | Background operation: tray icon, close-to-tray, notifications, start-on-login, and the idle-cost work that made staying resident defensible | `tray.rs`, `notify.rs`, `launch.rs` | done, verified on Windows |
| 13 | Splitting the recorder into its own process, so the UI can exit and a webview crash can't take a recording with it | [DEVELOPMENT.md §12](../DEVELOPMENT.md#12-process-model-a-recorder-daemon-and-a-ui-that-can-leave) | in progress |
| 14 | In-app updates on Windows: a background check, a badge, and an install that refuses while a game is being recorded | `update.rs`, `src/update.ts` | built; checks verified, **the install half is not** ([#118](https://github.com/NinjaGoldfinch/ninja-recorder/issues/118)) |
| none | **Dropped:** the macOS `.dmg`. Shipped the stub recorder, could not capture a game, and cost a 10×-billed runner per commit. The cross-platform code stays; only the bundle is gone | [ci-and-releases.md](ci-and-releases.md) | dropped |

### Why that dependency order

```mermaid
flowchart LR
    P1["1 · Recorder trait<br/>+ stub"] --> P3
    P1 --> P6["6 · libobs backend<br/><small>Windows</small>"]
    P2["2 · LCU client"] --> P3["3 · Live Client Data<br/>+ state machine"]
    P3 --> P4["4 · SQLite library"]
    P4 --> P5["5 · Review UI"]
    P4 --> P9["9 · Retention"]
    P6 --> P8["8 · Hardware +<br/>Vanguard verification"]
    P7["7 · CI + installers"] --> P8
    P4 -.-> P11["11 · .rofl download"]
    P5 -.-> P10["10 · YouTube upload"]
    style P6 fill:#fff3e0,stroke:#ef6c00
    style P8 fill:#ffebee,stroke:#c62828
    style P10 stroke-dasharray: 4 4
    style P11 stroke-dasharray: 4 4
```

Two things in that graph are worth defending:

**Phase 6 is late on purpose.** It is the highest-risk work, and conventional
advice says to attack risk first. That advice assumes the risk is *design*
risk: "will this approach work at all?" Here it wasn't; the approach was
already proven by an existing open-source project, so the risk was
*environmental* (Windows box, real GPU, real anti-cheat). Building it first
would have meant doing every subsequent phase on the slow loop for no
information gained. The trait let the risk be scheduled instead of avoided.

**Phase 7 is out of order, deliberately.** CI landed after phase 3, before the
library and review UI existed. The reason is phase 6: the *only* way to test
the capture backend on the Windows box is to install a CI-built installer, and
never cross-compile. Building that pipeline is entirely independent
of app features, so doing it while the app was still small meant phase 6 began
with a working delivery path instead of two unknowns at once.

### What actually happened

The real order, from the commit history:

```mermaid
timeline
    title Build order as executed
    Aug 31 : Planning docs, README, development guide
    Sep 1  : Phase 1, scaffold, Recorder trait, stub
           : Phase 2, LCU client
           : Phase 3, Live Client Data, markers, state machine
           : Phase 7, CI, pulled forward
           : Phase 4, SQLite library
           : Phase 5, review UI
           : Phase 6, libobs capture backend
    Sep 2  : Phase 9, disk retention
           : Faststart remux, Windows CI fixes
    Sep 4  : CI cost and release-notes work
    Sep 5  : App shell and theming redesign (unplanned)
           : Dev portal (unplanned)
           : Release pipeline rework
    Sep 8  : Phase 14, in-app updates (unplanned)
    open   : Phase 8, hardware and Vanguard verification
```

Phases 1 through 7 landed in a single day, which is what the stub-plus-fixtures
strategy bought. The two largest pieces of work after that were **not in the
plan at all**.

## 4. What the plan got wrong

Worth recording, because these are the parts that cost the most time.

### The dev portal was missing from the plan

The plan assumed fixtures plus unit tests would keep the backend developable.
They did, for the *pure* parts. What it missed is that the async half had no
way to be driven at all:

- There was no seed script anywhere, so the library, its filters, retention
  and the entire review player could only be exercised by finishing a real
  game on Windows.
- The supervisor's async glue was only drivable by real League polling.
- `set_retention_policy` saved *and* enforced, with no preview, so testing an
  age rule meant waiting days.
- Markers accumulating *during* a recording were invisible; only the last
  finalized recording was exposed.

The fix was a whole second window ([dev-portal.md](dev-portal.md)), compiled
out of shipped builds behind a Cargo feature. In hindsight this was implied by
the phase 3 fixture design. "The poller and state machine must be runnable in
replay mode against fixtures" was in the design doc from the start, and the
replay mode simply never got built until it became blocking.

**Lesson:** a testing strategy that only covers the pure parts of a codebase
is a partial strategy, and the gap shows up as "this phase is done" claims
that nobody can actually demonstrate.

### The UI was planned as one phase and took two passes

Phase 5 delivered a working review player and VOD browser. It took a second,
unplanned pass (a design-token system, a real app shell with a status strip,
VOD cards, a stats bar and a settings view) before it was something worth
shipping. The frontend was also restructured during that pass from
widget-shaped files into state-ownership-shaped ones
([frontend.md](frontend.md)).

### Four design details flipped under contact

| Planned | Shipped | Why |
|---|---|---|
| Record MKV, remux to MP4 on stop | Fragmented MP4, then a faststart remux on clean stop | Fragmented MP4 survives a crash with no finalization step, but no player can seek it, including the review player itself, so a lossless stream-copy remux was added on top |
| Pull-only; no backend→frontend events | One event, `library-changed` | Polling `list_recordings` to notice a finished game rebuilt the grid every few seconds and fought scroll and focus |
| Match metadata comes from the LCU after the game | It comes from three sources at three different times | The in-game API was already being polled at 1 Hz for markers and turned out to carry champion, KDA, outcome and mode, champion as a *name* so nothing has to resolve an id, and it works in Practice Tool and customs where match history does not. Which `gameId` just ended, the question that kept the LCU path unwired for months, turned out to be the wrong question: the client will say so *during* the game (`/lol-gameflow/v1/session`), which also yields the real `queue` id. Only `role` and `patch` genuinely need the post-game LCU, and that cannot run inside the finalize, because the client is still in `WaitingForStats`, so it is a deferred patch that re-emits `library-changed` when it lands (#51, #52, #53) |
| Frame-by-frame stepping in the review player | Dropped | It was a ±1/30 s time nudge, not a frame seek (no per-recording frame rate is probed anywhere) so it offered precision it did not have. It was removed when the player controls moved inside the video frame, where bar width is scarce |

**Player controls moved inside the video frame.** The review player was built
with its controls in a bar beneath the video, which reads fine embedded and is
broken in fullscreen: `requestFullscreen` renders only the fullscreened
element's subtree, so every control outside it disappeared. That is a layout
decision that turned out to be a functional one.

### Audio was treated as a backend default, and it is a product decision

The eleven phases never mention audio. It appears once in the capture phase as
a single line, `AudioSource::SYSTEM` for desktop loopback, filed under encoding
defaults alongside bitrate and resolution, on the assumption that the user has
no more opinion about it than they do about CBR.

That was wrong in a way the plan couldn't see from the outside. Whether your
own voice is in the VOD, whether your Discord call is, and whether you can
remove either one later are all things people care about, and the last of
them is a *recording-time* decision, because an audio track that wasn't
captured can't be recovered afterwards. A default that silently mixes
everything into one stream forecloses it permanently for every game already
recorded.

The fix (track 0 the combined mix, isolated stems after it;
[DEVELOPMENT.md §2.5](../DEVELOPMENT.md#25-multi-track-audio)) is the same
shape as the retention decision in §2: pick the option that keeps the user's
future choices open, and pay a little for it now. It also needed a second
patch to the capture fork, which is the concrete cost of having treated the
question as settled.

### Shipping every commit made the updater a design problem, not a plumbing one

Phase 7 decided that every commit on `main` publishes a release. That was the
right call for getting builds into people's hands, and it quietly settled the
shape of the updater built much later: with a new version most days, the
obvious auto-updating, toast-on-every-release configuration would have been
unusable. The feature is a dot on a button because the release cadence made
anything louder into noise.

The second constraint came from the product's own promise. An updater that
restarts the app is a feature that can destroy a recording, which is the one
thing this app exists not to do, so it asks, and it refuses while a game is
in progress ([DEVELOPMENT.md §14](../DEVELOPMENT.md)). Neither of those is a
technical difficulty; both are decisions the plan never anticipated needing.

### The phase that was the honest gate has closed

Phase 8, real hardware and real Vanguard, has run across many live games.
Capture, markers, the library, multi-track audio, the tray and the
notifications all hold up. The bet the whole architecture rested on
(§1.1: window capture rather than injection, so Vanguard never has an
opinion) turned out to be right, and it was the one thing that could not be
established any other way.

What is left is smaller and differently shaped: the **install** half of the
updater has never run end to end. It is not a capture risk, it is a delivery
one, and if it fails every fix ships by manual reinstall
([#118](https://github.com/NinjaGoldfinch/ninja-recorder/issues/118)).

The install-size target was also missed, and is recorded as missed rather
than quietly rounded: 248 MB against a 200 MB budget (§1.2). Idle RAM came in
at 9 MB against a 100 MB budget.

## 5. Where the numbers went

Every "Phase N" reference that used to sit in a source comment has been
rewritten to say what it means. The mapping, if you are reading old commits or
issues:

| Old comment said | Now reads as |
|---|---|
| Phase 1 | the `Recorder` trait / the stub backend |
| Phase 2 | the LCU client |
| Phase 3 | the state machine / the marker pipeline |
| Phase 4 | the VOD library / the DB |
| Phase 5 | the review UI / the review timeline |
| Phase 6 | the libobs capture backend |
| Phase 7 | CI |
| Phase 8 | hardware verification: [windows-verification.md](windows-verification.md) |
| Phase 9 | retention |
| Phase 10 / 11 | not built: [DEVELOPMENT.md §7](../DEVELOPMENT.md#7-youtube-upload-designed-not-built) / [§8](../DEVELOPMENT.md#8-rofl-replays-designed-not-built) |

New code should not reintroduce phase numbers. Describe the behaviour, and
link to the document that explains it.

---

## 6. What v2 has changed so far, against v1

v2 is v1 with things replaced underneath it, one workstream at a time. This is
what has actually changed at the time of writing, and, as importantly, what has
not.

### The process model

v1 was one process. The window, the state machine, the recorder, every SQLite
write, the tray, autostart and the updater all lived in it, so closing the
window closed the recorder with it, and a crash in the UI took a recording with
it.

v2 is two. A headless daemon owns everything that must outlive the window, and
the window is a client of it over a named pipe. **Killing the UI now stops
nothing.** That is the whole sentence the workstream exists to make true, and
everything below is in service of it.

| | v1 | v2 |
|---|---|---|
| Recorder, state machine, watchers | in the window's process | the daemon |
| Every SQLite write, every migration | the window | the daemon; the UI opens the library `query_only` |
| Tray icon and its menu | Tauri's event loop in the UI | the daemon, on its own Win32 message pump |
| Desktop notifications | the UI | the daemon, which is what is running when no window is |
| Start on login | starts the UI hidden | starts the daemon alone |
| Update check and install | the UI, via `tauri-plugin-updater` | the daemon, which is the process that knows whether a game is being recorded |
| Dev portal's commands | the UI | the daemon, except six that need a window |

### The contract between frontend and backend

v1 hand-wrote the surface three times: a `generate_handler!` list in Rust, a
registry in TypeScript, and the calls themselves. They drifted, and a drift
banner in the dev portal existed to make that visible rather than to prevent it.

v2 declares commands and events once, in Rust, and generates the TypeScript
client from that declaration. CI fails if the generated files are stale. The
frontend reaches the backend through one `rpc` call routed by name, and since
the split that call is forwarded over the pipe without any view knowing.

### Persistence

v1 held a single `Mutex<Connection>`: correct for one process and wrong for two,
because the UI's library query would block the daemon's marker write. v2 opens
one writer and four `query_only` readers under WAL, and the UI opens the same
file read-only, so a write appearing in the wrong process fails at SQLite rather
than racing.

### The frontend

v1 was vanilla TypeScript reaching into the DOM directly, with `review.ts` and
`library.ts` each owning a screen and no test holding either of them. v2 is
Svelte 5, migrated by strangler so the app kept working at every step: the pure
logic came out of those two files first, then the library, then settings and
the updater, and the review player last as an imperative island, because a
`<video>` element wants to be driven rather than declared. Both files are
deleted, the vanilla shell is gone, and `index.html` is one div.

### The capture backend

Option B shipped as the default (#243). The own backend, `recorder/own/`,
captures the game window with Windows.Graphics.Capture, the game's audio by
process loopback and the microphone, the desktop and applications from their
own endpoints, encodes on the GPU's H.264 encoder through Media Foundation
(the software encoder only as a visible fallback), and writes every track
into one fragmented MP4 through its own writer. It runs in a capture worker
that exists only while League does. It was built in eleven pieces through
WS1.6 (the plan is the comment on #10), each behind a devtools-only switch,
and made the default only after an exit run on a release installer
([windows-verification.md §11.8](windows-verification.md#118-the-exit-run-243)).

libobs stayed selectable in Settings → Advanced as a fallback until it was
removed (#51). There is one backend now, the choice is gone from Settings, and
a Windows older than build 19041 records nothing and is told so. Removing it
is what lets the licence change.

### The gates

v1 had 447 Rust tests and **zero** frontend tests, against 12,797 lines of
TypeScript. v2 adds Biome, Vitest, `cargo-deny`, a pinned toolchain, edition
2024, and a contract-drift check.

It also adds the two gates that matter most for a two-process app: CI now
**starts the binary**, on Windows, on every push. Everything before them was a
claim about types and framing, and the daemon and the UI are processes.

### What has *not* changed

- **The licence.** GPL-2.0-only until the licence commit (WS8). libobs is no
  longer linked, and the change of licence is a commit of its own
  ([licensing.md](licensing.md)).
- **The recording pipeline.** The state machine, the marker tracker and the
  alignment logic are v1's, unchanged, and deliberately so: they were the part
  that worked.

### What is not verified

Most of the above has never run on a Windows desktop. CI starts both processes
on every push and checks a meaningful amount: the pipe, its ACL, the handshake,
the tray coming up, the UI connecting, and recovering from a killed daemon. But
nothing involving a game, a GPU, a visible menu or a toast has been seen
working.

[Issue #130](https://github.com/NinjaGoldfinch/ninja-recorder/issues/130)
is the plan for finding out, in the order worth doing it.
