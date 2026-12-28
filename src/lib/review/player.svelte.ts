/**
 * The review player: the `<video>`, the loop that publishes its position, and
 * everything the controls and keys do to it.
 *
 * **This is the imperative island, and it is deliberate.** A `<video>`'s
 * `currentTime` is not state anything should be diffing: it changes sixty
 * times a second while playing, the element is its own source of truth, and
 * every seek is a command rather than an assignment. So a `Player` holds a
 * real element reference and talks to it directly. What it does *not* do is
 * own the recording; that is `stores/review.svelte.ts`.
 *
 * The position is published into `playhead` from the rAF loop so the timeline
 * can draw it. That is one number crossing the boundary in one direction,
 * which is the smallest seam that still lets the timeline be declarative.
 *
 * One `Player` belongs to the page that made it. It is not a shared store.
 * Every method is an arrow function so it can be handed to markup as it is.
 */

import { isDeath, nextMarker, parkedAtEnd, pastWindowEnd, pointerTime, seekTarget } from "kage-ui";
import { assetUrl } from "../../bridge";
import type { RecordingRow } from "../../types";
import type { Note } from "../contract/types";
import { gameReview } from "../stores/gameReview.svelte";
import { review, setDuration } from "../stores/review.svelte";
import { toMarker } from "../timeline/rows";
import { PlayerAudio } from "./audio.svelte";
import { gameClockAt } from "./clock";
import { NoteComposer } from "./composer.svelte";
import { listenForHotkeys, SEEK_STEP_S } from "./hotkeys";
import { type ControlsUse, controlsShow, HIDE_AFTER_MS } from "./idle";
import { parseAudioLayout, playerRatio, videoErrorReport } from "./playback";
import { railOpenSaved, saveRailOpen } from "./rail";

export class Player {
  readonly audio = new PlayerAudio();
  readonly composer = new NoteComposer();

  // The elements, bound from the markup. `$state` so the load effect sees the
  // video appear.
  video = $state<HTMLVideoElement>();
  wrap = $state<HTMLElement>();
  body = $state<HTMLElement>();
  controls = $state<HTMLElement>();

  playhead = $state(0);
  paused = $state(true);
  rate = $state(1);
  fullscreen = $state(false);
  menuOpen = $state(false);
  helpOpen = $state(false);
  /** Whether the controls are drawn; `idle.ts` decides. */
  controlsShown = $state(true);
  /** Whether the review rail is beside the player, or folded away so the
   *  player has the width (theatre mode). Remembered across VODs. */
  railOpen = $state(railOpenSaved());
  videoError = $state<{ message: string; detail: string } | null>(null);

  private raf: number | null = null;
  private scrubbing: HTMLElement | null = null;
  private startApplied = false;
  /** Set when *we* paused because the window went away. */
  private pausedByHide = false;
  /** Whether the settings menu was open when the current click started.
   *
   * Not `$state`: nothing renders from it. It exists so that dismissing the
   * menu by clicking the video does not also pause the video. */
  private menuWasOpenOnPointerDown = false;
  private pointerOverControls = false;
  private lastActivity = 0;
  private hideTimer: ReturnType<typeof setTimeout> | undefined;
  /** Where the pointer last was on the screen. */
  private pointerAt = "";

  // --- The window -------------------------------------------------------

  /** Every seek goes through here, so nothing can land in the skipped lead
   *  or in the black tail past the end of the game. */
  seekTo = (videoTimeS: number) => {
    const target = seekTarget(videoTimeS, review.window);
    if (!this.video || target === null) return;
    this.video.currentTime = target;
  };

  seekBy = (seconds: number) => {
    if (this.video) this.seekTo(this.video.currentTime + seconds);
  };

  /** Seeks to the position `clientX` falls at along `track`. Takes the element
   *  so the in-player bar and the rich timeline can share it. */
  seekFromPointer = (track: HTMLElement, clientX: number) => {
    const video = this.video;
    if (!video || !Number.isFinite(video.duration) || !video.duration) return;
    const time = pointerTime(clientX, track.getBoundingClientRect(), review.window);
    if (time !== null) this.seekTo(time);
  };

  startScrub = (track: HTMLElement, e: PointerEvent) => {
    if (!this.video) return;
    // Seek first, capture second: the seek is the part that must happen, and
    // pointer capture can throw. Losing the click to that would be worse.
    this.seekFromPointer(track, e.clientX);
    this.scrubbing = track;
    track.classList.add("open");
    try {
      track.setPointerCapture(e.pointerId);
    } catch {
      // Dragging still works; it just stops tracking outside the element.
    }
  };

