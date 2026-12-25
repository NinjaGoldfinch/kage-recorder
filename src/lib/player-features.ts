import type { PlayerFeatureMarks } from "kage-ui";

/**
 * Which of `kage-ui`'s player features this app's review page has.
 *
 * Nothing reads this at run time: it is a record for people and the type
 * checker, which fails when a feature has no mark or an unknown id is given.
 */
export const PLAYER_MARKS = {
  timeline: "on",
  "event-dots": "on",
  "event-list": "on",
  "event-filter": "on",
  "event-bursts": "on",
  "event-jumps": "on",
  "key-help": "on",
  scoreboard: "on",
  "playback-speed": "on",
  "hiding-controls": "on",
  "opens-at-game": "on",
  "volume-memory": "not built",
  "loading-sign": { off: "the file is local" },
  "link-to-moment": "not built",
  "theatre-mode": "on",
  "timed-notes": "on",
  "audio-tracks": "on",
} satisfies PlayerFeatureMarks;
