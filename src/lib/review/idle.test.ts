import { describe, expect, it } from "vitest";
import { type ControlsUse, controlsShow, HIDE_AFTER_MS } from "./idle";

const idle: ControlsUse = {
  paused: false,
  scrubbing: false,
  menuOpen: false,
  helpOpen: false,
  pointerOver: false,
  focusInside: false,
  failed: false,
};

const reasons = (Object.keys(idle) as (keyof ControlsUse)[]).filter((key) => key !== "failed");

describe("controlsShow", () => {
  it("shows them until the delay has passed, then not", () => {
    expect(controlsShow(idle, 0)).toBe(true);
    expect(controlsShow(idle, HIDE_AFTER_MS - 1)).toBe(true);
    expect(controlsShow(idle, HIDE_AFTER_MS)).toBe(false);
  });

  it.each(reasons)(
    "never hides them while %s, however long ago the last activity was",
    (reason) => {
      expect(controlsShow({ ...idle, [reason]: true }, 3_600_000)).toBe(true);
    },
  );

  it("never shows them over a video error, whatever else would keep them up", () => {
    const failed = { ...idle, failed: true };
    expect(controlsShow(failed, 0)).toBe(false);
    expect(controlsShow(failed, 3_600_000)).toBe(false);
    for (const reason of reasons) {
      expect(controlsShow({ ...failed, [reason]: true }, 0)).toBe(false);
    }
    const everything = Object.fromEntries(Object.keys(idle).map((key) => [key, true]));
    expect(controlsShow(everything as unknown as ControlsUse, 0)).toBe(false);
  });
});