  moveScrub = (track: HTMLElement, clientX: number) => {
    if (this.scrubbing === track) this.seekFromPointer(track, clientX);
  };

  endScrub = (e: PointerEvent) => {
    const track = this.scrubbing;
    if (!track) return;
    this.scrubbing = null;
    this.active();
    track.classList.remove("open");
    try {
      track.releasePointerCapture(e.pointerId);
    } catch {
      // Never captured; nothing to release.
    }
  };

  // --- Hiding the controls ------------------------------------------------

  /** Something happened that shows the controls, for `HIDE_AFTER_MS` more,
   *  unless a video error rules them out. */
  active = () => {
    this.lastActivity = performance.now();
    clearTimeout(this.hideTimer);
    this.controlsShown = controlsShow(this.controlsUse(), 0);
    if (this.controlsShown) this.hideTimer = setTimeout(this.checkIdle, HIDE_AFTER_MS);
  };

  private controlsUse(): ControlsUse {
    return {
      paused: this.paused,
      scrubbing: this.scrubbing !== null,
      menuOpen: this.menuOpen,
      helpOpen: this.helpOpen,
      pointerOver: this.pointerOverControls,
      // Focus is read here rather than kept from events: a focused control
      // that stops being drawn loses focus without saying so.
      focusInside: this.controls?.contains(document.activeElement) ?? false,
      failed: this.videoError !== null,
    };
  }

  private checkIdle = () => {
    this.controlsShown = controlsShow(this.controlsUse(), performance.now() - this.lastActivity);
    // Something is holding them up. A pause needs no clock, because playing
    // again is activity; the rest is looked at again.
    if (this.controlsShown && !this.paused) {
      this.hideTimer = setTimeout(this.checkIdle, HIDE_AFTER_MS);
    }
  };

  /** The pointer moved over the player. */
  onPointerMove = (e: PointerEvent) => {
    // Chromium also sends a move when the layout changes under a still pointer,
    // which hiding the controls itself does.
    const at = `${e.screenX},${e.screenY}`;
    if (at === this.pointerAt) return;
    this.pointerAt = at;
    this.active();
  };

  onControlsPointer = (over: boolean) => {
    this.pointerOverControls = over;
    this.active();
  };

  toggleHelp = () => {
    this.helpOpen = !this.helpOpen;
    this.active();
  };

  closeHelp = () => {
    this.helpOpen = false;
    this.active();
  };

  // --- The loop ---------------------------------------------------------

  /**
   * Stops playback at the end of the window rather than letting it run into
   * the black tail.
   *
   * Checked from the rAF loop *and* from `timeupdate`: the loop is smooth but
   * only runs while a frame is produced, and `timeupdate` keeps firing at
   * ~4 Hz regardless. Whichever gets there first wins.
   */
  stopAtWindowEnd = () => {
    const video = this.video;
    if (!video || video.paused) return;
    if (!pastWindowEnd(video.currentTime, video.duration, review.window)) return;
    video.pause();
    // Clamped rather than left a few milliseconds past: "27:20 / 27:18" is
    // the kind of thing that looks like a bug.
    video.currentTime = review.window.end;
  };

  private loop = () => {
    this.stopAtWindowEnd();
    if (this.video) this.playhead = this.video.currentTime;
    this.audio.correctDrift(this.video);
    this.raf = requestAnimationFrame(this.loop);
  };

  private startLoop = () => {
    this.stopLoop();
    this.raf = requestAnimationFrame(this.loop);
  };

  private stopLoop = () => {
    if (this.raf !== null) cancelAnimationFrame(this.raf);
    this.raf = null;
  };

  // --- Controls ---------------------------------------------------------

  togglePlay = () => {
    const video = this.video;
    if (!video?.src) return;
    if (!video.paused) {
      video.pause();
      return;
    }
    // Parked at the end of the window, play would hit `stopAtWindowEnd` next
    // frame and pause again: a button that visibly does nothing. Restart,
    // which is what reaching the end of any other video does.
    if (parkedAtEnd(video.currentTime, review.window)) this.seekTo(review.window.start);
    video.play().catch(() => {});
  };

  toggleMute = () => this.audio.toggleMute(this.video);

