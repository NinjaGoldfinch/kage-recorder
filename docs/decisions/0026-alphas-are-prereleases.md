# 0026. Alphas are prereleases, and the channels are separate endpoints

Status: accepted; amended by 0033

Origin: the old design guide, §15, at the base commit. No issue is recorded there.

## Context

The updater's default comparator is semver `>`, and `1.1.0-alpha.1 > 1.0.0` is true, so a stable install that could see the alpha manifest would be offered alphas. The channels cannot be separated by comparison.

## Decision

GitHub excludes prereleases from `/releases/latest/download/`, the stable endpoint, so marking alphas as prereleases makes stable installs ignore them with no filtering of our own. Alpha has its own manifest on one permanent prerelease tagged `alpha`, whose single asset is replaced on every build; the installers stay on their own `-alpha.N` releases.

## Consequences

- Two manifests, `releases/latest/download/latest.json` and `releases/download/alpha/alpha.json`.
- Alpha lands most days, so quiet notices suit it; a stable release is weeks apart, where a dot on a gear is easy to sit beside for a month. See [ci-and-releases.md](../ci-and-releases.md#version-and-channels).
