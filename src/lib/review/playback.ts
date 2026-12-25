/**
 * What went wrong with a file, and what the recording claims is in it.
 *
 * The error text in particular is the app's only diagnosis of a file it
 * cannot play.
 */

import type { AudioLayout } from "../../types";

/**
 * The per-recording track layout, as stored by the recorder.
 *
 * `null` for anything we did not record: a rescan-imported file, or a VOD made
 * before multi-track audio existed. **Parse failures are treated the same
 * way**, because an unreadable layout is an unknown one, and the picker hides
 * rather than guessing at a file's contents.
 */
export function parseAudioLayout(json: string | null): AudioLayout | null {
  if (!json) return null;
  try {
    const parsed = JSON.parse(json) as AudioLayout;
    return Array.isArray(parsed?.tracks) ? parsed : null;
  } catch {
    return null;
  }
}

/**
 * Whether the stem picker is worth showing.
 *
 * Fewer than two tracks is nothing to choose between, and so is a layout we
 * do not have.
 */
export function hasStems(layout: AudioLayout | null): boolean {
  return (layout?.tracks.length ?? 0) >= 2;
}

export interface VideoErrorReport {
  message: string;
  /** The technical half, for someone reporting it. */
  detail: string;
}

const TO_H264 = "Convert it to H.264: ffmpeg -i in.mp4 -c:v libx264 -c:a aac out.mp4";

/**
 * What to say for each `MediaError` code. A decode error and an unreachable
 * file are different problems with different fixes, and the wording of 3 and 4
 * says which half of "it didn't play" failed.
 *
 * Both name H.265/HEVC: an unsupported codec inside an otherwise valid mp4 is
 * the common cause, many capture tools (ShadowPlay, some phones) default to
 * it, and WebView2 cannot be relied on to decode it.
 */
const MEDIA_ERROR_MESSAGES: Record<number, string> = {
  1: "Loading the video was stopped before it finished. Open the recording again.",
  2: "The video file couldn't be read. It may have been moved or changed, or its drive disconnected. Check the drive, then open the recording again.",
  3: `The video couldn't be played: the file opened, but its video couldn't be decoded. It is probably H.265/HEVC. ${TO_H264}`,
  4: `The video couldn't be played: the file is missing or its format isn't supported. If the file is there, it is probably H.265/HEVC. ${TO_H264}`,
};

const UNKNOWN_ERROR =
  "The video couldn't be played, and the player gave no reason. Open the recording again.";

/** Why a recording would not play, in the most specific terms available. */
export function videoErrorReport(
  code: number | null,
  errorMessage: string | null,
  src: string,
  path: string | null,
): VideoErrorReport {
  // WebView2's `<video>` has no Matroska demuxer, so an .mkv fails however
  // valid its contents are, whatever the code. .mkv is OBS's default output.
  const message = path?.toLowerCase().endsWith(".mkv")
    ? "This is an .mkv file. The player can't open Matroska video. Convert it without losing quality: ffmpeg -i in.mkv -c copy out.mp4"
    : ((code === null ? undefined : MEDIA_ERROR_MESSAGES[code]) ?? UNKNOWN_ERROR);

  const parts: string[] = [];
  if (code !== null) parts.push(`code ${code}`);
  if (errorMessage) parts.push(errorMessage);
  parts.push(`src: ${src}`);

  return { message, detail: parts.join(" — ") };
}

/**
 * A video's aspect ratio as the string `--player-ratio` takes, or `null` while
 * it is not known.
 *
 * Zero on an audio-only or still-loading file; a zero here would collapse the
 * player to the `max()` floor.
 */
export function playerRatio(videoWidth: number, videoHeight: number): string | null {
  if (!videoWidth || !videoHeight) return null;
  return String(videoWidth / videoHeight);
}
