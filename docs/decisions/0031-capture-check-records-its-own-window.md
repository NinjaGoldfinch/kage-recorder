# 0031. The capture check records a window of its own, in the capture worker, with no game

Status: accepted

Origin: R2-08 in docs/IMPLEMENTATION.md.

## Context

What no hosted runner can test (the hardware encoder, the audio sources) was checked by hand with three `#[ignore]`d tests before a release. The owner wants that to be one click, with no game running. Decision 0009 says the capture worker exists only while League runs, and the window never links capture.

## Decision

The capture check is a daemon command (`capture_check`). The capture worker opens a window of its own (`KageCaptureCheck`, never the game's class) and records it for ten seconds with the encoder, level and audio sources the settings would use for a game. The daemon holds the recorder for the whole check, so a game starting meanwhile waits and two checks cannot overlap. A pure `admit` refuses it while a game is starting or being recorded.

This records the exception to 0009's "With no League client there is no worker": a check the user starts brings a worker up for its length. Afterwards the daemon releases it if the supervisor's state is `Idle` and leaves it warm otherwise, the supervisor's own rule, so the next game does not pay the bring-up inside its start.

The file goes to this build's own temporary folder, outside the recordings folder, and is deleted on every path. The last report is kept in `settings_kv` (`captureCheck`), written by the daemon only.

## Consequences

For about fifteen seconds everything that takes the recorder waits (see capture.md). Worker protocol is 3. The check cannot prove a real game's window or that a game is recorded; that stays the release checklist's second step.

## Rejected alternatives

Opening the window in the UI process: it would have to link capture, which the window never does. Keeping a worker running always: 0009's reason stands.
