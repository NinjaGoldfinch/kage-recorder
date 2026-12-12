import { flushSync, mount } from "svelte";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { page } from "vitest/browser";
import { useLayoutFonts } from "../../../layout-fonts";
import { refreshLibrary } from "../../stores/library.svelte";
import { applyCloudEvent, loadCloud } from "../../stores/uploads.svelte";
import "../../styles/main.css";
import Uploads from "./Uploads.svelte";

/**
 * The layout gate for the Uploads view: every kind of row from the mock, in
 * Chromium, from the 960px minimum window to 1280px. Below `lg` (1024px) the
 * Size column is left out and joins the recording's line, so the range crosses
 * the switch.
 *
 * It fails if anything is drawn outside the card it is in, or if the page
 * scrolls sideways. Names and sentences may wrap or truncate.
 */

const SCROLLBAR = 17;
const WIDTHS = Array.from({ length: (1280 - 960) / 16 + 1 }, (_, i) => 960 + i * 16);
const frame = () => new Promise((r) => requestAnimationFrame(() => r(null)));

describe("the uploads view at every window width", () => {
  let host: HTMLElement;

  beforeAll(async () => {
    await useLayoutFonts();
    host = document.createElement("main");
    host.className = "app-main";
    host.innerHTML = '<section id="uploads-view" class="view"></section>';
    document.body.append(host);
    mount(Uploads, { target: host.querySelector("section") as HTMLElement });
    await refreshLibrary();
    loadCloud();
    await new Promise((r) => setTimeout(r, 100));
    applyCloudEvent({
      type: "uploadProgress",
      recordingId: 14,
      bytesSent: 893 * 1024 ** 2,
      sourceBytes: Math.round(1.9 * 1024 ** 3),
      bytesPerSecond: 4.3 * 1024 ** 2,
      secondsRemaining: 240,
    });
    flushSync();
  });

  afterAll(() => host.remove());

  it("renders every kind of row", () => {
    expect(host.querySelectorAll("tr.upload-row").length).toBeGreaterThanOrEqual(10);
  });

  it("draws nothing outside its card and never scrolls sideways", async () => {
    const failures: string[] = [];
    for (const width of WIDTHS) {
      await page.viewport(width - SCROLLBAR, 900);
      await frame();
      const root = document.scrollingElement as HTMLElement;
      if (root.scrollWidth > root.clientWidth) {
        failures.push(`${width}px window: the page scrolls sideways`);
      }
      for (const card of host.querySelectorAll<HTMLElement>(".card")) {
        const box = card.getBoundingClientRect();
        for (const el of card.querySelectorAll<HTMLElement>("*")) {
          const r = el.getBoundingClientRect();
          if (r.width === 0 || r.height === 0) continue;
          const hidden = el.closest("[class*='max-lg:hidden']") && width - SCROLLBAR < 1024;
          if (hidden) continue;
          if (r.left < box.left - 1 || r.right > box.right + 1) {
            failures.push(
              `${width}px window: <${el.tagName.toLowerCase()} class="${el.className}"> is drawn outside its card`,
            );
            break;
          }
        }
      }
    }
    expect(failures.slice(0, 40).join("\n")).toBe("");
  });
});
