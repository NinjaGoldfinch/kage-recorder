import type { Component } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

/**
 * The imperative island.
 *
 * A `<video>`'s `currentTime` is not state anything should be diffing, so the
 * page holds a real element and talks to it directly. That makes it the
 * hardest part of the frontend to test and the part where a silent mistake
 * costs the most: the hotkeys are the **only** marker navigation available in
 * fullscreen, because the rich timeline is outside `.player-wrap`.
 *
 * The logic lives in `review/player.svelte.ts`, with its own tests. This tests
 * the page's wiring through its DOM: that a key reaches the right action, that
 * the guards hold, and that closing tears the session down. jsdom implements
 * no playback, so `test-setup.ts` makes the element inert.
 */

const call = vi.hoisted(() => vi.fn());
/** The review rail's game, answered by a fake daemon. */
const client = vi.hoisted(() => ({
  open_game_for_recording: vi.fn(),
  get_game_review: vi.fn(),
  save_game_review: vi.fn(),
  add_note: vi.fn(),
  update_note: vi.fn(),
  delete_note: vi.fn(),
}));
vi.mock("../../../bridge", () => ({
  call,
  client,
  hasDevCommands: vi.fn().mockResolvedValue(false),
  assetUrl: (p: string) => p,
}));
const showView = vi.hoisted(() => vi.fn());
/** Whatever the component subscribed with, so a test can move the view. */
const viewListeners = vi.hoisted(() => new Set<(view: string) => void>());
vi.mock("../../../router", () => ({
  showView,
  currentView: () => "review",
  onViewChange: (cb: (view: string) => void) => {
    viewListeners.add(cb);
    return () => viewListeners.delete(cb);
  },
  registerView: vi.fn(),
  initRouting: vi.fn(),
}));

let host: HTMLElement;
let instance: Record<string, unknown> | null = null;
let Review: Component;
let store: typeof import("../../stores/review.svelte");
type Svelte = typeof import("svelte");
let svelte: Svelte;

/** Typed loosely on purpose, but with every field the heading and its facts
 *  read, as a real row always has. */
const row = {
  id: 1,
  path: "C:/vods/1.mp4",
  started_at: 0,
  duration_s: null,
  queue: null,
  game_mode: null,
  champion: "Ahri",
  win: null,
  kda_k: null,
  kda_d: null,
  kda_a: null,
  cs: null,
  tier: null,
  division: null,
  lp_after: null,
  audio_tracks_json: null as string | null,
  scoreboard_json: null as string | null,
};

const marker = (video_time_s: number, kind = "kill") =>
  ({
    id: video_time_s,
    recording_id: 1,
    game_time_s: video_time_s,
    video_time_s,
    kind,
    payload_json: "{}",
  }) as never;

beforeEach(async () => {
  vi.resetModules();
  call.mockReset();
  call.mockResolvedValue([]);
  showView.mockReset();
  viewListeners.clear();
  for (const fn of Object.values(client)) fn.mockReset();
  client.open_game_for_recording.mockResolvedValue(70);
  client.get_game_review.mockResolvedValue({
    game: {
      id: 70,
      recording_id: 1,
      started_at: 0,
      ended_at: null,
      block_id: null,
      champion: "Ahri",
      matchup: null,
      result: "win",
      recording_offset_ms: null,
    },
    review: null,
    death_markers: null,
    objectives: [],
    takeaways: [],
    notes: [],
  });
  client.save_game_review.mockResolvedValue(null);

  svelte = await import("svelte");
  store = await import("../../stores/review.svelte");
  Review = (await import("./Review.svelte")).default;

  host = document.createElement("div");
  document.body.append(host);
});

afterEach(async () => {
  if (instance) await svelte.unmount(instance, { outro: false });
  host.remove();
  instance = null;
});

function render() {
  instance = svelte.mount(Review, { target: host });
  return host;
}

/** Opens a recording with `markers` and a known duration. */
async function open(markers: unknown[] = [], durationS = 600) {
  call.mockResolvedValueOnce(markers).mockResolvedValueOnce([]);
  await store.openRecording(row as never);
  store.setDuration(durationS);
  await Promise.resolve();
}

const video = (el: HTMLElement) => el.querySelector("video") as HTMLVideoElement;
const key = (k: string) =>
  document.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));

describe("loading a recording", () => {
  it("points the element at the file", async () => {
    const el = render();
    await open();
    await Promise.resolve();
    expect(video(el).getAttribute("src")).toContain("1.mp4");
  });

  it("shows the long heading, with the matchup", async () => {
    const el = render();
    await open();
    await Promise.resolve();
    expect(el.querySelector("h2")?.textContent).toContain("Ahri");
  });

  it("lists what is known about the game beside the heading", async () => {
    const el = render();
    call.mockResolvedValueOnce([]).mockResolvedValueOnce([]);
    await store.openRecording({ ...row, queue: 420, kda_k: 9, kda_d: 2, kda_a: 11 } as never);
    await Promise.resolve();
    const facts = el.querySelector(".review-facts")?.textContent ?? "";
    expect(facts).toContain("Ranked Solo");
    expect(facts).toContain("9 / 2 / 11");
    // The deaths reach the review too, for pre-filling it.
    await vi.waitFor(() =>
      expect(el.querySelector<HTMLInputElement>("#review-deaths")?.value).toBe("2"),
    );
  });

  it("says nothing about capture for a clean recording", async () => {
    const el = render();
    await open();
    await Promise.resolve();
    expect(el.querySelector(".review-without")).toBeNull();
  });

  /** What the recording lost (#10), stored with it, in full and as text. */
  it("says what the recording is without, with the reason, as text", async () => {
    const el = render();
    const reason = "<i>refused</i> (0x80070005)";
    call.mockResolvedValueOnce([]).mockResolvedValueOnce([]);
    await store.openRecording({
      ...row,
      diagnostics_json: JSON.stringify({
        capture_problems: [{ kind: "sourceFailed", source: "game", reason }],
      }),
    } as never);
    await Promise.resolve();
    const line = el.querySelector(".review-without");
    expect(line?.textContent).toBe(`Recorded without game audio (${reason}).`);
    expect(line?.querySelector("i")).toBeNull();
  });
});

