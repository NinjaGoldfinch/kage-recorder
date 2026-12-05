import { describe, expect, it } from "vitest";
import type { CaptureStatus } from "../contract/types";
import { refusalNote, softwareNote } from "./capture";

const TOO_OLD =
  "the own capture backend needs Windows build 19041 or newer (Windows 10 version 2004 or later)";

/** A machine that records, as the daemon reports it. */
function today(over: Partial<CaptureStatus> = {}): CaptureStatus {
  return {
    active: "own (ready: NVENC)",
    software_encoding: null,
    unavailable: null,
    ...over,
  };
}

describe("refusalNote", () => {
  it("is quiet while the backend can run", () => {
    expect(refusalNote(today())).toBeNull();
  });

  // Below the backend's Windows floor the daemon records nothing. The row has
  // to say so, with the daemon's reason.
  it("warns that nothing will be recorded when the backend cannot run here", () => {
    const note = refusalNote(today({ active: `unavailable (${TOO_OLD})`, unavailable: TOO_OLD }));
    expect(note).toBe(`Nothing will be recorded: ${TOO_OLD}.`);
  });

  it("is quiet for an empty reason, and ends one sentence with one full stop", () => {
    expect(refusalNote(today({ unavailable: "" }))).toBeNull();
    expect(refusalNote(today({ unavailable: "no Windows." }))).toBe(
      "Nothing will be recorded: no Windows.",
    );
  });
});

describe("softwareNote", () => {
  it("is quiet while the backend encodes in hardware", () => {
    expect(softwareNote(today())).toBeNull();
  });

  // DEVELOPMENT.md §2.4: the software fallback is allowed only if the user is
  // told, and the daemon's field is what says so, not the wording of `active`.
  it("says the recording costs more CPU when the daemon reports software encoding", () => {
    const note = softwareNote(
      today({
        active: "own (software encoding: H264 Encoder MFT, because no hardware GPU was found)",
        software_encoding: "no hardware GPU was found",
      }),
    );
    expect(note).toBe(
      "Recording is encoding video in software, because no hardware GPU was found. It uses " +
        "noticeably more CPU than a graphics card's encoder, which can cost frame rate in game.",
    );
  });

  // #296: forced on a devtools build, the notice blamed "no usable hardware
  // encoder" under an "In use now" line that said it was forced.
  it("gives the daemon's reason, the one the In use now line gives, not a fixed one", () => {
    const forced = "forced by NINJA_OWN_FORCE_SOFTWARE_ENCODER (devtools)";
    const note = softwareNote(
      today({
        active: `own (software encoding: H264 Encoder MFT, because ${forced})`,
        software_encoding: forced,
      }),
    );
    expect(note).toContain(`in software, because ${forced}. It uses`);
    expect(note).not.toContain("no usable hardware encoder");
  });

  it("is quiet for an empty reason, and ends one sentence with one full stop", () => {
    expect(softwareNote(today({ software_encoding: "" }))).toBeNull();
    expect(softwareNote(today({ software_encoding: "no GPU." }))).toContain("because no GPU. It");
  });
});
