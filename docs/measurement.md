# Measurement method

How install size, memory and CPU are measured for this project, so that a
number in [Results](#6-results) means the same
thing every time it is taken. CPU is §4, added for the own backend's exit run
(#243).

This is WS0 task 0.1. It exists because the target it serves,
[Targets](#5-targets)'s 100 MB idle-RAM ceiling, was
written without a method, and a target with no method is unfalsifiable. WS0.2
takes the v1 baseline with it; WS7.1 repeats it on the v2.0.0 release
candidate, with [`scripts/measure.ps1`](../scripts/measure.ps1) so that the two
runs are the same run.

---

## 1. Memory

### 1.1 Private Bytes is the headline

**Private Bytes** (private committed memory) is the figure this project
quotes. It excludes pages shared with other processes, so it is the honest
answer to "what does running this cost the machine". A number that counted
shared copies of `ntdll` would flatter every process on Windows equally and
tell nobody anything.

**Working Set is recorded alongside it**, because Working Set is what Task
Manager's "Memory" column shows, and a user comparing our claim against their
own machine is going to compare it against that. Recording both is what stops
the two numbers being mistaken for each other.

They are not interchangeable and the gap between them is not fixed: Working Set
can be *smaller* than Private Bytes when Windows has trimmed pages under
pressure, and much larger when shared DLLs dominate. Quote one, record both.

In PowerShell:

| Figure | Counter |
|---|---|
| Private Bytes | `Get-Counter "\Process(<name>)\Private Bytes"`, or `(Get-Process <name>).PrivateMemorySize64` |
| Working Set | `(Get-Process <name>).WorkingSet64` |

`Get-Process`'s `PrivateMemorySize64` is the private *commit* charge and is
what `measure.ps1` samples. It needs no performance-counter permissions and
is stable across the instance-name collisions that `\Process(name#1)\` paths
run into when two processes share a binary name, which is exactly the v2
daemon-plus-UI case.

### 1.2 Sample over time, report min / median / max

A single reading catches whatever the allocator happened to be doing. Sample at
a fixed interval for a fixed duration (`measure.ps1` defaults to 1 Hz for 60
seconds) and report the three numbers. A resting process should show a flat
line; if it does not, the spread is the finding and a single figure would have
hidden it.

### 1.3 The three states

Memory is measured in three states, and they are three different numbers:

| State | What is running | Why it is measured |
|---|---|---|
| **Window closed** | The app is in the tray, no window, no League client | v1's tray-resident resting state |
| **Window open** | The main window is showing | What the webview costs |
| **League client open** | The League client is running, so the capture backend is warm | The backend is only warm while the client is up ([architecture.md](architecture.md#the-recorder-trait-boundary)), so this is the third and highest number |

In v2 these become four, because the process model changes:

| v2 state | What is running |
|---|---|
| **Daemon only** | `kage.exe --daemon`, no UI, no League client |
| **Daemon + UI** | Both processes, window showing |
| **Daemon + League client** | Daemon with the capture backend warm |
| **Daemon + UI + League client** | All of it |

### 1.4 The daemon-only state is the one the ceiling describes

**C3's 100 MB is a statement about the resting state, and in v2 the resting
state is the daemon alone.** That is what runs at login, and what runs for the
twenty-three hours a day nobody has the window open. It is the figure to gate
on.

**The two-process total is recorded separately, and is not gated.** The cost of
having the UI open is real and belongs in the table, because hiding it inside a
single headline would be the same mistake as quoting Working Set as Private
Bytes. But a webview that exists only while someone is looking at it is not
what the ceiling is about. Record it; do not let it move the pass/fail.

### 1.5 An older 9 MB figure

An earlier release recorded 9 MB of idle RAM. That was a single Working Set reading with the window closed, taken from Task Manager, which is the one of the six possible numbers that flatters the app most. It is not a baseline for anything measured by this method.

---

## 2. Install size

Measured on the installed folder, not the installer:

```powershell
Get-ChildItem -Recurse | Measure-Object -Property Length -Sum
```

This is the project's own existing method and the reason the 248 MB figure is
comparable across versions. The installer's own size is recorded next to it as
a second figure (v1's NSIS `.exe` is 64 MB, roughly a quarter of what it unpacks
to) because it is what a user downloads and is not what the target is
about.

The target is **200 MB** ([Targets](#5-targets)). v1 misses
it at 248 MB, of which roughly 200 MB is the capture backend it embedded
plus ffmpeg. That miss is
recorded rather than rounded; see §8 of the implementation plan, which requires
the same of v2.0.0: under 200 MB, or the miss documented with the number.

---

## 3. Recording the result

Every run lands as a row in [Results](#6-results)
§5, in the table this document's method fills in. `measure.ps1` emits that row
directly so the transcription step cannot introduce a typo:

```powershell
.\scripts\measure.ps1 -ProcessName kage -Label "v1 0.8.0, window closed"
```

State what was measured, not just the number: the version, the state from §1.3,
and whether the figure is a daemon-only or a two-process total. A row that says
"9 MB" and nothing else is how the v1 baseline ended up needing this document.

---

## 4. CPU

What the recorder's own processes cost the processor, idle and while
recording, so one release can be compared with another, and the software
encoder with the hardware one. `measure.ps1 -Cpu` takes it.

### 4.1 What is measured

**CPU time consumed by each process**: every thread, user and kernel time
together, which is `Process.TotalProcessorTime`. It is read at every interval
and the differences are divided by the wall time between the reads, measured
with one stopwatch:

| Figure | Formula |
|---|---|
| **% of the machine** | CPU ms ÷ wall ms ÷ logical processors × 100 |
| **% of one core** | CPU ms ÷ wall ms × 100 (above 100 when more than one thread is busy) |

% of the machine is the headline: a share of the whole machine is the scale
Task Manager's per-process CPU column uses, so it is the one a user will
compare against. (They will not match exactly: Task Manager on recent Windows
11 also scales by clock frequency, "processor utility", which CPU time does
not.) % of one core is
recorded next to it because it does not depend on how many cores the box has,
so it is the figure that carries to another machine. The logical processor
count is in the row, so either can be recovered from the other.

Each is reported two ways:

- **the mean**, over the whole run: total CPU time over total wall time, not an
  average of the intervals, so an interval that ran long counts for what it
  lasted;
- **the peak interval**: the busiest single interval. A process that idles at
  0.1% and spends one second in ten at a full core has a low mean and a peak
  that says so.

**Why not `Get-Counter '\Process(*)\% Processor Time'`.** Its instances are
named by image, so the daemon, the UI and the own backend's worker, all
`kage.exe`, are `kage`, `kage#1` and
`kage#2`, and which is which is not stable: the suffixes are
reassigned when one of them exits. That is the collision §1.1 avoids for
memory. `TotalProcessorTime` is read by process id, so it has no such
ambiguity, and it needs no performance-counter permissions.

**Precision.** The CPU time Windows reports for a process can move in steps
as coarse as the clock tick, commonly 15.6 ms. Over a 60 s run that is negligible in the mean. In
a single one-second interval it is not, so treat a small peak as a bound, not a
reading.

### 4.2 Which processes

`-Role` finds each process by image and command line, the way
`-ArgumentFilter` does for memory, and measures them side by side in one run:

| Role | Process | Present |
|---|---|---|
| `daemon` | `<ProcessName> --daemon` | always |
| `ui` | `<ProcessName>` with neither flag | while the window is open |
| `worker` | `<ProcessName> --capture-worker` | while League runs (#241) |

A role with nothing running is skipped with a line saying so, because that is
the true state: there is no worker while the client is closed. With more than
one role matched, a **total** row follows, whose peak is the busiest interval
of the sum rather than the sum of each role's peak. Without `-Role`, `-Cpu`
measures the one `-ProcessName`/`-ArgumentFilter` target, summed, as the
memory run does.

**Not counted:** WebView2's own processes (`msedgewebview2.exe`), which render
the window, and work the capture causes in other processes (`dwm.exe` for
Windows.Graphics.Capture, `audiodg.exe` for audio). The UI and the WebView2
cost are the same whatever is being compared, so they do not affect the
comparison; the other two are a known limit of the method, and a difference
there would show as game frame rate, not in these rows.

### 4.3 How to take it

```powershell
.\scripts\measure.ps1 -Cpu -ProcessName kage-dev `
    -Role daemon,ui,worker -Label 'own (hardware) - recording'
```

It samples for `-Seconds` (default 60) at every `-IntervalMs` (default 1000),
the same as the memory run, then prints one row per role that matched and the
total:

```text
| own (hardware) - recording | kage-dev --daemon | <mean>% | <peak>% | <mean>% | <peak>% | <logical CPUs> | 60 @ 1 Hz |
| own (hardware) - recording | kage-dev --capture-worker | … |
| own (hardware) - recording | total: kage-dev --daemon + kage-dev --capture-worker | … |
```

The rows go under this header:

| State | Process | CPU, machine (mean) | Machine (peak interval) | CPU, one core (mean) | One core (peak interval) | Logical CPUs | Intervals |
|---|---|---|---|---|---|---|---|

A process that exits during the run voids it, as for memory: nothing is
printed. `.\scripts\measure.ps1 -SelfTest` checks the arithmetic against fixed
samples, and CI runs it in Windows PowerShell 5.1.

### 4.4 Holding everything else constant

A CPU figure is only comparable with one taken under the same load. For every
run in a comparison:

- **Practice Tool**, the same champion, standing at **the same spot on the
  map** (the fountain is easiest to return to), camera locked, nothing
  happening. A live game's load cannot be repeated.
- **The same game settings**: resolution, window mode, graphics quality and
  frame cap. The capture cost follows the frame size and rate.
- **The same recorder settings**: the same build (devtools or release), the
  same audio preset, and so the same sources opened.
- **No other load**: browsers, launchers and updaters closed; Discord in the
  same state for every run, or closed if the preset does not need it. On
  mains power, the same power plan.
- **Settled first.** Start sampling once the recording has run for a minute,
  past the start-up work (the window search, the encoder coming up).

The states:

| State | What is running | Roles |
|---|---|---|
| **Idle** | Daemon only, no League client | `daemon` |
| **Client open** | The client in the lobby, the backend warm | `daemon`, `worker` |
| **Recording** | A Practice Tool game, recording | `daemon`, `worker` |

### 4.5 Comparing fairly

- **Compare the totals**: `daemon + worker`. The capture is done in the
  worker, so the daemon's row alone says little about what recording costs.
- **Back to back, alternating.** Run the two things being compared in turn in
  one sitting, rather than all of one then all of the other: drift in what
  else the machine is doing then falls on both. At least three runs each;
  record every row, not an average of them. The spread between runs of the
  same arm is the noise floor, and a difference smaller than it is not a
  difference.
- **Against an earlier release**, which recorded with a different backend in a
  worker of its own: install that release, and measure its worker by image
  name with `-ProcessName`, since `-Role` only knows this release's processes.
- **The software encoder** is an arm of its own: a devtools daemon started
  with `KAGE_FORCE_SOFTWARE_ENCODER=1`, which
  takes [capture.md](capture.md#encoders-and-defaults)'s
  fallback on a machine that has a hardware encoder. Its label should say
  `own (software)`, and its `diagnostics_json.backend` should confirm it.
- **Label the run fully**: backend, encoder, state, and the build, for
  example `v2.0.0-rc1 devtools, own (hardware), recording`.

### 4.6 Frames dropped and the slot pool

The recorder counts what happens to frames between WGC and the file ([capture.md](capture.md#frames-dropped-and-the-slot-pool)). As a measurement method:

- **Paste** the start line (`slot pool 8, may grow to N ...`), every `own: frames ...` and `slot pool grown ...` line, and the stop line. A recording with none of the first two is a clean one, and the stop line's totals say so.
- **Read the delivered figure as a floor** on the game's own rate, never as the rate.
- **A frame-size estimate from a file is not a measurement.** Ticks that repeated, read from a file's frame sizes, say that something repeated; the window lines say which cause did.
- **The cost of a growth** is the time its line gives and the `worst tick` of the window it falls in. Both are the owner's to measure on their machine; nothing is filled in here.

## 5. Targets

Targets, held until measured. A target that has not been measured is not claimed as met.

| Metric | Target |
|---|---|
| Installed size | at most 200 MB |
| Idle RAM | at most 100 MB |
| Recording overhead | Hardware encoder only (NVENC, AMF, QSV); no software encoding on the gameplay machine |
| Idle CPU | about 0% (event-driven; LCU polling only when the client is running) |

The shell is Tauri, which uses the operating system's WebView2, and not Electron ([decision 0002](decisions/0002-tauri-and-a-lightweight-budget.md)).

## 6. Results

Measured results for the backend Kage ships. An empty cell is a true statement about what has not been measured. Issue numbers in a result are ninja-recorder's.

### 6.1 The memory table

[`scripts/measure.ps1`](../scripts/measure.ps1) prints a row for this table, so the transcription cannot introduce a typo. The table is empty because nothing has yet been measured by this method for a Kage build.

```powershell
.\scripts\measure.ps1 -Label 'kage - window closed' `
    -InstallPath "$env:LOCALAPPDATA\Kage"
```

| State | Process | Private Bytes (median) | Private (min-max) | Working Set (median) | WS (min-max) | Install | Samples |
|---|---|---|---|---|---|---|---|

Window closed (daemon only) is the row the ceiling is about: it is what runs at login and for the hours nobody has the window open. The two-process total is recorded and not gated.

### 6.2 The capture gate

Measured on the box on 2026-09-24: Windows 11 build 26200, unelevated, an RTX 4080 (driver 616.56) at 2560x1440, League patch 26.19. The raw reports are ninja-recorder#7 for P0c-1 and ninja-recorder#8 for P0c-2.

| Measurement | Arm | Result |
|---|---|---|
| Process loopback isolates game audio from Discord | P0c-1 | Yes. Include mode: 2,880,000 of 2,880,000 frames over 60 s, 0 discontinuities, peak −16.4 / rms −35.5 dBFS; listened: the game and nothing else |
| Root PID the capture was attached to | P0c-1 | `League of Legends.exe`, found both by name and as the owner of the game window. Its ancestors are `LeagueClient.exe` → `RiotClientServices.exe` → `explorer.exe`, which include mode does not capture; every Discord process is outside the tree |
| Control: Discord audible in the exclude-mode capture | P0c-1 | Yes. Exclude mode: 2,879,040 frames, 0 discontinuities, peak −0.4 / rms −29.0 dBFS; listened: Discord and Spotify, no game |
| WGC frames reach a fragmented MP4 | P0c-2 | Yes: 36,000 frames decoded from 2,000 complete fragments over ten minutes; 59.78 fps delivered, 2.0% of ticks repeated the previous frame |
| Worst drift over ten minutes, in frames | P0c-2 | **0.016 frames written** (QPC clock). Raw device drift −0.2 ppm, and the file's audio ends +0.00 frames from its video |
| A file killed at minute five is playable | P0c-2 | Yes: `TerminateProcess` at 300 s, 999 of 999 fragments complete, 0 decoder errors, 19 frames (0.32 s) lost from the tail, faststart remux ok. Before the remux it has no `mfra`, so a player treats it as live and offers no scrub bar |
| Encoder selected, and what was offered | P0c-2 | NVIDIA H.264 Encoder MFT [VEN_10DE], hardware, vendor matching the adapter. Offered: that one and the Microsoft `H264 Encoder MFT` |
| Software-only encode (#68's second arm): initialises, and holds 60 fps | P0c-2 | Yes: 120 s, 7,200 ticks on the 60 fps grid, worst tick 0.21 frames late, 3.1% repeated, 0 decoder errors. The software MFT reports no friendly name |

The vendor half of the exit criterion could not be met: it asks for encoder detection on two GPU vendors, and only NVIDIA and software-only are available on this box, so the AMD and oneVPL orderings are unverified. Drift is audio against video at the end of ten minutes: **raw** is the sound card's clock against the counter, uncorrected; **written** is what is left after single-sample slips hold audio on the counter, and is the figure the gate read.

### 6.3 The exit run

The own backend as the default, on a CI-built release installer. The commit and CI run below are ninja-recorder's, and the run carries no date. The rows are as they were recorded: where one cell holds an own figure and a libobs figure, it is kept as it was recorded, and `NINJA_OWN_FORCE_SOFTWARE_ENCODER` is the name the variable had then; it is now `KAGE_FORCE_SOFTWARE_ENCODER`.

| What | Result | Notes |
|---|---|---|
| 11.8: the commit and CI run the installer came from | `40cd157` | Combined test build, CI run 36209014631 (this PR + #300, #303, #304, #306, #309, #310). Windows 11 Pro 26200, RTX 4080 (driver 32.0.16.1714), 28 logical CPUs |
| 11.8: full game: plays, seeks, markers land | Pass | `recording-1790411825918`, 25:15, Game + mic + Discord: plays to the end, seeks with no stall, every marker kind lands |
| 11.8: `diagnostics_json.backend` names own and the encoder (paste) | Pass | `own (ready: NVIDIA H.264 Encoder MFT [VEN_10DE])` |
| 11.8: A/V end offset under one frame over the full game (paste) | Pass | video `25:15.01`, all four AAC `25:15.00` (10 ms, ffmpeg's resolution). 1523.18 s recorded, 1.35% repeated, worst tick 0.45 f late, drift −0.92 / −0.44 / +0.00 ppm |
| 11.8: Game preset: Discord audible, absent from the file | Pass | One AAC stream; the call inaudible in the file |
| 11.8: Game + mic + Discord: four tracks, each isolated, `a:0` default | Pass | 4 AAC, only `a:0` default; each stem holds only its source |
| 11.8: Desktop: two tracks, the game not doubled | Pass | 2 AAC; the game once in `a:0`, alone in `a:1` |
| 11.8: worker killed at minute five: recovered, scrubs, every stem | Pass | Devtools, killed at 1:10 of a short game: finished at once and resumed 0.74 s later (#300); plays and scrubs |
| 11.8: daemon killed: recovered at startup, every stem | Pass | `remuxed recovered … (x42, 4 audio track(s)) in 227 ms`, `left 0 still being written`; plays and scrubs. The recovered card offered no track menu: #311, fixed by #312 |
| 11.8: §4 resilience on own | Pass | Alt-tab, resolution change (pillarboxed), League killed + Reconnect (reattached in 4 s, one file, #304), headset unplug (desktop stopped part-way, #298). Post-reattach slips: #313 |
| 11.8: borderless / windowed / exclusive fullscreen | Pass | All three record and play; fullscreen gets the picture; windowed includes the title bar (#314) |
| 11.8: no yellow border | Pass | None in any mode |
| 11.8: the hardware encoder used (paste `nvidia-smi`) | Pass | A session on the `--capture-worker` pid, H.264 2560x1440 at 60 fps, 2.6–3.6 ms |
| 11.8: software fallback (forced, §11.7's override): in the log (paste) | Pass | `software H.264 encoding with H264 Encoder MFT: forced by NINJA_OWN_FORCE_SOFTWARE_ENCODER (devtools)`; no NVENC session for the worker |
| 11.8: software fallback (forced): in the diagnostics (paste) | Pass | `own (software encoding: H264 Encoder MFT, because forced by NINJA_OWN_FORCE_SOFTWARE_ENCODER (devtools))` |
| 11.8: software fallback (forced): the UI notice (the flip's devtools installer) | Pass | Shown with the client open and after it closed. Its text blames "no usable hardware encoder" when forced: #296 |
| 11.8: idle RAM, own vs libobs (`measure.ps1`) | 8.4 MB | Daemon, idle, no client (backend-independent): Private Bytes 8.4 MB, Working Set 34.3 MB, flat over 60 s. Per-backend idle-with-client not taken |
| 11.8: recording RAM, own (hardware) vs own (software) vs libobs | 305.8 / 438.0 / 716.3 MB | Recording worker, Private Bytes median (Working Set): own hardware 305.8 MB (119.5), own software 438.0 MB (230.5), libobs `extprocess_recorder` 716.3 MB (318.8). Practice Tool, fountain, Game preset, 60 s @ 1 Hz |
| 11.8: idle CPU, own vs libobs (`measure.ps1 -Cpu`, totals, 3+ runs each) | Not taken |  |
| 11.8: recording CPU, own (hardware) vs own (software) vs libobs (totals, alternated, 3+ runs each) | 0.22% / 4.69% / 0.70% | Totals, % of the machine (28 logical), mean of 3 runs: own hardware 0.23, 0.21, 0.23 (6.2% of one core); own software 4.77, 4.62, 4.70 (131% of one core, peak 217%); libobs 0.75, 0.65, 0.69 (19.5% of one core). Run in blocks, not alternated |
| 11.8: the capture worker only while League runs | Pass | None with the client closed; one once it opened |