describe("the hotkeys", () => {
  it("seeks with the arrows", async () => {
    const el = render();
    await open();
    await Promise.resolve();
    video(el).currentTime = 100;

    key("ArrowRight");
    expect(video(el).currentTime).toBe(105);
    key("ArrowLeft");
    expect(video(el).currentTime).toBe(100);
  });

  it("jumps between markers", async () => {
    const el = render();
    await open([marker(60), marker(120), marker(300)]);
    await Promise.resolve();
    video(el).currentTime = 0;

    key("]");
    expect(video(el).currentTime).toBe(60);
    key("]");
    expect(video(el).currentTime).toBe(120);
    key("[");
    expect(video(el).currentTime).toBe(60);
  });

  it("jumps between deaths only", async () => {
    const el = render();
    await open([marker(60, "kill"), marker(120, "death"), marker(300, "kill")]);
    await Promise.resolve();
    video(el).currentTime = 0;

    key("D");
    expect(video(el).currentTime).toBe(120);
  });

  it("clamps a seek to the window rather than landing in the tail", async () => {
    // Every seek goes through the same clamp, so nothing can land in the
    // skipped lead or the black tail past the end of the game.
    const el = render();
    await open([]);
    await Promise.resolve();
    video(el).currentTime = 0;

    for (let i = 0; i < 200; i++) key("ArrowRight");
    expect(video(el).currentTime).toBeLessThanOrEqual(store.review.window.end);
  });

  it("does nothing while typing", async () => {
    const el = render();
    await open();
    await Promise.resolve();
    video(el).currentTime = 100;

    const input = document.createElement("input");
    document.body.append(input);
    input.focus();
    key("ArrowRight");
    expect(video(el).currentTime).toBe(100);
    input.remove();
  });

  it("leaves the arrows to a focused select", async () => {
    // A `<select>` uses them; a `<button>` does not, which is why the guard
    // is on selects alone.
    const el = render();
    await open();
    await Promise.resolve();
    video(el).currentTime = 100;

    const select = document.createElement("select");
    document.body.append(select);
    select.focus();
    key("ArrowRight");
    expect(video(el).currentTime).toBe(100);
    select.remove();
  });

  it("still seeks with a focused button", async () => {
    const el = render();
    await open();
    await Promise.resolve();
    video(el).currentTime = 100;

    // Clicking a timeline glyph leaves a button focused, and that used to
    // kill seeking until you clicked elsewhere.
    const button = el.querySelector("button");
    button?.focus();
    key("ArrowRight");
    expect(video(el).currentTime).toBe(105);
  });

  it("plays with Space after a timeline pin is clicked, rather than pressing it again", async () => {
    // A note pin rather than a marker glyph only because jsdom gives the
    // timeline no width, and glyphs are clustered by pixels; both carry
    // `data-space-plays` (Timeline.test.ts).
    client.get_game_review.mockResolvedValue({
      ...(await client.get_game_review()),
      notes: [{ id: 5, game_id: 70, ts_ms: 90_000, kind: "good", body: "gank", created_at: 1 }],
    });
    const el = render();
    await open([marker(60)]);
    const pin = await vi.waitFor(() => {
      const found = el.querySelector<HTMLButtonElement>(".note-pin");
      if (!found) throw new Error("no pin on the timeline");
      return found;
    });
    pin.focus();
    pin.click();
    const clicked = video(el).currentTime;

    // Played on past it. A Space the pin kept for itself would press it and
    // snap the playhead back.
    video(el).currentTime = clicked + 15;
    const space = new KeyboardEvent("keydown", { key: " ", bubbles: true, cancelable: true });
    document.dispatchEvent(space);
    await Promise.resolve();
    expect(space.defaultPrevented, "the pin would still be pressed").toBe(true);
    expect(video(el).paused).toBe(false);
    expect(video(el).currentTime).toBe(clicked + 15);
  });
});

describe("the controls", () => {
  it("plays and pauses", async () => {
    const el = render();
    await open();
    await Promise.resolve();

    const play = el.querySelector<HTMLButtonElement>('[title^="Play"]');
    play?.click();
    await Promise.resolve();
    expect(el.querySelector('[title^="Pause"]')).not.toBeNull();
  });

  it("restarts from a player parked at the end of the window", async () => {
    // Otherwise play hits `stopAtWindowEnd` on the next frame and pauses
    // again: a button that visibly does nothing.
    const el = render();
    await open();
    await Promise.resolve();
    video(el).currentTime = store.review.window.end;

    el.querySelector<HTMLButtonElement>('[title^="Play"]')?.click();
    await Promise.resolve();
    expect(video(el).currentTime).toBe(store.review.window.start);
  });

  it("mutes and unmutes with the button and the key", async () => {
    const el = render();
    await open();
    await Promise.resolve();

    el.querySelector<HTMLButtonElement>('[title^="Mute"]')?.click();
    await Promise.resolve();
    expect(video(el).muted).toBe(true);

    key("m");
    await Promise.resolve();
    expect(video(el).muted).toBe(false);
  });

  it("treats dragging the slider to zero as muting", async () => {
    const el = render();
    await open();
    await Promise.resolve();

    const slider = el.querySelector<HTMLInputElement>(".volume-slider");
    if (!slider) throw new Error("no slider");
    slider.value = "0";
    slider.dispatchEvent(new Event("input", { bubbles: true }));
    await Promise.resolve();
    expect(video(el).muted).toBe(true);
  });

  it("changes the playback rate", async () => {
    const el = render();
    await open();
    await Promise.resolve();

    const select = el.querySelector<HTMLSelectElement>(".player-menu-panel select");
    if (!select) throw new Error("no rate select");
    select.value = "2";
    select.dispatchEvent(new Event("change", { bubbles: true }));
    await Promise.resolve();
    expect(video(el).playbackRate).toBe(2);
  });

  it("opens and closes the settings menu, and Escape closes it", async () => {
    const el = render();
    await open();
    await Promise.resolve();

    const panel = () => el.querySelector<HTMLElement>(".player-menu-panel");
    expect(panel()?.hidden).toBe(true);

    el.querySelector<HTMLButtonElement>('[title="Settings"]')?.click();
    await Promise.resolve();
    expect(panel()?.hidden).toBe(false);

    // Guarded on the menu being open, so it never shadows the user agent's
    // own Escape-exits-fullscreen.
    key("Escape");
    await Promise.resolve();
    expect(panel()?.hidden).toBe(true);
  });

  it("never reloads the file for a change of speed, volume or mute", async () => {
    // Each of these once re-ran the load effect: `src` was assigned again, which
    // sends the video back to the start, and the game review was reopened.
    const assigned = vi.fn();
    const descriptor = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "src");
    if (!descriptor) throw new Error("no src descriptor");
    Object.defineProperty(HTMLMediaElement.prototype, "src", {
      ...descriptor,
      set(this: HTMLMediaElement, value: string) {
        assigned(value);
        descriptor.set?.call(this, value);
      },
    });
    try {
      const el = render();
      await open();
      await vi.waitFor(() => expect(assigned).toHaveBeenCalledTimes(1));

      const select = el.querySelector<HTMLSelectElement>(".player-menu-panel select");
      if (!select) throw new Error("no rate select");
      select.value = "2";
      select.dispatchEvent(new Event("change", { bubbles: true }));
      await Promise.resolve();

      const slider = el.querySelector<HTMLInputElement>(".volume-slider");
      if (!slider) throw new Error("no slider");
      slider.value = "0.5";
      slider.dispatchEvent(new Event("input", { bubbles: true }));
      await Promise.resolve();

      el.querySelector<HTMLButtonElement>('[title^="Mute"]')?.click();
      await Promise.resolve();
      key("m");
      await Promise.resolve();
      await Promise.resolve();

      expect(video(el).playbackRate).toBe(2);
      expect(assigned).toHaveBeenCalledTimes(1);
      expect(client.open_game_for_recording).toHaveBeenCalledTimes(1);
    } finally {
      Object.defineProperty(HTMLMediaElement.prototype, "src", descriptor);
    }
  });
});

