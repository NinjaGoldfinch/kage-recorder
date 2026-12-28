import { afterEach, describe, expect, it, vi } from "vitest";
import type { LcuStatus, RecordingRow } from "../../types";
import type { CloudStatus } from "../contract/types";
import {
  clientPill,
  kageAccountRow,
  lastSavedLine,
  phaseLabel,
  phaseStep,
  rawPhase,
  recorderLine,
  recorderStatus,
  splitRiotId,
  splitWords,
} from "./client";

/**
 * The app bar's client pill and its card. The raw LCU phase is never what the
 * person reads, and the recorder's state beats the client's phase.
 */

const lcu = (over: Partial<LcuStatus> = {}): LcuStatus => ({
  connected: true,
  phase: "Lobby",
  summoner: "NinjaGoldfinch#OCE",
  profile_icon_id: 29,
  error: null,
  ...over,
});

describe("clientPill", () => {
  it("says it is still checking before the first poll", () => {
    expect(clientPill(null)).toMatchObject({ tone: "checking", label: "Checking client…" });
  });

  it("says the client is closed, and that it cannot reach it", () => {
    expect(clientPill(lcu({ connected: false }))).toMatchObject({
      tone: "closed",
      label: "League closed",
    });
    expect(clientPill(lcu({ error: "refused" }))).toMatchObject({
      tone: "error",
      label: "Can't reach client",
    });
  });

  it("shows the account, with the tag apart, whatever the phase", () => {
    for (const phase of ["Lobby", "ChampSelect", "InProgress", 'Unknown("Somewhere")']) {
      expect(clientPill(lcu({ phase }))).toMatchObject({
        tone: "online",
        label: "NinjaGoldfinch",
        detail: "#OCE",
      });
    }
  });

  it("leaves the tag out of an ID without one, and says Connected with no ID", () => {
    expect(clientPill(lcu({ summoner: "Legacy Name" }))).toMatchObject({
      label: "Legacy Name",
      detail: null,
    });
    expect(clientPill(lcu({ summoner: "" }))).toMatchObject({ label: "Connected", detail: null });
  });

  it("says the status is unavailable when the poll failed", () => {
    expect(clientPill(lcu(), true)).toMatchObject({
      tone: "error",
      label: "Status unavailable",
    });
  });
});

describe("recorderStatus", () => {
  const fine = { problem: null, software: null };

  it("waits for a game", () => {
    expect(recorderStatus("ClientRunning", null, "connected", false, fine)).toEqual({
      tone: "idle",
      glyph: "dot",
      label: "Waiting for a game",
      clock: null,
      title: null,
    });
    expect(recorderStatus(null, null, undefined, false, null).label).toBe("Waiting for a game");
  });

  it("records with the running time", () => {
    expect(recorderStatus("Recording", 1471, "connected", false, fine)).toMatchObject({
      tone: "recording",
      label: "Recording",
      clock: "24:31",
    });
    expect(recorderStatus("Recording", null, "connected", false, fine).clock).toBeNull();
    expect(recorderStatus("Recording", 3725, "connected", false, fine).clock).toBe("1:02:05");
  });

  it("saves with a spinner", () => {
    expect(recorderStatus("Finalizing", null, "connected", false, fine)).toMatchObject({
      tone: "saving",
      glyph: "spin",
      label: "Saving recording…",
    });
  });

  it("says it cannot record, with the reason as the title", () => {
    expect(
      recorderStatus("Idle", null, "connected", false, { problem: "no worker", software: null }),
    ).toMatchObject({ tone: "warn", label: "Can't record", title: "no worker" });
  });

  it("says the recorder is not running over a library problem, failed poll or not", () => {
    for (const failed of [true, false]) {
      expect(recorderStatus("Idle", null, "library", failed, fine)).toMatchObject({
        tone: "warn",
        label: "Not running",
        title: "The library could not be opened",
      });
    }
  });

  it("puts a failed poll and a lost daemon before everything", () => {
    expect(recorderStatus("Recording", 5, "connected", true, fine)).toMatchObject({
      tone: "warn",
      label: "Status unavailable",
    });
    expect(recorderStatus("Recording", 5, "reconnecting", false, fine)).toMatchObject({
      tone: "warn",
      label: "Not running",
      title: "Reconnecting to the recorder",
    });
    expect(recorderStatus("Idle", null, "skewed", false, fine).label).toBe("Restart needed");
  });
});

describe("phase words", () => {
  it("unwraps the daemon's Debug spelling of an unknown phase", () => {
    expect(rawPhase('Unknown("Brand New")')).toBe("Brand New");
    expect(rawPhase("Lobby")).toBe("Lobby");
    expect(rawPhase(null)).toBeNull();
  });

  it("splits a phase it does not know into words", () => {
    expect(splitWords("TerminatedInError")).toBe("Terminated in error");
    expect(splitWords("NEWPhaseKind")).toBe("New phase kind");
    expect(phaseLabel('Unknown("SomethingNew")')).toBe("Something new");
    expect(phaseLabel("ReadyCheck")).toBe("Accept or decline");
  });
});

