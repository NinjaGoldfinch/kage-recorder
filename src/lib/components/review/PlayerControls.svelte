<!--
  The overlay: scrub bar with a dot for each event, play, volume, clock, speed
  and track menu, fullscreen. `review/idle.ts` decides when it is drawn.

  **Inside `.player-wrap` on purpose.** That is the element passed to
  `requestFullscreen`, and anything outside the fullscreened subtree is simply
  not rendered. Controls that lived beside it vanished the moment you pressed
  `f`.

  The bar sits over the video on a scrim from `bg`, so its controls are `text`
  on a dark frame whichever frame is under it.
-->

<script lang="ts">
import Maximize from "@lucide/svelte/icons/maximize";
import Minimize from "@lucide/svelte/icons/minimize";
import Pause from "@lucide/svelte/icons/pause";
import Play from "@lucide/svelte/icons/play";
import Settings from "@lucide/svelte/icons/settings";
import Volume2 from "@lucide/svelte/icons/volume-2";
import VolumeX from "@lucide/svelte/icons/volume-x";
import {
  ASSUMED_TRACK_WIDTH_PX,
  CLUSTER_PX,
  clusterCentre,
  clusterMarkers,
  leadMarker,
  markerLabel,
  markerStyle,
  markerTint,
  type Side,
  TINT,
  type ViewingWindow,
  windowFraction,
} from "kage-ui";
import { formatTime } from "../../../format";
import type { AudioLayout, MarkerRow } from "../../../types";
import { pressedByPointer } from "../../review/hotkeys";
import { hasStems } from "../../review/playback";
import { type RowMarker, toMarker } from "../../timeline/rows";
import Select from "../controls/Select.svelte";

/** How far a press on an event dot moves before it is a scrub and not a click. */
const DRAG_PX = 4;

interface Props {
  /** The overlay itself, which the player asks whether focus is inside. */
  element?: HTMLElement | undefined;
  /** Whether it is drawn. Hidden, it still takes Tab, which shows it again. */
  shown: boolean;
  /** The events the bar has a dot for: those the footage reaches. */
  markers: readonly MarkerRow[];
  side: Side | null;
  window: ViewingWindow;
  /** Position and length within the *window*, not the file. */
  atS: number;
  totalS: number;
  paused: boolean;
  muted: boolean;
  volume: number;
  rate: number;
  fullscreen: boolean;
  layout: AudioLayout | null;
  selectedTrack: number;
  menuOpen: boolean;
  ontoggleplay: () => void;
  ontogglemute: () => void;
  onvolume: (v: number) => void;
  onrate: (r: number) => void;
  ontrack: (index: number) => void;
  ontogglefullscreen: () => void;
  onmenu: (open: boolean) => void;
  onscrub: (track: HTMLElement, clientX: number) => void;
  onscrubstart: (track: HTMLElement, e: PointerEvent) => void;
  onseek: (videoTimeS: number) => void;
  /** The pointer came onto the controls, or left them. */
  onpointer: (over: boolean) => void;
  /** Focus came to one of the controls. */
  onactive: () => void;
}

let {
  element = $bindable(),
  shown,
  markers,
  side,
  window: view,
  atS,
  totalS,
  paused,
  muted,
  volume,
  rate,
  fullscreen,
  layout,
  selectedTrack,
  menuOpen,
  ontoggleplay,
  ontogglemute,
  onvolume,
  onrate,
  ontrack,
  ontogglefullscreen,
  onmenu,
  onscrub,
  onscrubstart,
  onseek,
  onpointer,
  onactive,
}: Props = $props();

const percent = $derived(totalS > 0 ? (atS / totalS) * 100 : 0);
const tracks = $derived(layout?.tracks ?? []);

let trackWidth = $state(0);
const left = (videoTimeS: number) => windowFraction(videoTimeS, view) * 100;
const clusters = $derived(
  view.span > 0
    ? clusterMarkers(
        markers.map(toMarker),
        (m) => windowFraction(m.videoTimeS, view) * (trackWidth || ASSUMED_TRACK_WIDTH_PX),
        CLUSTER_PX,
      )
    : [],
);
/** An event and its time as the clock under the bar counts it. */
const eventName = (m: RowMarker) =>
  `${markerLabel(m)} ${formatTime(Math.max(0, m.videoTimeS - view.start))}`;

/** The dot whose label is open, by the time of its first event. */
let labelAt = $state<number | null>(null);
const labelled = $derived(clusters.find((c) => c[0].videoTimeS === labelAt));

// A press on a dot is that dot's click until it moves; then it is a scrub, and
// the click that ends it is not the dot's.
let dotPress: number | null = null;
let dragged = false;

