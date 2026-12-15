# kage-recorder

The recorder of Kage: a Windows desktop application that records League of
Legends games, keeps a library of them, and lets a player review one. It never
injects into the game. A Tauri application: Rust in `src-tauri/`, Svelte 5 in
`src/`.

**Status:** Kage was seeded from [`ninja-recorder`](https://github.com/NinjaGoldfinch/ninja-recorder) at `d194b29`.
Releases are alphas, published by hand, and not code-signed yet (see
[Install](#install)). The work ahead is the task list in
[docs/IMPLEMENTATION.md](docs/IMPLEMENTATION.md).

## Install

Releases are at <https://github.com/NinjaGoldfinch/kage-recorder/releases> as
`Kage_<version>_x64-setup.exe`. Alphas are marked as prereleases; a stable
release is the one GitHub labels "Latest".

> **The installer is not code-signed yet.** Windows SmartScreen will show
> "Windows protected your PC" when you run it. Check the file came from the
> Releases page above, choose **More info**, then **Run anyway**. The release
> notes of each build say whether it is signed.

The installer works per user and puts Kage in
`%LOCALAPPDATA%\Kage`; its data, which is the library, the settings and the
logs, lives in `%APPDATA%\gg.kagerec`. It needs Windows 10 version 2004 or later.

## Where to start

| You are | Read |
|---|---|
| About to work on this repository | [CLAUDE.md](CLAUDE.md), then [docs/IMPLEMENTATION.md](docs/IMPLEMENTATION.md) |
| Wondering how it fits together | [docs/architecture.md](docs/architecture.md), then [docs/recording-pipeline.md](docs/recording-pipeline.md) |
| Looking for a particular document | [docs/README.md](docs/README.md) |

The documents under `docs/` describe the system as it is; [docs/README.md](docs/README.md) says which covers what, and [docs/history.md](docs/history.md) says where Kage came from.

## Development

You need Node 22, Rust through `rustup` 1.28 or newer (`src-tauri/rust-toolchain.toml`
pins the compiler) and [just](https://just.systems/man/en/packages.html) 1.38 or
newer. On Linux, Tauri 2's
[system packages](https://v2.tauri.app/start/prerequisites/) as well.

```sh
just setup
just dev      # the devtools build: the window, the daemon, the dev portal
```

Recording needs Windows 10 version 2004 or later. Anywhere else the daemon
records with a stub that copies a sample file, which is enough to work on the
library, the review page and the state machine.

`just check` is the gate a change has to pass; [CLAUDE.md](CLAUDE.md) explains it. Code behind
`cfg(target_os = "windows")` is compiled only by the Windows job in CI.

## License

**MIT.** See [LICENSE](LICENSE).

The project this was seeded from has its own releases under GPL-2.0-only,
because of a capture backend they embedded. That backend was removed there
before the seed, and the one function that had been derived from GPL code was rewritten from Microsoft's
documentation ([docs/licensing.md §2](docs/licensing.md#2-derived-code-audit-50)).
The author holds all of the copyright in what is left
([§1](docs/licensing.md#1-contributor-audit-49)) and publishes it here under
MIT. Every release of that project stays GPL-2.0-only.

ffmpeg ships beside the app as a separate LGPL program, with its own licence
texts ([docs/licensing.md §3](docs/licensing.md#3-ffmpeg-the-one-copyleft-component-that-stays-53)).
The licences and notices of the Rust crates and npm packages that ship are in
[THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt), which is generated, and CI
fails if it is stale.
