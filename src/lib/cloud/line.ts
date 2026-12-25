// The one line the status bar says about uploads, decided.
//
// Pure: no I/O, no clock read and no store. The rows, the account, the
// progress the daemon last pushed, the name of a recording and a time
// formatter are passed in, so every case is tested directly.
//
// **The first rule that matches wins**, and the order is the point:
//
//   not linked, failed, storage full, paused by the user, paused for a game,
//   uploading, retrying, waiting, done.
//
// A row's wait is read before its state, as `words.ts` does everywhere.

import { formatBytes } from "../../format";
import type { CloudStatus, UploadEntry } from "../contract/types";
import {
  badgeFor,
  failureWords,
  isLive,
  isUnlimited,
  type Progress,
  percent,
  rateText,
  remainingText,
  waitWords,
} from "./words";

export type LineKind =
  | "notLinked"
  | "failed"
  | "storageFull"
  | "pausedByUser"
  | "pausedMetered"
  | "pausedForGame"
  | "uploading"
  | "retrying"
  | "waiting"
  | "done";

export type LineIcon =
  | "cloud-check"
  | "cloud-upload"
  | "pause"
  | "rotate-cw"
  | "alert"
  | "cloud-off"
  | "clock";

/** What the button after the line does. The label is `ACTION_LABEL`. */
export type LineAction = "openUploads" | "manageCloud" | "linkCloud" | "resume";

export const ACTION_LABEL: Record<LineAction, string> = {
  openUploads: "Open Uploads",
  manageCloud: "Manage",
  linkCloud: "Link in Settings",
  resume: "Resume",
};

export interface UploadLine {
  kind: LineKind;
  icon: LineIcon;
  /** The lead's colour; the detail is always muted. */
  tone: "text-text" | "text-muted" | "text-loss" | "text-warn";
  lead: string;
  /** Only while a row is in flight. */
  percent: number | null;
  detail: string | null;
  /** The longer words, for a tooltip. */
  title: string | null;
  action: LineAction | null;
}

export interface LineInput {
  /** Null before `upload_list` has answered. */
  entries: readonly UploadEntry[] | null;
  /** Null before `cloud_status` has answered. */
  status: CloudStatus | null;
  progress: Readonly<Record<number, Progress>>;
  /** What a recording is called; the window's `recordingName` over the library. */
  name: (recordingId: number) => string;
  /** Formats the time of the next attempt. */
  clock: (millis: number) => string;
}

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

const byQueued = (a: UploadEntry, b: UploadEntry) => a.queuedAt - b.queuedAt;

function moreQueued(others: number): string | null {
  return others > 0 ? `${others} more queued` : null;
}

function join(parts: readonly (string | null)[]): string | null {
  const kept = parts.filter((p): p is string => p !== null && p !== "");
  return kept.length > 0 ? kept.join(" · ") : null;
}

const base = {
  percent: null,
  detail: null,
  title: null,
  action: null,
} satisfies Partial<UploadLine>;

