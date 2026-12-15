/**
 * The line of facts under the review heading: when, which queue, how it went
 * and where it left us on the ladder. How long it ran is not one: the player
 * already shows it.
 *
 * Each fact is included only when known, so a rescan import with nothing
 * but a file date reads "27 Sept, 12:30" rather than a row of placeholders.
 */

import { formatDateTime, formatKda, lpLabel, queueOrModeLabel, rankLabel } from "../../format";
import type { RecordingRow } from "../../types";

export function reviewFacts(row: RecordingRow): string[] {
  const facts: string[] = [formatDateTime(row.started_at)];
  const queue = queueOrModeLabel(row);
  if (queue) facts.push(queue);
  const kda = formatKda(row.kda_k, row.kda_d, row.kda_a);
  if (kda) facts.push(kda);
  if (row.cs !== null) facts.push(`${row.cs} CS`);
  const rank = rankLabel(row.tier, row.division);
  if (rank) {
    // LP only beside a rank, as on the library row: a number with no scale is
    // not a standing.
    const lp = lpLabel(row.lp_after);
    facts.push(lp ? `${rank} ${lp}` : rank);
  }
  return facts;
}
