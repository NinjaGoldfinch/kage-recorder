import type { CloudStatus, Event, UploadEntry, UploadState } from "./lib/contract/types";
import { CLOUD_LINKED, CLOUD_UNLINKED } from "./lib/transport/mock";
import type { SupervisorStatus } from "./types";

/**
 * One fixture for each thing the status bar's upload line can say: the queue
 * and the account the daemon would report, the progress it would push, and
 * the recorder's state. The screenshot states and the layout test both draw
 * from here.
 *
 * Beside `screenshot-states.ts`, not under `src/lib`: only tests import it.
 * Every id is a mock library row that has a champion.
 */

const GB = 1024 ** 3;
const MB = 1024 ** 2;
// A fixed time of day, as the mock's own retry time.
const RETRY_AT = Date.parse("2025-08-20T12:14:00Z");

function row(id: number, state: UploadState, over: Partial<UploadEntry> = {}): UploadEntry {
  return {
    recordingId: id,
    state,
    reason: "manual",
    queuedAt: 1_764_870_000_000 + id * 60_000,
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

export interface BarFixture {
  uploads: UploadEntry[];
  cloud: CloudStatus;
  /** An `uploadProgress` event applied after the queue is read. */
  progress?: Extract<Event, { type: "uploadProgress" }>;
  game?: SupervisorStatus;
}

const flight = (bytesSent: number, sourceBytes: number) =>
  ({
    type: "uploadProgress",
    recordingId: 14,
    bytesSent,
    sourceBytes,
    bytesPerSecond: 4.1 * MB,
    secondsRemaining: 240,
  }) as const;

const inFlight = () =>
  row(14, "uploading", { bytesSent: 893 * MB, sourceBytes: Math.round(1.9 * GB) });
const behind = (id: number, ahead: number) =>
  row(id, "queued", { waiting: { kind: "behind", recordingId: ahead } });

// Queued in the order they are listed, so the first is the oldest, as the
// mock's own queue is.
const inOrder = (fixture: BarFixture): BarFixture => ({
  ...fixture,
  uploads: fixture.uploads.map((u, i) => ({ ...u, queuedAt: 1_764_870_000_000 + i * 60_000 })),
});

const RAW: Record<string, BarFixture> = {
  done: {
    uploads: [row(7, "done", { bytesSent: 800 * MB }), row(6, "done", { bytesSent: 800 * MB })],
    cloud: CLOUD_LINKED,
  },
  uploading: {
    uploads: [inFlight(), behind(13, 14)],
    cloud: CLOUD_LINKED,
    progress: flight(893 * MB, Math.round(1.9 * GB)),
  },
  "paused-game": {
    uploads: [
      row(12, "paused", { bytesSent: 376 * MB, waiting: { kind: "game" } }),
      behind(13, 12),
    ],
    cloud: CLOUD_LINKED,
    game: { state: "Recording", last_finalized: null, recording_elapsed_s: 1471 },
  },
  retrying: {
    uploads: [
      row(11, "uploading", {
        bytesSent: 200 * MB,
        attempts: 3,
        nextAttemptAt: RETRY_AT,
        lastError: "the request timed out",
        waiting: { kind: "backoff", until: RETRY_AT },
      }),
      behind(13, 11),
      row(5, "queued", { waiting: { kind: "behind", recordingId: 11 } }),
    ],
    cloud: CLOUD_LINKED,
  },
  failed: {
    uploads: [
      row(4, "failed", {
        attempts: 10,
        lastError: "gave up after 10 failed attempts: the store answered 503",
      }),
      inFlight(),
    ],
    cloud: CLOUD_LINKED,
    progress: flight(893 * MB, Math.round(1.9 * GB)),
  },
  "storage-full": {
    uploads: [
      row(5, "over_quota", {
        sourceBytes: 240 * MB,
        lastError: "QUOTA_EXCEEDED: not enough storage",
      }),
      row(8, "over_quota", {
        sourceBytes: 300 * MB,
        lastError: "QUOTA_EXCEEDED: not enough storage",
      }),
    ],
    cloud: {
      ...CLOUD_LINKED,
      usage: { used_bytes: Math.round(4.9 * GB), reserved_bytes: 0, vod_count: 9 },
    },
  },
  "not-linked": {
    uploads: [
      row(5, "queued", { waiting: { kind: "unlinked" } }),
      row(8, "queued", { waiting: { kind: "unlinked" } }),
    ],
    cloud: CLOUD_UNLINKED,
  },
  "paused-user": {
    uploads: [
      row(13, "queued", { waiting: { kind: "pausedByUser" } }),
      row(5, "queued", { waiting: { kind: "pausedByUser" } }),
      row(8, "queued", { waiting: { kind: "pausedByUser" } }),
    ],
    cloud: { ...CLOUD_LINKED, uploads_paused: true },
  },
  "paused-metered": {
    uploads: [
      row(13, "queued", { waiting: { kind: "metered" } }),
      row(5, "queued", { waiting: { kind: "metered" } }),
    ],
    cloud: CLOUD_LINKED,
  },
  hidden: { uploads: [], cloud: CLOUD_UNLINKED },
};

export const BAR_FIXTURES: Record<string, BarFixture> = Object.fromEntries(
  Object.entries(RAW).map(([key, fixture]) => [key, inOrder(fixture)]),
);
