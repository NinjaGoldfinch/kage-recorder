# Decision records

A record is one decision: what was decided, why, and what it costs. It is short (under about 40 lines), appended and never renumbered. A decision that changes gets a new record, and the old record's status becomes "superseded by NNNN". The documents in [docs/](../README.md) describe the system as it is; the records say why it is that way.

These are Kage's own records, written from this repository's history. Issue numbers in a record's Origin are ninja-recorder's (`ninja-recorder#N`). Where the date of a decision is not known, the Origin names the issue and leaves the date out.

## Template

```markdown
# NNNN. The decision, stated as a sentence

Status: accepted | accepted; amended by NNNN | superseded by NNNN

Origin: the ninja-recorder issue (`ninja-recorder#N`), and the date only if it is known.

## Context

What forced a choice.

## Decision

What is done.

## Consequences

What it costs, and what it rules out.

## Rejected alternatives

Optional.
```

## Index

| Number | Title | Status | Old DEVELOPMENT.md section |
|---|---|---|---|
| [0001](0001-capture-without-injection.md) | Capture the game window with Windows.Graphics.Capture and never inject | accepted | §1, §1.1 |
| [0002](0002-tauri-and-a-lightweight-budget.md) | Build on Tauri and hold a lightweight budget | accepted | §1, §1.2 |
| [0003](0003-our-own-capture-backend.md) | Capture with our own backend, not libobs, OBS websocket, ffmpeg or Electron | accepted | §2.3, §16 |
| [0004](0004-h264-aac-fragmented-mp4.md) | Record H.264 and AAC in fragmented MP4 written by our own muxer | accepted | §2.2, §2.4, §2.5 |
| [0005](0005-visible-software-encoder-fallback.md) | The software encoder is a visible fallback, never a silent one | accepted | §2.4 |
| [0006](0006-windows-build-19041-floor.md) | Windows 10 build 19041 is the floor | accepted | §2.4 |
| [0007](0007-a-resize-scales.md) | A window resize scales the frame; it does not crop | accepted | §2.2 |
| [0008](0008-window-close-does-not-end-recording.md) | The game window closing does not end the recording | accepted | §2.2 |
| [0009](0009-capture-worker-only-while-league-runs.md) | Capture runs in a separate worker, only while League runs | accepted; amended by 0031 | §2.2, §12 |
| [0010](0010-media-foundation-delay-loaded.md) | Media Foundation is delay-loaded | accepted | §2.2 |
| [0011](0011-failure-shown-absence-not.md) | A capture failure is shown to the user; an absence is not | accepted | §2.6 |
| [0012](0012-end-of-game-block-and-account-key.md) | Read the end-of-game block before match history, and join by account key | accepted | §3.1 |
| [0013](0013-champion-names-from-the-client.md) | Champion names come from the League client | accepted | §3.1 |
| [0014](0014-rank-captured-lp-as-value.md) | A rank is captured, never recomputed, and LP is stored as a value | accepted | §3.1 |
| [0015](0015-markers-only-for-the-player.md) | Only events the player is named in become markers | accepted | §3.2 |
| [0016](0016-import-duration-from-ffmpeg.md) | Imported files get their duration from ffmpeg, not ffprobe | accepted | §4.1 |
| [0017](0017-backfill-matches-on-the-clock.md) | The backfill matches on the clock and refuses ties | accepted | §4.2 |
| [0018](0018-row-before-recording-finishes.md) | A recording row exists before the recording finishes | accepted | §4.3 |
| [0019](0019-gold-curve-is-riots-number.md) | The gold curve is Riot's number, not ours | accepted | §5.2 |
| [0020](0020-art-from-a-cdn-nothing-bundled.md) | Art comes from a CDN and is cached; nothing is bundled | accepted | §5.3 |
| [0021](0021-dead-ends-skipped-not-cut.md) | The review player skips dead ends; the file keeps them | accepted | §5.4 |
| [0022](0022-window-draws-its-title-bar.md) | The window draws its own title bar | accepted | §5.5 |
| [0023](0023-retention-on-by-default.md) | Retention is on by default | accepted | §6 |
| [0024](0024-one-binary-three-processes.md) | One binary, three processes; the daemon owns what outlives the window | accepted | §12 |
| [0025](0025-updates-notify-not-auto-install.md) | Updates notify; they never install by themselves | accepted | §14 |
| [0026](0026-alphas-are-prereleases.md) | Alphas are prereleases, and the channels are separate endpoints | accepted; amended by 0033 | §15 |
| [0027](0027-review-belongs-to-a-game.md) | A review belongs to a game, and notes are in game time | accepted | §20 |
| [0028](0028-keep-raw-league-documents.md) | Keep each game's raw League documents and re-derive from them | accepted | §21 |
| [0029](0029-chosen-microphone-found-stood-in-or-waited-for.md) | A chosen microphone is found again, stood in for, or waited for | accepted | the saved-microphone bug |
| [0030](0030-free-space-floor-follows-video-level.md) | The free-space floor is one hour of recording at the chosen level | accepted | §6 |
| [0031](0031-capture-check-records-its-own-window.md) | The capture check records a window of its own, in the capture worker, with no game | accepted | R2-08 |
| [0032](0032-status-bar.md) | The window has a status bar along the bottom of every view | accepted | R3-05 |
| [0033](0033-alpha-channel-names-the-newest-release.md) | The alpha channel's manifest names the newest release, stable or alpha | accepted | R0-08 |
| [0034](0034-failed-copy-stops-the-daemon.md) | A library that cannot be copied is not migrated, and the daemon does not start | accepted | R0-12 |
