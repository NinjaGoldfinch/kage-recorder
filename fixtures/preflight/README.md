# Upload pre-flight fixtures

The files the recorder's shape check (`src-tauri/src/cloud/preflight.rs`) is
tested against, and the one table of expected results, `cases.json`, in a form
`kage-api`'s shape check tests can copy. The checks and their names are in
[docs/cloud.md](../../docs/cloud.md#the-shape-check-run-first-by-the-recorder).

None is a recording of a real game. Each is about 0.5 seconds, 45 to 120 KB,
with padded payloads so the bitrate is in range, and is made by test code in
`src-tauri/src/cloud/preflight/tests.rs`.

`cases.json` is an array of `{case, file, durationS, expect, video?, audio?}`:
`durationS` is the duration the recording declares, `expect` is `"pass"` (with
the `video` and `audio` the create request must carry) or `{"refused": check}`.
Two cases share `good.mp4` with a different `durationS`.

| File | Made how | Result |
|---|---|---|
| `good.mp4` | Built box by box in the layout `remux_faststart` gives: `moov` before `mdat`, not fragmented, one 1920×1080 `avc1` track and two `mp4a` tracks | pass |
| `fragmented.mp4` | The recorder's own `mp4::write::Writer`, as it leaves a file | `indexPosition` |
| `audio-none.mp4`, `audio-nine.mp4` | Built like `good.mp4` with 0 and 9 audio tracks | `audio` |
| `container-brand.mp4` | `good.mp4` with the `ftyp` brands rewritten to `qt  ` | `container` |
| `container-free-first.mp4` | `good.mp4` with a `free` box before `ftyp` | `container` |
| `index-after-mdat.mp4` | `good.mp4` with `moov` moved after `mdat` | `indexPosition` |
| `video-hvc1.mp4` | `good.mp4` with `avc1` renamed `hvc1` | `video` |
| `video-no-track.mp4` | `good.mp4` with the video track's handler changed to `text` | `video` |
| `audio-opus.mp4` | `good.mp4` with the second `mp4a` renamed `Opus` | `audio` |
| `duration-over-3-hours.mp4` | `good.mp4` with `mvhd`'s duration set to 11,000 s (declared 11,000 s) | `duration` |
| `frame-size-4096.mp4` | `good.mp4` with the `avc1` and `tkhd` width set to 4096 | `frameSize` |
| `bitrate-too-low.mp4` | `good.mp4` with `mvhd`'s duration set to 5 s (declared 5 s) | `averageBitrate` |
| `bitrate-too-high.mp4` | `good.mp4` with `mvhd`'s duration set to 0.01 s (declared 0.01 s) | `averageBitrate` |

`good.mp4` is not the output of ffmpeg's faststart remux, so no file here has
the boxes ffmpeg adds (`edts`, `udta`, `free`, `stco`/`co64`) or an `stsz` with a
default size (the reader's own tests cover that last one). Replacing it with a
real remux should keep the table passing. Nothing here needs ffmpeg
to make or check these files. The drift test
(`the_committed_files_are_what_the_generator_makes_now`) compares every file
byte for byte with what the generator makes, so a change to a layout fails
until the files are written again:

```sh
cd src-tauri
cargo test cloud::preflight::tests::write_the_fixtures -- --ignored
```
