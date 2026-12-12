# 0023. Retention is on by default

Status: accepted; amended by 0030

Origin: the old design guide, §6, at the base commit. No issue is recorded there.

## Context

1080p60 at 8 Mbps is about 3.5 GB an hour, and a ranked session about 15 GB. Without retention the recorder fills the player's SSD in about two weeks and is uninstalled.

## Decision

The policy is a maximum total size and a maximum age, whichever bites first, and pinned recordings are exempt. It defaults to 50 GiB and 30 days, not unlimited, so it protects the user before they find a settings screen; either limit can be turned off. A preview dry-runs the decision while the form is edited. Enforcement runs at startup, after every finalise and when the policy changes. A record-start preflight refuses under 1 GiB free and fails open on a stat error. The rules are in [data-model.md](../data-model.md#retention).

## Consequences

- Nothing is deleted without the policy being visible: usage sits in the library's stats bar.
- A user-initiated delete that fails leaves the row alone; an unattended sweep logs and drops the row so it cannot stall.
