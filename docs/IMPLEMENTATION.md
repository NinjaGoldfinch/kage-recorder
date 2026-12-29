# Implementation

The task list for `kage-recorder`, the recorder of Kage. It starts from
`ninja-recorder` as it stood at commit `d194b29` (2026-12-05), which
is the tree after libobs was removed from it, and does three things in order:
makes the repository Kage and gives it a gate the factory can run, restyles the
window from
[`ninja-design`](https://github.com/NinjaGoldfinch/ninja-design), and reworks the
parts of the daemon that cloud upload will lean on. The cloud work itself comes
next, then what the first upload left: fixes the owner met in real use, gaps the
K1 reviews found, and the status bar. The last section is the recorder's part of
the planning repository's second phase.

**Most of the recorder is kept.** Capture, the MP4 writer, the state machine, the
game event parsing, the daemon and its RPC, the generated contract and the
frontend's stores and logic are not rewritten by anything in this file.

## How to use this file

- **A task is one heading with boxes under it.** Do one task per branch and per
  pull request. Tick its boxes in the same change that completes them.
- **A box is done when it is true on `main`,** behind the gate, not when the code
  is written.
- Tasks are listed in the order they should be done. "After" names the tasks that
  must be merged first.
- **"Checked by"** says what proves the task:
  - **the gate**: `just check`, on any machine, including the factory's.
  - **Windows CI**: the task touches code that only compiles on Windows, or
    something only a started binary shows. The gate passing means little; the
    `Test (windows-latest)` job on the pull request is the check.
  - **the owner's PC**: a real recording of a real game, or the GPU encoder.
    Vanguard refuses a virtual machine and no hosted runner has a GPU, so no
    machine covers this. The pull request says what to try. Tasks marked this
    way are merged on the other checks and tried by hand before the next
    release, not one by one.
- **Ids.** `R` tasks are new in this file and are not yet in the planning
  repository. `K1` and `K2` tasks carry the planning repository's ids, so a pull
  request citing `K1-23` means the same thing in both places.
- If a task cannot be done as written, or the code disagrees with it, do not
  quietly pick one. Say so in the plan you propose.

## Not for an agent

These need a person, an account, a real game or a decision, and are not tasks in
this file.

- **The seed commit**, and the decisions it depended on. The repository is
  public and MIT. libobs was removed in `ninja-recorder` before the seed, so
  this repository's history never held it. The names are in `CLAUDE.md`.
- Tagging `ninja-design` (the window pins `v0.2.0`), and deciding what it
  leaves open: an icon set, the title bar, a focus style, motion, a video player
  and a timeline. R1 tasks propose a treatment where one is missing; the owner
  accepts it at the plan gate and records it in `ninja-design`.
- Windows verification on a real machine with a real game.
- **The release check, on the owner's PC.** Builds go to the alpha channel
  first. Before one is promoted: run the app's capture check (R2-08) and record
  one real game. That is the whole of the manual testing; nothing else waits on
  a person. **The first build has more to check**, once: four checks that
  Kage can show (ffmpeg is found, Settings → Advanced shows the backend
  read-only, uninstall leaves no install directory, a fresh install records and
  scrubs), and one game recorded with the software encoder forced. They are in
  `docs/windows-verification.md`. Kage installs to a new folder, so it never
  installs over a release that had libobs. Removing libobs has not run on
  Windows hardware.
- Signing and publishing releases, and a last `ninja-recorder` release that tells
  existing installs where Kage is. Their update address is built in and points at
  the old repository.
- The planning repository's spikes, and `kage-api` itself.
- Adopting `rustfmt` across the tree. The owner said yes on 2026-12-12 and
  R0-03 did it. Listing the format commit in `.git-blame-ignore-revs` is the
  owner's own commit, because it needs the commit's id on `main`.

## Not scheduled

Worth doing only if a need shows up. No boxes, so the factory does not offer them.

- **A Cargo workspace.** One crate builds one binary that runs as the window, the
  daemon or the capture worker, and Tauri is imported from the core and state
  machine modules. Splitting it into a pure crate, a capture crate, the daemon
  and the window would let the compiler enforce "the window never links
  capture". Do it if the gate on Linux proves too slow or too fragile.
- **H.265.** The MP4 writer parses H.264 parameter sets only. A project of its
  own, and an open question in the planning repository.
- **Restyling the dev portal.** It keeps `dev.css` until the window is done.
- **A self-hosted Windows runner.** A Windows machine with a GPU, a desktop
  session and an audio device could run the capture tests that are switched
  off. There is none to spare today.

---

# R0: the repository becomes Kage

## R0-01 The gate

One command that every later task runs behind. Today the gates are a list in
`CLAUDE.md` that CI repeats step by step, and CI runs on Windows only.

Read: `CLAUDE.md` ("The gates"), `.github/workflows/ci.yml` (the `test` job),
`docs/ci-and-releases.md`. After: the seed. Checked by: the gate, then Windows CI.

- [x] A `justfile` with `setup`, `check` and `dev`. `check` runs, in order:
      Biome, both type checkers, the frontend tests, contract drift, `cargo test`
      with and without `devtools`, and both `clippy` runs. It stops at the first
      failure and says which step failed.
- [x] `just check` passes on Linux and on Windows from a clean checkout after
      `just setup`. Anything a Linux machine cannot run is left out of `check`
      and named in a comment beside it.
- [x] `just check` needs no network once `just setup` has run.
- [x] CI's `test` job calls `just check`, then runs what only Windows can: the
      two smoke scripts, `cargo deny`, and the layout gate. The job keeps the
      name `Test (windows-latest)`.
- [x] `CLAUDE.md` names `just check` as the gate and no longer lists the steps.

## R0-03 Format the Rust tree

Only if the owner has decided to adopt `rustfmt` (see "Not for an agent").

Read: `CLAUDE.md` ("The gates"), `src-tauri/rust-toolchain.toml`. After: R0-01.
Checked by: the gate.

- [x] One commit that runs `cargo fmt` over the tree and changes nothing else.
- [x] A `rustfmt.toml` stating the chosen settings, and `cargo fmt --check` in
      `just check`.
- [x] The commit is listed in `.git-blame-ignore-revs`.
- [x] `CLAUDE.md` no longer says not to run `cargo fmt`.

## R0-04 Rename to Kage

Read: `src-tauri/tauri.conf.json`, `src-tauri/src/update.rs`,
`src-tauri/src/launch.rs`, `src-tauri/nsis/installer-hooks.nsh`,
`scripts/smoke-daemon.ps1`, `scripts/smoke-ui.ps1`. After: R0-01. Checked by:
Windows CI.

The names are the owner's decision and are given in the seed's `CLAUDE.md`. Do
not choose them.

- [x] Product name, main binary name and application identifier are Kage's, in
      every Tauri configuration file.
- [x] The crate, the library, the named pipe, the single-instance name, the log
      file names and the installer are renamed to match.
- [x] Environment variables use one prefix, `KAGE_`. The old `NINJA_` names are
      not read.
- [x] The update check points at this repository's releases. The comment about
      the old repository's redirect is removed with the code it explained.
- [x] Both smoke scripts pass under the new names.
- [x] No file outside `docs/` contains the old name, apart from the README's
      origin line, links to the old repository's issues, R0-06's import and
      the release notes R0-07 rewrites.
- [x] `README.md` describes Kage, says what it came from in one line, and its
      install and development sections are true.

## R0-05 Cut the documents down

`CLAUDE.md` is read in full by every agent on every task. The seed's is short
on purpose, and this task keeps it that way. `DEVELOPMENT.md` is over 4,300
lines, and about a third of the shipped Rust is comment, much of it the history
of an issue.

Read: `CLAUDE.md`, `docs/README.md`. After: R0-04. Checked by: the gate.

- [x] `CLAUDE.md` is under 150 lines: what the project is, which process owns
      what, the gate, the rules that are easy to break by accident, commits. It
      links to a document for anything longer.
- [x] `DEVELOPMENT.md` is split. What describes the system as it is moves under
      `docs/`. What records why a choice was made becomes short decision records
      under `docs/decisions/`. What only tells the story of a fixed bug is
      deleted.
- [x] Every document that described libobs, the backend switch, the v1 to v2
      migration or the workstreams is removed or reduced to a paragraph of
      history.
- [x] `CLAUDE.md` gains one rule for comments: say what the code does and why it
      must, not which issue led to it. Existing comments are not rewritten in
      this task; they are trimmed when a later task touches the file.
- [x] `docs/windows-verification.md`, over 2,300 lines, becomes a release
      checklist of one page: install the alpha build over the last one, run the
      capture check, record one real game, confirm it reports no capture
      problem and plays. Anything a test now covers is removed from it. Of its
      §10.1, the four checks Kage can show are kept, for the first build.
- [x] Every link between documents resolves.

## R0-06 Adopt an existing library

A new application identifier means a new data folder, so Kage starts with an
empty library beside recordings that still exist.

Read: `src-tauri/src/db/mod.rs` (`init`, the migrations),
`src-tauri/src/db/reconcile.rs`, `docs/data-model.md`. After: R0-04. Checked by:
the gate, then the owner's PC.

- [x] A pure function decides, from what is on disk, whether there is an old
      library to adopt: an old data folder with a database, and no Kage database
      yet. Its cases are unit tests.
- [x] On first start with an old library present, the daemon copies the old
      database into Kage's data folder and migrates it. The copy does not move, change or delete the old database or any recording. Afterwards recovery, retention, a delete and a trim act on an adopted recording where it is, as on any other.
- [x] Settings stored in the old database carry over. Nothing reads a stored
      `capture_backend` row, so one carried over is ignored, as it is today.
- [x] A failed copy leaves Kage with an empty library and a log line, never a
      half-written database.
- [x] It runs once. A second start does nothing.

## R0-07 Clear what the seed left

The seed carried a few things that describe `ninja-recorder` or libobs and that
no other task owns.

Read: `src-tauri/nsis/installer-hooks.nsh`, `src-tauri/tauri.windows.conf.json`,
`.github/workflows/ci.yml` (the release notes and the `version` job),
`scripts/release.mjs`, `docs/ci-and-releases.md` ("Version and channels",
"Release"), `docs/daemon.md`. After: R0-05. Checked by: Windows CI.

- [x] The NSIS hooks that remove `$INSTDIR\libobs` are removed, with the hook
      file and its `installerHooks` entry. Kage installs to a new folder, so no
      install of it ever had that directory.
- [x] The release notes CI writes describe Kage as it is and link nothing in
      `ninja-recorder`.
- [x] A push to `main` builds and tests but publishes nothing, with or
      without the signing key. A release comes only from a pushed `v*` tag
      (stable) or a manual run on `main` with `publish_release` set (alpha).
      A manual run with `publish_release` set on any other branch fails in
      the `version` job and publishes nothing. The `version` job, the
      comments in `ci.yml`, `release.mjs` and `update.rs`, and the trigger
      table and "Release" section of `docs/ci-and-releases.md` say so.
- [x] `npm run release -- next` no longer pushes to `main`, which refuses a
      direct push: it commits on a branch of its own, pushes that branch and
      prints where to open the pull request. `cut` still pushes only a tag.
- [x] The code comments that disagree with `docs/daemon.md` say what the code
      does: the header of `daemon/update.rs` (the install half has landed),
      the top of `update.rs` (where the network half lives), and in `lib.rs`
      the passage before `MAIN_WINDOW_LABEL` and the count of plugins registered
      before `setup`.
- [x] `docs/daemon.md` says what is, with no "used to", and "The cost,
      accepted" no longer mentions a build that shared the folder.

## R0-08 A stable release reaches the alpha channel

Found on the owner's PC (2026-12-24): an install of 0.1.0-alpha.32 on the alpha
channel was not offered 0.1.0, which semver sorts above it. The app is right:
`endpoint_for_channel` reads the alpha manifest only, and `update::is_newer`
would offer 0.1.0. The release job is what leaves it out: "Publish the alpha
manifest" in `ci.yml` runs only when the channel is alpha, so after a stable
release `alpha.json` still names the last alpha, and an alpha install hears
nothing until the next alpha is published.

The stable channel does not change. It never sees an alpha
([decision 0026](decisions/0026-alphas-are-prereleases.md)).

Read: `.github/workflows/ci.yml` (the `release` job), `src-tauri/src/update.rs`,
`scripts/release.mjs`, `docs/ci-and-releases.md` ("Version and channels",
"Release"), `docs/daemon.md` ("Updates"), decision 0026. After: R0-07. Checked
by: the gate for the rule, then the owner's next stable release and next alpha,
because no pull request runs the `release` job.

- [x] A stable release also replaces `alpha.json` on the `alpha` prerelease,
      after its own release is published, with the manifest it built for
      `latest.json`: the same version, notes, address and signature. The stable
      release's own files do not change.
- [x] `alpha.json` never goes back a version. A run, stable or alpha, leaves it
      alone when it already names a newer version, and says so in the log. The
      same version is replaced, because a re-run builds a new installer with a
      new signature. With no `alpha` prerelease, or none of its manifest on it
      yet, the run writes it as now. A manifest that is there but cannot be
      fetched or read fails the step and is not replaced.
- [x] The comparison is semver's, in one pure function with tests that
      `just check` runs: `0.1.0` is newer than `0.1.0-alpha.32`,
      `0.2.0-alpha.1` is newer than `0.1.0`, `alpha.10` is newer than `alpha.9`,
      the same version is replaced, and a version that does not parse is an
      error. `sort -V` cannot decide it: it puts `v0.1.0` below
      `v0.1.0-alpha.32`. The `release` job installs no npm packages, so the
      function needs none.
- [x] A new decision record amends 0026: the channels stay separate addresses,
      and the alpha one names the newest release of either kind. The comments in
      `ci.yml` and `update.rs`, the text the `alpha` prerelease is created with,
      and `docs/ci-and-releases.md` (the channel table and the release diagram)
      say so.
- [x] The pull request lists what the owner should look at: after the next stable
      release, `alpha.json` names it and an alpha install is offered it; after
      the next alpha, `latest.json` still names the stable release.

---

## R0-10 The player, tested in WebView2

Every player test runs in jsdom, or in Playwright's Chromium with no file that
plays. R4-13's fix was confirmed in Chromium only. Nothing in CI draws the
window: the UI smoke test starts it from a plain `cargo build`, which has no
`custom-protocol` feature, so it asks for the Vite dev server, which CI does not
run, and its log warns that it "cannot load recordings" because the binary's
identifier is not the devtools one.

Playwright drives a WebView2 window over its remote debugging port. The usual
way to open that port, `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`, is ignored by
an elevated process, and GitHub's Windows runners run as administrator with UAC
off. So a devtools build has to pass the argument itself.

Not known: whether the page hears `visibilitychange` when its window is
minimised. Microsoft asks the host to set `IsVisible` when that happens, and
from reading wry 0.55.1 and tauri-runtime-wry 2.11.4, neither does.

Read: `src-tauri/src/lib.rs` (`create_main_window`), `src-tauri/src/dev/seed.rs`,
`src/lib/review/player.svelte.ts`, `scripts/smoke-ui.ps1`,
`.github/workflows/ci.yml` (the `test` job), `docs/ci-and-releases.md`. After:
R4-13. Checked by: Windows CI.

- [x] A devtools build opens WebView2's debugging port when an environment
      variable names one, on the main window only, and keeps the arguments wry
      passes by default. Without the variable nothing changes, and a release
      build has none of this code.
- [x] `Test (windows-latest)` builds the app with its own frontend and the
      devtools identifier, starts it, seeds two recordings from
      `fixtures/sample.mp4`, and drives the window with the Playwright already in
      the lock file. The log names the WebView2 version. A window that cannot be
      reached fails the job.
- [x] A seeded recording opens and plays: its time moves and there is no video
      error.
- [x] Leaving while it plays, then opening the other recording and the same one,
      shows Play on a paused video, and the controls are still drawn after the
      idle delay.
- [x] The run records whether WebView2 drops the queued `pause` event when a file
      is unloaded straight after `pause()`, which is the cause R4-13 found in
      Chromium.
- [x] The run records whether the page becomes hidden when the window is
      minimised, whether playback stops, and whether it resumes on restore. What
      it finds is reported and changes no code here: a player that keeps playing
      while minimised is a task of its own.
- [x] A failure leaves a screenshot, the page's console and both logs in the
      job's artifact, and the app and its daemon are stopped either way.
- [x] `docs/ci-and-releases.md` describes the step, and `docs/frontend.md` says
      which player tests run in WebView2.

## R0-11 A rule for migrations, and tests that hold it

A shipped migration is never edited, and only a sentence says so: nothing fails
when one is changed, removed or moved. An upgrade is tested from four older
versions with a few rows each. Two more tests start at "the latest version less
one", which has moved past the migration each was written for.

The release before a migration refuses the database after it (`Db::init`,
`SchemaTooNew`), so going back means restoring a copy.

Read: `src-tauri/src/db/migrations.rs`, `src-tauri/src/db/mod.rs` (`init`),
`src-tauri/src/db/tests.rs`, `src-tauri/src/db/cloud.rs` (its upgrade tests),
`docs/data-model.md`. After: R0-05. Checked by: the gate.

- [x] `CLAUDE.md` has a "Database migrations" section, which replaces its line
      on appending migrations.
- [x] `docs/REVIEW_RULES.md` holds the reviewers' rule for a migration, and
      `docs/README.md` lists the file.
- [x] A test compares every migration with a checksum saved in the repository,
      and fails when one is changed, removed or reordered. A migration with no
      saved checksum fails too, and the message gives the exact line to add. For
      a changed one it says to restore it and append another.
- [x] A test builds databases at versions 1, 7, 13 and 23, with made-up rows in
      every table each version has, and opens them as the app does. Every old
      value is unchanged, except those a migration changes on purpose, which are
      checked by name.
- [x] The two tests that start at the latest version less one start at 18 and
      12, the versions before the migrations they test.
- [x] `docs/data-model.md`'s steps for a new migration include the checksum, and
      no longer give a count of migrations.

## R0-12 A copy of the library before an update migrates it

An update brings its migrations with it, and the daemon runs them the first time
it opens the library. The version before then refuses that library, so going back
needs a copy from before, and nobody knows to make one.

Migrating without a copy is worse than not starting, so a copy that fails stops
the daemon. Nothing shows a person that today: the daemon logs why it cannot open
the library and exits, no tray icon appears, and the window says "Reconnecting…"
while it starts another daemon every 15 seconds or so.

Read: `src-tauri/src/db/mod.rs`, `src-tauri/src/db/adopt.rs`,
`src-tauri/src/daemon/mod.rs` (`start`), `src-tauri/src/daemon/spawn.rs`,
`src-tauri/src/daemon/notify.rs`, `src-tauri/src/ui/link.rs`,
`src/lib/stores/daemon.svelte.ts`, `docs/data-model.md`, `docs/daemon.md`. After:
R0-11. Checked by: the gate, Windows CI, then the owner's PC.

- [x] When the library has migrations to run, the daemon copies it first,
      including what is still in the `-wal` file, and checks the copy. One update
      makes one copy, however many migrations it runs. A new library, one that is
      up to date and one from a newer version are not copied.
- [x] Whether to copy, and which copies to delete, are pure functions with tests.
- [x] A copy is named by the schema version it holds. A second one of the same
      version replaces the first only once it is complete, and a copy that was cut
      off is never taken for a finished one.
- [x] Two copies are kept: the one just made and the newest other, by when they
      were made. Older ones go only after the migrations have succeeded. One that
      cannot be deleted is logged and stops nothing.
- [x] If the copy fails, no migration runs, the library is unchanged and the
      daemon does not start. The next start tries again.
- [x] A person is told when the library cannot be opened, whether or not a window
      is open: what went wrong, that Kage is not recording, and what to do. That
      covers a failed copy, a failed migration and a library from a newer version.
      The retries do not repeat a notification.
- [x] Tests cover a copy taken while the window holds the library open with rows
      still in the `-wal` file, a failed copy, and a restored copy that upgrades
      again with its rows intact.
- [x] `docs/data-model.md` says where the copies are, what they leave out and how
      to restore one, including removing the `-wal` and `-shm` files first.
      `docs/daemon.md` describes the start and the message, and a decision record
      says why a failed copy stops the daemon.
- [x] `CLAUDE.md` and `docs/REVIEW_RULES.md` no longer say to make the copy by
      hand.
- [x] The pull request lists what the owner should try: an update that has a
      migration, going back with the copy it made, and a copy that cannot be
      written.

## R0-13 Migrations compared with main

R0-11's tests compare the code with files in the same change, so a change that
edits both passes. Editing a migration and its checksum together passes today.
So does no longer writing a column that another one replaces: no test looks.

`main` is the baseline, because every migration on it counts as shipped. The
last stable release decides only whether a planned removal is due.

Read: `src-tauri/src/db/migrations.rs`, `src-tauri/src/db/migrations/tests.rs`,
`src-tauri/src/db/mod.rs`, `docs/data-model.md`, `docs/ci-and-releases.md`,
`.github/workflows/ci.yml` (the `test` job). After: R0-12. Checked by: the gate,
then Windows CI.

- [x] `schema.txt` lists every column with its type, and `written.txt` says for
      each whether Kage's own save functions fill it. Both sit beside
      `checksums.txt`. A test in the gate fails when either differs from the code,
      and the message gives the lines to change.
- [x] A column the test cannot fill is listed as such, with the reason. A new
      column has to be in one list or the other.
- [x] `.factory/stages/migration_guard/` compares a change with its base commit. It
      fails when a checksum on the base is changed, moved or gone, when a column
      is missing or has another type, and when a column that was filled no longer
      is. A new migration, column or table passes.
- [x] The script, and the Rust file that lists checksums and columns, both come from
      the base commit, not the change.
- [x] `exceptions.txt` is the only way through, and it is append-only. No longer
      writing a column needs the last stable release to have filled both it and
      its replacement. Dropping one needs that release to have stopped filling it.
      Anything else is marked as the owner's decision, with a reason.
- [x] The `Test (windows-latest)` job runs the script from the base side of the
      merge, and reads the release named in an exception.
- [x] The comparison is a pure function with tests for each case above.
- [x] `CLAUDE.md`, `docs/REVIEW_RULES.md`, `docs/data-model.md` and
      `docs/ci-and-releases.md` describe the check, what it cannot see, and the
      files a migration's plan has to name.

---

# R1: the window, restyled

The window's logic is kept. Its look is replaced: `src/lib/styles/app.css` is one
global stylesheet of 3,238 lines and 267 class names, no component has styles of
its own, and `tokens.css` is a separate set of values with a light theme.
Nothing in either file is a source for the new look.

Rules for every R1 task:

- Read `node_modules/ninja-design/DESIGN.md` first. Colours, sizes and spacing
  come from its tokens. No literal colour anywhere.
- Where `DESIGN.md` has a pattern, use it as written. Where it has none, propose
  one in the plan, built from the existing tokens, and say plainly that it is
  new. Do not invent a token.
- No change to behaviour, to the stores or to the contract.
- The screenshots from R1-01 change in the same pull request as the styles.

## R1-01 Screenshots of every view

The record of what the window looks like, taken before anything changes, so each
later task shows a before and an after.

Read: `src/lib/transport/mock.ts`, `vitest.layout.config.ts`,
`src/lib/components/library/Row.layout.test.ts`, `docs/frontend.md`. After:
R0-01. Checked by: the gate.

- [x] A screenshot suite that renders the window in a real browser from the mock
      transport's fixtures, with no daemon, and captures: the
      library (empty, with rows), the review page (with markers, with notes),
      each settings section, the objectives, the client states, an update notice
      and a toast. A missing file shows only as the review page's "couldn't be
      played" panel, which is in both review images. The window has no setup
      state: the empty library with League closed is the first launch.
- [x] Each is captured at the window's smallest size and at a wide one. Time,
      random ids and animation are fixed so two runs give identical images.
- [x] The images are committed under one folder, and `just screenshots` rewrites
      them. A test fails when a view no longer matches its committed image.
- [x] The images are produced on Linux only, and the suite says so: fonts differ
      between systems, so an image made on Windows is never committed.
- [x] `CLAUDE.md` tells an agent that changes a view to run `just screenshots`
      and commit the result, and tells a reviewer to open the changed images.

## R1-02 Tailwind and the shared tokens

Read: `ninja-design`'s `README.md` ("In a project that uses Tailwind 4"),
`index.html`, `src/lib/App.svelte`, `src/lib/components/settings/Appearance.svelte`.
After: R1-01, and a tagged `ninja-design`. Checked by: the gate.

- [x] `ninja-design` is a development dependency pinned to a tag, and Tailwind 4
      is installed through its Vite plugin. The plan says what each is for.
- [x] One entry stylesheet imports Tailwind, `ninja-design/theme.css` and
      `ninja-design/base.css`, and is loaded before first paint.
- [x] The light theme is gone: the theme setting and its Settings row, the boot
      script in `index.html`, the stored preference, and their tests.
- [x] The old stylesheets still load after the new one, so every view still
      renders. Nothing is restyled in this task beyond what losing the light
      theme forces.
- [x] `CLAUDE.md` gains the line `ninja-design`'s README gives for agents.

## R1-03 Split the review page's script

`Review.svelte` is 793 lines, 641 of them script: the player, the keyboard, the
timeline's state and the notes are in one component.

Read: `src/lib/components/review/Review.svelte`, `src/lib/review/`,
`src/lib/timeline/`, `src/lib/stores/review.svelte.ts`. After: R1-01. Checked by:
the gate.

- [x] Playback state, keyboard handling and the seek and marker arithmetic move
      into modules under `src/lib/review/` and `src/lib/timeline/`, as pure
      functions or rune stores, each with unit tests.
- [x] `Review.svelte` is under 250 lines and holds markup, wiring and nothing
      that needs a test of its own.
- [x] No screenshot changes, and `Review.layout.test.ts` passes unchanged.

## R1-04 Restyle the shell

Read: `DESIGN.md` ("Layout", "Buttons", "Links", "States"), the "App bar",
"Client status", "Buttons" and "Toast" sections of `app.css`,
`src/lib/components/shell/`. After: R1-02. Checked by: the gate.

- [x] The app bar, the client status panel, toasts and every shared button are
      styled with utilities from the tokens, in their components.
- [x] The window has no system title bar, so the app bar's window buttons and
      drag region need a treatment `DESIGN.md` does not have. The plan proposes
      one.
- [x] Icons follow the one rule `DESIGN.md` has: inline SVG, `currentColor`,
      16 pixels. The plan lists every icon the shell uses.
- [x] Their sections are deleted from `app.css`.

## R1-05 Restyle the library

Read: `DESIGN.md` ("Containers", "Small marks", "Tables", "Bars"), the "Stats
bar", "Toolbar" and "VOD cards" sections of `app.css`,
`src/lib/components/library/`. After: R1-04. Checked by: the gate.

- [x] The stats bar, the toolbar and the recording row are restyled. A row is
      the site's result row: the coloured left edge with the word beside it.
- [x] `win`, `loss` and the neutral edge are used only for a game's result, and
      `loss` also for our own death count, as `DESIGN.md`'s match row draws it.
- [x] `Row.layout.test.ts` passes for every kind of row in its list, updated
      where a size changed on purpose.
- [x] Their sections are deleted from `app.css`, except the unused `.empty-title`
      rule, left so this deletion and R1-07's do not touch; R1-08 deletes it.

## R1-06 Restyle the review page

Read: `DESIGN.md` ("Charts", "Tooltip", "Not decided"), the "Review view",
"In-player controls", "VOD timeline" and "Timed notes" sections of `app.css`,
`src/lib/components/review/`. After: R1-03, R1-05. Checked by: the gate.

- [x] The player controls, the timeline, the marker list, the rail and the timed
      notes are restyled.
- [x] `DESIGN.md` has no player and no timeline. The plan proposes both, as
      patterns the site's VOD page can take unchanged later.
- [x] On the timeline the two sides are `team-blue` and `team-red`, never `win`
      and `loss`.
- [x] `Review.layout.test.ts` passes at every window shape it checks.
- [x] Their sections are deleted from `app.css`.

## R1-07 Restyle settings, updates and the review form

Read: `DESIGN.md` ("Fields", "Choosing between views", "Headings"), the
"Settings", "Updates" and "Review form and objectives" sections
of `app.css`, `src/lib/components/settings/`, `reviewform/`, `objectives/`.
After: R1-04. Checked by: the gate.

- [x] Every settings section, the update views, the review form and the
      objectives are restyled.
- [x] A switch is a control `DESIGN.md` does not have; the plan proposes one and
      every on/off setting uses it. Settings has no slider and no path picker
      (Storage shows the folder with an "Open folder" button), so neither is
      proposed.
- [x] Their sections are deleted from `app.css`.

## R1-08 Remove the old stylesheet

Read: `src/lib/styles/`. After: R1-05, R1-06, R1-07. Checked by: the gate.

- [x] `app.css` and `tokens.css` are deleted. No component uses a class that
      only they defined.
- [x] A test renders every view from R1-01 and fails if any element's computed
      colour, background or border colour is not a `ninja-design` token, or a
      token at a stated alpha.
- [x] A check in `just check` fails on a colour literal in any `.svelte`, `.ts`
      or `.css` file outside `src/dev/` and the dev portal.
- [x] `dev.css` still styles the dev portal and loads only there.

---

# R2: the daemon, reworked where upload will lean on it

## R2-01 Finalising, out of the supervisor

`Supervisor::stop_recording` is 344 lines. It stops capture, builds the row,
writes the recording, its markers and samples, saves the review facts, runs
retention, publishes five kinds of event and starts the summary and the trim.

Read: `src-tauri/src/state_machine/supervisor.rs` (`stop_recording`,
`RecordingSession`), `src-tauri/src/db/mod.rs` (`finish_recording`),
`docs/recording-pipeline.md`. After: R0-01. Checked by: the gate.

- [x] A pure function takes what the session and the recorder produced and
      returns what to store: the recording row, its markers, its samples and the
      review facts. Its cases are data, including a recording with no session
      and one whose output could not be saved.
- [x] A thin wrapper in a module of its own writes that to the database in one
      transaction. Today a failure part-way leaves a recording without markers.
- [x] `stop_recording` is under 80 lines: stop, decide, store, publish.
- [x] Every existing supervisor test passes unchanged.

## R2-02 A recording settles

After a recording stops, the faststart remux runs inside the recorder's stop,
before the row exists, and its result is only logged. The trim, the match summary
and the resume of an interrupted summary are three callbacks set on the
supervisor. The trim replaces the file. Nothing records that they have finished,
so nothing can safely wait for them, and upload must.

Read: `src-tauri/src/daemon/mod.rs` (`wire_settle`, once `wire_finalize_work`), `src-tauri/src/trim.rs`,
`src-tauri/src/recorder/remux.rs`, `src-tauri/src/catch_up.rs`,
`src-tauri/src/backfill.rs`, `src-tauri/src/db/reconcile.rs`. After: R2-01.
Checked by: the gate.

- [x] A migration adds, for each recording, the state of each step after
      capture: remux, trim and summary, each one of pending, done, failed or not
      needed.
- [x] A pure function takes those states and says what to run next. Settled
      means no step is pending. A failed summary can still be completed by a
      later client connection within 48 hours, and nothing else changes after a
      recording is settled. Its cases are data.
- [x] The trim and the summary run one after another for a recording, through
      that function, and record their result. The remux is recorded where it
      runs, in the recorder's stop and in startup recovery. The three callbacks
      set on the supervisor are replaced by one.
- [x] At start, a recording with a step still pending is picked up: the trim
      of an interrupted cut is put back from its original first, and the
      summary is recorded from what the row holds, with no client needed.
      Nothing in catch-up, backfill or the folder scan changed.
- [x] A `recordingSettled` event is published once for each recording that
      owed a step, and the contract is regenerated.
- [x] Existing recordings are migrated as settled.

## R2-03 Supervisor locks

The supervisor holds seventeen mutexes and calls `lock().unwrap()` in 46 places,
so one panic while a lock is held makes every later call panic too, in the
process that must outlive the window.

Read: `src-tauri/src/state_machine/supervisor.rs` (the `Supervisor` struct).
After: R2-02. Checked by: the gate.

- [x] No `lock().unwrap()` remains in the file outside `mod tests`. A poisoned
      lock is recovered and logged once.
- [x] Fields that are always read and written together share one lock. The plan
      lists which, and says why no ordering between the remaining locks can
      deadlock.
- [x] The callbacks that remain are set once at construction, not through
      setters behind a mutex.
- [x] Every existing supervisor test passes with its assertions and the
      sequence it drives unchanged. The five that installed a callback through
      a setter pass it at construction.

## R2-04 The platform of a recording

A recording stores the game's id and not its platform. `kage-api` needs both to
name a match, and the planning repository assumes the recorder already has them.

Read: `src-tauri/src/lcu/` (`GameIdentity`, `gameflow.rs`, `match_data.rs`),
`src-tauri/src/db/mod.rs` (`recordings`), `fixtures/`. After: R2-01. Checked by:
the gate.

- [x] The plan says where the platform comes from in the League client's local
      API, with a recorded fixture that shows it. If no fixture shows it, stop
      and say so.
- [x] A migration adds a nullable platform to `recordings`. It is filled when
      the post-game summary from match history lands (the deferred patch and the
      connect sweep, and the backfill button where the list's entry carries
      one, which no fixture shows), because the match document does not exist
      when a recording starts or finishes. It is filled for older recordings
      from an archived match document at the daemon's start. A custom game and a
      recording whose summary never landed have none.
- [x] The recording row in the contract carries it, and the contract is
      regenerated.
- [x] A recording with no platform is still listed and playable.

## R2-05 Video bitrate as a setting

The bitrate is a constant, 8 Mbps at a constant rate. It decides how much a
recording costs to store.

Read: `src-tauri/src/recorder/own/win/encode.rs`, `h264.rs`, `session.rs`,
`src-tauri/src/recorder/own/plan.rs`, `src/lib/components/settings/`. After:
R0-01, R1-07. Checked by: Windows CI, then the owner's PC.

- [x] A quality setting with three named levels, stored in `settings_kv`, with
      8 Mbps as the default so nothing changes for someone who never opens it.
      The plan gives each level's bitrate and its size for a thirty-minute game.
- [x] A pure function turns the setting into encoder parameters. Its cases are
      unit tests that run on any machine.
- [x] The setting applies from the next recording, never to one in progress.
- [x] Settings shows it, with the size for each level.
- [x] The recording's diagnostics record the bitrate it was made with.
- [x] The pull request lists what the owner should record: one game at each
      level, with the file sizes.

## R2-06 A frame from the test recording

The Windows job already records a synthetic picture with the software encoder
and reads the file back with the recorder's own reader. It did not decode it,
because the runner had no ffmpeg on PATH (R2-07 stages one and puts it on PATH
for the gate), and nothing let a person look at it.

Read: `src-tauri/src/recorder/own/win/tests.rs`, `.github/workflows/ci.yml`.
After: R0-01. Checked by: Windows CI.

- [x] The four-track software-encoder test leaves its file where the job can
      find it.
- [x] The job extracts one frame from the middle of it with the staged ffmpeg
      and uploads the frame and the file's stream listing as an artifact, on
      success and on failure.
- [x] The job fails if the frame cannot be extracted.

## R2-07 Window capture on the hosted runner

The test that records a real window, `own_backend_records_a_window`, is switched
off "until it proves stable on the runner". Nobody has tried. There is no
self-hosted Windows machine, so the hosted runner is the only place a machine
can check capture at all.

Read: `src-tauri/src/recorder/own/win/tests.rs` (its header and that test),
`.github/workflows/ci.yml`. After: R2-06. Checked by: Windows CI.

- [x] The pinned ffmpeg is on `PATH` for the gate step, so the encoder tests'
      own `decode` runs on the runner: every stream of each file decodes with
      no error. The plan says where the job stages it, and what the smoke build
      and the smoke scripts see once a real `ffmpeg.exe` is in the resource
      folder.
- [x] The test runs in the `test` job with the software encoder forced, and
      uploads a frame from the recorded window as an artifact, as R2-06 does.
- [x] It is run twenty times on the hosted runner before it is made a required
      part of the job. The pull request gives the count of passes and the reason
      for each failure.
- [x] If it passes every time, it is no longer `#[ignore]`d on the runner. If it
      does not, it stays switched off, and its comment says what was tried, on
      which runner image, and what failed. Either outcome completes this task.
- [x] The two tests no hosted runner can run stay switched off and are named in
      `docs/windows-verification.md` as checks to run by hand before a release:
      `hardware_encoder_writes_every_track` and `process_loopback_activates`.

## R2-10 The backend on a machine with no GPU

The backend's device always asks for video support (`device::create_device`:
BGRA and video support, on the chosen adapter) and has no other way. On the
hosted runner DXGI lists two adapters, both the Microsoft Basic Render Driver,
and both refuse that device (`0x887A0004`), so `prepare` fails: the window test
passed 0 of 20 there (R2-07). The software encoder needs no video processor,
because frames for it can be converted on the CPU (`convert.rs`). So a machine
with no GPU, the case the software fallback exists for, cannot record at all.

