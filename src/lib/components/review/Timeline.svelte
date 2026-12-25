<!--
  The rich timeline under the player: `kage-ui`'s `Timeline`, the one the web
  app draws too, given the recorder's rows and the user's notes.

  **Outside `.player-wrap` on purpose**, which means it is not rendered in
  fullscreen. There, marker navigation is the `[` / `]` / `d` / `D` hotkeys,
  which are bound at the document level and keep working.

  Everything about how it looks is the package's: the curve, the glyphs, the
  ruler and the colours. The notes are this application's own. They are pins
  along the graph's top edge, apart from the game's markers, because a note is
  the user's and should not be clustered into a burst of kills. The top of the
  track is the markers' lane, so the pins start below it: over it they would
  cover the markers and take their clicks. They open the
  markers' tooltip rather than a `title`, which drew the operating system's
  tooltip, in its font and its colours, beside this one.
-->

<script lang="ts">
import { type MetricKey, ReviewIcon, TINT, Timeline, type ViewingWindow } from "kage-ui";
import { formatTime } from "../../../format";
import type { MarkerRow, SampleRow } from "../../../types";
import { pressedByPointer } from "../../review/hotkeys";
import { noteStyle, type PlacedNote } from "../../review/notes";
import { ourSide, toAdvantage, toMarker, toOwn } from "../../timeline/rows";

interface Props {
  markers: readonly MarkerRow[];
  samples: readonly SampleRow[];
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

const marks = $derived(markers.map(toMarker));
const advantage = $derived(toAdvantage(samples));
const own = $derived(toOwn(samples));
const side = $derived(ourSide(samples));

// Only the notes the viewing window reaches: a position is clamped to the
// window, so a note outside it would be drawn stuck to an edge, at a moment it
// is not at.
const visibleNotes = $derived(
  notes.filter((n) => n.videoTimeS >= window.start && n.videoTimeS <= window.end),
);

/** Lets a pin go after a pointer press, as the timeline does its markers. */
function seekFrom(e: MouseEvent, videoTimeS: number) {
  onseek(videoTimeS);
  if (pressedByPointer(e)) (e.currentTarget as HTMLElement).blur();
}
</script>

<Timeline
  markers={marks}
  samples={advantage}
  {own}
  {side}
  {metric}
  {window}
  {currentTimeS}
  {onmetric}
  {onseek}
  {onscrub}
  {onscrubstart}
>
  {#snippet layer({ fraction, showTip, hideTip })}
    {#if visibleNotes.length > 0}
      <div class="timeline-notes pointer-events-none absolute inset-x-0 top-6 h-4">
        {#each visibleNotes as placed (placed.note.id)}
          {@const style = noteStyle(placed.note.kind)}
          <button
            type="button"
            class="note-pin btn pointer-events-auto absolute top-0 size-4 -translate-x-1/2 rounded-sm p-0"
            data-space-plays="true"
            style="left:{(fraction(placed.videoTimeS) * 100).toFixed(3)}%; color:{TINT[style.tint]}"
            aria-label="{style.label} at {formatTime(placed.note.ts_ms / 1000)}: {placed.note.body}"
            onclick={(e) => seekFrom(e, placed.videoTimeS)}
            onmouseenter={() => showTip(placed.note.id, placed.videoTimeS)}
            onmouseleave={hideTip}
          >
            <ReviewIcon name="pin" size={12} />
          </button>
        {/each}
      </div>
    {/if}
  {/snippet}

  <!-- The note is the user's words, interpolated as text. -->
  {#snippet layerTip(key)}
    {@const placed = visibleNotes.find((n) => n.note.id === key)}
    {#if placed}
      {@const style = noteStyle(placed.note.kind)}
      <span class="tooltip-row flex items-center gap-2">
        <span style="color:{TINT[style.tint]}"><ReviewIcon name={style.icon} size={12} /></span
        >{style.label}
        <span class="ml-auto flex shrink-0 gap-3 tabular-nums">
          <span class="marker-game-time text-text-2" title="Game clock"
            >{formatTime(placed.note.ts_ms / 1000)}</span
          >
          <span class="text-muted" title="Position in the recording"
            >{formatTime(placed.videoTimeS)}</span
          >
        </span>
      </span>
      <span
        class="tooltip-note line-clamp-4 overflow-hidden text-text-2 wrap-anywhere whitespace-pre-wrap"
        >{placed.note.body}</span
      >
    {/if}
  {/snippet}
</Timeline>
