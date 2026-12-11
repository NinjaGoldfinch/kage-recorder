/**
 * The three rating controls, and the tone each answer carries.
 *
 * The tone is a hook (`data-tone`), not a colour: a good answer is "good", a
 * middling one "mid" and a bad one "bad", whatever the word is. What a lit
 * answer looks like is `RatingControl`'s decision, from the answer's value:
 * Win and Loss keep the result colours and the rest are the current item.
 */

import type { GameResult, LaneRating, MentalRating } from "../contract/types";

export type Tone = "good" | "mid" | "bad";

export interface Choice<T extends string> {
  value: T;
  label: string;
  tone: Tone;
}

export const GAME_CHOICES: Choice<GameResult>[] = [
  { value: "win", label: "Win", tone: "good" },
  { value: "loss", label: "Loss", tone: "bad" },
];

export const LANE_CHOICES: Choice<LaneRating>[] = [
  { value: "win", label: "Win", tone: "good" },
  { value: "neutral", label: "Neutral", tone: "mid" },
  { value: "loss", label: "Loss", tone: "bad" },
];

export const MENTAL_CHOICES: Choice<MentalRating>[] = [
  { value: "good", label: "Good", tone: "good" },
  { value: "neutral", label: "Neutral", tone: "mid" },
  { value: "bad", label: "Bad", tone: "bad" },
];

/**
 * The next value when a choice is clicked: the choice, or nothing if it was
 * already chosen. Clicking the lit button again is how a rating is unset.
 */
export function toggle<T extends string>(current: T | null, clicked: T): T | null {
  return current === clicked ? null : clicked;
}
