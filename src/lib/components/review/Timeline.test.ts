import { type MetricKey, viewingWindow } from "kage-ui";
import { flushSync, mount, unmount } from "svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { resizeTo } from "../../../test-setup";
import type { MarkerRow, SampleRow } from "../../../types";
import Timeline from "./Timeline.svelte";

/**
 * The timeline's five states and its playhead.
 *
 * Clustering is measured in pixels and jsdom reports every element as zero
 * wide, so glyph *placement* is not testable here and is covered directly in
 * `kage-ui`. What this covers is everything the width does not gate:
 * which of the graph's five states shows, what the picker does in each, the
 * ruler, and the playhead.
 */

const marker = (over: Partial<MarkerRow> = {}): MarkerRow =>
  ({
    id: 1,
    recording_id: 1,
    game_time_s: 0,
    video_time_s: 0,
    kind: "kill",
    payload_json: "{}",
    ...over,
  }) as MarkerRow;

const sample = (over: Partial<SampleRow> = {}): SampleRow =>
  ({
    id: 1,
    recording_id: 1,
    game_time_s: 0,
    video_time_s: 0,
    our_team: "ORDER",
    gold_diff: null,
    kill_diff: null,
    cs_diff: null,
    our_gold: null,
    our_level: null,
    ...over,
  }) as SampleRow;

let host: HTMLElement | null = null;
let instance: Record<string, unknown> | null = null;

function render(over: Record<string, unknown> = {}) {
  host = document.createElement("div");
  document.body.append(host);
  instance = mount(Timeline, {
    target: host,
    props: {
      markers: [] as MarkerRow[],
      samples: [] as SampleRow[],
      metric: "gold" as MetricKey,
      window: viewingWindow(0, 600, 600),
      currentTimeS: 0,
      onmetric: () => {},
      onseek: () => {},
      onscrub: () => {},
      onscrubstart: () => {},
      ...over,
    },
  });
  return host;
}

const picker = (el: HTMLElement) => el.querySelector<HTMLElement>(".timeline-metric");
const items = (el: HTMLElement) => [
  ...(picker(el)?.querySelectorAll<HTMLButtonElement>("button") ?? []),
];

afterEach(async () => {
  if (instance) await unmount(instance, { outro: false });
  host?.remove();
  instance = null;
  host = null;
});