function trackDown(track: HTMLElement, e: PointerEvent) {
  dragged = false;
  if ((e.target as Element).closest(".event-dot")) {
    dotPress = e.clientX;
    return;
  }
  labelAt = null;
  onscrubstart(track, e);
}

function trackMove(track: HTMLElement, e: PointerEvent) {
  if (dotPress === null) {
    onscrub(track, e.clientX);
  } else if (Math.abs(e.clientX - dotPress) > DRAG_PX) {
    dotPress = null;
    dragged = true;
    labelAt = null;
    onscrubstart(track, e);
  }
}

function dotClick(e: MouseEvent, videoTimeS: number) {
  if (dragged && pressedByPointer(e)) return;
  onseek(videoTimeS);
}

/** Lets go of whatever a pointer press focused, so that it neither takes the
 *  next key nor keeps the controls up. Asked of the focus rather than of the
 *  target, because a scrub captures the pointer and its click is the track's.
 *  A select keeps its focus: its list needs it. */
function letGo(e: MouseEvent) {
  const active = document.activeElement;
  if (!pressedByPointer(e) || !element?.contains(active)) return;
  if (active instanceof HTMLElement && !active.closest("select")) active.blur();
}
</script>

<svelte:window
  onpointerup={() => (dotPress = null)}
  onpointercancel={() => (dotPress = null)}
/>

<!-- Hidden is unseen, not gone: Tab and a screen reader still reach it. The one
     exception is a video error, where the page does not mount this at all. -->
<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions (they watch for the controls being used) -->
<div
  class="player-overlay absolute inset-x-0 bottom-0 flex flex-col gap-2 bg-linear-to-t from-bg/75 to-transparent px-3 pt-5 pb-2 text-text transition-opacity motion-reduce:transition-none {shown
    ? ''
    : 'pointer-events-none opacity-0'}"
  data-shown={shown}
  bind:this={element}
  onpointerenter={() => onpointer(true)}
  onpointerleave={() => onpointer(false)}
  onfocusin={onactive}
  onclick={letGo}
