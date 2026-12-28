/**
 * What the app bar's client pill, its hover card and the status bar's recorder
 * zone say.
 *
 * Pure: `status.svelte.ts` polls, `stores/client.svelte.ts` holds the raw
 * answers, and this turns them into words. The raw values are the LCU's own
 * spellings (`ChampSelect`, `WaitingForStats`) and are never shown as they
 * are; a phase this does not know is split into words rather than printed.
 *
 * **The pill shows the account and nothing else.** What the recorder is doing
 * is `recorderStatus`'s, in the status bar, and the client's phase is the
 * card's "Phase" row. The card's Kage account row is worded here too.
 */

import { formatClock, formatRelative, formatTime } from "../../format";
import type { GameState, LcuStatus, RecordingRow } from "../../types";
import type { CloudStatus } from "../contract/types";

/** The pill's colour, which the stylesheet reads from `data-tone`. */
export type ClientTone = "checking" | "closed" | "online" | "error";

/** What sits at the pill's left: the League glyph, a dot, or a spinner. */
export type ClientGlyph = "league" | "dot" | "spin";

export interface ClientPill {
  tone: ClientTone;
  glyph: ClientGlyph;
  label: string;
  /** The Riot ID's tag, drawn quieter after the label. */
  detail: string | null;
}

/** The hover card's "Phase" row, which has room to say more. */
const PHASES: Record<string, string> = {
  None: "In the client",
  Lobby: "In a lobby",
  Matchmaking: "Searching for a match",
  CheckedIntoTournament: "Checked into a tournament",
  ReadyCheck: "Accept or decline",
  ChampSelect: "Champion select",
  GameStart: "Loading screen",
  FailedToLaunch: "The game failed to launch",
  InProgress: "In game",
  Reconnect: "Reconnect available",
  WaitingForStats: "Waiting for stats",
  PreEndOfGame: "Honor and progression",
  EndOfGame: "Post-game lobby",
  TerminatedInError: "The game ended in an error",
};

/**
 * The phase as the backend spells it, unwrapped.
 *
 * The daemon formats `GameflowPhase` with `{:?}`, so a phase Rust has no
 * variant for arrives as `Unknown("Something")`. The quotes and the wrapper
 * are Rust's, not the client's, and are dropped here.
 */
export function rawPhase(phase: string | null): string | null {
  if (phase === null) return null;
  const unknown = /^Unknown\("(.*)"\)$/.exec(phase);
  return unknown ? unknown[1] : phase;
}

