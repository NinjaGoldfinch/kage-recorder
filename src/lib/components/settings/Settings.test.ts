import type { Component } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

/**
 * The settings view, against the behaviours that were easiest to get wrong in
 * `settings.ts` because they were spread across an element map, a `syncX`
 * function and a listener.
 *
 * The bridge is mocked: it is the transport seam WS2 replaced, and every
 * control here is either a preference write or an RPC.
 */

const call = vi.hoisted(() => vi.fn());
// A release build: nothing in this view asks, and no test may depend on the
// dev portal being there.
const hasDevCommands = vi.hoisted(() => vi.fn());
vi.mock("../../../bridge", () => ({
  call,
  hasDevCommands,
  assetUrl: (p: string) => p,
}));
// `whenDaemonReachable` runs its callback once the handshake lands. The view
// uses it to gate five RPCs; here it fires immediately so those paths run.
vi.mock("../../stores/daemon.svelte", () => ({
  whenDaemonReachable: (fn: () => void) => fn(),
  initDaemonStatus: vi.fn(),
}));

let host: HTMLElement;
let instance: Record<string, unknown> | null = null;
let Settings: Component;
let store: typeof import("../../stores/settings.svelte");
type Svelte = typeof import("svelte");
let svelte: Svelte;

const TOO_OLD = "the own capture backend needs Windows build 19041 or newer";

/** What the daemon reports on a machine that records. */
function captureStatus(over: Record<string, unknown> = {}) {
  return {
    active: "own (idle)",
    software_encoding: null,
    unavailable: null,
    ...over,
  };
}

/** Answers each RPC the view makes on mount with something plausible. */
function stubBackend(over: Record<string, unknown> = {}) {
  const answers: Record<string, unknown> = {
    get_autostart: { enabled: false, supported: true },
    get_retention_policy: { max_total_bytes: null, max_age_days: null },
    get_recordings_dir: "C:/vods",
    list_audio_inputs: [],
    get_audio_preset: { preset: "game" },
    get_update_status: { kind: "upToDate" },
    get_capture_status: captureStatus(),
    ...over,
  };
  call.mockImplementation((name: string) =>
    name in answers ? Promise.resolve(answers[name]) : Promise.resolve(undefined),
  );
}

beforeEach(async () => {
  vi.resetModules();
  call.mockReset();
  hasDevCommands.mockReset();
  hasDevCommands.mockResolvedValue(false);
  stubBackend();

  svelte = await import("svelte");
  store = await import("../../stores/settings.svelte");
  Settings = (await import("./Settings.svelte")).default;

  host = document.createElement("div");
  document.body.append(host);
});

afterEach(async () => {
  if (instance) await svelte.unmount(instance, { outro: false });
  host.remove();
  instance = null;
});

function render(): HTMLElement {
  instance = svelte.mount(Settings, { target: host });
  return host;
}

/** Lets the mount-time RPCs settle. */
const settle = () => new Promise((r) => setTimeout(r, 0));

describe("the notification switches", () => {
  it("disables the three events when the master switch is off", async () => {
    // **The master switch gates the rest in Rust**, so the form has to say so
    // rather than leaving three checkboxes that look live and do nothing.
    store.setPref("notifications", "off");
    const el = render();
    await settle();

    const started = el.querySelector<HTMLInputElement>(
      '[aria-label="Notify when recording starts"]',
    );
    expect(started?.disabled).toBe(true);
  });

  it("enables them when it is on", async () => {
    store.setPref("notifications", "on");
    const el = render();
    await settle();
    expect(
      el.querySelector<HTMLInputElement>('[aria-label="Notify when recording starts"]')?.disabled,
    ).toBe(false);
  });
});

describe("start on login", () => {
  it("reflects what the platform says, not what was asked for", async () => {
    // A Run-key write can be overruled by policy, so the response is what the
    // checkbox follows.
    stubBackend({ get_autostart: { enabled: true, supported: true } });
    const el = render();
    await settle();
    expect(el.querySelector<HTMLInputElement>('[aria-label="Start on login"]')?.checked).toBe(true);
  });

  it("says so, and disables the control, when the build does not support it", async () => {
    stubBackend({ get_autostart: { enabled: false, supported: false } });
    const el = render();
    await settle();
    expect(el.textContent).toContain("Not available in this build.");
    expect(el.querySelector<HTMLInputElement>('[aria-label="Start on login"]')?.disabled).toBe(
      true,
    );
  });

  it("reports a failed read rather than claiming the app does not start on login", async () => {
    // Leaving the box unticked would be a claim the read did not support.
    // Only this one fails. Blanking every other answer would be testing a
    // backend that does not exist.
    stubBackend();
    const answers = call.getMockImplementation();
    call.mockImplementation((name: string, ...rest: unknown[]) =>
      name === "get_autostart"
        ? Promise.reject(new Error("not connected"))
        : (answers as (n: string, ...r: unknown[]) => unknown)(name, ...rest),
    );
    const el = render();
    await settle();
    expect(el.textContent).toContain("Couldn't read this setting");
  });
});

