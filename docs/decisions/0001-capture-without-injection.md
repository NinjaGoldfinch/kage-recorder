# 0001. Capture the game window with Windows.Graphics.Capture and never inject

Status: accepted

Origin: the old design guide, §1.1, at the base commit. No issue is recorded there.

## Context

League of Legends runs under Riot Vanguard, a kernel-level anti-cheat that loads at boot. OBS-style game capture works by injecting a DLL into the game process to hook the graphics API, which is the behaviour Vanguard exists to detect. At best it silently fails; at worst it flags the player's account.

## Decision

The recorder reads the game window through Windows.Graphics.Capture (WGC), which takes composited frames from DWM with no hook and no injection. Display capture is the fallback. It reads no game memory and inspects no packets: everything it needs comes from the League client's two official local HTTP APIs ([league-client.md](../league-client.md)). Injection is not a setting and is not offered.

## Consequences

- WGC reads the composited surface. Borderless, windowed and exclusive fullscreen all record and play ([measurement.md](../measurement.md#6-results)); in windowed mode the title bar is in the picture.
- Integration testing needs real Windows hardware with a real GPU, because Vanguard refuses hypervisors and requires TPM 2.0 and Secure Boot.
