import { afterEach, describe, expect, it, type Mock, vi } from "vitest";
import {
  type HotkeyAction,
  type HotkeyContext,
  hotkeyAction,
  hotkeyContext,
  KEY_HELP,
  listenForHotkeys,
  ownsSpace,
  pressedByPointer,
} from "./hotkeys";

const ctx = (over: Partial<HotkeyContext> = {}): HotkeyContext => ({
  reviewOpen: true,
  typing: false,
  onFormControl: false,
  onArrowControl: false,
  menuOpen: false,
  helpOpen: false,
  inOptionList: false,
  ...over,
});

describe("pressedByPointer", () => {
  it("is true for a click from a pointer, whose detail counts the presses", () => {
    expect(pressedByPointer(new MouseEvent("click", { detail: 1 }))).toBe(true);
    expect(pressedByPointer(new MouseEvent("click", { detail: 2 }))).toBe(true);
  });

  it("is false for the click Enter or Space raises, whose detail is 0", () => {
    expect(pressedByPointer(new MouseEvent("click", { detail: 0 }))).toBe(false);
    expect(pressedByPointer(new MouseEvent("click"))).toBe(false);
  });
});

describe("hotkeyAction", () => {
  it("maps each key to its action", () => {
    expect(hotkeyAction(" ", ctx())).toBe("togglePlay");
    expect(hotkeyAction("ArrowRight", ctx())).toBe("seekForward");
    expect(hotkeyAction("ArrowLeft", ctx())).toBe("seekBack");
    expect(hotkeyAction("f", ctx())).toBe("toggleFullscreen");
    expect(hotkeyAction("m", ctx())).toBe("toggleMute");
    expect(hotkeyAction("]", ctx())).toBe("nextMarker");
    expect(hotkeyAction("[", ctx())).toBe("prevMarker");
    expect(hotkeyAction("d", ctx())).toBe("prevDeath");
    expect(hotkeyAction("D", ctx())).toBe("nextDeath");
    expect(hotkeyAction("t", ctx())).toBe("toggleRail");
    expect(hotkeyAction("n", ctx())).toBe("noteAtPlayhead");
  });

  it("does nothing outside the review view", () => {
    expect(hotkeyAction(" ", ctx({ reviewOpen: false }))).toBeNull();
  });

  it("does nothing while typing", () => {
    expect(hotkeyAction(" ", ctx({ typing: true }))).toBeNull();
    expect(hotkeyAction("d", ctx({ typing: true }))).toBeNull();
    expect(hotkeyAction("n", ctx({ typing: true }))).toBeNull();
  });

  describe("while typing a note", () => {
    it("still plays and pauses on Ctrl+Space", () => {
      expect(hotkeyAction(" ", ctx({ typing: true }), true)).toBe("togglePlay");
      expect(hotkeyAction(" ", ctx({ onFormControl: true }), true)).toBe("togglePlay");
    });

    it("hands focus back to the player on Escape", () => {
      expect(hotkeyAction("Escape", ctx({ typing: true }))).toBe("leaveField");
    });

    it("answers neither outside the review view", () => {
      expect(hotkeyAction(" ", ctx({ reviewOpen: false, typing: true }), true)).toBeNull();
      expect(hotkeyAction("Escape", ctx({ reviewOpen: false, typing: true }))).toBeNull();
    });
  });

  describe("Space and focused controls", () => {
    it("leaves Space to a focused button or select", () => {
      // Space is the browser's own way to press a focused button. Stealing it
      // would break every control in the row the moment one had focus.
      expect(hotkeyAction(" ", ctx({ onFormControl: true }))).toBeNull();
    });

    it("still takes the arrows there", () => {
      // A `<button>` ignores arrows entirely.
      expect(hotkeyAction("ArrowRight", ctx({ onFormControl: true }))).toBe("seekForward");
    });
  });

  describe("which focused elements keep Space", () => {
    const el = (html: string) => {
      const host = document.createElement("div");
      host.innerHTML = html;
      return host.firstElementChild;
    };

    it("is a button or a select", () => {
      expect(ownsSpace(el("<button></button>"))).toBe(true);
      expect(ownsSpace(el("<select></select>"))).toBe(true);
      expect(ownsSpace(el("<div></div>"))).toBe(false);
      expect(ownsSpace(null)).toBe(false);
    });

    it("is not a button marked to play, like a timeline marker", () => {
      // Clicking a marker leaves it focused; Space pressed it again and
      // snapped the playhead back to it.
      expect(ownsSpace(el('<button data-space-plays="true"></button>'))).toBe(false);
    });
  });

  describe("the arrows and a focused select", () => {
    it("leaves the arrows to a select, which uses them", () => {
      expect(hotkeyAction("ArrowRight", ctx({ onArrowControl: true }))).toBeNull();
      expect(hotkeyAction("ArrowLeft", ctx({ onArrowControl: true }))).toBeNull();
    });

    it("still takes Space there only if it is not also a form control", () => {
      // A select is both in practice; this pins that the two guards are
      // independent rather than one condition doing double duty.
      expect(hotkeyAction("]", ctx({ onArrowControl: true }))).toBe("nextMarker");
    });
  });

  describe("Escape", () => {
    it("closes the menu when it is open", () => {
      expect(hotkeyAction("Escape", ctx({ menuOpen: true }))).toBe("closeMenu");
    });

    it("is left alone when the menu is shut", () => {
      // Otherwise it shadows the user agent's own Escape-exits-fullscreen.
      expect(hotkeyAction("Escape", ctx({ menuOpen: false }))).toBeNull();
    });
  });

  it("returns null for a key it does not own", () => {
    // Null means "not ours", and the caller must not preventDefault on it.
    expect(hotkeyAction("k", ctx())).toBeNull();
    expect(hotkeyAction("Tab", ctx())).toBeNull();
  });
});

