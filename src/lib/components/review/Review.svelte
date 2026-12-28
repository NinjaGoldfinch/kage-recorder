<!--
  The review page: the recording's heading, the player over its timeline, and
  the rail beside them.

  This is wiring. The player's element, its loop and everything the controls
  do to it live in `review/player.svelte.ts`, one `Player` per mounted page;
  its sound and the note editor are `PlayerAudio` and `NoteComposer` beside
  it. What it does *not* own is the recording; that is `stores/review.svelte.ts`.

  The review form and the event list sit beside the player in `ReviewRail`, so
  notes are written with the footage on screen. Opening a recording loads its
  game review too, and closing writes it first.
-->

<script lang="ts">
import ArrowLeft from "@lucide/svelte/icons/arrow-left";
import ArrowRight from "@lucide/svelte/icons/arrow-right";
import PanelRightClose from "@lucide/svelte/icons/panel-right-close";
import PanelRightOpen from "@lucide/svelte/icons/panel-right-open";
import type { MetricKey } from "kage-ui";
import { untrack } from "svelte";
import { formatTime, vodHeading } from "../../../format";
import { onViewChange, showView } from "../../../router";
import { recordedWithout } from "../../library/problems";
import { laneOpponent, selfPlayer } from "../../library/scoreboard";
import { reviewFacts } from "../../review/facts";
import { placeNotes } from "../../review/notes";
import { Player } from "../../review/player.svelte";
import { fileReady, settledRow } from "../../review/settling";
import {
  closeReview,
  flushReview,
  gameReview,
  openReviewForRecording,
} from "../../stores/gameReview.svelte";
import { library } from "../../stores/library.svelte";
import { closeRecording, openRecording, review } from "../../stores/review.svelte";
import { ourSide } from "../../timeline/rows";
import KeyHelp from "./KeyHelp.svelte";
import NoteEditor from "./NoteEditor.svelte";
import PlayerControls from "./PlayerControls.svelte";
import ReviewRail from "./ReviewRail.svelte";
import Timeline from "./Timeline.svelte";
import "./layout.css";

const player = new Player();

// The long heading, with the matchup. Its own "— Win" is left to `result`,
// which draws the word as the library row does, so it is said once.
const title = $derived(
  review.recording
    ? vodHeading(
        { ...review.recording, win: null },
        laneOpponent(review.recording)?.champion ?? null,
      )
    : "",
);

// The library row's outcome word and its colour; nothing for an undecided game.
const result = $derived(
  review.recording && review.recording.win !== null
    ? review.recording.win
      ? { word: "Victory", colour: "text-win" }
      : { word: "Defeat", colour: "text-loss" }
    : null,
);

// When, how long, which queue and how it went, under the heading.
const facts = $derived(review.recording ? reviewFacts(review.recording) : []);

// What a capture failure cost this recording, with every reason: the library
// row's line in full. Text only; the reasons are untrusted.
const without = $derived(
  review.recording ? recordedWithout(review.recording.diagnostics_json) : null,
);

// The map side we played, for the Events tab's dots.
const side = $derived(ourSide(review.samples));

/** The game's timed notes, placed in this recording. */
const placedNotes = $derived(
  placeNotes(
    gameReview.current?.notes ?? [],
    gameReview.current?.game.recording_offset_ms ?? null,
    review.markers,
    review.samples,
  ),
);

/**
 * Tears the session down: the file, the stem, the note editor, and the store.
 *
 * Separate from `close` because the Back button is not the only way out. The
 * app bar's Objectives and Settings leave the review too, and a session left
 * open behind them is still "open" to the store: the hidden video keeps
 * playing and the hotkeys keep driving it, and opening the same recording
 * again assigns an unchanged row, so the load effect never re-runs and
 * `loadedmetadata` never re-publishes the duration the store just zeroed. The
 * window is then empty, and the player cannot play or place a marker.
 */
function teardown() {
  player.reset();
  closeRecording();
  // Not awaited: the save is flushed in the background, and the library does
  // not need to wait for it to show.
  void closeReview();
}

function close() {
  teardown();
  showView("library");
}

// Any other way out of the review closes it too. Nothing navigates back to
// `review` except opening a recording, so there is no session to come back to.
$effect(() =>
  onViewChange((view) => {
    if (view !== "review" && untrack(() => review.isOpen)) teardown();
  }),
);

