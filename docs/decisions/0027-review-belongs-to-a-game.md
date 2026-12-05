# 0027. A review belongs to a game, and notes are in game time

Status: accepted

Origin: the old design guide, §20, at the base commit; ninja-recorder#248, ninja-recorder#250, ninja-recorder#251, ninja-recorder#258.

## Context

A recording is deleted with its file (by `db::reconcile`, retention and the user's Delete), and a review has to outlive its VOD. It also has to exist for a spreadsheet row that was never recorded.

## Decision

A review hangs off a `games` row and not a `recordings` row. A timed note is stored in game time (`notes.ts_ms`) and the player maps it onto the video; `games.recording_offset_ms`, filled when a game is opened, keeps the one number that still places notes after a recording's markers and samples are gone. Events reuse `markers`. Note bodies are plain text with a `kind` tag, rendered through Svelte's interpolation. One key (`n`) opens an editor with a kind picker, defaulting to a neutral `note`.

## Consequences

- Storing video time would have been simpler to draw and wrong the moment a recording was deleted or re-imported.
- Some defaults are provisional: first clear time is entered by hand, and a block starts when a game begins over two hours after the previous one ended.
