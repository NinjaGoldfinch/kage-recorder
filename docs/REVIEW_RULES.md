- A migration: refuse a plan that renames, retypes or drops a column in one
  release without saying why that is safe. The pull request says that going back
  means restoring the copy Kage makes.
- A migration that replaces a column: refuse a plan that stops writing the old
  column in the same release that adds the new one, without saying why that is
  safe.
- A line in `migrations/exceptions.txt`: refuse it unless the approved plan names
  that column and that release.
- A change to `migrations/written.rs`: refuse one that fills a column with raw SQL
  instead of Kage's own save functions, or that moves a column to the unfilled
  list without a reason.
