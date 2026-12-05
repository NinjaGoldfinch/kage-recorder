# 0007. A window resize scales the frame; it does not crop

Status: accepted

Origin: the old design guide, §2.2, at the base commit; ninja-recorder#240.

## Context

The output size is fixed at `start`, because the encoder is set up for one size and the file has one video track. The game window can change size afterwards (a resolution change, windowed to borderless), and WGC follows it. The spike cropped a window that grew and left stale pixels round one that shrank.

## Decision

The frame is scaled into the fixed output with the D3D11 video processor, keeping its aspect ratio, centred, with black bars (`own/fit.rs`, `own/win/scale.rs`). A window of the recording's own size, give or take the odd pixel, is never scaled and stays a plain GPU copy.

## Consequences

- Restarting the encoder at the new size was rejected: one file would hold two frame sizes, which neither the review player's `<video>` nor the faststart remux has been asked to handle, and the restart would drop frames mid-game.
- The video processor is also used for the BGRA to NV12 conversion.
