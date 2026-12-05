# 0015. Only events the player is named in become markers

Status: accepted

Origin: the old design guide, §3.2, at the base commit. No issue is recorded there.

## Context

A marker is a seek target and a stop on the review player's `[` and `]` navigation, so the bar is not "did this happen" but "was this about me". The complaint that prompted the filter was a friendly turret: your team taking a tower while you were across the map.

## Decision

`classify_event` keeps an event only when the recording player is its killer, victim, assister, acer or recipient. It reads the event's own name fields and not team membership. Everything else is dropped at classification and never reaches the database.

## Consequences

- It is irreversible per recording: Live Client Data is gone when the game ends, so a marker not captured is never recovered. That is the accepted trade.
- Keeping the enemy's objectives needed a team lookup and still left the question of which uninvolved events matter. Storing everything with a relevance flag needed a column and a control nobody asked for.
- `FirstBrick` is not handled: the API emits an ordinary `TurretKilled` for the same structure, and both would pass the dedupe on `EventID`.
