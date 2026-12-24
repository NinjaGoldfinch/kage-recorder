/**
 * The viewing window: which slice of the file the player treats as the game.
 *
 * The window itself, and every calculation along it, is `kage-ui`'s, shared
 * with the web app and passed on from here. What this file adds is where the
 * game starts and ends, measured from the recorder's own samples: the web app
 * is given files whose ends are already cut.
 *
 * `LEAD_IN_S` has to stay the same as `trim::LEAD_IN_S`, so a trimmed recording
 * and an untrimmed one open at the same place.
 */

import { MIN_SKIP_S } from "kage-ui";
import type { SampleRow } from "../../types";

export type { ViewingWindow } from "kage-ui";
export {
  clamp,
  displayTime,
  END_SLACK_S,
  LEAD_IN_S,
  MAX_TAIL_CLIP_S,
  MIN_SKIP_S,
  parkedAtEnd,
  pastWindowEnd,
  pointerTime,
  seekTarget,
  TAIL_OUT_S,
  viewingWindow,
  windowFraction,
} from "kage-ui";

/** How far apart the offsets of a run may lie. As `game_start.rs`. */
const RUN_SPREAD_S = 1;
/**
 * The bounds on game time over video time for each step of a run. Proposed,
 * not measured. As `game_start.rs`.
 */
const MIN_SPEED = 0.5;
const MAX_SPEED = 1.5;

type Point = readonly [game: number, video: number];

/** The median offset of three readings of a clock running at about real speed. */
function runStart(a: Point, b: Point, c: Point): number | null {
  const steps = [
    [a, b],
    [b, c],
  ] as const;
  for (const [from, to] of steps) {
    const game = to[0] - from[0];
    const video = to[1] - from[1];
    const speed = game / video;
    if (!(game > 0 && video > 0 && speed >= MIN_SPEED && speed <= MAX_SPEED)) return null;
  }
  const offsets = [a, b, c].map(([game, video]) => video - game).sort((x, y) => x - y);
  return offsets[2]! - offsets[0]! <= RUN_SPREAD_S ? offsets[1]! : null;
}

/**
 * The offset, video time minus game time, of the first three samples by game
 * time that show a running clock, or `null` when the start was not measured.
 *
 * A copy of `game_start::measure` (`src-tauri/src/game_start.rs`), tested on
 * the same `fixtures/game-start/cases.json`. Gold-only rows are left out: they
 * were placed through an offset measured earlier.
 */
export function measuredStart(samples: readonly SampleRow[]): number | null {
  const points = samples
    .filter((s) => !(s.gold_diff != null && s.kill_diff == null && s.cs_diff == null))
    .map((s): Point => [s.game_time_s, s.video_time_s])
    .filter(([game, video]) => Number.isFinite(game) && Number.isFinite(video))
    .sort((a, b) => a[0] - b[0]);
  for (let i = 2; i < points.length; i++) {
    const start = runStart(points[i - 2]!, points[i - 1]!, points[i]!);
    if (start !== null) return start;
  }
  return null;
}

/**
 * Where the game starts in the file, for the window.
 *
 * Returns 0 rather than a negative offset when capture started *after* the
 * game did, which is a reconnect: there is no loading screen in front of it
 * to skip. Also 0 when the start was not measured.
 */
export function measureGameStart(samples: readonly SampleRow[]): number {
  const offset = measuredStart(samples);
  return offset !== null && offset >= MIN_SKIP_S ? offset : 0;
}

/**
 * Where the game ends in the file: the last sample's video position, or
 * `null` when there are no samples.
 *
 * `null` is not zero and the difference matters. It means "not measured",
 * and `viewingWindow` falls back to the end of the file rather than clipping
 * to a guess.
 */
export function measureGameEnd(samples: readonly SampleRow[]): number | null {
  let latest: number | null = null;
  for (const s of samples) {
    if (latest === null || s.video_time_s > latest) latest = s.video_time_s;
  }
  return latest;
}

/**
 * Whether the recording's stored diagnostics say the Live Client poll was
 * **unreadable after the last sample** (#305).
 *
 * When it was, the stretch between the last sample and the end of the file
 * is game the parser could not read, not the post-game screen, and the
 * player must not clip it: `trim.rs` keeps it in the file for the same
 * reason. The caller passes `null` for `gameEndsAt` instead.
 *
 * `false` for anything that does not say `true` - a row from before this was
 * stored, one a rescan imported, or a blob that does not parse - so those
 * keep the window they always had.
 */
export function unreadableAtEnd(diagnosticsJson: string | null | undefined): boolean {
  if (!diagnosticsJson) return false;
  try {
    const parsed: unknown = JSON.parse(diagnosticsJson);
    return (
      typeof parsed === "object" &&
      parsed !== null &&
      (parsed as { unreadable_at_end?: unknown }).unreadable_at_end === true
    );
  } catch {
    return false;
  }
}
