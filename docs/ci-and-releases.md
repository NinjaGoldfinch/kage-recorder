# CI and releases

One workflow, [`.github/workflows/ci.yml`](../.github/workflows/ci.yml), five
jobs. Installers are produced by CI, never built locally, and never
cross-compiled.

**Pull requests run `test` and `notices` and nothing else.** Everything
below them is skipped until a commit reaches `main`.

---

## Job graph

```mermaid
flowchart TB
    subgraph PR["Pull request"]
        T1["<b>Test</b> (windows-latest)<br/>just setup · stage ffmpeg (cache) · just check, ffmpeg on PATH<br/>(biome ci · cargo fmt --check · typecheck ×2 · vitest · gen-contract --check · cargo test ×2 · cargo clippy ×2)<br/>migrations compared with main<br/>cargo deny check<br/>the window test ×1 (software encoder, ffmpeg on PATH)<br/>smoke-daemon.ps1 · smoke-ui.ps1<br/>measure.ps1 -SelfTest (PS 5.1)<br/>layout gate (Chromium)<br/>the player in WebView2<br/>a frame from the test recording (artifact)<br/><small>±devtools, no --all-targets</small>"]
        N1["<b>Notices</b> (ubuntu)<br/>notices.mjs --check<br/><small>cargo-about + the Vite bundle</small>"]
    end
    subgraph MAIN["Push to main / tag push / manual run"]
        T["<b>Test</b> (windows-latest)"]
        N["<b>Notices</b> (ubuntu)"]
        V["<b>Version</b> (ubuntu)<br/>settles the version, and whether<br/>this run may publish"]
        B["<b>Build</b> (windows ×2)<br/>native bundles:<br/>NSIS · devtools NSIS"]
        R["<b>Release</b> (ubuntu)<br/>only for a pushed stable tag or a<br/>manual run on main with publish_release<br/>publishes from the bundles the run produced"]
        V --> B
        V --> R
        T --> R
        N --> R
        B --> R
    end
    style T1 fill:#e8f5e9,stroke:#2e7d32
    style T fill:#e8f5e9,stroke:#2e7d32
    style N1 fill:#e8f5e9,stroke:#2e7d32
    style N fill:#e8f5e9,stroke:#2e7d32
    style R fill:#ede7f6,stroke:#5e35b1
```

### What `test` runs

The order is part of the design. `just setup` installs everything and `just
check` runs the gate, so the cheap gates run first and a formatting mistake
fails in seconds rather than after a four-minute compile. `just check` is the
same command the factory and a developer run, and it needs no network after
`just setup`. What follows it needs either Windows or the network, and the
smoke scripts need everything already compiled.

