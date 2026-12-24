/**
 * The review page's scoreboard: which rows, in which order, under which
 * totals. Pure; `Scoreboard.svelte` only draws the answer.
 */

import type { Scoreboard, ScoreboardPlayer } from "../../types";
import { buildBoxes, TRINKET_BOX } from "../library/build";

export interface BoardSide {
  name: "Blue side" | "Red side";
  result: "win" | "loss" | null;
  players: ScoreboardPlayer[];
  kills: number;
  /** The gold known on this side, or null when no player has any. */
  gold: number | null;
}

const LANES = ["Top", "Jungle", "Middle", "Bottom", "Support"];

/** Lane order; a player with no position keeps the board's order, at the end. */
function lane(player: ScoreboardPlayer): number {
  const at = LANES.indexOf(player.position ?? "");
  return at === -1 ? LANES.length : at;
}

/**
 * The two sides, blue first, without a side that has nobody on it.
 *
 * `win` is the recording's outcome, which is ours, so a board that does not
 * say which side was ours gives neither side a result.
 */
export function boardSides(board: Scoreboard, win: boolean | null): BoardSide[] {
  const ours = board.our_team ?? board.players.find((p) => p.is_us)?.team ?? null;
  return (
    [
      ["Blue side", "ORDER"],
      ["Red side", "CHAOS"],
    ] as const
  )
    .map(([name, team]): BoardSide => {
      const players = board.players
        .filter((p) => p.team === team)
        .sort((a, b) => lane(a) - lane(b));
      const golds = players.map((p) => p.gold ?? null).filter((g) => g !== null);
      return {
        name,
        result: win === null || ours === null ? null : (team === ours) === win ? "win" : "loss",
        players,
        kills: players.reduce((sum, p) => sum + p.kills, 0),
        gold: golds.length === 0 ? null : golds.reduce((sum, g) => sum + g, 0),
      };
    })
    .filter((side) => side.players.length > 0);
}

/**
 * One player's items on one line: what they hold first, then the empty slots,
 * then the trinket. A bot laner has the role quest's boots slot as well.
 */
export function itemLine(player: ScoreboardPlayer): (number | null)[] {
  const boxes = buildBoxes(player, player.position);
  const trinket = boxes[TRINKET_BOX] ?? null;
  const rest = boxes.filter((_, i) => i !== TRINKET_BOX);
  return [...rest.filter((id) => id !== null), ...rest.filter((id) => id === null), trinket];
}

/** A figure in as few characters as a narrow column needs: `940`, `12.4k`. */
export function shortFigure(n: number | null | undefined): string {
  if (n == null) return "–";
  // Rounded in hundreds first, so a half does not depend on floating point.
  return n < 1000 ? String(n) : `${(Math.round(n / 100) / 10).toFixed(1)}k`;
}
