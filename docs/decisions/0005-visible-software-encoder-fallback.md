# 0005. The software encoder is a visible fallback, never a silent one

Status: accepted

Origin: the old design guide, §2.4, at the base commit; ninja-recorder#224, ninja-recorder#243, ninja-recorder#296.

## Context

Refusing to record when no hardware encoder matches turns a wrong vendor match or an unusual GPU into no recording at all.

## Decision

Hardware is chosen first, by adapter vendor (NVIDIA, then AMD, then Intel, so a hybrid laptop encodes on the discrete GPU). Microsoft's software H.264 encoder is used only when no hardware encoder matches a hardware adapter. It is never silent: `select::rank` returns a `SoftwareFallback` with a reason, and every caller puts it in `daemon.log` and the recording's `diagnostics_json` and shows a notice about the extra CPU in Settings → Advanced. A devtools build can take the fallback on purpose with `KAGE_FORCE_SOFTWARE_ENCODER=1`.

## Consequences

- A fallback costs CPU on the gameplay machine. The number is a measurement to take, not one to estimate ([measurement.md](../measurement.md#6-results)).
- The AMD and Intel orderings are unverified; only NVIDIA and software-only hardware has been tried ([capture.md](../capture.md#encoders-and-defaults)).

## Rejected alternatives

Refusing with a warning, as libobs did.