>
  <!-- The hit area is the padded element, and the bar is its 4px child: a 4px
       pointer target is unusable. `touch-none` stops the browser claiming the
       drag for panning, which would end the pointermove stream mid-scrub. -->
  <!-- The dots are beside the slider, not in it: what is inside a slider is not
       there for a screen reader. -->
  <div
    class="player-scrub group/scrub relative cursor-pointer touch-none"
    bind:clientWidth={trackWidth}
    onpointerdown={(e) => trackDown(e.currentTarget, e)}
    onpointermove={(e) => trackMove(e.currentTarget, e)}
  >
    <div
      class="group/slider rounded-sm py-2"
      role="slider"
      tabindex="0"
      aria-label="Seek"
      aria-valuemin="0"
      aria-valuemax={Math.round(totalS)}
      aria-valuenow={Math.round(atS)}
      aria-valuetext="{formatTime(atS)} of {formatTime(totalS)}"
    >
      <div class="h-1 rounded-full bg-text/30">
        <div
          class="player-progress relative h-1 rounded-full bg-text"
          style="width:{percent.toFixed(3)}%"
        >
          <!-- The handle rides the played edge, with no positioning maths in JS.
               `.open` is held by the player for the length of a drag. -->
          <span
            class="absolute top-1/2 -right-1.5 size-3 -translate-y-1/2 rounded-full bg-text opacity-0 transition-opacity group-hover/scrub:opacity-100 group-focus-visible/slider:opacity-100 group-[.open]/scrub:opacity-100"
          ></span>
        </div>
      </div>
    </div>

    {#each clusters as cluster (cluster[0].videoTimeS)}
      {@const at = cluster[0].videoTimeS}
      <button
        type="button"
        class="event-dot absolute inset-y-0 flex w-6 -translate-x-1/2 cursor-pointer items-center justify-center rounded-sm border-0 bg-transparent p-0"
        data-space-plays="true"
        style="left:{left(clusterCentre(cluster)).toFixed(3)}%"
        aria-label={cluster.map(eventName).join("; ")}
        onclick={(e) => dotClick(e, at)}
        onpointerenter={() => (labelAt = at)}
        onpointerleave={() => (labelAt = null)}
        onfocus={(e) => {
          if (e.currentTarget.matches(":focus-visible")) labelAt = at;
        }}
        onblur={() => (labelAt = null)}
      >
        <span
          class="size-2.5 rounded-full ring-2 ring-bg"
          style="background-color:{TINT[markerTint(markerStyle(leadMarker(cluster)), side)]}"
        ></span>
      </button>
    {/each}

    {#if labelled}
      {@const at = left(clusterCentre(labelled))}
      <!-- For the eye: the dots are named for a screen reader. Moved back by its
           own share of the way along, it stays inside the bar at both ends. -->
      <div
        class="event-dot-label pointer-events-none absolute bottom-full z-10 max-w-full rounded border border-border-strong bg-bg/95 px-2 py-1 text-xs"
        style="left:{at.toFixed(3)}%; transform:translateX(-{at.toFixed(3)}%)"
        aria-hidden="true"
      >
        {#each labelled as m, i (i)}
          <p class="m-0 whitespace-nowrap tabular-nums">{eventName(m)}</p>
        {/each}
      </div>
    {/if}
  </div>

  <div class="player-controls flex items-center gap-2 text-sm">
    <button
      type="button"
      class="btn btn-ghost size-9 p-0 text-text"
      title={paused ? "Play (Space)" : "Pause (Space)"}
      onclick={ontoggleplay}
    >
      {#if paused}
        <Play size={16} strokeWidth={1.5} aria-hidden="true" />
      {:else}
        <Pause size={16} strokeWidth={1.5} aria-hidden="true" />
      {/if}
    </button>

    <div class="volume-control group/volume flex items-center gap-1">
      <button
        type="button"
        class="btn btn-ghost size-9 p-0 text-text"
        title={muted ? "Unmute (m)" : "Mute (m)"}
        onclick={ontogglemute}
      >
        {#if muted || volume === 0}
          <VolumeX size={16} strokeWidth={1.5} aria-hidden="true" />
        {:else}
          <Volume2 size={16} strokeWidth={1.5} aria-hidden="true" />
        {/if}
      </button>
      <!-- Expands from the icon on hover or focus; with no hover to reveal on
           it never collapses. -->
      <input
        class="volume-slider w-0 opacity-0 accent-text transition-[width,opacity] group-focus-within/volume:w-24 group-focus-within/volume:opacity-100 group-hover/volume:w-24 group-hover/volume:opacity-100 pointer-coarse:w-24 pointer-coarse:opacity-100"
        type="range"
        min="0"
        max="1"
        step="0.05"
        aria-label="Volume"
        value={muted ? 0 : volume}
        oninput={(e) => onvolume(Number((e.currentTarget as HTMLInputElement).value))}
        onpointerup={(e) => e.currentTarget.blur()}
      />
    </div>

    <span class="time-display text-sm tabular-nums">{formatTime(atS)} / {formatTime(totalS)}</span>

    <!-- Pushes the gear and fullscreen to the right-hand end. -->
    <div class="player-menu relative ml-auto">
      <button
        type="button"
        class="btn btn-ghost size-9 p-0 text-text"
        title="Settings"
        aria-haspopup="true"
        aria-expanded={menuOpen}
        onclick={() => onmenu(!menuOpen)}
      >
        <Settings size={16} strokeWidth={1.5} aria-hidden="true" />
      </button>
      <!-- Above the timeline tooltip's z-10, below the app bar's. -->
      <div
        class="player-menu-panel absolute right-0 bottom-[calc(100%+0.5rem)] z-12 flex flex-col gap-3 rounded-md border border-border-strong bg-bg/95 p-3 whitespace-nowrap shadow-lg"
        hidden={!menuOpen}
      >
        <label class="flex flex-col gap-1 text-xs text-muted">
          Speed
          <Select
            value={String(rate)}
            onchange={(e) => onrate(Number((e.currentTarget as HTMLSelectElement).value))}
          >
            <option value="0.25">0.25×</option>
            <option value="0.5">0.5×</option>
            <option value="1">1×</option>
            <option value="1.5">1.5×</option>
            <option value="2">2×</option>
          </Select>
        </label>
        <!--
          Hidden unless there are at least two tracks: a single-track
          recording has nothing to choose between, and neither does one a
          rescan imported, whose layout we genuinely do not know.
        -->
        <label class="flex flex-col gap-1 text-xs text-muted" hidden={!hasStems(layout)}>
          Audio
          <Select
            aria-label="Audio track"
            value={String(selectedTrack)}
            onchange={(e) => ontrack(Number((e.currentTarget as HTMLSelectElement).value))}
          >
            {#each tracks as track, i (i)}
              <option value={String(i)}>{track.label}</option>
            {/each}
          </Select>
        </label>
      </div>
    </div>

    <button
      type="button"
      class="btn btn-ghost size-9 p-0 text-text"
      title={fullscreen ? "Exit fullscreen (f)" : "Fullscreen (f)"}
      aria-pressed={fullscreen}
      onclick={ontogglefullscreen}
    >
      {#if fullscreen}
        <Minimize size={16} strokeWidth={1.5} aria-hidden="true" />
      {:else}
        <Maximize size={16} strokeWidth={1.5} aria-hidden="true" />
      {/if}
    </button>
  </div>
</div>
