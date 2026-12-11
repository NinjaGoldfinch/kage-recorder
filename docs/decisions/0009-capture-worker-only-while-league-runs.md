# 0009. Capture runs in a separate worker, only while League runs

Status: accepted; amended by 0031

Origin: the old design guide, §2.2 and §12, at the base commit; ninja-recorder#241.

## Context

A driver fault inside an encoder takes down whatever process the encoder is loaded in, and that should not be the process holding the supervisor, the library and a game's markers. Separately, a warm backend is a D3D11 device and an encoder set resident, which is idle RAM on a machine that may never open League. Capture was already on threads of its own, so responsiveness was not the reason.

## Decision

The session thread that holds every D3D11, Media Foundation and WinRT object runs in the capture worker, `kage --capture-worker`, a third mode of the one binary. The daemon's `OwnRecorder` is its client. The worker is spawned when the supervisor calls `prepare` as the League client opens, or by `start` if it is not up, and ended by `release` when the client closes. A release during a recording is remembered and carried out after `stop`. With no League client there is no worker. The worker takes no single-instance lock, builds no tray, opens no database and binds no pipe.

## Consequences

- A fault in an encoder costs the worker. The recording is fragmented, so it plays up to its last fragment and the daemon keeps it.
- A flag and not a second binary, because the bundler installs every bin target and a second executable would need its own installer and updater story.
- `prepare` is only a pre-warm: `start` calls the same idempotent bring-up, so a client that goes straight into a game is harmless. The supervisor drives both from the resulting state, not from actions.
- Init failure is no longer a startup event; `backend_name` carries the diagnostic.

## Rejected alternatives

Staying warm in the daemon for the life of the process; warming lazily on the first `start`, which puts bring-up inside the record path and risks the opening seconds of a game.
