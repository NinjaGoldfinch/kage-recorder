/**
 * Which state events the Fake server panel's game buttons send.
 *
 * They go through the same `dev_dispatch_state_event` the Simulate panel uses,
 * so there is one way to move the supervisor and no second way to record. Pure,
 * so the choice for each supervisor state can be tested without a portal.
 */

import type { GameState } from "../../dev/types";

export type DispatchEvent = Record<string, unknown>;

export interface GameEvents {
  /** In the order to send them. Empty when `refusal` is set. */
  events: DispatchEvent[];
  refusal: string | null;
}

/** Champion select: the upload queue counts it as a game, and it does not start the recorder. */
const CHAMP_SELECT: DispatchEvent = { kind: "gameflow_phase", phase: "ChampSelect" };
const CLIENT_OPENED: DispatchEvent = { kind: "lockfile_present" };
const END_OF_GAME: DispatchEvent = { kind: "gameflow_phase", phase: "EndOfGame" };

/**
 * Start a game as far as the upload queue is concerned.
 *
 * From Idle the client has to open first, or the phase has nothing to attach
 * to. A recording already under way is left alone: this does not start one,
 * and sending a phase into it would change what is really being recorded.
 */
export function startGameEvents(state: GameState | string): GameEvents {
  switch (state) {
    case "Idle":
      return { events: [CLIENT_OPENED, CHAMP_SELECT], refusal: null };
    case "ClientRunning":
    case "WaitingForGame":
      return { events: [CHAMP_SELECT], refusal: null };
    default:
      return {
        events: [],
        refusal: `The supervisor is ${state}: a game is already being handled. Use Simulate to move it.`,
      };
  }
}

/** End the game: the phase after it, which lets a paused upload go on. */
export function endGameEvents(): GameEvents {
  return { events: [END_OF_GAME], refusal: null };
}

/** A part number from a text field: blank is "the next part to arrive". */
export function parsePart(text: string): { part: number | null } | { error: string } {
  const trimmed = text.trim();
  if (trimmed === "") return { part: null };
  if (!/^\d+$/.test(trimmed) || Number(trimmed) < 1) {
    return { error: "A part number is a whole number from 1, or blank for the next part." };
  }
  return { part: Number(trimmed) };
}