describe("audio tracks", () => {
  const layout = JSON.stringify({
    tracks: [{ label: "Everything" }, { label: "Game" }, { label: "Mic" }],
  });

  it("offers the picker only for a recording with stems", async () => {
    const el = render();
    await open();
    await Promise.resolve();
    expect(el.querySelector<HTMLElement>("label[hidden]")).not.toBeNull();

    call.mockResolvedValueOnce([]).mockResolvedValueOnce([]);
    await store.openRecording({ ...row, id: 2, audio_tracks_json: layout } as never);
    store.setDuration(600);
    await Promise.resolve();
    expect(el.querySelector<HTMLSelectElement>('[aria-label="Audio track"]')).not.toBeNull();
  });

  it("extracts a stem for any track but the mix, and mutes the video", async () => {
    // Track 0 is the combined mix and plays straight off the element;
    // WebView2 gives no way to select among one `<video>`'s audio tracks.
    const el = render();
    call.mockResolvedValueOnce([]).mockResolvedValueOnce([]);
    await store.openRecording({ ...row, audio_tracks_json: layout } as never);
    store.setDuration(600);
    await Promise.resolve();

    call.mockResolvedValueOnce("C:/vods/1.track2.m4a");
    const select = el.querySelector<HTMLSelectElement>('[aria-label="Audio track"]');
    if (!select) throw new Error("no track picker");
    select.value = "2";
    select.dispatchEvent(new Event("change", { bubbles: true }));
    await Promise.resolve();
    await Promise.resolve();

    expect(call).toHaveBeenCalledWith("extract_audio_track", {
      recordingPath: "C:/vods/1.mp4",
      trackIndex: 2,
    });
    // Or the combined mix and the isolated stem would play on top of each
    // other.
    expect(video(el).muted).toBe(true);
  });
});

describe("the review rail", () => {
  it("loads the recording's game review beside the player", async () => {
    const el = render();
    await open();
    await vi.waitFor(() => expect(client.get_game_review).toHaveBeenCalledWith(70));
    expect(client.open_game_for_recording).toHaveBeenCalledWith(1);
    expect(el.querySelector(".review-rail #rail-panel-review")?.hasAttribute("hidden")).toBe(false);
    await vi.waitFor(() => expect(el.querySelector("#review-clear")).not.toBeNull());
  });

  it("lists the events in their own tab, and seeks from them", async () => {
    const el = render();
    await open([marker(60), marker(120)]);
    await Promise.resolve();
    const events = el.querySelector<HTMLButtonElement>("#rail-tab-events");
    expect(events?.textContent).toContain("2");
    events?.click();
    await Promise.resolve();
    expect(el.querySelector("#rail-panel-events")?.hasAttribute("hidden")).toBe(false);
    expect(el.querySelector("#rail-panel-review")?.hasAttribute("hidden")).toBe(true);
    el.querySelectorAll<HTMLElement>(".marker-list li")[1]?.click();
    expect(video(el).currentTime).toBe(120);
  });

  it("writes an unsaved review when the player closes", async () => {
    const el = render();
    await open();
    const notes = await vi.waitFor(() => {
      const found = el.querySelector<HTMLInputElement>("#review-clear");
      if (!found) throw new Error("form not loaded");
      return found;
    });
    notes.value = "2:58";
    notes.dispatchEvent(new Event("input", { bubbles: true }));
    el.querySelector<HTMLButtonElement>(".back-btn")?.click();
    await vi.waitFor(() =>
      expect(client.save_game_review).toHaveBeenCalledWith(
        70,
        expect.objectContaining({ first_clear_ms: 178_000 }),
      ),
    );
  });
});

describe("the page going away and coming back", () => {
  afterEach(() => vi.useRealTimers());

  /** Types an answer with the autosave's delay under a fake clock. */
  async function typeAnswer() {
    const el = render();
    await open();
    const field = await vi.waitFor(() => {
      const found = el.querySelector<HTMLInputElement>("#review-clear");
      if (!found) throw new Error("form not loaded");
      return found;
    });
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    field.value = "2:58";
    field.dispatchEvent(new Event("input", { bubbles: true }));
    expect(client.save_game_review).not.toHaveBeenCalled();
  }

  const visibilityChange = async () => {
    document.dispatchEvent(new Event("visibilitychange"));
    for (let i = 0; i < 6; i++) await Promise.resolve();
  };

  it("saves a typed answer as the page hides, without waiting for the delay", async () => {
    await typeAnswer();
    await visibilityChange();
    expect(client.save_game_review).toHaveBeenCalledWith(
      70,
      expect.objectContaining({ first_clear_ms: 178_000 }),
    );
  });

  it("retries a failed save when the page comes back", async () => {
    client.save_game_review.mockRejectedValueOnce(new Error("daemon away"));
    await typeAnswer();
    await visibilityChange();
    expect(client.save_game_review).toHaveBeenCalledTimes(1);
    await visibilityChange();
    expect(client.save_game_review).toHaveBeenCalledTimes(2);
  });
});

