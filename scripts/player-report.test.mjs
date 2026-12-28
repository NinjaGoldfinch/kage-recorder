import { describe, expect, it } from "vitest";
import { awayReport, moving, pauseLine } from "./player-report.mjs";

const at = (currentTime, more = {}) => ({
  visibility: "visible",
  paused: false,
  ended: false,
  duration: 6,
  currentTime,
  ...more,
});

const hidden = (currentTime, more = {}) => at(currentTime, { visibility: "hidden", ...more });

const stopped = () => [hidden(0.3, { paused: true }), hidden(0.3, { paused: true })];

const heard = (first, last) => [
  { at: "first", visibility: "hidden", paused: first },
  { at: "last", visibility: "hidden", paused: last },
];

const size = { width: 1340, height: 850 };

const run = (over = {}, label = "minimised") =>
  awayReport(label, {
    before: at(0.1),
    away: stopped(),
    back: [at(0.4), at(0.6)],
    changes: heard(false, true),
    sizes: { before: size, after: size },
    ...over,
  });

const answers = (report) => report.lines.filter((line) => !line.startsWith("recorded: sample"));

describe("pauseLine", () => {
  it("says whether the event arrived", () => {
    expect(pauseLine(["emptied"])).toBe("recorded: pause event when the file is unloaded: dropped");
    expect(pauseLine(["pause", "emptied"])).toBe(
      "recorded: pause event when the file is unloaded: fired",
    );
  });
});

describe("moving", () => {
  it("needs an unpaused video whose time advanced", () => {
    expect(moving(at(1), at(1.2))).toBe(true);
    expect(moving(at(1), at(1))).toBe(false);
    expect(moving(at(1), at(1.2, { paused: true }))).toBe(false);
  });
});

describe("awayReport", () => {
  it.each(["minimised", "hidden by the close button"])(
    "passes when the player stopped and resumed a video %s",
    (label) => {
      const report = run({}, label);
      expect(report.failure).toBeNull();
      expect(answers(report)).toEqual([
        `recorded: page hidden while ${label}: yes (visibilitychange heard: yes)`,
        `recorded: playback stopped while ${label}: yes, stopped by: the player (the file has no sound)`,
        "recorded: playback resumed afterwards: yes",
      ]);
    },
  );

  it.each([
    [{ away: [at(0.3), at(0.5)], changes: [] }, "the page was not hidden"],
    [{ changes: [] }, "no visibilitychange"],
    [{ changes: heard(false, false) }, "stopped by the browser"],
    // Already paused before the player heard of it, so not the player's doing.
    [{ changes: heard(true, true) }, "stopped by the browser"],
    [{ away: [hidden(0.3), hidden(0.5)], changes: heard(false, false) }, "stopped by nothing"],
    [{ back: [hidden(0.4), hidden(0.6)] }, "not visible again"],
    [{ back: [at(0.3, { paused: true }), at(0.3, { paused: true })] }, "did not resume"],
    [{ sizes: { before: size, after: { width: 0, height: 0 } } }, "came back 0x0"],
  ])("fails, naming how the window went: %o", (over, why) => {
    const report = run(over);
    expect(report.failure).toMatch(/^minimised: /);
    expect(report.failure).toContain(why);
  });

  it("prints every sample", () => {
    expect(run().lines[0]).toBe(
      "recorded: sample before being minimised: visibility=visible paused=false " +
        "currentTime=0.10 ended=false duration=6.00",
    );
    expect(run().lines.filter((line) => line.startsWith("recorded: sample"))).toHaveLength(5);
  });

  it.each([
    ["ended", { back: [at(0.7), at(6, { ended: true, paused: true })] }],
    ["at its duration", { away: [hidden(0.3), hidden(6, { paused: true })] }],
  ])("fails, with no stopped or resumed line, when the video has %s", (_, over) => {
    const report = run(over);
    expect(report.failure).toContain("ran out");
    expect(answers(report)).toEqual([]);
  });

  it.each([
    [{ before: at(0.1, { paused: true }) }, "not playing"],
    [{ before: hidden(0.1) }, "not visible"],
  ])("fails when the check did not start from a playing, visible video", (over, why) => {
    const report = run(over);
    expect(report.failure).toContain(why);
    expect(answers(report)).toEqual([]);
  });
});
