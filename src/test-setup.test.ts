import { describe, expect, it, vi } from "vitest";

function media() {
  const video = document.createElement("video");
  const events: string[] = [];
  video.addEventListener("play", () => events.push("play"));
  video.addEventListener("pause", () => events.push("pause"));
  return { video, events };
}

describe("media element shim", () => {
  it("flips paused at once and delivers pause a microtask later", async () => {
    const { video, events } = media();
    await video.play();
    events.length = 0;

    video.pause();
    expect(video.paused).toBe(true);
    expect(events).toEqual([]);

    await Promise.resolve();
    expect(events).toEqual(["pause"]);
  });

  it("fires nothing when pausing an already paused element", async () => {
    const { video } = media();
    const onPause = vi.fn();
    video.addEventListener("pause", onPause);

    video.pause();
    await Promise.resolve();
    expect(onPause).not.toHaveBeenCalled();
  });

  it.each(["load", "src"] as const)(
    "%s leaves a playing element paused with no event, and drops a queued pause",
    async (action) => {
      const trigger = (v: HTMLVideoElement) => {
        if (action === "load") v.load();
        else v.src = "asset:C:/vods/2.mp4";
      };

      const playing = media();
      await playing.video.play();
      playing.events.length = 0;
      trigger(playing.video);
      await Promise.resolve();
      expect(playing.video.paused).toBe(true);
      expect(playing.events).toEqual([]);

      const queued = media();
      await queued.video.play();
      queued.events.length = 0;
      queued.video.pause();
      trigger(queued.video);
      await Promise.resolve();
      expect(queued.video.paused).toBe(true);
      expect(queued.events).toEqual([]);
    },
  );

  it("delivers an older queued pause before play, with no late pause", async () => {
    const { video, events } = media();
    await video.play();
    events.length = 0;

    video.pause();
    await video.play();
    await Promise.resolve();
    expect(events).toEqual(["pause", "play"]);
    expect(video.paused).toBe(false);
  });
});
