# 0028. Keep each game's raw League documents and re-derive from them

Status: accepted

Origin: the old design guide, §21, at the base commit; ninja-recorder#349, ninja-recorder#346.

## Context

Every field added since the first release reached older recordings only by fetching from the client again, and only as far back as its match history goes. Keeping only extracted columns makes every change to an extraction a data loss for older games.

## Decision

The raw documents are kept, gzipped as received: the match-history game, its timeline, the end-of-game block, the current summoner and the last live `allgamedata` snapshot that had players. Everything shown about a game is an extraction over them, versioned (`derive::SCOREBOARD_VERSION`), and rows older than the version are re-derived at every daemon start. A golden test pins the output to the version. Modelling every field instead was rejected: a match document has about 150 fields per player and the app reads about 20.

## Consequences

- Documents are tens of kilobytes and go with the recording (CASCADE). They name the nine other players, so anything that exports or shares a recording must leave `game_documents` behind.
- A derivation never replaces a stored board with a worse one: one that cannot name a champion writes nothing and retries later.
- Older recordings catch up when the client connects and no game is on. See [data-model.md](../data-model.md#derived-data-is-re-derived-from-the-archive).
