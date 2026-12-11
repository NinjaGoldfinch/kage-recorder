import { describe, expect, it } from "vitest";
import type { CaptureCheckReport } from "../contract/types";
import { levelLine, mutedLine, stateTone, stateWord, verdictTone } from "./captureCheck";

const report: CaptureCheckReport = {
  ran_at_ms: Date.parse("2025-08-20T12:00:00Z"),
  app_version: "2.0.0",
  windows_build: 26100,
  level: "standard",
  bitrate_bps: 8_000_000,
  audio_preset: "game_mic",
  seconds: 10,
  verdict: "No problems",
  parts: [{ part: { kind: "video" }, label: "Video capture", state: "ok", detail: "" }],
};

describe("the capture check's text", () => {
  it("says the level and bitrate it recorded at", () => {
    expect(levelLine(report)).toBe("Standard, 8 Mbps");
    expect(levelLine({ ...report, level: "odd", bitrate_bps: 5_000_000 })).toBe("odd, 5 Mbps");
  });

  it("leads the muted line with when, the build, the level and the audio", () => {
    const line = mutedLine(report);
    expect(line).toContain("Kage 2.0.0");
    expect(line).toContain("Standard, 8 Mbps");
    expect(line).toContain("Audio: Game + microphone");
    expect(line).toContain("2025");
  });

  it("gives every state a word and only a problem the warning tone", () => {
    expect(stateWord("quiet")).toBe("Quiet");
    expect(stateWord("not_reached")).toBe("Not reached");
    expect(stateTone("problem")).toBe("text-warn");
    expect(stateTone("ok")).toBe("text-ok");
    expect(stateTone("quiet")).toBe("text-muted");
    expect(stateTone("absent")).toBe("text-muted");
  });

  it("is healthy only without a problem", () => {
    expect(verdictTone(report)).toBe("text-ok");
    const bad = { ...report, parts: [{ ...report.parts[0], state: "problem" as const }] };
    expect(verdictTone(bad)).toBe("text-warn");
  });
});