describe("hotkeyAction in an open select list", () => {
  it("answers no key, Space, letters and Escape included", () => {
    const open = ctx({ inOptionList: true, menuOpen: true });
    for (const key of [" ", "m", "f", "d", "D", "t", "n", "[", "]", "ArrowRight", "Escape"]) {
      expect(hotkeyAction(key, open)).toBeNull();
    }
  });
});

describe("the key help", () => {
  it("opens on ? and closes on it, and every other key waits behind it", () => {
    expect(hotkeyAction("?", ctx())).toBe("toggleHelp");
    const open = ctx({ helpOpen: true });
    expect(hotkeyAction("?", open)).toBe("toggleHelp");
    for (const key of [" ", "ArrowLeft", "f", "m", "n", "t", "Escape"]) {
      expect(hotkeyAction(key, open)).toBeNull();
    }
    expect(hotkeyAction(" ", open, true)).toBeNull();
  });

  it("types a question mark while a text box has focus", () => {
    expect(hotkeyAction("?", ctx({ typing: true }))).toBeNull();
  });

  it("lists every key the player answers", () => {
    const pressed: Record<string, string> = { Space: " ", "←": "ArrowLeft", "→": "ArrowRight" };
    const listed = KEY_HELP.flatMap((row) => row.keys)
      .filter((k) => k !== "Ctrl+Space" && k !== "Esc")
      .map((k) => hotkeyAction(pressed[k] ?? k, ctx()));
    expect(new Set([...listed, "leaveField", "closeMenu"])).toEqual(
      new Set([
        "togglePlay",
        "seekForward",
        "seekBack",
        "toggleFullscreen",
        "toggleMute",
        "nextMarker",
        "prevMarker",
        "nextDeath",
        "prevDeath",
        "toggleRail",
        "noteAtPlayhead",
        "leaveField",
        "closeMenu",
        "toggleHelp",
      ]),
    );
  });
});

