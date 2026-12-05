# 0016. Imported files get their duration from ffmpeg, not ffprobe

Status: accepted

Origin: the old design guide, §4.1, at the base commit; compare ninja-recorder#81.

## Context

Rows that `reconcile` imported have no session clock, so their length stayed unknown. `ffprobe` would answer in clean JSON, but CI stages one binary into the bundle, `ffmpeg.exe`, and ffprobe would roughly double the download to obtain one number.

## Decision

The probe runs `ffmpeg -hide_banner -i <file>` with no output, ignores the exit status and parses the `Duration:` line from stderr. The parse is a pure function (`probe::parse_duration_s`) over a thin spawn. Every failure returns `None` and a duration of zero is unknown too, so the column stays NULL, which is what it already said.

## Consequences

- It is prose-scraping, which the project otherwise avoids; the blast radius is a NULL, not a wrong number.
- The fixture is written from ffmpeg's documented format, not captured, so the tests pin the parser and not the wording.
- It costs one subprocess per imported file, on the import branch only. A first run over a large folder is startup latency; the fix then is to move the loop off the startup path.
