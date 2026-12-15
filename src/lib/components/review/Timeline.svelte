<!--
  The rich timeline: the advantage curve, the marker glyphs, the ruler and the
  playhead, in a card under the player.

  **Outside `.player-wrap` on purpose**, which means it is not rendered in
  fullscreen. There, marker navigation is the `[` / `]` / `d` / `D` hotkeys,
  which are bound at the document level and keep working.

  The graph is ours minus theirs, so the area above the baseline is our
  team's, always `team-blue` (`--tl-ahead`), and the area below is the enemy's,
  always `team-red` (`--tl-behind`), whichever side of the map we played, so
  it needs no legend. The markers follow the same rule. That is not
  ninja-design's meaning of `team-blue`, the Blue side of the map, and is
  deliberate. Whether our team is known still decides if a graph is drawn.
-->

<script lang="ts">
import { formatTime } from "../../../format";
import type { MarkerRow } from "../../../types";
import { pressedByPointer } from "../../review/hotkeys";
import { noteStyle, type PlacedNote } from "../../review/notes";
import { TINT } from "../../review/tints";
import { CLUSTER_PX, clusterCentre, clusterMarkers, leadMarker } from "../../timeline/clusters";
import {
  figureTint,
  GRAPH_HEIGHT,
  GRAPH_WIDTH,
  graphView,
  MAX_RULER_LABELS,
  METRIC_META,
  type MetricKey,
  metricAt,
  ourSide,
  RULER_STEPS,
  rulerStep,
} from "../../timeline/graph";
import { markerLabel, markerStyle, markerTint } from "../../timeline/markers";
import { type ViewingWindow, windowFraction } from "../../timeline/window";
import MarkerTimes from "./MarkerTimes.svelte";
import ReviewIcon from "./ReviewIcon.svelte";

interface Props {
  markers: readonly MarkerRow[];
  samples: readonly import("../../../types").SampleRow[];
  metric: MetricKey;
  window: ViewingWindow;
  /** The video's position, pushed by the player's rAF loop. */
  currentTimeS: number;
  onmetric: (metric: MetricKey) => void;
  onseek: (videoTimeS: number) => void;
  /** Click-to-seek and hold-to-scrub, shared with the in-player bar. */
  onscrub: (track: HTMLElement, clientX: number) => void;
  onscrubstart: (track: HTMLElement, e: PointerEvent) => void;
  /** Timed notes (#258). A layer of their own. */
  notes?: readonly PlacedNote[];
}

const {
  markers,
  samples,
  metric,
  window,
  currentTimeS,
  onmetric,
  onseek,
  onscrub,
  onscrubstart,
  notes = [],
}: Props = $props();

const METRICS: { value: MetricKey; label: string }[] = [
  { value: "gold_diff", label: "Gold" },
  { value: "kill_diff", label: "Kills" },
  { value: "cs_diff", label: "CS" },
  { value: "none", label: "Off" },
];

// Only the notes the viewing window reaches: `windowFraction` clamps, so a
// note outside it would be drawn stuck to an edge, at a moment it is not at.
const visibleNotes = $derived(
  notes.filter((n) => n.videoTimeS >= window.start && n.videoTimeS <= window.end),
);

let body = $state<HTMLElement>();
let tooltip = $state<HTMLElement>();
let bodyWidth = $state(0);

const view = $derived(graphView(samples, metric, window, windowFraction));
const side = $derived(ourSide(samples));
const playheadPct = $derived(windowFraction(currentTimeS, window) * 100);

// Our team's colour and the enemy's, whichever side of the map we played.
const ahead = TINT["team-blue"];
const behind = TINT["team-red"];

// The figure at the playhead and at the end, and the playhead's own time, all
// measured from the window's start as the controls and the ruler are.
const atPlayhead = $derived.by(() => {
  if (view.kind !== "curve" || metric === "none") return { value: null, text: "—" };
  const value = metricAt(samples, metric, currentTimeS);
  return { value, text: value === null ? "—" : METRIC_META[metric].format(value) };
});
const playheadTime = $derived(formatTime(Math.max(0, currentTimeS - window.start)));

// Clusters are measured in pixels, so they have to be recomputed when the
// element resizes. `bind:clientWidth` is the measurement with the observer
// built in.
const clusters = $derived(
  bodyWidth === 0
    ? []
    : clusterMarkers(
        markers,
        (m) => windowFraction(m.video_time_s, window) * bodyWidth,
        CLUSTER_PX,
      ),
);

const ruler = $derived.by(() => {
  const span = window.span;
  if (span <= 0) return { step: 0, labels: [] as number[] };
  const step = rulerStep(span, RULER_STEPS, MAX_RULER_LABELS);
  const labels: number[] = [];
  for (let t = 0; t <= span; t += step) labels.push(t);
  return { step, labels };
});

