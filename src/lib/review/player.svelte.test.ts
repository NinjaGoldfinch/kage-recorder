import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

/**
 * The review player, driven against a real `<video>` that jsdom makes inert
 * (`test-setup.ts`): `play` flips `paused` and fires `play` at once, `pause`
 * flips `paused` at once and queues `pause` in a microtask, `load` and
 * assigning `src` drop any queued `pause` and fire nothing, and nothing
 * advances time. A test that needs a duration or a position sets it on the
 * element itself.
 */

vi.mock("../../bridge", () => ({ call: vi.fn(), assetUrl: (p: string) => `asset:${p}` }));
vi.mock("../stores/toast.svelte", () => ({ toast: vi.fn() }));

const gameReview = vi.hoisted(() => ({ current: null as null | { game: object } }));
vi.mock("../stores/gameReview.svelte", () => ({
  gameReview,
  addNote: vi.fn(),
  updateNote: vi.fn(),
}));

const review = vi.hoisted(() => ({
  recording: null as null | { path: string },
  window: { start: 10, end: 110, span: 100 },
  markers: [] as unknown[],
  samples: [] as unknown[],
  shown: [] as { video_time_s: number; kind: string }[],
  isOpen: true,
}));
const setDuration = vi.hoisted(() => vi.fn());
vi.mock("../stores/review.svelte", () => ({ review, setDuration }));

import { Player } from "./player.svelte";

let player: Player;
let video: HTMLVideoElement;
const stops: (() => void)[] = [];

const frames: (() => void)[] = [];
const cancelled: number[] = [];

/** Runs the animation frame the loop asked for, if it asked for one. */
function step() {
  const next = frames.shift();
  next?.();
  return next !== undefined;
}

function setProp(target: object, name: string, value: unknown) {
  Object.defineProperty(target, name, { value, configurable: true, writable: true });
}

/** A track the pointer maths can read: 200 px wide, starting at x = 100. */
function track() {
  const el = document.createElement("div");
  el.getBoundingClientRect = () => ({ left: 100, width: 200 }) as DOMRect;
  el.setPointerCapture = vi.fn();
  el.releasePointerCapture = vi.fn();
  return el;
}

const pointer = (clientX: number, pointerId = 1) => ({ clientX, pointerId }) as PointerEvent;

beforeEach(() => {
  frames.length = 0;
  cancelled.length = 0;
  vi.spyOn(globalThis, "requestAnimationFrame").mockImplementation((cb) => {
    frames.push(() => cb(0));
    return frames.length;
  });
  vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation((id) => {
    cancelled.push(id);
    frames.length = 0;
  });
  review.recording = { path: "C:/vods/1.mp4" };
  review.window = { start: 10, end: 110, span: 100 };
  review.markers = [];
  review.samples = [];
  review.shown = [];
  review.isOpen = true;
  gameReview.current = null;
  setDuration.mockReset();

  player = new Player();
  video = document.createElement("video");
  document.body.append(video);
  video.src = "http://kage.test/1.mp4";
  setProp(video, "duration", 600);
  player.video = video;
  video.addEventListener("play", player.onPlay);
  video.addEventListener("pause", player.onPause);
});

afterEach(() => {
  for (const stop of stops.splice(0)) stop();
  vi.restoreAllMocks();
  video.remove();
  Object.defineProperty(document, "hidden", { value: false, configurable: true });
  Object.defineProperty(document, "fullscreenElement", { value: null, configurable: true });
});

