import { describe, expect, it } from "vitest";
import type { MarkerRow } from "../../types";
import type { Note } from "../contract/types";
import { videoAt } from "./clock";
import { NOTE_KINDS, noteStampMs, noteStyle, placeNotes } from "./notes";

function note(id: number, ts_ms: number, created_at = id): Note {
  return { id, game_id: 1, ts_ms, kind: "note", body: `n${id}`, created_at };
}

const marker = (game_time_s: number, video_time_s: number) =>
  ({
    id: 0,
    recording_id: 1,
    game_time_s,
    video_time_s,
    kind: "kill",
    payload_json: "{}",
  }) as MarkerRow;

describe("placeNotes", () => {
  it("places game-time notes in the recording through the markers", () => {
    const placed = placeNotes([note(1, 396_000)], null, [marker(60, 68)], []);
    expect(placed[0]?.videoTimeS).toBe(404);
  });

  it("uses the stored offset when nothing is clocked", () => {
    expect(placeNotes([note(1, 120_000)], -8000, [], [])[0]?.videoTimeS).toBe(128);
  });

  it("orders by position, then by when each note was made", () => {
    const placed = placeNotes(
      [note(1, 90_000, 5), note(2, 30_000), note(3, 90_000, 1)],
      null,
      [],
      [],
    );
    expect(placed.map((p) => p.note.id)).toEqual([2, 3, 1]);
  });
});

describe("noteStyle", () => {
  it("styles every kind, with the neutral default first in the picker", () => {
    expect(NOTE_KINDS[0]).toBe("note");
    for (const kind of NOTE_KINDS) expect(noteStyle(kind).label).not.toBe("");
  });

  it("tells the kinds apart by icon and label, in one neutral tint", () => {
    const styles = NOTE_KINDS.map((k) => noteStyle(k));
    expect(new Set(styles.map((s) => s.icon)).size).toBe(NOTE_KINDS.length);
    expect(new Set(styles.map((s) => s.label)).size).toBe(NOTE_KINDS.length);
    for (const s of styles) expect(s.tint).toBe("text-2");
  });
});

describe("noteStampMs", () => {
  it("is the video time, in ms, for a recording nothing clocked", () => {
    expect(noteStampMs(12.3456, null, [], [])).toBe(12346);
  });

  it("reads back through videoAt to where it was made", () => {
    const markers = [marker(100, 130)];
    const ms = noteStampMs(150, null, markers, []);
    expect(videoAt(ms / 1000, null, markers)).toBeCloseTo(150, 2);
  });

  it("uses the stored offset when nothing clocks the recording", () => {
    expect(noteStampMs(30, 5000, [], [])).toBe(35000);
  });
});
