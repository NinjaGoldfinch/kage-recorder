# 0025. Updates notify; they never install by themselves

Status: accepted

Origin: the old design guide, §14, at the base commit. No issue is recorded there.

## Context

The NSIS updater exits the app and runs the installer. Doing that while a game is captured loses the recording in flight, which is the one outcome the application exists to prevent.

## Decision

`update::installable` is a gate and `core::install_update` refuses when it says no; a person clicks the button. It refuses in `WaitingForGame`, `Recording` and `Finalizing` and while the recorder's own `is_recording()` holds, because the two disagree for a moment around a start and either saying yes is enough. The gate is checked in the frontend and again in the daemon. The check runs in the daemon, which is the process that knows whether a game is being recorded. Install on quit was dropped: it turns Quit into a several-minute operation.

## Consequences

- A needless refusal costs one more click; a wrong permit costs the game.
- The devtools bundle never updates itself.
- Install and signing details are in [daemon.md](../daemon.md#updates).
