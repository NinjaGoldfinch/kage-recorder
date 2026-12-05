# History

What Kage came from, in a paragraph each. These are what remains of documents that described the way here; the full text of each is in git at the base commit of the task that removed them (see [section-map.md](section-map.md)). Issue numbers are ninja-recorder's.

## Where Kage came from

Kage was seeded from [`ninja-recorder`](https://github.com/NinjaGoldfinch/ninja-recorder) at `d194b29`. That repository began as a verbatim copy of its own earlier generation (called v1 then, now archived as `ninja-recorder-deprecated`) at commit `32dcd41`, dated 2026-09-12, nearest tag `v1.1.0-alpha.67`, GPL-2.0-only. The provenance document recorded that source, what was copied from it and under what licence, so that the licence exit was an audit of a known list. The audits' results are in [licensing.md](licensing.md).

## libobs

libobs was embedded from the first release as the capture library, through a patched fork of a Rust binding, in an out-of-process worker. The own backend ([decision 0003](decisions/0003-our-own-capture-backend.md)) replaced it as the default in ninja-recorder#243 and libobs was deleted in ninja-recorder#51. Nothing in the tree links it. The code is MIT. Releases made while libobs was linked stay GPL-2.0-only, and [licensing.md](licensing.md) says which.

## The capture_backend switch

For a time a `capture_backend` setting chose between libobs and the own backend, and a stored row kept a user on libobs. With libobs gone the setting is gone: a stored `capture_backend` row is ignored, and Settings → Advanced shows the backend read-only.

## The v1 to v2 rewrite and its workstreams

The second generation was not a rewrite from nothing. It changed the frontend, the IPC contract, the process model, the quality gates and the capture backend in place, one workstream at a time, WS0 to WS8, with WS9 (VOD review and note-taking) added afterwards. The workstream specifications live in the plan repository, pinned by permalink: [WS0 to WS8](https://github.com/NinjaGoldfinch/ninja-recorder-v2-plan/blob/a84ea760e1ed50b04fd601ddb25188f1a29cb868/docs/workstreams/README.md), [WS9](https://github.com/NinjaGoldfinch/ninja-recorder-v2-plan/blob/a84ea760e1ed50b04fd601ddb25188f1a29cb868/docs/workstreams/ws9.md), its [P0 brief](https://github.com/NinjaGoldfinch/ninja-recorder-v2-plan/blob/a84ea760e1ed50b04fd601ddb25188f1a29cb868/docs/briefs/ws9-p0.md) and [ADR 0004](https://github.com/NinjaGoldfinch/ninja-recorder-v2-plan/blob/a84ea760e1ed50b04fd601ddb25188f1a29cb868/docs/decisions/0004-add-ws9-vod-review.md). The product-design document, which carried the phase history, is deleted.

## The Svelte migration

The frontend moved from vanilla TypeScript to Svelte 5 in WS4, as a strangler and not a rewrite: for its length the window ran two systems side by side. It moved the library first, then settings and the updater, the review player and the shell, and deleted the vanilla modules and the old stylesheet as each view crossed. [frontend.md](frontend.md) describes the result.
