import { mount, unmount } from "svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { RecordingRow } from "../../../types";
import RowActions from "./RowActions.svelte";

/**
 * The row's menu, and the two-step delete inside it.
 *
 * Delete is a confirmation on the item itself rather than a modal: cheaper,
 * and it keeps the destructive action next to the thing it destroys. The menu
 * opens through its trigger and closes on Escape, Tab, focus leaving it or a
 * click outside.
 */

const row = { id: 1, pinned: false } as RecordingRow;
const tick = () => new Promise((r) => setTimeout(r, 0));

let host: HTMLElement | null = null;
let instance: Record<string, unknown> | null = null;

function render(props: Partial<Record<string, unknown>> = {}) {
  host = document.createElement("div");
  document.body.append(host);
  instance = mount(RowActions, {
    target: host,
    props: {
      row,
      onpin: () => {},
      ondelete: () => {},
      oninspect: () => {},
      showInspect: false,
      ...props,
    },
  });
  return host;
}

const trigger = (el: HTMLElement) =>
  el.querySelector<HTMLButtonElement>('[aria-label="Recording actions"]') as HTMLButtonElement;
const menu = (el: HTMLElement) => el.querySelector<HTMLElement>('[role="menu"]');
const deleteButton = (el: HTMLElement) =>
  el.querySelector<HTMLButtonElement>('[aria-label="Delete recording"]');
const itemsOf = (el: HTMLElement) =>
  Array.from(el.querySelectorAll<HTMLElement>('[role^="menuitem"]'));

/** Open the menu through its trigger, as a pointer does. */
async function open(el: HTMLElement) {
  trigger(el).click();
  await tick();
}

const key = (target: Element, k: string) =>
  target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));

afterEach(async () => {
  if (instance) await unmount(instance, { outro: false });
  host?.remove();
  instance = null;
  host = null;
  vi.useRealTimers();
});

describe("the menu", () => {
  it("is closed until the trigger is pressed, and aria-expanded follows", async () => {
    const el = render();
    expect(menu(el)).toBeNull();
    expect(trigger(el).getAttribute("aria-expanded")).toBe("false");

    await open(el);
    expect(menu(el)).not.toBeNull();
    expect(trigger(el).getAttribute("aria-expanded")).toBe("true");
    expect(trigger(el).getAttribute("aria-haspopup")).toBe("menu");
  });

  it("focuses the first item when it opens", async () => {
    const el = render();
    await open(el);
    expect(document.activeElement).toBe(itemsOf(el)[0]);
  });

  it("opens on the first item with ArrowDown", async () => {
    const el = render({ showInspect: true });
    key(trigger(el), "ArrowDown");
    await tick();
    expect(document.activeElement).toBe(itemsOf(el)[0]);
  });

  it("opens on the last item with ArrowUp", async () => {
    const el = render({ showInspect: true });
    key(trigger(el), "ArrowUp");
    await tick();
    const items = itemsOf(el);
    expect(document.activeElement).toBe(items[items.length - 1]);
  });

  it("moves with the arrows, wrapping at both ends, and jumps with Home and End", async () => {
    const el = render({ showInspect: true });
    await open(el);
    const items = itemsOf(el);
    expect(items).toHaveLength(3);

    key(items[0], "ArrowUp");
    expect(document.activeElement).toBe(items[2]);
    key(items[2], "ArrowDown");
    expect(document.activeElement).toBe(items[0]);
    key(items[0], "ArrowDown");
    expect(document.activeElement).toBe(items[1]);
    key(items[1], "End");
    expect(document.activeElement).toBe(items[2]);
    key(items[2], "Home");
    expect(document.activeElement).toBe(items[0]);
  });

  it("closes on Escape and returns focus to the trigger", async () => {
    const el = render();
    await open(el);
    key(itemsOf(el)[0], "Escape");
    await tick();
    expect(menu(el)).toBeNull();
    expect(document.activeElement).toBe(trigger(el));
  });

  it("closes on a pointerdown outside, and not on one inside", async () => {
    const el = render();
    await open(el);
    menu(el)?.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    await tick();
    expect(menu(el)).not.toBeNull();

    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    await tick();
    expect(menu(el)).toBeNull();
  });

  it("pins and closes, with focus back on the trigger", async () => {
    const onpin = vi.fn();
    const el = render({ onpin });
    await open(el);
    el.querySelector<HTMLButtonElement>(".pin-btn")?.click();
    await tick();
    expect(onpin).toHaveBeenCalledOnce();
    expect(menu(el)).toBeNull();
    expect(document.activeElement).toBe(trigger(el));
  });

  it("inspects and closes", async () => {
    const oninspect = vi.fn();
    const el = render({ oninspect, showInspect: true });
    await open(el);
    el.querySelector<HTMLButtonElement>(".dev-only")?.click();
    await tick();
    expect(oninspect).toHaveBeenCalledOnce();
    expect(menu(el)).toBeNull();
  });

  it("draws icons, not emoji", async () => {
    const el = render({ showInspect: true });
    await open(el);
    for (const emoji of ["\u{1F4CC}", "\u{1F5D1}", "\u{1F50E}"]) {
      expect(el.innerHTML).not.toContain(emoji);
    }
    expect(el.querySelectorAll("svg").length).toBeGreaterThanOrEqual(4);
  });
});