describe("the audio panel", () => {
  it("enables the microphone picker only for presets that record one", async () => {
    stubBackend({ get_audio_preset: { preset: "game" } });
    const el = render();
    await settle();
    expect(el.querySelector<HTMLSelectElement>('[aria-label="Microphone"]')?.disabled).toBe(true);

    await store.saveAudioPreset("game_mic");
    await settle();
    expect(el.querySelector<HTMLSelectElement>('[aria-label="Microphone"]')?.disabled).toBe(false);
  });

  it("shows the tracks the chosen preset produces", async () => {
    stubBackend({ get_audio_preset: { preset: "game_mic" } });
    const el = render();
    await settle();
    expect(el.textContent).toContain("Track 0: Everything");
    expect(el.textContent).toContain("Track 2: Mic");
  });

  it("shows the tracks as plain text, not in a box", async () => {
    stubBackend({ get_audio_preset: { preset: "game_mic" } });
    const el = render();
    await settle();
    const tracks = [...el.querySelectorAll("p")].find((p) =>
      p.textContent?.includes("Track 0: Everything"),
    );
    expect(tracks).toBeDefined();
    expect(tracks?.closest(".callout")).toBeNull();
    expect(tracks?.classList.contains("callout")).toBe(false);
  });

  it("falls back to a known preset rather than showing nothing", async () => {
    // `custom` has no button, and a newer build's settings row can carry a
    // value this one has never heard of.
    stubBackend({ get_audio_preset: { preset: "custom" } });
    render();
    await settle();
    expect(store.settings.audioPreset).toBe("game");
  });
});

describe("the capture status", () => {
  // Every build since #243: a release build has no dev commands, and the row
  // is there regardless.
  it("always renders, in a release build too", async () => {
    const el = render();
    await settle();
    expect(el.textContent).toContain("Advanced");
    expect(el.textContent).toContain("For a bug report");
    expect(hasDevCommands).not.toHaveBeenCalled();
  });

  it("shows what the recorder says is in use", async () => {
    const el = render();
    await settle();
    expect(el.textContent).toContain("Windows capture. The encoder is chosen when League opens.");
    expect(el.textContent).toContain("For a bug report: own (idle)");
    expect(el.querySelector(".callout-warn")).toBeNull();
  });

  it("names a ready backend in words, with the daemon's line under it", async () => {
    stubBackend({
      get_capture_status: captureStatus({ active: "own (ready: NVIDIA H.264 Encoder MFT)" }),
    });
    const el = render();
    await settle();
    expect(el.textContent).toContain("Windows capture, hardware encoder");
    expect(el.textContent).toContain("own (ready: NVIDIA H.264 Encoder MFT)");
  });

  // Something to copy into a bug report.
  it("leaves the daemon's line selectable", async () => {
    const el = render();
    await settle();
    const raw = [...el.querySelectorAll("span")].find((n) => n.textContent === "own (idle)");
    expect(raw?.classList.contains("select-text")).toBe(true);
  });

  // One backend is left, so there is nothing to choose between.
  it("offers no choice of backend", async () => {
    const el = render();
    await settle();
    expect(el.querySelector('[role="radiogroup"][aria-label="Capture backend"]')).toBeNull();
    expect(call).not.toHaveBeenCalledWith("set_capture_backend", expect.anything());
  });

  it("says so when the status cannot be read", async () => {
    const answers = call.getMockImplementation() as (n: string, a?: unknown) => unknown;
    call.mockImplementation((name: string, args?: unknown) =>
      name === "get_capture_status" ? Promise.reject(new Error("no daemon")) : answers(name, args),
    );
    const el = render();
    await settle();
    expect(el.textContent).toContain("Couldn't read this: Error: no daemon");
  });

  it("says nothing about software encoding while the encoder is hardware", async () => {
    const el = render();
    await settle();
    expect(el.textContent).not.toContain("encoding video in software");
  });

  // DEVELOPMENT.md §2.4: the backend's software fallback is never silent.
  it("shows a notice while the backend encodes in software", async () => {
    stubBackend({
      get_capture_status: captureStatus({
        active:
          "own (software encoding: H264 Encoder MFT, because forced by " +
          "KAGE_FORCE_SOFTWARE_ENCODER (devtools))",
        software_encoding: "forced by KAGE_FORCE_SOFTWARE_ENCODER (devtools)",
      }),
    });
    const el = render();
    await settle();
    const notice = [...el.querySelectorAll(".callout-warn")].find((n) =>
      n.textContent?.includes("encoding video in software"),
    );
    expect(notice?.textContent).toContain("more CPU");
    // #296: the reason the In use now line gives, not "no usable hardware".
    expect(notice?.textContent).toContain("because forced by KAGE_FORCE_SOFTWARE_ENCODER");
    expect(notice?.textContent).not.toContain("no usable hardware encoder");
  });

  // Below the backend's Windows floor: refused with the reason, and the row
  // says nothing will be recorded.
  it("warns that nothing will be recorded where the backend cannot run", async () => {
    stubBackend({
      get_capture_status: captureStatus({
        active: `unavailable (${TOO_OLD})`,
        unavailable: TOO_OLD,
      }),
    });
    const el = render();
    await settle();
    expect(el.querySelector(".callout-warn")?.textContent).toBe(
      `Nothing will be recorded: ${TOO_OLD}.`,
    );
  });
});