// The minor ticks: a repeating gradient whose period is a percentage, so they
// rescale with the container without any JS.
const minorGap = $derived(`${((ruler.step / 4 / (window.span || 1)) * 100).toFixed(4)}%`);

/**
 * Lets a marker or note pin go after a pointer press, so the next arrow key or
 * Space does not match `:focus-visible` on it. A click from Enter keeps focus.
 */
function seekFrom(e: MouseEvent, videoTimeS: number) {
  onseek(videoTimeS);
  if (pressedByPointer(e)) (e.currentTarget as HTMLElement).blur();
}

/**
 * What the tooltip is showing: a cluster of markers, by index, or one note,
 * by id. Notes share the markers' box rather than the pin's `title`, which
 * drew the operating system's tooltip, in its font and its colours, beside
 * this one.
 */
let hovered = $state<{ cluster: number } | { note: number } | null>(null);
const hoveredCluster = $derived(hovered && "cluster" in hovered ? clusters[hovered.cluster] : null);
const hoveredNote = $derived.by(() => {
  const target = hovered;
  if (!target || !("note" in target)) return null;
  return visibleNotes.find((n) => n.note.id === target.note) ?? null;
});
let tooltipLeft = $state(0);
let scrollable = $state(false);

/**
 * Puts the tooltip over its glyph without letting it leave the timeline.
 *
 * `left` used to be the glyph's own percentage, which with
 * `translateX(-50%)` put half the box outside the track for any glyph near
 * either end, and the page grew sideways to contain it, which is what made
 * the window scrollable. Clamping needs the rendered width, so it cannot be
 * expressed in CSS.
 *
 * A tooltip wider than the timeline is pinned to the left rather than
 * centred (`max` before `min`), because the start of a marker list is the
 * part worth reading.
 */
function placeTooltip(percent: number) {
  const width = body?.clientWidth ?? 0;
  if (width === 0 || !tooltip) return;
  const half = tooltip.offsetWidth / 2;
  tooltipLeft = Math.max(half, Math.min((percent / 100) * width, width - half));
  // Only a tooltip that actually overflows takes the pointer. It overlaps
  // the top of the track, so making it hoverable unconditionally would put
  // a dead strip over the glyphs underneath it.
  scrollable = tooltip.scrollHeight > tooltip.clientHeight;
  if (scrollable) tooltip.scrollTop = 0;
}

function showTooltip(target: { cluster: number } | { note: number }, percent: number) {
  hovered = target;
  // Measured after the DOM has the content, which is what the old code got
  // by unhiding before measuring in the same handler.
  queueMicrotask(() => placeTooltip(percent));
}

function hideTooltip(e: MouseEvent) {
  // A scrollable tooltip has to survive the pointer moving into it, or its
  // scrollbar is unreachable: leaving the glyph is what normally dismisses
  // it, and the tooltip is not inside the glyph container.
  const into = e.relatedTarget;
  if (scrollable && into instanceof Node && tooltip?.contains(into)) return;
  hovered = null;
}
</script>

<div
  class="vod-timeline card relative mt-4 p-4"
  style="--tl-ahead:{ahead}; --tl-behind:{behind}"
