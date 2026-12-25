import { flushSync, mount, unmount } from "svelte";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { useLayoutFonts } from "../../../layout-fonts";
import "../../styles/main.css";

/**
 * The layout gate (#345): the review page, in Chromium, at every window shape
 * the app allows.
 *
 * **Why this exists.** The review was sized from hand-summed heights
 * (`--player-chrome`, `--rail-chrome`) and a fixed rail, which fit one window
 * shape. Every other shape left a band of nothing under the timeline or
 * beside the player, and a change to anything above the player moved the
 * sum without failing a test. This mounts the real `Review` under the real
 * stylesheet, below a stand-in app bar, and fails if at any size:
 *
 * 1. the page scrolls, or the ruler, the key hint or the rail's bottom edge
 *    is below the window, or the key hint is drawn in a window under 672px
 *    tall or missing from a taller one;
 * 2. the player is not the recording's shape (it would be letterboxed), or
 *    is narrower than the 28rem floor;
 * 3. space is left over that something should have taken: between the
 *    player card and the timeline card beyond their 1rem gap, under the key
 *    hint (or the timeline card, where there is no hint) while the timeline
 *    could still grow, or beside the player while the rail could still widen;
 * 4. the graph is under 60px tall, the metric buttons are not on the
 *    figures' line, or the metric picker is a `Select`.
 *
 * Both with the rail open and in theatre mode. The sweeps run again, over the
 * narrow player columns, part-way through a game and with a one-line warning
 * above the player, which between them make the heading's line widest and the
 * player shortest.
 */

const call = vi.hoisted(() => vi.fn());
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
vi.mock("../../../router", () => ({
  showView: vi.fn(),
  currentView: () => "review",
  onViewChange: vi.fn(),
  registerView: vi.fn(),
  initRouting: vi.fn(),
}));

const WIDTHS = [960, 1024, 1100, 1280, 1340, 1366, 1440, 1600, 1920, 2560, 3440];
const HEIGHTS = [640, 671, 672, 720, 768, 850, 900, 1000, 1080, 1200, 1440];

const REM = 16;
/** The track at its tallest: 7rem, plus the 5.5rem it may grow by. */
const TIMELINE_MAX = 12.5 * REM;
/** Under this window height the key hint is not drawn. */
const KEYS_FROM = 672;
/** The graph's height under the marker lane in the smallest track. */
const GRAPH_MIN = 60;
/** Under the key hint: the container's bottom padding, and a little for
 *  rounding and a hint that wrapped onto a second line. */
const SLACK = 2 * REM;

const row = {
  id: 1,
  path: "C:/vods/1.mp4",
  started_at: 0,
  duration_s: 1306,
  queue: 420,
  game_mode: "CLASSIC",
  champion: "Viego",
  win: true,
  kda_k: 19,
  kda_d: 2,
  kda_a: 2,
  cs: 188,
  tier: "EMERALD",
  division: "III",
  lp_after: 35,
  audio_tracks_json: null,
  scoreboard_json: null,
};

function box(host: HTMLElement, selector: string): DOMRect {
  const el = host.querySelector(selector);
  if (!el) throw new Error(`${selector} is not rendered`);
  return el.getBoundingClientRect();
}

