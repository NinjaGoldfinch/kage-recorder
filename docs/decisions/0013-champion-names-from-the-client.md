# 0013. Champion names come from the League client

Status: accepted

Origin: the old design guide, §3.1, at the base commit; the asset store was confirmed off a real client on 2026-09-07.

## Context

`champion` is sorted on, filtered on and used as the card title, so what the resolver produces must be byte-identical to what Live Client Data writes. `MonkeyKing` and `Wukong` in one library is one champion in two places.

## Decision

The client's own asset store, `champion-summary.json`, turns a champion id into a name. It is served by the client Kage is already authenticated against, on the patch that client runs, so it cannot go stale and needs no network. The `name` field is used; `alias` is where the legacy spellings live and is never read. The map is fetched once per client session and cached against the lockfile, so a restart onto a new patch re-fetches.

## Consequences

- Several ids can share one name (the `Jade_*` block repeats Wukong), so id to name is safe but name to id is not, and art cannot be looked up from the `champion` column alone ([0020](0020-art-from-a-cdn-nothing-bundled.md)).
- `role` follows the same rule: the live position wins and the LCU's inference only fills a gap.
