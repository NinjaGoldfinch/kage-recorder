- A migration: refuse a plan that renames, retypes or drops a column in one
  release without saying why that is safe. The pull request says to back up the
  database before installing the release.
- A migration that replaces a column: refuse a plan that stops writing the old
  column in the same release that adds the new one, without saying why that is
  safe.
