# Release checklist

What a person has to do before an alpha build is promoted. Everything a test now covers is not here, and neither are the checks that belonged to the libobs era. The old document is in git at `7ccf53b`; [section-map.md](section-map.md) says where each old section went. Measured results are in [measurement.md](measurement.md#6-results), not here.

## Every alpha, before it is promoted

- [ ] Install it over the last alpha, with the League client open. The install finishes without an Abort/Retry/Ignore box.
- [ ] Run the app's capture check (Settings → Capture → Check capture), once with the hardware encoder and once with `KAGE_FORCE_SOFTWARE_ENCODER=1` in `kage-dev`. The verdict is "No problems" for the first, and "1 problem: the encoder fell back to software" for the second. Run it once with no microphone connected (the microphone line is Not there, not a problem), and once while a game records (it is refused).
- [ ] Record one real game.
- [ ] Confirm it reports no capture problem (no strip above the views, no "recorded without" line on the recording) and that it plays and scrubs in the review player.

When the capture check reports a problem, narrow it down from `src-tauri` on a Windows box with a GPU, speakers and a microphone: `cargo test hardware_encoder_writes_every_track -- --ignored`, `cargo test process_loopback_activates -- --ignored` and `cargo test endpoints_capture -- --ignored`. Each passes, and its `[own backend test]` lines say what ran. They are not part of the every-alpha list.

## The first build only

Kage installs to a new folder with a new uninstall key and update address, so it never installs over a release that had libobs. These are the checks from the old §10.1 that Kage can still show, and one more.

- [ ] **ffmpeg is found.** A recording made by the first build scrubs in the review player, and `daemon.log` has its remux line.
- [ ] **The backend row is read-only.** Settings → Advanced shows "Windows capture, hardware encoder" (or "Windows capture. The encoder is chosen when League opens." before the client has opened), with the daemon's line "own (…)" under it to copy for a bug report, and offers no choice.
- [ ] **Uninstall** leaves no install directory behind.
- [ ] **A fresh install** on a machine that never had the app records a game and scrubs.
- [ ] **One game with the software encoder forced.** Run the devtools build (`kage-dev`) with `KAGE_FORCE_SOFTWARE_ENCODER=1` and record a game. `daemon.log` has the forced-fallback warning, the recording's `diagnostics_json.backend` begins `own (software encoding:`, Settings → Advanced reads "Windows capture, software encoder" and shows the notice about extra CPU, and the file plays and scrubs.

## What was dropped from the old §10.1

The bundle compiles (both "The installer ships the app" steps passed on main at `f690811`), installing over a libobs release and the in-app update over one (it cannot happen), and a saved `capture_backend` row (R0-06 covers it).
