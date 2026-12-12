# 0030. The free-space floor is one hour of recording at the chosen level

Status: accepted

Origin: the owner's decision of 2026-12-11.

## Context

Decision 0023 refuses to start a recording under 1 GiB free. That figure assumed 8 Mbps and is about seventeen minutes. The video level (R2-05) now moves the bitrate between 5 and 12 Mbps, so a fixed figure is wrong for two of the three levels.

## Decision

The floor is one hour of recording at the chosen level, counting the video at the level's bitrate and one 160 kbps audio track: 2,322,000,000, 3,672,000,000 and 5,472,000,000 bytes for Smaller, Standard and Sharper. `retention::min_free_bytes_to_record` works it out from `video::params`, in one place. The level is read once at each recording's start and used for both the floor and the encoder's parameters, so they always agree. A missing or unrecognised level is Standard. The refusal's text and the fail-open on a stat error are unchanged.

This replaces the 1 GiB sentence of 0023; the rest of 0023 stands.

## Consequences

Someone with between 1 GiB and the floor free is now refused a recording where they were not before. The dev panel reads the floor from the daemon (`record_floor_bytes`) rather than repeating a figure.
