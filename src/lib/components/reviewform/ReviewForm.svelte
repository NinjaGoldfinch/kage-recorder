<!--
  The review form for one game (WS9 P0), in the rail beside the player since
  P1 (`review/ReviewRail.svelte`).

  Every field saves itself: the review is edited as a draft and written whole
  after a short pause (`reviewform/autosave.ts`), and ticks and takeaways are
  saved as they happen. The rail's tab bar says which state the draft is in.

  **No free-notes box.** Anything about one moment is a timed note (`n`, or
  "+ Note" in the Events tab), and anything about the game as a whole is a
  takeaway. Notes written before the box went were moved into a takeaway on
  their game's next open (`db::review::convert_free_notes`).

  **What the recording already knows is filled in** for a review never saved
  (`reviewform/autofill.ts`), and tagged "auto" until the user changes it.

  **No `{@html}`.** Objective and takeaway text is the user's, and the hints
  come from the recording; default interpolation escapes all of it.
-->

<script lang="ts">
import CornerRightUp from "@lucide/svelte/icons/corner-right-up";
import Pencil from "@lucide/svelte/icons/pencil";
import Timer from "@lucide/svelte/icons/timer";
import Trash2 from "@lucide/svelte/icons/trash-2";
import { formatClock, parseClock, parseCount } from "../../reviewform/fields";
import { GAME_CHOICES, LANE_CHOICES, MENTAL_CHOICES } from "../../reviewform/ratings";
import {
  addTakeaway,
  deleteTakeaway,
  edit,
  gameReview,
  promoteTakeaway,
  setTicked,
  updateTakeaway,
} from "../../stores/gameReview.svelte";
import RatingControl from "./RatingControl.svelte";

interface Props {
  /**
   * The game clock at the player's position, in seconds, or null when the
   * recording has nothing to measure it from. Asked for on demand rather than
   * passed as a number: the playhead moves sixty times a second, and the form
   * only wants it when the clock button is pressed.
   */
  gameClockNow?: () => number | null;
}

const { gameClockNow = () => null }: Props = $props();

// Text boxes keep what was typed, even when it does not parse yet, so a
// half-typed "2:" is not wiped by the next render. They are reset from the
// saved review whenever a different game is opened.
let clearText = $state("");
let smitesText = $state("");
let deathsText = $state("");
let clearInvalid = $state(false);
let smitesInvalid = $state(false);
let deathsInvalid = $state(false);
let newTakeaway = $state("");
/** The takeaway being rewritten in place, and its text so far. Two values,
 *  not one nullable object: `bind:value` reads the text back a tick after
 *  each keystroke, and Escape can clear the edit inside that tick. */
let editingTakeaway = $state<number | null>(null);
let editingText = $state("");
let shownGame: number | null = null;

$effect(() => {
  const game = gameReview.current;
  if (!game || game.game.id === shownGame) return;
  shownGame = game.game.id;
  const review = gameReview.draft;
  clearText = formatClock(review.first_clear_ms);
  smitesText = review.smites_at_clear === null ? "" : String(review.smites_at_clear);
  deathsText = review.deaths === null ? "" : String(review.deaths);
  clearInvalid = smitesInvalid = deathsInvalid = false;
  newTakeaway = "";
  editingTakeaway = null;
});

function onClear(text: string) {
  clearText = text;
  const parsed = parseClock(text);
  clearInvalid = !parsed.ok;
  if (parsed.ok) edit({ first_clear_ms: parsed.value });
}

/** Pause on the clear, press the clock: the field takes the game time. */
function clearFromPlayhead() {
  const seconds = gameClockNow();
  if (seconds === null) return;
  onClear(formatClock(Math.floor(seconds) * 1000));
}

function onSmites(text: string) {
  smitesText = text;
  const parsed = parseCount(text);
  smitesInvalid = !parsed.ok;
  if (parsed.ok) edit({ smites_at_clear: parsed.value });
}

function onDeaths(text: string) {
  deathsText = text;
  const parsed = parseCount(text);
  deathsInvalid = !parsed.ok;
  if (parsed.ok) edit({ deaths: parsed.value });
}

async function submitTakeaway(event: SubmitEvent) {
  event.preventDefault();
  if (await addTakeaway(newTakeaway)) newTakeaway = "";
}

/** Enter adds the takeaway, as in a chat box; Shift+Enter is a new line. */
function takeawayKey(event: KeyboardEvent) {
  if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
  event.preventDefault();
  (event.currentTarget as HTMLTextAreaElement).form?.requestSubmit();
}

