# 0017. The backfill matches on the clock and refuses ties

Status: accepted

Origin: the old design guide, §4.2, at the base commit; ninja-recorder#49, ninja-recorder#56.

## Context

Columns added later are filled only for recordings made after they shipped, so most of a real library has NULLs. Those rows have no game id to ask about.

## Decision

`backfill::match_recording` compares the recording's window with each game's and accepts a game that overlaps at least half of the shorter one. Half, because a recording brackets the loading screen and the client's `gameDuration` does not, and consecutive games can brush at the edges. Two matches write nothing. It is manual and never runs at startup. It adds no writer: the match goes through the same three functions the deferred patch uses, and `champion` is filled only when NULL.

## Consequences

- An unlabelled row is recoverable; a confident lie is not, because nobody re-checks a row that looks fine.
- It cannot reach further back than the client's match history, or label a custom game, and the report says so.
- It rebuilds a missing scoreboard from the same document, fill-only.