// The open recording's id. The row object changes when the file settles and the
// recording is opened again, and the game review is already open by then.
const openId = $derived(review.recording?.id ?? null);

// Opens the game review for whichever recording is open. The row is read
// untracked: nothing but the id may re-run this.
$effect(() => {
  if (openId === null) return;
  untrack(() => {
    const row = review.recording;
    if (!row) return;
    void openReviewForRecording(row.id, {
      deaths: row.kda_d ?? selfPlayer(row)?.deaths ?? null,
    });
  });
});

/**
 * Loads the open recording's file, once the daemon has finished with it.
 *
 * Re-runs when the open row or the element changes, and nothing the load reads
 * may re-run it: reloading the file because the speed, the volume or the mute
 * changed would send the video back to the start. So the load is untracked.
 */
$effect(() => {
  const row = review.recording;
  if (!row || !player.video || !fileReady(row)) return;
  untrack(() => player.load(row));
});

// A recording opened while its remux or trim was owed is opened again when the
// library says it is final: the row has a new length and size, and the markers
// and samples were rebased by the trim.
$effect(() => {
  const open = review.recording;
  if (!open) return;
  const fresh = settledRow(open, library.rows);
  if (fresh) untrack(() => void openRecording(fresh));
});

$effect(() => player.listen(document));

// A hidden page's timers are slowed, so an unsaved review is written as it goes
// away rather than when the autosave's delay runs out. Coming back retries a
// save that failed while nobody could see it say so.
$effect(() => {
  const flush = () => void flushReview();
  document.addEventListener("visibilitychange", flush);
  return () => document.removeEventListener("visibilitychange", flush);
});
</script>

<svelte:window onpointerup={player.endScrub} onpointercancel={player.endScrub} />