describe("splitRiotId", () => {
  it("splits at the last #, so the tag can be drawn quieter", () => {
    expect(splitRiotId("NinjaGoldfinch#OCE")).toEqual({ name: "NinjaGoldfinch", tag: "OCE" });
    expect(splitRiotId("Legacy Name")).toEqual({ name: "Legacy Name", tag: null });
  });

  it("treats the LCU's empty string as nobody", () => {
    expect(splitRiotId("")).toBeNull();
    expect(splitRiotId(null)).toBeNull();
  });
});

describe("phaseStep", () => {
  it("lights the step the client is on", () => {
    expect(phaseStep(lcu({ phase: "Lobby" }))).toBe(0);
    expect(phaseStep(lcu({ phase: "ReadyCheck" }))).toBe(1);
    expect(phaseStep(lcu({ phase: "ChampSelect" }))).toBe(2);
    expect(phaseStep(lcu({ phase: "InProgress" }))).toBe(3);
    expect(phaseStep(lcu({ phase: "WaitingForStats" }))).toBe(4);
  });

  it("leaves the track out at home, and with no client", () => {
    expect(phaseStep(lcu({ phase: "None" }))).toBeNull();
    expect(phaseStep(lcu({ connected: false }))).toBeNull();
    expect(phaseStep(null)).toBeNull();
  });
});

describe("recorderLine", () => {
  const fine = { problem: null, software: null };

  it("says Ready when there is nothing to say", () => {
    expect(recorderLine("ClientRunning", null, "connected", fine)).toEqual({
      tone: "ok",
      text: "Ready",
      title: null,
    });
    // Not read yet is not a problem.
    expect(recorderLine("Idle", null, "connected", null).text).toBe("Ready");
  });

  it("names what is wrong, with the reason on hover", () => {
    expect(
      recorderLine("Idle", null, "connected", { problem: "no worker", software: null }),
    ).toMatchObject({ tone: "warn", text: "Can't record", title: "no worker" });
    expect(
      recorderLine("Idle", null, "connected", { problem: null, software: "no GPU encoder" }),
    ).toMatchObject({ tone: "warn", text: "Software encoding" });
  });

  it("says when this window cannot see the recorder at all", () => {
    expect(recorderLine("Idle", null, "reconnecting", fine).text).toBe("Not running");
    expect(recorderLine("Idle", null, "skewed", fine).text).toBe("Restart needed");
  });

  it("shows recording and saving over everything but a lost daemon", () => {
    expect(recorderLine("Recording", 90, "connected", { problem: "x", software: null })).toEqual({
      tone: "recording",
      text: "Recording · 1:30",
      title: null,
    });
    expect(recorderLine("Finalizing", null, "connected", fine).text).toBe("Saving…");
  });
});

describe("lastSavedLine", () => {
  afterEach(() => vi.useRealTimers());

  const row = (over: Partial<RecordingRow>) =>
    ({ started_at: 0, champion: "Viego", win: true, ...over }) as RecordingRow;

  it("describes the newest recording by champion, result and age", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 8, 29, 12));
    const hoursAgo = (h: number) => Date.now() - h * 3_600_000;
    const line = lastSavedLine([
      row({ started_at: hoursAgo(48), champion: "Ahri" }),
      row({ started_at: hoursAgo(21), champion: "Viego", win: false }),
    ]);
    expect(line).toMatch(/^Viego · Loss · /);
    expect(line).toContain("21");
  });

  it("leaves out a result it does not know, and names an unknown champion plainly", () => {
    expect(lastSavedLine([row({ champion: null, win: null })])).toMatch(/^Recording · /);
  });

  it("is null for an empty library", () => {
    expect(lastSavedLine([])).toBeNull();
  });
});

describe("kageAccountRow", () => {
  const account = (over: Partial<CloudStatus> = {}): CloudStatus => ({
    linked: true,
    api_base: "https://api.example",
    display_name: "Ada",
    plan: null,
    usage: null,
    error: null,
    uploads_paused: false,
    ...over,
  });

  it("names a linked account and offers Manage", () => {
    expect(kageAccountRow(account())).toEqual({ text: "Ada", action: "Manage" });
  });

  it("says Linked when there is no name, or a blank one", () => {
    const linked = { text: "Linked", action: "Manage" };
    expect(kageAccountRow(account({ display_name: null }))).toEqual(linked);
    expect(kageAccountRow(account({ display_name: "  " }))).toEqual(linked);
  });

  it("keeps a linked account linked when the server could not be asked", () => {
    expect(kageAccountRow(account({ error: "offline" }))).toEqual({
      text: "Ada",
      action: "Manage",
    });
    expect(kageAccountRow(account({ error: "offline", display_name: null }))).toEqual({
      text: "Linked",
      action: "Manage",
    });
  });

  it("offers Link to Kage when not linked", () => {
    expect(kageAccountRow(account({ linked: false, display_name: null }))).toEqual({
      text: null,
      action: "Link to Kage",
    });
  });

  it("claims neither state before the daemon has answered", () => {
    expect(kageAccountRow(null)).toEqual({ text: "Not known yet", action: null });
  });

  it("never says Sign in", () => {
    for (const s of [account(), account({ linked: false }), null]) {
      const row = kageAccountRow(s);
      expect(`${row.text} ${row.action}`).not.toContain("Sign in");
    }
  });
});