describe("the delete item", () => {
  it("arms on the first click rather than deleting, and keeps the menu open", async () => {
    const ondelete = vi.fn();
    const el = render({ ondelete });
    await open(el);

    deleteButton(el)?.click();
    await tick();

    expect(ondelete).not.toHaveBeenCalled();
    expect(deleteButton(el)?.textContent).toContain("Delete?");
    expect(menu(el)).not.toBeNull();
  });

  it("deletes on the second and closes", async () => {
    const ondelete = vi.fn();
    const el = render({ ondelete });
    await open(el);

    deleteButton(el)?.click();
    await tick();
    deleteButton(el)?.click();
    await tick();

    expect(ondelete).toHaveBeenCalledOnce();
    expect(menu(el)).toBeNull();
  });

  it("disarms itself after four seconds", async () => {
    vi.useFakeTimers();
    const el = render();
    trigger(el).click();
    await vi.advanceTimersByTimeAsync(0);

    deleteButton(el)?.click();
    await vi.advanceTimersByTimeAsync(0);
    expect(deleteButton(el)?.textContent).toContain("Delete?");

    await vi.advanceTimersByTimeAsync(4000);
    expect(deleteButton(el)?.textContent).not.toContain("Delete?");
  });

  it("goes back to needing two clicks after it disarms", async () => {
    vi.useFakeTimers();
    const ondelete = vi.fn();
    const el = render({ ondelete });
    trigger(el).click();
    await vi.advanceTimersByTimeAsync(0);

    deleteButton(el)?.click();
    await vi.advanceTimersByTimeAsync(4000);

    deleteButton(el)?.click();
    await vi.advanceTimersByTimeAsync(0);
    expect(ondelete).not.toHaveBeenCalled();
  });

  it("is disarmed by closing the menu", async () => {
    const ondelete = vi.fn();
    const el = render({ ondelete });
    await open(el);
    deleteButton(el)?.click();
    await tick();

    key(itemsOf(el)[0], "Escape");
    await tick();
    await open(el);
    expect(deleteButton(el)?.textContent).not.toContain("Delete?");
    deleteButton(el)?.click();
    await tick();
    expect(ondelete).not.toHaveBeenCalled();
  });
});

describe("the pin item", () => {
  it("reports the recording's state and asks to flip it", async () => {
    const onpin = vi.fn();
    const el = render({ onpin });
    await open(el);
    const pin = el.querySelector<HTMLButtonElement>(".pin-btn");
    expect(pin?.getAttribute("aria-checked")).toBe("false");
    expect(pin?.textContent).toContain("Pin");

    pin?.click();
    await tick();
    expect(onpin).toHaveBeenCalledOnce();
  });

  it("says Unpin on a pinned recording", async () => {
    const el = render({ row: { id: 1, pinned: true } });
    await open(el);
    const pin = el.querySelector<HTMLButtonElement>(".pin-btn");
    expect(pin?.getAttribute("aria-checked")).toBe("true");
    expect(pin?.textContent).toContain("Unpin");
  });
});

describe("reviewing", () => {
  it("has no button of its own: opening the row opens the review beside the player", () => {
    const el = render();
    expect(el.querySelector('[aria-label="Review this game"]')).toBeNull();
    expect(el.textContent).not.toContain("\u{1F4DD}");
  });
});

describe("the Upload item", () => {
  it("is in the menu only for a recording that can be uploaded, before Pin", async () => {
    const without = render();
    await open(without);
    expect(itemsOf(without).map((i) => i.textContent?.trim())).not.toContain("Upload");
    await unmount(instance as Record<string, unknown>, { outro: false });
    without.remove();

    const el = render({ canUpload: true });
    await open(el);
    const names = itemsOf(el).map((i) => i.textContent?.trim());
    expect(names.slice(0, 2)).toEqual(["Upload", "Pin"]);
  });

  it("asks for the upload and closes the menu", async () => {
    const onupload = vi.fn();
    const el = render({ canUpload: true, onupload });
    await open(el);
    el.querySelector<HTMLButtonElement>(".upload-btn")?.click();
    await tick();
    expect(onupload).toHaveBeenCalledWith(row);
    expect(menu(el)).toBeNull();
  });
});

describe("the Copy link item", () => {
  const url = "https://kagerec.gg/vod/V1";

  it("is in the menu only with an address, after Upload and before Pin", async () => {
    const without = render({ canUpload: true });
    await open(without);
    expect(itemsOf(without).map((i) => i.textContent?.trim())).not.toContain("Copy link");
    await unmount(instance as Record<string, unknown>, { outro: false });
    without.remove();

    const el = render({ canUpload: true, vodUrl: url });
    await open(el);
    expect(
      itemsOf(el)
        .map((i) => i.textContent?.trim())
        .slice(0, 3),
    ).toEqual(["Upload", "Copy link", "Pin"]);
    expect(el.querySelector(".copy-link-btn svg")).not.toBeNull();
  });

  it("hands the address on and closes the menu", async () => {
    const oncopylink = vi.fn();
    const el = render({ vodUrl: url, oncopylink });
    await open(el);
    el.querySelector<HTMLButtonElement>(".copy-link-btn")?.click();
    await tick();
    expect(oncopylink).toHaveBeenCalledWith(url);
    expect(menu(el)).toBeNull();
  });
});
