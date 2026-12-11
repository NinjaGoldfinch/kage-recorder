import { describe, expect, it } from "vitest";
import { DEFAULT_PREFS } from "../../prefs";
import { DEFAULT_VIDEO_LEVEL, thirtyMinuteGb, VIDEO_LEVELS } from "./video";

describe("the video levels", () => {
  it("are 5, 8 and 12 Mbps, as in recorder/video.rs", () => {
    expect(VIDEO_LEVELS.map((l) => [l.value, l.mbps])).toEqual([
      ["smaller", 5],
      ["standard", 8],
      ["sharper", 12],
    ]);
  });

  it("default to Standard, which is the preference's default", () => {
    expect(DEFAULT_VIDEO_LEVEL).toBe("standard");
    expect(DEFAULT_PREFS.videoQuality).toBe("standard");
  });
});

describe("thirtyMinuteGb", () => {
  it("counts the video and one audio track in decimal gigabytes", () => {
    expect(thirtyMinuteGb(5)).toBe("1.2 GB");
    expect(thirtyMinuteGb(8)).toBe("1.8 GB");
    expect(thirtyMinuteGb(12)).toBe("2.7 GB");
  });
});
