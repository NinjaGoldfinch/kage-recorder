# 0033. The alpha channel's manifest names the newest release, stable or alpha

Status: accepted

Origin: R0-08 in docs/IMPLEMENTATION.md; found on the owner's PC, 2026-12-24.

## Context

An install of 0.1.0-alpha.32 on the alpha channel was not offered 0.1.0. The app reads only the alpha manifest there, and only an alpha release replaced it. This amends [0026](0026-alphas-are-prereleases.md).

## Decision

- The channels stay separate addresses. The stable one never names an alpha.
- The alpha manifest names the newest release of either kind, by semver precedence.
- It never goes back a version. The same version is replaced, because a re-run builds a new installer with a new signature.
- A manifest that is there and cannot be fetched or read fails the release step and is not replaced.

## Consequences

- From the first stable release after this change, an alpha install is offered stable releases, and stays on the alpha channel. v0.1.0, already published, is not put on the alpha channel by this.
- A damaged `alpha.json` stops every later update of it until a person removes it ([ci-and-releases.md](../ci-and-releases.md#the-update-manifest)).
- Two release runs finishing within seconds of each other can leave the older manifest until the next release or a re-run.
- Not proven: the step has not run on GitHub. It was tried against a stand-in for `gh`.

## Rejected alternatives

- The app reading both manifests: installs already out would keep reading one until they were updated, which is what fails.
- `sort -V` for the comparison: it puts `v0.1.0` below `v0.1.0-alpha.32`.
