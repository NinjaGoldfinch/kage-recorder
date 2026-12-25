import { flushSync, mount, unmount } from "svelte";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { useLayoutFonts } from "../../../layout-fonts";
import "../../styles/main.css";

/**
 * The layout gate for the library's filters: one row from the 960px minimum
 * window up, with ranked, draft and ARAM games in the library, and the whole
 * search placeholder in the box.
 *
 * Every width is measured, one pixel apart, because the toolbar changes shape
 * at a width of its own and the row is tightest either side of it.
 */

const rows = vi.hoisted(() =>
  [420, 440, 400, 450, 2400].map((queue, i) => ({
    id: i + 1,
    path: `C:/vods/${i + 1}.mp4`,
    started_at: i,
    duration_s: 1800,
    queue,
    game_mode: "CLASSIC",
    champion: "Ahri",
    role: i % 2 === 0 ? "MIDDLE" : "JUNGLE",
    patch: i % 2 === 0 ? "15.16.1" : "15.15.1",
    win: true,
    pinned: false,
  })),
);
vi.mock("../../../bridge", () => ({
  call: vi.fn(async (cmd: string) => (cmd === "list_recordings" ? rows : null)),
  client: {},
  assetUrl: (p: string) => p,
}));

const SCROLLBAR = 17;
const FROM = 960 - SCROLLBAR;
const TO = 1150;
const frame = () => new Promise((r) => requestAnimationFrame(() => r(null)));

describe("the library's filters at every narrow window width", () => {
  let host: HTMLElement;
  let instance: Record<string, unknown>;

  beforeAll(async () => {
    await useLayoutFonts();
    host = document.createElement("main");
    host.className = "app-main";
    host.innerHTML = '<section class="view"></section>';
    document.body.append(host);
    const { refreshLibrary } = await import("../../stores/library.svelte");
    await refreshLibrary();
    const Toolbar = (await import("./Toolbar.svelte")).default;
    instance = mount(Toolbar, { target: host.querySelector("section") as HTMLElement });
    flushSync();
  });

  afterAll(() => {
    unmount(instance);
    host.remove();
  });

  const one = <T extends Element = HTMLElement>(selector: string) => {
    const el = host.querySelector<T>(selector);
    if (!el) throw new Error(`${selector} is not rendered`);
    return el;
  };

  function problems(): string[] {
    const out: string[] = [];
    const toolbar = one(".toolbar");
    const box = toolbar.getBoundingClientRect();
    const middle = (el: Element) => {
      const r = el.getBoundingClientRect();
      return r.top + r.height / 2;
    };
    const controls = [...toolbar.children, ...toolbar.querySelectorAll("[role=group] button")];
    const line = middle(controls[0] as Element);
    if (controls.some((el) => Math.abs(middle(el) - line) > 2)) out.push("more than one row");
    for (const el of controls) {
      const r = el.getBoundingClientRect();
      if (r.left < box.left - 0.5 || r.right > box.right + 0.5) {
        out.push(`${el.className} leaves the toolbar`);
      }
    }
    // Measured as typed text, without an event, so it also counts the room the
    // browser keeps for the clear button.
    const input = one<HTMLInputElement>('input[type="search"]');
    const before = input.value;
    input.value = input.placeholder;
    if (input.scrollWidth > input.clientWidth) {
      out.push(`the placeholder is cut by ${input.scrollWidth - input.clientWidth}px`);
    }
    input.value = before;
    return out;
  }

  it("offers all the queues", () => {
    expect(one<HTMLSelectElement>('[aria-label="Filter by queue"]').options).toHaveLength(6);
  });

  it("is one row, with the whole placeholder", async () => {
    const failures: string[] = [];
    for (let width = FROM; width <= TO; width++) {
      await page.viewport(width, 640);
      await frame();
      for (const problem of problems()) failures.push(`${width}px: ${problem}`);
    }
    expect(failures.slice(0, 40).join("\n")).toBe("");
  });

  it("keeps Pinned only as a named icon when narrow, and in words when wide", async () => {
    await page.viewport(FROM, 640);
    await frame();
    const pin = one<HTMLButtonElement>(".pinned-only");
    const words = one(".pinned-only span");
    expect(pin.getBoundingClientRect().width).toBe(32);
    expect(words.getBoundingClientRect().width).toBeLessThanOrEqual(1);
    expect(words.textContent).toBe("Pinned only");
    expect(pin.title).toBe("Pinned only");

    expect(pin.getAttribute("aria-pressed")).toBe("false");
    pin.click();
    flushSync();
    expect(pin.getAttribute("aria-pressed")).toBe("true");
    pin.click();
    flushSync();

    await page.viewport(TO, 640);
    await frame();
    expect(words.getBoundingClientRect().width).toBeGreaterThan(40);
  });
});