/** The line, or null where the bar says nothing about uploads. */
export function uploadLine(input: LineInput): UploadLine | null {
  const { entries, status, progress, name, clock } = input;
  if (entries === null || status === null) return null;

  const rows = entries.filter((e) => e.state !== "cancelled").sort(byQueued);
  // Not linked and nothing ever queued: nothing to say. The window cannot tell
  // "never linked" from "unlinked", so rows are what tell them apart.
  if (!status.linked && rows.length === 0) return null;

  const live = rows.filter((e) => isLive(e.state));
  const plan = status.plan;

  // 1. Not linked: nothing can go until it is.
  if (!status.linked) {
    return {
      ...base,
      kind: "notLinked",
      icon: "cloud-off",
      tone: "text-text",
      lead: "This PC is not linked",
      detail: live.length > 0 ? `${plural(live.length, "upload waits", "uploads wait")}` : null,
      action: "linkCloud",
    };
  }

  // 2. Failed: a row that gave up, or one too large for the plan.
  const tooLarge = (e: UploadEntry) =>
    e.state === "over_quota" && plan !== null && e.sourceBytes > plan.max_vod_bytes;
  const failed = rows.filter((e) => e.state === "failed" || tooLarge(e));
  if (failed.length > 0) {
    // One that gave up is named before one that is only too large, so the
    // reason shown is the one the colour is for. The first of each in queue
    // order.
    const first = failed.find((e) => e.state === "failed") ?? failed[0];
    const why = failureWords(first, plan);
    return {
      ...base,
      kind: "failed",
      icon: "alert",
      tone: failed.some((e) => e.state === "failed") ? "text-loss" : "text-warn",
      lead: `${plural(failed.length, "upload", "uploads")} failed`,
      detail: `${name(first.recordingId)} · ${why.short}`,
      title: [why.plain, first.lastError].filter(Boolean).join(" "),
      action: "openUploads",
    };
  }

  // 3. Storage full: rows waiting for room that is not there.
  const full = rows.filter((e) => e.state === "over_quota");
  if (full.length > 0) {
    const used =
      status.usage && plan
        ? isUnlimited(plan)
          ? `${formatBytes(status.usage.used_bytes)} used`
          : `${formatBytes(status.usage.used_bytes)} of ${formatBytes(plan.quota_bytes)} used`
        : null;
    return {
      ...base,
      kind: "storageFull",
      icon: "alert",
      tone: "text-warn",
      lead: "Cloud storage full",
      detail: join([
        full.length === 1 ? "1 upload waits for space" : `${full.length} uploads wait for space`,
        used,
      ]),
      title: failureWords(full[0], plan).plain,
      action: "manageCloud",
    };
  }

  // 4. Paused by the user.
  if (status.uploads_paused) {
    return {
      ...base,
      kind: "pausedByUser",
      icon: "pause",
      tone: "text-text",
      lead: "Uploads paused",
      detail: live.length > 0 ? `${live.length} waiting` : null,
      action: "resume",
    };
  }

  // 4b. Paused on a metered connection.
  const meteredRows = live.filter((e) => e.waiting?.kind === "metered");
  if (meteredRows.length > 0) {
    return {
      ...base,
      kind: "pausedMetered",
      icon: "pause",
      tone: "text-text",
      lead: "Uploads paused on a metered connection",
      detail: `${live.length} waiting`,
      title: waitWords({ kind: "metered" }, meteredRows[0], { clock }),
      action: "manageCloud",
    };
  }

  const ctx = (e: UploadEntry) => ({
    clock,
    ahead: e.waiting?.kind === "behind" ? name(e.waiting.recordingId) : null,
  });
  const sentOf = (e: UploadEntry) => progress[e.recordingId]?.bytesSent ?? e.bytesSent;
  const totalOf = (e: UploadEntry) => progress[e.recordingId]?.sourceBytes ?? e.sourceBytes;

  // 5. Paused for a game.
  const gameRows = live.filter((e) => e.waiting?.kind === "game");
  if (gameRows.length > 0) {
    const furthest = gameRows.reduce((a, b) => (sentOf(b) > sentOf(a) ? b : a));
    const pct = percent(sentOf(furthest), totalOf(furthest));
    return {
      ...base,
      kind: "pausedForGame",
      icon: "pause",
      tone: "text-text",
      lead: "Uploads paused for the game",
      detail: pct > 0 ? `${name(furthest.recordingId)} at ${pct}%` : name(furthest.recordingId),
      title: waitWords({ kind: "game" }, furthest, ctx(furthest)),
    };
  }

  // 6. Uploading: the row in flight is the one with no wait.
  const inFlight = live.find(
    (e) => badgeFor(e, progress[e.recordingId], plan)?.kind === "uploading",
  );
  if (inFlight) {
    const p = progress[inFlight.recordingId];
    return {
      ...base,
      kind: "uploading",
      icon: "cloud-upload",
      tone: "text-text",
      lead: `Uploading ${name(inFlight.recordingId)}`,
      percent: percent(sentOf(inFlight), totalOf(inFlight)),
      detail: join([
        rateText(p?.bytesPerSecond ?? null),
        remainingText(p?.secondsRemaining ?? null),
        moreQueued(live.length - 1),
      ]),
    };
  }

  // 7. Retrying: a row backing off.
  const retrying = live.find((e) => e.waiting?.kind === "backoff");
  if (retrying?.waiting) {
    return {
      ...base,
      kind: "retrying",
      icon: "rotate-cw",
      tone: "text-text",
      lead: name(retrying.recordingId),
      detail: join([
        waitWords(retrying.waiting, retrying, ctx(retrying)).replace(/\.$/, ""),
        moreQueued(live.length - 1),
      ]),
    };
  }

  // 8. Waiting for something else: every other wait, and a row with none.
  if (live.length > 0) {
    const first = live[0];
    const why = first.waiting
      ? waitWords(first.waiting, first, ctx(first))
      : (badgeFor(first, progress[first.recordingId], plan)?.title ?? null);
    return {
      ...base,
      kind: "waiting",
      icon: "clock",
      tone: "text-text",
      lead: name(first.recordingId),
      detail: join([why, moreQueued(live.length - 1)]),
    };
  }

  // 9. Nothing to do.
  return {
    ...base,
    kind: "done",
    icon: "cloud-check",
    tone: "text-muted",
    lead: rows.some((e) => e.state === "done") ? "All uploads done" : "Nothing in the queue",
  };
}

/** The status bar's right zone, each part null where it is not to be said. */
export function storageParts(
  diskFreeBytes: number | null,
  status: CloudStatus | null,
): { disk: string | null; cloud: string | null } {
  const disk = diskFreeBytes === null ? null : `Disk ${formatBytes(diskFreeBytes)} free`;
  const cloud =
    status?.linked && status.plan && status.usage
      ? isUnlimited(status.plan)
        ? `Cloud ${formatBytes(status.usage.used_bytes)} · no limit`
        : `Cloud ${formatBytes(status.usage.used_bytes)} of ${formatBytes(status.plan.quota_bytes)}`
      : null;
  return { disk, cloud };
}