Read: `src-tauri/src/recorder/own/win/device.rs`, `session.rs` (`bring_up`),
`convert.rs`, `scale.rs`, `tests.rs` (the window test and its header),
`docs/capture.md`. After: R2-07. Checked by: Windows CI.

- [x] When the software encoder is chosen and the adapter refuses a device with
      video support, the backend makes one without it, and its log line says
      which device it got and why. The hardware path is unchanged: it still
      needs video support, and fails as today without it.
- [x] Which device to ask for next is a pure function, with unit tests that run
      on any machine.
- [x] With no video processor, frames reach the encoder through the CPU
      conversion, and a window whose size differs from the output is still
      recorded. The plan says how, and what the picture looks like.
- [x] The window test is counted again on the hosted runner, twenty runs, with
      `scripts/window-capture-runs.ps1`, as R2-07 did. If it passes every time,
      it runs in the `test` job as a required step and uploads its frame. If it
      does not, it stays switched off and its comment says what failed. Either
      outcome completes this task.

## R2-08 A capture check in the app

What no runner can test is checked by hand on the owner's PC before a release.
This makes that one click and fifteen seconds, with no game running, in place of
three tests run from a terminal.

Read: `src-tauri/src/recorder/own/win/tests.rs` (the three `#[ignore]`d tests),
`src-tauri/src/recorder/problem.rs`, `src-tauri/src/mp4/read.rs`,
`src/lib/components/settings/`. After: R0-01, R1-07, R2-10. Checked by: Windows
CI, then the owner's PC.

