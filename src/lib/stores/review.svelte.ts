/**
 * The review session - WS4 task 4.5.
 *
 * What is held here is the *recording*: which one is open, its markers, its
 * samples, and the window they imply. What is deliberately **not** held here
 * is the player: `currentTime`, `paused`, `volume`, the selected track and the
 * fullscreen state all live with the elements that own them, because a
 * `<video>`'s position is not state anything should be diffing. See
 * `review/player.svelte.ts`, which is the imperative island this feeds.
 */

import { HIDDEN_KINDS, type MetricKey, splitByFootage } from "kage-ui";
import { call } from "../../bridge";
import type { MarkerRow, RecordingRow, SampleRow } from "../../types";
import { toMarker } from "../timeline/rows";
import {
  measureGameEnd,
  measureGameStart,
  unreadableAtEnd,
  viewingWindow,
} from "../timeline/window";

let recording = $state<RecordingRow | null>(null);
let markers = $state<MarkerRow[]>([]);
let samples = $state<SampleRow[]>([]);
let metric = $state<MetricKey>("gold");

/**
 * The file's duration, published by the component once `loadedmetadata`
 * fires.
 *
 * It lives here rather than being read off the element on demand because the
 * window depends on it and the window is what the timeline draws against. `0`
 * means "not known yet", which `viewingWindow` turns into an empty window
 * rather than a `NaN` one.
 */
let duration = $state(0);

/**
 * Counts every open. The same recording is opened again once its file settles,
 * and the first open's fetch, made before the trim rebased the times, can land
 * after the second's; the id alone cannot tell them apart.
 */
let openSeq = 0;

export const review = {
  get recording() {
    return recording;
  },
  get markers() {
    return markers;
  },
  /**
   * The markers the review draws: all of them bar the kinds it hides
   * (`HIDDEN_KINDS`). `markers` stays whole, because the game clock and the
   * placing of notes read every marker's two times, and a hidden one is as
   * good a reading as any.
   */
  get shown() {
    return markers.filter((m) => !HIDDEN_KINDS.has(m.kind));
  },
  get samples() {
    return samples;
  },
  get metric() {
    return metric;
  },
  set metric(next: MetricKey) {
    metric = next;
  },
  get duration() {
    return duration;
  },
  /**
   * Where the game sits inside the file. See `lib/timeline/window.ts`.
   *
   * The end is not measured when the poll was unreadable after the last
   * sample (#305): what follows it is game, not the post-game screen.
   */
  get window() {
    const gameEndsAt = unreadableAtEnd(recording?.diagnostics_json)
      ? null
      : measureGameEnd(samples);
    return viewingWindow(measureGameStart(samples), gameEndsAt, duration);
  },
  /**
   * The markers the file reaches, and the ones it does not.
   *
   * Only a recording whose finalize never ran has a second half: see
   * `splitByFootage`. Derived here rather than in the view because both the
   * timeline and the list need the same answer, and it is a fact about the
   * recording rather than about either widget.
   */
  get footage() {
    const { inside, beyond } = splitByFootage(this.shown.map(toMarker), duration);
    return { inside: inside.map((m) => m.row), beyond: beyond.map((m) => m.row) };
  },
  get isOpen() {
    return recording !== null;
  },
};

export function setDuration(seconds: number) {
  duration = Number.isFinite(seconds) ? seconds : 0;
}

/**
 * Opens a recording, and loads its timeline.
 *
 * The row is set first and the markers awaited after, so the player starts
 * loading the file while the two queries are in flight. A failure costs the
 * timeline and not the video: the recording is the thing the user asked for.
 */
export async function openRecording(row: RecordingRow): Promise<void> {
  const seq = ++openSeq;
  recording = row;
  markers = [];
  samples = [];
  duration = 0;

  try {
    const [loadedMarkers, loadedSamples] = await Promise.all([
      call<MarkerRow[]>("get_recording_markers", { recordingId: row.id }),
      call<SampleRow[]>("get_recording_samples", { recordingId: row.id }),
    ]);
    // Discarded if the user has already moved on, or opened this recording
    // again: two opens in quick succession would otherwise race, and the
    // slower query would win.
    if (seq !== openSeq || recording?.id !== row.id) return;
    markers = loadedMarkers;
    samples = loadedSamples;
  } catch (err) {
    console.error("Failed to load timeline data", err);
  }
}

export function closeRecording() {
  recording = null;
  markers = [];
  samples = [];
  duration = 0;
}