describe("theatre mode", () => {
  afterEach(() => localStorage.clear());

  const rail = (el: HTMLElement) => el.querySelector<HTMLElement>(".review-rail");

  it("folds the rail away with the button and brings it back with t", async () => {
    const el = render();
    await open();
    await Promise.resolve();
    expect(rail(el)?.hidden).toBe(false);

    el.querySelector<HTMLButtonElement>(".rail-toggle")?.click();
    await Promise.resolve();
    expect(rail(el)?.hidden).toBe(true);
    expect(el.querySelector(".review-layout")?.classList.contains("rail-closed")).toBe(true);
    expect(el.querySelector(".rail-toggle")?.getAttribute("aria-pressed")).toBe("true");

    key("t");
    await Promise.resolve();
    expect(rail(el)?.hidden).toBe(false);
  });

  it("is remembered for the next VOD", async () => {
    let el = render();
    await open();
    key("t");
    await Promise.resolve();
    await svelte.unmount(instance as Record<string, unknown>, { outro: false });
    instance = null;

    el = render();
    await open();
    await Promise.resolve();
    expect(rail(el)?.hidden).toBe(true);
  });

  it("does not fold the rail while typing in it", async () => {
    const el = render();
    await open();
    const notes = await vi.waitFor(() => {
      const found = el.querySelector<HTMLInputElement>("#review-clear");
      if (!found) throw new Error("form not loaded");
      return found;
    });
    notes.focus();
    key("t");
    await Promise.resolve();
    expect(rail(el)?.hidden).toBe(false);
  });
});

describe("notes while watching", () => {
  afterEach(() => localStorage.clear());

  /** Resolves once the form has loaded: any of its fields would do. */
  const notesBox = (el: HTMLElement) =>
    vi.waitFor(() => {
      const found = el.querySelector<HTMLInputElement>("#review-clear");
      if (!found) throw new Error("form not loaded");
      return found;
    });

  const composer = (el: HTMLElement) =>
    vi.waitFor(() => {
      const found = el.querySelector<HTMLElement>(".note-composer");
      if (!found) throw new Error("no note editor");
      return found;
    });

  /** A key pressed inside the editor, where the element sees it first. */
  const keyIn = (target: Element, k: string) =>
    target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));

  const savedNote = (over: Record<string, unknown> = {}) => ({
    id: 5,
    game_id: 70,
    ts_ms: 90_000,
    kind: "good",
    body: "nice gank",
    created_at: 1,
    ...over,
  });

  it("n pauses and opens a note at the playhead, ready to type", async () => {
    const el = render();
    await open([marker(60)]);
    await notesBox(el);
    video(el).currentTime = 125;
    await video(el).play();
    key("n");
    const editor = await composer(el);
    expect(video(el).paused).toBe(true);
    expect(editor.textContent).toContain("Note at 2:05");
    expect(document.activeElement).toBe(editor.querySelector('[aria-label="Note"]'));
    expect(editor.querySelector<HTMLSelectElement>('[aria-label="Kind"]')?.value).toBe("note");
  });

  /** Opens the editor on the first recording and types into it, leaves by
   *  `leave`, opens a second recording and finds no editor. */
  async function leftBehind(leave: (el: HTMLElement) => void) {
    const el = render();
    await open();
    await notesBox(el);
    key("n");
    const editor = await composer(el);
    const field = editor.querySelector<HTMLTextAreaElement>('[aria-label="Note"]')!;
    field.value = "half a thought";
    field.dispatchEvent(new Event("input", { bubbles: true }));
    expect(el.querySelector(".note-composer")).not.toBeNull();

    leave(el);
    await Promise.resolve();

    call.mockResolvedValueOnce([]).mockResolvedValueOnce([]);
    await store.openRecording({ ...row, id: 2, path: "C:/vods/2.mp4" } as never);
    store.setDuration(600);
    await notesBox(el);
    expect(el.querySelector(".note-composer")).toBeNull();
    expect(client.add_note).not.toHaveBeenCalled();
  }

  it("Back closes the note editor, discarding what was typed", async () => {
    await leftBehind((el) => el.querySelector<HTMLButtonElement>(".back-btn")?.click());
  });

  it("a view change closes the note editor too", async () => {
    await leftBehind(() => {
      for (const cb of viewListeners) cb("objectives");
    });
  });

  it("Enter saves it in game time, with the kind picked from the dropdown", async () => {
    client.add_note.mockResolvedValue(savedNote({ id: 9, ts_ms: 125_000, kind: "mistake" }));
    const el = render();
    await open([marker(60)]);
    await notesBox(el);
    video(el).currentTime = 125;
    key("n");
    const editor = await composer(el);

    const kind = editor.querySelector<HTMLSelectElement>(
      '[aria-label="Kind"]',
    ) as HTMLSelectElement;
    kind.value = "mistake";
    kind.dispatchEvent(new Event("change", { bubbles: true }));
    const text = editor.querySelector<HTMLTextAreaElement>(
      '[aria-label="Note"]',
    ) as HTMLTextAreaElement;
    text.value = "burnt flash";
    text.dispatchEvent(new Event("input", { bubbles: true }));
    keyIn(text, "Enter");

    await vi.waitFor(() =>
      expect(client.add_note).toHaveBeenCalledWith(70, 125_000, "mistake", "burnt flash"),
    );
    await vi.waitFor(() => expect(el.querySelector(".note-composer")).toBeNull());
  });

  it("Escape cancels without saving, and m in a note is a letter, not mute", async () => {
    const el = render();
    await open();
    await notesBox(el);
    key("n");
    const editor = await composer(el);
    const text = editor.querySelector('[aria-label="Note"]') as HTMLTextAreaElement;
    keyIn(text, "m");
    expect(video(el).muted).toBe(false);
    keyIn(text, "Escape");
    await vi.waitFor(() => expect(el.querySelector(".note-composer")).toBeNull());
    expect(client.add_note).not.toHaveBeenCalled();
  });

  it("works in theatre mode without unfolding the rail", async () => {
    const el = render();
    await open();
    await notesBox(el);
    key("t");
    await Promise.resolve();
    key("n");
    await composer(el);
    expect(el.querySelector<HTMLElement>(".review-rail")?.hidden).toBe(true);
  });

  it("the Events tab's + Note button does the same as n", async () => {
    const el = render();
    await open();
    await notesBox(el);
    expect(el.querySelector("#rail-panel-review .stamp-btn")).toBeNull();
    el.querySelector<HTMLButtonElement>("#rail-panel-events .stamp-btn")?.click();
    await composer(el);
  });

  it("draws saved notes on the timeline and lists them in the Events tab", async () => {
    client.get_game_review.mockResolvedValue({
      ...(await client.get_game_review()),
      notes: [savedNote()],
    });
    const el = render();
    await open([marker(60)]);
    await vi.waitFor(() => expect(el.querySelectorAll(".note-pin")).toHaveLength(1));
    expect(el.querySelector(".note-pin")?.getAttribute("aria-label")).toContain("nice gank");
    expect(el.querySelector(".note-row")?.textContent).toContain("nice gank");
  });

  it("edits a note from the Events tab in the player's editor, and deletes it there", async () => {
    client.get_game_review.mockResolvedValue({
      ...(await client.get_game_review()),
      notes: [savedNote()],
    });
    client.update_note.mockResolvedValue(savedNote({ body: "great gank" }));
    client.delete_note.mockResolvedValue(null);
    const el = render();
    await open([marker(60)]);
    const row = await vi.waitFor(() => {
      const found = el.querySelector<HTMLElement>(".note-row");
      if (!found) throw new Error("no note row");
      return found;
    });

    row.querySelector<HTMLButtonElement>('[aria-label="Edit note"]')?.click();
    const text = await vi.waitFor(() => {
      const found = el.querySelector<HTMLTextAreaElement>('.note-composer [aria-label="Note"]');
      if (!found) throw new Error("not editing");
      return found;
    });
    expect(text.value).toBe("nice gank");
    text.value = "great gank";
    text.dispatchEvent(new Event("input", { bubbles: true }));
    keyIn(text, "Enter");
    await vi.waitFor(() =>
      expect(client.update_note).toHaveBeenCalledWith(5, "good", "great gank"),
    );
    await vi.waitFor(() =>
      expect(el.querySelector(".note-row")?.textContent).toContain("great gank"),
    );
    // Saved, so the editor is gone, and it never opened in the row.
    expect(el.querySelector(".note-composer")).toBeNull();
    expect(el.querySelector(".note-row textarea")).toBeNull();

    el.querySelector<HTMLButtonElement>('[aria-label="Delete note"]')?.click();
    await vi.waitFor(() => expect(client.delete_note).toHaveBeenCalledWith(5));
    await vi.waitFor(() => expect(el.querySelector(".note-row")).toBeNull());
  });

  it("Escape hands the keys back to the player, and Ctrl+Space plays from a field", async () => {
    const el = render();
    await open();
    const notes = await notesBox(el);
    notes.focus();
    document.dispatchEvent(
      new KeyboardEvent("keydown", { key: " ", ctrlKey: true, bubbles: true }),
    );
    await Promise.resolve();
    expect(video(el).paused).toBe(false);

    key("Escape");
    expect(document.activeElement).not.toBe(notes);
    key(" ");
    await Promise.resolve();
    expect(video(el).paused).toBe(true);
  });
});

