# The one command a change has to pass: `just check`. Run `just setup` once first.
# `just --list` describes every recipe.
#
# Needs just 1.38 or newer: the `[working-directory]` attribute arrived in
# just 1.38.0.

# `cmd.exe`, so a Windows machine needs neither Git's `sh` nor a PowerShell
# execution policy that allows `npx.ps1`. just's documentation has marked
# `windows-shell` deprecated since 1.56.0 in favour of `[windows] set shell`.
# It is kept on purpose: the replacement only parses from 1.56.0 and would raise
# the minimum version, and `windows-shell` still works and prints no warning.
#
# For the same reason every recipe line is one plain command, with no `cd`,
# `&&`, `VAR=value` or double quotes, so it runs the same under `sh` and `cmd`.
set windows-shell := ["cmd.exe", "/d", "/c"]

# After `setup`, `just check` needs no network. It does not install what the
# machine must already have: Node 22, rustup 1.28 or newer, just itself, and on
# Linux Tauri 2's system packages and the system libraries Chromium needs.

# Install what the gate needs and the machine may not have
setup: npm-install playwright-chromium rust-toolchain rust-crates

# The npm packages, exactly as package-lock.json has them
[private]
npm-install:
    npm ci

# The browser the screenshot suite and the layout gate run in. It lands in
# Playwright's own cache, so nothing later fetches it. The system libraries it
# needs are the machine's, like Tauri's.

# The Chromium that Playwright drives
[private]
playwright-chromium:
    npx --no-install playwright install chromium

# It runs in `src-tauri` so rustup reads `rust-toolchain.toml` there; from the
# root, with no argument, it would act on the default toolchain and install
# nothing. The form with no toolchain argument needs rustup 1.28 or newer, and
# `--no-self-update` stops it updating rustup itself as a side effect.

# The pinned compiler, with its clippy and rustfmt components
[private]
[working-directory: 'src-tauri']
rust-toolchain:
    rustup toolchain install --no-self-update

# Every target, so both the Linux and the Windows-only dependencies are on disk.
# A filtered fetch would break the offline run on one of the two platforms.

# Download the crates
[private]
[working-directory: 'src-tauri']
rust-crates:
    cargo fetch --locked

# just runs the steps in this order and stops at the first that fails. Its error ("Recipe `clippy` failed on line N") names the step.
#
# Deliberately left out:
# - `cargo deny check` fetches the advisory database, so it needs the network.
#   CI runs it.
# - `scripts/smoke-daemon.ps1` and `scripts/smoke-ui.ps1` start the Windows
#   binary under Windows PowerShell.
# - `scripts/player-webview2.ps1` drives the Windows app's WebView2 window, and
#   needs a build of its own. CI runs it.
# - `scripts/measure.ps1` needs Windows PowerShell 5.1.
# - The layout gate, `npm run test:layout`, is not a step of `check`. It would
#   need no network now, because `just setup` downloads its Chromium. CI runs it.
# - `scripts/notices.mjs --check` needs cargo-about. It has its own CI job.

# The gate: every step, in order, stopping at the first failure
check: lint colours fmt typecheck typecheck-svelte test-frontend test-screenshots contract test-rust test-rust-devtools clippy clippy-devtools
    echo all gates passed

# The devtools build: the window, the daemon and the dev portal
dev:
    npm run tauri:dev

# `ci` reports what `npm run format` would change and fails instead of changing
# it. `--no-install` makes a missing package fail instead of being downloaded.

# Lint and format check (Biome)
lint:
    npx --no-install biome ci .

# Fails on a colour literal (a hex, rgb(), a named colour, a Tailwind palette
# class) in src/, outside the dev portal. Plain node, no install needed.

# No colour literal outside the tokens
colours:
    node scripts/colour-literals.mjs

# Reports what `cargo fmt` would change and fails; it writes nothing and needs no network
[working-directory: 'src-tauri']
fmt:
    cargo fmt --check

# `npm run`, not `npx tsc`: two packages here ship a `tsc` binary, and the
# script names the checker it means by path.

# Type-check the .ts files
typecheck:
    npm run typecheck

# Type-check the .svelte files, which `tsc` does not see
typecheck-svelte:
    npm run check:svelte

# Frontend tests (Vitest)
test-frontend:
    npx --no-install vitest run

# `--update=none`: a run that finds no reference image fails and writes nothing,
# instead of writing one that nobody has looked at and passing the next time.

# Compare every view with the images in `screenshots/`
[linux]
test-screenshots:
    npx --no-install vitest run --config vitest.screenshots.config.ts --update=none

# The comparison is skipped here: fonts differ between systems, so images made
# on Windows or macOS would never match the Linux ones. CI runs on Windows only,
# so it never compares them; only a Linux `just check` does.

# Compare every view with the images (skipped off Linux)
[windows]
test-screenshots:
    echo screenshots are compared on Linux only

# Skipped for the same reason as on Windows.

# Compare every view with the images (skipped off Linux)
[macos]
test-screenshots:
    echo screenshots are compared on Linux only

# Rewrites every image in `screenshots/`. Linux only; open each changed image
# before committing it.

# Rewrite the screenshots
screenshots:
    node scripts/screenshots.mjs

# Re-emits the TypeScript from the Rust declaration and fails if it differs from
# what is committed. `--locked` here and below makes a stale Cargo.lock fail
# instead of being rewritten, which keeps the gate offline.

# Contract drift
[working-directory: 'src-tauri']
contract:
    cargo run --locked --features contract-gen --bin gen-contract -- --check

# Rust tests
[working-directory: 'src-tauri']
test-rust:
    cargo test --locked

# The dev portal is behind an off-by-default feature that nothing else compiles.

# Rust tests with the devtools feature
[working-directory: 'src-tauri']
test-rust-devtools:
    cargo test --locked --features devtools

# No `--all-targets`, on purpose: a method only the tests call is dead code and
# must fail the build.

# Clippy, warnings as errors
[working-directory: 'src-tauri']
clippy:
    cargo clippy --locked --no-deps -- -D warnings

# `contract-gen` is in the feature list because the emitter is gated out of the
# default build, so this run is what keeps it under `-D warnings`.

# Clippy with the devtools and contract-gen features
[working-directory: 'src-tauri']
clippy-devtools:
    cargo clippy --locked --features devtools,contract-gen --no-deps -- -D warnings