| Step | What it runs | Gate |
|---|---|---|
| `just setup` | `npm ci`, `npx playwright install chromium`, `rustup toolchain install --no-self-update` and `cargo fetch --locked` | none |
| Restore, stage, save and verify ffmpeg | `actions/cache/restore`, then `scripts/stage-ffmpeg.ps1` on a miss, `actions/cache/save`, then `stage-ffmpeg.ps1 -Verify` | the pinned ffmpeg is the one in the folder |
| `just check`, with the staged ffmpeg on `PATH` | Biome, `cargo fmt --check`, both type checkers, the frontend tests, the screenshot comparison (Linux only), the contract check, `cargo test` and `cargo clippy` each with and without `devtools`; the [justfile](../justfile) lists them in order, each as a recipe of its own, and says what it leaves out and why | lint and format, types, frontend and Rust tests, contract drift, Rust lints; and every stream of each encoder test's file decodes with no error |
| `node guard.mjs <base>`, from the base commit, with a 10-minute step timeout | on a pull request only: [the migration guard](#migrations-compared-with-main) | no shipped migration is edited, and no column goes, changes type or stops being filled without an exception |
| `cargo deny check` | | licences + advisories |
| `scripts/window-capture-runs.ps1 -Runs 1`, with the staged ffmpeg on `PATH` and `KAGE_FORCE_SOFTWARE_ENCODER=1` | one `cargo test --ignored` process of `own_backend_records_a_window`, in a devtools build, with a 10-minute step timeout | a real window is recorded through a capture worker and passes the test's assertions |
| Build the binary to smoke test | `cargo build --bin kage --features devtools`, then prints whether `target/debug/ffmpeg/ffmpeg.exe` exists | none |
| `scripts/smoke-daemon.ps1` | | the daemon actually runs |
| `scripts/smoke-ui.ps1` | | the UI starts and finds it, and ends when there is none |
| `scripts/measure.ps1 -SelfTest`, then a short `-Cpu -Role` run | | the measurement script parses and computes right in Windows PowerShell 5.1 |
| `npx playwright install chromium`, then `npm run test:layout` | | the layout gate: library rows draw nothing outside their card, cut no number short and keep their columns aligned, at every window width from 960 to 2560, in Chromium; and the review page fits the window, with the player unletterboxed and no space left that the rail or the timeline should have taken, at every window shape from 960×640 to 3440×1440 |
| `npm run tauri build -- --debug --no-bundle --features devtools`, with the devtools config and `KAGE_DEVTOOLS=1` | the app with its own frontend and the devtools identifier, as `kage-dev.exe`; a 10-minute step timeout | none |
| `scripts/player-webview2.ps1` | | [the player plays, leaves and reopens in WebView2](#the-player-is-checked-in-webview2) |
| `scripts/test-recording-frame.ps1` | | a frame and the stream listing can be extracted from the four-track test's file |
| Upload the test recording and its frame | `actions/upload-artifact` | none |

The last two rows run when an earlier step failed. A failure of the window
step skips the smoke steps, the `measure.ps1` check, the layout gate and the
player check in that run; the frame step and the upload still run.

**ffmpeg is staged before the gate and is on `PATH` for two steps only**: the
gate and the window step. `PATH` is set inside each step, not in
`$GITHUB_PATH`, and each step fails unless `ffmpeg` resolves to the staged
`ffmpeg.exe`, so a missing one fails loudly and not as a test's
"no ffmpeg on PATH" line. What the later
steps see is the copy beside the binary: the crate's
build script (`tauri_build`) copies each file under the `target/ffmpeg`
resource folder to `target/<profile>/ffmpeg/` when it runs, which is once per
feature set and again only when a file it named changes. The smoke build step
prints whether `target/debug/ffmpeg/ffmpeg.exe` exists, which is the
observation; this paragraph is from reading the code. The smoke daemon and UI
resolve ffmpeg as an installed build does (`daemon::ffmpeg`,
`lib.rs::ffmpeg_path`). Neither script records, so nothing starts it. By the
code, `recover_unfinished`, `reconcile` and the settler are handed the path
and have an empty library to work on; that was read, not observed.

With ffmpeg on `PATH`, the tests that needed one run in the gate. The four
software encoder tests each decode every stream of their file, in both runs of
the Rust tests, so the gate's log has eight `decoded all N stream(s)` lines.
`a_failed_remux_leaves_the_original_alone` runs. The fixture tests in
`remux.rs`, `settle/run.rs` and `db/reconcile.rs` still skip, because the
LGPL build has no libx264, and the tests in `mp4/write.rs` still skip, because
`ffprobe` is not staged.

**The layout gate is the only frontend test that measures a pixel.** Every
other one runs in jsdom, where every box is zero by zero, which is how #342
shipped with the whole list above green. `src/**/*.layout.test.ts` runs under
its own config (`vitest.layout.config.ts`), so `npx vitest run` still needs no
browser. Text width decides most of what it checks, so it pins the row's font
stack: the IBM Plex Sans and Mono the window bundles, on every platform. To run it on a
dev box, `npx playwright install chromium` once, then `npm run test:layout`.

**The screenshot comparison runs only in a Linux `just check`.** `just
test-screenshots` compares every view with the images in `screenshots/` (see
[frontend.md](frontend.md#screenshots-of-every-view)). On Windows and macOS the
recipe prints that it is skipped, because fonts differ between systems. CI runs
on Windows only, so it never compares them: a pull request that changes a view
without running `just screenshots` passes CI and is caught by a Linux check or
by a reviewer.

#### Migrations compared with main

The step straight after the gate runs
[the migration guard](data-model.md#the-migration-guard). The job checks out
with `fetch-depth: 2`: on a pull request the commit is GitHub's merge commit,
and `HEAD^1` is `main` as it is now. The step takes the script from that commit
with `git show`, and the script takes `records.rs` and the saved lists from it.
It fetches the one tag an exception names, and fails if it cannot.

It passes only when the script exits 0 and its last line is
`migration guard: pass`. When the base has no script, which is true only of the
pull request that added it, the step passes with a warning annotation saying
that nothing was compared. A later pull request that shows that warning is a
fault.

The same check by hand, with `main`'s copy of the script:

```sh
git fetch origin main
copy=$(mktemp -d)/guard.mjs
git show origin/main:.factory/stages/migration_guard/guard.mjs > "$copy"
node "$copy" "$(git merge-base origin/main HEAD)"
```

It builds and runs the branch's code. Running the working copy's script instead
runs the branch's own version of the check, and is not the check that counts.

A `rusqlite`, `rusqlite_migration` or `md-5` bump can stop `main`'s
`records.rs` compiling. The check then fails, and no exception line clears it.
Either change `records.rs` first, in a change of its own, so that it compiles
with both versions, or the owner merges over the failure.

#### A frame from the test recording

The gate step sets `KAGE_TEST_RECORDING_DIR` to a folder under the runner's
temp folder. With it set, `the_software_encoder_writes_a_four_track_file`
writes `game-mic.mp4` there, before any assertion, and does not delete it, so a
run that fails its checks still leaves the file. Unset or empty, the test
writes in a scratch folder and deletes it, as the other encoder tests do, on a
developer's machine too. The other three encoder tests never keep a file.

The gate runs the Rust tests twice (`test-rust`, `test-rust-devtools`), so the
test runs twice at the same path. Each run deletes the file already there
before it writes, so the file uploaded is the last run that reached the test:
`test-rust-devtools`'s when the gate got that far, and the failing run's
otherwise. Each run's `[own backend test] writing ...` line names the path.

`scripts/test-recording-frame.ps1` (PowerShell 7) then writes `streams.txt`, the
output of `ffmpeg -i` on the file, and `frame.png`, the frame 2.5 s in: the
middle of 300 frames at 60 fps. It fails the job with one of two messages:

- `No recording at <path>`: no file was left. Either the gate stopped before
  the Rust tests ran, or the test skipped. The encoder tests skip, and say why,
  on an image with no Media Foundation or no software H.264 MFT. In this job
  a skip is not harmless: it leaves no file, so the job fails here.
  The gate's log has the test's `RAN` or `SKIPPED` line.
- `ffmpeg could not extract a frame from <path>`: the file exists and ffmpeg
  could not decode a frame from it, or wrote none.

The artifact is `test-recording-windows-latest-<sha>`, kept seven days, and
holds `game-mic.mp4`, `streams.txt` and `frame.png`, and a `window/` folder
with `runs.md` and `run-01/` (`window.mp4`, `streams.txt`, `frame.png`,
`test.log` and `worker-devtools.log`), or whichever exist. On a
pull request `<sha>` is the merge commit GitHub tested, not the head of the
branch. The four-track file's frame, the `frame.png` beside `game-mic.mp4`,
should show eight vertical colour bars at 320 by 240; what the window's frame
should show is [below](#the-window-test-runs-in-ci). The gate's own `decode`
also decodes every stream of `game-mic.mp4`, with the same ffmpeg.

The ffmpeg is the one `build` stages, from the same script and pin, under the
same cache path and key, so a pull request can restore the entry `build` saved
on main. On a miss the job downloads the pinned archive and stages it, which
`build` does too; the time has not been measured. It happens before the gate
now, so a failed download or a pin mismatch stops the job there.

#### The window test runs in CI

`own_backend_records_a_window` records a real window through a capture worker.
It is `#[ignore]`d, so `cargo test` skips it, because a developer's machine may
have no desktop session. The `test` job runs it in a step of its own after
`cargo deny check`: `scripts/window-capture-runs.ps1 -Runs 1`, which builds
once and runs one `cargo test` process with `--ignored`, the `devtools` feature
and `KAGE_FORCE_SOFTWARE_ENCODER=1` (which only a devtools build reads). The
staged ffmpeg is on `PATH` for the step, checked as the gate's is, and the step
has a 10-minute timeout. The step is required: it has no `continue-on-error`
and no `if:`. The script is why it is not a bare `cargo test`: it fails when no
test ran, bounds the run, kills and reports a leftover worker, and extracts the
frame.

**Passed** means the test's own assertions held: the file is structurally
playable, it has video only, the encoder is the forced software one, and every
stream decodes. The picture is not asserted. `window/run-01/frame.png` is
uploaded in the artifact for a person to open, and it should show a flat
orange client area (R 220 G 160 B 40) with no title bar; a mouse pointer or a
thin capture border on it does not make the frame wrong. Nobody has opened one
yet.

The record: 20 of 20 on win25-vs2026 20261129.326.1 on 2026-12-07. Every run's
worker log has the warm line `own backend warm: capture on Microsoft Basic
Render Driver (video support not asked for), ...` (an excerpt), which also
says the adapter refused a device with video support (0x887A0004). The
worker logs say "converted on the CPU" and never "converted by the video
processor". Before the device change, R2-07's count on the same image was 0
of 20: every run panicked at `prepare` with `D3D11CreateDevice failed: The
specified device interface or feature level is not supported on this system.
(0x887A0004)`. These are one VM image, so they say nothing about other
machines.

The test never changes its window's size, so the runs show the CPU conversion
on the backend's own device and do not show the crop; that is
`a_frame_is_copied_or_cropped_over_black_without_a_video_processor`, on a WARP
device in the gate.

The script's `-Runs` default is for counting by hand: it builds once, runs the
test N times with a timeout each, and writes `runs.md`, a table of run, result,
seconds and reason, with each run's `window.mp4`, `streams.txt`, `frame.png`
(1.0 s in), `test.log` and the worker's log. Run it from a Windows box with a
desktop to count again.

### The tree is at zero Biome warnings, and that is the point

`biome ci` fails on errors, not warnings, so a clean tree is a convention
rather than a gate. The count is zero so that the convention means something: **any warning in a diff is one the diff introduced.**

Three suppressions carry the exceptions, each with its reason where it applies.
**None of them is in a test.**

| Where | Rule | Why |
|---|---|---|
| `**/*.svelte` | `noUnusedVariables`, `noUnusedImports` | Biome lints a component's `<script>` and does not parse its template, so a prop the markup reads looks unused. A tool limitation, not debt; `svelte-check` does see the template |
| `dev.css` | `noDescendingSpecificity` | a reading-order convention, not correctness: the higher-specificity selector wins whichever comes first. Five of the six in `dev.css` are false positives, matching `.kv-table th` against `table.grid th` when no element is both |

The override that disabled the linter outright for `index.html` and `dev.html`
is gone. It was there because the markup carried lint errors that could only be
fixed by rewriting it: both files are one `<div>` now, and both lint clean.

**A suppression goes on the line above the thing reported, not the declaration
around it.** A `biome-ignore` above `function render(...)` does not suppress a
diagnostic inside its parameter list: Biome attributes the comment to the
function and reports the suppression itself as unused, so the file ends up with
two warnings instead of none.

The `typecheck` and `typecheck-svelte` recipes run `npm run` scripts rather than `npx` invocations, and that is
load-bearing. Two packages in this tree ship a binary called `tsc`:
`typescript` at 6.x, which is what `svelte-check` peer-requires, and
`@typescript/native` at 7.x, the native checker, installed under an alias.
Which one `node_modules/.bin/tsc` resolves to is decided by install order, so
`npx tsc` picks a checker by accident. Each script names the one it means by
path.

`typecheck-svelte` does not pass `--tsgo`. The flag saves about a second and writes a
shadow TypeScript project into `.svelte-check/`, which is not pruned when a
component is deleted, so the gate goes on failing over a file that is no
longer in the tree. A second on a run that takes minutes is not worth a gate
that can fail against a path that does not exist.

**Why each of the new ones is there.**

- **Biome** is the linter and the formatter. `ci` is the non-writing mode:
  it reports what `npm run format` would change and fails instead of changing
  it.
- **`svelte-check`** is not optional. `tsc` does not look inside `.svelte` files at all, so without it the type gate silently narrows to "whatever TypeScript is left".
- **Vitest** likewise: 0 tests against 447 on the Rust side is most of why the
  frontend is the half being replaced, and a strangler migration needs tests on
  the code being strangled.

  `npm run coverage` is the same suite with a v8 coverage report and an 80%
  line floor, scoped to `src/lib/`. **It is not a CI step**, deliberately: the
  gate list above is what must pass for a change to merge, and a coverage
  percentage is a property of the tree rather than of a change. The floor is
  there so that running it locally does not need a flag remembered from an issue. Wiring it in is one block in
  `ci.yml` if that stops being the right call.
- **cargo-deny** is the instrument of the licence exit, not hygiene. See
  [the licences and advisories gate](#licences-and-advisories) below.
- **`gen-contract --check`** re-emits `src/lib/contract/` from the Rust
  declaration and fails if it differs from what is committed, so a command or
  an event added without regenerating cannot merge. It replaces what `every_command_round_trips` in `core/dispatch.rs` and the dev portal's drift banner were standing in for.

The Rust half runs twice: with and without `--features devtools`: for both
`cargo test` and `cargo clippy -- -D warnings`. An off-by-default feature is
otherwise never compiled by CI, and a broken `#[cfg]` would stay green until
someone opened the dev portal
([ci-and-releases.md](ci-and-releases.md#the-development-loop)).

Clippy is **not** passed `--all-targets`, so the test targets are never
compiled and anything only the tests call is dead code under `-D warnings`.
A local run that adds `--all-targets` will not reproduce that failure.

The Rust tree is formatted with rustfmt's defaults and the edition stated, in
`src-tauri/rustfmt.toml`. `cargo fmt --check` is the `fmt` step of `just check`,
and the reformatting commit is listed in `.git-blame-ignore-revs`. Run
`cargo fmt` from `src-tauri/` to fix a failure; the toolchain file pins
rustfmt's output with the compiler.

### The compiler is pinned

`src-tauri/rust-toolchain.toml` names an exact stable version, and that file
is the only place the version is written. The `dtolnay/rust-toolchain@stable`
steps only make the current stable rustup's default. `just setup` installs the
pinned compiler with `rustup toolchain install`, which takes no version and
reads the file. The justfile's cargo recipes run in `src-tauri` (the Tauri CLI
changes into it too), and there rustup uses the pinned version instead. Don't add a
`toolchain:` input to those steps; it would be a second copy of the version to
drift. Anything that runs cargo **outside** `src-tauri` would get the floating
stable, so keep cargo steps there.

Two CI runs a week apart now use the same compiler, which is the whole point
a build that breaks on Tuesday and not on Monday has one candidate cause
instead of two. Bump it in its own PR; new lints are the expected content of
that diff.

### Licences and advisories

`cargo deny check` runs all four of cargo-deny's checks against
[`src-tauri/deny.toml`](../src-tauri/deny.toml).

The licence half is **the mechanism of the relicence, not hygiene.** This
project is GPL-2.0 because the capture backend its releases linked was, and
only because of that. Every licence not on the allow list fails, with exactly
one GPL exception: this crate. The fork that backend came from had five more,
one per crate, and they were deleted with it; that the check still passes is
what proves no other copyleft dependency arrived while it was here. The last
exception goes with the licence commit. **Another exception needs a
conversation, not a commit.**

The graph is pinned to `x86_64-pc-windows-msvc`, the only target that ships.
Without that pin a developer on macOS and a CI run on Windows resolve different
dependency graphs, and "cargo deny is green" would mean two different things
depending on who said it.

### Third-party notices

The `notices` job runs `node scripts/notices.mjs --check` on `ubuntu-latest`.
It regenerates `THIRD_PARTY_NOTICES.txt` from `Cargo.lock` (cargo-about 0.9.2,
pinned, reading the Windows target) and from the production frontend bundle
(Vite, built in memory), and fails if the committed file differs. It also
fails when `about.toml`'s accepted licences are not the same set as
`deny.toml`'s allow list, and when a bundled npm package's licence is not on
that list. Adding a dependency therefore means regenerating and committing the
file in the same change, the same rule `gen-contract --check` applies to the
contract.

It is a job of its own rather than a step in `test` because nothing in it needs
Windows, and it finishes long before the Windows compile. `release` needs it.
The build job checks that the generated `installer.nsi` installs the file,
which `tauri.windows.conf.json` names as a resource.
[licensing.md §5](licensing.md#5-third-party-notices-85) is what it covers
and why the JavaScript half reads the bundle rather than `package.json`.

See [history.md](history.md) for where the exceptions came from
including that the fork is pinned to a *branch*, because it has no tags, which
is why `[bans] wildcards` is `warn` rather than `deny`.

### Why pull requests don't build

Three Tauri bundles (two of them Windows, each around six minutes) are the
overwhelming majority of this workflow's minute spend and its artifact
storage. Nothing consumes a PR's bundles: they are never released, and the
review that matters happens in the diff and in `test`.

A branch that genuinely needs an installer can still get the full matrix:

```bash
gh workflow run ci.yml --ref <branch>
```

### Why `build` doesn't need `test`

`build` deliberately does **not** `needs: test`. The two share no output, and
gating cost the whole test job in latency on every push to main before the
slow Windows bundle even started. Nothing unreviewed escapes, because
`release` needs both, and `notices` too.

## Test

Windows only. The Rust half runs **twice**, once with `--features devtools`
and once without: an off-by-default feature is otherwise never compiled by CI,
and a broken `#[cfg]` would stay green until someone opened the portal. Same
for clippy, which runs with `-D warnings`.

Windows is now the only platform in the whole workflow. **Nothing in CI
compiles the non-Windows code paths any more**: `StubRecorder` and everything
behind `cfg(not(target_os = "windows"))` are what make `cargo test` work on a
dev box, and a break in them surfaces there rather than here. Accepted rather
than overlooked: the dev loop hits it within seconds of the change.

### The smoke scripts start the binary, which nothing else does

The steps `just check` runs are claims about types, units and framing. None of them runs the
app. The daemon, though, is a *process*: `main.rs`, `Paths::resolve`, the
single-instance check, the log file and the pipe's security descriptor only
exist once something is launched, and every one of those had shipped unrun.

Since ffmpeg is staged before the gate, the smoke scripts find it beside
`kage.exe` (`target/debug/ffmpeg/ffmpeg.exe`), as an installed build does.
Neither records, so nothing starts it.

`scripts/smoke-daemon.ps1` launches `--daemon` on the runner and asserts what
can be asserted without a person at a desktop:

- it stays running rather than exiting, and if it exits, its code and its
  stderr are printed instead of being lost
- the named pipe appears, under the name the build identity implies
- `hello` is answered, with the snapshot riding along
- a command dispatches and comes back `ok`
- the pipe's ACL grants the user who created it, and does **not** grant
  `Everyone`, `Authenticated Users` or `BUILTIN\Users`
- a second daemon exits 0 and writes nothing to the log
- no capture worker (`--capture-worker`, #241) is running, since the runner has
  no League client; found by command line, because by name it is the daemon

`cargo test` starts the binary too, in one mode: `tests/capture_worker.rs`
spawns `--capture-worker` (Windows only), completes the handshake, sends a
`prepare`, and checks it exits 0 on `Release` and on EOF, 2 on a wrong protocol
version, and that its stdout carries nothing but protocol lines. `smoke-ui.ps1`
excludes a capture worker when it picks the daemon to kill, so a hand run on a
machine with League open does not kill the worker in its place.

It exists because of a specific failure. The first report from a real Windows
box was "a console window appears and instantly closes", with no log to say why,
and narrowing it took an hour of remote PowerShell against a machine nobody
could see. A job that starts the thing answers that class of question in the
four minutes this job already spends compiling.

`smoke-ui.ps1` asks the other half of the question. The daemon smoke asks whether the
recorder runs; `smoke-ui.ps1` asks whether the *window* process reaches its own
startup, starts a daemon when none is listening, and completes a handshake over
the pipe. `ui::link` logs the connection's health, so "daemon connection:
Connected" in the UI's log is the whole path proving itself: window
process, spawn, pipe, hello. CI builds with `devtools`, so that file is
`ui-devtools.log` under `%APPDATA%\gg.kagerec.devtools\logs`; both
scripts take `-Build release` for a release binary, which writes `ui.log` and
`daemon.log` under `%APPDATA%\gg.kagerec\logs` instead (#202, #222).

It was added because of the failure it is shaped around. A UI that dies before
`log::init` leaves no log, and a windowed build throws away the stderr that
would have said why, so the only symptom in the field was a window that flashed
and closed. A redirected stderr and an exit code are precisely what a CI step
can keep and a desktop cannot.

After its own checks, a devtools run of `smoke-ui.ps1` runs
`scripts/smoke-quit.ps1` in PowerShell 7. It gives the library a `user_version`
from a future build, so that no daemon stays up, serves the page with vite
(the smoke binary loads it from `http://localhost:1420`), and requires that
Quit, and closing the window with each of the other two settings, end the
process and leave no `kage` behind. It puts `user_version` and `closeAction`
back, for the player check that uses the same library later.

**Neither replaces [windows-verification.md](windows-verification.md).** A
headless runner is not a desktop, and neither smoke script asserts that anything
is *drawn*; [the player check](#the-player-is-checked-in-webview2) is the one that
looks inside the window. The tray's menu, the notifications and the capture backend need a person in
front of a screen. What these cover is everything that does not.

The step runs under `powershell` rather than the default `pwsh`, because
`PipeStream.GetAccessControl` is an instance method in Windows PowerShell and
moved to a static helper in .NET Core. The script handles both; the shell that
needs no fallback is the one to use.

### The player is checked in WebView2

Every other player test runs in jsdom or in Playwright's Chromium. This step
drives the window that ships, on the runner's WebView2.
`scripts/player-webview2.ps1` starts a devtools build with
`KAGE_WEBVIEW2_DEBUG_PORT` set to a free port, and
`scripts/player-webview2.mjs` connects to it with `chromium.connectOverCDP`. It
connects with `noDefaults: true`, because Playwright otherwise turns on focus
emulation, which holds a page visible. It seeds two recordings from
`fixtures/sample.mp4` through `dev_seed_library`, and deletes those two at the
end. The step is required.

**Asserted:** the page is the app's own (`tauri.localhost`); a recording opens
and plays with no video error; leaving while it plays, then opening the other
recording, and the same one, shows Play on a paused video with the controls
still drawn after the idle delay; and what happens when the window is out of
sight, once for a window minimised with the app's button and once for one
hidden by the close button (`closeAction` set to `hide` for that leg, and put
back afterwards):

- the window really was minimised or hidden, and came back, with the file not
  run out meanwhile;
- while it was away the page was `hidden` and heard `visibilitychange`, and the
  **player** stopped the video: a listener that runs before the player's saw it
  playing and one that runs after saw it paused. `sample.mp4` has no sound, and
  Chromium can pause a silent video by itself when its page is hidden, so "it
  paused" alone would prove nothing;
- afterwards the page was `visible` at the size it had, the video played on, a
  frame was drawn, and the pressed window button no longer had the focus. The
  page's focus is checked only if Windows gave the window the foreground, and
  the log says when it did not.

The minimised window is restored by `scripts/window-state.ps1`, since the page
has no permission to. The hidden one is brought back by `dev_show_window`, which
calls `tray::show_window` as the tray's Open does: showing a hidden window sends
no resize, so restoring it from outside would skip the code under test. The
click on the tray icon and its hop over the pipe are not covered.

**Recorded, not asserted**, one `recorded:` line each in the job log: whether
the controls hid while playing, and if not, whether the pointer or the focus was
on them (the script moves the pointer to the screen's corner first); whether the
`pause` event arrives when the file is unloaded straight after `pause()`; and
the raw samples. The playback rate is lowered so that six seconds of file last
long enough, and the log says to what. The log also names the WebView2 version,
and the step prints the seconds it took, so the job log has the current figure.

The artifact's `player/` folder holds `page-console.log`, `diagnosis.json`,
`ui-devtools.log`, `daemon-devtools.log` and the app's stdout and stderr, and,
after a failure, `page.png` (the page) and `desktop.png` where they could be
taken. A failure prints its diagnosis last in the job log.

To run it by hand on Windows, build as the step does and run
`pwsh scripts/player-webview2.ps1` from the repository root; its header has the
commands. **It stops every running `kage` and `kage-dev` process**, an
installed Kage included.

### `measure.ps1` runs the measurement script in the shell the box has

[`scripts/measure.ps1`](../scripts/measure.ps1) is run by hand on the
verification machine, in Windows PowerShell 5.1, and until CI ran it nothing
parsed it there: a `pwsh`-only construct would have surfaced on the box, in the
middle of the run it was needed for. The step runs `-SelfTest`, which checks the
CPU arithmetic and the role matching against fixed samples
([measurement.md §4](measurement.md#4-cpu)), then starts a child PowerShell in
a busy loop with `--capture-worker` on its command line and takes a five-second
`-Cpu -Role worker,daemon` run against it: one row, for the worker, reading at
least a quarter of a core. It checks the method end to end on a real process;
it measures nothing about the recorder.

Windows is now the only platform in the whole workflow, which has one
consequence worth stating for the gates above: **the Windows-only Rust code is
the code CI compiles, and the Windows-only Rust code is also the only code a
Linux or macOS dev box does not.** `recorder/devices.rs`, `recorder/own/win/`
and anything else behind `cfg(target_os = "windows")` are checked here and
nowhere else. A change to them that compiles locally has been checked by
nothing.

**Node is 22**, not 20: Vitest 5 refuses to start below 22.12, and Node 20 left
maintenance in April 2026. Both jobs move together so there is one Node in this
workflow rather than two.

## Version and channels

Settled **before anything compiles**, because the version is baked into the
binary, the installer filename and the About block.

`package.json`'s version is what the project is *building toward*, and only
`npm run release -- next <x.y.z>` moves it. CI never invents one: it only
appends the alpha suffix.

| Trigger | Version | Published as |
|---|---|---|
| push to `main` | the alpha form, `<declared>-alpha.<N>` | nothing: it builds and tests only, with or without the signing key |
| push of a `v*` tag | the tag, cross-checked against `package.json` | stable release |
| manual run on `main` | the alpha form | nothing, unless `publish_release` is set; then an alpha prerelease |
| manual run on any other branch or a tag | the alpha form, or the tag's version | nothing. With `publish_release` set, the `version` job fails with an error |

No release is ever published by a push to `main`. Every release is a person's
act: an alpha is a manual run of `ci.yml` on `main` with `publish_release` set
(`npm run release -- alpha`, Actions → CI → Run workflow, or the factory's
Alpha button, all of which dispatch on `main`), and a stable release is the tag `npm run release -- cut` pushes.
`main` requires a pull request and signed commits, which is why a person's
declaration of the next version arrives as a pull request.

Still a pure function of the commit: the base comes from a file, the counter
from `git rev-list --count` against the commit that declared it. Simultaneous
runs cannot claim the same version and re-running a commit updates its own
release.

**Alphas are prereleases, and that is load-bearing.** GitHub excludes
prereleases from `/releases/latest/download/`, which is the stable channel's
endpoint, so stable installs ignore alphas with no filtering of our own. The
channels *cannot* be separated by version comparison, because semver says
`1.1.0-alpha.1 > 1.0.0`; they are separated by endpoint.

Both are read from `NinjaGoldfinch/kage-recorder`: the repository this
workflow publishes to. They must name this repository: a manifest address pointing elsewhere would leave every install polling a manifest that never mentions its releases.

| Channel | Manifest |
|---|---|
| stable | `releases/latest/download/latest.json` |
| alpha | `releases/download/alpha/alpha.json`, on a permanent prerelease. It names the newest release, stable or alpha: a run of either kind replaces it unless it already names a newer version |

### What a version number means

`package.json`'s version is **what we are building toward**. Only `npm run release -- next <x.y.z>` changes it, in a commit of its own on a branch. CI never invents a version: on every run that is not a tag push it appends `-alpha.<N>`, where N is the number of commits since the commit that declared this version, plus one. N counts commits; it is not "the Nth alpha". Alphas are published by hand, so the numbers have gaps, and after a declaration merged with a merge commit the first alpha that can be published is `alpha.2`. The base moves only when a person moves it. The version is a **pure function of the commit**, so two runs cannot claim the same one, and re-running a commit updates its own release rather than minting a second.

The counter is anchored on the commit that *declared* the version, not on the newest stable tag. The two coincide only when a declaration immediately follows a cut, and when they did not the number was nonsense: 1.0.0 was declared eleven commits after `v0.188.0`, so its first alpha published as `1.0.0-alpha.11`. `git log -1 -S` finds the commit where the version string entered `package.json`. The purity property survives: the base comes from a file, the counter from `git rev-list --count`, and both are functions of the commit.

A stable release is a tag push, and `npm run release -- cut` is the only thing that should produce one. CI cross-checks the tag against `package.json` and fails if they disagree, because a tag pushed by hand against a different tree would publish a release named after a version it does not contain. A manual run on a tag builds and publishes nothing. The script owns the version *decision* and never invokes a compiler; CI owns the build and never invents a version.

**The guard that will actually fire.** Forgetting to declare the next version after cutting a release leaves `package.json` at a version that is already out, and alphas of it sort **below** it, since `0.9.0-alpha.1 < 0.9.0`, so every alpha would be invisible to the updater while looking perfectly fine in the releases list. A run that would publish fails the `version` job in that case, naming the command to run; a run that only builds prints a warning, so pushes to `main` between a cut and the next declaration still build and test. `release.mjs` also refuses a `next` version at or below the newest stable tag: the version can only go up.

Alphas are prereleases, and that separates the channels ([decision 0026](decisions/0026-alphas-are-prereleases.md), amended by [0033](decisions/0033-alpha-channel-names-the-newest-release.md)).

**The channel picker.** A dropdown in Settings → About, an `updateChannel` row in `settings_kv`, and `UpdaterBuilder::endpoints` chosen per check. No new commands: the preference rides `get_ui_prefs` and `set_ui_pref`. Only the *alpha* endpoint is a constant in `update.rs`; stable's stays in `tauri.conf.json` and is used as configured, so that URL has one copy. **Anything unrecognised reads as stable**, on both sides, so a corrupt value never silently opts an install into prereleases. Changing the channel re-checks immediately. Switching from alpha to stable is a downgrade, and downgrades do not happen: someone on `1.1.0-alpha.3` who switches sees `1.0.0`, is offered nothing, and sits on an alpha until `1.1.0` ships. The dropdown's hint says so. Alpha releases accumulate, and nothing prunes them yet.

### Cutting a release

```bash
npm run release -- alpha            # publish main's head as an alpha
npm run release -- cut              # tags the declared version; CI ships it
npm run release -- next 1.0.0       # declare the next one, on a branch
```

`alpha` needs `gh`, signed in. It works out the alpha number from
`origin/main` the way the `version` job does, shows the commit and the CI
result of its push run, and asks for the alpha's name to be typed back. Then it
dispatches `ci.yml` on `main` with `publish_release`, follows the run, offers to
re-run failed jobs (the same commit publishes the same alpha), and prints the
release's address. It refuses when the declared version already has a stable
tag, and when that alpha is already published because `main` has not moved.
It changes nothing in the working tree and works from any branch.

`cut` needs a clean `main` in sync with `origin`. It pushes only the tag, and
CI publishes the stable release from that push. Tags matching `v*` without a
`-` can be created only by the owner; the `-alpha.N` tags that the `release`
job creates are outside that rule.

`next` checks the same, that the version is above the newest stable tag, that
it is not already declared and that the branch `release-next-<x.y.z>` exists
neither locally nor on `origin`. Only then does it create that branch, edit
`package.json`, commit with the person's own git configuration (it passes no
signing flag), push the branch, switch back to `main` and print the address to
open the pull request. It does not push to `main`, which requires a pull
request and signed commits. If the commit or the push fails it says which
branch it stopped on and whether the change is committed, and deletes nothing.

To publish an alpha, run `ci.yml` on `main` with `publish_release` set:
Actions → CI → Run workflow, or `gh workflow run ci.yml --ref main -f
publish_release=true`. On any other ref that input fails the `version` job.

The script only moves a number and pushes a tag or a branch: it never builds.
Forgetting `next` leaves `package.json` on a released version, and alphas of
it sort *below* it, so a run that would publish one fails rather than
publishing invisible builds.

## Build

```mermaid
flowchart TB
    S["Checkout + Node + Rust + cache"] --> W2{"ffmpeg cache hit?"}
    W2 -->|"no"| W4["Stage ffmpeg (pinned) and its licence texts<br/><small>stage-ffmpeg.ps1: the BtbN asset in ffmpeg-pin.json,<br/>SHA-256 checked, plus FFMPEG-* texts,<br/>into src-tauri/target/ffmpeg/</small>"]
    W4 --> WS["Save the directory to the cache"]
    W2 -->|"yes"| FV
    WS --> FV["Check the staged ffmpeg against its pin<br/><small>stage-ffmpeg.ps1 -Verify</small>"]
    FV --> W5["tauri build → NSIS installer"]
    W5 --> C["Assert the installer's shortcut starts the app,<br/>and that it installs ffmpeg's licence texts<br/><small>MAINBINARYNAME and ffmpeg\FFMPEG-*<br/>in the generated installer.nsi</small>"]
    C --> U["Upload artifact (7-day retention)"]
    W5 -.->|"push / manual only"| W6["Second bundle: --features devtools"]
    W6 --> C
```

`tauri.windows.conf.json` bundles `src-tauri/target/ffmpeg/` as a resource,
and `daemon::ffmpeg` and `lib.rs::ffmpeg_path` resolve `ffmpeg/ffmpeg.exe`
under the resource directory at runtime. Nothing else is staged: the capture
backend is part of the executable. A Rust test in `daemon`
(`the_bundle_stages_ffmpeg_where_it_is_looked_for`) pins the resource folder
ffmpeg is looked for in, which is as far as a Linux gate can see.
ffmpeg is resolved with `.ok()`: optional at runtime, so a missing binary
degrades to unseekable-but-playable recordings. At build time it is not
optional: the staging step fails the job if the download fails or does not
match its pin.

### ffmpeg is pinned, and ships with its licence

[`scripts/stage-ffmpeg.ps1`](../scripts/stage-ffmpeg.ps1) is the only thing
that fetches ffmpeg, and [`scripts/ffmpeg-pin.json`](../scripts/ffmpeg-pin.json)
is the only place its version is written. The script downloads the pinned
asset from the pinned BtbN release, refuses it unless its SHA-256 is the
pinned one, and stages five files into `src-tauri/target/ffmpeg/`. Both `build`
and `test` stage from this one script and pin:

| File | What it is |
|---|---|
| `ffmpeg.exe` | the binary, from the archive's `bin/` |
| `FFMPEG-LICENSE.txt` | the archive's `LICENSE.txt`, checked byte for byte against FFmpeg's `COPYING.LGPLv3` at the pinned commit |
| `FFMPEG-COPYING.GPLv3.txt` | the GPLv3, which the LGPLv3 incorporates; fetched from FFmpeg's source at the pinned commit and checked against a fixed hash |
| `FFMPEG-LICENSE.md` | FFmpeg's own licensing statement, from the same commit |
| `FFMPEG-SOURCE.txt` | the FFmpeg version and commit, the BtbN release and build-script commit, both SHA-256s, and where the corresponding source is |

`-Verify` runs on every Windows build, after the cache restore, so a cache hit
is checked too: the files are present, `FFMPEG-SOURCE.txt` matches the pin and
the binary, and `ffmpeg -version` names the pinned version with
`--enable-version3` and without `--enable-gpl` or `--enable-nonfree`. The
installer check after `tauri build` then reads the generated `installer.nsi` and
fails unless it installs all five.
[licensing.md §3](licensing.md#3-ffmpeg-the-one-copyleft-component-that-stays-53)
is why each of these is owed.

#### Bumping ffmpeg

1. Pick a **month-end** `autobuild-*` release on
   [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds/releases). BtbN
   keeps those for two years and daily ones for 14 days, and an expired pin
   fails the next build that misses the cache.
2. In it, take the static **LGPL** win64 asset of a **release branch**
   (`ffmpeg-nX.Y.Z-…-win64-lgpl-X.Y.zip`), not `master` (`ffmpeg-N-…`) and
   never a `gpl` one. The script refuses an asset name that is not
   `-win64-lgpl`.
3. Edit `scripts/ffmpeg-pin.json`, and nothing else:

   ```bash
   tag=autobuild-YYYY-MM-DD-HH-MM
   gh api repos/BtbN/FFmpeg-Builds/releases/tags/$tag \
     --jq '.assets[] | select(.name | test("win64-lgpl-[0-9.]+\\.zip$")) | .name + " " + .digest'
   gh api repos/BtbN/FFmpeg-Builds/git/ref/tags/$tag --jq .object.sha   # btbnCommit
   gh api repos/FFmpeg/FFmpeg/commits/<short hash from the asset name> --jq .sha   # ffmpegCommit
   ```

   `sha256` is the digest without its `sha256:` prefix; cross-check it against
   that release's `checksums.sha256`. `version` is the `nX.Y.Z-N-g<hash>` part
   of the asset name, and `branch` is `release/X.Y`.
4. The cache key hashes the pin file, so the next build re-stages on its own.
   Run the build (`gh workflow run ci.yml --ref <branch>`) and check the
   "Check the staged ffmpeg against its pin" step prints the new version.
5. Update the version rows in
   [licensing.md §3](licensing.md#3-ffmpeg-the-one-copyleft-component-that-stays-53).

### The installer's shortcut is checked against what was built

`tauri build` writes a generated `installer.nsi` under
`src-tauri/target/release`, and that file is where the shortcut is decided:
the template defines `MAINBINARYNAME` from the config's `mainBinaryName`, and
every `CreateShortcut` targets `$INSTDIR\${MAINBINARYNAME}.exe`. The step
after the build reads it back and fails the job if it names anything but the
app.

It is asserted here rather than as a Rust test because nothing in the Rust
gates runs late enough to see it. The binary set comes from Cargo, the choice
of main binary comes from the bundler, and both happen after `cargo test` and
`cargo clippy` have gone green. A release whose Start Menu entry launched
`gen-contract.exe` passed every other gate in this file, which is the whole
argument for the step. [ci-and-releases.md](ci-and-releases.md#version-and-channels) records what that cost.

The emitter is also no longer built by default, so there is nothing to choose:
`gen-contract` carries `required-features = ["contract-gen"]`, which is why
the contract check and the devtools clippy run name that feature. The two halves are
deliberate. Not building it keeps it out of the installer; naming the main
binary decides the shortcut, and would still be needed the day this package
grows a second binary that does have to ship.

## Release

Runs only for a pushed stable tag, and for a manual run on `main` with the
`publish_release` input set. A push to `main` builds and tests and never
reaches it, with or without the signing key. A run that asks to publish
without the key builds, prints a warning and publishes nothing.

```mermaid
sequenceDiagram
    participant T as Test job
    participant B as Build job
    participant CI as Release job
    participant A as Workflow artifacts
    participant G as GitHub Releases

    par in the same run
        T->>T: tsc, cargo test ×2, clippy ×2
    and
        B->>A: upload the windows bundles
    end
    Note over CI: needs [version, test, notices, build],<br/>cannot start until all are green
    CI->>A: download the bundles
    Note over CI: nothing is rebuilt
    CI->>CI: git log since the highest-sorting other tag → notes.md
    CI->>CI: append standing install caveats
    CI->>CI: latest.json (or alpha.json) from the installer + its .sig
    CI->>G: publish release v<version>, creating the tag
    CI->>G: read alpha.json on the alpha prerelease
    CI->>G: replace it, unless it names a newer version
    Note over G: installed Windows builds poll one of<br/>releases/latest/download/latest.json (stable)<br/>releases/download/alpha/alpha.json (alpha)
```

**It publishes rather than drafts.** The `needs: [version, test, notices, build]` gate
already withholds this job until `tsc`, `cargo test` and `clippy` have all
gone green on that exact commit, so "published" already means "tested". A
human clicking Publish afterwards added latency, not a check.

**Release notes** come from `git log --no-merges` over a range, not GitHub's
own generator, which lists merged PRs only. The range starts at the
highest-sorting *other* tag: for a stable release, the highest other stable
tag; for an alpha, the highest other tag of either kind. The tag the run is
creating is left out, because on a tag push the checkout already holds it and
a re-run of an alpha finds its own, which would make the range empty. `sort -V`
puts `v2.0.0` below `v2.0.0-alpha.3`, so this is the highest-sorting tag, not
always the latest release. The notes describe Kage and link to
`docs/windows-verification.md`; the unsigned-build line follows them.

**The devtools installer is never attached** to a release. See
[dev-portal.md](dev-portal.md).

## The update manifest

Windows builds update themselves from these releases
([daemon.md](daemon.md#updates)). What makes that work is one extra
asset, `latest.json`, written by the `Build update manifest` step from the
artifacts the run just produced:

```json
{
  "version": "0.9.0",
  "notes": "<the same changelog the release carries>",
  "pub_date": "2026-09-08T01:20:53.897Z",
  "platforms": {
    "windows-x86_64": {
      "signature": "<contents of the installer's .sig>",
      "url": "https://github.com/…/releases/download/v0.9.0/…-setup.exe"
    }
  }
}
```

Three things about it are load-bearing.

**The endpoint floats; the URL inside does not.** Installed builds poll
`releases/latest/download/latest.json`, which GitHub always resolves to the
newest non-draft, non-prerelease release, so the endpoint in
`tauri.conf.json` never needs rewriting. But the `url` *inside* the manifest
is the tagged asset path. If it floated too, a download would follow the next
release and stop matching the signature sitting beside it.

**`windows-x86_64` is the only platform key**, because Windows is the only
platform that ships. A build made anywhere else finds no entry and reports
that updates are unavailable: intended behaviour, not a gap.

**The devtools bundle is excluded by config, not by omission.**
`tauri.devtools.conf.json` sets `createUpdaterArtifacts: false`, so it neither
signs nor emits a `.sig`. A dev bundle that updated itself would replace
itself with the production app: the opposite of what renaming the product was
for.

The step fails loudly if the installer or its signature is missing, rather
than publishing a release whose manifest points at nothing.

**The alpha channel gets the same manifest.** After the release is published,
`Publish the alpha manifest` puts its manifest on the `alpha` prerelease as
`alpha.json`, for a stable run as for an alpha one, unless the `alpha.json`
there names a newer version by semver precedence
([`scripts/alpha-manifest.mjs`](../scripts/alpha-manifest.mjs)). The same
version is replaced, because a re-run builds a new installer with a new
signature. The stable release's own files do not change.

If `alpha.json` is there and cannot be fetched or read, the step fails and does
not replace it. The release itself is already published by then. A damaged
manifest and an empty asset left by a failed upload are recovered the same way:
remove the `alpha.json` asset from the `alpha` prerelease, then re-run the
failed job while the run's artifacts are kept (7 days). A re-run alone may not
recover.

## Signing

Two different things share the word.

**Update signing**: configured. `TAURI_SIGNING_PRIVATE_KEY` and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` are secrets of the `release`
environment, so no pull request's run can read them; the matching
public key is in `src-tauri/tauri.conf.json` under `plugins.updater.pubkey`,
and every installed build checks each download against it. **The pair is
permanent**: the public half ships inside every installer ever built, so
losing the private half strands every install in the field
([daemon.md](daemon.md#updates)). It is the pair carried over from the earlier releases, not regenerated; Kage installs to a new folder with a new update address, so it does not update installs of those releases.

**Code signing**: an individual (IV) certificate from SSL.com, whose key was
generated in an Azure Key Vault Premium HSM and cannot leave it. The `build`
job signs in to Azure with its own OIDC token (variables of the `release`
environment `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, `AZURE_SUBSCRIPTION_ID`; Azure accepts
the token only from the `release` environment, which `version` and `build`
name only on main and `v*` tags), and Tauri signs every binary,
the uninstaller and the installer through `relic` with the certificate named
by `AZURE_KEY_VAULT_CERT_ID`, timestamped by `http://ts.ssl.com`. Only a build
that will be published is signed, never the devtools bundle, and a step reads
the signatures back before anything is published. Without the variables a
release is published unsigned and its notes say so. A manual run from
another branch names no environment, so it has no updater key and builds
unsigned. A signed build can still
meet a SmartScreen warning until the certificate has reputation. The `.sig`
file attached to a release is an update signature and does nothing about
this.

## Windows is the only platform that builds

A macOS `.dmg` was produced here as a dev convenience until it was dropped. It
shipped the stub recorder and could not capture a game, so it cost a
10×-billed runner to produce an installer nobody could record with.

Real game capture is Windows-only, and that is a hard constraint rather than a
gap: see
[decision 0001](decisions/0001-capture-without-injection.md).
The cross-platform code stays: it is what keeps the app developable and
testable away from the Windows box.

## The development loop

| Layer | Where | Loop |
|---|---|---|
| LCU, Live Client Data and the state machine | Dev box, against captured fixtures (`fixtures/`) | seconds |
| Library, review UI | Dev box, stub recorder and fixture MP4s | seconds |
| Capture backend | Windows box, `git pull && cargo run` (Rust and MSVC Build Tools installed) | seconds |
| Full integration and Vanguard verification | Windows, CI-built installer | occasional |

- **Run the app with `npm run tauri:dev`**, not `cargo tauri dev`: it passes `--features devtools`, which compiles in the dev portal ([dev-portal.md](dev-portal.md)). Without it the portal's window and every `dev_*` command are absent, and the main window hides its own "Dev portal" button accordingly.
- **Never cross-compile the Windows build.** GitHub Actions `windows-latest` builds the installer (NSIS); download the artifact.
- Vanguard verification (capture works during a real Vanguard-protected game, no flags) is a one-time check per significant capture change, not an iterative loop. Capture iterates against any window (a browser, a video loop); no League is needed.
- The CI decisions worth defending are under [Why pull requests don't build](#why-pull-requests-dont-build), [Why `build` doesn't need `test`](#why-build-doesnt-need-test) and [Windows is the only platform that builds](#windows-is-the-only-platform-that-builds). `test` runs the Rust half twice, with and without `--features devtools`, because an off-by-default feature is otherwise never compiled by CI. `release` publishes rather than drafts, because it needs `version`, `test` and `build`, so "published" means "tested"; publishing creates the tag, which becomes the base `version` counts from next time.

A published release is code-signed once the Azure variables are set; a build from any other push is not, so SmartScreen warns on it. That is not the *update* signing, which does something else ([Signing](#signing)).
