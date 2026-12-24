import { graphView, markerLabel, viewingWindow, windowFraction } from "kage-ui";
import { describe, expect, it } from "vitest";
import type { MarkerRow, SampleRow } from "../../types";
import { ourSide, toAdvantage, toMarker, toOwn } from "./rows";
import { measureGameEnd, measureGameStart } from "./window";

const marker = (over: Partial<MarkerRow> = {}): MarkerRow => ({
  id: 1,
  recording_id: 1,
  game_time_s: 60,
  video_time_s: 80,
  kind: "kill",
  payload_json: '{"victim":"Someone","victim_champion":"Vayne"}',
  ...over,
});

const sample = (over: Partial<SampleRow> = {}): SampleRow => ({
  id: 1,
  recording_id: 1,
  game_time_s: 0,
  video_time_s: 20,
  our_team: null,
  gold_diff: null,
  kill_diff: null,
  cs_diff: null,
  our_gold: null,
  our_level: null,
  ...over,
});

describe("toMarker", () => {
  it("carries both clocks, the parsed payload and the row", () => {
    const row = marker();
    const m = toMarker(row);
    expect([m.kind, m.videoTimeS, m.gameTimeS]).toEqual(["kill", 80, 60]);
    expect(markerLabel(m)).toBe("Killed Vayne");
    expect(m.row).toBe(row);
  });

  it("reads a payload that is no object as an empty one", () => {
    for (const payload_json of ["not json", "null", "[1]", "3"]) {
      expect(toMarker(marker({ payload_json })).payload, payload_json).toEqual({});
    }
  });
});

describe("toAdvantage and toOwn", () => {
  it("reads each metric's own column, and keeps null as null", () => {
    const row = sample({ gold_diff: -5, kill_diff: 2, our_gold: 450, our_level: 11 });
    expect(toAdvantage([row])).toEqual([{ videoTimeS: 20, gold: -5, kills: 2, cs: null }]);
    expect(toOwn([row])).toEqual([{ videoTimeS: 20, gold: 450, cs: null, level: 11 }]);
  });
});

describe("ourSide", () => {
  it("maps ORDER to blue and CHAOS to red", () => {
    expect(ourSide([sample({ our_team: "ORDER" })])).toBe("blue");
    expect(ourSide([sample({ our_team: "CHAOS" })])).toBe("red");
  });

  it("is null when no sample knows, or the name is not a side", () => {
    expect(ourSide([])).toBeNull();
    expect(ourSide([sample()])).toBeNull();
    expect(ourSide([sample({ our_team: "NEUTRAL" })])).toBeNull();
  });

  it("takes the first sample that has one", () => {
    expect(ourSide([sample(), sample({ our_team: "CHAOS" })])).toBe("red");
  });
});

describe("the gold curve", () => {
  const FILE_END_S = 170;
  // As the daemon stores it: a row at the video's first second, one a minute,
  // and the match timeline's last frame, which is the game's end. The live
  // samples stop at the last poll before that.
  const gold = (game_time_s: number, gold_diff: number) =>
    sample({ game_time_s, video_time_s: game_time_s - 0.4, gold_diff, our_team: "ORDER" });
  const live = Array.from({ length: 160 }, (_, i) =>
    sample({ game_time_s: i + 1, video_time_s: i + 0.6, kill_diff: 0, our_team: "ORDER" }),
  );
  const xs = (samples: SampleRow[], fileEnd: number) => {
    const window = viewingWindow(measureGameStart(samples), measureGameEnd(samples), fileEnd);
    const view = graphView(toAdvantage(samples), [], "gold", "blue", window, windowFraction);
    if (view.kind !== "curve") throw new Error(view.kind);
    return [...view.line.matchAll(/[ML]([\d.]+) /g)].map((m) => Number(m[1]));
  };

  it("starts at the timeline's left edge and ends at its right one", () => {
    const rows = [gold(0.4, 1), gold(60, 100), gold(120, 300), gold(161, 500), ...live];
    const line = xs(rows, FILE_END_S);
    expect(line[0]).toBe(0);
    expect(line[line.length - 1]).toBe(1000);
  });

  it("still reaches the right edge when the recording stopped before the game did", () => {
    const rows = [
      gold(0.4, 1),
      gold(60, 100),
      gold(120, 300),
      gold(161, 500),
      ...live.slice(0, 140),
    ];
    const line = xs(rows, 141);
    expect(line[line.length - 1]).toBe(1000);
  });
});
