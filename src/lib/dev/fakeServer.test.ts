import { describe, expect, it } from "vitest";
import { GAME_STATES } from "../../dev/types";
import { endGameEvents, parsePart, startGameEvents } from "./fakeServer";

describe("startGameEvents", () => {
  it("opens the client first from Idle, then enters champion select", () => {
    const { events, refusal } = startGameEvents("Idle");
    expect(refusal).toBeNull();
    expect(events).toEqual([
      { kind: "lockfile_present" },
      { kind: "gameflow_phase", phase: "ChampSelect" },
    ]);
  });

  it("goes straight to champion select once the client is up", () => {
    for (const state of ["ClientRunning", "WaitingForGame"]) {
      expect(startGameEvents(state).events).toEqual([
        { kind: "gameflow_phase", phase: "ChampSelect" },
      ]);
    }
  });

  it("never sends the phase that starts the recorder", () => {
    for (const state of GAME_STATES) {
      for (const e of startGameEvents(state).events) {
        expect(e.phase).not.toBe("InProgress");
        expect(e.kind).not.toBe("live_client_up");
      }
    }
  });

  it("refuses with a reason, and sends nothing, while recording or finalizing", () => {
    for (const state of ["Recording", "Finalizing"]) {
      const { events, refusal } = startGameEvents(state);
      expect(events).toEqual([]);
      expect(refusal).toContain(state);
    }
  });
});

describe("endGameEvents", () => {
  it("is the phase after a game", () => {
    expect(endGameEvents().events).toEqual([{ kind: "gameflow_phase", phase: "EndOfGame" }]);
  });
});

describe("parsePart", () => {
  it("reads blank as the next part", () => {
    expect(parsePart("  ")).toEqual({ part: null });
  });

  it("reads a whole number from 1", () => {
    expect(parsePart(" 2 ")).toEqual({ part: 2 });
  });

  it("refuses anything else", () => {
    for (const bad of ["0", "-1", "1.5", "two", "1e3"]) {
      expect(parsePart(bad)).toHaveProperty("error");
    }
  });
});
