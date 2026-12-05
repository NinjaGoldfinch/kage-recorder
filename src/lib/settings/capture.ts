/**
 * What the capture row says.
 *
 * Pure, so the wording is tested without mounting anything. Every string the
 * daemon supplies (a reason, the live backend's name) is rendered by
 * interpolation in `Advanced.svelte`, never as markup.
 */

import type { CaptureStatus } from "../contract/types";

/**
 * The notice for the backend's software fallback, or `null`.
 *
 * DEVELOPMENT.md §2.4: the backend encodes with Microsoft's software H.264
 * encoder when no usable hardware one exists, and that is allowed only if it
 * is never silent. The log and the recording's diagnostics carry the encoder
 * and the reason; this is the part a user sees. Driven by the daemon's field,
 * not by reading `active`, whose wording is free to change, but the reason is
 * the one `active` gives: the notice once said "no usable hardware encoder"
 * under a line saying software had been forced (#296).
 */
export function softwareNote(status: CaptureStatus): string | null {
  const reason = status.software_encoding?.trim().replace(/\.+$/, "");
  if (!reason) return null;
  return (
    `Recording is encoding video in software, because ${reason}. ` +
    "It uses noticeably more CPU than a graphics card's encoder, " +
    "which can cost frame rate in game."
  );
}

/**
 * The warning for a machine the backend cannot run on, or `null`.
 *
 * The daemon then holds a recorder that refuses every game, and nothing is
 * being recorded at all. That is worth more than a line of small print to
 * say, and the daemon's reason says what would change it.
 */
export function refusalNote(status: CaptureStatus): string | null {
  const reason = status.unavailable?.trim().replace(/\.+$/, "");
  if (!reason) return null;
  return `Nothing will be recorded: ${reason}.`;
}
