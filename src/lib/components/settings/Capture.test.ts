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
