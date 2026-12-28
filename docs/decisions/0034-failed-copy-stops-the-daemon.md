# 0034. A library that cannot be copied is not migrated, and the daemon does not start

Status: accepted

Origin: R0-12 in docs/IMPLEMENTATION.md.

## Context

An update runs its migrations the first time the daemon opens the library, and the version before refuses the result. Going back needs a copy from before.

## Decision

- The daemon copies the library before it migrates it ([data-model.md](../data-model.md#the-copy-made-before-a-migration)). If the copy fails, nothing is migrated and the daemon does not start. There is no "continue without a copy".
- The copy is made with `VACUUM INTO`.
- The daemon says why through its exit code, which the window reads.

## Consequences

- A full disk or a folder that cannot be written stops recording until a person fixes it. They are told ([daemon.md](../daemon.md#a-library-that-cannot-be-opened)).
- A migration that fails every time copies the library again on each retry.
- With notifications off and no window open, only `daemon.log` says it.

## Rejected alternatives

- Continuing without a copy: a migration cannot be undone, and the person would learn there is no copy only when they wanted it.
- Copying the files: rows still in the `-wal` are left behind.
- SQLite's backup API: it keeps the rows too, but its copy is marked as WAL, so opening it to check it creates `-wal` and `-shm` files beside it.
- A file holding the reason: a full disk, one of the causes, could refuse to write it.
