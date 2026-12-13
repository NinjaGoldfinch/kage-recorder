import { flushSync, mount, unmount } from "svelte";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { useLayoutFonts } from "../../../layout-fonts";
import { BAR_FIXTURES } from "../../../status-bar-fixtures";
import { setClientGame } from "../../stores/client.svelte";
import { refreshDiskUsage, refreshLibrary } from "../../stores/library.svelte";
import { applyCloudEvent, loadCloud } from "../../stores/uploads.svelte";
import { mockTransport } from "../../transport/mock";
import "../../styles/main.css";
import StatusBar from "./StatusBar.svelte";

/**
 * The layout gate for the status bar: every upload state, in Chromium, from
 * the 960px minimum window to 1280px and at 1920px.
 *
 * It fails if the bar is not one line of 28px, if anything but the popover is
 * drawn outside it, if the right zone wraps or is clipped, if the left zone is
 * truncated, if the action button is cut, if the lead is squeezed below 64px,
 * or if the page scrolls sideways. With the popover open at 960x640 it must
 * lie inside the window.
 */

const WIDTHS = [...Array.from({ length: (1280 - 960) / 16 + 1 }, (_, i) => 960 + i * 16), 1920];
const frame = () => new Promise((r) => requestAnimationFrame(() => r(null)));
const settle = () => new Promise((r) => setTimeout(r, 60));
const idle = { state: "ClientRunning", last_finalized: null, recording_elapsed_s: null } as const;

describe("the status bar at every window width", () => {
  let appRoot: HTMLElement;
  let instance: Record<string, unknown>;
  const overrides = new Map<string, () => unknown>();
  const realInvoke = mockTransport.invoke.bind(mockTransport);

  const $ = <T extends Element = HTMLElement>(sel: string) => appRoot.querySelector<T>(sel);

  beforeAll(async () => {
    await useLayoutFonts();
    vi.spyOn(mockTransport, "invoke").mockImplementation((command, args) => {
      const override = overrides.get(command);
      if (override) return Promise.resolve(override()) as never;
      return realInvoke(command, args);
    });
    // The window's own DOM: the bar under the scroll box, in `#app-root`.
    appRoot = document.createElement("div");
    appRoot.id = "app-root";
    appRoot.innerHTML = `<header class="h-11 flex-none"></header><div class="app-scroll"></div>`;
    document.body.append(appRoot);
    instance = mount(StatusBar, { target: appRoot });
    await refreshLibrary();
    await refreshDiskUsage();
  });

  afterAll(async () => {
    await unmount(instance, { outro: false });
    appRoot.remove();
    vi.restoreAllMocks();
  });

  async function show(key: keyof typeof BAR_FIXTURES) {
    const fixture = BAR_FIXTURES[key];
    overrides.set("upload_list", () => fixture.uploads);
    overrides.set("cloud_status", () => fixture.cloud);
    setClientGame(fixture.game ?? idle);
    loadCloud();
    await settle();
    // A fixture's progress event, and the queue it belongs to, from a clean slate.
    if (fixture.progress) applyCloudEvent(fixture.progress);
    flushSync();
  }

  it("draws every state inside one 28px line, and never scrolls sideways", async () => {
    const failures: string[] = [];
    for (const key of Object.keys(BAR_FIXTURES)) {
      await show(key);
      for (const width of WIDTHS) {
        await page.viewport(width, 640);
        await frame();
        const where = `${key} at ${width}px`;
        const bar = $(".status-bar") as HTMLElement;
        const box = bar.getBoundingClientRect();
        if (Math.round(box.height) !== 28)
          failures.push(`${where}: the bar is ${box.height}px tall`);

        const popover = $(".upload-popover");
        for (const el of bar.querySelectorAll<HTMLElement>("*")) {
          if (popover?.contains(el)) continue;
          const r = el.getBoundingClientRect();
          if (r.width === 0 || r.height === 0) continue;
          if (
            r.left < box.left - 1 ||
            r.right > box.right + 1 ||
            r.top < box.top - 1 ||
            r.bottom > box.bottom + 1
          ) {
            failures.push(
              `${where}: <${el.tagName.toLowerCase()} class="${el.className}"> is drawn outside the bar`,
            );
            break;
          }
        }

        const right = $(".status-storage") as HTMLElement;
        if (right.getBoundingClientRect().height > 20)
          failures.push(`${where}: the right zone wraps`);
        if (right.scrollWidth > right.clientWidth)
          failures.push(`${where}: the right zone is clipped`);

        const left = $(".status-recorder") as HTMLElement;
        if (left.scrollWidth > left.clientWidth)
          failures.push(`${where}: the left zone is truncated`);
        for (const text of left.querySelectorAll<HTMLElement>("span")) {
          if (text.scrollWidth > text.clientWidth)
            failures.push(`${where}: "${text.textContent}" is cut`);
        }

        const action = $(".upload-action");
        if (action) {
          const r = action.getBoundingClientRect();
          if (action.scrollWidth > action.clientWidth || r.right > box.right || r.left < box.left) {
            failures.push(`${where}: the action button is cut`);
          }
        }
        const lead = $(".upload-lead");
        if (lead && lead.getBoundingClientRect().width < 63.5) {
          failures.push(`${where}: the lead is ${lead.getBoundingClientRect().width}px wide`);
        }
        const root = document.scrollingElement as HTMLElement;
        if (root.scrollWidth > root.clientWidth)
          failures.push(`${where}: the page scrolls sideways`);
      }
    }
    expect(failures.slice(0, 40).join("\n")).toBe("");
  });

  it("keeps the popover inside the window at the minimum size", async () => {
    await page.viewport(960, 640);
    for (const key of ["failed", "uploading", "paused-user"] as const) {
      await show(key);
      const line = $<HTMLButtonElement>(".upload-line");
      line?.click();
      flushSync();
      await frame();
      const r = ($(".upload-popover") as HTMLElement).getBoundingClientRect();
      expect(r.width).toBeGreaterThan(0);
      expect(r.left, key).toBeGreaterThanOrEqual(0);
      expect(r.top, key).toBeGreaterThanOrEqual(0);
      expect(r.right, key).toBeLessThanOrEqual(960);
      expect(r.bottom, key).toBeLessThanOrEqual(640 - 28 + 1);
      line?.click();
      flushSync();
    }
  });
});
