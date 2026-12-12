import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

/** The Capture section: the video quality control and its table. */

const call = vi.hoisted(() => vi.fn());
vi.mock("../../../bridge", () => ({
  call,
  hasDevCommands: vi.fn(),
  assetUrl: (p: string) => p,
}));

let host: HTMLElement;
let instance: Record<string, unknown> | null = null;
type Svelte = typeof import("svelte");
let svelte: Svelte;

beforeEach(async () => {
  vi.resetModules();
  call.mockReset();
  call.mockResolvedValue(undefined);
  svelte = await import("svelte");
  const Capture = (await import("./Capture.svelte")).default;
  host = document.createElement("div");
  document.body.append(host);
  instance = svelte.mount(Capture, { target: host });
});

afterEach(async () => {
  if (instance) await svelte.unmount(instance, { outro: false });
  host.remove();
  instance = null;
});

const radios = () => [...host.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
const settle = () => new Promise((r) => setTimeout(r, 0));

describe("video quality", () => {
  it("offers three levels with Standard chosen by default", () => {
    expect(radios().map((r) => r.textContent?.trim())).toEqual(["Smaller", "Standard", "Sharper"]);
    expect(radios().map((r) => r.getAttribute("aria-checked"))).toEqual(["false", "true", "false"]);
  });

  it("saves the level that is clicked", async () => {
    radios()[2]?.click();
    await settle();
    expect(call).toHaveBeenCalledWith("set_ui_pref", { key: "videoQuality", value: "sharper" });
    expect(radios()[2]?.getAttribute("aria-checked")).toBe("true");
  });

  it("shows the bitrate and the size of a thirty-minute game, and marks the default", () => {
    const text = host.querySelector("table")?.textContent ?? "";
    for (const figure of ["5 Mbps", "8 Mbps", "12 Mbps", "1.2 GB", "1.8 GB", "2.7 GB"]) {
      expect(text).toContain(figure);
    }
    expect(text.match(/default/g)?.length).toBe(1);
  });
});

describe("the capture check", () => {
  const checkButton = () =>
    [...host.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
      /Check capture|Checking/.test(b.textContent ?? ""),
    );

  it("says it has not run when nothing is kept", () => {
    expect(host.textContent).toContain("Capture check");
    expect(host.textContent).toContain("Not run yet.");
    expect(checkButton()?.disabled).toBe(false);
  });

  it("shows the verdict, the muted line and one line per part after a run", async () => {
    const { CAPTURE_CHECK_FIXTURE } = await import("../../transport/mock");
    call.mockImplementation((name: string) =>
      Promise.resolve(
        name === "capture_check" ? { outcome: "ran", report: CAPTURE_CHECK_FIXTURE } : undefined,
      ),
    );
    checkButton()?.click();
    await settle();
    expect(call).toHaveBeenCalledWith("capture_check");
    const text = host.textContent ?? "";
    expect(text).toContain("1 problem: the encoder fell back to software");
    expect(text).toContain("Kage 2.0.0");
    for (const label of ["Video capture", "Encoder", "Game audio", "Microphone", "Written file"]) {
      expect(text).toContain(label);
    }
    expect(text).toContain("Quiet");
  });

  it("shows a refusal in place and disables the button while it runs", async () => {
    let answer: (v: unknown) => void = () => {};
    call.mockImplementation((name: string) =>
      name === "capture_check" ? new Promise((r) => (answer = r)) : Promise.resolve(undefined),
    );
    checkButton()?.click();
    await settle();
    expect(checkButton()?.disabled).toBe(true);
    expect(checkButton()?.textContent).toContain("Checking…");
    answer({
      outcome: "refused",
      reason: "A game is being recorded. Try again once it has been saved.",
    });
    await settle();
    expect(host.textContent).toContain("A game is being recorded.");
    expect(checkButton()?.disabled).toBe(false);
  });
});
