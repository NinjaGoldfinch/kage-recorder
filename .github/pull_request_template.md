<!--
Delete any section that does not apply. An empty heading is worse than no
heading: it reads as something forgotten rather than something considered.
-->

## What this changes

<!-- And, if it is not obvious, what it deliberately does not. -->

Closes #

## Why

<!-- The reasoning, not the diff. The diff is right there. -->

## Verification

<!-- What you actually ran, and on what. "CI is green" is the weakest form of
     this; "reproduced the failure locally first, then confirmed the fix" is the
     strongest. Say which platform, because a Linux dev box does not compile
     `recorder/own/win/`, `recorder/devices.rs`, or anything else behind
     `cfg(target_os = "windows")`, and clippy's silence about code it never
     compiled is not evidence. -->

## Checklist

- [ ] `just check` passes locally, or I have said which step did not and why
      (CI also runs cargo deny, the smoke scripts, measure.ps1 and the layout
      gate)
- [ ] If a command, an event or a boundary type changed, `src/lib/contract/`
      is regenerated and committed
      (`cargo run --features contract-gen --bin gen-contract`)
- [ ] **The docs that describe this behaviour are updated in this PR.**
      `docs/README.md` has the table of which document goes with which change,
      and a diagram that lies is worse than no diagram
- [ ] `DEVELOPMENT.md` no longer exists: an old `§N` citation resolves through
      `docs/section-map.md`. Documents and decision records are **appended to**,
      and a heading that code cites is not renumbered. A changed decision gets a
      new record in `docs/decisions/`, and the old one is marked superseded
- [ ] Migrations are appended, not edited; shipped builds have run the old ones
- [ ] No `{@html}` on any recording-derived string, and no new `escapeHtml`
      bypass, since `reconcile` imports whatever the user drops in the folder
- [ ] Every ffmpeg spawn still goes through `lib.rs::ffmpeg_command`
- [ ] No new `deny.toml` licence exception (a third one needs a conversation,
      not a commit)
- [ ] If this touches Windows-only code, I have said how it was checked,
      because nothing on a Linux or macOS dev box compiles it
