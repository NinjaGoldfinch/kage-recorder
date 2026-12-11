<!--
  The overlay: scrub bar, play, volume, clock, speed and track menu,
  fullscreen.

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
import { formatTime } from "../../../format";
import type { AudioLayout } from "../../../types";
import { hasStems } from "../../review/playback";
import Select from "../controls/Select.svelte";

interface Props {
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
}

const {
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
}: Props = $props();

const percent = $derived(totalS > 0 ? (atS / totalS) * 100 : 0);
const tracks = $derived(layout?.tracks ?? []);
</script>

<div
  class="player-overlay absolute inset-x-0 bottom-0 flex flex-col gap-2 bg-linear-to-t from-bg/75 to-transparent px-3 pt-5 pb-2 text-text"
>
  <!-- The hit area is the padded element, and the bar is its 4px child: a 4px
       pointer target is unusable. `touch-none` stops the browser claiming the
       drag for panning, which would end the pointermove stream mid-scrub. -->
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div
    class="player-scrub group/scrub cursor-pointer touch-none py-2"
    role="slider"
    tabindex="0"
    aria-label="Seek"
    aria-valuemin="0"
    aria-valuemax={Math.round(totalS)}
    aria-valuenow={Math.round(atS)}
    aria-valuetext="{formatTime(atS)} of {formatTime(totalS)}"
    onpointerdown={(e) => onscrubstart(e.currentTarget as HTMLElement, e)}
    onpointermove={(e) => onscrub(e.currentTarget as HTMLElement, e.clientX)}
  >
    <div class="h-1 rounded-full bg-text/30">
      <div
        class="player-progress relative h-1 rounded-full bg-text"
        style="width:{percent.toFixed(3)}%"
      >
        <!-- The handle rides the played edge, with no positioning maths in JS.
             `.open` is held by the player for the length of a drag. -->
        <span
          class="absolute top-1/2 -right-1.5 size-3 -translate-y-1/2 rounded-full bg-text opacity-0 transition-opacity group-hover/scrub:opacity-100 group-focus-visible/scrub:opacity-100 group-[.open]/scrub:opacity-100"
        ></span>
      </div>
    </div>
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
