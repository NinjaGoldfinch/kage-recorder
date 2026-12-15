<!--
  Every marker, in order: the Events tab of the review rail (#326).

  A filter narrows it to fights, deaths or objectives; a burst of the same
  event collapses into one row ("Voidgrubs ×3", `timeline/events.ts`); and the
  row the playhead has most recently passed is lit and kept in view while the
  video plays, unless the pointer is over the list, where it would scroll the
  list out from under the person reading it.

  **Payload strings carry other players' names**, which is why `review.ts`
  escaped them by hand here. Default interpolation replaces that.
-->

<script lang="ts">
import Plus from "@lucide/svelte/icons/plus";
import { formatTime } from "../../../format";
import type { MarkerRow } from "../../../types";
import type { Note } from "../../contract/types";
import { noteStyle, type PlacedNote } from "../../review/notes";
import { TINT } from "../../review/tints";
import {
  currentItem,
  type EventFilter,
  eventRows,
  listItems,
  matchesFilter,
} from "../../timeline/events";
import type { Side } from "../../timeline/graph";
import { markerStyle, markerTint } from "../../timeline/markers";
import ReviewIcon from "./ReviewIcon.svelte";

interface Props {
  markers: readonly MarkerRow[];
  /**
   * The subset naming moments past the end of the file, which only a
   * recording whose finalize never ran has any of.
   *
   * Listed with the rest, because the events happened and this is the only
   * record that they did, but marked and not seekable: there is nothing at
   * that position to seek to.
   */
  beyond?: readonly MarkerRow[];
  onseek: (videoTimeS: number) => void;
  /** Where the player is, to light the current row. Negative for nowhere. */
  currentTimeS?: number;
  /** The game's timed notes, placed in the recording (#258). */
  notes?: readonly PlacedNote[];
  /** Opens the note in the player's editor, where there is room to write. */
  onnoteedit?: (note: Note) => void;
  /** Pauses and opens a new note at the playhead, the same as the `n` key. */
  onstamp?: () => void;
  onnotedelete?: (noteId: number) => void;
  /** Only whether our team is known; the dots are tinted as the timeline's markers are. */
  side?: Side | null;
}

const {
  markers,
  beyond = [],
  onseek,
  currentTimeS = -1,
  notes = [],
  onnoteedit,
  onstamp,
  onnotedelete,
  side = null,
}: Props = $props();

/**
 * The note shown in full, if any. The rest are cut to two lines, so one long
 * note cannot take the space of ten kills. Opened by the same click that
 * seeks to it, since the note just jumped to is the one being read, and not
 * by the playhead: rows changing height under a list that scrolls to follow
 * it would jump about.
 */
let expanded = $state<number | null>(null);

const FILTERS: { value: EventFilter; label: string }[] = [
  { value: "all", label: "All" },
  { value: "kills", label: "Fights" },
  { value: "deaths", label: "Deaths" },
  { value: "objectives", label: "Objectives" },
  { value: "notes", label: "Notes" },
];

let filter = $state<EventFilter>("all");
let list = $state<HTMLUListElement>();
let reading = false;

const outside = $derived(new Set(beyond.map((m) => m.id)));
const rows = $derived(eventRows(markers, outside, filter));
const items = $derived(listItems(rows, notes, filter));
const current = $derived(currentItem(items, currentTimeS));
const counts = $derived(
  Object.fromEntries(
    FILTERS.map((f) => [
      f.value,
      f.value === "notes"
        ? notes.length
        : markers.filter((m) => matchesFilter(m.kind, f.value)).length +
          (f.value === "all" ? notes.length : 0),
    ]),
  ) as Record<EventFilter, number>,
);

// Follows the playhead by scrolling the lit row into view, but only when
// the row changes, and never while the pointer is over the list.
$effect(() => {
  const index = current;
  if (index < 0 || reading || !list) return;
  const row = list.children[index] as HTMLElement | undefined;
  row?.scrollIntoView?.({ block: "nearest" });
});
</script>

{#if markers.length > 0 || notes.length > 0 || onstamp}
  <div
    class="event-filters sticky top-0 z-[1] flex items-start gap-2 border-b border-border bg-surface px-3 py-2"
  >
    {#if markers.length > 0 || notes.length > 0}
      <div class="event-filter-chips flex flex-wrap gap-1" role="group" aria-label="Show">
        {#each FILTERS as f (f.value)}
          <button
            type="button"
            class="event-filter btn h-7 px-2.5 text-xs font-normal {filter === f.value
              ? 'btn-secondary'
              : 'btn-ghost'}"
            aria-pressed={filter === f.value}
            disabled={counts[f.value] === 0}
            onclick={() => (filter = f.value)}
            >{f.label} <span class="event-filter-count ml-1 text-muted tabular-nums"
              >{counts[f.value]}</span
            ></button
          >
        {/each}
      </div>
    {/if}
    <!-- The mouse's way to the `n` key, beside the notes it adds to. -->
    {#if onstamp}
      <button
        type="button"
        class="stamp-btn btn btn-ghost ml-auto h-8 shrink-0 px-3"
        title="Pause and add a timed note at the playhead (n)"
        onclick={onstamp}><Plus size={16} strokeWidth={1.5} aria-hidden="true" />Note</button
      >
    {/if}
  </div>
{/if}

<ul
  class="marker-list m-0 flex-1 list-none p-0 text-sm"
  bind:this={list}
  onpointerenter={() => (reading = true)}
  onpointerleave={() => (reading = false)}
>
  {#if markers.length === 0 && notes.length === 0}
    <li class="px-3 py-2 text-muted">No markers recorded for this game. Press n to add a note.</li>
  {:else if items.length === 0}
    <li class="px-3 py-2 text-muted">Nothing of this kind in this game.</li>
  {:else}
    {#each items as item, i (item.type === "event" ? `e${item.row.marker.id}` : `n${item.placed.note.id}`)}
      {#if item.type === "event"}
        <!--
          Click only, no keyboard: these rows carried no `tabindex` and no key
          handler before, and a restyle is not the place to change that. The
          gap is real and worth its own issue, alongside the same question
          about a library row.
        -->
        {@const row = item.row}
        {@const marker = row.marker}
        {@const style = markerStyle(marker)}
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <li
          class="flex items-center gap-3 border-b border-border px-3 py-2 last:border-b-0 {row.beyond
            ? 'cursor-default opacity-60'
            : 'cursor-pointer hover:bg-text/3'}"
          class:beyond-footage={row.beyond}
          class:current={i === current}
          class:bg-raised={i === current}
          aria-current={i === current ? "true" : undefined}
          title={row.beyond ? "This recording ends before this happened" : undefined}
          onclick={() => {
            if (!row.beyond) onseek(marker.video_time_s);
          }}
        >
          <span
            class="marker-game-time w-14 shrink-0 text-text-2 tabular-nums"
            title="Game clock">{formatTime(marker.game_time_s)}</span
          >
          <span
            class="marker-dot size-2 shrink-0 rounded-full"
            style="background-color:{TINT[markerTint(style, side)]}"
          ></span>
          <span class="marker-label min-w-0 truncate text-text"
            >{row.label}{#if row.count > 1}<span class="marker-count text-muted tabular-nums"
                >{` ×${row.count}`}</span
              >{/if}</span
          >
          <span
            class="ml-auto shrink-0 text-xs text-muted tabular-nums"
            title="Position in the recording">{formatTime(marker.video_time_s)}</span
          >
        </li>
      {:else}
        <!--
          A note is the user's words, so its text is interpolated, never
          `{@html}`. Edit opens it in the editor over the player, the one `n`
          opens, rather than in the row.
        -->
        {@const note = item.placed.note}
        {@const style = noteStyle(note.kind)}
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <li
          class="note-row group flex cursor-pointer items-start gap-3 border-b border-border px-3 py-2 last:border-b-0 hover:bg-text/3"
          class:expanded={expanded === note.id}
          class:current={i === current}
          class:bg-raised={i === current}
          aria-current={i === current ? "true" : undefined}
          onclick={() => {
            // A drag that selected some of the note, to copy it, ends in a
            // click as well; that one is not a seek.
            if (!(window.getSelection()?.isCollapsed ?? true)) return;
            onseek(item.placed.videoTimeS);
            expanded = expanded === note.id ? null : note.id;
          }}
        >
          <span
            class="marker-game-time w-14 shrink-0 text-text-2 tabular-nums"
            title="Game clock">{formatTime(note.ts_ms / 1000)}</span
          >
          <span class="mt-1 shrink-0" style="color:{TINT[style.tint]}" title={style.label}
            ><ReviewIcon name="pin" size={12} /></span
          >
          <!-- Cut to two lines until the row is clicked open: the ellipsis is
               what says there is more, and one long note cannot take the space
               of ten kills. It wraps rather than ellipsizing to one line
               because it is the user's own words. -->
          <span
            class="note-body min-w-0 flex-1 overflow-hidden wrap-anywhere whitespace-pre-wrap text-text {expanded ===
            note.id
              ? ''
              : 'line-clamp-2'}">{note.body}</span
          >
          <!--
            The actions cover exactly the recording position on hover or focus
            rather than sitting beside it: a hidden button that still took its
            width would push a note's position left of every event's, and the
            column would stop reading down the list. With no hover to reveal
            them on (a touch screen) they are static and always visible beside
            the position, so an invisible button never takes a tap.
          -->
          <span class="note-side relative flex shrink-0 items-center">
            <span
              class="text-xs text-muted tabular-nums group-hover:opacity-0 [@media(hover:hover)]:group-focus-within:opacity-0"
              title="Position in the recording">{formatTime(item.placed.videoTimeS)}</span
            >
            <span
              class="note-actions absolute inset-y-0 right-0 flex items-center gap-1 opacity-0 group-focus-within:opacity-100 group-hover:opacity-100 [@media(hover:none)]:static [@media(hover:none)]:opacity-100"
            >
              <button
                type="button"
                class="btn btn-ghost size-7 p-0"
                aria-label="Edit note"
                title="Edit"
                onclick={(e) => {
                  e.stopPropagation();
                  onnoteedit?.(note);
                }}><ReviewIcon name="pencil" size={14} /></button
              >
              <button
                type="button"
                class="btn btn-danger size-7 p-0"
                aria-label="Delete note"
                title="Delete"
                onclick={(e) => {
                  e.stopPropagation();
                  onnotedelete?.(note.id);
                }}><ReviewIcon name="x" size={14} /></button
              >
            </span>
          </span>
        </li>
      {/if}
    {/each}
  {/if}
</ul>

{#if beyond.length > 0}
  <p class="marker-list-note m-0 px-3 py-2 text-sm text-muted">
    <strong>
      {beyond.length}
      {beyond.length === 1 ? "marker names a moment" : "markers name moments"} after this recording
      ends,
    </strong>
    so {beyond.length === 1 ? "it is" : "they are"} listed but not on the timeline. This recording
    was never finalized, which is what leaves its marker times approximate: the events are real and
    the times they are drawn at are the ones the last poll guessed.
  </p>
{/if}