describe("closing", () => {
  it("tears the session down and goes back to the library", async () => {
    const el = render();
    await open([marker(60)]);
    await Promise.resolve();

    el.querySelector<HTMLButtonElement>(".back-btn")?.click();
    await Promise.resolve();

    expect(store.review.isOpen).toBe(false);
    expect(showView).toHaveBeenCalledWith("library");
    expect(video(el).getAttribute("src")).toBeNull();
  });

  it("also closes when the app bar leaves the review for another view", async () => {
    // Left open behind Objectives, the hidden video kept playing, and opening
    // the same recording again found it unchanged: the file never reloaded,
    // the duration stayed zero, and the player could neither play nor draw.
    const el = render();
    await open([marker(60)]);
    await Promise.resolve();

    for (const cb of viewListeners) cb("objectives");
    await Promise.resolve();

    expect(store.review.isOpen).toBe(false);
    expect(video(el).getAttribute("src")).toBeNull();

    await open([marker(60)]);
    await Promise.resolve();
    expect(video(el).getAttribute("src")).toBe(row.path);
  });

  it("stops listening once unmounted", async () => {
    render();
    await Promise.resolve();
    expect(viewListeners.size).toBe(1);
    if (instance) await svelte.unmount(instance, { outro: false });
    instance = null;
    expect(viewListeners.size).toBe(0);
  });
});

/** jsdom lays nothing out, so a track has to be told how wide it is. */
function sized(track: HTMLElement, width = 200, left = 0) {
  track.getBoundingClientRect = () =>
    ({
      left,
      width,
      right: left + width,
      top: 0,
      bottom: 10,
      height: 10,
      x: left,
      y: 0,
    }) as DOMRect;
}

/**
 * The element's own `duration`, which is not the store's.
 *
 * `setDuration` tells the store how long the recording is; the guards in the
 * component read `video.duration`, and jsdom's inert element leaves that NaN.
 */
function stampDuration(v: HTMLVideoElement, seconds: number) {
  Object.defineProperty(v, "duration", { value: seconds, configurable: true });
}

describe("scrubbing", () => {
  /** jsdom has no `PointerEvent`, so a MouseEvent carries the two fields the
   *  handler reads. Dispatching a real event rather than calling the handler
   *  keeps Svelte's delegation in the path being tested. */
  function down(track: HTMLElement, clientX: number) {
    const event = new MouseEvent("pointerdown", { clientX, bubbles: true });
    Object.defineProperty(event, "pointerId", { value: 1 });
    track.dispatchEvent(event);
  }

  it("seeks to the fraction of the window the pointer fell at", async () => {
    const el = render();
    await open([], 600);
    await Promise.resolve();
    const track = el.querySelector<HTMLElement>(".player-scrub");
    if (!track) throw new Error("no progress track");
    sized(track);
    stampDuration(video(el), 600);

    down(track, 100);
    const { start, span } = store.review.window;
    expect(video(el).currentTime).toBeCloseTo(start + span * 0.5, 3);
  });

  it("clamps a pointer that left the track rather than seeking outside it", async () => {
    const el = render();
    await open([], 600);
    await Promise.resolve();
    const track = el.querySelector<HTMLElement>(".player-scrub");
    if (!track) throw new Error("no progress track");
    sized(track);
    stampDuration(video(el), 600);

    down(track, -500);
    expect(video(el).currentTime).toBeCloseTo(store.review.window.start, 3);

    down(track, 5000);
    const { start, span } = store.review.window;
    expect(video(el).currentTime).toBeCloseTo(start + span, 3);
  });

  it("does nothing on a track with no width, rather than dividing by zero", async () => {
    const el = render();
    await open([], 600);
    await Promise.resolve();
    const track = el.querySelector<HTMLElement>(".player-scrub");
    if (!track) throw new Error("no progress track");
    sized(track, 0);
    stampDuration(video(el), 600);
    video(el).currentTime = 42;

    down(track, 10);
    expect(video(el).currentTime).toBe(42);
  });

  it("survives a pointer capture that throws, because the seek matters more", async () => {
    const el = render();
    await open([], 600);
    await Promise.resolve();
    const track = el.querySelector<HTMLElement>(".player-scrub");
    if (!track) throw new Error("no progress track");
    sized(track);
    stampDuration(video(el), 600);
    track.setPointerCapture = () => {
      throw new Error("no capture in jsdom");
    };

    down(track, 100);
    expect(video(el).currentTime).toBeGreaterThan(0);
  });
});