describe("the graph's states", () => {
  it("hides the picker entirely when there is no data at all", () => {
    const el = render({ samples: [] });
    expect(el.textContent).toContain("No metric data for this recording");
    expect(picker(el)?.hidden).toBe(true);
    expect(el.querySelector(".timeline-graph")).toBeNull();
  });

  it("disables the picker when the sign of every diff is unknowable", () => {
    // **The state that matters most.** Drawing the curve anyway would risk
    // telling someone they were ahead in a game they lost. The picker is
    // disabled rather than hidden: the data exists, it just cannot be read.
    const el = render({ samples: [sample({ our_team: null, gold_diff: 500 })] });
    expect(el.textContent).toContain("Team side unknown");
    expect(picker(el)?.hidden).toBe(false);
    expect(items(el)).toHaveLength(4);
    expect(items(el).every((b) => b.disabled)).toBe(true);
  });

  it("leaves the picker usable when the user turned the graph off", () => {
    // A choice, not an absence.
    const el = render({
      metric: "none",
      samples: [
        sample({ gold_diff: 1, video_time_s: 1 }),
        sample({ gold_diff: 2, video_time_s: 2 }),
      ],
    });
    expect(el.querySelector(".timeline-graph")).toBeNull();
    expect(items(el).some((b) => b.disabled)).toBe(false);
    expect(items(el).find((b) => b.getAttribute("aria-checked") === "true")?.textContent).toBe(
      "Off",
    );
  });

  it("gives gold its own message", () => {
    const samples = [sample({ video_time_s: 1 }), sample({ video_time_s: 2 })];
    expect(render({ samples, metric: "gold" }).textContent).toContain(
      "No gold data for this recording",
    );
  });

  it("draws the curve, the baseline and both filled halves", () => {
    const el = render({
      samples: [
        sample({ gold_diff: -1000, video_time_s: 0 }),
        sample({ gold_diff: 2000, video_time_s: 600 }),
      ],
    });
    const svg = el.querySelector(".timeline-graph");
    expect(svg).not.toBeNull();
    expect(svg?.querySelectorAll(".tl-area")).toHaveLength(2);
    expect(svg?.querySelector(".tl-baseline")).not.toBeNull();
    expect(svg?.querySelector(".tl-line")?.getAttribute("d")).toContain("M");
    expect(el.textContent).toContain("+2.0k at end");
  });

  it("reports a metric change rather than applying it itself", () => {
    // The store owns the choice, so a second view of the same recording
    // cannot disagree with this one.
    const onmetric = vi.fn();
    const el = render({
      samples: [
        sample({ gold_diff: 1, video_time_s: 1 }),
        sample({ gold_diff: 2, video_time_s: 2 }),
      ],
      onmetric,
    });
    items(el)
      .find((b) => b.textContent === "CS")
      ?.click();
    expect(onmetric).toHaveBeenCalledWith("cs");
  });

  const twoSamples = (our_team: string | null) => [
    sample({ our_team, gold_diff: -1000, video_time_s: 0 }),
    sample({ our_team, gold_diff: 2000, video_time_s: 600 }),
  ];
  const aheadOf = (el: HTMLElement) =>
    el.querySelector<HTMLElement>(".vod-timeline")?.style.getPropertyValue("--tl-ours");
  const behindOf = (el: HTMLElement) =>
    el.querySelector<HTMLElement>(".vod-timeline")?.style.getPropertyValue("--tl-theirs");

  it("fills the half above the baseline team-blue and below it team-red when we are ORDER", () => {
    const el = render({ samples: twoSamples("ORDER") });
    expect(aheadOf(el)).toBe("var(--color-team-blue)");
    expect(behindOf(el)).toBe("var(--color-team-red)");
    expect(el.querySelector(".tl-area-ahead")?.getAttribute("fill")).toMatch(
      /^url\(#.+-fill-ahead\)$/,
    );
  });

  it("fills them the same when we are CHAOS, whichever side of the map we played", () => {
    const el = render({ samples: twoSamples("CHAOS") });
    expect(aheadOf(el)).toBe("var(--color-team-blue)");
    expect(behindOf(el)).toBe("var(--color-team-red)");
  });

  it("has no legend, and draws no graph when the side is unknown", () => {
    expect(render({ samples: twoSamples("ORDER") }).querySelector(".timeline-legend")).toBeNull();
    const el = render({ samples: twoSamples(null) });
    expect(el.querySelector(".timeline-legend")).toBeNull();
    expect(el.querySelector(".timeline-graph")).toBeNull();
  });

  describe("the figures' colour", () => {
    const figures = (golds: [number, number], now: number) => {
      const el = render({
        samples: [
          sample({ gold_diff: golds[0], video_time_s: 0 }),
          sample({ gold_diff: golds[1], video_time_s: 600 }),
        ],
        currentTimeS: now,
      });
      return {
        now: el.querySelector<HTMLElement>(".timeline-figure-now")?.getAttribute("style"),
        end: el.querySelector<HTMLElement>(".timeline-figure-end")?.getAttribute("style"),
      };
    };

    it("is team-blue above zero and team-red below, each figure by its own sign", () => {
      const f = figures([-1000, 2000], 300);
      expect(f.now).toContain("var(--color-team-red)");
      expect(f.end).toContain("var(--color-team-blue)");
    });

    it("is text-2 at zero, and the sign stays in the text", () => {
      const f = figures([0, 0], 300);
      expect(f.now).toContain("var(--color-text-2)");
      expect(f.end).toContain("var(--color-text-2)");
      const el = render({
        samples: [
          sample({ gold_diff: -1000, video_time_s: 0 }),
          sample({ gold_diff: -2000, video_time_s: 600 }),
        ],
      });
      expect(el.querySelector(".timeline-figure-end")?.textContent).toContain("-2.0k");
    });
  });

  it("shows the figure at the playhead and at the end", () => {
    const el = render({ samples: twoSamples("ORDER"), currentTimeS: 300 });
    const figures = el.querySelector(".timeline-figures")?.textContent ?? "";
    expect(figures).toContain("Gold diff");
    expect(figures).toContain("-1.0k at 5:00");
    expect(figures).toContain("+2.0k at end");
  });
});

describe("the ruler", () => {
  it("labels from zero, which is where the window starts", () => {
    // The ruler reads 0:00 where the player starts, so the skipped loading
    // screen is not a stretch of timeline with nothing in it.
    const labels = render().querySelectorAll(".ruler-label");
    expect(labels.length).toBeGreaterThan(1);
    expect(labels[0].textContent?.trim()).toBe("0:00");
  });

  it("renders nothing to measure against for an empty window", () => {
    const el = render({ window: viewingWindow(0, null, 0) });
    expect(el.querySelectorAll(".ruler-label")).toHaveLength(0);
  });
});

describe("the playhead", () => {
  it("sits at the fraction of the window the video is at", () => {
    const el = render({ window: viewingWindow(0, 100, 100), currentTimeS: 50 });
    // Parsed rather than compared as a string: jsdom normalises "50.000%".
    const left = el.querySelector<HTMLElement>(".timeline-playhead")?.style.left ?? "";
    expect(Number.parseFloat(left)).toBeCloseTo(50);
  });

  it("is pinned at zero before anything has loaded", () => {
    const el = render({ window: viewingWindow(0, null, 0), currentTimeS: 0 });
    const left = el.querySelector<HTMLElement>(".timeline-playhead")?.style.left ?? "";
    expect(Number.parseFloat(left)).toBe(0);
  });
});

describe("markers", () => {
  it("draws them at an assumed width until the track is measured", () => {
    const el = render({ markers: [marker({ video_time_s: 10 })] });
    expect(el.querySelectorAll(".marker-glyph")).toHaveLength(1);
  });

  it("shows both clocks in the tooltip", () => {
    const el = render({ markers: [marker({ game_time_s: 60, video_time_s: 80 })] });
    el.querySelector(".marker-glyph")?.dispatchEvent(new MouseEvent("mouseenter"));
    flushSync();
    const tooltip = el.querySelector(".timeline-tooltip");
    expect(tooltip?.querySelector(".marker-game-time")?.textContent).toBe("1:00");
    expect(tooltip?.textContent).toContain("1:20");
  });

  it("offers our own gold and level once samples hold them", () => {
    const samples = [
      sample({ our_gold: 500, our_level: 1, video_time_s: 0 }),
      sample({ our_gold: 900, our_level: 2, video_time_s: 60 }),
    ];
    expect(items(render({ samples })).map((b) => b.textContent)).toEqual([
      "Gold",
      "Kills",
      "CS",
      "Your gold",
      "Your level",
      "Off",
    ]);
  });
});

describe("the cluster tooltip", () => {
  /**
   * jsdom lays nothing out, so every measurement the placement reads is zero
   * unless it is stubbed. These stub only what the code actually reads, which
   * is the width of the body, the tooltip's own width, and whether its content
   * overflows.
   */
  /** The width the clustering measures in, said out loud. Without it there
   *  are no glyphs at all, which is jsdom telling the truth about layout. */
  function widen(el: HTMLElement, width = 400) {
    const bodyEl = el.querySelector<HTMLElement>(".timeline-body");
    if (bodyEl) resizeTo(bodyEl, width);
    flushSync();
  }

  function hover(el: HTMLElement) {
    const glyph = el.querySelector<HTMLElement>(".marker-glyph");
    if (!glyph) throw new Error("no marker glyph");
    glyph.dispatchEvent(new MouseEvent("mouseenter", { bubbles: false }));
    return glyph;
  }

  /**
   * Hovers, measures, hovers again.
   *
   * The tooltip does not exist until something is hovered, so its dimensions
   * cannot be stubbed before the first hover, and placement reads them. The
   * second hover is what places it with the measurements in hand.
   */
  async function openTooltip(el: HTMLElement, { width = 100, overflows = false } = {}) {
    hover(el);
    await Promise.resolve();
    const tooltip = el.querySelector<HTMLElement>(".timeline-tooltip");
    if (tooltip) {
      Object.defineProperty(tooltip, "offsetWidth", { value: width, configurable: true });
      Object.defineProperty(tooltip, "scrollHeight", {
        value: overflows ? 500 : 50,
        configurable: true,
      });
      Object.defineProperty(tooltip, "clientHeight", { value: 50, configurable: true });
    }
    hover(el);
    await Promise.resolve();
    return el.querySelector<HTMLElement>(".timeline-tooltip");
  }

  it("shows the markers in the cluster it was opened on", async () => {
    const el = render({ markers: [marker({ id: 1, video_time_s: 60, kind: "kill" })] });
    widen(el);
    const tooltip = await openTooltip(el);
    expect(tooltip?.textContent).toContain("1:00");
  });

  it("stays inside the timeline at either end", async () => {
    const el = render({ markers: [marker({ id: 1, video_time_s: 0 })] });
    widen(el, 400);
    const tooltip = await openTooltip(el, { width: 100 });
    const left = Number.parseFloat(tooltip?.style.left ?? "0");
    // Half its own width in from the edge, never off it.
    expect(left).toBeGreaterThanOrEqual(50);
    expect(left).toBeLessThanOrEqual(350);
  });

  it("takes the pointer only when it actually overflows", async () => {
    // It overlaps the top of the track, so making it hoverable unconditionally
    // would put a dead strip over the glyphs underneath.
    const el = render({ markers: [marker({ id: 1, video_time_s: 60 })] });
    widen(el);
    expect((await openTooltip(el, { overflows: false }))?.dataset.scrollable).toBe("false");

    const scrollable = render({ markers: [marker({ id: 2, video_time_s: 60 })] });
    widen(scrollable);
    expect((await openTooltip(scrollable, { overflows: true }))?.dataset.scrollable).toBe("true");
  });

  it("survives a hover before the tooltip has been laid out", async () => {
    const el = render({ markers: [marker({ id: 1, video_time_s: 60 })] });
    // A width, so the glyph exists, but nothing stubbed on the tooltip: every
    // measurement it makes is zero, which is what a hover on the first frame
    // really sees.
    widen(el);
    hover(el);
    await Promise.resolve();
    expect(el.querySelector(".vod-timeline")).not.toBeNull();
  });

  it("seeks to the first marker in the cluster when the glyph is pressed", () => {
    const seeks: number[] = [];
    const el = render({
      markers: [marker({ id: 1, video_time_s: 90 })],
      onseek: (t: number) => seeks.push(t),
    });
    widen(el);
    el.querySelector<HTMLButtonElement>(".marker-glyph")?.click();
    expect(seeks).toEqual([90]);
  });

  it("tints our kill team-blue whichever side we played", () => {
    for (const our_team of ["ORDER", "CHAOS"]) {
      const el = render({
        markers: [marker({ id: 1, video_time_s: 90, kind: "kill" })],
        samples: [sample({ our_team })],
      });
      widen(el);
      const glyph = el.querySelector<HTMLElement>(".marker-glyph");
      expect(glyph?.style.getPropertyValue("--marker-tint"), our_team).toBe(
        "var(--color-team-blue)",
      );
    }
  });

  it("lets go of focus after a pointer press, and still seeks", () => {
    const seeks: number[] = [];
    const el = render({
      markers: [marker({ id: 1, video_time_s: 90 })],
      onseek: (t: number) => seeks.push(t),
    });
    widen(el);
    const glyph = el.querySelector<HTMLButtonElement>(".marker-glyph");
    glyph?.focus();
    expect(document.activeElement).toBe(glyph);
    glyph?.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
    expect(seeks).toEqual([90]);
    expect(document.activeElement).not.toBe(glyph);
  });

  it("keeps focus on the click Enter raises, and seeks", () => {
    const seeks: number[] = [];
    const el = render({
      markers: [marker({ id: 1, video_time_s: 90 })],
      onseek: (t: number) => seeks.push(t),
    });
    widen(el);
    const glyph = el.querySelector<HTMLButtonElement>(".marker-glyph");
    glyph?.focus();
    glyph?.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 0 }));
    expect(seeks).toEqual([90]);
    expect(document.activeElement).toBe(glyph);
  });

  it("leaves Space to the player for a glyph reached with Tab", () => {
    // A focused button takes Space for itself: without the mark, Space
    // pressed it again and snapped the playhead back instead of playing
    // (`ownsSpace`).
    const el = render({ markers: [marker({ id: 1, video_time_s: 90 })] });
    widen(el);
    const glyph = el.querySelector<HTMLButtonElement>(".marker-glyph");
    expect(glyph?.dataset.spacePlays).toBe("true");
  });

  it("names every marker in the cluster for a screen reader", () => {
    const el = render({ markers: [marker({ id: 1, video_time_s: 90, kind: "kill" })] });
    widen(el);
    const label = el.querySelector(".marker-glyph")?.getAttribute("aria-label");
    expect(label).toContain("1:30");
  });
});