describe("seeking", () => {
  it("clamps into the window", () => {
    player.seekTo(0);
    expect(video.currentTime).toBe(10);
    player.seekTo(50);
    expect(video.currentTime).toBe(50);
    player.seekTo(9999);
    expect(video.currentTime).toBe(110);
  });

  it("does nothing while the window is empty", () => {
    review.window = { start: 0, end: 0, span: 0 };
    video.currentTime = 7;
    player.seekTo(50);
    expect(video.currentTime).toBe(7);
  });

  it("does nothing without an element", () => {
    player.video = undefined;
    expect(() => player.seekTo(50)).not.toThrow();
    expect(() => player.seekBy(5)).not.toThrow();
  });

  it("seeks relative to where the video is", () => {
    video.currentTime = 50;
    player.seekBy(5);
    expect(video.currentTime).toBe(55);
    player.seekBy(-100);
    expect(video.currentTime).toBe(10);
  });

  it("jumps to the next and previous marker, and to deaths only", () => {
    review.shown = [
      { video_time_s: 20, kind: "kill" },
      { video_time_s: 40, kind: "death" },
      { video_time_s: 60, kind: "kill" },
    ];
    video.currentTime = 30;
    player.jump(1);
    expect(video.currentTime).toBe(40);
    player.jump(1, (m) => m.kind === "death");
    expect(video.currentTime).toBe(40);
    player.jump(-1);
    expect(video.currentTime).toBe(20);
  });

  it("jumps nowhere when there is no marker", () => {
    video.currentTime = 30;
    player.jump(1);
    expect(video.currentTime).toBe(30);
  });
});

describe("scrubbing", () => {
  it("seeks to where the pointer lands, and captures it", () => {
    const bar = track();
    player.startScrub(bar, pointer(200));
    expect(video.currentTime).toBe(60);
    expect(bar.classList.contains("open")).toBe(true);
    expect(bar.setPointerCapture).toHaveBeenCalledWith(1);
  });

  it("follows the pointer only on the track it started on", () => {
    const bar = track();
    player.moveScrub(bar, 300);
    expect(video.currentTime).toBe(0);

    player.startScrub(bar, pointer(100));
    player.moveScrub(bar, 300);
    expect(video.currentTime).toBe(110);
    player.moveScrub(track(), 100);
    expect(video.currentTime).toBe(110);
  });

  it("lets go when the pointer does", () => {
    const bar = track();
    player.startScrub(bar, pointer(100));
    player.endScrub(pointer(100));
    expect(bar.classList.contains("open")).toBe(false);
    expect(bar.releasePointerCapture).toHaveBeenCalledWith(1);

    player.moveScrub(bar, 300);
    expect(video.currentTime).toBe(10);
  });

  it("still seeks when pointer capture throws", () => {
    const bar = track();
    bar.setPointerCapture = () => {
      throw new Error("no such pointer");
    };
    bar.releasePointerCapture = () => {
      throw new Error("not captured");
    };
    player.startScrub(bar, pointer(300));
    expect(video.currentTime).toBe(110);
    expect(() => player.endScrub(pointer(300))).not.toThrow();
  });

  it("does nothing for a track with no width or a file with no duration", () => {
    const flat = track();
    flat.getBoundingClientRect = () => ({ left: 0, width: 0 }) as DOMRect;
    player.seekFromPointer(flat, 50);
    expect(video.currentTime).toBe(0);

    setProp(video, "duration", Number.NaN);
    player.seekFromPointer(track(), 200);
    expect(video.currentTime).toBe(0);
  });

  it("ignores an end that never began", () => {
    expect(() => player.endScrub(pointer(0))).not.toThrow();
  });
});

