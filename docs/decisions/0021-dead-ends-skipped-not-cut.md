# 0021. The review player skips dead ends; the file keeps them

Status: accepted

Origin: the old design guide, §5.4, at the base commit. No issue is recorded there.

## Context

A recording starts when the client says the game is in progress, which is about twenty seconds of a static loading screen. Opening a VOD landed on it every time.

## Decision

The player treats the recording as a window from two seconds before game start to the end: playback opens there, the scrubber spans it, the ruler reads 0:00 at its start and every seek is clamped into it. Two seconds and not zero, because cutting to the exact frame opens a VOD mid-fade and the alignment is only accurate to about a second. The offset is read back from the samples the timeline already fetches, so it needs no column and works on every old recording. The file is trimmed at finalise (`crate::trim`) too, but the player's window stays so an untrimmed file opens in the same place.

## Consequences

- The same argument applies at the other end of the file ([frontend.md](../frontend.md#the-player-clips-both-ends)).