  setVolume = (v: number) => this.audio.setVolume(v, this.video);

  setRate = (r: number) => {
    this.rate = r;
    if (this.video) this.video.playbackRate = r;
    this.audio.setRate(r);
  };

  selectTrack = (index: number) => {
    void this.audio.select(index, this.video, review.recording?.path);
  };

  toggleFullscreen = () => {
    if (!this.wrap) return;
    if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
    else this.wrap.requestFullscreen().catch(() => {});
  };

  toggleRail = () => {
    this.railOpen = !this.railOpen;
    saveRailOpen(this.railOpen);
  };

  /** The game clock where the player is: read on demand, never tracked. */
  gameClockNow = (): number | null => {
    if (!this.video) return null;
    return gameClockAt(this.video.currentTime, review.samples, review.markers);
  };

  jump = (direction: 1 | -1, predicate?: (m: { kind: string }) => boolean) => {
    if (!this.video) return;
    const markers = review.shown.map(toMarker);
    const target = nextMarker(markers, this.video.currentTime, direction, predicate);
    if (target) this.seekTo(target.videoTimeS);
  };

  /** Pauses and opens a timed note at the playhead: the `n` key and the form's
   *  "+ Note" button. Nothing happens, the video included, until the game's
   *  review has loaded. */
  noteAtPlayhead = () => {
    // No `src` is a file still being finished: its times are about to be
    // rebased, so a note placed now would land in the wrong place.
    if (!this.video?.getAttribute("src") || !gameReview.current) return;
    this.video.pause();
    this.composer.openAt(this.video.currentTime);
  };

  editNote = (note: Note) => {
    this.video?.pause();
    this.composer.edit(note);
  };

  // --- The element's events ---------------------------------------------

  onVideoClick = () => {
    // The guard is the whole subtlety: a click that dismissed the settings
    // menu started on a frame the user was not aiming at.
    if (this.menuWasOpenOnPointerDown) return;
    this.togglePlay();
  };

  onPlay = () => {
    this.paused = false;
    this.active();
    this.startLoop();
    void this.audio.resume(this.video);
  };

  onPause = () => {
    this.paused = true;
    this.active();
    this.stopLoop();
    this.audio.pause();
    // One last update, so the bar lands where the video actually stopped.
    if (this.video) this.playhead = this.video.currentTime;
  };

  onSeeked = () => {
    if (this.video) this.playhead = this.video.currentTime;
    void this.audio.resume(this.video);
  };

  onRateChange = () => {
    if (this.video) this.rate = this.video.playbackRate;
  };

  onLoadedMetadata = () => {
    const video = this.video;
    if (!video) return;
    setDuration(video.duration);
    this.publishRatio(video);
    // The first video position the player shows, applied once.
    if (!this.startApplied && review.window.start > 0) {
      this.startApplied = true;
      video.currentTime = review.window.start;
    }
  };

  onVideoError = () => {
    const video = this.video;
    if (!video) return;
    const err = video.error;
    this.videoError = videoErrorReport(
      err?.code ?? null,
      err?.message ?? null,
      video.currentSrc || video.src,
      review.recording?.path ?? null,
    );
    // The controls leave the page, so no `pointerleave` will come from them,
    // and an open menu would be back with the next recording's.
    this.menuOpen = false;
    this.pointerOverControls = false;
    this.active();
  };

  /**
   * Hands the recording's real aspect ratio to CSS as `--player-ratio`.
   *
   * `.player-wrap` caps the player by height and has to express that cap as a
   * *width*; capping the height instead letterboxes inside a full-width
   * element (`frontend.md`, "The review fits the window"). Turning a height
   * budget into a width needs the ratio, and only the file knows it. It goes
   * on `.review-body` rather than the player, because the column widths and
   * the timeline's height are worked out from it too.
   */
  private publishRatio(video: HTMLVideoElement) {
    const ratio = playerRatio(video.videoWidth, video.videoHeight);
    if (ratio && this.body) this.body.style.setProperty("--player-ratio", ratio);
  }

  // --- Lifecycle --------------------------------------------------------