describe("the retention form", () => {
  it("loads the saved policy into the form", async () => {
    stubBackend({
      get_retention_policy: { max_total_bytes: 50 * 1024 * 1024 * 1024, max_age_days: 30 },
    });
    render();
    await settle();
    expect(store.settings.retention).toEqual({
      sizeEnabled: true,
      sizeGb: "50",
      ageEnabled: true,
      ageDays: "30",
    });
  });

  it("shows nothing about deletions until a limit is set", async () => {
    const el = render();
    await settle();
    expect(el.querySelector(".callout-warn")).toBeNull();
  });
});

describe("about", () => {
  it("shows the built version rather than a hard-coded one", async () => {
    const el = render();
    await settle();
    expect(el.textContent).toContain(__APP_VERSION__);
  });

  it("no longer carries the client and recording lines", async () => {
    const el = render();
    await settle();
    expect(el.textContent).not.toContain("League Client");
    expect(el.textContent).not.toContain("Game state");
    expect(el.textContent).not.toContain("Last recording");
  });

  // The installer ships the file under exactly this name
  // (tauri.windows.conf.json), so the panel must name the same one.
  it("says where the third-party notices are", async () => {
    const el = render();
    await settle();
    expect(el.textContent).toContain("THIRD_PARTY_NOTICES.txt");
  });
});

describe("the hints", () => {
  // The recordings folder's placeholder is a value, not punctuation, and sits
  // in a monospace line rather than a plain hint.
  it("use no em dash", async () => {
    const el = render();
    await settle();
    const hints = [...el.querySelectorAll("p.text-muted")].filter(
      (p) => !p.classList.contains("font-mono"),
    );
    expect(hints.length).toBeGreaterThan(10);
    for (const hint of hints) expect(hint.textContent).not.toContain("—");
  });
});

describe("the section list", () => {
  const NAMES = [
    "Appearance",
    "Audio",
    "Capture",
    "Background & tray",
    "Notifications",
    "Storage",
    "Cloud",
    "Advanced",
    "About",
  ];
  // Capture's first card is headed "Video"; a second, "Capture check", follows
  // it inside one wrapper, which is a level the other panels do not have.
  const CARDS: Record<string, string> = { Capture: "Video" };
  const items = (el: HTMLElement) => [
    ...el.querySelectorAll<HTMLButtonElement>('nav[aria-label="Settings sections"] button'),
  ];
  const panel = (el: HTMLElement, title: string) => {
    const wrapper = [...el.querySelectorAll("section")]
      .find((s) => s.querySelector("h3")?.textContent?.trim() === (CARDS[title] ?? title))
      ?.closest<HTMLElement>("div[hidden], div");
    return title === "Capture" || title === "Cloud" ? wrapper?.parentElement : wrapper;
  };

  it("lists the nine sections in order, with Appearance shown", async () => {
    const el = render();
    await settle();
    expect(items(el).map((b) => b.textContent?.trim())).toEqual(NAMES);
    expect(items(el)[0]?.getAttribute("aria-current")).toBe("true");
    expect(panel(el, "Appearance")?.hidden).toBe(false);
    for (const name of NAMES.slice(1)) expect(panel(el, name)?.hidden).toBe(true);
  });

  it("shows the section that is clicked and hides the rest", async () => {
    const el = render();
    await settle();
    items(el)[8]?.click();
    await settle();
    expect(panel(el, "About")?.hidden).toBe(false);
    expect(panel(el, "Appearance")?.hidden).toBe(true);
    expect(items(el)[8]?.getAttribute("aria-current")).toBe("true");
    expect(items(el)[0]?.hasAttribute("aria-current")).toBe(false);
  });

  it("puts the update dot on About while an update is offered", async () => {
    stubBackend({
      get_update_status: {
        kind: "available",
        installable: true,
        offer: { version: "2.1.0", notes: null },
      },
    });
    const updates = await import("../../stores/update.svelte");
    await updates.refreshUpdateStatus();
    const el = render();
    await settle();
    expect(updates.update.offering).toBe(true);
    expect(items(el)[8]?.textContent).toContain("An update is available");
    expect(items(el)[0]?.textContent).not.toContain("An update is available");
  });
});

describe("the on/off settings", () => {
  it("are switches", async () => {
    const el = render();
    await settle();
    for (const label of [
      "Start on login",
      "Notifications",
      "Notify when recording starts",
      "Notify when a recording is saved",
      "Notify about recording problems",
    ]) {
      expect(el.querySelector(`[aria-label="${label}"]`)?.getAttribute("role")).toBe("switch");
    }
  });
});