async function saveTakeaway(event: SubmitEvent) {
  event.preventDefault();
  if (editingTakeaway === null) return;
  if (await updateTakeaway(editingTakeaway, editingText)) editingTakeaway = null;
}

/** The same keys as adding one, and Escape puts the text back. Every key
 *  stops here, so typing never reaches the player's hotkeys. */
function editTakeawayKey(event: KeyboardEvent) {
  event.stopPropagation();
  if (event.key === "Escape") {
    event.preventDefault();
    editingTakeaway = null;
  } else {
    takeawayKey(event);
  }
}

/** Focused with the cursor after the text, as the note editor opens. */
function focusAtEnd(node: HTMLTextAreaElement) {
  node.focus();
  node.setSelectionRange(node.value.length, node.value.length);
}

// Only while the box is blank: that is when the markers are what counts.
const deathsHint = $derived.by(() => {
  if (deathsText !== "") return null;
  const markers = gameReview.current?.death_markers ?? null;
  if (markers === null) return "No death markers to count for this game.";
  return `Blank uses the ${markers} counted from the recording.`;
});
</script>

{#if gameReview.current}
  <div class="review-form flex flex-[1_0_auto] flex-col">
    <section class="review-section border-t border-border py-3 first:border-t-0 first:pt-0">
      <RatingControl
        label="Game"
        choices={GAME_CHOICES}
        value={gameReview.draft.game_rating}
        auto={gameReview.isAuto("game_rating")}
        onchange={(v) => edit({ game_rating: v })}
      />
      <RatingControl
        label="Lane"
        choices={LANE_CHOICES}
        value={gameReview.draft.lane_rating}
        onchange={(v) => edit({ lane_rating: v })}
      />
      <RatingControl
        label="Mental"
        choices={MENTAL_CHOICES}
        value={gameReview.draft.mental_rating}
        onchange={(v) => edit({ mental_rating: v })}
      />

      <div class="review-numbers mt-2 grid grid-cols-[1.5fr_1fr_1fr] gap-2">
        <div class="grid min-w-0 content-start gap-1">
          <label class="inline-flex items-center gap-1 text-13 text-muted" for="review-clear">Clear time</label>
          <span class="flex gap-1">
            <input
              id="review-clear"
              type="text"
              class="control h-8 w-full min-w-0 px-2 text-sm aria-invalid:border-loss"
              inputmode="numeric"
              placeholder="m:ss"
              aria-invalid={clearInvalid}
              value={clearText}
              oninput={(e) => onClear(e.currentTarget.value)}
            />
            <button
              type="button"
              class="clock-btn btn size-8 shrink-0 btn-ghost px-0"
              aria-label="Use the game time at the playhead"
              title="Use the game time at the playhead"
              onclick={clearFromPlayhead}
              ><Timer size={16} strokeWidth={1.5} aria-hidden="true" /></button
            >
          </span>
        </div>
        <div class="grid min-w-0 content-start gap-1">
          <label class="inline-flex items-center gap-1 text-13 text-muted" for="review-smites">Smites</label>
          <input
            id="review-smites"
            type="text"
            class="control h-8 w-full min-w-0 px-2 text-sm aria-invalid:border-loss"
            inputmode="numeric"
            aria-invalid={smitesInvalid}
            value={smitesText}
            oninput={(e) => onSmites(e.currentTarget.value)}
          />
        </div>
        <div class="grid min-w-0 content-start gap-1">
          <label class="inline-flex items-center gap-1 text-13 text-muted" for="review-deaths"
            >Deaths
            {#if gameReview.isAuto("deaths")}
              <span
                class="auto-tag rounded-sm border border-border px-1 text-xs font-normal text-muted"
                title="From the end-of-game stats">auto</span>
            {/if}</label
          >
          <input
            id="review-deaths"
            type="text"
            class="control h-8 w-full min-w-0 px-2 text-sm aria-invalid:border-loss"
            inputmode="numeric"
            placeholder={gameReview.current.death_markers === null
              ? ""
              : `${gameReview.current.death_markers} (auto)`}
            aria-invalid={deathsInvalid}
            value={deathsText}
            oninput={(e) => onDeaths(e.currentTarget.value)}
          />
        </div>
      </div>
      {#if deathsHint}<p class="mt-2 mb-0 text-13 text-muted">{deathsHint}</p>{/if}
    </section>

    <section class="review-section border-t border-border py-3 first:border-t-0 first:pt-0">
      <h3 class="m-0 mb-2 text-13 text-muted">Reviewing against</h3>
      {#if gameReview.current.objectives.length === 0}
        <p class="m-0 text-13 text-muted">No objectives were active when this game started.</p>
      {:else}
        <ul class="review-checklist m-0 list-none p-0">
          {#each gameReview.current.objectives as objective (objective.objective_id)}
            <li class="flex items-center gap-2 border-t border-border py-1 text-sm first:border-t-0">
              <label class="flex items-baseline gap-2">
                <input
                  type="checkbox"
                  class="accent-text-2"
                  checked={objective.ticked}
                  onchange={(e) => void setTicked(objective.objective_id, e.currentTarget.checked)}
                />
                <span>{objective.body}</span>
                {#if objective.status !== "active"}
                  <span class="text-muted">({objective.status})</span>
                {/if}
              </label>
            </li>
          {/each}
        </ul>
      {/if}
    </section>

    <section class="review-section border-t border-border py-3 first:border-t-0 first:pt-0">
      <h3 class="m-0 mb-2 text-13 text-muted">Takeaways</h3>
      {#if gameReview.current.takeaways.length > 0}
        <ul class="review-takeaways m-0 list-none p-0">
          {#each gameReview.current.takeaways as takeaway (takeaway.id)}
            <li class="flex items-center gap-2 border-t border-border py-1 text-sm first:border-t-0">
              {#if editingTakeaway === takeaway.id}
                <form class="takeaway-add flex flex-1 items-start gap-2" onsubmit={saveTakeaway}>
                  <textarea
                    class="control max-h-32 min-h-9 flex-1 resize-none px-3 py-2 text-sm field-sizing-content"
                    aria-label="Takeaway"
                    title="Enter saves; Shift+Enter starts a new line; Esc cancels"
                    bind:value={editingText}
                    onkeydown={editTakeawayKey}
                    use:focusAtEnd
                  ></textarea>
                  <button type="button" class="btn h-8 btn-ghost px-3" onclick={() => (editingTakeaway = null)}
                    >Cancel</button
                  >
                  <button
                    type="submit"
                    class="btn h-8 btn-primary px-3"
                    disabled={editingText.trim() === ""}>Save</button
                  >
                </form>
              {:else}
                <span class="takeaway-body min-w-0 flex-1 wrap-anywhere">{takeaway.body}</span>
                <button
                  type="button"
                  class="btn size-8 shrink-0 btn-ghost px-0"
                  aria-label="Edit takeaway"
                  title="Edit takeaway"
                  onclick={() => {
                    editingTakeaway = takeaway.id;
                    editingText = takeaway.body;
                  }}
                  ><Pencil size={16} strokeWidth={1.5} aria-hidden="true" /></button
                >
                {#if takeaway.promoted_to_id === null}
                  <button
                    type="button"
                    class="btn size-8 shrink-0 btn-ghost px-0"
                    aria-label="Promote to objective"
                    title="Promote to objective"
                    onclick={() => void promoteTakeaway(takeaway.id)}
                    ><CornerRightUp size={16} strokeWidth={1.5} aria-hidden="true" /></button
                  >
                {:else}
                  <span class="text-muted">Promoted</span>
                {/if}
                <button
                  type="button"
                  class="btn size-8 shrink-0 btn-danger px-0"
                  aria-label="Delete takeaway"
                  title="Delete takeaway"
                  onclick={() => void deleteTakeaway(takeaway.id)}
                  ><Trash2 size={16} strokeWidth={1.5} aria-hidden="true" /></button
                >
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
      <form class="takeaway-add mt-2 flex items-start gap-2" onsubmit={submitTakeaway}>
        <textarea
          rows="1"
          class="control max-h-32 min-h-9 flex-1 resize-none px-3 py-2 text-sm field-sizing-content"
          aria-label="New takeaway"
          placeholder="What will you do differently?"
          title="Enter adds it; Shift+Enter starts a new line"
          bind:value={newTakeaway}
          onkeydown={takeawayKey}
        ></textarea>
        <button type="submit" class="btn h-8 btn-primary px-3" disabled={newTakeaway.trim() === ""}>Add</button>
      </form>
    </section>
  </div>
{:else if gameReview.loading}
  <p class="m-0 text-muted">Loading…</p>
{:else}
  <p class="m-0 text-muted">No game is open.</p>
{/if}
