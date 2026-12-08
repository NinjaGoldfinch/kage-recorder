# 0029. A chosen microphone is found again, stood in for, or waited for

Status: accepted

Origin: the saved-microphone bug, 2026-12-08. Narrows one sentence of [0011](0011-failure-shown-absence-not.md).

## Context

[0011](0011-failure-shown-absence-not.md) says "a source that was not there is logged and nothing else". For a microphone the person chose by name that is not true to them: the saved endpoint id can be stale after a driver reinstall or a new USB port, and Windows still returns an endpoint for it in any state. The recorder opened it, got `AUDCLNT_E_DEVICE_INVALIDATED`, called the microphone "disconnected" and never tried again, while the same microphone worked in other apps.

## Decision

A chosen microphone is resolved the same way at every open, at the start of a recording and mid-game: the saved endpoint if it is active, the one active capture endpoint with the same container id, the one with the same friendly name, then Windows default as a stand-in, then waiting. The daemon saves the name and container id beside the id when the setting is stored. Finding it again by container or name is logged and not told, and is saved as the microphone. A stand-in is told once per recording, as a warning that asks for no report. A microphone that is waited for has its track in the file, silent until it joins, and the span it was silent is told. "Windows default" with no input device is still an absence.

This narrows the sentence in 0011 for a chosen microphone only. Discord not running, and a machine with no default microphone, are still logged and nothing else. 0011 keeps its text and its status.

## Consequences

- `own::mic::choose` is pure and holds the order. A container or name that two endpoints share is no match, and the computer's own shared container is never one.
- A recording whose chosen microphone never joined has a silent Mic track where it once had none.
- The name and container are driver text, stored in settings, `audio_tracks_json` and `diagnostics_json`, and only ever interpolated.
- See [capture.md](../capture.md#a-chosen-microphone).