describe("the end of the window", () => {
  /**
   * #119: playback stops at the end of the viewing window rather than running
   * into the black tail. Checked from `timeupdate` as well as the rAF loop,
   * because the loop only runs while frames are produced and `timeupdate`
   * keeps firing at ~4 Hz regardless.
   */
  it("pauses and clamps when playback reaches it", async () => {
    const el = render();
    await open([], 600);
    await Promise.resolve();

    const v = video(el);
    Object.defineProperty(v, "paused", { value: false, configurable: true });
    // Longer than the window, or there is no tail to protect and the guard
    // correctly does nothing.
    stampDuration(v, 1000);
    const end = store.review.window.end;
    v.currentTime = end + 2;
    v.dispatchEvent(new Event("timeupdate"));

    // Clamped rather than left a few milliseconds past: "27:20 / 27:18" is
    // the kind of thing that looks like a bug.
    expect(v.currentTime).toBe(end);
  });

  it("leaves playback alone before it gets there", async () => {
    const el = render();
    await open([], 600);
    await Promise.resolve();

    const v = video(el);
    Object.defineProperty(v, "paused", { value: false, configurable: true });
    stampDuration(v, 1000);
    v.currentTime = 5;
    v.dispatchEvent(new Event("timeupdate"));
    expect(v.currentTime).toBe(5);
  });
});

describe("clicking the video", () => {
  /**
   * Restored after WS4.5 dropped it: `review.ts` bound a click handler to the
   * element and the migration rebuilt the `<video>` without one, so the only
   * way to pause was the button or the spacebar. Found on Windows, because
   * nothing in CI clicks anything.
   */
  it("toggles playback", async () => {
    const el = render();
    await open([], 600);
    await Promise.resolve();

    const v = video(el);
    expect(v.paused).toBe(true);
    v.click();
    await Promise.resolve();
    expect(v.paused).toBe(false);

    v.click();
    await Promise.resolve();
    expect(v.paused).toBe(true);
  });

  it("does not toggle on the click that dismisses the settings menu", async () => {
    // The click that closes the menu lands on a frame the user was not aiming
    // at. `review.ts` guarded this with the same flag.
    const el = render();
    await open([], 600);
    await Promise.resolve();

    const gear = el.querySelector<HTMLButtonElement>(".player-menu > button");
    if (!gear) throw new Error("no settings button");
    gear.click();
    await Promise.resolve();

    // On the element, not on `document`: a real pointerdown always targets an
    // element and bubbles, and the handler reads `closest` off the target.
    const v = video(el);
    v.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
    v.click();
    await Promise.resolve();

    expect(v.paused, "the dismissing click also toggled playback").toBe(true);
  });

  it("still toggles on the next click, once the menu is closed", async () => {
    const el = render();
    await open([], 600);
    await Promise.resolve();

    const v = video(el);
    v.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
    v.click();
    await Promise.resolve();
    expect(v.paused).toBe(false);
  });
});

describe("a recording whose file is still being finished", () => {
  const pending = { ...row, file_pending: true };
  const settled = { ...row, file_pending: false, duration_s: 540 };
  const asks = (name: string) => call.mock.calls.filter(([c]) => c === name).length;

  /** Answers the library's list with `rows`, and everything else with `[]`. */
  function answerLibrary(rows: unknown[]) {
    call.mockImplementation(async (name: string) => (name === "list_recordings" ? rows : []));
  }

  it("sets no file and says it is still being finished", async () => {
    const el = render();
    await store.openRecording(pending as never);
    await Promise.resolve();
    expect(video(el).getAttribute("src")).toBeNull();
    expect(el.querySelector(".video-finishing")?.textContent).toContain("still being finished");
  });

  it("opens the trimmed file, and asks for the rebased timeline, once the library says it is final", async () => {
    const el = render();
    const { refreshLibrary } = await import("../../stores/library.svelte");
    await store.openRecording(pending as never);
    await vi.waitFor(() => expect(client.open_game_for_recording).toHaveBeenCalledTimes(1));
    const before = asks("get_recording_markers");

    answerLibrary([settled]);
    await refreshLibrary();

    await vi.waitFor(() => expect(video(el).getAttribute("src")).toContain("1.mp4"));
    expect(el.querySelector(".video-finishing")).toBeNull();
    expect(asks("get_recording_markers")).toBe(before + 1);
    expect(asks("get_recording_samples")).toBe(before + 1);
    expect(store.review.recording?.duration_s).toBe(540);
    expect(client.open_game_for_recording).toHaveBeenCalledTimes(1);
  });

  it("keeps waiting while the library still says it is owed", async () => {
    const el = render();
    const { refreshLibrary } = await import("../../stores/library.svelte");
    await store.openRecording(pending as never);
    answerLibrary([pending]);
    await refreshLibrary();
    await Promise.resolve();
    expect(video(el).getAttribute("src")).toBeNull();
    expect(el.querySelector(".video-finishing")).not.toBeNull();
  });

  it("does not reload a settled recording when the library refreshes", async () => {
    const el = render();
    const { refreshLibrary } = await import("../../stores/library.svelte");
    await open();
    await Promise.resolve();
    const v = video(el);
    expect(v.getAttribute("src")).toContain("1.mp4");
    v.setAttribute("src", "playing.mp4");
    const markerAsks = asks("get_recording_markers");

    answerLibrary([{ ...row, file_pending: false, pinned: true }]);
    await refreshLibrary();
    await Promise.resolve();

    expect(v.getAttribute("src")).toBe("playing.mp4");
    expect(asks("get_recording_markers")).toBe(markerAsks);
  });

  it("does not open a note editor", async () => {
    const el = render();
    await store.openRecording(pending as never);
    await vi.waitFor(() => expect(client.get_game_review).toHaveBeenCalled());
    await Promise.resolve();
    key("n");
    await Promise.resolve();
    expect(el.querySelector(".note-composer")).toBeNull();
  });
});