>
  <div class="timeline-head mb-3 flex items-start justify-between gap-4">
    <div class="flex min-h-7 min-w-0 flex-col justify-center">
      {#if view.kind === "curve"}
        <p class="timeline-figures m-0 flex flex-wrap items-baseline gap-x-3 text-sm tabular-nums">
          <span class="font-medium">{view.label}</span>
          <span class="timeline-figure-now" style="color:{TINT[figureTint(atPlayhead.value)]}"
            >{atPlayhead.text}<span class="text-muted">{` at ${playheadTime}`}</span></span
          >
          <span class="timeline-figure-end" style="color:{TINT[figureTint(view.last)]}"
            >{view.end}<span class="text-muted">{" at end"}</span></span
          >
        </p>
      {:else}
        <p class="timeline-summary m-0 min-h-5 text-sm text-muted">{view.summary}</p>
      {/if}
    </div>
    <div
      class="timeline-metric segmented shrink-0"
      role="radiogroup"
      aria-label="Metric"
      hidden={view.picker === "hidden"}
    >
      {#each METRICS as m (m.value)}
        <button
          type="button"
          role="radio"
          class="btn h-7 px-3 font-normal {metric === m.value ? 'btn-secondary' : 'btn-ghost'}"
          aria-checked={metric === m.value}
          disabled={view.picker === "disabled"}
          onclick={() => onmetric(m.value)}>{m.label}</button
        >
      {/each}
    </div>
  </div>

  <div class="relative">
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="timeline-body relative h-22 cursor-pointer touch-none overflow-hidden rounded-md bg-bg"
      bind:this={body}
      bind:clientWidth={bodyWidth}
      onpointerdown={(e) => {
        // A press on a glyph jumps precisely rather than seeking to the glyph's
        // pixel position, which is what `bindScrubbing`'s `intercept` did.
        if ((e.target as HTMLElement).closest("[data-cluster]")) return;
        onscrubstart(e.currentTarget as HTMLElement, e);
      }}
      onpointermove={(e) => onscrub(e.currentTarget as HTMLElement, e.clientX)}
    >
      {#if view.kind === "curve"}
        <!-- `preserveAspectRatio: none` stretches the viewBox to whatever this
             ends up being, so no JS is involved in sizing it. -->
        <svg
          class="timeline-graph absolute inset-x-0 top-0 block h-[calc(100%-1.5rem)] w-full"
          viewBox="0 0 {GRAPH_WIDTH} {GRAPH_HEIGHT}"
          preserveAspectRatio="none"
          aria-hidden="true"
        >
          <defs>
            <clipPath id="tl-clip-ahead"><rect x="0" y="0" width={GRAPH_WIDTH} height="50" /></clipPath>
            <clipPath id="tl-clip-behind"
              ><rect x="0" y="50" width={GRAPH_WIDTH} height="50" /></clipPath
            >
            <!-- 50% of the colour at the far edge, 4% at the baseline. -->
            <linearGradient
              id="tl-fill-ahead"
              gradientUnits="userSpaceOnUse"
              x1="0"
              y1="0"
              x2="0"
              y2="50"
            >
              <stop offset="0" style="stop-color:var(--tl-ahead);stop-opacity:0.5" />
              <stop offset="1" style="stop-color:var(--tl-ahead);stop-opacity:0.04" />
            </linearGradient>
            <linearGradient
              id="tl-fill-behind"
              gradientUnits="userSpaceOnUse"
              x1="0"
              y1="100"
              x2="0"
              y2="50"
            >
              <stop offset="0" style="stop-color:var(--tl-behind);stop-opacity:0.5" />
              <stop offset="1" style="stop-color:var(--tl-behind);stop-opacity:0.04" />
            </linearGradient>
          </defs>
          <path
            class="tl-area tl-area-ahead"
            d={view.area}
            clip-path="url(#tl-clip-ahead)"
            fill="url(#tl-fill-ahead)"
            stroke="none"
          />
          <path
            class="tl-area tl-area-behind"
            d={view.area}
            clip-path="url(#tl-clip-behind)"
            fill="url(#tl-fill-behind)"
            stroke="none"
          />
          <line
            class="tl-baseline stroke-muted/60 stroke-1"
            x1="0"
            y1="50"
            x2={GRAPH_WIDTH}
            y2="50"
            vector-effect="non-scaling-stroke"
          />
          <path
            class="tl-line fill-none stroke-text-2 stroke-2 [stroke-linejoin:round]"
            d={view.line}
            vector-effect="non-scaling-stroke"
          />
        </svg>
      {/if}

      <div class="timeline-glyphs pointer-events-none absolute inset-x-0 top-0 bottom-6">
        {#each clusters as cluster, index (cluster[0].id)}
          {@const lead = leadMarker(cluster)}
          {@const style = markerStyle(lead)}
          {@const percent = windowFraction(clusterCentre(cluster), window) * 100}
          {@const tint = TINT[markerTint(style, side)]}
          <button
            type="button"
            class="marker-glyph btn pointer-events-auto absolute top-1/2 size-5 -translate-x-1/2 -translate-y-1/2 rounded p-0 hover:z-[3]"
            data-space-plays="true"
            data-cluster={index}
            style="left:{percent.toFixed(3)}%; --marker-tint:{tint}; color:var(--marker-tint); background-color:color-mix(in oklab, var(--marker-tint) 25%, var(--color-surface))"
            aria-label={cluster.map((m) => `${markerLabel(m)} at ${formatTime(m.video_time_s)}`).join("; ")}
            onclick={(e) => seekFrom(e, cluster[0].video_time_s)}
            onmouseenter={() => showTooltip({ cluster: index }, percent)}
            onmouseleave={hideTooltip}
          >
            <ReviewIcon name={style.icon} size={12} />
            {#if cluster.length > 1}
              <span
                class="glyph-badge absolute -right-1 -bottom-1 min-w-4 rounded-sm border border-border-strong bg-bg px-0.5 text-center font-mono text-xs leading-none font-medium text-text"
                >{cluster.length}</span
              >
            {/if}
          </button>
        {/each}
      </div>

      <!--
        The user's notes, as pins along the top edge, apart from the game's
        markers: a note is the user's, and it should not be clustered into a
        burst of kills. The text is in the tooltip, interpolated as text.
      -->
      {#if visibleNotes.length > 0}
        <div class="timeline-notes pointer-events-none absolute inset-x-0 top-0 h-4">
          {#each visibleNotes as placed (placed.note.id)}
            {@const style = noteStyle(placed.note.kind)}
            {@const percent = windowFraction(placed.videoTimeS, window) * 100}
            <button
              type="button"
              class="note-pin btn pointer-events-auto absolute top-0 size-4 -translate-x-1/2 rounded-sm p-0"
              data-space-plays="true"
              style="left:{percent.toFixed(3)}%; color:{TINT[style.tint]}"
              aria-label="{style.label} at {formatTime(placed.note.ts_ms / 1000)}: {placed.note.body}"
              onclick={(e) => seekFrom(e, placed.videoTimeS)}
              onmouseenter={() => showTooltip({ note: placed.note.id }, percent)}
              onmouseleave={hideTooltip}
            >
              <ReviewIcon name="pin" size={12} />
            </button>
          {/each}
        </div>
      {/if}

      <div
        class="timeline-ruler absolute inset-x-0 bottom-0 h-6 border-t border-border/40 bg-top-left bg-no-repeat text-xs text-muted"
        style="background-image:repeating-linear-gradient(to right, color-mix(in oklab, var(--color-border) 70%, transparent) 0, color-mix(in oklab, var(--color-border) 70%, transparent) 1px, transparent 1px, transparent {minorGap}); background-size:100% 0.35rem"
      >
        {#each ruler.labels as t (t)}
          <!-- The end labels would otherwise hang half their width past the
               track and be cut off by its `overflow: hidden`, so they are
               pinned inside instead of centred on their tick. -->
          <span
            class="ruler-label absolute top-1.5 -translate-x-1/2 whitespace-nowrap tabular-nums first:translate-x-0 last:-translate-x-full"
            style="left:{((t / (window.span || 1)) * 100).toFixed(3)}%"
          >
            {formatTime(t)}
          </span>
        {/each}
      </div>

      <div
        class="timeline-playhead pointer-events-none absolute top-0 bottom-0 z-[4] -ml-px w-px bg-text"
        style="left:{playheadPct.toFixed(3)}%"
      >
        <!-- Shifted by its own share of its width, so it never leaves the
             track: flush left at the start, flush right at the end. -->
        <span
          class="timeline-playhead-time absolute top-1 left-0 rounded border border-border bg-bg/95 px-1 text-xs whitespace-nowrap tabular-nums"
          style="transform:translateX(-{playheadPct.toFixed(3)}%)">{playheadTime}</span
        >
      </div>
    </div>

    <!--
      Payload strings carry other players' names, which interpolation
      escapes. Its own width, up to the cap, rather than whatever lies between
      its `left` and the timeline's edge: a note wraps, and near the right end
      it would be squeezed to half the width it has in the middle. Capped in
      height too: a dense teamfight clusters into a list long enough to run off
      the top of the window, and past the cap it scrolls, since every marker in
      a cluster is one the user asked about by hovering it. Transparent to the
      pointer unless it overflows (`data-scrollable`), because it overlaps the
      top of the track and would make the glyphs beneath it unhoverable.
    -->
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="timeline-tooltip absolute bottom-[calc(100%-0.5rem)] z-10 flex max-h-56 w-max max-w-88 -translate-x-1/2 flex-col gap-1 overflow-y-auto rounded border border-border bg-bg/95 px-2 py-1 text-xs whitespace-nowrap shadow-lg data-[scrollable=false]:pointer-events-none"
      bind:this={tooltip}
      hidden={hovered === null}
      data-scrollable={scrollable}
      style="left:{tooltipLeft}px"
      onmouseleave={hideTooltip}
    >
      {#if hoveredCluster}
        {#each hoveredCluster as marker (marker.id)}
          {@const style = markerStyle(marker)}
          <span class="tooltip-row flex items-center gap-2">
            <span style="color:{TINT[markerTint(style, side)]}"
              ><ReviewIcon name={style.icon} size={12} /></span
            >{markerLabel(marker)}
            <MarkerTimes {marker} />
          </span>
        {/each}
      {:else if hoveredNote}
        {@const style = noteStyle(hoveredNote.note.kind)}
        <span class="tooltip-row flex items-center gap-2">
          <span style="color:{TINT[style.tint]}"><ReviewIcon name={style.icon} size={12} /></span
          >{style.label}
          <span class="ml-auto flex shrink-0 gap-3 tabular-nums">
            <span class="marker-game-time text-text-2" title="Game clock"
              >{formatTime(hoveredNote.note.ts_ms / 1000)}</span
            >
            <span class="text-muted" title="Position in the recording"
              >{formatTime(hoveredNote.videoTimeS)}</span
            >
          </span>
        </span>
        <span
          class="tooltip-note line-clamp-4 overflow-hidden text-text-2 wrap-anywhere whitespace-pre-wrap"
          >{hoveredNote.note.body}</span
        >
      {/if}
    </div>
  </div>
</div>
