# 0004. Record H.264 and AAC in fragmented MP4 written by our own muxer

Status: accepted

Origin: the old design guide, §2.2, §2.4 and §2.5, at the base commit; the writer is ninja-recorder#235 and the all-stems file ninja-recorder#239.

## Context

A recording must survive a crash, play in the review player's WebView2 `<video>` with no transcoding, and carry one audio track per source. Both of Media Foundation's MP4 sinks take one video and one audio stream, and every audio preset except Game has two to four tracks.

## Decision

Video is H.264 and audio is AAC, because WebView2 decodes them natively. The container is fragmented MP4: a `moof` and `mdat` per keyframe interval, so a killed process loses at most one GOP, with an `mfra` at the end. The file is written by `src-tauri/src/mp4/write.rs`, pure Rust, built and tested on Linux. `mp4::write::repair` finishes a killed file by cutting a torn last fragment and writing the `mfra`. A clean stop runs a stream-copy faststart remux, because whether WebView2 seeks a file with only an `mfra` has not been shown. Track 0 is always the combined mix.

## Consequences

- Kage writes the muxer and the repair, which is most of the work. No existing crate offered fragmented output with any number of audio tracks under a licence `deny.toml` allows (checked September 2026).
- Stem sidecar files merged by ffmpeg at stop were rejected: they make ffmpeg mandatory and leave a recording as a group of files until the merge has run.
- MKV would cost the player its native `<video>`.

## Rejected alternatives

Matroska remuxed to MP4 on stop; the sink writer for MP4 output.