describe("the loop", () => {
  it("publishes the playhead every frame while playing", async () => {
    await video.play();
    video.currentTime = 33;
    expect(step()).toBe(true);
    expect(player.playhead).toBe(33);
    video.currentTime = 34;
    expect(step()).toBe(true);
    expect(player.playhead).toBe(34);
  });

  it("is cancelled on pause, with one last update", async () => {
    await video.play();
    video.currentTime = 20;
    video.pause();
    await Promise.resolve();
    expect(player.paused).toBe(true);
    expect(player.playhead).toBe(20);
    expect(cancelled.length).toBeGreaterThan(0);
    expect(step()).toBe(false);
  });

  it("starts one loop however often play fires", async () => {
    player.onPlay();
    player.onPlay();
    expect(frames).toHaveLength(1);
    expect(player.paused).toBe(false);
  });

  it("stops at the end of the window and parks there", async () => {
    await video.play();
    video.currentTime = 111;
    step();
    expect(video.paused).toBe(true);
    expect(video.currentTime).toBe(110);
  });

  it("stops at the end from timeupdate too", async () => {
    await video.play();
    video.currentTime = 111;
    player.stopAtWindowEnd();
    expect(video.paused).toBe(true);
  });

  it("does not stop inside the window, or a video that is paused", async () => {
    await video.play();
    video.currentTime = 50;
    player.stopAtWindowEnd();
    expect(video.paused).toBe(false);

    video.pause();
    video.currentTime = 111;
    player.stopAtWindowEnd();
    expect(video.currentTime).toBe(111);
  });

  it("corrects the stem's drift from the frame", async () => {
    const correct = vi.spyOn(player.audio, "correctDrift");
    await video.play();
    step();
    expect(correct).toHaveBeenCalledWith(video);
  });

  it("publishes where a seek landed", () => {
    video.currentTime = 42;
    player.onSeeked();
    expect(player.playhead).toBe(42);
  });
});

describe("play and pause", () => {
  it("plays and pauses", () => {
    player.togglePlay();
    expect(video.paused).toBe(false);
    player.togglePlay();
    expect(video.paused).toBe(true);
  });

  it("does nothing before a file is loaded", () => {
    video.removeAttribute("src");
    player.togglePlay();
    expect(video.paused).toBe(true);
  });

  it("restarts from the end of the window rather than playing into a stop", () => {
    video.currentTime = 110;
    player.togglePlay();
    expect(video.currentTime).toBe(10);
    expect(video.paused).toBe(false);
  });

  it("plays on from just short of the end by the slack", () => {
    video.currentTime = 100;
    player.togglePlay();
    expect(video.currentTime).toBe(100);
  });

  it("toggles on a click, unless the click only dismissed the menu", () => {
    const stop = player.listen(document);
    stops.push(stop);

    player.onVideoClick();
    expect(video.paused).toBe(false);

    player.menuOpen = true;
    video.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    player.onVideoClick();
    expect(video.paused).toBe(false);

    // The next press finds the menu closed, so its click plays or pauses.
    video.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    player.onVideoClick();
    expect(video.paused).toBe(true);
  });

  it("follows the element's own rate changes", () => {
    video.playbackRate = 1.5;
    player.onRateChange();
    expect(player.rate).toBe(1.5);
  });
});

describe("sound", () => {
  it("mutes and sets the volume through the audio store", () => {
    player.toggleMute();
    expect(video.muted).toBe(true);
    expect(player.audio.muted).toBe(true);
    player.setVolume(0.5);
    expect(video.volume).toBe(0.5);
    expect(player.audio.muted).toBe(false);
  });

  it("sets the rate on the video and the stem", () => {
    player.audio.stem = new Audio();
    player.setRate(2);
    expect(player.rate).toBe(2);
    expect(video.playbackRate).toBe(2);
    expect(player.audio.stem.playbackRate).toBe(2);
  });

  it("selects a track of the open recording", () => {
    const select = vi.spyOn(player.audio, "select").mockResolvedValue();
    player.selectTrack(2);
    expect(select).toHaveBeenCalledWith(2, video, "C:/vods/1.mp4");
  });
});

