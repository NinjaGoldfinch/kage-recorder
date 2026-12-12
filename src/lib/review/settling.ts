/**
 * When the review page may open a recording's file.
 *
 * The remux and the trim each rename a new file onto the recording's path, and
 * the asset protocol opens that path again for every range request. A player
 * that began on the old file then reads the new one's bytes at the old file's
 * offsets, so the page loads no file while the daemon owes either step. Pure,
 * so the rule is tested without a page.
 */

import type { RecordingRow } from "../../types";

/**
 * Whether the file is final. True unless the row says a step is owed; a row
 * without the field (an older daemon's) is taken as final.
 */
export function fileReady(row: RecordingRow): boolean {
  return row.file_pending !== true;
}

/**
 * The library's row for the open recording, once it has gone from owing a step
 * to final, or `null`.
 *
 * `null` while the open recording is already final (a pin toggled on a playing
 * recording must not reload it), while the library still says it is owed, and
 * when the row has left the library: the page keeps waiting.
 */
export function settledRow(open: RecordingRow, rows: readonly RecordingRow[]): RecordingRow | null {
  if (fileReady(open)) return null;
  const fresh = rows.find((r) => r.id === open.id);
  return fresh && fileReady(fresh) ? fresh : null;
}
