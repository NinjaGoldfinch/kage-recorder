import { beforeEach, describe, expect, it, vi } from "vitest";

/**
 * The player's sound: what the user asked for, and which element carries it.
 * The video is a real `<video>` that jsdom makes inert; the stem is jsdom's
 * `Audio`.
 */

const call = vi.hoisted(() => vi.fn());
vi.mock("../../bridge", () => ({ call, assetUrl: (p: string) => `asset:${p}` }));
const toast = vi.hoisted(() => vi.fn());
vi.mock("../stores/toast.svelte", () => ({ toast }));

import { PlayerAudio } from "./audio.svelte";

let audio: PlayerAudio;
let video: HTMLVideoElement;

/** An extraction the test settles by hand. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

beforeEach(() => {
  call.mockReset();
  toast.mockReset();
  audio = new PlayerAudio();
  video = document.createElement("video");
});

describe("volume and mute", () => {
  it("push the user's intent onto the video", () => {
    audio.setVolume(0.4, video);
    expect(video.volume).toBe(0.4);
    expect(video.muted).toBe(false);

    audio.toggleMute(video);
    expect(audio.muted).toBe(true);
    expect(video.muted).toBe(true);
    audio.toggleMute(video);
    expect(video.muted).toBe(false);
  });

  it("treat a volume of zero as muting", () => {
    audio.setVolume(0, video);
    expect(audio.muted).toBe(true);
    expect(video.muted).toBe(true);
  });

  it("are held as the user set them, not read back off the element", () => {
    audio.stem = new Audio();
    audio.apply(video);
    // The video is muted so the stem is heard, and the user has not muted.
    expect(video.muted).toBe(true);
    expect(audio.muted).toBe(false);
  });

  it("go to the stem too", () => {
    audio.stem = new Audio();
    audio.setVolume(0.3, video);
    expect(audio.stem.volume).toBe(0.3);
    audio.toggleMute(video);
    expect(audio.stem.muted).toBe(true);
  });

  it("tolerate there being no element yet", () => {
    expect(() => audio.apply(undefined)).not.toThrow();
  });
});

describe("selecting a track", () => {
  it("does nothing without an element or a path", async () => {
    await audio.select(1, undefined, "C:/vods/1.mp4");
    await audio.select(1, video, undefined);
    expect(call).not.toHaveBeenCalled();
    expect(audio.selectedTrack).toBe(0);
  });

  it("plays track 0 straight off the video", async () => {
    audio.stem = new Audio();
    await audio.select(0, video, "C:/vods/1.mp4");
    expect(audio.stem).toBeNull();
    expect(video.muted).toBe(false);
    expect(call).not.toHaveBeenCalled();
  });

  it("extracts another track and plays it as a stem, with the video muted", async () => {
    call.mockResolvedValue("C:/stems/1-2.m4a");
    video.currentTime = 12;
    await audio.select(2, video, "C:/vods/1.mp4");

    expect(call).toHaveBeenCalledWith("extract_audio_track", {
      recordingPath: "C:/vods/1.mp4",
      trackIndex: 2,
    });
    expect(audio.selectedTrack).toBe(2);
    expect(audio.stem?.getAttribute("src")).toBe("asset:C:/stems/1-2.m4a");
    expect(audio.stem?.currentTime).toBe(12);
    expect(video.muted).toBe(true);
  });

  it("does not let a slow extraction stomp a newer choice", async () => {
    const slow = deferred<string>();
    call.mockReturnValueOnce(slow.promise).mockResolvedValueOnce("C:/stems/1-3.m4a");

    const first = audio.select(2, video, "C:/vods/1.mp4");
    await audio.select(3, video, "C:/vods/1.mp4");
    slow.resolve("C:/stems/1-2.m4a");
    await first;

    expect(audio.selectedTrack).toBe(3);
    expect(audio.stem?.getAttribute("src")).toBe("asset:C:/stems/1-3.m4a");
  });

  it("falls back to the mix, with a toast, when the extraction fails", async () => {
    call.mockRejectedValue("no ffmpeg");
    await audio.select(2, video, "C:/vods/1.mp4");

    expect(toast).toHaveBeenCalledWith("Couldn't load that audio track: no ffmpeg", "error");
    expect(audio.selectedTrack).toBe(0);
    expect(audio.stem).toBeNull();
    expect(video.muted).toBe(false);
  });

  it("says nothing of a failure the user has already moved on from", async () => {
    const slow = deferred<string>();
    call.mockReturnValueOnce(slow.promise);
    const first = audio.select(2, video, "C:/vods/1.mp4");
    await audio.select(0, video, "C:/vods/1.mp4");
    slow.reject("late");
    await first;

    expect(toast).not.toHaveBeenCalled();
    expect(audio.selectedTrack).toBe(0);
  });
});

describe("the stem", () => {
  async function withStem() {
    call.mockResolvedValue("C:/stems/1-2.m4a");
    await audio.select(2, video, "C:/vods/1.mp4");
    return audio.stem as HTMLAudioElement;
  }

  it("is detached, and the video audible again", async () => {
    await withStem();
    audio.detach(video);
    expect(audio.stem).toBeNull();
    expect(video.muted).toBe(false);
  });

  it("follows the video's rate", async () => {
    const stem = await withStem();
    audio.setRate(1.5);
    expect(stem.playbackRate).toBe(1.5);
  });

  it("is resynced to the video, and played only while it plays", async () => {
    const stem = await withStem();
    const play = vi.spyOn(stem, "play").mockResolvedValue();
    video.currentTime = 40;
    video.playbackRate = 2;

    await audio.resume(video);
    expect(stem.currentTime).toBe(40);
    expect(stem.playbackRate).toBe(2);
    expect(play).not.toHaveBeenCalled();

    await video.play();
    await audio.resume(video);
    expect(play).toHaveBeenCalledOnce();
  });

  it("survives a play that is rejected", async () => {
    const stem = await withStem();
    vi.spyOn(stem, "play").mockRejectedValue(new Error("autoplay"));
    await video.play();
    await expect(audio.resume(video)).resolves.toBeUndefined();
  });

  it("pauses with the video", async () => {
    const stem = await withStem();
    const pause = vi.spyOn(stem, "pause");
    audio.pause();
    expect(pause).toHaveBeenCalledOnce();
  });

  describe("drift", () => {
    it("is left alone while the video is paused", async () => {
      const stem = await withStem();
      stem.currentTime = 5;
      audio.correctDrift(video);
      expect(stem.currentTime).toBe(5);
    });

    it("is seeked out when it is large", async () => {
      const stem = await withStem();
      await video.play();
      video.currentTime = 10;
      stem.currentTime = 10.5;
      audio.correctDrift(video);
      expect(stem.currentTime).toBe(10);
    });

    it("is nudged through the rate when it is small", async () => {
      const stem = await withStem();
      await video.play();
      video.currentTime = 10;
      stem.currentTime = 10.1;
      audio.correctDrift(video);
      expect(stem.currentTime).toBe(10.1);
      expect(stem.playbackRate).toBe(0.98);

      stem.currentTime = 9.9;
      audio.correctDrift(video);
      expect(stem.playbackRate).toBe(1.02);
    });

    it("does nothing without a stem", async () => {
      await video.play();
      expect(() => audio.correctDrift(video)).not.toThrow();
    });
  });
});

describe("reset", () => {
  it("goes back to the mix with the layout it is given", async () => {
    call.mockResolvedValue("C:/stems/1-2.m4a");
    await audio.select(2, video, "C:/vods/1.mp4");
    const layout = { tracks: [{ label: "Everything" }] } as never;

    audio.reset(video, layout);
    expect(audio.stem).toBeNull();
    expect(audio.selectedTrack).toBe(0);
    expect(audio.layout).toEqual(layout);

    audio.reset(video);
    expect(audio.layout).toBeNull();
  });
});
