/**
 * Timed notes: what each kind looks like, and where a note
 * sits in the recording.
 *
 * A note is stored in game time (`Note.ts_ms`), because it belongs to the game
 * and outlives the recording. The player works in video time, so every note
 * is placed once, here, through the same clock mapping that stamps it
 * (`review/clock.ts`), and everything that draws notes reads the placed form.
 */

import type { MarkerRow, SampleRow } from "../../types";
import type { Note, NoteKind } from "../contract/types";
import type { IconKey, TintKey } from "../timeline/markers";
import { noteTimeAt, videoAt } from "./clock";

export interface NoteStyle {
  label: string;
  icon: IconKey;
  /**
   * A ninja-design token by name. Every kind is neutral and the icon and label
   * tell them apart, so a later change touches this one table.
   */
  tint: TintKey;
}

/** In the order the kind picker lists them: the neutral default first. */
export const NOTE_KINDS: readonly NoteKind[] = ["note", "mistake", "good", "question", "takeaway"];

const NOTE_STYLE: Record<NoteKind, NoteStyle> = {
  note: { label: "Note", icon: "pencil", tint: "text-2" },
  mistake: { label: "Mistake", icon: "x", tint: "text-2" },
  good: { label: "Good", icon: "check", tint: "text-2" },
  question: { label: "Question", icon: "circle-question-mark", tint: "text-2" },
  takeaway: { label: "Takeaway", icon: "lightbulb", tint: "text-2" },
};

export function noteStyle(kind: NoteKind): NoteStyle {
  return NOTE_STYLE[kind];
}

/** A note with the recording position it plays at. */
export interface PlacedNote {
  note: Note;
  videoTimeS: number;
}

/**
 * Every note at its position in the recording, in playback order. Ties keep
 * the order the notes were made in.
 */
export function placeNotes(
  notes: readonly Note[],
  recordingOffsetMs: number | null,
  markers: readonly MarkerRow[],
  samples: readonly SampleRow[],
): PlacedNote[] {
  return notes
    .map((note) => ({
      note,
      videoTimeS: videoAt(note.ts_ms / 1000, recordingOffsetMs, markers, samples),
    }))
    .sort((a, b) => a.videoTimeS - b.videoTimeS || a.note.created_at - b.note.created_at);
}

/**
 * The game time, in ms, a note made at `videoTimeS` is stamped with.
 *
 * `noteTimeAt` is the game clock where the player is, or the stored offset,
 * or the video time for a recording nothing clocked. `placeNotes` reads it
 * back through the same mapping.
 */
export function noteStampMs(
  videoTimeS: number,
  recordingOffsetMs: number | null,
  markers: readonly MarkerRow[],
  samples: readonly SampleRow[],
): number {
  return Math.round(noteTimeAt(videoTimeS, recordingOffsetMs, markers, samples) * 1000);
}
