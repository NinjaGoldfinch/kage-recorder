# 0003. Capture with our own backend, not libobs, OBS websocket, ffmpeg or Electron

Status: accepted

Origin: the old design guide, §2.3 and §16, at the base commit; the gate ran on 2026-09-24 (ninja-recorder#7, ninja-recorder#8). The own backend became the default in ninja-recorder#243; libobs was deleted in ninja-recorder#51.

## Context

Frame pacing, loopback audio, audio and video sync, encoder integration and muxing are the hard parts of a recorder. libobs solved them but made the whole distributed binary GPL-2.0-only and carried a large runtime. The alternatives were weighed against the lightweight budget ([0002](0002-tauri-and-a-lightweight-budget.md)) and the no-injection rule ([0001](0001-capture-without-injection.md)).

## Decision

The recorder writes its own pipeline in `recorder/own/`: WGC frames, per-source WASAPI audio, the Media Foundation encoders driven directly and our own MP4 writer ([0004](0004-h264-aac-fragmented-mp4.md)). Its pure core is built and tested on every platform. The capture gate measured two things before it was built: per-application audio isolates the game from Discord, and WGC frames reach a fragmented MP4 with drift under a frame. Both passed; the figures are in [measurement.md](../measurement.md#6-results).

## Consequences

- Kage owns the sync and pacing bugs. They are decided at capture, per packet, in pure code with unit tests ([capture.md](../capture.md#the-clock)).
- Nothing in the tree links libobs. The licence consequences are in [licensing.md](../licensing.md).
- The backend sits behind the `Recorder` trait ([architecture.md](../architecture.md#the-recorder-trait-boundary)), so a different one can replace it.

## Rejected alternatives

- **obs-websocket to an installed OBS.** The user must install and configure OBS, and Kage is coupled to their scenes.
- **ffmpeg `ddagrab`.** No native WASAPI loopback, so desktop audio would need a virtual audio device.
- **Electron with obs-studio-node.** The most proven path, but about 400 MB installed against the budget.
- **Embedding libobs.** What the first releases did; replaced by this record.