- [x] A `capture_check` command records about ten seconds of a window the app
      opens itself, with the encoder and the audio sources the current settings
      would use for a game, then deletes the file.
- [x] It reports, for each of video capture, the encoder, each audio source and
      the written file, whether it worked and why not. The file is judged by the
      recorder's own reader. The encoder line says hardware or software, and a
      fall back to software is reported as a problem, not hidden.
- [x] What it decides from the results is a pure function with unit tests that
      run on any machine.
- [x] It refuses to run while a game is being recorded.
- [x] Settings has a "Check capture" button that shows the report. The result of
      the last run, with the app version, is kept and shown in the diagnostics.
- [x] The contract is regenerated, and the mock transport answers the command.

## R2-09 Split the database module

`db/mod.rs` is 1,990 lines of shipped code: eighteen migrations and forty public
functions over every table.

Read: `src-tauri/src/db/`. After: R2-02, R2-04. Checked by: the gate.

- [x] Migrations are in a module of their own, in order, unchanged.
- [x] Functions are grouped into modules by what they store: recordings, markers
      and samples, settings, retention. `Db`'s public interface is unchanged.
- [x] No SQL changes. Every existing test passes unchanged.

## R2-11 A saved microphone that is not connected

A chosen microphone that is no longer active was reported as "disconnected" and
never tried again for the rest of the game. It is now found again, stood in for,
or waited for, and told in words that are true.

Read: `docs/capture.md`, decision 0029. After: R2-09. Checked by: the gate,
Windows CI, the owner's PC.

- [x] The daemon remembers the microphone's friendly name and container id
      beside the saved endpoint id, read by the daemon itself, with no
      migration.
- [x] Every open resolves a chosen microphone the same way (saved id, container,
      name, Windows default as a stand-in, then waiting), at the start and
      mid-game, in a pure function with tests.
- [x] A chosen microphone with nothing to use waits and joins late; its track
      is in the file from tick 0.
