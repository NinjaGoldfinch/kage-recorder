import { describe, expect, it } from "vitest";
import type { RecordingRow } from "../../types";
import type { CloudPlan, UploadEntry, UploadWait } from "../contract/types";
import {
  badgeFor,
  failureWords,
  isUnlimited,
  percent,
  planName,
  progressLine,
  queuedWhy,
  rateText,
  recordingName,
  remainingText,
  storageWords,
  usageParts,
  visibilityWords,
  waitWords,
} from "./words";

describe("recordingName", () => {
  const board = JSON.stringify({
    players: [
      { champion: "Ahri", team: "ORDER", position: "Middle", is_us: true },
      { champion: "Sylas", team: "CHAOS", position: "Middle" },
    ],
  });
  const row = (over: Partial<RecordingRow>) =>
    ({
      champion: "Ahri",
      scoreboard_json: null,
      game_mode: null,
      path: "C:/v/a.mp4",
      ...over,
    }) as RecordingRow;

  it("says the matchup, the champion alone, the title, or that it is gone", () => {
    expect(recordingName(row({ scoreboard_json: board }))).toBe("Ahri vs Sylas");
    expect(recordingName(row({}))).toBe("Ahri");
    expect(recordingName(row({ champion: null, path: "C:/v/Some game.mp4" }))).toBe(
      "Some game.mp4",
    );
    expect(recordingName(undefined)).toBe("A recording no longer in the library");
  });
});

const GB = 1024 ** 3;
const MB = 1024 ** 2;

const plan: CloudPlan = {
  id: "free",
  status: "active",
  quota_bytes: 5 * GB,
  max_vod_bytes: 2 * GB,
  retention_days: null,
  max_devices: 2,
};

function entry(over: Partial<UploadEntry> = {}): UploadEntry {
  return {
    recordingId: 1,
    state: "queued",
    reason: "manual",
    queuedAt: 0,
    sourceBytes: GB,
    bytesSent: 0,
    attempts: 0,
    nextAttemptAt: null,
    lastError: null,
    waiting: null,
    visibility: null,
    vodUrl: null,
    ...over,
  };
}

const clock = (ms: number) => `at ${ms}`;

describe("waitWords", () => {
  const say = (wait: UploadWait, attempts = 0, ahead: string | null = null) =>
    waitWords(wait, { attempts }, { clock, ahead });

  it("says something plain for every wait", () => {
    expect(say({ kind: "clientTooOld" })).toContain("too old");
    expect(say({ kind: "unlinked" })).toContain("Settings → Cloud");
    expect(say({ kind: "pausedByUser" })).toBe("Paused. It carries on when you resume.");
    expect(say({ kind: "metered" })).toBe(
      "Paused on a metered connection. It carries on when the connection is not metered, or choose to upload on metered connections in Settings → Cloud.",
    );
    expect(say({ kind: "game" })).toContain("champion select or a game");
    expect(say({ kind: "notSettled" })).toBe(
      "The recording is still being trimmed. It goes once the trim is done.",
    );
    expect(say({ kind: "noDiskSpace" })).toContain("free disk space");
    expect(say({ kind: "readOnly" })).toContain("Retry now asks the server again");
    expect(say({ kind: "addressChanged" })).toContain("Unlink and link again");
  });

  it("names the attempt and the time of the next try", () => {
    expect(say({ kind: "backoff", until: 99 }, 3)).toBe(
      "Attempt 3 did not go through. Next try at at 99.",
    );
    expect(say({ kind: "backoff", until: 99 }, 0)).toContain("Attempt 1 ");
  });

  it("names the recording ahead when it is known, and falls back when it is not", () => {
    const behind: UploadWait = { kind: "behind", recordingId: 14 };
    expect(say(behind, 0, "Ahri vs Sylas")).toBe(
      "One recording at a time. It goes after Ahri vs Sylas.",
    );
    expect(say(behind)).toBe(
      "One recording at a time. It goes when the upload ahead of it is done.",
    );
  });
});

describe("queuedWhy", () => {
  it("says an automatic row was automatic, and nothing for a manual one", () => {
    expect(queuedWhy("auto")).toBe("queued automatically");
    expect(queuedWhy("manual")).toBeNull();
  });
});