describe("a note pin", () => {
  const placed = (body: string) => ({
    note: { id: 7, game_id: 1, ts_ms: 90_000, kind: "note", body, created_at: 0 },
    videoTimeS: 95,
  });

  it("lets go of focus after a pointer press, and keeps it after Enter", () => {
    const seeks: number[] = [];
    const el = render({ notes: [placed("x")], onseek: (t: number) => seeks.push(t) });
    const pin = el.querySelector<HTMLButtonElement>(".note-pin");
    pin?.focus();
    pin?.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 0 }));
    expect(document.activeElement).toBe(pin);
    pin?.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
    expect(document.activeElement).not.toBe(pin);
    expect(seeks).toEqual([95, 95]);
  });

  it("shows its note in the timeline's own tooltip, not the system's", async () => {
    const el = render({ notes: [placed("Greedy fight <b>here</b>")] });
    const pin = el.querySelector<HTMLElement>(".note-pin");
    if (!pin) throw new Error("no note pin");
    // A `title` draws the operating system's tooltip beside this one.
    expect(pin.hasAttribute("title")).toBe(false);

    pin.dispatchEvent(new MouseEvent("mouseenter", { bubbles: false }));
    flushSync();
    const tooltip = el.querySelector<HTMLElement>(".timeline-tooltip");
    expect(tooltip?.hidden).toBe(false);
    // As text: a note is the user's words, never markup.
    expect(tooltip?.querySelector(".tooltip-note")?.textContent).toBe("Greedy fight <b>here</b>");
    expect(tooltip?.querySelector("b")).toBeNull();
    expect(tooltip?.textContent).toContain("1:30");

    pin.dispatchEvent(new MouseEvent("mouseleave", { bubbles: false }));
    flushSync();
    expect(tooltip?.hidden).toBe(true);
  });
});