- [x] A first-open failure that is recoverable is retried on the schedule a
      loss mid-game is.
- [x] A stand-in and a microphone that was not connected are told without a
      report request, and none is worded "disconnected".
- [x] A microphone found again at the start is saved as the microphone.
- [x] Settings shows a saved microphone that is not connected, and the log
      names the device that opened or failed.
- [x] The owner has tried the checks in the pull request on their PC.

## R2-12 A microphone clock off by more than the slips can hold

On the owner's PC the JBL Quantum800 microphone runs about 2000 ppm slow
against QPC, and its stamps step 5 to 7 ms off the sample count and come back
about 2.4 times a second. The aligner answered each step with about 6 ms of
silence and about 5 ms cut (thousands a game, audible), and rebaselining at
each one reported about -8000 ppm for a clock that is near -2000.

Read: `src-tauri/src/recorder/own/clock.rs`, `feed.rs`, `mix.rs`,
`win/audio/endpoint.rs`, `docs/capture.md`. After: R2-11. Checked by: the gate,
Windows CI, the owner's PC.

- [x] A WASAPI discontinuity flag no longer places a packet by itself; the
      recorder's own re-anchors still do.
- [x] A step between 5 and 50 ms is filled or cut only once it has held half a
      second.
- [x] Drift is corrected while a step waits.
- [x] Slips steer by a 16-packet average of the error, are spread through the
      packet, and hold a device 10,000 ppm off without a jump (the tests'
      worst residual is 86 samples, 1.8 ms).
- [x] The raw drift is the device's clock: -2000 ppm on sources fitted to the
      owner's log.
- [x] The stop line counts the steps that came back, how many began at a
      flagged packet, and the longest; the open line names the engine's mix
      format; `docs/capture.md` says what the corrector holds and what the
      figures mean.
- [x] The owner has tried the checks in the pull request on their PC.

---

# K1: cloud upload

The planning repository's recorder tasks for its first phase. The planning
repository is private and this one is public, so the design is not copied here.
[`docs/cloud.md`](cloud.md) is the part of it a recorder needs: the upload state
machine, the rules, the tables, the commands and events, and the routes it
calls. Each task reads from it.

Every K1 task: a recorder that is never linked makes no call to `kage-api` and
behaves exactly as before. No token is ever logged, stored in the database or
sent to the window.

## K1-20 Upload tables

Read: `docs/cloud.md` ("The upload state machine", "Tables"). After: R2-09.
Checked by: the gate.

- [x] One migration adds `cloud_uploads`, one row for each recording that is or
      was queued, and `cloud_upload_parts`.
- [x] The states are exactly the design's: queued, preparing, uploading, paused,
      completing, done, failed, over quota, cancelled.
- [x] Deleting a recording removes its upload rows.

## K1-21 The account

Read: `docs/cloud.md` ("Contract additions", "Settings", "Routes"). After:
K1-20. Checked by: Windows
CI.

- [x] The device token is kept in Windows Credential Manager and nowhere else.
      On other systems an in-memory store stands in, for tests.
- [x] `cloud_link_with_token`, `cloud_unlink` and `cloud_status` exist. Unlink
      revokes the token on the server, then deletes it locally, and deletes it
      locally even if the server cannot be reached.
- [x] A `401` from any call marks the account unlinked, once.
- [x] `cloud.api_base` is a setting with the production address as its default.

## K1-22 The plan function

Read: `docs/cloud.md` ("The rules `plan::next` encodes"). After: K1-20. Checked by: the gate.

- [x] `cloud::plan::next` is pure: it takes the queue rows, the game phase, the
      settings, the account state, free disk space and the clock, and returns a
      list of actions. No I/O and no `now()` inside.
- [x] There is a case, as data, for every row of the design's rules table: never
      during a game, one upload at a time, backoff, resume, an expired upload,
      unlinked, no disk space, a file that moved or was deleted.
- [x] A recording that has not settled (R2-02) is never prepared.

## K1-23 Transfer

