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
import { untrack } from "svelte";
import { formatTime, vodHeading } from "../../../format";
import { onViewChange, showView } from "../../../router";
import { recordedWithout } from "../../library/problems";
import { laneOpponent, selfPlayer } from "../../library/scoreboard";
import { reviewFacts } from "../../review/facts";
import { placeNotes } from "../../review/notes";
import { Player } from "../../review/player.svelte";
import { closeReview, gameReview, openReviewForRecording } from "../../stores/gameReview.svelte";
import { closeRecording, review } from "../../stores/review.svelte";
import type { MetricKey } from "../../timeline/graph";
import NoteEditor from "./NoteEditor.svelte";
import PlayerControls from "./PlayerControls.svelte";
import ReviewRail from "./ReviewRail.svelte";
import Timeline from "./Timeline.svelte";

const player = new Player();

const heading = $derived(
  review.recording
    ? vodHeading(review.recording, laneOpponent(review.recording)?.champion ?? null)
    : "",
);

// When, how long, which queue and how it went, under the heading.
const facts = $derived(review.recording ? reviewFacts(review.recording) : []);

// What a capture failure cost this recording (#10), with every reason: the
// library row's line in full. Text only; the reasons are untrusted.
const without = $derived(
  review.recording ? recordedWithout(review.recording.diagnostics_json) : null,
);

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
 * Tears the session down: the file, the stem, and the store.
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

/**
 * Loads whichever recording the store says is open.
 *
 * Re-runs when the open recording or the element changes, and nothing the
 * load reads may re-run it: reloading the file because the speed, the volume
 * or the mute changed would send the video back to the start. So the load is
 * untracked, and it writes the review store too.
 */
$effect(() => {
  const row = review.recording;
  if (!row || !player.video) return;
  untrack(() => {
    void openReviewForRecording(row.id, {
      deaths: row.kda_d ?? selfPlayer(row)?.deaths ?? null,
    });
    player.load(row);
  });
});

$effect(() => player.listen(document));
</script>

<svelte:window onpointerup={player.endScrub} onpointercancel={player.endScrub} />

<div class="review-header">
  <button type="button" class="back-btn" onclick={close}>&larr; Back</button>
  <div class="review-title">
    <h2>{heading}</h2>
    {#if facts.length > 0}
      <p class="review-facts">
        {#each facts as fact, i (i)}<span>{fact}</span>{/each}
      </p>
    {/if}
  </div>
  <button
    type="button"
    class="icon-btn rail-toggle"
    aria-pressed={!player.railOpen}
    aria-label={player.railOpen ? "Hide the review panel" : "Show the review panel"}
    title={player.railOpen ? "Theatre mode: hide the review panel (t)" : "Show the review panel (t)"}
    onclick={player.toggleRail}>◧</button
  >
</div>

{#if without}
  <p class="review-without" role="note">{without.full}</p>
{/if}

<div class="review-body" bind:this={player.body}>
  <div class="review-layout" class:rail-closed={!player.railOpen}>
    <div class="review-main">
      <div class="player-area">
        <div class="player-wrap" bind:this={player.wrap}>
          <!-- svelte-ignore a11y_media_has_caption -->
          <video
            id="review-video"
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

          {#if player.videoError}
            <div class="video-error">
              <p>{player.videoError.message}</p>
              <code>{player.videoError.detail}</code>
            </div>
          {/if}

          {#if player.composer.composing}
            <!-- Keyed, because the editor seeds itself once from its props and
                 editing a second note straight after a first has to reseed. -->
            {#key player.composer.composing}
              <div class="note-composer">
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

          <PlayerControls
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
          />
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

      <p class="hint review-keys">
        Space play &middot; &larr; &rarr; 5s &middot; [ ] markers &middot; d / D deaths &middot; n note
        &middot; Esc back to video &middot; t theatre &middot; f fullscreen &middot; m mute
      </p>
    </div>

    <ReviewRail
      open={player.railOpen}
      markers={review.shown}
      beyond={review.footage.beyond}
      onseek={player.seekTo}
      currentTimeS={player.playhead}
      gameClockNow={player.gameClockNow}
      onstamp={player.noteAtPlayhead}
      onnoteedit={player.editNote}
      notes={placedNotes}
    />
  </div>
</div>