function problemsAt(host: HTMLElement, theatre: boolean): string[] {
  const out: string[] = [];
  const root = document.documentElement;
  const bottom = window.innerHeight + 0.5;

  if (root.scrollHeight > root.clientHeight + 1) out.push("the page scrolls");
  if (root.scrollWidth > root.clientWidth + 1) out.push("the page scrolls sideways");
  // The body never scrolls since the app bar became the title bar; what would
  // is the box under it, so that is the one that has to fit.
  const scroller = document.querySelector(".app-scroll") as HTMLElement;
  if (scroller.scrollHeight > scroller.clientHeight + 1) out.push("the view scrolls");
  if (scroller.scrollWidth > scroller.clientWidth + 1) out.push("the view scrolls sideways");

  const player = box(host, ".player-wrap");
  const video = box(host, "#review-video");
  const area = box(host, ".player-area");
  const timeline = box(host, ".timeline-body");
  const keys = box(host, ".review-keys");

  if (box(host, ".timeline-ruler").bottom > bottom) out.push("the ruler is below the window");
  const hinted = window.innerHeight >= KEYS_FROM;
  if (keys.bottom > bottom) out.push("the key hint is below the window");
  // One line of `text-xs`, the arrow icons included: `--below-player` counts it.
  if (hinted && Math.abs(keys.height - REM) > 0.5) {
    out.push(`the key hint is ${keys.height}px tall`);
  }
  if (!hinted && keys.height > 0) out.push("the key hint is drawn in a short window");

  const graph = box(host, ".timeline-graph").height;
  if (graph < GRAPH_MIN - 0.5) out.push(`the graph is ${graph.toFixed(0)}px tall`);
  // On the figures' line: a picker that wrapped starts below them.
  const figures = box(host, ".timeline-figures");
  const pickerEl = host.querySelector(".timeline-metric");
  if (pickerEl?.getAttribute("role") !== "radiogroup" || pickerEl?.querySelector("select")) {
    out.push("the metric picker is a Select");
  }
  const picker = box(host, ".timeline-metric");
  if (picker.top >= figures.bottom || picker.bottom <= figures.top) {
    out.push("the metric buttons are not on the figures' line");
  }
  // The time labels sit in the middle of their strip, give or take where a digit
  // sits in its own line.
  const strip = box(host, ".timeline-ruler");
  const label = box(host, ".ruler-label");
  const above = label.top - strip.top;
  const below = strip.bottom - label.bottom;
  if (Math.abs(above - below) > 2.5) {
    out.push(`the ruler's labels have ${above.toFixed(1)}px above and ${below.toFixed(1)}px below`);
  }

  if (Math.abs(player.width / player.height - 16 / 9) > 0.01) {
    out.push(`the player is ${player.width.toFixed(0)}×${player.height.toFixed(0)}, not 16/9`);
  }
  if (Math.abs(video.height - player.height) > 1 || Math.abs(video.width - player.width) > 1) {
    out.push("the video does not fill the player");
  }
  if (player.width < 28 * REM - 0.5) out.push(`the player is ${player.width.toFixed(0)}px wide`);
  // The player is the largest box of its shape the area holds, so it fills
  // the area one way or the other.
  if (area.width - player.width > 1.5 && area.height - player.height > 1.5) {
    out.push("the player fills its area in neither direction");
  }

  // To the card, not to its heading, which sits inside the card's padding. The
  // card is 1rem under the player, and a little for rounding.
  const card = box(host, ".vod-timeline");
  if (card.top - player.bottom > REM + 0.5) {
    out.push(
      `${(card.top - player.bottom).toFixed(0)}px is left between the player and the timeline`,
    );
  }

  const end = box(host, ".review-body").bottom;
  if (end > bottom) out.push("the review ends below the window");
  const last = hinted ? keys.bottom : card.bottom;
  if (end - last > SLACK && timeline.height < TIMELINE_MAX - 0.5) {
    out.push(`${(end - last).toFixed(0)}px is left under the review`);
  }
  // With no hint the second row takes nothing: no gap is left where it was.
  const layout = box(host, ".review-layout");
  if (!hinted && Math.abs(layout.bottom - card.bottom) > 0.5) {
    out.push(`${(layout.bottom - card.bottom).toFixed(1)}px is left under the timeline card`);
  }

  if (!theatre) {
    const rail = box(host, ".review-rail");
    if (Math.abs(rail.bottom - card.bottom) > 0.5) {
      out.push(`the rail ends ${(rail.bottom - card.bottom).toFixed(1)}px below the timeline card`);
    }
    if (rail.width < 22 * REM - 0.5) out.push(`the rail is ${rail.width.toFixed(0)}px wide`);
    if (area.width - player.width > 1.5 && rail.width < 30 * REM - 0.5) {
      out.push("space is left beside the player while the rail could still widen");
    }
  }
  return out;
}

