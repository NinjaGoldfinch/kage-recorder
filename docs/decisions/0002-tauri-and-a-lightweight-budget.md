# 0002. Build on Tauri and hold a lightweight budget

Status: accepted

Origin: the old design guide, §1.2, at the base commit. No issue is recorded there.

## Context

The recorder runs beside a game, so what it costs while idle and while recording is a requirement and not a nicety.

## Decision

The shell is Tauri, which uses the operating system's WebView2 (about 10 MB), not Electron (about 400 MB installed, about 300 MB of RAM). The budget is tracked as targets in [measurement.md](../measurement.md#5-targets): installed size, idle RAM, recording overhead and idle CPU. Idle CPU is near zero because the only unconditional background work is the lockfile watch, which backs off while the client is absent ([league-client.md](../league-client.md#finding-the-client)).

## Consequences

- A target that has not been measured is not claimed as met. [measurement.md](../measurement.md) says how each is measured.
- WebView2 is a runtime Kage does not control; a hidden window keeps it resident, which is why the window is disposable ([0024](0024-one-binary-three-processes.md)).
