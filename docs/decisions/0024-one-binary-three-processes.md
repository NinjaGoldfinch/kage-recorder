# 0024. One binary, three processes; the daemon owns what outlives the window

Status: accepted

Origin: the old design guide, §12, at the base commit; ninja-recorder#136 and ninja-recorder#151 are two of the seams found missing after the move.

## Context

The app records unattended, so its resting state is running with no window. That is at odds with one process whose command surface exists only inside a webview.

## Decision

`kage --daemon` owns the supervisor, the database, the recorder and the tray, with no windows. `kage` with no arguments is the window, a client of the daemon over a local pipe, which can exit without stopping a recording. `kage --capture-worker` is the third mode ([0009](0009-capture-worker-only-while-league-runs.md)). One binary and not two, because CI bundles one artifact per entry and a second `[[bin]]` needs its own installer story. The logic lives in `core`, free functions over a plain `Ctx`, because Tauri v2 cannot invoke a registered command by name from Rust, and `core` never names a `tauri` type.

## Consequences

- The split buys crash isolation and an absent UI, not memory: a hidden WebView2 stays resident and two processes cost more while the window is open.
- Seams that `core` may not name (notifier, autostart, updater, quit) are `Option`s set by `daemon::start`. An unset seam refuses with a message and does not fail to compile, so a command can ship politely unavailable. A test that the daemon sets every seam a dispatched command can reach does not exist yet.