describe("notes", () => {
  it("does nothing, the pause included, until the game's review has loaded", () => {
    video.play();
    player.noteAtPlayhead();
    expect(video.paused).toBe(false);
    expect(player.composer.composing).toBeNull();
  });

  it("pauses and opens a note at the playhead", () => {
    gameReview.current = { game: { recording_offset_ms: null } };
    video.play();
    video.currentTime = 42.5;
    player.noteAtPlayhead();
    expect(video.paused).toBe(true);
    expect(player.composer.composing).toEqual({ tsMs: 42500 });
  });

  it("does nothing without an element", () => {
    gameReview.current = { game: {} };
    player.video = undefined;
    player.noteAtPlayhead();
    expect(player.composer.composing).toBeNull();
  });

  it("pauses to edit a saved note", () => {
    video.play();
    const note = { id: 1, ts_ms: 9000 } as never;
    player.editNote(note);
    expect(video.paused).toBe(true);
    expect(player.composer.composing).toEqual({ tsMs: 9000, note });
  });
});

describe("the element's events", () => {
  it("publishes the duration and the aspect ratio once the file is known", () => {
    const body = document.createElement("div");
    player.body = body;
    setProp(video, "videoWidth", 1920);
    setProp(video, "videoHeight", 1080);
    player.onLoadedMetadata();
    expect(setDuration).toHaveBeenCalledWith(600);
    expect(body.style.getPropertyValue("--player-ratio")).toBe(String(1920 / 1080));
  });

  it("leaves the ratio alone for a file with no picture", () => {
    const body = document.createElement("div");
    player.body = body;
    player.onLoadedMetadata();
    expect(body.style.getPropertyValue("--player-ratio")).toBe("");
  });

  it("moves to the start of the game once, and not again", () => {
    player.onLoadedMetadata();
    expect(video.currentTime).toBe(10);
    video.currentTime = 80;
    player.onLoadedMetadata();
    expect(video.currentTime).toBe(80);
  });

  it("does nothing without an element", () => {
    player.video = undefined;
    player.onLoadedMetadata();
    player.onVideoError();
    expect(setDuration).not.toHaveBeenCalled();
    expect(player.videoError).toBeNull();
  });

  it("reports a file it cannot play", () => {
    setProp(video, "error", { code: 4, message: "bad" });
    player.onVideoError();
    expect(player.videoError?.message).toContain("couldn't be played");
    expect(player.videoError?.detail).toContain("bad");
  });
});