describe("the events on the bar", () => {
  const dots = (el: HTMLElement) => [...el.querySelectorAll<HTMLButtonElement>(".event-dot")];

  async function withDots() {
    const el = render();
    await open([marker(60), marker(300, "death"), marker(301)]);
    await Promise.resolve();
    svelte.flushSync();
    stampDuration(video(el), 600);
    return el;
  }

  function pointer(el: Element, type: string, clientX: number) {
    const event = new MouseEvent(type, { bubbles: true, clientX, detail: 1 });
    Object.defineProperty(event, "pointerId", { value: 1 });
    el.dispatchEvent(event);
  }

  it("draws one dot for events too close to tell apart, and names them all", async () => {
    const el = await withDots();
    expect(dots(el)).toHaveLength(2);
    const { start } = store.review.window;
    expect(start).toBeLessThan(60);
    expect(dots(el)[1].getAttribute("aria-label")).toMatch(/; /);
  });

  it("seeks to the event on a click, and lets the dot go", async () => {
    const el = await withDots();
    dots(el)[0].focus();
    pointer(dots(el)[0], "pointerdown", 50);
    pointer(dots(el)[0], "click", 50);
    expect(video(el).currentTime).toBe(60);
    expect(document.activeElement).toBe(document.body);
  });

  it("scrubs when a press on a dot moves, and does not jump back to the event", async () => {
    const el = await withDots();
    const track = el.querySelector<HTMLElement>(".player-scrub") as HTMLElement;
    sized(track);
    pointer(dots(el)[0], "pointerdown", 50);
    pointer(dots(el)[0], "pointermove", 52);
    expect(video(el).currentTime).not.toBeGreaterThan(60);
    pointer(dots(el)[0], "pointermove", 100);
    const { start, span } = store.review.window;
    expect(video(el).currentTime).toBeCloseTo(start + span / 2, 3);
    dots(el)[0].focus();
    pointer(track, "click", 100);
    pointer(dots(el)[0], "click", 100);
    expect(video(el).currentTime).toBeCloseTo(start + span / 2, 3);
    // Left focused, it would hold the controls up for the rest of the game.
    expect(document.activeElement).toBe(document.body);
  });

  it("says what a dot is while the pointer is on it", async () => {
    const el = await withDots();
    dots(el)[1].dispatchEvent(new MouseEvent("pointerenter"));
    svelte.flushSync();
    expect(el.querySelectorAll(".event-dot-label p")).toHaveLength(2);
    dots(el)[1].dispatchEvent(new MouseEvent("pointerleave"));
    svelte.flushSync();
    expect(el.querySelector(".event-dot-label")).toBeNull();
  });
});

describe("the key help", () => {
  it("opens on ?, keeps the player's keys quiet, and closes on Close", async () => {
    const el = render();
    await open();
    await Promise.resolve();
    svelte.flushSync();
    const dialog = el.querySelector<HTMLDialogElement>(".key-help") as HTMLDialogElement;
    expect(dialog.open).toBe(false);
    key("?");
    svelte.flushSync();
    expect(dialog.open).toBe(true);
    video(el).currentTime = 100;
    key("ArrowRight");
    expect(video(el).currentTime).toBe(100);
    dialog.querySelector("button")?.click();
    svelte.flushSync();
    expect(dialog.open).toBe(false);
    key("ArrowRight");
    expect(video(el).currentTime).toBe(105);
  });
});

describe("which tab the rail opens on", () => {
  const board = JSON.stringify({
    our_team: "ORDER",
    players: [
      {
        champion: "Garen",
        team: "ORDER",
        level: 1,
        kills: 0,
        deaths: 0,
        assists: 0,
        cs: 0,
        items: [],
        spells: [],
      },
    ],
  });
  async function openRow(over: object) {
    call.mockResolvedValueOnce([]).mockResolvedValueOnce([]);
    await store.openRecording({ ...row, ...over } as never);
    svelte.flushSync();
  }
  const current = (el: HTMLElement) =>
    el.querySelector('.rail-tabs [aria-selected="true"]')?.id.replace("rail-tab-", "");

  it("lists the scoreboard, then the review, then the events", () => {
    const tabs = [...render().querySelectorAll(".rail-tabs [role=tab]")].map((t) => t.id);
    expect(tabs).toEqual(["rail-tab-scoreboard", "rail-tab-review", "rail-tab-events"]);
  });

  it("is the scoreboard when there is one, and the review when there is not", async () => {
    const el = render();
    await openRow({ id: 1, scoreboard_json: board });
    expect(current(el)).toBe("scoreboard");
    await openRow({ id: 2, scoreboard_json: null });
    expect(current(el)).toBe("review");
  });

  it("does not move when a board arrives for the recording already open", async () => {
    const el = render();
    await openRow({ id: 1, scoreboard_json: null });
    await openRow({ id: 1, scoreboard_json: board });
    expect(current(el)).toBe("review");
  });

  it("stays on a tab the person chose", async () => {
    const el = render();
    await openRow({ id: 1, scoreboard_json: null });
    el.querySelector<HTMLButtonElement>("#rail-tab-events")?.click();
    await openRow({ id: 2, scoreboard_json: board });
    expect(current(el)).toBe("events");
  });
});

