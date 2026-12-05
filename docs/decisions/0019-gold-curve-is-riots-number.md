# 0019. The gold curve is Riot's number, not ours

Status: accepted

Origin: the old design guide, §5.2, at the base commit; ninja-recorder#60 documents the identity bug it avoids.

## Context

A gold series computed by summing item prices and our unspent gold was wrong in a way no coefficient fixes. The enemy's unspent gold is invisible, consumed items subtract from it but not from gold earned, and trinkets price at zero. A 33-minute game read as a flat band round zero, and a caveat in the tooltip does not rescue a chart that says you were even in a game you lost by eight thousand.

## Decision

The series comes from the match timeline, `/lol-match-history/v1/game-timelines/{gameId}`, which carries per-participant `totalGold` per frame. `lcu::timeline` sums each side and signs the difference from ours; `split_sides` says which participants are ours. It arrives with the deferred summary patch, on the same seam and retry schedule. Frames go through the alignment recovered from an existing sample row.

## Consequences

- Resolution drops from 1 Hz to a frame a minute, which is no loss, because the renderer buckets to about a thousand points.
- There is no live gold. Custom and practice games get none, and render "no gold data for this recording", never a flat zero line.
- A recording with no samples gets no gold, because a guessed alignment would draw the right curve at the wrong times.