describe("the review page at every window shape", () => {
  let appRoot: HTMLElement;
  let host: HTMLElement;
  let instance: Record<string, unknown>;
  /** The timeline's samples, which a test may swap for wider figures. */
  let samples: ReturnType<typeof samplesOf>;

  function samplesOf(goldDiff: (i: number) => number) {
    return Array.from({ length: 40 }, (_, i) => ({
      id: i + 1,
      recording_id: row.id,
      game_time_s: i * 60,
      video_time_s: i * 60 + 20,
      our_team: "ORDER",
      gold_diff: goldDiff(i),
      kill_diff: null,
      cs_diff: null,
      our_gold: 300 + (i % 9) * 250,
      our_level: Math.min(18, 1 + Math.floor(i / 2)),
    }));
  }

  /** Opens a recording and draws it, with the samples as they are now. */
  async function open(recording: object) {
    const store = await import("../../stores/review.svelte");
    await store.openRecording(recording as never);
    store.setDuration(row.duration_s);
    flushSync();
  }

  /** Moves the playhead, as the player does after a seek. */
  function seekTo(videoTimeS: number) {
    const video = host.querySelector("#review-video") as HTMLVideoElement;
    Object.defineProperty(video, "currentTime", { configurable: true, value: videoTimeS });
    video.dispatchEvent(new Event("seeked"));
    flushSync();
  }

  beforeAll(async () => {
    await useLayoutFonts();
    // Samples with a side, so the timeline draws its curve: its heading has
    // the figures, which is the state the layout's estimate is measured in, and
    // our own gold and level, so the metric picker has every button it can.
    samples = samplesOf((i) => Math.round(Math.sin(i / 5) * 3000));
    call.mockImplementation(async (cmd: string) =>
      cmd === "get_recording_samples" ? samples : [],
    );
    client.open_game_for_recording.mockResolvedValue(70);
    client.get_game_review.mockResolvedValue({
      game: {
        id: 70,
        recording_id: 1,
        started_at: 0,
        ended_at: null,
        block_id: null,
        champion: "Viego",
        matchup: "Shaco",
        result: "win",
        recording_offset_ms: null,
      },
      review: null,
      death_markers: null,
      objectives: [],
      takeaways: [],
      notes: [],
    });

    // The DOM `index.html` and `App.svelte` build: everything is rendered
    // into `#app-root`, never straight into `<body>`. The review's height
    // comes down a flex chain from `<body>`, so a harness that left the
    // wrapper out passed while the app drew a zero-height player. Under it,
    // the title bar (its height fixed by the stylesheet) and the scroll box
    // that holds the views.
    appRoot = document.createElement("div");
    appRoot.id = "app-root";
    appRoot.innerHTML = `<header class="h-11 flex-none"></header>`;
    const scroller = document.createElement("div");
    scroller.className = "app-scroll";
    host = document.createElement("main");
    host.className = "app-main";
    host.innerHTML = `<section id="review-view" class="review-view"></section>`;
    scroller.append(host);
    appRoot.append(scroller);
    // The status bar, 28px, under the scroll box.
    const bar = document.createElement("footer");
    bar.className = "h-7 flex-none";
    appRoot.append(bar);
    document.body.append(appRoot);

    const store = await import("../../stores/review.svelte");
    await store.openRecording(row as never);
    store.setDuration(row.duration_s);
    const Review = (await import("./Review.svelte")).default;
    instance = mount(Review, { target: host.querySelector("section") as HTMLElement });
    flushSync();
    await new Promise((r) => setTimeout(r, 50));
  });

  afterAll(() => {
    unmount(instance);
    appRoot.remove();
  });

  /** The package swaps between buttons and `Select` from a ResizeObserver,
   *  which runs after a frame's callbacks, so two frames settle it. */
  const twoFrames = () =>
    new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r(null))));

  async function sweep(
    theatre: boolean,
    widths: readonly number[] = WIDTHS,
    heights: readonly number[] = HEIGHTS,
  ): Promise<string[]> {
    const failures: string[] = [];
    for (const width of widths) {
      for (const height of heights) {
        await page.viewport(width, height);
        await twoFrames();
        for (const problem of problemsAt(host, theatre)) {
          failures.push(`${width}×${height}: ${problem}`);
        }
      }
    }
    return failures;
  }

  it("fits the window with the rail open", async () => {
    expect(host.querySelector(".review-rail")?.hasAttribute("hidden")).toBe(false);
    const failures = await sweep(false);
    expect(failures, failures.slice(0, 40).join("\n")).toEqual([]);
  });

  it("fits the window in theatre mode", async () => {
    (host.querySelector(".rail-toggle") as HTMLButtonElement).click();
    flushSync();
    expect(host.querySelector(".review-rail")?.hasAttribute("hidden")).toBe(true);
    const failures = await sweep(true);
    (host.querySelector(".rail-toggle") as HTMLButtonElement).click();
    flushSync();
    expect(failures, failures.slice(0, 40).join("\n")).toEqual([]);
  });

  // The smallest window's player, which the marker lane must not narrow.
  it("keeps the player 501px wide at 960×640", async () => {
    await page.viewport(960, 640);
    expect(Math.abs(box(host, ".player-wrap").width - 501)).toBeLessThanOrEqual(1);
  });

  // Non-16:9 recordings can pull the player column narrower (382 px heading at
  // 4:3 and narrower); the six buttons still fit without becoming a `Select`.
  it("keeps the metric buttons at 960×640 for a 4:3 recording", async () => {
    await page.viewport(960, 640);
    const body = host.querySelector(".review-body") as HTMLElement;
    const before = body.style.getPropertyValue("--player-ratio");
    body.style.setProperty("--player-ratio", String(4 / 3));
    try {
      await twoFrames();
      const picker = host.querySelector(".timeline-metric");
      expect(picker?.getAttribute("role")).toBe("radiogroup");
      expect(picker?.querySelector("select")).toBeNull();
    } finally {
      if (before) body.style.setProperty("--player-ratio", before);
      else body.style.removeProperty("--player-ratio");
      await twoFrames();
    }
  });

  // Control: proves the `Select` check fires when the heading falls under 370 px.
  it("reports when a column is narrow enough for the metric picker to become a Select", async () => {
    await page.viewport(960, 640);
    const main = host.querySelector(".review-main") as HTMLElement;
    const before = main.style.width;
    main.style.width = "380px";
    try {
      await vi.waitFor(() => {
        expect(host.querySelector(".timeline-metric select")).not.toBeNull();
      });
      expect(problemsAt(host, false)).toContain("the metric picker is a Select");
    } finally {
      main.style.width = before;
      await vi.waitFor(() => {
        const picker = host.querySelector(".timeline-metric");
        expect(picker?.getAttribute("role")).toBe("radiogroup");
        expect(picker?.querySelector("select")).toBeNull();
      });
    }
  });

  // The narrow player columns, where the heading's line is nearly full, and a
  // few large windows.
  const NARROW_WIDTHS = [960, 1024, 1100, 1920];
  const NARROW_HEIGHTS = [640, 660, 671, 672, 680, 690, 720, 768, 1080];
  /** Twenty minutes into the recording, as the heading counts it. */
  const MID_GAME_S = 20 * 60;

  describe.each([
    { name: "with no warning", warned: false },
    { name: "with a one-line warning", warned: true },
  ])("part-way through a game, $name", ({ warned }) => {
    let usual: typeof samples;

    beforeAll(async () => {
      usual = samples;
      // 12.3k either way: ours at the playhead, theirs at the end.
      samples = samplesOf((i) => (i < 30 ? 12_300 : -12_300));
      const diagnostics_json = warned
        ? JSON.stringify({
            capture_problems: [{ kind: "sourceFailed", source: "game", reason: "gone" }],
          })
        : null;
      await open({ ...row, id: warned ? 3 : 2, diagnostics_json });
      await vi.waitFor(() =>
        expect(host.querySelector(".timeline-figure-now")?.textContent).toBeDefined(),
      );
      seekTo(MID_GAME_S);
      await vi.waitFor(() =>
        expect(host.querySelector(".timeline-figure-now")?.textContent).toContain(
          "+12.3k at 20:00",
        ),
      );
    });

    afterAll(async () => {
      samples = usual;
      await open({ ...row, id: 4 });
    });

    it("has the warning only when there is one, on one line", async () => {
      await page.viewport(960, 640);
      const warning = host.querySelector(".review-without");
      expect(warning !== null).toBe(warned);
      if (warning) expect(warning.getBoundingClientRect().height).toBeLessThan(1.5 * REM);
    });

    it("fits the smallest window at the start of the recording", async () => {
      await page.viewport(960, 640);
      seekTo(0);
      await twoFrames();
      expect(problemsAt(host, false)).toEqual([]);
      seekTo(MID_GAME_S);
    });

    // Text is wider on Windows than on Linux, where a step that only just
    // fits passes. Wider letters stand in for that, at every column width.
    it("keeps the buttons on the figures' line with wider text", async () => {
      await page.viewport(2560, 1440);
      const main = host.querySelector(".review-main") as HTMLElement;
      const head = host.querySelector(".timeline-head") as HTMLElement;
      head.style.letterSpacing = "0.02em";
      const wrapped: number[] = [];
      for (let width = 28 * REM; width <= 56 * REM; width++) {
        main.style.width = `${width}px`;
        const figures = box(host, ".timeline-figures");
        const picker = box(host, ".timeline-metric");
        if (picker.top >= figures.bottom || picker.bottom <= figures.top) wrapped.push(width);
      }
      main.style.width = "";
      head.style.letterSpacing = "";
      expect(wrapped).toEqual([]);
    });

    it("fits the window with the rail open", async () => {
      const failures = await sweep(false, NARROW_WIDTHS, NARROW_HEIGHTS);
      expect(failures, failures.slice(0, 40).join("\n")).toEqual([]);
    });

    it("fits the window in theatre mode", async () => {
      (host.querySelector(".rail-toggle") as HTMLButtonElement).click();
      flushSync();
      const failures = await sweep(true, NARROW_WIDTHS, NARROW_HEIGHTS);
      (host.querySelector(".rail-toggle") as HTMLButtonElement).click();
      flushSync();
      expect(failures, failures.slice(0, 40).join("\n")).toEqual([]);
    });
  });

  // The video error at the smallest window: its panel is the player, which is
  // too short for a long path, so it has to scroll from its first line.
  it.each([
    ["a long path", 200, "mp4"],
    ["a path too long for the panel", 2400, "mp4"],
    ["an .mkv", 200, "mkv"],
  ])("shows the whole video error with %s", async (_name, length, extension) => {
    await page.viewport(960, 640);
    const file = `C:/Users/Summoner/${"A folder of recordings/".repeat(Math.ceil(length / 23))}game.${extension}`;
    const path = `http://asset.localhost/${encodeURIComponent(file)}`;
    const store = await import("../../stores/review.svelte");
    await store.openRecording({ ...row, id: length + extension.length, path } as never);
    await vi.waitFor(() =>
      expect(host.querySelector(".video-error code")?.textContent).toContain(path),
    );
    flushSync();

    const panel = host.querySelector(".video-error") as HTMLElement;
    const message = panel.querySelector("p") as HTMLElement;
    const detail = panel.querySelector("code") as HTMLElement;
    expect(host.querySelector(".player-overlay")).toBeNull();
    if (length > 1000) expect(panel.scrollHeight).toBeGreaterThan(panel.clientHeight);

    panel.scrollTop = 0;
    const top = panel.getBoundingClientRect().top;
    expect(message.getBoundingClientRect().top).toBeGreaterThanOrEqual(top - 0.5);
    panel.scrollTop = panel.scrollHeight;
    const end = panel.getBoundingClientRect().bottom;
    expect(detail.getBoundingClientRect().bottom).toBeLessThanOrEqual(end + 0.5);

    expect(panel.scrollWidth).toBeLessThanOrEqual(panel.clientWidth);
    const box = panel.getBoundingClientRect();
    for (const el of [message, detail]) {
      expect(el.getBoundingClientRect().left).toBeGreaterThanOrEqual(box.left - 0.5);
      expect(el.getBoundingClientRect().right).toBeLessThanOrEqual(box.right + 0.5);
    }
  });
});
