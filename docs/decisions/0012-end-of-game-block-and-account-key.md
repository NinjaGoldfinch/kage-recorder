# 0012. Read the end-of-game block before match history, and join by account key

Status: accepted

Origin: the old design guide, §3.1, at the base commit; the join failure is ninja-recorder#60.

## Context

Match history lags the end of a game and splits players across `participants[]` and `participantIdentities[]`, so naming which one is us means joining on an account key, and which keys the endpoint sends has moved over time. The end-of-game block is already scoped to the player.

## Decision

The end-of-game block is tried first: the outcome falls out of two booleans with no participant matching. Where both sources answer, the block wins, and a contradiction with Live Client Data is logged loudly. Match history is joined to `/lol-summoner/v1/current-summoner` by account key: `match_data.rs` tries `puuid`, then `summonerId`, then `accountId`, requiring the key on both sides. It never matches on `summonerName`, which is neither unique nor stable, and never joins on a zero id, which is how the client hides a participant.

## Consequences

- A mismatch leaves the metadata NULL, which is better than a VOD labelled with a stranger's game.
- The post-game fetch cannot run during finalise, because the client is still in `WaitingForStats`, so it is a deferred patch with a bounded retry ([recording-pipeline.md](../recording-pipeline.md#the-deferred-lcu-patch)).