describe("loading and resetting", () => {
  const row = { path: "C:/vods/2.mp4", audio_tracks_json: JSON.stringify({ tracks: [{}, {}] }) };

  it("points the element at the file with the chosen rate and sound", () => {
    player.rate = 1.5;
    player.audio.volume = 0.25;
    player.videoError = { message: "old", detail: "" };
    player.load(row as never);

    expect(video.getAttribute("src")).toBe("asset:C:/vods/2.mp4");
    expect(video.playbackRate).toBe(1.5);
    expect(video.volume).toBe(0.25);
    expect(player.videoError).toBeNull();
    expect(player.audio.layout?.tracks).toHaveLength(2);
    expect(player.audio.selectedTrack).toBe(0);
  });

  it("applies the start of the game again for the next file", () => {
    player.onLoadedMetadata();
    video.currentTime = 80;
    player.load(row as never);
    player.onLoadedMetadata();
    expect(video.currentTime).toBe(10);
  });

  it("does nothing without an element", () => {
    player.video = undefined;
    expect(() => player.load(row as never)).not.toThrow();
  });

  it("puts everything back on reset", async () => {
    player.load(row as never);
    await video.play();
    player.menuOpen = true;
    player.playhead = 70;
    player.videoError = { message: "x", detail: "y" };
    player.composer.edit({ id: 1, ts_ms: 9000 } as never);

    player.reset();
    expect(player.composer.composing).toBeNull();
    expect(video.paused).toBe(true);
    expect(video.hasAttribute("src")).toBe(false);
    expect(player.menuOpen).toBe(false);
    expect(player.playhead).toBe(0);
    expect(player.videoError).toBeNull();
    expect(player.audio.layout).toBeNull();
    expect(step()).toBe(false);
  });

  it("resets without an element", () => {
    player.video = undefined;
    expect(() => player.reset()).not.toThrow();
  });

  it("marks the player paused when reset while playing", async () => {
    await video.play();
    player.reset();
    await Promise.resolve();
    expect(player.paused).toBe(true);
  });

  it("forgets a pause made for a hidden window on reset", async () => {
    stops.push(player.listen(document));
    await video.play();
    Object.defineProperty(document, "hidden", { value: true, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    player.reset();
    Object.defineProperty(document, "hidden", { value: false, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    expect(video.paused).toBe(true);
  });

  it("resets playback state when loading over a playing file", async () => {
    await video.play();
    video.currentTime = 33;
    expect(step()).toBe(true);
    expect(player.playhead).toBe(33);

    player.load(row as never);
    await Promise.resolve();
    expect(player.paused).toBe(true);
    expect(step()).toBe(false);
    expect(player.playhead).toBe(0);
  });

  it("forgets a pause made for a hidden window on load", async () => {
    stops.push(player.listen(document));
    await video.play();
    Object.defineProperty(document, "hidden", { value: true, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    player.load(row as never);
    Object.defineProperty(document, "hidden", { value: false, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    expect(video.paused).toBe(true);
  });
});

describe("the rail and the clock", () => {
  it("folds the rail away and remembers it", () => {
    const before = player.railOpen;
    player.toggleRail();
    expect(player.railOpen).toBe(!before);
    expect(new Player().railOpen).toBe(!before);
    player.toggleRail();
  });

  it("reads the game clock where the player is", () => {
    video.currentTime = 30;
    review.markers = [{ video_time_s: 20, game_time_s: 5 }];
    expect(player.gameClockNow()).toBe(15);
    player.video = undefined;
    expect(player.gameClockNow()).toBeNull();
  });
});

describe("fullscreen", () => {
  it("asks the wrapper to go fullscreen, and to leave it", () => {
    const wrap = document.createElement("div");
    wrap.requestFullscreen = vi.fn().mockResolvedValue(undefined);
    player.wrap = wrap;
    player.toggleFullscreen();
    expect(wrap.requestFullscreen).toHaveBeenCalledOnce();

    document.exitFullscreen = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(document, "fullscreenElement", { value: wrap, configurable: true });
    player.toggleFullscreen();
    expect(document.exitFullscreen).toHaveBeenCalledOnce();
  });

  it("does nothing without a wrapper", () => {
    expect(() => player.toggleFullscreen()).not.toThrow();
  });
});

describe("listening on the document", () => {
  const key = (k: string, init: KeyboardEventInit = {}) =>
    document.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, ...init }));

  function listen() {
    const stop = player.listen(document);
    stops.push(stop);
    return stop;
  }

  it("answers the keys", () => {
    listen();
    video.currentTime = 50;
    key("ArrowRight");
    expect(video.currentTime).toBe(55);
    key("ArrowLeft");
    expect(video.currentTime).toBe(50);
    key(" ");
    expect(video.paused).toBe(false);
    key("m");
    expect(player.audio.muted).toBe(true);
    key("t");
    expect(player.railOpen).not.toBe(true);
    key("t");
  });

  it("walks the markers and the deaths", () => {
    listen();
    review.shown = [
      { video_time_s: 20, kind: "death" },
      { video_time_s: 40, kind: "kill" },
      { video_time_s: 60, kind: "death" },
    ];
    video.currentTime = 30;
    key("]");
    expect(video.currentTime).toBe(40);
    key("[");
    expect(video.currentTime).toBe(20);
    key("D");
    expect(video.currentTime).toBe(60);
    key("d");
    expect(video.currentTime).toBe(20);
  });

  it("opens a note on n", () => {
    listen();
    gameReview.current = { game: { recording_offset_ms: null } };
    video.currentTime = 12;
    key("n");
    expect(player.composer.composing).toEqual({ tsMs: 12000 });
  });

  it("sends Escape to the open menu, and takes focus out of a field", () => {
    listen();
    player.menuOpen = true;
    key("Escape");
    expect(player.menuOpen).toBe(false);

    const input = document.createElement("input");
    document.body.append(input);
    input.focus();
    key("Escape");
    expect(document.activeElement).not.toBe(input);
    input.remove();
  });

  it("goes fullscreen on f", () => {
    listen();
    const wrap = document.createElement("div");
    wrap.requestFullscreen = vi.fn().mockResolvedValue(undefined);
    player.wrap = wrap;
    key("f");
    expect(wrap.requestFullscreen).toHaveBeenCalledOnce();
  });

  it("pauses a playing video while the window is hidden, and resumes it", async () => {
    listen();
    await video.play();
    Object.defineProperty(document, "hidden", { value: true, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    expect(video.paused).toBe(true);

    Object.defineProperty(document, "hidden", { value: false, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    expect(video.paused).toBe(false);
  });

  it("does not play a video the user had paused", () => {
    listen();
    Object.defineProperty(document, "hidden", { value: true, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    Object.defineProperty(document, "hidden", { value: false, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    expect(video.paused).toBe(true);
  });

  it("leaves a closed review alone when the window hides", async () => {
    listen();
    await video.play();
    review.isOpen = false;
    Object.defineProperty(document, "hidden", { value: true, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    expect(video.paused).toBe(false);
  });

  it("follows fullscreen, closing the menu on the way", () => {
    listen();
    const wrap = document.createElement("div");
    player.wrap = wrap;
    player.menuOpen = true;
    Object.defineProperty(document, "fullscreenElement", { value: wrap, configurable: true });
    document.dispatchEvent(new Event("fullscreenchange"));
    expect(player.fullscreen).toBe(true);
    expect(player.menuOpen).toBe(false);

    Object.defineProperty(document, "fullscreenElement", { value: null, configurable: true });
    document.dispatchEvent(new Event("fullscreenchange"));
    expect(player.fullscreen).toBe(false);
  });

  it("closes the menu for a press outside it, and keeps it for one inside", () => {
    listen();
    const inside = document.createElement("div");
    inside.className = "player-menu";
    const outside = document.createElement("div");
    document.body.append(inside, outside);

    player.menuOpen = true;
    inside.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    expect(player.menuOpen).toBe(true);
    outside.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    expect(player.menuOpen).toBe(false);
    inside.remove();
    outside.remove();
  });

  it("stops everything it started when cleaned up", async () => {
    const stop = listen();
    await video.play();
    player.audio.stem = new Audio();

    stop();
    expect(player.audio.stem).toBeNull();
    expect(step()).toBe(false);

    video.currentTime = 50;
    key("ArrowRight");
    expect(video.currentTime).toBe(50);
    player.menuOpen = true;
    video.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    expect(player.menuOpen).toBe(true);
  });
});

describe("hiding the controls", () => {
  const moved = (screenX: number) => ({ screenX, screenY: 0 }) as PointerEvent;

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
    stops.push(player.listen(document), () => vi.useRealTimers());
  });

  function play() {
    void video.play();
    expect(player.controlsShown).toBe(true);
  }

  it("hides them two seconds after the last activity, and shows them on a pause", async () => {
    play();
    vi.advanceTimersByTime(1900);
    expect(player.controlsShown).toBe(true);
    vi.advanceTimersByTime(200);
    expect(player.controlsShown).toBe(false);
    video.pause();
    await Promise.resolve();
    expect(player.controlsShown).toBe(true);
    vi.advanceTimersByTime(60_000);
    expect(player.controlsShown).toBe(true);
  });

  it("keeps them shown when loading another recording over a playing one", () => {
    const row = { path: "C:/vods/2.mp4", audio_tracks_json: null };
    play();
    vi.advanceTimersByTime(2100);
    expect(player.controlsShown).toBe(false);
    player.load(row as never);
    vi.advanceTimersByTime(60_000);
    expect(player.controlsShown).toBe(true);
  });

  it("shows them for a pointer that moved, not for one the page moved under", () => {
    play();
    player.onPointerMove(moved(5));
    vi.advanceTimersByTime(2100);
    player.onPointerMove(moved(5));
    expect(player.controlsShown).toBe(false);
    player.onPointerMove(moved(6));
    expect(player.controlsShown).toBe(true);
  });

  it.each(["ArrowRight", "ArrowLeft", "]", "[", "d", "D", "m"])(
    "shows them on %s, for the same delay",
    (key) => {
      play();
      vi.advanceTimersByTime(2100);
      document.dispatchEvent(new KeyboardEvent("keydown", { key }));
      expect(player.controlsShown).toBe(true);
      vi.advanceTimersByTime(2100);
      expect(player.controlsShown).toBe(false);
    },
  );

  it("leaves them up while they are in use, and hides them after", () => {
    play();
    player.onControlsPointer(true);
    vi.advanceTimersByTime(10_000);
    expect(player.controlsShown).toBe(true);
    player.onControlsPointer(false);
    vi.advanceTimersByTime(2100);
    expect(player.controlsShown).toBe(false);

    player.active();
    player.menuOpen = true;
    vi.advanceTimersByTime(10_000);
    expect(player.controlsShown).toBe(true);
    player.menuOpen = false;
    vi.advanceTimersByTime(4100);
    expect(player.controlsShown).toBe(false);

    const bar = track();
    player.active();
    player.startScrub(bar, pointer(150));
    vi.advanceTimersByTime(10_000);
    expect(player.controlsShown).toBe(true);
    player.endScrub(pointer(150));
    vi.advanceTimersByTime(2100);
    expect(player.controlsShown).toBe(false);
  });

  it("leaves them up while focus is on one of them", () => {
    const controls = document.createElement("div");
    const button = document.createElement("button");
    controls.append(button);
    document.body.append(controls);
    stops.push(() => controls.remove());
    player.controls = controls;
    play();
    button.focus();
    vi.advanceTimersByTime(10_000);
    expect(player.controlsShown).toBe(true);
    button.blur();
    vi.advanceTimersByTime(2100);
    expect(player.controlsShown).toBe(false);
  });

  describe("with a video error", () => {
    const row = { path: "C:/vods/2.mp4", audio_tracks_json: null };

    function fail() {
      setProp(video, "error", { code: 4, message: "bad" });
      player.onVideoError();
    }

    it("hides them at once while paused, and keeps them hidden", () => {
      fail();
      expect(player.controlsShown).toBe(false);
      vi.advanceTimersByTime(10_000);
      expect(player.controlsShown).toBe(false);
    });

    it("closes the menu and hides them with the help open or the pointer on them", () => {
      play();
      player.menuOpen = true;
      player.onControlsPointer(true);
      player.toggleHelp();
      fail();
      expect(player.menuOpen).toBe(false);
      expect(player.controlsShown).toBe(false);
      player.closeHelp();
      player.toggleHelp();
      expect(player.controlsShown).toBe(false);
    });

    it("does not bring them back for a hotkey or a moved pointer", () => {
      fail();
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight" }));
      player.onPointerMove(moved(7));
      expect(player.controlsShown).toBe(false);
    });

    it("does not bring them back when a held scrub is let go", () => {
      const bar = track();
      player.startScrub(bar, pointer(150));
      fail();
      player.endScrub(pointer(150));
      expect(player.controlsShown).toBe(false);
    });

    it("brings them back when another recording is loaded", () => {
      fail();
      player.load(row as never);
      expect(player.controlsShown).toBe(true);
    });

    it("brings them back when the player is reset", () => {
      fail();
      player.reset();
      expect(player.controlsShown).toBe(true);
    });

    it("forgets the pointer was on them, so the next video hides them again", () => {
      player.onControlsPointer(true);
      fail();
      player.load(row as never);
      play();
      vi.advanceTimersByTime(2100);
      expect(player.controlsShown).toBe(false);
    });
  });
});
