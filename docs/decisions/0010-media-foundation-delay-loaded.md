# 0010. Media Foundation is delay-loaded

Status: accepted

Origin: the old design guide, §2.2, at the base commit. No issue is recorded there.

## Context

An ordinary import of `mfplat.dll` stops Windows starting the executable where the DLL is missing, which is a Windows N edition without the Media Feature Pack. That would take the daemon and the library with it.

## Decision

`build.rs` passes `/DELAYLOAD` for `mfplat.dll`. `own::win::device::media_foundation` loads it from System32 before the first Media Foundation call and turns its absence into the own backend's `unavailable` reason, instead of the delay-load helper's exception.

## Consequences

- The executable starts everywhere; only recording is unavailable where Media Foundation is.
