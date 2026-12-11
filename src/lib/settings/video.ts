/**
 * The video quality levels the Capture section shows. The bitrates are the
 * encoder's, set in Rust (`recorder::video::params`); each side's test pins 5,
 * 8 and 12 Mbps.
 */

import type { VideoQualityPref } from "../../prefs";

export interface VideoLevel {
  value: VideoQualityPref;
  label: string;
  mbps: number;
}

export const VIDEO_LEVELS: VideoLevel[] = [
  { value: "smaller", label: "Smaller", mbps: 5 },
  { value: "standard", label: "Standard", mbps: 8 },
  { value: "sharper", label: "Sharper", mbps: 12 },
];

/** What the setting is when nothing is stored (`DEFAULT_PREFS.videoQuality`). */
export const DEFAULT_VIDEO_LEVEL: VideoQualityPref = "standard";

// One 160 kbps AAC track, which is what the default Game preset writes.
const AUDIO_BITS_PER_S = 160_000;
const THIRTY_MINUTES_S = 30 * 60;

/**
 * The size of a thirty-minute game, in decimal gigabytes to one decimal: the
 * video at `mbps` plus one audio track. Each further track adds about 0.036 GB;
 * container overhead and an encoder running under its target are ignored.
 */
export function thirtyMinuteGb(mbps: number): string {
  const bytes = ((mbps * 1_000_000 + AUDIO_BITS_PER_S) * THIRTY_MINUTES_S) / 8;
  return `${(bytes / 1e9).toFixed(1)} GB`;
}
