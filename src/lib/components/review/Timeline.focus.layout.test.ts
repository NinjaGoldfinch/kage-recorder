import { viewingWindow } from "kage-ui";
import { mount, unmount } from "svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";
import type { MarkerRow } from "../../../types";
import type { PlacedNote } from "../../review/notes";
import Timeline from "./Timeline.svelte";
import "../../styles/main.css";

/**
 * Focus on the timeline's markers and note pins, with real input in Chromium.
 *
 * The unit tests dispatch a click with a `detail` of 1 or 0 and so assume that
 * a real press and a real Enter raise those. This is what proves it: a click
 * with the pointer leaves nothing focused, and a glyph reached with Tab shows
 * `:focus-visible` and still seeks on Enter.
 */

const marker = {
  id: 1,
  recording_id: 1,
  game_time_s: 0,
  video_time_s: 90,
  kind: "kill",
  payload_json: "{}",
} as MarkerRow;

const note: PlacedNote = {
  note: { id: 7, game_id: 1, ts_ms: 90_000, kind: "note", body: "x", created_at: 0 },
  videoTimeS: 300,
};

let host: HTMLElement;
let instance: Record<string, unknown>;
const seeks: number[] = [];

function render(noteAtS = note.videoTimeS) {
  seeks.length = 0;
  host = document.createElement("div");
  host.style.width = "800px";
  document.body.append(host);
  instance = mount(Timeline, {
    target: host,
    props: {
      markers: [marker],
      samples: [],
      metric: "gold",
      window: viewingWindow(0, 600, 600),
      currentTimeS: 0,
      onmetric: () => {},
      onseek: (t: number) => seeks.push(t),
      onscrub: () => {},
      onscrubstart: () => {},
      notes: [{ ...note, videoTimeS: noteAtS }],
    },
  });
}

/** The button, once the timeline has measured its width and drawn the glyphs. */
async function find(selector: string): Promise<HTMLElement> {
  return vi.waitFor(() => {
    const button = host.querySelector<HTMLElement>(selector);
    if (!button) throw new Error(`no ${selector}`);
    return button;
  });
}

/** Tabs until `target` has focus, so the focus came from the keyboard. */
async function tabTo(target: Element) {
  for (let i = 0; i < 20 && document.activeElement !== target; i++) {
    await userEvent.tab();
  }
  expect(document.activeElement).toBe(target);
}

afterEach(async () => {
  await unmount(instance, { outro: false });
  host.remove();
  (document.activeElement as HTMLElement | null)?.blur();
});

describe.each([
  { name: "a marker glyph", selector: ".marker-glyph", at: 90 },
  { name: "a note pin", selector: ".note-pin", at: 300 },
])("$name", ({ selector, at }) => {
  it("does not keep focus after a pointer click, and still seeks", async () => {
    render();
    const button = await find(selector);
    await userEvent.click(button);
    expect(seeks).toEqual([at]);
    expect(document.activeElement).not.toBe(button);
    expect(button.matches(":focus-visible")).toBe(false);
  });

  it("shows :focus-visible when reached with Tab, and Enter seeks and keeps focus", async () => {
    render();
    const button = await find(selector);
    await tabTo(button);
    expect(button.matches(":focus-visible")).toBe(true);
    await userEvent.keyboard("{Enter}");
    expect(seeks).toEqual([at]);
    expect(document.activeElement).toBe(button);
  });
});

// Both seek to the same moment, so which button took each click is recorded.
it("gives a note and a marker at the same moment a click each", async () => {
  render(marker.video_time_s);
  const glyph = await find(".marker-glyph");
  const pin = await find(".note-pin");
  expect(pin.getBoundingClientRect().top).toBeGreaterThanOrEqual(
    glyph.getBoundingClientRect().bottom - 0.5,
  );
  const clicked: string[] = [];
  glyph.addEventListener("click", () => clicked.push("marker"));
  pin.addEventListener("click", () => clicked.push("note"));
  await userEvent.click(glyph);
  await userEvent.click(pin);
  expect(clicked).toEqual(["marker", "note"]);
  expect(seeks).toEqual([90, 90]);
});
