/**
 * The player's sound: volume and mute as the user set them, the track layout,
 * and the separate `<audio>` that carries an isolated stem.
 *
 * **Volume and mute are the user's intent**, held here rather than read back
 * off the element. Playing an isolated stem means muting the video and
 * letting a separate `<audio>` carry the sound, so controls that read
 * `video.muted` would render a muted player over audible audio.
 *
 * The video element belongs to `Player`, which passes it in. The stem is a
 * plain field, not state: nothing renders from it.
 */

import { assetUrl, call } from "../../bridge";
import type { AudioLayout } from "../../types";
import { toast } from "../stores/toast.svelte";
import { stemCorrection } from "../timeline/stem";

type Video = HTMLVideoElement | undefined;

export class PlayerAudio {
  volume = $state(1);
  muted = $state(false);
  layout = $state<AudioLayout | null>(null);
  selectedTrack = $state(0);
  stem: HTMLAudioElement | null = null;

  /** Pushes the user's intent onto whichever element is producing sound. The
   *  video is muted whenever a stem plays, or the two would overlap. */
  apply = (video: Video) => {
    if (video) {
      video.volume = this.volume;
      video.muted = this.muted || this.stem !== null;
    }
    if (this.stem) {
      this.stem.volume = this.volume;
      this.stem.muted = this.muted;
    }
  };

  detach = (video: Video) => {
    if (!this.stem) return;
    this.stem.pause();
    this.stem.removeAttribute("src");
    this.stem.load();
    this.stem = null;
    this.apply(video);
  };

  resume = async (video: Video) => {
    if (!this.stem || !video) return;
    this.stem.currentTime = video.currentTime;
    this.stem.playbackRate = video.playbackRate;
    if (video.paused) return;
    try {
      await this.stem.play();
    } catch {
      // Autoplay rejection or a load race; the drift check retries next frame.
    }
  };

  /** Keeps the stem aligned. Only runs while playing, so a paused player
   *  costs nothing. */
  correctDrift = (video: Video) => {
    if (!this.stem || !video || video.paused || this.stem.seeking) return;
    const correction = stemCorrection(
      this.stem.currentTime - video.currentTime,
      video.playbackRate,
    );
    if (correction.seek) this.stem.currentTime = video.currentTime;
    this.stem.playbackRate = correction.playbackRate;
  };

  /**
   * Switches which audio track is audible.
   *
   * Track 0 is the combined mix and plays straight off the video element.
   * Anything else has to be extracted first: WebView2 gives no way to select
   * among the audio tracks of one `<video>` (see `capture.md#audio-tracks`).
   */
  select = async (index: number, video: Video, path: string | undefined) => {
    if (!video || !path) return;
    this.selectedTrack = index;

    if (index === 0) {
      this.detach(video);
      this.apply(video);
      return;
    }

    try {
      const stemPath = await call<string>("extract_audio_track", {
        recordingPath: path,
        trackIndex: index,
      });
      // The user can switch again while an extraction is in flight, and a
      // slow one must not stomp a newer choice.
      if (this.selectedTrack !== index) return;
      this.detach(video);
      const audio = new Audio(assetUrl(stemPath));
      audio.preload = "auto";
      audio.currentTime = video.currentTime;
      audio.playbackRate = video.playbackRate;
      this.stem = audio;
      this.apply(video);
      void this.resume(video);
    } catch (err) {
      if (this.selectedTrack !== index) return;
      toast(`Couldn't load that audio track: ${err}`, "error");
      // Fall back to the mix rather than leaving the player silent with a
      // picker claiming otherwise.
      this.selectedTrack = 0;
      this.detach(video);
    }
  };

  setRate = (r: number) => {
    if (this.stem) this.stem.playbackRate = r;
  };

  pause = () => {
    this.stem?.pause();
  };

  toggleMute = (video: Video) => {
    this.muted = !this.muted;
    this.apply(video);
  };

  setVolume = (v: number, video: Video) => {
    this.volume = v;
    this.muted = v === 0;
    this.apply(video);
  };

  /** Back to the mix, with the layout of the recording now loading (none, when
   *  the session is closing). */
  reset = (video: Video, layout: AudioLayout | null = null) => {
    this.detach(video);
    this.selectedTrack = 0;
    this.layout = layout;
  };
}
