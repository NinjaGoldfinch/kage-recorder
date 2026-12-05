# 0018. A recording row exists before the recording finishes

Status: accepted

Origin: the old design guide, §4.3, at the base commit; ninja-recorder#200, ninja-recorder#307, ninja-recorder#311.

## Context

Markers and the match summary lived in the supervisor's memory until finalise, so a daemon killed mid-game left a playable file and lost them. A session starting mid-game also ingested the game's whole event list and attributed it to its own file.

## Decision

A row is written when recording starts, and markers, samples and the summary are written as polls produce them, only when a poll establishes something new. An in-progress recording is not a library entry: `finished_at` is NULL until a finalise or a recovery pass sets it, and `list_recordings` filters on it. The finalise matches by id, not by path, because the start path is a prediction. `recover_unfinished` runs at daemon startup only, when nothing is recording, and opens each file exclusively first so it never cuts a file a worker still holds.

## Consequences

- A write per marker, a few dozen across a game, and rows that exist for recordings that never finish, which recovery finishes.
- Markers are written twice, once as they arrive and once at finalise, because early ones resolve against a fallback alignment until the clock first advances.
- The game id rides along, so a recovered recording can use the exact-id patch path rather than a clock match.
