<!--
  The right-hand rail beside the player: the scoreboard, the review form and
  the event list, one tab each, in the web app's order.

  **Every panel stays mounted and is hidden, not destroyed**, and so does the
  rail itself in theatre mode. The form keeps half-typed text that does not
  parse yet, and the list keeps its scroll position; an `{#if}` would throw
  both away every time the tab changed or the rail was folded.
-->

<script lang="ts">
import type { Side } from "kage-ui";
import { untrack } from "svelte";
import { parseScoreboard } from "../../../icons";
import type { MarkerRow, RecordingRow } from "../../../types";
import type { Note } from "../../contract/types";
import type { PlacedNote } from "../../review/notes";
import { deleteNote, gameReview } from "../../stores/gameReview.svelte";
import ReviewForm from "../reviewform/ReviewForm.svelte";
import MarkerList from "./MarkerList.svelte";
import Scoreboard from "./Scoreboard.svelte";

interface Props {
  /** False in theatre mode: the rail is folded away and the player widens. */
  open: boolean;
  /** The open recording, for the scoreboard. */
  recording: RecordingRow | null;
  markers: readonly MarkerRow[];
  beyond: readonly MarkerRow[];
  onseek: (videoTimeS: number) => void;
  /** Where the player is, for the Events tab's current row. */
  currentTimeS: number;
  /** The game clock at the playhead, for the form's clock button. */
  gameClockNow: () => number | null;
  /** The player's "note at the playhead", for the Events tab's note button. */
  onstamp: () => void;
  /** Opens a note in the player's editor: the Events tab's edit button. */
  onnoteedit: (note: Note) => void;
  /** The game's timed notes, placed in the recording, for the Events tab. */
  notes: readonly PlacedNote[];
  /** The map side we played, which tints the Events tab's dots. */
  side: Side | null;
}

const {
  open,
  recording,
  markers,
  beyond,
  onseek,
  currentTimeS,
  gameClockNow,
  onstamp,
  onnoteedit,
  notes,
  side,
}: Props = $props();

type Tab = "scoreboard" | "review" | "events";
let tab = $state<Tab>("review");
/** The person has chosen a tab, which then stays from one recording to the next. */
let picked = false;

function pick(next: Tab) {
  picked = true;
  tab = next;
}

// Until then a recording opens on its scoreboard, or on the form when it has
// none. Decided once as it opens: a board that arrives later must not take the
// form away from somebody typing in it.
const openId = $derived(recording?.id ?? null);
$effect.pre(() => {
  if (openId === null || picked) return;
  tab = untrack(() => parseScoreboard(recording?.scoreboard_json ?? null))
    ? "scoreboard"
    : "review";
});

const STATUS_COPY = {
  saved: "Saved",
  unsaved: "Unsaved",
  saving: "Saving…",
  error: "Not saved",
} as const;
</script>

<aside
  class="review-rail card flex flex-col overflow-hidden"
  aria-label="Review"
  hidden={!open}
>
  <!-- DESIGN.md's Tabs: the current one has `text` underlining it and the rest
       are `muted`. -->
  <div class="rail-tabs flex gap-1 border-b border-border px-3" role="tablist">
    <button
      type="button"
      role="tab"
      id="rail-tab-scoreboard"
      class="btn -mb-px h-auto rounded-none border-b-2 px-3 py-2 text-sm font-normal {tab === 'scoreboard'
        ? 'border-text text-text'
        : 'border-transparent text-muted hover:text-text'}"
      aria-controls="rail-panel-scoreboard"
      aria-selected={tab === "scoreboard"}
      onclick={() => pick("scoreboard")}>Scoreboard</button
    >
    <button
      type="button"
      role="tab"
      id="rail-tab-review"
      class="btn -mb-px h-auto rounded-none border-b-2 px-3 py-2 text-sm font-normal {tab === 'review'
        ? 'border-text text-text'
        : 'border-transparent text-muted hover:text-text'}"
      aria-controls="rail-panel-review"
      aria-selected={tab === "review"}
      onclick={() => pick("review")}>Review</button
    >
    <button
      type="button"
      role="tab"
      id="rail-tab-events"
      class="btn -mb-px h-auto rounded-none border-b-2 px-3 py-2 text-sm font-normal {tab === 'events'
        ? 'border-text text-text'
        : 'border-transparent text-muted hover:text-text'}"
      aria-controls="rail-panel-events"
      aria-selected={tab === "events"}
      onclick={() => pick("events")}
      >Events <span class="rail-count text-muted tabular-nums">{markers.length}</span></button
    >
    {#if gameReview.current}
      <span
        class="save-status ml-auto self-center text-xs {gameReview.status === 'error'
          ? 'font-medium text-loss'
          : gameReview.status === 'unsaved' || gameReview.status === 'saving'
            ? 'text-warn'
            : 'text-muted'}"
        data-status={gameReview.status}
        role="status"
        aria-live="polite">{STATUS_COPY[gameReview.status]}</span
      >
    {/if}
  </div>

  <div
    class="rail-panel flex min-h-0 flex-1 flex-col overflow-y-auto p-0"
    role="tabpanel"
    id="rail-panel-scoreboard"
    aria-labelledby="rail-tab-scoreboard"
    hidden={tab !== "scoreboard"}
  >
    {#if recording}
      <Scoreboard {recording} />
    {/if}
  </div>

  <div
    class="rail-panel flex min-h-0 flex-1 flex-col overflow-y-auto px-4 py-3"
    role="tabpanel"
    id="rail-panel-review"
    aria-labelledby="rail-tab-review"
    hidden={tab !== "review"}
  >
    <ReviewForm {gameClockNow} />
  </div>

  <div
    class="rail-panel rail-events flex min-h-0 flex-1 flex-col overflow-y-auto p-0"
    role="tabpanel"
    id="rail-panel-events"
    aria-labelledby="rail-tab-events"
    hidden={tab !== "events"}
  >
    <MarkerList
      {markers}
      {beyond}
      {onseek}
      {currentTimeS}
      {notes}
      {onnoteedit}
      {onstamp}
      {side}
      onnotedelete={(id) => void deleteNote(id)}
    />
  </div>
</aside>
