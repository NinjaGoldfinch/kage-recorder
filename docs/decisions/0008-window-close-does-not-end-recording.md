# 0008. The game window closing does not end the recording

Status: accepted

Origin: the old design guide, §2.2, at the base commit. No issue is recorded there.

## Context

WGC raises `Closed` when the game ends or crashes. The supervisor stops the recorder about five seconds later, when the Live Client API goes away. A backend that finalised on `Closed` left a file shorter than the recording the state machine thought it had made.

## Decision

The capture loop keeps ticking, black, until `stop`, and logs the close once. The game audio is held with silence once the game has gone, so both tracks end together. A lost GPU device (`DXGI_ERROR_DEVICE_REMOVED`, `_RESET`, `_HUNG`) does end it, because nothing made on that device works again: what was written is finalised, `stop` returns the file with a warning in `daemon.log`, and the next `start` warms a new device.

## Consequences

- `stop` waits at most 20 s for the capture worker. A worker wedged in a driver past that is killed, and the file is kept, playable up to its last fragment ([0009](0009-capture-worker-only-while-league-runs.md)).