describe("failureWords", () => {
  it("says a recording is larger than the plan allows", () => {
    const f = failureWords(entry({ state: "over_quota", sourceBytes: 3 * GB }), plan);
    expect(f.plain).toBe("This recording is larger than your plan allows (2.0 GB).");
    expect(f.short).toBe("Too large for your plan");
    expect(f.tone).toBe("text-warn");
  });

  it("says storage is full otherwise, or when the plan is not known", () => {
    for (const p of [plan, null]) {
      const f = failureWords(entry({ state: "over_quota", sourceBytes: MB }), p);
      expect(f.plain).toBe(
        "There is not enough room left in your cloud storage for this recording.",
      );
      expect(f.short).toBe("Storage full");
      expect(f.tone).toBe("text-warn");
    }
  });

  it("reads the daemon's gave-up prefix, with or without a reason after it", () => {
    const f = failureWords(
      entry({ state: "failed", lastError: "gave up after 10 failed attempts: 503" }),
      plan,
    );
    expect(f).toEqual({
      plain: "Kage gave up after 10 tries.",
      short: "Gave up after 10 tries",
      tone: "text-loss",
    });
    expect(
      failureWords(entry({ state: "failed", lastError: "gave up after 4 failed attempts" }), plan)
        .short,
    ).toBe("Gave up after 4 tries");
  });

  it("falls back to a general sentence for any other failure", () => {
    for (const lastError of ["the file is not a video", null]) {
      const f = failureWords(entry({ state: "failed", lastError }), plan);
      expect(f.plain).toBe("The upload was refused, so Kage stopped trying.");
      expect(f.short).toBe("Refused");
      expect(f.tone).toBe("text-loss");
    }
  });
});

describe("badgeFor", () => {
  const word = (e: UploadEntry | undefined, p?: { bytesSent: number; sourceBytes: number }) =>
    badgeFor(e, p ?? null, plan);

  it("has nothing for no row or a cancelled one", () => {
    expect(word(undefined)).toBeNull();
    expect(word(entry({ state: "cancelled" }))).toBeNull();
  });

  it("shows a percentage for the row in flight, from the progress when there is some", () => {
    const e = entry({ state: "uploading", bytesSent: GB / 4 });
    expect(word(e)).toMatchObject({
      word: "Uploading",
      percent: 25,
      tone: "text-text-2",
      icon: "cloud-upload",
    });
    expect(word(e, { bytesSent: GB / 2, sourceBytes: GB })?.percent).toBe(50);
    expect(word(entry({ state: "completing", bytesSent: GB }))?.percent).toBe(100);
  });

  it("lets the wait decide before the state", () => {
    const backoff: UploadWait = { kind: "backoff", until: 1 };
    expect(word(entry({ state: "uploading", waiting: backoff }))).toMatchObject({
      word: "Retrying",
      tone: "text-muted",
    });
    expect(word(entry({ state: "preparing", waiting: backoff }))?.word).toBe("Retrying");
    expect(
      word(entry({ state: "uploading", waiting: { kind: "behind", recordingId: 2 } }))?.word,
    ).toBe("Queued");
    expect(word(entry({ state: "uploading", waiting: { kind: "pausedByUser" } }))?.word).toBe(
      "Paused",
    );
    expect(word(entry({ state: "paused", waiting: { kind: "game" } }))?.word).toBe("Paused");
    // A metered pause was not made by the person: its title says what ends it.
    for (const state of ["queued", "uploading", "paused"] as const) {
      const metered = word(entry({ state, waiting: { kind: "metered" } }));
      expect(metered).toMatchObject({ kind: "paused", word: "Paused", icon: "pause" });
      expect(metered?.title).toContain("metered connection");
      expect(metered?.title).not.toContain("when you resume");
    }
    expect(word(entry({ state: "queued", waiting: { kind: "notSettled" } }))?.word).toBe("Queued");
    expect(word(entry({ state: "preparing" }))?.word).toBe("Queued");
  });

  it("says a failure with its short reason, in loss or warn", () => {
    expect(
      word(entry({ state: "failed", lastError: "gave up after 10 failed attempts: x" })),
    ).toMatchObject({ word: "Upload failed", sub: "Gave up after 10 tries", tone: "text-loss" });
    expect(word(entry({ state: "over_quota", sourceBytes: MB }))).toMatchObject({
      word: "Upload failed",
      sub: "Storage full",
      tone: "text-warn",
    });
  });

  it("says done with no date, in text-2, and never in the accent", () => {
    const done = word(entry({ state: "done" }));
    expect(done).toMatchObject({ word: "In the cloud", tone: "text-text-2", sub: null });
    for (const state of ["queued", "uploading", "paused", "failed", "done"] as const) {
      expect(word(entry({ state }))?.tone).not.toMatch(/accent/);
    }
  });
});

describe("visibility", () => {
  it("has a word and a sentence for each value", () => {
    expect(visibilityWords("private")).toEqual({
      word: "Private",
      plain: "Only you can open it.",
    });
    expect(visibilityWords("unlisted").word).toBe("Unlisted");
    expect(visibilityWords("shared").word).toBe("Shared");
    expect(visibilityWords("public").plain).toBe("Anyone can open it.");
    expect(visibilityWords("unknown").word).toBe("Visibility unknown");
  });

  it("puts the word under a done row's badge and the sentence in its title", () => {
    const b = badgeFor(entry({ state: "done", visibility: "unlisted" }), null, plan);
    expect(b).toMatchObject({ word: "In the cloud", sub: "Unlisted" });
    expect(b?.title).toContain("Anyone with the link can open it.");
    expect(b?.title).toContain("last sync");
  });

  it("has no sub for a done row no sync has read, nor for a row that is not done", () => {
    expect(badgeFor(entry({ state: "done" }), null, plan)?.sub).toBeNull();
    expect(badgeFor(entry({ state: "queued" }), null, plan)?.sub).toBeNull();
  });
});

