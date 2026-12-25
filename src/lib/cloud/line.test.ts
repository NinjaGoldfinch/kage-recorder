import { describe, expect, it } from "vitest";
import type {
  CloudPlan,
  CloudStatus,
  UploadEntry,
  UploadState,
  UploadWait,
} from "../contract/types";
import { type LineInput, storageParts, uploadLine } from "./line";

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

const linked: CloudStatus = {
  linked: true,
  api_base: "https://api.example",
  display_name: "Ada",
  plan,
  usage: { used_bytes: Math.round(1.2 * GB), reserved_bytes: 0, vod_count: 3 },
  error: null,
  uploads_paused: false,
};

function row(id: number, state: UploadState, over: Partial<UploadEntry> = {}): UploadEntry {
  return {
    recordingId: id,
    state,
    reason: "manual",
    queuedAt: 1000 + id,
    sourceBytes: 800 * MB,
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

const wait = (
  waiting: UploadWait,
  state: UploadState = "queued",
  over: Partial<UploadEntry> = {},
) => ({ state, waiting, ...over }) satisfies Partial<UploadEntry>;

const NAMES: Record<number, string> = {
  1: "Ahri vs Sylas",
  2: "Viktor vs Azir",
  3: "Taliyah vs Kha'Zix",
};

function line(
  entries: UploadEntry[] | null,
  status: Partial<CloudStatus> | null = {},
  extra: Partial<LineInput> = {},
) {
  return uploadLine({
    entries,
    status: status === null ? null : { ...linked, ...status },
    progress: {},
    name: (id) => NAMES[id] ?? `Recording ${id}`,
    clock: () => "02:14",
    ...extra,
  });
}

const inFlight = (id: number) => row(id, "uploading", { bytesSent: 400 * MB });

describe("uploadLine, one case per state", () => {
  it("not linked", () => {
    const l = line(
      [
        row(1, "queued", { waiting: { kind: "unlinked" } }),
        row(2, "queued", { waiting: { kind: "unlinked" } }),
      ],
      {
        linked: false,
        plan: null,
        usage: null,
      },
    );
    expect(l).toMatchObject({
      kind: "notLinked",
      lead: "This PC is not linked",
      detail: "2 uploads wait",
      action: "linkCloud",
    });
  });

  it("failed, in the loss colour with the short reason and a link to Uploads", () => {
    const l = line([
      row(3, "failed", { lastError: "gave up after 6 failed attempts: not a finished recording" }),
    ]);
    expect(l).toMatchObject({
      kind: "failed",
      tone: "text-loss",
      lead: "1 upload failed",
      detail: "Taliyah vs Kha'Zix · Gave up after 6 tries",
      action: "openUploads",
    });
    expect(l?.title).toContain("Kage gave up after 6 tries.");
    expect(l?.title).toContain("not a finished recording");
  });

  it("storage full", () => {
    const l = line([row(1, "over_quota"), row(2, "over_quota")], {
      usage: { used_bytes: 4.9 * GB, reserved_bytes: 0, vod_count: 9 },
    });
    expect(l).toMatchObject({
      kind: "storageFull",
      tone: "text-warn",
      lead: "Cloud storage full",
      detail: "2 uploads wait for space · 4.9 GB of 5.0 GB used",
      action: "manageCloud",
    });
  });

  it("paused by the user", () => {
    expect(
      line([row(1, "queued"), row(2, "queued"), row(3, "queued")], { uploads_paused: true }),
    ).toMatchObject({
      kind: "pausedByUser",
      lead: "Uploads paused",
      detail: "3 waiting",
      action: "resume",
    });
  });

  it("paused on a metered connection, after a pause by the user", () => {
    const rows = [
      row(1, "queued", wait({ kind: "metered" })),
      row(2, "queued", wait({ kind: "metered" })),
    ];
    expect(line(rows)).toMatchObject({
      kind: "pausedMetered",
      icon: "pause",
      lead: "Uploads paused on a metered connection",
      detail: "2 waiting",
      action: "manageCloud",
    });
    expect(line(rows)?.title).toContain("Settings → Cloud");
    expect(line(rows, { uploads_paused: true })?.kind).toBe("pausedByUser");
  });

  it("paused for a game, naming the row that has sent the most", () => {
    const l = line([
      row(1, "uploading", { ...wait({ kind: "game" }, "uploading"), bytesSent: 376 * MB }),
      row(2, "queued", wait({ kind: "behind", recordingId: 1 })),
    ]);
    expect(l).toMatchObject({
      kind: "pausedForGame",
      lead: "Uploads paused for the game",
      detail: "Ahri vs Sylas at 47%",
      action: null,
    });
    expect(l?.title).toContain("end-of-game screen");
  });

  it("uploading, with the rate, the time left and the rows behind", () => {
    const l = line(
      [inFlight(1), row(2, "queued", wait({ kind: "behind", recordingId: 1 }))],
      {},
      {
        progress: {
          1: {
            bytesSent: 376 * MB,
            sourceBytes: 800 * MB,
            bytesPerSecond: 4.1 * MB,
            secondsRemaining: 240,
          },
        },
      },
    );
    expect(l).toMatchObject({
      kind: "uploading",
      lead: "Uploading Ahri vs Sylas",
      percent: 47,
      detail: "4.1 MB/s · about 4 min left · 1 more queued",
    });
  });

  it("retrying", () => {
    const l = line([
      row(2, "uploading", { ...wait({ kind: "backoff", until: 1 }, "uploading"), attempts: 3 }),
      row(1, "queued", wait({ kind: "behind", recordingId: 2 })),
      row(3, "queued", wait({ kind: "behind", recordingId: 2 })),
    ]);
    expect(l).toMatchObject({
      kind: "retrying",
      lead: "Viktor vs Azir",
      detail: "Attempt 3 did not go through. Next try at 02:14 · 2 more queued",
    });
  });

  it("waiting, for a wait the draft has no layout for", () => {
    expect(line([row(1, "queued", wait({ kind: "noDiskSpace" }))])).toMatchObject({
      kind: "waiting",
      lead: "Ahri vs Sylas",
      detail: "There is too little free disk space to prepare it. It goes once there is room.",
    });
  });

  it("done", () => {
    expect(line([row(1, "done"), row(2, "done")])).toMatchObject({
      kind: "done",
      lead: "All uploads done",
      detail: null,
      action: null,
    });
  });

  it("done with nothing ever finished", () => {
    expect(line([])?.lead).toBe("Nothing in the queue");
  });
});

describe("uploadLine, the order they win in", () => {
  const unlinked = { linked: false, plan: null, usage: null };
  const failedRow = row(3, "failed");
  const fullRow = row(1, "over_quota");
  const gameRow = row(1, "uploading", wait({ kind: "game" }, "uploading"));
  const flightRow = inFlight(1);
  const retryRow = row(2, "uploading", wait({ kind: "backoff", until: 1 }, "uploading"));
  const otherRow = row(2, "queued", wait({ kind: "notSettled" }));
  const doneRow = row(4, "done");

  it("not linked over failed", () => {
    expect(line([failedRow], unlinked)?.kind).toBe("notLinked");
  });
  it("failed over storage full", () => {
    expect(line([failedRow, fullRow])?.kind).toBe("failed");
  });
  it("storage full over paused by the user", () => {
    expect(line([fullRow], { uploads_paused: true })?.kind).toBe("storageFull");
  });
  it("paused by the user over paused for a game", () => {
    expect(line([gameRow], { uploads_paused: true })?.kind).toBe("pausedByUser");
  });
  it("paused for a game over uploading", () => {
    expect(line([gameRow, row(2, "uploading", { bytesSent: 1 })])?.kind).toBe("pausedForGame");
  });
  it("uploading over retrying", () => {
    expect(line([flightRow, retryRow])?.kind).toBe("uploading");
  });
  it("retrying over waiting", () => {
    expect(line([retryRow, otherRow])?.kind).toBe("retrying");
  });
  it("waiting over done", () => {
    expect(line([otherRow, doneRow])?.kind).toBe("waiting");
  });
});

describe("uploadLine, the edges", () => {
  it("says nothing before both answers", () => {
    expect(line(null)).toBeNull();
    expect(line([], null)).toBeNull();
  });

  it("says nothing when not linked and nothing is queued, but speaks when rows exist", () => {
    const unlinked = { linked: false, plan: null, usage: null };
    expect(line([], unlinked)).toBeNull();
    expect(line([row(1, "cancelled")], unlinked)).toBeNull();
    expect(line([row(1, "done")], unlinked)?.kind).toBe("notLinked");
  });

  it("leaves the count out of not linked when nothing waits", () => {
    expect(line([row(1, "done")], { linked: false, plan: null, usage: null })?.detail).toBeNull();
  });

  it("ignores a cancelled row", () => {
    expect(line([row(3, "cancelled"), row(1, "done")])?.kind).toBe("done");
    expect(line([row(3, "failed"), row(1, "cancelled")])?.lead).toBe("1 upload failed");
  });

  it("pluralises the failures", () => {
    expect(line([row(1, "failed"), row(2, "failed")])?.lead).toBe("2 uploads failed");
  });

  it("is warn, not loss, when every failure is a recording too large for the plan", () => {
    const big = row(1, "over_quota", { sourceBytes: 3 * GB });
    const l = line([big]);
    expect(l).toMatchObject({
      kind: "failed",
      tone: "text-warn",
      detail: "Ahri vs Sylas · Too large for your plan",
    });
    const gaveUp = row(2, "failed", { lastError: "gave up after 6 failed attempts: nope" });
    const both = line([big, gaveUp]);
    expect(both).toMatchObject({
      lead: "2 uploads failed",
      tone: "text-loss",
      detail: "Viktor vs Azir · Gave up after 6 tries",
    });
    expect(both?.title).toContain("gave up after 6 failed attempts");
    // Every row too large: the first queued is named.
    expect(line([big, row(2, "over_quota", { sourceBytes: 3 * GB })])?.detail).toBe(
      "Ahri vs Sylas · Too large for your plan",
    );
  });

  it("leaves 'used of quota' out of storage full when the server was not reached", () => {
    const l = line([row(1, "over_quota")], { plan: null, usage: null });
    expect(l).toMatchObject({ kind: "storageFull", detail: "1 upload waits for space" });
    expect(l?.detail).not.toContain("used");
  });

  it("leaves out the parts of uploading that are not known", () => {
    expect(line([flightRow()])).toMatchObject({ kind: "uploading", detail: null });
    const l = line(
      [flightRow()],
      {},
      {
        progress: {
          1: { bytesSent: 1, sourceBytes: 2, bytesPerSecond: null, secondsRemaining: 30 },
        },
      },
    );
    expect(l?.detail).toBe("under a minute left");
  });

  it("leaves the paused-for-a-game percent out when nothing was sent", () => {
    const l = line([row(1, "queued", wait({ kind: "game" }))]);
    expect(l?.detail).toBe("Ahri vs Sylas");
  });

  it("names the recording ahead in a waiting row", () => {
    const l = line([row(1, "queued", wait({ kind: "behind", recordingId: 2 }))]);
    expect(l?.kind).toBe("waiting");
    expect(l?.detail).toBe("One recording at a time. It goes after Viktor vs Azir.");
  });
});

function flightRow() {
  return row(1, "uploading", { bytesSent: 0 });
}

describe("no limit", () => {
  const owner: CloudStatus = {
    ...linked,
    plan: { ...plan, quota_bytes: 2 ** 53 },
    usage: { used_bytes: Math.round(4.7 * GB), reserved_bytes: 0, vod_count: 3 },
  };
  it("says no limit in the status bar", () => {
    expect(storageParts(1 * GB, owner).cloud).toBe("Cloud 4.7 GB · no limit");
  });
  it("leaves the quota out of the storage-full detail", () => {
    const l = line([row(1, "over_quota")], { plan: owner.plan, usage: owner.usage });
    expect(l?.detail).toBe("1 upload waits for space · 4.7 GB used");
  });
});

describe("storageParts", () => {
  it("says the disk and, while linked with a plan and usage, the cloud", () => {
    expect(storageParts(199.3 * GB, linked)).toEqual({
      disk: "Disk 199.3 GB free",
      cloud: "Cloud 1.2 GB of 5.0 GB",
    });
  });
  it("leaves the cloud out when unlinked, or when the server was not reached", () => {
    expect(storageParts(1 * GB, { ...linked, linked: false }).cloud).toBeNull();
    expect(storageParts(1 * GB, { ...linked, plan: null }).cloud).toBeNull();
    expect(storageParts(1 * GB, { ...linked, usage: null }).cloud).toBeNull();
    expect(storageParts(1 * GB, null).cloud).toBeNull();
  });
  it("leaves the disk out until it is known", () => {
    expect(storageParts(null, linked).disk).toBeNull();
  });
});
