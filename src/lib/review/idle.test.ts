import { describe, expect, it } from "vitest";
import { type ControlsUse, controlsShow, HIDE_AFTER_MS } from "./idle";

const idle: ControlsUse = {
  paused: false,
  scrubbing: false,
  menuOpen: false,
  helpOpen: false,
  pointerOver: false,
  focusInside: false,
};

describe("controlsShow", () => {
  it("shows them until the delay has passed, then not", () => {
    expect(controlsShow(idle, 0)).toBe(true);
    expect(controlsShow(idle, HIDE_AFTER_MS - 1)).toBe(true);
    expect(controlsShow(idle, HIDE_AFTER_MS)).toBe(false);
  });

  it.each(Object.keys(idle) as (keyof ControlsUse)[])(
    "never hides them while %s, however long ago the last activity was",
    (reason) => {
      expect(controlsShow({ ...idle, [reason]: true }, 3_600_000)).toBe(true);
    },
  );
});