describe("the figures", () => {
  it("clamps a percentage and survives an empty file", () => {
    expect(percent(5, 0)).toBe(0);
    expect(percent(200, 100)).toBe(100);
    expect(percent(-1, 100)).toBe(0);
    expect(percent(1, 3)).toBe(33);
  });

  it("words a rate and the time left, and says nothing for what is not known", () => {
    expect(rateText(4.3 * MB)).toBe("4.3 MB/s");
    expect(rateText(null)).toBeNull();
    expect(rateText(0)).toBeNull();
    expect(remainingText(240)).toBe("about 4 min left");
    expect(remainingText(59)).toBe("under a minute left");
    expect(remainingText(0)).toBe("under a minute left");
    expect(remainingText(3900)).toBe("about 1 h 5 min left");
    expect(remainingText(7200)).toBe("about 2 h left");
    expect(remainingText(null)).toBeNull();
  });

  it("builds the progress line and leaves out each part that is null", () => {
    const base = { bytesSent: 893 * MB, sourceBytes: Math.round(1.9 * GB) };
    expect(progressLine({ ...base, bytesPerSecond: 4.3 * MB, secondsRemaining: 240 })).toBe(
      "893 MB of 1.9 GB · 4.3 MB/s · about 4 min left",
    );
    expect(progressLine({ ...base, bytesPerSecond: null, secondsRemaining: 240 })).toBe(
      "893 MB of 1.9 GB · about 4 min left",
    );
    expect(progressLine({ ...base, bytesPerSecond: null, secondsRemaining: null })).toBe(
      "893 MB of 1.9 GB",
    );
  });
});

describe("usageParts", () => {
  it("splits the quota into used, held and free, and says so", () => {
    const u = usageParts(plan, {
      used_bytes: Math.round(1.2 * GB),
      reserved_bytes: Math.round(1.9 * GB),
      vod_count: 4,
    });
    expect(u.usedPct).toBeCloseTo(24);
    expect(u.heldPct).toBeCloseTo(38);
    expect(u.freePct).toBeCloseTo(38);
    expect(u.full).toBe(false);
    expect(u.line).toBe(
      "1.2 GB used · 1.9 GB held for the upload in progress · 1.9 GB free of 5.0 GB",
    );
  });

  it("leaves the held part out when nothing is held", () => {
    expect(usageParts(plan, { used_bytes: GB, reserved_bytes: 0, vod_count: 1 }).line).toBe(
      "1.0 GB used · 4.0 GB free of 5.0 GB",
    );
  });

  it("is full when used and held take the whole quota, and never past it", () => {
    const u = usageParts(plan, { used_bytes: 4 * GB, reserved_bytes: 2 * GB, vod_count: 1 });
    expect(u.full).toBe(true);
    expect(u.usedPct + u.heldPct).toBeLessThanOrEqual(100);
    expect(u.freePct).toBeCloseTo(0);
  });

  it("copes with a quota of nothing", () => {
    const u = usageParts(
      { ...plan, quota_bytes: 0 },
      { used_bytes: 0, reserved_bytes: 0, vod_count: 0 },
    );
    expect(u).toMatchObject({ usedPct: 0, heldPct: 0, full: false });
  });
});

describe("unlimited storage", () => {
  const used = Math.round(4.7 * GB);
  const some = { used_bytes: used, reserved_bytes: 0, vod_count: 3 };
  const held = { ...some, reserved_bytes: Math.round(1.9 * GB) };

  it("reads 2^50 and above as no limit", () => {
    for (const q of [2 ** 53, 2 ** 53 - 1, 2 ** 50])
      expect(isUnlimited({ quota_bytes: q })).toBe(true);
    for (const q of [2 ** 50 - 1, 5e9]) expect(isUnlimited({ quota_bytes: q })).toBe(false);
  });

  it.each([2 ** 53, 2 ** 53 - 1])("says no limit and draws no track for %d", (q) => {
    const p = { ...plan, quota_bytes: q };
    const a = usageParts(p, some);
    expect(a).toMatchObject({ unlimited: true, full: false, usedPct: 0, heldPct: 0 });
    expect(a.line).toBe("4.7 GB used · no limit");
    const b = usageParts(p, held);
    expect(b).toMatchObject({ unlimited: true, full: false, usedPct: 0, heldPct: 0 });
    expect(b.line).toBe("4.7 GB used · 1.9 GB held for the upload in progress · no limit");
  });

  it("words the Storage row", () => {
    expect(storageWords(plan, { ...some, used_bytes: GB })).toBe("1.0 GB of 5.0 GB used");
    expect(storageWords({ ...plan, quota_bytes: 2 ** 53 }, some)).toBe("4.7 GB used · no limit");
  });

  it("leaves a finite quota as it was", () => {
    expect(usageParts(plan, some).unlimited).toBe(false);
  });
});

describe("planName", () => {
  it("capitalises the id", () => {
    expect(planName(plan)).toBe("Free");
  });
});