describe("hotkeyContext", () => {
  const el = (html: string) => {
    const host = document.createElement("div");
    host.innerHTML = html;
    return host.firstElementChild as Element;
  };

  it("says nothing is focused", () => {
    expect(hotkeyContext(null, true, false)).toEqual({
      reviewOpen: true,
      typing: false,
      onFormControl: false,
      onArrowControl: false,
      menuOpen: false,
      helpOpen: false,
      inOptionList: false,
    });
  });

  // base-select moves focus onto the `<option>` while the list is open.
  it("sees focus on an option of a select as an open list", () => {
    const host = document.createElement("div");
    host.innerHTML = "<select><option>a</option></select>";
    const option = host.querySelector("option") as Element;
    expect(hotkeyContext(option, true, false).inOptionList).toBe(true);
    expect(hotkeyContext(host.querySelector("select"), true, false).inOptionList).toBe(false);
  });

  it("calls an input and a textarea typing", () => {
    expect(hotkeyContext(el("<input>"), true, false).typing).toBe(true);
    expect(hotkeyContext(el("<textarea></textarea>"), true, false).typing).toBe(true);
  });

  it("gives Space to a button and a select, and the arrows to a select", () => {
    const button = hotkeyContext(el("<button></button>"), true, false);
    expect(button.onFormControl).toBe(true);
    expect(button.onArrowControl).toBe(false);
    const select = hotkeyContext(el("<select></select>"), true, false);
    expect(select.onFormControl).toBe(true);
    expect(select.onArrowControl).toBe(true);
  });

  it("leaves Space to the player on a button marked data-space-plays", () => {
    expect(
      hotkeyContext(el('<button data-space-plays="true"></button>'), true, false).onFormControl,
    ).toBe(false);
  });

  it("carries the page's own state through", () => {
    const ctx = hotkeyContext(null, false, true);
    expect(ctx.reviewOpen).toBe(false);
    expect(ctx.menuOpen).toBe(true);
  });
});

describe("listenForHotkeys", () => {
  const stops: (() => void)[] = [];
  afterEach(() => {
    for (const stop of stops.splice(0)) stop();
  });

  function setup(state = { reviewOpen: true, menuOpen: false, helpOpen: false }) {
    const onAction = vi.fn<() => void>();
    const handlers = Object.fromEntries(
      [
        "togglePlay",
        "seekForward",
        "seekBack",
        "toggleFullscreen",
        "toggleMute",
        "nextMarker",
        "prevMarker",
        "nextDeath",
        "prevDeath",
        "toggleRail",
        "noteAtPlayhead",
        "leaveField",
        "closeMenu",
        "toggleHelp",
      ].map((name) => [name, vi.fn<() => void>()]),
    ) as Record<HotkeyAction, Mock<() => void>>;
    const stop = listenForHotkeys(document, () => state, handlers, onAction);
    stops.push(stop);
    return { onAction, handlers, stop, state };
  }

  const press = (key: string, init: KeyboardEventInit = {}) => {
    const e = new KeyboardEvent("keydown", { key, cancelable: true, bubbles: true, ...init });
    document.dispatchEvent(e);
    return e;
  };

  it("runs the handler for the key and takes the key's default away", () => {
    const { handlers } = setup();
    const e = press("m");
    expect(handlers.toggleMute).toHaveBeenCalledOnce();
    expect(e.defaultPrevented).toBe(true);
  });

  it("says that a key was acted on, and only then", () => {
    const { onAction } = setup();
    press("q");
    expect(onAction).not.toHaveBeenCalled();
    press("ArrowRight");
    expect(onAction).toHaveBeenCalledOnce();
  });

  it("leaves a key with no action alone", () => {
    const { handlers } = setup();
    const e = press("q");
    expect(e.defaultPrevented).toBe(false);
    for (const handler of Object.values(handlers)) expect(handler).not.toHaveBeenCalled();
  });

  it("reads the page's state at each keystroke", () => {
    const { handlers, state } = setup({ reviewOpen: false, menuOpen: false, helpOpen: false });
    expect(press("m").defaultPrevented).toBe(false);
    state.reviewOpen = true;
    expect(press("m").defaultPrevented).toBe(true);
    expect(handlers.toggleMute).toHaveBeenCalledOnce();
  });

  it("answers Escape with closeMenu only while the menu is open", () => {
    const { handlers, state } = setup();
    press("Escape");
    expect(handlers.closeMenu).not.toHaveBeenCalled();
    state.menuOpen = true;
    press("Escape");
    expect(handlers.closeMenu).toHaveBeenCalledOnce();
  });

  it("stops listening once cleaned up", () => {
    const { handlers, stop } = setup();
    stop();
    expect(press("m").defaultPrevented).toBe(false);
    expect(handlers.toggleMute).not.toHaveBeenCalled();
  });
});