Read: `docs/cloud.md` ("Routes", "Creating an upload", "Errors the recorder
handles"). After: K1-21, K1-22. Checked by: the gate.

- [x] Parts are sent in parallel to the signed addresses the server gives, each
      with `Content-MD5`, and each returned ETag is checked and stored.
- [x] After a restart, the server's part list is the truth and only missing
      parts are sent.
- [x] A part that fails is retried with the plan function's backoff. Nothing in
      this module decides when to retry.
- [x] Tests run against a local fake of the server and the store, with no
      network: a stalled part, a wrong ETag, an expired upload.

## K1-24 The queue

Read: `docs/cloud.md` ("Where it sits", "What triggers an upload"). After:
K1-23, R2-02, R2-04. Checked by: the gate, then the owner's PC.

- [x] `cloud::queue` only carries out what the plan function returns.
- [x] It listens for `recordingSettled` and for the supervisor's phase changes.
      From champion select until the end-of-game screen, nothing is sent; a part
      in flight is given five seconds, then dropped.
- [x] The only trigger in this phase is the user asking. Automatic policies are a
      later phase.
- [x] The pull request says what the owner should try: start a game during an
      upload, and quit the daemon during one.

## K1-25 Review data

Read: `docs/cloud.md` ("Sending the review data"). After: K1-24. Checked by: the gate.

- [x] After `complete`, one call sends the recording offset, the markers, the
      samples, the scoreboard and a schema version.
- [x] Diagnostics, archived match documents, ratings, notes, objectives and
      takeaways are never sent. A test pins the exact set of fields.
- [x] The call is sent again when data it carries changes for an uploaded
      recording.

## K1-26 Sync

Read: `docs/cloud.md` ("Keeping the two libraries in step"). After: K1-24. Checked by: the gate.

- [x] `cloud::sync` runs at start, after each completed upload and every thirty
      minutes while linked.
- [x] The reconciling is a pure function with a case for every row of the
      design's table.
- [x] The cloud never causes a local file to be deleted, and a local delete never
      causes a cloud delete. Both are tests.

## K1-27 The contract

Read: `docs/cloud.md` ("Contract additions"), `src-tauri/src/contract/`. After:
K1-24. Checked by: the gate.

- [x] The commands and events the design lists are declared in Rust and generated
      into TypeScript. Commands for a later phase are not added early.
- [x] `uploadProgress` is published at most twice a second.
- [x] The mock transport answers every new command from fixtures.

## K1-28 The window

Read: `docs/cloud.md` ("What the window shows"),
`node_modules/ninja-design/DESIGN.md`. After: K1-27, K1-30, R1-08. Checked by:
the gate.

- [x] A cloud badge on a library row: uploaded, uploading with a percentage,
      failed with the reason.
- [x] An Upload action on a recording, and an Uploads view of the queue with
      pause, retry and cancel.
- [x] Settings has a Cloud section: link by pasted token, unlink, the plan and a
      usage bar.
- [x] Each new view and state is in the screenshot suite.

## K1-29 The dev portal's fake server

Read: `docs/cloud.md` ("Testing without a server"), `docs/dev-portal.md`. After:
K1-24, K1-30. Checked by: the gate.

- [x] The devtools build has a fake `kage-api` and a fake store. The HTTP layer
      is shared with the fake the queue's tests use (`cloud::fake_wire`); the
      stateful fake is new, because the tests' fake is scripted one handler per
      test and keeps nothing between calls.
- [x] From the portal a person can stall a part, expire an upload, return
      "quota exceeded" and start a game in the middle of an upload.
- [x] None of it is compiled into a build without `devtools`.

## K1-30 Pre-flight

Read: `docs/cloud.md` ("Creating an upload", "What the server checks, and what
the recorder does about it"), `src-tauri/src/mp4/read.rs`. After: K1-24. Checked
by: the gate.

- [x] Before an upload starts, the recorder's own reader runs over the file and
      refuses what the server's shape check would refuse, with the same reason.
- [x] A file that fails is marked failed without a byte being sent, and is not
      retried until the file changes.
- [x] The cases are files broken one check at a time, shared in form with
      `kage-api`'s shape check tests.
- [x] The same reader fills `video` and `audio` in the create request: the
      codec, frame size, frame rate and bitrate of the video track, and the
      codec and bitrate of each audio track. K1-24 left these as a seam with
      nothing behind it, so until this box no upload can start. A figure the
      file does not give fails the upload; none is guessed.

---

# R3: what the first upload left

Defects the owner met on their PC, gaps the K1 reviews found, and the status bar
from the owner's drafts of the window. Nothing here needs `kage-api` to change.

## R3-01 A trim that comes off a rounding error long

`trim::removal_is_plausible` refuses a removal that is longer than asked,
however small the excess. The removal is worked out from two probed durations,
which carry frame and packet rounding, so a cut that lands exactly where it was
asked to is refused about half the time, and the recording keeps its loading
screen. Seen on the owner's PC on 2026-12-08: "asked ffmpeg to skip 16.7s but
16.7s came off". A recording already marked trim `failed` is left as it is.

Read: `src-tauri/src/trim.rs`, `docs/recording-pipeline.md`. After: R0-03.
Checked by: the gate.

- [x] A removal longer than asked by no more than a small tolerance is accepted,
      and anything past it is still refused. The plan proposes the tolerance
      and says why.
- [x] `removal_is_plausible` stays pure. Its cases include 16.7 s asked with a
      few milliseconds more removed (accepted) and the existing 18.0 asked,
      18.5 removed (refused).

## R3-02 The note editor closes with the review

Leaving the review resets the player but not the note editor, and the review
page stays mounted, so an editor left open survives Back and sits over the next
recording with the old recording's time. It came with the seed.

Read: `src/lib/components/review/Review.svelte` (`teardown`),
`src/lib/review/player.svelte.ts` (`reset`), `src/lib/review/composer.svelte.ts`.
After: R0-03. Checked by: the gate.

- [x] Every way out of the review closes the note editor. A note that was not
      saved is discarded, as Cancel discards it.
- [x] A test opens the editor, leaves the review, opens another recording and
      finds no editor.

## R3-03 The review player and the trim

The window opens any recording, whatever its settle state. The trim replaces
the file by renaming, and the asset protocol opens the path again for every
range request. A review opened in the seconds between the row appearing and the
trim's swap reads a different file part way through and fails with
`PIPELINE_ERROR_READ`. Seen on the owner's PC on 2026-12-08: the row appeared at
09:05:11 and the trim swapped the file at 09:05:15.

Read: `src-tauri/src/trim.rs`, `src-tauri/src/settle/`,
`docs/recording-pipeline.md`, `src/lib/review/player.svelte.ts`. After: R3-01.
Checked by: the gate, then the owner's PC.

- [x] The plan proposes how the window avoids reading a file the trim is about
      to replace, and says whether Chromium keeps serving old bytes for an
      unchanged asset address (unverified today).
- [x] A review opened before the trim lands never fails because of it, and ends
      up playing the trimmed file.
- [x] What decides is a pure function with tests.
- [x] The pull request lists what the owner should try: open a recording the
      moment it appears after a game.

## R3-04 The queue's pause, reported

"Pause all" is a flag in the queue's memory: false at every start, and reported
by no command. The Uploads view guesses it from the rows that wait
`pausedByUser`, so a paused queue with no such row reads "Pause all", and a
daemon restart forgets it. The status bar (R3-05) needs it.

Read: `src-tauri/src/cloud/queue/mod.rs`, `docs/cloud.md` ("Contract additions",
"What the window shows"). After: R0-03. Checked by: the gate.

- [x] The daemon reports whether the user paused uploads, in an existing
      command's answer, and an existing event carries a change. The plan says
      which and why.
- [x] "Pause all" survives a daemon restart: it is stored in `settings_kv`.
- [x] The Uploads view reads the reported flag, and `docs/cloud.md` says so.
- [x] The contract is regenerated, and the mock transport answers with the flag.

## R3-05 The status bar

A bar along the bottom of every view, from the owner's drafts of the window
(2026-12-11). They are not in this repository; the task prompt describes them.

Read: `node_modules/ninja-design/DESIGN.md`, `docs/cloud.md` ("What the window
shows"), `src/lib/components/shell/`, `src/lib/cloud/words.ts`. After: R3-04,
K1-28. Checked by: the gate.

- [x] On the left, what the recorder is doing, moved from the app bar. The app
      bar keeps the player's Riot ID.
- [x] In the middle, one line about uploads for each state the queue can be
      in: nothing to do, uploading, paused for a game, retrying, failed,
      storage full, not linked and paused by the user. It reads a row's wait
      before its state, with the Uploads view's words.
- [x] Pressing the line opens a short list of the queue, with Pause all or
      Resume all and a way to the Uploads view.
- [x] On the right, free disk space and, while linked, cloud storage used of
      the plan's quota.
- [x] A recorder that was never linked and has no upload rows shows no upload
      line. (The window cannot tell "never linked" from "unlinked", so the code
      reads it as: not linked and no upload rows.)
- [x] Each state is in the screenshot suite, and the layout tests cover a
      960 px window.

## R3-06 The cloud notifications

`docs/cloud.md` says the daemon raises one notification when the first upload
finishes, one for "storage is full" and one for "this PC was unlinked". Only the
last exists.

Read: `src-tauri/src/daemon/notify.rs`, `src-tauri/src/core/mod.rs`
(`NotifyKind`, `NotificationPrefs`), `src-tauri/src/cloud/queue/`,
`docs/cloud.md`. After: R0-03. Checked by: the gate, then Windows CI.

- [x] One notification when the first upload finishes, and none for later
      ones. The plan proposes what "first" counts from and where that is kept.
- [x] One "storage is full" notification when an upload is refused for quota,
      and not again until an upload has finished since.
- [x] When to raise each is decided by a pure function with tests, and each
      follows the notification settings.

## R3-07 The game's start, measured from a clock that runs

Found on the owner's PC: recording 68 has a loading screen of well over 4 s,
but its start was measured at 0.9 s and nothing was cut, so its markers and gold
curve sit early on kagerec.gg. Recordings 20, 21, 40, 41 and 46 look the same
(stored offsets of -853 to -921 ms); that is likely, not checked.

The likely cause, read from the code and not seen in a log: `gameTime` ticks once
while the game loads (0, about 0.1, then frozen). `AlignmentTracker::observe`
takes any rise as a running clock, so it fixes the first alignment at that tick,
and the sample taken before it is placed through the same alignment. Every
reader then takes the sample with the lowest game time:
`Db::sample_alignment_offset` (the trim, the gold curve, the dev portal),
`db::review::recording_offset_ms` (the review data and `games`) and
`measureGameStart` (the player). A tick at 1 s gives 0.9 s, which fits what is
stored. The samples from the third on are placed right, because the alignment is
measured again once the clock runs.

Read: `src-tauri/src/live_client/events.rs` (`AlignmentTracker`),
`src-tauri/src/state_machine/supervisor.rs` (`RecordingSession::ingest` and the
`resolve` functions), `src-tauri/src/db/markers_samples.rs`,
`src-tauri/src/db/review.rs` (`recording_offset_ms`), `src-tauri/src/trim.rs`,
`src-tauri/src/settle/run.rs` (`run_trim`), `src-tauri/src/match_summary.rs`
(`write_gold_series`), `src-tauri/src/cloud/review.rs`,
`src/lib/timeline/window.ts`, `docs/recording-pipeline.md` ("Timestamp
alignment"), `docs/cloud.md` ("Sending the review data"), `docs/frontend.md`
("The player clips both ends"). After: R5-02. Checked by: the gate, then the
owner's PC.

- [x] One pure function measures the start: the offset (video time minus game
      time) of the first three samples in a row whose offsets lie within 1 s of
      each other and whose game clock advances at about real speed from each to
      the next. The speed is checked step by step: a clock that creeps 0.1 s a
      poll keeps its offsets within 1 s and is not running. The plan proposes the
      tolerance and says it is not measured. A row that carries only gold is
      never one of the three, because it was placed through an earlier offset.
      No such run is "not measured", which is not zero.
- [x] The tracker proves its first alignment by the same rule, so everything seen
      before the run, the tick's own sample included, is placed through the
      measured start at finalize. After that it measures again on every advance,
      as now. If no run is ever seen, markers and samples are placed as they are
      today and none is dropped.
- [x] Every reader uses that value: the trim, the gold curve,
      `recording_offset_ms` in the review data and in `games`, the dev portal,
      and `measureGameStart`, which keeps its own copy of the rule tested on the
      same cases. Markers no longer decide the offset. Not measured means the
      trim cuts neither end, no gold curve is written, the offset is `null` and
      the player starts at 0.
- [x] The measured start is logged at info for each finished recording, or that
      it was not measured. "No loading screen" is said only when there was none;
      one too short to cut is said with its length.
- [x] Tests, in Rust from polls to the trim point, and in TypeScript from the
      rows: 0, 0.1, frozen 20 s, then running (about 19 s is cut); a tick 8 s in,
      then frozen; three creeping ticks, then frozen; frozen at exactly 0
      (unchanged); a reconnect at 600 (nothing cut, the offset still negative);
      fewer than three samples (nothing cut); wrongly placed gold rows among
      right samples.
- [x] The documents above say how the start is measured.
- [x] The pull request lists what the owner should try: a game with a long
      loading screen, its log line, and its first marker and the start of its gold
      curve in the player.

## R3-08 Recordings already stored with a wrong start

R3-07 measures new recordings right. A stored recording keeps its early rows and
its gold curve in the wrong place, and an uploaded one keeps them on kagerec.gg.
The samples from the running clock are right, so the start can be measured again
from the library, with no client and no video file read.

A change to an uploaded recording is sent again through
`Handle::review_changed`, but what is due lives in memory: a restart or a failed
call loses it, and the sync asks again only where the server's `review` is
`null`. A repair runs once, so what it owes has to be stored.

Read: `src-tauri/src/derive.rs`, `src-tauri/src/daemon/mod.rs` (the start-up
pass), `src-tauri/src/db/markers_samples.rs`, `src-tauri/src/db/review.rs`
(`fill_recording_offset`), `src-tauri/src/db/recordings.rs` (`apply_trim`),
`src-tauri/src/cloud/queue/mod.rs` ("Review data", "The skin"),
`src-tauri/src/cloud/review.rs`, `docs/cloud.md`, `docs/data-model.md`. After:
R3-07. Checked by: the gate, then the owner's PC.

- [x] Once, at the daemon's first start with this version, off the start-up path,
      each finished recording's start is measured with R3-07's function. Where
      it is measured, the samples and markers from before the run, and the
      gold-only rows, that sit more than 1 s from it are moved to it, never below
      0. Nothing else moves. No measured start means no change.
- [x] Rows are updated in place, because a note refers to a marker by id. The
      measuring and the writes are one transaction for each recording, so a trim
      cannot land between them. A stored `games.recording_offset_ms` of a repaired
      recording is written again; an empty one stays empty.
- [x] A second start changes nothing and does not read every sample again. The
      plan proposes how that is remembered.
- [x] Each repaired recording whose upload is `done` owes one
      `PUT /v1/vods/{id}/review`, stored in an appended migration and written in
      the repair's own transaction. It is cleared when the send is delivered, by a
      `404`, or by a `400`. A restart, a lost connection, a `5xx`, a `429` and an
      unlinked or different account keep it owed. The plan proposes the retry,
      which reuses the skin's schedule if it can. The queue's rules hold: never
      during a game, nor while paused.
- [x] The video is not touched: no trim is owed again, and nothing is uploaded
      again. A recording never linked makes no call.
- [x] The log has one line for each repaired recording with the old and the new
      start, and one with the total.
- [x] Tests prove: recording 68's shape is repaired and a right one is untouched,
      trimmed and reconnect recordings included; a note keeps its marker; the send
      survives a restart and a failed call and happens once; another account's row
      sends nothing.
- [x] `docs/cloud.md` and `docs/data-model.md` say so.
- [x] The pull request lists what the owner should try: the log lines at the first
      start, then recordings 68, 20, 21, 40, 41 and 46 on kagerec.gg.

## R3-09 A recovered recording's early rows

R3-07 places what was seen before the clock ran through the measured start, at
the finalize. A recording whose daemon was killed has no finalize: recovery
finishes its row and keeps the markers and samples as the polls wrote them, each
placed through what was known at its own poll. In the usual case those are the
two samples from the loading screen, stored at 0 s and 1 s into the video. In a
recording begun mid-game they are the first sample and any marker of the first
poll, stored at their game time. The measured start and the gold curve are right
all the same, because every reader measures from the run.

R3-08's repair moves exactly these rows, but it checks only the recordings
stored before it: a new row starts as checked. So a recording recovered from now
on is never repaired.

Read: `src-tauri/src/db/reconcile.rs` (`recover_unfinished`),
`src-tauri/src/db/recordings.rs` (`recover_recording`),
`src-tauri/src/db/start_repair.rs`, `src-tauri/src/daemon/mod.rs` (recovery,
then the start-up pass), `docs/data-model.md` (the start repair),
`docs/recording-pipeline.md` ("A recovered recording keeps the live
positions"). After: R3-08. Checked by: the gate.

- [x] `recover_recording` marks the row as due for the start check, in the
      transaction that finishes it. No migration, and no other write to the
      flag.
- [x] The start-up pass of the same start repairs it by R3-08's rule, unchanged:
      the same function, the same tolerance, rows updated in place. A recovered
      recording with no measured start is checked once and left.
- [x] Nothing else about recovery changes: the file repair, the remux, the settle
      states (a recovered recording is still not trimmed) and what it logs.
- [x] Tests, through recovery and the pass: rows at game 0 and 0.1 written at 0 s
      and 1 s, with the clock running from 20 s, end at the measured start; in a
      recording begun mid-game, a first sample and a marker written at their
      game time end at their place and not below 0; a recovered recording whose
      rows are right is untouched; a recording that finalizes is never due.
- [x] `docs/data-model.md` no longer lists a recovered recording among what the
      repair leaves, and `docs/recording-pipeline.md` says where a recovered
      recording's early rows end up.

---

# K2: the recorder's part of review

The planning repository's recorder tasks for its second phase that need nothing
new from `kage-api`. What each builds is what [`docs/cloud.md`](cloud.md) marks
*later*; the task moves that text out of *later* in the same change.

The rules of K1 still hold: a recorder that is never linked makes no call to
`kage-api` and behaves exactly as before.

## K2-07 Automatic upload

`docs/cloud.md` describes a trigger policy, off by default, and two filters.
Only the user's Upload action queues a recording today.

Read: `docs/cloud.md` ("What triggers an upload", "Settings", "Contract
additions", "What the window shows"), `src-tauri/src/cloud/queue/`,
`src-tauri/src/match_summary.rs`, `src-tauri/src/db/recordings.rs`. After: R3-06.
Checked by: the gate.

- [x] The policy (off, pinned only, ranked only, everything) and both filters
      are settings, stored in `settings_kv` under the keys `docs/cloud.md`
      names, and off by default.
- [x] Whether a settled recording is queued is decided by a pure function with
      a test for each policy and filter. The plan proposes where "ranked",
      "custom" and "Practice Tool" are read from, since the recordings table
      holds no queue id today, and what happens when that is known only after
      the recording settles.
- [x] Turning a policy on queues nothing recorded before it. The plan says so,
      or proposes otherwise.
- [x] Settings → Cloud sets the policy and the filters, through a new command;
      the contract is regenerated and the mock transport answers it.
- [x] Each new state is in the screenshot suite.

## K2-10 Retention sheds uploaded recordings first

`retention::select_for_deletion` removes the oldest unpinned recordings when the
size limit is passed. `docs/cloud.md` says it should shed the ones that already
exist in the cloud first.

Read: `src-tauri/src/retention.rs`, `docs/data-model.md` (retention),
`docs/cloud.md` ("Tables"). After: R3-06. Checked by: the gate.

- [x] Under the size limit, a recording whose upload is done is deleted before
      one that is not. The plan proposes the order within each group, and
      whether the age limit changes (the proposal here: it does not).
- [x] `select_for_deletion` stays pure: it is given which recordings are
      uploaded, and tests cover a mixed library, pins and both limits.
- [x] `docs/data-model.md` and `docs/cloud.md` say so.

## K2-09 Bandwidth cap and metered connections

Read: `docs/cloud.md` ("Settings", "The upload state machine"),
`src-tauri/src/cloud/transfer/`, `src-tauri/src/cloud/queue/`. After: K2-07.
Checked by: Windows CI, then the owner's PC.

- [x] A cap on the upload rate, none by default, holds across every part sent
      at once. The plan proposes how it is measured and tested.
- [x] On a connection Windows marks as metered, the queue pauses (the
      default) or carries on, as `cloud.metered` says, and resumes when the
      connection is no longer metered. The reason is shown on the row.
- [x] Settings → Cloud sets both, through the command K2-07 added; the
      contract is regenerated and the mock transport answers it.
- [x] The pull request lists what the owner should try: a cap on a real
      upload, and a Wi-Fi network marked metered.

## K2-08 Which audio is uploaded

`docs/cloud.md` ("Which audio is uploaded") says `cloud.audio` chooses between
the mix, the game stem alone and every track, and that a remux writes
`<stem>.upload.tmp`. Today the file is uploaded as recorded, with every track
it has.

Read: `docs/cloud.md` ("Which audio is uploaded", "Settings", "Tables",
"Contract additions"), `docs/capture.md` ("Audio tracks"),
`src-tauri/src/audio_tracks.rs`, `src-tauri/src/cloud/transfer/`,
`src-tauri/src/cloud/queue/`. After: K2-09. Checked by: Windows CI, then the
owner's PC.

- [x] `cloud.audio` is a setting (`mix`, `game`, `all`), stored in
      `settings_kv`, default `mix` (decided by the owner). It is a field of the
      policy `cloud_set_policy` already stores whole; the contract is
      regenerated and the mock transport answers it.
- [x] Which tracks a choice keeps is a pure function of the recording's
      `audio_tracks_json`, tested for each preset. `mix` keeps track 0, `game`
      keeps the game stem and puts it first, `all` changes nothing. The plan
      proposes what happens when a recording has no game stem (the plan says
      "falls back to asking"; this is not decided).
- [x] When the choice changes the file, the upload source is a copy written
      beside the recording as `<stem>.upload.tmp` through
      `lib.rs::ffmpeg_command`, stream copy only, and deleted once the upload is
      done or cancelled. No room for the copy keeps the row `queued` with the
      reason. When nothing changes, no copy is made.
- [x] The `video` and `audio` of the create request describe the uploaded
      file, not the recording. A recording is never modified.
- [x] Settings → Cloud shows the choice with a plain note beside it that the
      mix carries the microphone and any voice chat, and that game only keeps
      both on the PC. Each new state is in the screenshot suite.
- [x] `docs/cloud.md` drops "later" from `cloud.audio` and its section.
- [x] The pull request lists what the owner should try: one upload of each
      choice from a recording with a microphone track, and the uploaded file's
      tracks.

---

# K3: sharing, the recorder's part

The planning repository's recorder tasks for its sharing phase. A VOD in the
cloud has one address, `https://kagerec.gg/vod/<id>`, where `<id>` is the
`vodId` the server gave the upload, and its visibility (private, unlisted,
shared or public) decides who it opens for. The server no longer makes share
links: the old `/v/<token>` links only redirect to the VOD's address, and the
recorder never makes or shows one.

The rules of K1 still hold: a recorder that is never linked makes no call to
`kage-api` and behaves exactly as before.

## K3-09 A VOD's visibility and its address

Nothing in the window shows a VOD's visibility or its address today, and
`UploadEntry` carries no `vodId`. Sync reads `GET /v1/vods`, whose VODs carry
`visibility`, and keeps none of it.

Read: `docs/cloud.md` ("Tables", "Keeping the two libraries in step",
"Contract additions", "What the window shows", "Settings"),
`src-tauri/src/cloud/sync/`, `src-tauri/src/cloud/account/`,
`src/lib/components/library/`, `src/lib/components/uploads/`. After: K2-09.
Checked by: the gate, then the owner's PC.

- [x] Sync keeps each VOD's visibility as the last listing gave it. The plan
      proposes where (an appended migration or the queue's memory), and says
      what a visibility this build does not know reads as.
- [x] A row that is `done` with a `vodId` shows its visibility in the library
      and in the Uploads view's "Finished", in words the window owns. A row
      whose visibility has not been read yet says nothing about it.
- [x] "Copy link" in the library row's menu and on each "Finished" row copies
      the VOD's address, for every `done` row with a `vodId`, whatever its
      visibility: the owner can always open it, and the visibility shown may
      be up to one sync old. A toast says it was copied.
- [x] The address is worked out in one pure, tested function from the address
      the row was uploaded under: `https://api.<host>` gives
      `https://<host>/vod/<id>`, and any other address (the dev portal's fake
      server, a self-hosted server) gives none, so no "Copy link" is offered.
- [x] No share link is made, called or shown. The contract is regenerated, the
      mock transport and the dev portal's fake server answer with visibility,
      and `docs/cloud.md` says all of this, moving the window's part out of
      *later*.
- [x] Each new state is in the screenshot suite.
- [x] The pull request lists what the owner should try: copy a VOD's link,
      open it signed in and in a private window, change its visibility on the
      site and see the row follow after a sync.

---

# R4: polish from the first alpha builds

What the owner asked for after using `v0.1.0-alpha.12` on their PC
(2026-12-15). Window only: no command, event, table or setting changes unless a
box says so. Each task changes screenshots, so they run one at a time in this
order.

## R4-01 The review page after the first alpha

Three things on the review page. The advantage graph colours its area by the
map side we played (`ourSide`, `--tl-ours`), so a game on the Red side draws our
lead red, and it needs a legend ("Blue, your side · Red") to say which is which.
The owner's rule replaces that: our team is always blue and the enemy always
red, whichever side of the map we were on, so no legend is needed. The line of
facts under the heading repeats the duration the player already shows, and
prints the hour with a leading zero ("03:12 am"). And a marker or note pin
pressed with the mouse keeps focus, so the next arrow key makes Chromium match
`:focus-visible` on it and the focus ring is drawn round a marker nobody
tabbed to.

Read: `src/lib/components/review/Timeline.svelte`, `src/lib/timeline/graph.ts`,
`src/lib/timeline/markers.ts`, `src/lib/review/facts.ts`, `src/format.ts`,
`src/lib/review/hotkeys.ts`, `docs/frontend.md` (the review page's layout and
`--below-player`), `node_modules/ninja-design/DESIGN.md` ("Charts", "States").
After: none. Checked by: the gate.

- [x] The area above the baseline is `team-blue` and the area below is
      `team-red` whatever `our_team` says, and the markers follow the same
      rule: ours blue, a death red. `our_team` still decides whether a graph is
      drawn at all (the "Team side unknown" state is kept). The legend is gone.
- [x] The two figures in the heading (at the playhead, at the end) take
      `team-blue` above zero, `team-red` below and `text-2` at zero, for every
      metric. The sign stays, so colour is never the only signal.
- [x] The line of facts drops the duration, and the hour has no leading zero.
      The plan names every other place `formatDateTime` is shown.
- [x] A marker or note pin pressed with a pointer does not keep focus, so no
      ring is drawn when the arrow keys or Space are used next. Reached with
      Tab, it still shows the design system's ring, and Enter still seeks.
      Tests cover both.
- [x] The heading's height and `--below-player` are measured again without the
      legend, and `docs/frontend.md` and the component's header comment say
      what changed. The review images in the screenshot suite are rewritten.

## R4-02 The Kage account in the client card

The card under the Riot ID pill ends in "Recording settings →", which opens
Settings and says nothing the gear button does not. The Kage account, the one
uploads go to, is shown only in Settings → Cloud.

Read: `src/lib/components/shell/ClientStatus.svelte`, `src/lib/shell/client.ts`,
`src/lib/stores/uploads.svelte.ts`, `src/lib/stores/settingsSection.svelte.ts`,
`docs/cloud.md` ("What the window shows"). After: R4-01. Checked by: the gate.

- [x] "Recording settings" is removed from the card.
- [x] In its place, a row for the Kage account: while linked, the account's
      display name (or "Linked" when it has none) and a Manage link that opens
      Settings → Cloud; while not linked, a "Link to Kage" button that opens the
      same section. The wording is the window's, worked out in a pure, tested
      function beside the card's other words.
- [x] Nothing new is fetched for it: the row reads the cloud store as it
      stands. A recorder that is not linked makes no call to `kage-api`.
- [x] Each state (linked with a name, linked without, not linked) is in the
      screenshot suite with the card open, and `docs/cloud.md` names the row.

## R4-03 Settings, tidied

The older sections show what the code sees rather than what a person needs.
About repeats the client pill and the status bar with raw values ("phase
EndOfGame", "ClientRunning") and the last recording's full path with its
database id. Advanced has one row with the backend's internal name. Audio shows
its track list in a box drawn like a text field. Several hints run to two
paragraphs. And a select's open list (the microphone list, the close button)
is the operating system's native popup, whose highlighted row is light grey in
a dark window.

Read: `src/lib/components/settings/`, `src/lib/components/controls/Select.svelte`,
`src/lib/stores/about.svelte.ts`, `src/lib/stores/status.svelte.ts`,
`docs/windows-verification.md`, `docs/frontend.md`,
`node_modules/ninja-design/DESIGN.md` ("Select", "States"). After: R4-02.
Checked by: the gate.

- [x] About keeps the version, the update channel, updates and the notices
      line. The League Client, Game state and Last recording rows are removed,
      and anything that fed only them (the `about` store's lines, their poll)
      goes too. The plan lists what else reads them.
- [x] Advanced names the backend in words (for example "Windows capture,
      hardware encoder"), with the daemon's string kept selectable for a bug
      report. `docs/windows-verification.md` says what to look for instead.
- [x] Audio's tracks are plain text, not a box that looks like a field.
- [x] Every hint is one or two short sentences in the window's voice: the
      close button, the fill-in-match-data and retention hints, and the
      notification hints. No em dash stands in for punctuation. The plan
      lists each old and new string.
- [x] `Select` opts in to the customizable select (`appearance: base-select`
      on the select and `::picker(select)`), drawn from tokens: `surface` list,
      `raised` for the highlighted and the chosen option, `border-strong` edge,
      the ring on focus. A webview without it keeps the native list. One
      screenshot shows a select open.
- [x] Every settings image in the suite is rewritten, and `docs/frontend.md`
      matches.

## R4-04 Fewer settings sections

Nine sections, two of them (Appearance, Advanced) one row each, and Audio and
Capture both about what a recording holds.

Read: `src/lib/components/settings/`, `src/lib/stores/settingsSection.svelte.ts`,
`docs/frontend.md`, `docs/windows-verification.md`. After: R4-03, K2-08.
Checked by: the gate.

- [ ] Six sections, in this order: General (start on login, the close button,
      default sort), Recording (audio, video quality, the capture check, the
      backend), Notifications, Storage, Cloud, About. No setting is added,
      removed or reworded, and no stored key changes.
- [ ] Every way into a section by name (the client card, the status bar, the
      update dot, a toast) opens the section that now holds the row. The plan
      lists each.
- [ ] The section list and every settings image in the suite are rewritten,
      the layout tests cover a 960 px window, and `docs/frontend.md` and
      `docs/windows-verification.md` name the new sections.

## R4-05 The player's controls hide while it plays

The bar under the video (the scrub bar, play, volume, time, the gear and
fullscreen) is drawn the whole time, over the game's own HUD. The owner asked
for it to get out of the way while the video plays and the pointer is still,
as video players do, and to come back for a seek from the keyboard.

Read: `src/lib/components/review/PlayerControls.svelte`,
`src/lib/components/review/Review.svelte`, `src/lib/review/player.svelte.ts`,
`src/lib/review/hotkeys.ts`, `docs/frontend.md`. After: R4-01.
Checked by: the gate.

- [x] While the video plays, the controls and the pointer over the video hide
      after a short time with no pointer movement over the player. The plan
      proposes the delay.
- [x] They show again on pointer movement over the player and on every player
      hotkey (the arrows, the marker and death keys, play, mute), and stay
      shown for the same delay after it.
- [x] They never hide while paused, while scrubbing, while the speed and track
      menu is open, while the pointer is on the controls, or while focus is
      inside them, so a keyboard user can always reach them. Fullscreen
      follows the same rules.
- [x] Whether the controls show is a pure, tested function of those inputs and
      the time since the last activity; the component only feeds it.
      `docs/frontend.md` says so.

## R4-06 A game window that is not ready at the start

Two ranked games were not recorded on the owner's PC (Kage 0.1.0-alpha.23, AMD
Radeon RX 9070 XT, `AMDh264Encoder`, 2026-12-19). The worker found the game
window 2x2, sized the encoder from it, and the encoder refused every output type
(`SetOutputType`, `0xC00D36B4`); the supervisor logged the failure and never
tried again. The owner had the game minimised or alt-tabbed as it started.

Decided: the owner treats the refusal as AMD-specific, and the fix does not
depend on the vendor. A choice: the floor of 640x360 (the capture check's own
window) and the retry every 5 s. Unknown: why League's window is 2x2 without
being iconic, whether other encoders take 2x2, and League's smallest window.
No figure here is a measurement.

Read: `src-tauri/src/recorder/window.rs`,
`src-tauri/src/recorder/own/win/session.rs`,
`src-tauri/src/state_machine/supervisor.rs`, `docs/capture.md`.
Checked by: the gate (the retry decision, the supervisor, the protocol and the
window's wording), Windows CI (`session.rs`, `host.rs`, `own/win/mod.rs`,
`tests/capture_worker.rs`), the owner's PC.

- [x] A game window is ready to record only above a floor well above 2x2, which
      the capture check's 640x360 window passes; `docs/capture.md` says where
      the figure comes from.
- [x] A start that fails because the window is not ready (no window with a real
      size, below the floor, no first frame) is retried while the game is in
      progress, every 5 s, and stops at game end. Any other start failure stays
      final. The retry decision is a pure, tested function.
- [x] The window says once that it is waiting for the game window; a late start
      records from that point; a game that ends without its window ever being
      ready is said once as not recorded.
- [x] `docs/capture.md` and the stale comment on `start_recording` say how a
      start that is not ready is handled.

## R4-07 Frames dropped in a fight: counted, and more slots when they run out

One game on the owner's PC (RTX 4080, NVIDIA H.264 Encoder MFT, 2560x1440,
League capped at 240 fps on a 480 Hz monitor, no VSync, 2026-12-20) recorded at
about 50 fps instead of 60 in four stretches of 12 to 42 s: about 10 ticks in
60 repeated the tick before, and almost none outside them. The game felt
smooth. The worst tick was 0.53 f late and nothing was logged, so the session
thread did not stall and the window did not change. A second recorder (Ascent)
was running on the same GPU. Two causes are left, and nothing in the log tells
them apart: WGC delivered fewer frames, or frames came and were dropped because
the encoder held every slot (`session.rs` `take_frame`; `SLOTS` is a fixed 8,
and a drop there is not counted). The figures from the owner's file are a
frame-size estimate, not a measurement.

Decided: the recorder never injects into the game, so League's frame rate is
read from outside it, by WGC's own frames and their `SystemRelativeTime`. That
is a floor on the game's rate, and `docs/capture.md` says so. The owner chose a
slot pool that grows only when it runs out, so a machine that never drops a
frame for want of a slot keeps today's 8, and the growth is capped by the
adapter's video memory so a budget card is not squeezed. Proposed by the plan:
the step, the cap and the logging threshold. Unknown: how much a new slot costs
to create mid-game, which the plan says how it will find out.

Read: `src-tauri/src/recorder/own/win/session.rs`, `win/capture.rs`,
`win/convert.rs`, `win/output.rs`, `win/h264.rs`, `win/device.rs`,
`own/stats.rs`, `own/mft.rs`, `docs/capture.md`, `docs/measurement.md`.
Checked by: the gate (the counters, the growth decision, the wording), Windows
CI (`session.rs`, `capture.rs`, `convert.rs`), the owner's PC.

- [x] The session counts, per window of 10 s: frames WGC delivered (including
      ones `newest_frame` discards), the longest gap between their
      `SystemRelativeTime`s, frames placed, frames dropped because no slot was
      free, frames the fitter skipped, ticks written and ticks repeated, the
      most slots busy at once, and the deepest encoder queue. The counting is
      plain data in a pure module, unit-tested on any host.
- [x] While a window has repeated ticks above the background, the worker logs
      one line for it, and one when a run of them ends; a recording with none
      logs nothing new.
- [x] A recording starts with 8 slots. A frame dropped because no slot was free
      grows the pool, the slot textures and the encoder's per-slot frames
      together, up to a cap worked out from the adapter's dedicated video
      memory and the frame size. The pool never shrinks during a recording and
      starts at 8 again for the next. The growth and the cap are a pure, tested
      decision, and each growth is logged with the new size.
- [x] The stop line adds the totals: frames delivered, frames dropped for want
      of a slot, frames skipped, and the largest the pool grew to.
- [x] `docs/capture.md` and `docs/measurement.md` say what each figure means,
      that the delivered rate is a floor on the game's own rate, how to tell
      "the game sent fewer" from "the recorder dropped them" in the log, and
      how the pool grows and where it stops.
- [x] The owner has tried the checks in the pull request on their PC.

## R4-09 The review page shares the web app's parts

The web app draws its player with `kage-ui`; the recorder drew the same things
with a copy of its own, and the two had started to differ.

Read: `src/lib/components/review/`, `src/lib/timeline/`, `docs/frontend.md`,
`kage-ui`'s README. After: R3-07, and `kage-ui` v0.4.0. Checked by: the gate.

- [x] The timeline, the marker rules, the clusters and the window arithmetic are
      `kage-ui`'s, installed by tag, and the recorder's copies are deleted.
      Timed notes stay the recorder's.
- [x] The rail has a Scoreboard tab with all ten players. Gold and damage are
      read from the match history the recorder already keeps, and older
      recordings gain them at the next start.
- [x] The rail ends level with the timeline card at every window size, and its
      tabs are Scoreboard, Review, Events, opening on the scoreboard when there
      is one.
- [x] The bar over the video has a dot for each event, and `?` lists the keys.
- [x] The review images are rewritten, and `docs/frontend.md` and
      `docs/data-model.md` match.

## R4-10 What the visual review found

The window was looked over at 960 x 640, its smallest size (2026-12-24, `main`
46318b4). Measured in Chromium with the bundled fonts:

- When a video will not play, the seek bar runs through the technical line under
  the message. The box is 282 px tall and the text ends 226 px down it, where
  the controls start at 189 px; a long path wraps and goes further under them.
  With a short path the two do not meet from 1280 x 720 up.
- The Objectives page has a 24 px heading and a Back button where Library,
  Uploads and Settings have a 32 px heading and none, and two labels in tracked
  capitals, which `DESIGN.md` rules out ("Labels").
- With a library of ranked, draft and ARAM games the library's filters need
  95 px more than a 960 px window has, so the sort menu wraps to a row of its
  own up to a width between 1050 and 1100 px. Narrowing the search box alone
  leaves it 81 px, too little for its own placeholder.
- When one upload gave up and another is too large for the plan, the status bar
  is rightly red but names whichever was queued first, so it can give the amber
  row's reason under a red count.

Read: `node_modules/ninja-design/DESIGN.md`,
`src/lib/components/review/Review.svelte`, `src/lib/review/idle.ts`,
`src/lib/review/playback.ts`, `src/lib/components/objectives/Objectives.svelte`,
`src/lib/components/library/Toolbar.svelte`, `src/lib/cloud/line.ts`,
`docs/frontend.md`. After: R4-09. Checked by: the gate.

- [x] While the player shows a video error its controls are not drawn and Tab
      does not reach them, whatever else would keep them up. They come back
      when a recording that plays is opened. This is an input to the pure
      function in `idle.ts`, with tests.
- [x] Each message in `videoErrorReport` is shorter and still says what failed,
      the likely cause and the fix. The plan proposes the words. At 960 x 640
      the message and a technical line with a long path can be read from the
      first line to the last, by scrolling if they must, and a layout test
      proves it.
- [x] The Objectives page has the heading of Uploads and Settings and no Back
      button, and its two labels are section headings in sentence case.
- [x] The library's filters are one row at 960 px with ranked, draft and ARAM
      games in the library, and the search box shows its whole placeholder. The
      plan proposes which control gives way below the width where they fit. A
      control that becomes an icon keeps its name for a screen reader and a
      tooltip. A layout test covers 960 to 1150 px.
- [x] When any upload gave up, the status bar names the first that did. Which
      rows it counts and its colours do not change.
- [x] The key line under the player draws its two arrows as the key help does,
      because the bundled fonts have no arrows.
- [x] The screenshot suite has the video error at 960 x 640, and
      `docs/frontend.md` says what changed.

## R4-11 The markers in a lane of their own (`kage-ui` v0.5.0)

`kage-ui` v0.5.0 draws the event markers in a 24 px lane above the graph, with a
cluster's count beside its icon, so they no longer hide the curve. The track
has to be 24 px taller to keep the graph's height, and this window sets the
track's height itself. Measured in Chromium with the layout gate's page (`main`
223aa84):

- With only the version moved, every existing test passes, but the graph is
  36 px tall instead of 60 in a small window, and the note pins, along the
  track's top edge, lie over the markers and take their clicks.
- With the track 24 px taller, 960 x 640 is the one size of the gate's 99 that
  fails. The player's column narrows to 459 px, the metric buttons no longer
  fit beside the figures and wrap to a second line, and that line takes 44 px
  more from the player, which ends at 380 px wide, under its 28rem floor.
- The same wrap is on `main` today when a one-line "Recorded without …" warning
  is above the player: at 960 x 640 the player is then 373 px wide. No test has
  that warning.

Decided by the owner (2026-12-25): in a window under 672 px tall the line of keys under
the player is not drawn, which gives the lane its 24 px. `?` still lists every
key.

Read: `src/lib/components/review/Timeline.svelte`,
`src/lib/components/review/layout.css`,
`src/lib/components/review/Review.layout.test.ts`, `docs/frontend.md`,
`node_modules/ninja-design/DESIGN.md`, and in `kage-ui` the comment at the top
of `Timeline.svelte`. After: R4-10. Checked by: the gate, and the layout gate
(`npm run test:layout`), which `just check` does not run.

- [x] `kage-ui` is v0.5.0 in `package.json`, `package-lock.json` and
      `THIRD_PARTY_NOTICES.txt`, and no other package moves.
- [x] The note pins are below the marker lane, along the graph's top edge. A
      layout test has a note and a marker at the same moment, and a real click
      on each reaches its own button.
- [x] The track is 7rem at its smallest and still grows by up to 5.5rem, so the
      graph is never shorter than it was. `--below-player`, `--player-chrome`
      and the layout test's tallest track follow, measured and not only added
      up. A layout test holds the graph to at least 60 px at every size.
- [x] Under 672 px of window height the key line is not drawn and leaves no gap,
      and at 960 x 640 the player is as wide as before, 501 px. From 672 px up
      the line is there. The layout gate covers both sides of that height.
- [x] The metric buttons stay on the figures' line at 960 x 640, with and
      without a one-line "Recorded without …" warning, and a layout test covers
      the page with it. The plan proposes how; 0.25rem of padding in a column
      under 30rem was enough when tried. With the warning the player is no
      narrower than it is on `main`.
- [x] The review images are rewritten, and `docs/frontend.md` and the comments
      in `layout.css` give the new sizes.

## R4-12 `kage-ui` v0.7.0, and the player's features marked

`kage-ui` v0.6.0 draws the metric picker as a `Select` when the metrics do not
fit one row, v0.7.0 wraps long tooltips, and v0.7.0 names 17 features of the
player page for each app to mark, so that a feature one app gains is a question
the other must answer. Measured on R4-11's branch (d664943) with v0.7.0 in place:

- The version needs no other change: the unit, layout and screenshot suites and
  both type checks pass as they are.
- The `Select` never appears in the app. It is drawn when the six buttons at the
  package's own size, 370 px, do not fit the card's heading, and the narrowest
  heading in the layout gate's sizes is 418 px. It can appear only in the
  stacked layout under 900 px, which no app window reaches.
- R4-11's narrow-column rules in `layout.css` are still needed. The package
  compares the buttons with the whole heading and not with the room beside the
  figures, and with the rules taken out the buttons wrap again and the player at
  960 x 640 is 423 px wide.

Decided by the owner (2026-12-25): `loading-sign` is
`{ off: "the file is local" }`, a sign left out on purpose, and not
`"not built"`; and the bar on the player's own scoreboard row is `text-2`, as
`DESIGN.md` says ("States", "The viewer's own row"). It has been `accent` since
R4-09.

Read: `kage-ui`'s `README.md` ("Mark the player's features") and
`src/lib/features.ts`, `src/lib/components/review/`, `docs/frontend.md`,
`node_modules/ninja-design/DESIGN.md` ("States"). After: R4-11. Checked by: the
gate, and the layout gate (`npm run test:layout`), which `just check` does not
run.

- [x] `kage-ui` is v0.7.0 in `package.json`, `package-lock.json` and
      `THIRD_PARTY_NOTICES.txt`, and no other package moves.
- [x] `src/lib/player-features.ts` marks every feature in one object literal
      ending in `satisfies PlayerFeatureMarks`, with nothing spread into it.
      `volume-memory` and `link-to-moment` are `"not built"`, `loading-sign` is
      off with its reason, and the other fourteen are `"on"`. With one mark
      taken out, `npm run typecheck` and `npm run check:svelte` both fail.
- [x] The layout test fails if the metric picker is a `Select` at any size the
      app's window can have. The narrow-column rules in `layout.css` stay.
- [x] The bar on the player's own scoreboard row is `text-2`, with a unit test.
      The review images that show it are rewritten: the comparison lets a bar
      this thin through, so it passes with the old ones.
- [x] `docs/frontend.md` says what `player-features.ts` is, that nothing reads
      it at run time, and that a new feature on the page changes its mark.

## R4-13 A recording opens showing Pause while its video is paused

Leaving the review while a recording is playing and opening any recording
leaves the play button showing Pause at `0:00` while the video is paused, and
hides the controls after the idle delay. `Player.reset()` calls `pause()` and
then removes `src` and calls `load()` at once, which drops the queued `pause`
event so `onPause` never runs, and `Player.load()` leaves `paused`,
`pausedByHide`, the rAF loop and `playhead` as they were; confirmed in
Chromium 159, not tried in WebView2. Also carries the screenshot config fix
that pins `__APP_VERSION__` to `"0.1.0"` so a `package.json` bump no longer
changes every image.

Read: `src/lib/review/player.svelte.ts`, `src/test-setup.ts`, `docs/frontend.md`,
`vitest.screenshots.config.ts`. After: R4-12. Checked by: the gate, then the
owner's PC.

- [x] `src/test-setup.ts` flips `paused` at once on `pause()` and queues the
      `pause` event in a microtask, and drops any queued `pause` without firing
      one on `load()` or `src` assignment; `src/test-setup.test.ts` pins that
      contract.
- [x] `Player.reset()` assigns `paused = true` and `pausedByHide = false`, and
      `Player.load()` stops the loop and assigns `paused = true`,
      `pausedByHide = false` and `playhead = 0` before calling `active()`.
- [x] Unit tests in `player.svelte.test.ts` and page tests in `Review.test.ts`
      cover the play button (for another recording and the same recording), the
      controls staying shown, the stopped loop and playhead, and forgetting a
      hidden-window pause.
- [x] `docs/frontend.md` documents the media shim's queued `pause` and that
      leaving or loading forgets `pausedByHide`.
- [x] `vitest.screenshots.config.ts` fixes `__APP_VERSION__` to `"0.1.0"`,
      `docs/frontend.md` notes it, and no image in `screenshots/` changed.

## R4-15 A recording pauses while the window is minimised

R0-10's first Windows run (WebView2 158) showed that a minimised window's page
stays `visible`, hears no `visibilitychange`, and plays on. So the pause in
`Player.listen` never happens there, and `docs/frontend.md` ("Playback stops
while the window is hidden") describes something the app does not do. The status
poll's slower rate while hidden depends on the same signal.

WebView2 leaves this to its host, which has to set `IsVisible` on the
controller. wry 0.55.1 sets it only when a webview is shown or hidden, and
nothing here does either when the window is minimised.

Not known: whether the page is told when the close button hides the window
(`CloseAction::Hide`). It is the same signal, so it is covered here too.

Read: `src-tauri/src/lib.rs` (`create_main_window`, `on_window_event`),
`src-tauri/src/tray.rs` (`show_window` and the note on `comctl32.dll`),
`src/lib/review/player.svelte.ts` (`listen`), `src/lib/stores/status.svelte.ts`,
`scripts/player-webview2.mjs`, `scripts/player-report.mjs`. After: R0-10.
Checked by: Windows CI, then the owner's PC.

- [x] The page is hidden while the main window is minimised or hidden, and
      visible again when it is back, however it got there: the app's own
      buttons, the taskbar, a keyboard shortcut, or the tray's Open and
      Settings. Whether it should be visible is a pure function with tests.
- [x] `player.svelte.ts` does not change: a playing recording pauses when the
      window goes and resumes when it is back, and one the person had paused
      stays paused.
- [x] A window that comes back draws at the right size, and the player's keys
      work without a click.
- [x] The player check asserts what it only recorded: while minimised the page
      is hidden and the player, not the browser, stopped the video, and it
      resumes on restore. It asserts the same for a window hidden by the close
      button and brought back.
- [x] The player check moves the pointer off the window first and, when the
      controls do not hide while playing, prints whether the pointer or the focus
      is on them.
- [x] `docs/frontend.md` and `docs/ci-and-releases.md` say how the page learns
      that its window is away, and what the check asserts.
- [x] The pull request lists what the owner should try: a recording with sound,
      minimised and restored, from the app's button and from the taskbar, then
      Space.

## R4-16 Quit works when the recorder is not running

With the close button set to Quit, `quitEverything` asks the recorder to stop
before it ends the window. When no recorder is running, that call fails with
"not connected to the recorder", and the window stays open.

The other two close settings leave the process running with no window. That is
right while a recorder runs, because the tray icon is the recorder's. With no
recorder there is no tray icon either, so only Task Manager ends Kage. R0-12
made this easy to reach: a library that cannot be copied stops the recorder.

Read: `src/lib/stores/quit.svelte.ts`, `src-tauri/src/lib.rs` (`exit_ui` and the
close handler), `src-tauri/src/ui/client.rs`, `src-tauri/src/ui/link.rs`,
`src-tauri/src/daemon/spawn.rs`, `src-tauri/src/notify.rs`,
`scripts/smoke-ui.ps1`, `docs/daemon.md`. After: R0-12. Checked by: the gate,
Windows CI, then the owner's PC.

- [x] Quit ends the window's process when no recorder is running, and leaves no
      recorder behind that this window was starting.
- [x] Quit with a recorder that is still starting waits for it, then stops it the
      usual way. If the wait runs out, Kage says so and stays open. A recorder is
      never killed.
- [x] Quit with a recorder running is unchanged, including the question while a
      game is being recorded.
- [x] After a library problem, closing or hiding the window ends the process.
      A process that already has no window ends when it meets one.
- [x] A process with no window still starts the recorder again after a crash. It
      ends if the recorder it started fails too.
- [x] "Kage is still running" is shown, and marked as shown, only while a recorder
      is connected.
- [x] What to do is decided by pure functions with tests. Tests cover a Quit that
      arrives while a recorder is being started.
- [x] `scripts/smoke-ui.ps1` shows on Windows that the process ends, and no
      recorder is left, in both cases: Quit with no recorder, and a closed window
      after a library problem.
- [x] `docs/daemon.md`, `docs/frontend.md`, `docs/ci-and-releases.md` and the
      restore steps in `docs/data-model.md` say what now happens.
- [x] The pull request lists what the owner should try, for each of the three close
      settings.

---

# R5: what `kage-api` asks of the recorder

Calls `kage-api` added for the recorder after K3, which the planning
repository's task list does not name. A task may be built before its
`kage-api` task merges, against the contract written here; the pull request is
checked against `kage-api`'s `openapi.json` once it has. No release that makes
the call ships before that `kage-api` is deployed: until then the route answers
`404` or `405`.

The rules of K1 still hold: a recorder that is never linked makes no call to
`kage-api` and behaves exactly as before.

## R5-01 The champion skin, sent for the VOD's cover

`kage-api` renders a cover for each verified VOD from Match-v5, which has no
skin, so every cover shows the champion's base splash. The owner decided the
recorder sends the skin, and `kage-api` (its task C-09) re-renders the cover
when it arrives: `PUT /v1/vods/{vodId}/skin` with `{"skinId": <0 to 999> |
null}`, the device token, `204`; `404` for a VOD that is not this account's or
no longer exists, `400` for a bad body. Sending the same value twice is
harmless, and it is accepted while the VOD exists, during or after its upload.
`kage-api`'s `openapi.json` is the contract; where it differs from this text,
it is right.

Found on `main` (03163c6): nothing reads `skinID` today, and no column holds a
skin. The poll reads `allgamedata`, whose `allPlayers[]` carry `skinID`;
`activePlayer` carries none. The owner's captured game
(`fixtures/live-client/captured-allgamedata.json`) shows it is the skin
**number** within the champion (Data Dragon's `skins[].num`), not Riot's full
skin id: all ten values match Data Dragon's numbers and names. A chroma reports
its own number (`Nasus` `23`, "Battlecast Nasus (Pearl)"), and Data Dragon has
no splash for a chroma's number, so the server shows the base splash for one.
Every recording since the archive (#349) keeps its last `allgamedata` poll in
`game_documents` (`kind = 'live'`), so a skin can be read for old recordings
too.

Read: `src-tauri/src/live_client/events.rs` (`find_us`, `candidate_names`,
`LiveSummary`), `src-tauri/src/db/documents.rs` (the platform pass),
`src-tauri/src/derive.rs`, `src-tauri/src/db/recordings.rs`,
`src-tauri/src/cloud/review.rs`, `src-tauri/src/cloud/plan.rs`,
`src-tauri/src/cloud/queue/`, `docs/cloud.md` ("Tables", "Routes", "The rules
`plan::next` encodes", "Sending the review data", "Testing without a server"),
`docs/data-model.md`. After: K3-09. Checked by:
the gate, then the owner's PC once `kage-api` with C-09 is deployed.

- [x] The recording player's skin number is read from an `allgamedata`
      snapshot by one pure function, matched on the Riot ID (`riotId`,
      `riotIdGameName`) and never on `summonerName` alone, which is the
      champion's name for the other nine players and the same for all ten in
      One for All. A missing, non-integer or negative `skinID` is no skin; a
      value of 1000 or more is read as a full skin id and becomes its number
      (`% 1000`). Tested from the captured fixture, and from a snapshot where
      another player has the same champion.
- [x] The skin is kept with the recording's other game facts in an appended
      migration, written as the polls read it (the last value seen; a poll
      that cannot read it never clears it), so it survives a restart and a
      delayed upload. A recording whose skin was never read has none, not 0.
- [x] A recording with no skin and an archived `live` document gets one from
      that document, once, by the same pure function, the way the platform
      pass fills `platform`.
- [x] Once a row has a usable `vodId`, while it is uploading or after it is
      `done`, the skin is sent with one `PUT`, and which `vodId` it was sent
      for is remembered, so a new `vodId` (an expired attempt, a requeue) sends
      it again and a restart does not. No skin, no call, and never for a custom
      game, read the way K2-07's automatic upload reads one (`recordings.queue`
      0 or the client's custom flag). The call keeps the
      queue's rules in a slot of its own, like the review data, and never
      holds, fails or changes the state of the upload. A network error or a
      `5xx` is tried again on the queue's backoff and a `429` waits its
      `retryAfter`; a `401`, a `426` or a changed address keeps it due; a
      `404` stops it for that `vodId` and is remembered; a `400` is logged and
      not sent again. The plan proposes where the "sent for" is kept.
- [x] VODs uploaded before this task are covered by the same rule: each row
      with a `vodId` and a skin, and nothing remembered for that `vodId`, is
      sent once. No sweep for any other field.
- [x] The transfer fakes and the dev portal's fake server answer the route.
      Tests prove: sent once per `vodId` with the stored value; tried again
      after a network error and a `5xx`; given up on a `404` with the upload
      still `done`; no skin means no `PUT`; old rows are sent only when they
      hold a skin not yet sent for their `vodId`.
- [x] `docs/cloud.md` (the route, the table, the rules row, what is sent) and
      `docs/data-model.md` say so. No command, event or setting changes, and
      the window is unchanged.
- [x] The pull request lists what the owner should try once `kage-api` with
      C-09 is deployed: a game with a skin and one with a chroma, the log line
      for each send, and each VOD's cover on kagerec.gg.

## R5-02 Uploads remembered across a change of account

Found on the owner's PC (2026-12-21, 0.1.0-alpha.32, `main` 3557fc7, `kage-api`
v0.11.0): the PC was unlinked, linked to another server, then linked back. The
first sync on the other server removed all 20 `done` rows, because
`cloud::sync::reconcile` removes a `done` row whose `clientVodId` a listing
lacks and a row does not record which account it was uploaded to ("A different
account" in `docs/cloud.md` says so). Nothing brings a removed row back: the
"ready, no local row" case does nothing, and `upload_enqueue` is given a new
`Uuid::new_v4()` (`cloud/queue/mod.rs`, `enqueue_as`), so queuing the recording
again made a second VOD on the owner's account. Two cloud deletes made while
linked to the other server went there and got `404`.

From `kage-api` v0.11.0 (`routes/uploads.py`, `openapi.json`): a create whose
`clientVodId` belongs to one of the user's `uploading` or `ready` VODs answers
`200` with that VOD and upload, and `400 VALIDATION` ("clientVodId: already used
for a file of a different size.") when `sizeBytes` differs. `GET /v1/me` and the
link answer both carry `user.id`. Each listed VOD carries `recordedAt`, which the
recorder sends as the recording's `started_at`, and `game.platformId` and
`game.gameId`.

Read: `src-tauri/src/cloud/sync/`, `src-tauri/src/cloud/queue/mod.rs`
(`enqueue_as`, `list`, the sync and delete paths), `src-tauri/src/cloud/transfer/mod.rs`
(the create's `ready` answer), `src-tauri/src/cloud/account/mod.rs` (`MeWire`,
`delete_vod`), `src-tauri/src/db/cloud.rs`, `src-tauri/src/db/retention.rs`,
`docs/cloud.md` ("Tables", "Keeping the two libraries in step", "The
commands"), `docs/data-model.md`. After: R5-01. Checked by: the gate, then the
owner's PC.

- [x] Each recording has one `clientVodId`, minted the first time it is queued
      and kept after its upload row is removed, in an appended migration that
      copies the id of every existing row. Queuing a recording again sends
      that id. The plan proposes where it is kept.
- [x] A create answered `ready` stores the `vodId` it carries, so the row can be
      cloud-deleted and sent its review data and skin. A `400` for a different
      size leaves the row `failed` with the server's text and mints no id.
- [x] A row records the account it was uploaded to: the stored link's address
      and `user.id` from a `/v1/me` answer read under the same link. It is set
      when the row becomes `done` if the queue holds that answer, and otherwise
      by the first sync whose listing has the row's VOD `ready`. A row from
      before this task has none until a sync claims it this way.
- [x] Sync removes a `done` row only when the listing is from the account the
      row records; a row with no account is never removed. A row of another
      account gets no review data, skin, visibility change or cloud delete
      (refused with no request); a row with no account waits for its claim
      before any of these. `upload_list` reports a row of another account as
      not uploaded and with no `vodUrl`, and queuing it starts it again on the
      linked account under the same `clientVodId`.
- [x] Sync adopts: a `ready` VOD whose `clientVodId` is a recording's, with no
      upload row (or a `cancelled` one), marks that recording `done` for the
      listing's account with the listed `vodId`. The plan proposes whether a
      `ready` VOD whose `clientVodId` is no recording's is adopted by a
      recording with no row whose `started_at` equals its `recordedAt` (and
      whose platform and game id agree where both are known), and what an
      ambiguous match does.
      A sync also marks a recording uploaded when the linked account already
      lists its copy: adoption by the recording's own `clientVodId` takes a
      recording whose row is `done` for another account, or `failed` with no
      `upload_id`, and never one matched by time.
- [x] Tests prove: link A, upload, link B (an empty listing), sync, link A
      again, sync: no row lost, no create sent, the badge back. Queuing a
      recording that is already `ready` on the server sends one create, gets
      `200`, sends no parts and stores the `vodId`. A cloud delete of a row of
      another account sends nothing. Adoption, and a row with no account kept
      through a sync of another account. The existing test that proves the old
      removal is changed, not deleted.
- [x] `docs/cloud.md` ("Tables", the sync table and "A different account", the
      delete command) and `docs/data-model.md` say so. Retention is unchanged.
- [x] The pull request lists what the owner should try: unlink, link to
      another account or server, sync, link back, sync; every recording keeps
      its badge, and none is uploaded twice.

---

# K4: the recorder's part of linking by code

## K4-02 Link this PC with a code

Settings → Cloud asks for a pasted device token and says to make one on
kagerec.gg under Account → Devices. That page has never made tokens. `kage-api`
now has the flow that replaces it, on the server and on the web (in v0.12.0),
and the account page already tells people to choose "Link this PC" here. The
recorder's half is missing: `docs/cloud.md` lists the two routes and
`cloud_link_start` and `cloud_link_cancel` as *later*.

Read: `docs/cloud.md` ("Routes", "Contract additions", the error codes),
`src-tauri/src/cloud/account/`, `src-tauri/src/core/cloud.rs`,
`src-tauri/src/dev/fake_server/`, `src/lib/components/settings/Cloud.svelte`,
`src/lib/stores/uploads.svelte.ts`. After: R5-02. Checked by: the gate, then the
owner's PC.

- [x] "Link this PC" asks the server for a code, shows it, and opens the address
      the server gave in the browser. The code stays on screen with
      kagerec.gg/link written out, for a browser that did not open or another
      device. An address that is not `https` is never opened, except a loopback
      one in the devtools build. The plan proposes whether the host is checked
      too.
- [x] The daemon asks for the token at the interval the server gave until it is
      approved, refused, expired or cancelled, so closing the window does not
      stop it. It obeys `retryAfter`, and a dropped connection does not end it
      before the code expires. One link attempt runs at a time.
- [x] What each answer to the poll means is a pure function with tests: not
      approved yet, approved, expired or unknown, refused because the account
      has too many devices, too many requests, and a recorder that is too old.
- [x] The token is stored as a pasted one is today, with the same checks. The
      token and the device code are never logged, stored in the database or sent
      to the window, and the tests that pin this cover both.
- [x] The window shows each state in plain words: waiting with the code, linked,
      expired with a way to ask again, refused, and offline. Cancel stops it.
      The sentence about Account → Devices goes.
- [x] The device name sent is this PC's name, cut to what the server takes, and
      the window says that it is sent.
- [x] A release build has no way to paste a token. The devtools build keeps
      `cloud_link_with_token`. The plan proposes how the generated contract
      stays the same in both.
- [x] The dev portal's fake server answers both routes, with a way to approve,
      refuse and expire a code. Tests cover a link from start to finish.
- [x] `docs/cloud.md` describes the two routes and commands as built, and the
      screenshot suite has the new states.
- [x] The pull request lists what the owner should try: unlink and link again,
      let a code expire, cancel one, close the window while it waits, and
      approve from a phone.
