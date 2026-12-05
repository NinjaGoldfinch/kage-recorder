# 0020. Art comes from a CDN and is cached; nothing is bundled

Status: accepted

Origin: the old design guide, §5.3, at the base commit; ninja-recorder#85.

## Context

Names are a different problem ([0013](0013-champion-names-from-the-client.md)). Art is the opposite on every count: nothing sorts on a picture, the client is usually not running while someone browses their library, and Riot publishes the images on a CDN so applications do not ship them.

## Decision

Files are fetched the first time a champion appears and cached under `<app data>/ddragon/<version>/`. The installer grows by nothing, and the cache is bounded by the roster (about 170 squares, roughly 1.2 MB) and not by the number of recordings. The asset-protocol scope covers that directory, so the webview loads local files. Every failure returns `None` and the card renders its text: a missing icon is never an error, a toast or a broken image. Portraits are filled in after the grid paints.

## Consequences

- Art is keyed by the champion's key, which is the client's `alias`, not its `name`.
- Offline is the normal case for a local library, not the edge.