describe("the scoreboard tab", () => {
  const someone = (over: object) => ({
    champion: "Garen",
    team: "ORDER",
    level: 12,
    kills: 1,
    deaths: 2,
    assists: 3,
    cs: 150,
    items: [],
    spells: [],
    ...over,
  });

  async function openBoard(scoreboard_json: string | null) {
    const el = render();
    call.mockResolvedValueOnce([]).mockResolvedValueOnce([]);
    await store.openRecording({ ...row, win: true, scoreboard_json } as never);
    await Promise.resolve();
    el.querySelector<HTMLButtonElement>("#rail-tab-scoreboard")?.click();
    svelte.flushSync();
    const panel = el.querySelector<HTMLElement>("#rail-panel-scoreboard") as HTMLElement;
    expect(panel.hidden).toBe(false);
    return panel;
  }

  it("draws both sides, who we are and how it went", async () => {
    const panel = await openBoard(
      JSON.stringify({
        our_team: "CHAOS",
        players: [
          someone({ gold: 12_350, damage: 940 }),
          someone({ champion: "Ahri", team: "CHAOS", is_us: true, position: "Middle" }),
        ],
      }),
    );
    const text = (n: number) =>
      panel.querySelectorAll(".board-side")[n].textContent?.replace(/\s+/g, " ") ?? "";
    expect(text(0)).toContain("Blue side · Defeat · 1 kill · 12.4k gold");
    expect(
      [...panel.querySelectorAll(".board-row")[0].querySelectorAll("td")].map((c) => c.textContent),
    ).toEqual(["1/2/3", "150", "12.4k", "940"]);
    expect(text(1)).toContain("Red side · Victory · 1 kill");
    expect(text(1)).toMatch(/Ahri\s*Middle · you/);
    // A live board knows nobody's gold: said, not guessed.
    expect(
      [...panel.querySelectorAll(".board-row")[1].querySelectorAll("td")].map((c) => c.textContent),
    ).toEqual(["1/2/3", "150", "–", "–"]);
  });

  it("says so when a recording has none", async () => {
    const panel = await openBoard(null);
    expect(panel.textContent).toContain("No scoreboard was saved");
    expect(panel.querySelector("table")).toBeNull();
  });

  it("draws a champion's name as text", async () => {
    const panel = await openBoard(JSON.stringify({ players: [someone({ champion: "<b>x</b>" })] }));
    expect(panel.querySelector("b")).toBeNull();
    expect(panel.querySelector(".board-name")?.textContent).toBe("<b>x</b>");
  });

  it("marks our own row with raised surface and a text-2 bar, never accent", async () => {
    const panel = await openBoard(
      JSON.stringify({
        our_team: "ORDER",
        players: [
          someone({ champion: "Garen", team: "ORDER", is_us: false }),
          someone({ champion: "Ahri", team: "ORDER", is_us: true }),
        ],
      }),
    );
    const rows = panel.querySelectorAll<HTMLElement>(".board-row");
    expect(rows).toHaveLength(2);
    expect(rows[0].className).not.toContain("bg-raised");
    expect(rows[0].className).not.toContain("shadow-[inset_3px_0_0_var(--color-text-2)]");
    expect(rows[0].className).not.toContain("accent");
    expect(rows[1].className).toContain("bg-raised");
    expect(rows[1].className).toContain("shadow-[inset_3px_0_0_var(--color-text-2)]");
    expect(rows[1].className).not.toContain("accent");
  });
});

describe("a video that will not play", () => {
  /** What the element does for a file it cannot play. */
  function fail(el: HTMLElement) {
    Object.defineProperty(video(el), "error", {
      value: { code: 4, message: "bad" },
      configurable: true,
    });
    video(el).dispatchEvent(new Event("error"));
    svelte.flushSync();
  }

  it("takes the controls out of the page, so Tab cannot reach them", async () => {
    const el = render();
    await open([marker(30)]);
    await Promise.resolve();
    svelte.flushSync();
    const owned = [...el.querySelectorAll(".player-overlay :is(button, input, select)")];
    expect(owned.length).toBeGreaterThan(0);

    fail(el);

    expect(el.querySelector(".video-error")).not.toBeNull();
    expect(el.querySelector(".player-overlay")).toBeNull();
    expect(owned.filter((control) => control.isConnected)).toEqual([]);
    expect(el.querySelector(".player-wrap")?.classList.contains("cursor-none")).toBe(false);
  });

  it("brings the controls back with another recording", async () => {
    const el = render();
    await open();
    await Promise.resolve();
    fail(el);

    await store.openRecording({ ...row, id: 2, path: "C:/vods/2.mp4" } as never);
    svelte.flushSync();

    expect(el.querySelector(".video-error")).toBeNull();
    expect(el.querySelector(".player-overlay")).not.toBeNull();
  });
});

describe("the key hint", () => {
  it("draws its arrows as labelled icons", async () => {
    const el = render();
    await open();
    const keys = el.querySelector(".review-keys") as HTMLElement;
    expect([...keys.querySelectorAll("svg")].map((s) => s.getAttribute("aria-label"))).toEqual([
      "Left arrow",
      "Right arrow",
    ]);
    expect(keys.textContent).not.toMatch(/[\u2190-\u2193]/);
  });
});

describe("opening another recording", () => {
  const secondRow = { ...row, id: 2, path: "C:/vods/2.mp4" };

  async function openRow(target = row) {
    call.mockResolvedValueOnce([]).mockResolvedValueOnce([]);
    await store.openRecording(target as never);
    store.setDuration(600);
    await Promise.resolve();
  }

  afterEach(() => {
    vi.useRealTimers();
    Object.defineProperty(document, "hidden", { value: false, configurable: true });
  });

  it.each([
    ["another recording", secondRow],
    ["the same recording", row],
  ])("shows Play when opening %s after leaving while playing", async (_, nextRow) => {
    const el = render();
    await openRow(row);

    el.querySelector<HTMLButtonElement>('.player-overlay [title="Play (Space)"]')?.click();
    await Promise.resolve();
    expect(el.querySelector('.player-overlay [title="Pause (Space)"]')).not.toBeNull();

    el.querySelector<HTMLButtonElement>(".back-btn")?.click();
    await Promise.resolve();

    await openRow(nextRow);
    expect(el.querySelector('.player-overlay [title="Play (Space)"]')).not.toBeNull();
    expect(el.querySelector('.player-overlay [title="Pause (Space)"]')).toBeNull();
    expect(video(el).paused).toBe(true);
  });

  it("keeps the controls shown when opening another recording after leaving while playing", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
    const el = render();
    await openRow(row);

    el.querySelector<HTMLButtonElement>('.player-overlay [title="Play (Space)"]')?.click();
    await Promise.resolve();
    expect(el.querySelector(".player-overlay")?.getAttribute("data-shown")).toBe("true");

    vi.advanceTimersByTime(2100);
    await Promise.resolve();
    expect(el.querySelector(".player-overlay")?.getAttribute("data-shown")).toBe("false");

    el.querySelector<HTMLButtonElement>(".back-btn")?.click();
    await Promise.resolve();

    await openRow(secondRow);
    vi.advanceTimersByTime(60_000);
    await Promise.resolve();
    expect(el.querySelector(".player-overlay")?.getAttribute("data-shown")).toBe("true");
  });

  it("does not resume the next recording after a hidden-window pause before leaving", async () => {
    const el = render();
    await openRow(row);

    el.querySelector<HTMLButtonElement>('.player-overlay [title="Play (Space)"]')?.click();
    await Promise.resolve();
    expect(video(el).paused).toBe(false);

    Object.defineProperty(document, "hidden", { value: true, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    expect(video(el).paused).toBe(true);

    for (const cb of viewListeners) cb("settings");
    await Promise.resolve();

    Object.defineProperty(document, "hidden", { value: false, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));

    await openRow(secondRow);
    expect(video(el).paused).toBe(true);

    Object.defineProperty(document, "hidden", { value: true, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    Object.defineProperty(document, "hidden", { value: false, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    expect(video(el).paused).toBe(true);
  });
});
