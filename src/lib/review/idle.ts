/**
 * Whether the player's controls show. Pure: `Player` gathers what is going on,
 * times the activity and acts on the answer.
 */

/** How long the controls stay after the last pointer movement or player key. */
export const HIDE_AFTER_MS = 2000;

/** What is going on in the player, as far as its controls are concerned. */
export interface ControlsUse {
  paused: boolean;
  /** A scrub is held, on the bar or on the timeline. */
  scrubbing: boolean;
  /** The speed and track menu is open. */
  menuOpen: boolean;
  /** The key help is open. */
  helpOpen: boolean;
  /** The pointer is on the controls. */
  pointerOver: boolean;
  /** Focus is on one of the controls. */
  focusInside: boolean;
  /** The player shows a video error. */
  failed: boolean;
}

/** Any one of these keeps the controls up for as long as it lasts. */
export function inUse(use: ControlsUse): boolean {
  return (
    use.paused ||
    use.scrubbing ||
    use.menuOpen ||
    use.helpOpen ||
    use.pointerOver ||
    use.focusInside
  );
}

/**
 * A video error outranks every reason to show them: there is nothing to
 * control, and they would be drawn over the message a person has to read.
 */
export function controlsShow(use: ControlsUse, sinceActivityMs: number): boolean {
  if (use.failed) return false;
  return inUse(use) || sinceActivityMs < HIDE_AFTER_MS;
}
