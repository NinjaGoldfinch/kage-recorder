import { describe, expect, it } from "vitest";
import { minimiseReport, moving, pauseLine } from "./player-report.mjs";

const at = (currentTime, more = {}) => ({
  visibility: "visible",
  paused: false,
  ended: false,
  duration: 6,
  currentTime,
  ...more,
});

const hidden = (currentTime, more = {}) => at(currentTime, { visibility: "hidden", ...more });

const run = (over = {}) =>
  minimiseReport({
    before: at(0.1),
    minimised: [hidden(0.3), hidden(0.5)],
    restored: [at(0.7), at(0.9)],
    changes: [],
    ...over,
  });

const stoppedRun = (changes) =>
  run({
    minimised: [hidden(0.3, { paused: true }), hidden(0.3, { paused: true })],
    restored: [at(0.4), at(0.6)],
    changes,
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

describe("minimiseReport", () => {
  it("says the player stopped it when the video is paused as the page hides", () => {
    const report = stoppedRun([{ visibility: "hidden", paused: true }]);
    expect(report.failure).toBeNull();
    expect(answers(report)).toEqual([
      "recorded: page hidden while minimised: yes (visibilitychange heard: yes)",
      "recorded: playback stopped while minimised: yes, stopped by: the player (the file has no sound)",
      "recorded: playback resumed on restore: yes",
    ]);
  });

  it("says the browser stopped it when the video was still playing as the page hid", () => {
    const report = stoppedRun([{ visibility: "hidden", paused: false }]);
    expect(answers(report)[1]).toContain("stopped by: the browser");
  });

  it("says the browser stopped it when no visibilitychange was heard", () => {
    expect(answers(stoppedRun([]))[1]).toContain("stopped by: the browser");
  });

  it("says nothing stopped it when it played on", () => {
    const report = run({
      minimised: [at(0.3), at(0.5)],
    });
    expect(answers(report)).toEqual([
      "recorded: page hidden while minimised: no (visibilitychange heard: no)",
      "recorded: playback stopped while minimised: no, stopped by: nothing (the file has no sound)",
      "recorded: playback resumed on restore: it never stopped",
    ]);
  });

  it("says when playback did not resume", () => {
    const report = run({
      minimised: [hidden(0.3, { paused: true }), hidden(0.3, { paused: true })],
      restored: [at(0.3, { paused: true }), at(0.3, { paused: true })],
    });
    expect(answers(report)[2]).toBe("recorded: playback resumed on restore: no");
  });

  it("prints every sample", () => {
    expect(run().lines[0]).toBe(
      "recorded: sample before minimising: visibility=visible paused=false " +
        "currentTime=0.10 ended=false duration=6.00",
    );
    expect(run().lines.filter((line) => line.startsWith("recorded: sample"))).toHaveLength(5);
  });

  it.each([
    ["ended", { restored: [at(0.7), at(6, { ended: true, paused: true })] }],
    ["at its duration", { minimised: [hidden(0.3), hidden(6, { paused: true })] }],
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
