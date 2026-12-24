/**
 * Which key does what in the review player.
 *
 * The decision (`hotkeyAction`) is pure, and separate from acting on it, which
 * is what makes the guards testable; they are the part that has already been
 * got wrong once. `listenForHotkeys` is the thin wrapper that touches the
 * document and acts on the decision.
 *
 * **These are the only marker navigation available in fullscreen.** The rich
 * timeline lives outside `.player-wrap`, so it is not rendered there.
 */

export type HotkeyAction =
  | "togglePlay"
  | "seekForward"
  | "seekBack"
  | "toggleFullscreen"
  | "toggleMute"
  | "nextMarker"
  | "prevMarker"
  | "nextDeath"
  | "prevDeath"
  | "toggleRail"
  | "noteAtPlayhead"
  | "leaveField"
  | "closeMenu"
  | "toggleHelp";

/** What the page is doing, as far as a keystroke is concerned. */
export interface HotkeyContext {
  /** Whether the review view is the one showing. */
  reviewOpen: boolean;
  /** Focus is in an `<input>` or `<textarea>`. */
  typing: boolean;
  /** Focus is on a control that does something of its own with Space. */
  onFormControl: boolean;
  /** Focus is on a control that does something of its own with the arrows. */
  onArrowControl: boolean;
  /** The speed and track menu is open. */
  menuOpen: boolean;
  /** The key help is open. */
  helpOpen: boolean;
  /** Focus is on an `<option>` of an open select list. */
  inOptionList: boolean;
}

/**
 * Whether the focused element does something of its own with Space, which is
 * what `HotkeyContext.onFormControl` asks.
 *
 * A button or a select does, **unless it is marked `data-space-plays`**. The
 * timeline's markers and note pins are buttons so that a click reaches them.
 * A pointer press lets go of one (`pressedByPointer`), but one reached with
 * Tab is focused, and Space then would press the marker again: the playhead
 * would snap back to it instead of the video playing on. Enter still presses
 * one, which is the keyboard's way to seek there.
 */
export function ownsSpace(active: Element | null): boolean {
  if (!active || (active.tagName !== "BUTTON" && active.tagName !== "SELECT")) return false;
  return !(active as HTMLElement).dataset.spacePlays;
}

/**
 * Whether a click came from a pointer rather than from Enter or Space, which
 * raise a click with a `detail` of 0. A button pressed by a pointer should let
 * go of focus, so the next key does not draw a focus ring round it.
 */
export function pressedByPointer(e: MouseEvent): boolean {
  return e.detail > 0;
}

/** How far the arrow keys seek. */
export const SEEK_STEP_S = 5;

/**
 * The action a key should trigger, or null to let it through.
 *
 * Null means "not ours": the caller must not `preventDefault` on it.
 */
