import { describe, expect, it } from "vitest";
import type { Scoreboard, ScoreboardPlayer } from "../../types";
import { boardSides, itemLine, shortFigure } from "./board";

function player(over: Partial<ScoreboardPlayer>): ScoreboardPlayer {
  return {
    champion: "Ahri",
    team: "ORDER",
    level: 10,
    kills: 1,
    deaths: 0,
    assists: 0,
    cs: 100,
    items: [],
    spells: [],
    ...over,
  };
}

const board = (players: ScoreboardPlayer[], our_team?: string): Scoreboard => ({
  players,
  our_team,
});

describe("boardSides", () => {
  it("puts blue first and each side in lane order", () => {
    const sides = boardSides(
      board([
        player({ champion: "Zed", team: "CHAOS", position: "Middle" }),
        player({ champion: "Thresh", position: "Support" }),
        player({ champion: "Garen", position: "Top" }),
      ]),
      null,
    );
    expect(sides.map((s) => s.name)).toEqual(["Blue side", "Red side"]);
    expect(sides[0].players.map((p) => p.champion)).toEqual(["Garen", "Thresh"]);
  });

  it("keeps the board's order for players with no position, after the rest", () => {
    const [blue] = boardSides(
      board([
        player({ champion: "A" }),
        player({ champion: "B", position: "Bottom" }),
        player({ champion: "C" }),
      ]),
      null,
    );
    expect(blue.players.map((p) => p.champion)).toEqual(["B", "A", "C"]);
  });

  it("gives our side our result and the other side the opposite", () => {
    const players = [player({}), player({ team: "CHAOS", is_us: true })];
    expect(boardSides(board(players, "CHAOS"), true).map((s) => s.result)).toEqual(["loss", "win"]);
    // An older board names us on the player only.
    expect(boardSides(board(players), false).map((s) => s.result)).toEqual(["win", "loss"]);
  });

  it("gives no result when the outcome or our side is unknown", () => {
    const players = [player({}), player({ team: "CHAOS" })];
    expect(boardSides(board(players, "ORDER"), null).map((s) => s.result)).toEqual([null, null]);
    expect(boardSides(board(players), true).map((s) => s.result)).toEqual([null, null]);
  });

  it("adds up the kills, and the gold only when some is known", () => {
    const [blue, red] = boardSides(
      board([
        player({ kills: 3, gold: 9000 }),
        player({ kills: 4, gold: 1500 }),
        player({ team: "CHAOS", kills: 2 }),
      ]),
      null,
    );
    expect([blue.kills, blue.gold]).toEqual([7, 10_500]);
    expect([red.kills, red.gold]).toEqual([2, null]);
  });

  it("leaves out a side with nobody on it", () => {
    expect(boardSides(board([player({})]), null)).toHaveLength(1);
  });
});

describe("itemLine", () => {
  it("puts the empty slots after the items and the trinket last", () => {
    expect(itemLine(player({ items: [3089, 3157, 3363], trinket: 3363 }))).toEqual([
      3089,
      3157,
      null,
      null,
      null,
      null,
      3363,
    ]);
  });

  it("gives a bot laner the boots slot too", () => {
    const line = itemLine(player({ position: "Bottom", items: [3089], role_item: 3006 }));
    expect(line).toEqual([3089, 3006, null, null, null, null, null, null]);
  });
});

describe("shortFigure", () => {
  it("shortens thousands and dashes what is not known", () => {
    expect([940, 999, 1000, 12_350, 0].map(shortFigure)).toEqual([
      "940",
      "999",
      "1.0k",
      "12.4k",
      "0",
    ]);
    expect(shortFigure(null)).toBe("–");
    expect(shortFigure(undefined)).toBe("–");
  });
});