<div class="review-header mb-2 flex items-start gap-4">
  <button type="button" class="back-btn btn btn-secondary shrink-0" onclick={close}>
    <ArrowLeft size={16} strokeWidth={1.5} aria-hidden="true" />Library
  </button>
  <div class="min-w-0 flex-1">
    <div class="flex items-baseline gap-3">
      <h2 class="m-0 truncate text-xl font-medium">{title}</h2>
      {#if result !== null}
        <span class="review-result shrink-0 font-medium {result.colour}">{result.word}</span>
      {/if}
    </div>
    {#if facts.length > 0}
      <p class="review-facts m-0 truncate text-13 text-muted tabular-nums">{facts.join(" · ")}</p>
    {/if}
  </div>
  <button
    type="button"
    class="rail-toggle btn btn-ghost size-9 shrink-0 p-0"
    aria-pressed={!player.railOpen}
    aria-label={player.railOpen ? "Hide the review panel" : "Show the review panel"}
    title={player.railOpen ? "Theatre mode: hide the review panel (t)" : "Show the review panel (t)"}
    onclick={player.toggleRail}
  >
    {#if player.railOpen}
      <PanelRightClose size={16} strokeWidth={1.5} aria-hidden="true" />
    {:else}
      <PanelRightOpen size={16} strokeWidth={1.5} aria-hidden="true" />
    {/if}
  </button>
</div>

{#if without}
  <p class="review-without mt-0 mb-2 text-sm wrap-anywhere text-warn" role="note">{without.full}</p>
{/if}

<div class="review-body" bind:this={player.body}>
  <div class="review-layout" class:rail-closed={!player.railOpen}>
    <div class="review-main">
      <div class="player-area">
        <div
          class="player-wrap relative overflow-hidden rounded-lg bg-bg ring-1 ring-border {player.controlsShown ||
          player.videoError
            ? ''
            : 'cursor-none'}"
          bind:this={player.wrap}
          onpointermove={player.onPointerMove}
          role="group"
          aria-label="Player"
        >
          <!-- svelte-ignore a11y_media_has_caption -->
          <video
            id="review-video"
            class="bg-bg"
            bind:this={player.video}
            onclick={player.onVideoClick}
            onloadedmetadata={player.onLoadedMetadata}
            onerror={player.onVideoError}
            onplay={player.onPlay}
            onpause={player.onPause}
            onseeked={player.onSeeked}
            ontimeupdate={player.stopAtWindowEnd}
            onratechange={player.onRateChange}
          ></video>

          {#if review.recording && !fileReady(review.recording)}
            <div
              class="video-finishing absolute inset-0 flex flex-col items-center justify-center gap-2 overflow-y-auto bg-bg/95 p-6 text-center text-text"
            >
              <p class="m-0">This recording is still being finished.</p>
              <p class="m-0 text-text-2">It opens here on its own in a few seconds.</p>
            </div>
          {/if}

          {#if player.videoError}
            <div
              class="video-error absolute inset-0 flex flex-col items-center justify-center-safe gap-2 overflow-y-auto bg-bg/95 p-6 text-center text-text"
            >
              <p class="m-0">{player.videoError.message}</p>
              <code
                class="block max-w-full rounded bg-raised px-2 py-1 font-mono text-xs wrap-break-word text-text-2"
                >{player.videoError.detail}</code
              >
            </div>
          {/if}

          {#if player.composer.composing}
            <!-- Keyed, because the editor seeds itself once from its props and
                 editing a second note straight after a first has to reseed. -->
            {#key player.composer.composing}
              <div
                class="note-composer absolute bottom-18 left-1/2 z-[3] w-[min(32rem,calc(100%-2rem))] -translate-x-1/2 rounded-md border border-border-strong bg-bg/95 p-3 shadow-lg"
              >
                <NoteEditor
                  label="Note at {formatTime(player.composer.composing.tsMs / 1000)}"
                  kind={player.composer.composing.note?.kind}
                  body={player.composer.composing.note?.body}
                  onsave={player.composer.save}
                  oncancel={player.composer.cancel}
                />
              </div>
            {/key}
          {/if}

          <KeyHelp open={player.helpOpen} onclose={player.closeHelp} />

          <!-- Not drawn over a video error, rather than hidden: hidden controls
               still take Tab. -->
          {#if !player.videoError}
            <PlayerControls
              bind:element={player.controls}
              shown={player.controlsShown}
              markers={review.footage.inside}
              {side}
              window={review.window}
              atS={Math.max(0, player.playhead - review.window.start)}
              totalS={review.window.span}
              paused={player.paused}
              muted={player.audio.muted}
              volume={player.audio.volume}
              rate={player.rate}
              fullscreen={player.fullscreen}
              layout={player.audio.layout}
              selectedTrack={player.audio.selectedTrack}
              menuOpen={player.menuOpen}
              ontoggleplay={player.togglePlay}
              ontogglemute={player.toggleMute}
              onvolume={player.setVolume}
              onrate={player.setRate}
              ontrack={player.selectTrack}
              ontogglefullscreen={player.toggleFullscreen}
              onmenu={(open) => (player.menuOpen = open)}
              onscrub={player.moveScrub}
              onscrubstart={player.startScrub}
              onseek={player.seekTo}
              onpointer={player.onControlsPointer}
              onactive={player.active}
            />
          {/if}
        </div>
      </div>

      <!--
        Only the markers the file reaches are drawn. A crashed recording carries
        markers for moments past its own end, and `windowFraction` clamps, so drawing
        them would pile a stack of unrelated events onto the final frame. They are
        listed instead: see `splitByFootage`.
      -->
      <Timeline
        markers={review.footage.inside}
        samples={review.samples}
        metric={review.metric}
        window={review.window}
        currentTimeS={player.playhead}
        onmetric={(m: MetricKey) => (review.metric = m)}
        onseek={player.seekTo}
        onscrub={player.moveScrub}
        onscrubstart={player.startScrub}
        notes={placedNotes}
      />
    </div>

    <!-- Under both columns, so the rail ends level with the timeline card. -->
    <p class="review-keys mt-2 mb-0 truncate text-xs text-muted">
      ? all keys &middot; Space play &middot;
      <!-- The bundled fonts have no arrows. -->
      <ArrowLeft size={14} strokeWidth={1.5} class="inline align-middle" aria-label="Left arrow" />
      <ArrowRight size={14} strokeWidth={1.5} class="inline align-middle" aria-label="Right arrow" />
      5s &middot; [ ] markers &middot; d / D deaths &middot; n note
      &middot; Esc back to video &middot; t theatre &middot; f fullscreen &middot; m mute
    </p>

    <ReviewRail
      open={player.railOpen}
      recording={review.recording}
      markers={review.shown}
      beyond={review.footage.beyond}
      onseek={player.seekTo}
      currentTimeS={player.playhead}
      gameClockNow={player.gameClockNow}
      onstamp={player.noteAtPlayhead}
      onnoteedit={player.editNote}
      notes={placedNotes}
      {side}
    />
  </div>
</div>