export function hotkeyAction(key: string, ctx: HotkeyContext, ctrl = false): HotkeyAction | null {
  if (!ctx.reviewOpen) return null;

  // **The key help is a dialog, so the player behind it is out of reach.** Its
  // own key still closes it; Escape is the dialog's.
  if (ctx.helpOpen) return key === "?" ? "toggleHelp" : null;

  // **An open select list owns the keyboard.** With `appearance: base-select`
  // focus moves onto an `<option>` while the list is open, not the `<select>`,
  // so Space chooses, letters type ahead and Escape closes it. Answering any
  // of them, Escape included, would play, mute or `preventDefault` the key
  // away from the list.
  if (ctx.inOptionList) return null;

  // **The two keys that work while typing**, so notes can be written without
  // reaching for the mouse. Ctrl+Space plays and pauses from inside a field,
  // where plain Space is a space. Escape hands focus back to the player,
  // after which every other key here answers again.
  if (key === " " && ctrl) return "togglePlay";
  if (ctx.typing) return key === "Escape" ? "leaveField" : null;

  // **Space is the browser's own way to press a focused button or open a
  // focused select**, so stealing it would break every control in the row the
  // moment one had focus.
  if (key === " " && ctx.onFormControl) return null;

  // **Arrows are not.** A `<button>` ignores them entirely, so waving them off
  // for any focused button bought nothing and cost everything: clicking a
  // timeline glyph, which *is* a button, left it focused and killed seeking
  // until you happened to click somewhere else. A `<select>` does use them,
  // and a focused `<input>` is already out by `typing`, which is what keeps
  // the volume slider's own arrow handling.
  if (key.startsWith("Arrow") && ctx.onArrowControl) return null;

  switch (key) {
    case " ":
      return "togglePlay";
    case "ArrowRight":
      return "seekForward";
    case "ArrowLeft":
      return "seekBack";
    case "f":
      return "toggleFullscreen";
    case "m":
      return "toggleMute";
    case "]":
      return "nextMarker";
    case "[":
      return "prevMarker";
    case "d":
      return "prevDeath";
    case "D":
      return "nextDeath";
    case "t":
      return "toggleRail";
    case "n":
      return "noteAtPlayhead";
    case "Escape":
      // **Guarded on the menu being open** so this never shadows the user
      // agent's own Escape-exits-fullscreen.
      return ctx.menuOpen ? "closeMenu" : null;
    case "?":
      return "toggleHelp";
    default:
      return null;
  }
}

/** What the key help lists: the keys as they are printed, and what they do. */
export const KEY_HELP: readonly { keys: readonly string[]; does: string }[] = [
  { keys: ["Space"], does: "Play or pause" },
  { keys: ["Ctrl+Space"], does: "Play or pause while typing" },
  { keys: ["←", "→"], does: `Back or forward ${SEEK_STEP_S} seconds` },
  { keys: ["[", "]"], does: "Previous or next event" },
  { keys: ["d", "D"], does: "Previous or next death" },
  { keys: ["n"], does: "Add a note here" },
  { keys: ["Esc"], does: "Leave a text box, or close the menu" },
  { keys: ["t"], does: "Theatre mode" },
  { keys: ["f"], does: "Fullscreen" },
  { keys: ["m"], does: "Mute" },
  { keys: ["?"], does: "Show or hide this list" },
];

/**
 * The context a keystroke is judged in, read from the focused element and the
 * page's own state.
 */
export function hotkeyContext(
  active: Element | null,
  reviewOpen: boolean,
  menuOpen: boolean,
  helpOpen = false,
): HotkeyContext {
  return {
    reviewOpen,
    typing: !!active && (active.tagName === "INPUT" || active.tagName === "TEXTAREA"),
    onFormControl: ownsSpace(active),
    onArrowControl: active?.tagName === "SELECT",
    menuOpen,
    helpOpen,
    inOptionList: active?.tagName === "OPTION" && !!active.closest("select"),
  };
}

/**
 * Listens for keys on `doc` and runs the handler `hotkeyAction` picks, then
 * `onAction`, which is told of every one. Not pure: it touches the document. Returns the function that stops listening.
 *
 * `preventDefault` is called only for a key that has an action, so every other
 * key keeps its default. `state` is read per keystroke, never at setup.
 */
export function listenForHotkeys(
  doc: Document,
  state: () => { reviewOpen: boolean; menuOpen: boolean; helpOpen: boolean },
  handlers: Record<HotkeyAction, () => void>,
  onAction: () => void = () => {},
): () => void {
  function onKey(e: KeyboardEvent) {
    const { reviewOpen, menuOpen, helpOpen } = state();
    const action = hotkeyAction(
      e.key,
      hotkeyContext(doc.activeElement, reviewOpen, menuOpen, helpOpen),
      e.ctrlKey,
    );
    if (action === null) return;
    e.preventDefault();
    handlers[action]();
    onAction();
  }
  doc.addEventListener("keydown", onKey);
  return () => doc.removeEventListener("keydown", onKey);
}
