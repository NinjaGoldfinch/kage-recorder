/**
 * The recorder's rows as `kage-ui`'s timeline types.
 *
 * `kage-ui` knows no row, so this is the one place a `MarkerRow` or a
 * `SampleRow` becomes what its functions and its `Timeline` read. Pure.
 */

import { type AdvantageSample, type OwnSample, type Side, sideFromTeam } from "kage-ui";
import type { MarkerRow, SampleRow } from "../../types";

/** A marker with both of its clocks, and the row it came from. */
export interface RowMarker {
  kind: string;
  videoTimeS: number;
  gameTimeS: number;
  payload: Readonly<Record<string, unknown>>;
  row: MarkerRow;
}

/** A payload that does not parse, or is not an object, reads as an empty one. */
function parsePayload(json: string): Readonly<Record<string, unknown>> {
  try {
    const parsed: unknown = JSON.parse(json);
    return typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : {};
  } catch {
    return {};
  }
}

export function toMarker(row: MarkerRow): RowMarker {
  return {
    kind: row.kind,
    videoTimeS: row.video_time_s,
    gameTimeS: row.game_time_s,
    payload: parsePayload(row.payload_json),
    row,
  };
}

/** The three differences, ours minus theirs. */
export function toAdvantage(samples: readonly SampleRow[]): AdvantageSample[] {
  return samples.map((s) => ({
    videoTimeS: s.video_time_s,
    gold: s.gold_diff,
    kills: s.kill_diff,
    cs: s.cs_diff,
  }));
}

/**
 * The player's own figures. A sample holds no CS of ours, so that metric is
 * never offered. The gold is what was in hand, not what was earned.
 */
export function toOwn(samples: readonly SampleRow[]): OwnSample[] {
  return samples.map((s) => ({
    videoTimeS: s.video_time_s,
    gold: s.our_gold,
    cs: null,
    level: s.our_level,
  }));
}

/**
 * The map side we were on, from the first sample that knows it.
 *
 * Null when no sample does: the diffs are ours minus theirs, so without a side
 * nothing says which half of the graph is whose.
 */
export function ourSide(samples: readonly SampleRow[]): Side | null {
  return sideFromTeam(samples.find((s) => s.our_team)?.our_team);
}
