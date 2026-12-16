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

/**
 * The backend named in words, or `null` when the daemon's line is not one this
 * knows.
 *
 * The structured fields are read first (`unavailable`, `software_encoding`),
 * because they outlive an idle worker. The rest reads the prefix of `active`,
 * which is `recorder/own/status.rs::Status::backend_name` (its test
 * `the_names_the_diagnostics_record` pins the strings) and
 * `recorder/mod.rs`'s `Unavailable::backend_name`. If either is reworded the
 * words fall back to `null`, and the row shows the daemon's line alone.
 *
 * `own (unavailable` comes before `software_encoding`, which is sticky: a
 * machine whose encoder could not be brought up after a software game would
 * otherwise read as software encoding.
 */
export function backendWords(status: CaptureStatus): string | null {
  const active = status.active.trim();
  if (status.unavailable?.trim() || active.startsWith("unavailable (")) {
    return "Cannot record on this PC";
  }
  if (active.startsWith("own (unavailable")) return null;
  if (status.software_encoding?.trim()) return "Windows capture, software encoder";
  if (active.startsWith("own (ready")) return "Windows capture, hardware encoder";
  if (active.startsWith("own (idle")) {
    return "Windows capture. The encoder is chosen when League opens.";
  }
  if (active === "stub") return "No capture (a test build)";
  return null;
}