  /** Points the element at a recording and puts the player back to its
   *  defaults. The caller keeps this untracked: nothing it reads may re-run
   *  the effect that loads. */
  load = (row: RecordingRow) => {
    const video = this.video;
    if (!video) return;
    this.startApplied = false;
    this.videoError = null;
    // Assigned, not asked for: assigning `src` drops a queued pause event and
    // fires none, so `onPause` does not run.
    this.stopLoop();
    this.paused = true;
    this.pausedByHide = false;
    this.playhead = 0;
    this.active();
    this.audio.reset(video, parseAudioLayout(row.audio_tracks_json));
    video.src = assetUrl(row.path);
    video.playbackRate = this.rate;
    this.audio.apply(video);
  };

  /** The player half of closing a session: the file, the stem and the note
   *  editor. A note not yet saved is discarded, as Cancel discards it. */
  reset = () => {
    this.stopLoop();
    this.menuOpen = false;
    this.helpOpen = false;
    this.composer.cancel();
    this.audio.reset(this.video);
    this.videoError = null;
    // Assigned, not asked for: this runs from a view change, which must not
    // come to depend on what the player is doing, and loading drops the queued
    // pause event so `onPause` does not run.
    this.controlsShown = true;
    this.paused = true;
    this.pausedByHide = false;
    this.playhead = 0;
    this.startApplied = false;
    if (this.video) {
      this.video.pause();
      this.video.removeAttribute("src");
      this.video.load();
    }
  };

  /**
   * Installs the document-level listeners and returns the function that
   * removes them. Reads no state while installing, so the effect that calls it
   * runs once; its cleanup stops the loop and detaches the stem.
   *
   * **The hotkeys are the only marker navigation available in fullscreen**,
   * because the rich timeline is outside `.player-wrap` and is not rendered
   * there.
   *
   * A hidden window still decodes video and still plays the detached stem,
   * which is the single largest thing this app can burn while minimised to
   * the tray. So an open, playing VOD is paused while the window is hidden,
   * and only a video the user had actually left playing is resumed.
   */
  listen = (doc: Document): (() => void) => {
    const stopHotkeys = listenForHotkeys(
      doc,
      () => ({ reviewOpen: review.isOpen, menuOpen: this.menuOpen, helpOpen: this.helpOpen }),
      {
        togglePlay: this.togglePlay,
        seekForward: () => this.seekBy(SEEK_STEP_S),
        seekBack: () => this.seekBy(-SEEK_STEP_S),
        toggleFullscreen: this.toggleFullscreen,
        toggleMute: this.toggleMute,
        nextMarker: () => this.jump(1),
        prevMarker: () => this.jump(-1),
        nextDeath: () => this.jump(1, isDeath),
        prevDeath: () => this.jump(-1, isDeath),
        toggleRail: this.toggleRail,
        noteAtPlayhead: this.noteAtPlayhead,
        leaveField: () => (doc.activeElement as HTMLElement | null)?.blur(),
        closeMenu: () => {
          this.menuOpen = false;
        },
        toggleHelp: this.toggleHelp,
      },
      // Every player key shows the controls, or a seek in fullscreen would land
      // with nothing to say where.
      this.active,
    );

    const onVisibility = () => {
      const video = this.video;
      if (!video || !review.isOpen) return;
      if (doc.hidden) {
        if (!video.paused) {
          this.pausedByHide = true;
          video.pause();
        }
        return;
      }
      if (this.pausedByHide) {
        this.pausedByHide = false;
        void video.play().catch(() => {
          // Resuming is a courtesy; the user can press play.
        });
      }
    };

    const onFullscreenChange = () => {
      this.fullscreen = doc.fullscreenElement === this.wrap;
      // Closed on the way in and out: the panel is positioned against the
      // control row, which moves.
      this.menuOpen = false;
    };

    const onPointerDown = (e: PointerEvent) => {
      // Recorded before the dismissal below, because the click that closes the
      // menu lands on the video and must not also toggle playback.
      this.menuWasOpenOnPointerDown = this.menuOpen;
      if (!this.menuOpen) return;
      if (!(e.target as HTMLElement).closest(".player-menu")) this.menuOpen = false;
    };

    doc.addEventListener("visibilitychange", onVisibility);
    doc.addEventListener("fullscreenchange", onFullscreenChange);
    doc.addEventListener("pointerdown", onPointerDown);
    return () => {
      stopHotkeys();
      doc.removeEventListener("visibilitychange", onVisibility);
      doc.removeEventListener("fullscreenchange", onFullscreenChange);
      doc.removeEventListener("pointerdown", onPointerDown);
      clearTimeout(this.hideTimer);
      this.stopLoop();
      this.audio.detach(this.video);
    };
  };
}
