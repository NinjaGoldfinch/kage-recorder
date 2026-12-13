# 0032. The window has a status bar along the bottom of every view

Status: accepted

Origin: R3-05 in docs/IMPLEMENTATION.md; the owner's drafts of the window, approved 2026-12-11.

## Context

DESIGN.md lists desktop-only surfaces as not decided and asks for a decision before one is settled. The title bar's pill said both who is signed in and what the recorder was doing, and nothing in the window said anything about uploads outside their own view.

## Decision

Decided by the owner in the approved drafts:

- A bar along the bottom of every view, one line high, a hairline border and the window's colour.
- Three zones: what the recorder is doing on the left, one line about uploads in the middle, free disk space and the cloud's use on the right.
- Eight upload states, each with its own layout: nothing to do, uploading, paused for a game, retrying, failed, storage full, not linked and paused by the user.
- The client pill shows the account only.
- A recording is a green dot (`ok`). DESIGN.md's rule 3 gives `ok` to a healthy state, and the owner chose it for a recorder that is doing its job. The card's Recorder row agrees.

## Consequences

Every view is 28px shorter. The review re-fits through its container queries and gives back 1rem of its top padding and 0.25rem under its header at the 960×640 minimum.

Proposed in the pull request, the owner's to confirm:

- The order the states win in: not linked, failed, storage full, paused by the user, paused for a game, uploading, retrying, waiting, done.
- A ninth layout, "waiting", for a row that waits for anything else.
- The popover opens on a click only, never on hover, and opens upward in the client card's look.
- At 960px the muted detail truncates first, then the lead; the zones either side never shrink or wrap.
- Words changed from the draft, to reuse the Uploads view's: the retry sentence ("Attempt 3 did not go through. Next try at 12:14"); the paused-for-a-game reason is a tooltip; a failure shows the short reason; "All uploads done" carries no time, because an upload row has no finish time; sizes are written "4.9 GB of 5.0 GB".
- A PC that is not linked and has no upload rows shows no line. The window cannot tell "never linked" from "unlinked".

## Rejected alternatives

Putting the recorder's state in the pill and the uploads in a banner: the owner's drafts put both in one place that is always on screen.