/** `TerminatedInError` → `Terminated in error`. */
export function splitWords(value: string): string {
  const words = value
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .replace(/([A-Z]+)([A-Z][a-z])/g, "$1 $2")
    .replace(/[_-]+/g, " ")
    .trim()
    .toLowerCase();
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** The card's "Phase" row. */
export function phaseLabel(phase: string | null): string {
  const raw = rawPhase(phase);
  if (raw === null) return "Unknown";
  return PHASES[raw] ?? (splitWords(raw) || "Unknown");
}

/** A Riot ID split at its tag, so the tag can be drawn quieter. */
export function splitRiotId(summoner: string | null): { name: string; tag: string | null } | null {
  // The LCU sends an empty string, not null, before it knows who we are.
  if (!summoner) return null;
  const at = summoner.lastIndexOf("#");
  if (at <= 0) return { name: summoner, tag: null };
  return { name: summoner.slice(0, at), tag: summoner.slice(at + 1) || null };
}

/** The pill: the account when there is one, otherwise why there is not. */
export function clientPill(lcu: LcuStatus | null, failed = false): ClientPill {
  if (failed) return { tone: "error", glyph: "dot", label: "Status unavailable", detail: null };
  if (lcu === null) {
    return { tone: "checking", glyph: "spin", label: "Checking client…", detail: null };
  }
  if (lcu.error) return { tone: "error", glyph: "dot", label: "Can't reach client", detail: null };
  if (!lcu.connected) return { tone: "closed", glyph: "dot", label: "League closed", detail: null };
  const id = splitRiotId(lcu.summoner);
  if (!id) return { tone: "online", glyph: "league", label: "Connected", detail: null };
  return { tone: "online", glyph: "league", label: id.name, detail: id.tag ? `#${id.tag}` : null };
}

/** The steps of the card's progress track. */
export const PHASE_STEPS = ["Lobby", "Queue", "Select", "In game", "Post"] as const;

const STEP_OF: Record<string, number> = {
  Lobby: 0,
  Matchmaking: 1,
  CheckedIntoTournament: 1,
  ReadyCheck: 1,
  ChampSelect: 2,
  GameStart: 3,
  InProgress: 3,
  Reconnect: 3,
  WaitingForStats: 4,
  PreEndOfGame: 4,
  EndOfGame: 4,
};

/**
 * Which step of the track is lit, or `null` to leave the track out: in the
 * client's home screen, or in a phase that is not on the way to a game.
 */
export function phaseStep(lcu: LcuStatus | null): number | null {
  if (!lcu?.connected) return null;
  const raw = rawPhase(lcu.phase);
  return raw === null ? null : (STEP_OF[raw] ?? null);
}

export type RecorderTone = "ok" | "busy" | "recording" | "warn";

/**
 * The card's "Recorder" row: **Ready**, unless there is something to say.
 *
 * `daemon` is the pipe's state (`stores/daemon.svelte.ts`); anything but
 * `connected` means this window cannot see the recorder at all. `problem`
 * and `software` are `settings/capture.ts`'s `refusalNote` and
 * `softwareNote`, passed in already decided so the rule lives in one place.
 */
export function recorderLine(
  game: GameState | null,
  elapsedS: number | null,
  daemon: string | undefined,
  capture: { problem: string | null; software: string | null } | null,
): { tone: RecorderTone; text: string; title: string | null } {
  if (daemon === "reconnecting") {
    return { tone: "warn", text: "Not running", title: "Reconnecting to the recorder" };
  }
  if (daemon === "library") {
    return { tone: "warn", text: "Not running", title: "The library could not be opened" };
  }
  if (daemon === "skewed") {
    return { tone: "warn", text: "Restart needed", title: "This window and the recorder differ" };
  }
  if (game === "Recording") {
    const clock = elapsedS === null ? "" : ` · ${formatTime(elapsedS)}`;
    return { tone: "recording", text: `Recording${clock}`, title: null };
  }
  if (game === "Finalizing") return { tone: "busy", text: "Saving…", title: null };
  if (capture?.problem) return { tone: "warn", text: "Can't record", title: capture.problem };
  if (capture?.software)
    return { tone: "warn", text: "Software encoding", title: capture.software };
  return { tone: "ok", text: "Ready", title: null };
}

export interface RecorderStatus {
  tone: "idle" | "recording" | "saving" | "warn";
  glyph: "dot" | "spin";
  label: string;
  /** The running time while recording, in tabular figures. */
  clock: string | null;
  title: string | null;
}

/**
 * The status bar's left zone: what the recorder is doing, in a few words.
 *
 * The same facts as `recorderLine`, worded for a bar that always shows them:
 * "Waiting for a game" where the card says "Ready".
 */
export function recorderStatus(
  game: GameState | null,
  elapsedS: number | null,
  daemon: string | undefined,
  failed: boolean,
  capture: { problem: string | null; software: string | null } | null,
): RecorderStatus {
  const none = { glyph: "dot", clock: null, title: null } as const;
  const lost = () => {
    const line = recorderLine(game, elapsedS, daemon, capture);
    return { ...none, tone: "warn" as const, label: line.text, title: line.title };
  };
  // Before `failed`: the status poll goes over the same pipe, so it fails
  // while no recorder runs.
  if (daemon === "library") return lost();
  if (failed) return { ...none, tone: "warn", label: "Status unavailable" };
  if (daemon === "reconnecting" || daemon === "skewed") return lost();
  if (game === "Recording") {
    return {
      ...none,
      tone: "recording",
      label: "Recording",
      clock: elapsedS === null ? null : formatClock(elapsedS),
    };
  }
  if (game === "Finalizing") {
    return { ...none, tone: "saving", glyph: "spin", label: "Saving recording…" };
  }
  if (capture?.problem) {
    return { ...none, tone: "warn", label: "Can't record", title: capture.problem };
  }
  return { ...none, tone: "idle", label: "Waiting for a game" };
}

/** The card's "Last saved" row: champion, result and when, never a path. */
export function lastSavedLine(rows: readonly RecordingRow[]): string | null {
  let newest: RecordingRow | null = null;
  for (const row of rows) {
    if (newest === null || row.started_at > newest.started_at) newest = row;
  }
  if (newest === null) return null;
  const parts = [newest.champion ?? "Recording"];
  if (newest.win !== null) parts.push(newest.win ? "Win" : "Loss");
  parts.push(formatRelative(newest.started_at));
  return parts.join(" · ");
}

/** The client card's Kage account row: some text, and the button beside it. */
export interface KageAccountRow {
  text: string | null;
  action: "Manage" | "Link to Kage" | null;
}

/**
 * The card's Kage account row, from the cloud store's status as it stands.
 *
 * It only reads what the store already holds. Before the daemon has answered
 * (`null`) the card claims neither state and offers no button. A linked
 * account stays linked when the server could not be asked (`status.error`).
 * The button says "Link to Kage", not "Sign in", because it links this PC and
 * signs nothing in. The display name comes from the server: the caller
 * interpolates it as text.
 */
export function kageAccountRow(status: CloudStatus | null): KageAccountRow {
  if (status === null) return { text: "Not known yet", action: null };
  if (status.linked) return { text: status.display_name?.trim() || "Linked", action: "Manage" };
  return { text: null, action: "Link to Kage" };
}
