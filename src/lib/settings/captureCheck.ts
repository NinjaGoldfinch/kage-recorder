/**
 * What the capture check's report says, as text and tone. Pure: the card
 * interpolates what this returns and never builds markup from the report.
 */

import type { CaptureCheckReport, PartState } from "../contract/types";
import { VIDEO_LEVELS } from "./video";

const PRESET_NAMES: Record<string, string> = {
  game: "Game",
  game_mic: "Game + microphone",
  game_mic_discord: "Game + microphone + Discord",
  desktop: "Everything, game on track 1",
  custom: "Custom",
  unknown: "Game",
};

/** The word beside each state, so colour is never the only signal. */
const STATE_WORDS: Record<PartState, string> = {
  ok: "OK",
  quiet: "Quiet",
  absent: "Not there",
  not_reached: "Not reached",
  problem: "Problem",
};

/** The tone as a text colour: `ok` is a healthy part, `warn` a degraded one. */
const STATE_TONES: Record<PartState, string> = {
  ok: "text-ok",
  quiet: "text-muted",
  absent: "text-muted",
  not_reached: "text-muted",
  problem: "text-warn",
};

export function stateWord(state: PartState): string {
  return STATE_WORDS[state];
}

export function stateTone(state: PartState): string {
  return STATE_TONES[state];
}

/** `20 Aug 2025, 12:00`, in the viewer's time zone. */
export function whenRan(ms: number): string {
  return new Date(ms).toLocaleString("en-GB", {
    day: "numeric",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

/** `Standard, 8 Mbps`: the level the check used and the bitrate it recorded at. */
export function levelLine(report: CaptureCheckReport): string {
  const known = VIDEO_LEVELS.find((level) => level.value === report.level);
  const mbps = report.bitrate_bps / 1_000_000;
  return `${known ? known.label : report.level}, ${mbps} Mbps`;
}

/** The muted line under the verdict: when, which build, the level, the audio. */
export function mutedLine(report: CaptureCheckReport): string {
  const preset = PRESET_NAMES[report.audio_preset] ?? report.audio_preset;
  return [
    whenRan(report.ran_at_ms),
    `Kage ${report.app_version}`,
    levelLine(report),
    `Audio: ${preset}`,
  ].join(" · ");
}

/** The verdict's tone: healthy only when there is no problem. */
export function verdictTone(report: CaptureCheckReport): string {
  return report.parts.some((part) => part.state === "problem") ? "text-warn" : "text-ok";
}
