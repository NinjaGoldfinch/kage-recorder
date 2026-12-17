// What the window says about an upload, in words and figures.
//
// Pure: no I/O and no clock read. A time formatter and the name of the
// recording ahead are passed in, so every sentence here is tested directly.
//
// **The wait comes before the state.** The daemon does not leave a row at
// `queued` while it waits: a failed attempt leaves the state alone, so a row
// backing off is `preparing`, `uploading` or `completing`, and a started row
// that is not the one in flight waits `behind` while its state is still
// `uploading`. The row in flight is the one with no wait.

import { formatBytes, vodTitle } from "../../format";
import type { RecordingRow } from "../../types";
import type {
  CloudPlan,
  CloudUsage,
  UploadEntry,
  UploadReason,
  UploadState,
  UploadWait,
  VodVisibility,
} from "../contract/types";
import { laneOpponent } from "../library/scoreboard";

/** What `uploadProgress` carries, kept for the row in flight. */
export interface Progress {
  bytesSent: number;
  sourceBytes: number;
  bytesPerSecond: number | null;
  secondsRemaining: number | null;
}

/** "02:14", in the machine's own time zone. */
export function formatHm(millis: number): string {
  return new Date(millis).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
}

export interface WaitContext {
  /** Formats the time of the next attempt. */
  clock: (millis: number) => string;
  /** The recording ahead of this one, when the library has it. */
  ahead?: string | null;
}

/** One plain sentence for why a row is not moving. */
export function waitWords(
  wait: UploadWait,
  entry: Pick<UploadEntry, "attempts">,
  ctx: WaitContext,
): string {
  switch (wait.kind) {
    case "clientTooOld":
      return "This version of Kage is too old for the server. Update Kage and it carries on.";
    case "unlinked":
      return "This PC is not linked. Link it in Settings → Cloud and it carries on.";
    case "pausedByUser":
      return "Paused. It carries on when you resume.";
    case "metered":
      return "Paused on a metered connection. It carries on when the connection is not metered, or choose to upload on metered connections in Settings → Cloud.";
    case "game":
      return "League is in champion select or a game. It goes after the end-of-game screen.";
    case "notSettled":
      return "The recording is still being trimmed. It goes once the trim is done.";
    case "noDiskSpace":
      return "There is too little free disk space to prepare it. It goes once there is room.";
    case "backoff":
      return `Attempt ${Math.max(entry.attempts, 1)} did not go through. Next try at ${ctx.clock(wait.until)}.`;
    case "behind":
      return ctx.ahead
        ? `One recording at a time. It goes after ${ctx.ahead}.`
        : "One recording at a time. It goes when the upload ahead of it is done.";
    case "readOnly":
      return "Your account is read-only just now: watching works, uploading does not. Retry now asks the server again.";
    case "addressChanged":
      return "The server address changed since this PC was linked. Unlink and link again to carry on.";
  }
}

/** Why a row was queued; nothing to add for one the person asked for. */
export function queuedWhy(reason: UploadReason): string | null {
  return reason === "auto" ? "queued automatically" : null;
}

export type Tone = "text-text-2" | "text-muted" | "text-loss" | "text-warn";

export interface Failure {
  plain: string;
  short: string;
  tone: "text-loss" | "text-warn";
}

// The daemon's own prefix for a row it stopped retrying (`failure_reason` in
// cloud/queue/mod.rs): "gave up after N failed attempts: <the last error>".
// Anything that does not match gets the general sentence.
const GAVE_UP = /^gave up after (\d+) failed attempts/i;

/** The plain words for a failed or over-quota row. `lastError` is shown beside them, as text. */
export function failureWords(
  entry: Pick<UploadEntry, "state" | "sourceBytes" | "lastError">,
  plan: CloudPlan | null,
): Failure {
  if (entry.state === "over_quota") {
    if (plan && entry.sourceBytes > plan.max_vod_bytes) {
      return {
        plain: `This recording is larger than your plan allows (${formatBytes(plan.max_vod_bytes)}).`,
        short: "Too large for your plan",
        tone: "text-warn",
      };
    }
    return {
      plain: "There is not enough room left in your cloud storage for this recording.",
      short: "Storage full",
      tone: "text-warn",
    };
  }
  const gave = GAVE_UP.exec(entry.lastError ?? "");
  if (gave) {
    return {
      plain: `Kage gave up after ${gave[1]} tries.`,
      short: `Gave up after ${gave[1]} tries`,
      tone: "text-loss",
    };
  }
  return {
    plain: "The upload was refused, so Kage stopped trying.",
    short: "Refused",
    tone: "text-loss",
  };
}

/**
 * Who can open a VOD: the word, and a sentence for a tooltip or a row. The
 * recorder holds what the last sync read, so it can be out of date.
 */
export function visibilityWords(visibility: VodVisibility): { word: string; plain: string } {
  switch (visibility) {
    case "private":
      return { word: "Private", plain: "Only you can open it." };
    case "unlisted":
      return { word: "Unlisted", plain: "Anyone with the link can open it." };
    case "shared":
      return { word: "Shared", plain: "You and the people you shared it with can open it." };
    case "public":
      return { word: "Public", plain: "Anyone can open it." };
    case "unknown":
      return {
        word: "Visibility unknown",
        plain: "This version of Kage does not know this visibility. Update Kage to see it here.",
      };
  }
}

export type BadgeIcon = "cloud-upload" | "clock" | "pause" | "rotate-cw" | "alert" | "cloud-check";

export interface Badge {
  kind: "uploading" | "queued" | "paused" | "retrying" | "failed" | "done";
  word: string;
  icon: BadgeIcon;
  tone: Tone;
  /** Only for a row in flight. */
  percent: number | null;
  /** A short reason under the word, for a failure. */
  sub: string | null;
  /** The longer words, for a tooltip. */
  title: string;
}

/** Share sent, as a whole number from 0 to 100. */
export function percent(bytesSent: number, sourceBytes: number): number {
  if (!(sourceBytes > 0)) return 0;
  return Math.max(0, Math.min(100, Math.floor((bytesSent / sourceBytes) * 100)));
}

const LIVE: UploadState[] = ["queued", "preparing", "uploading", "paused", "completing"];

/** Whether a row is still going somewhere: it has a Cancel. */
export function isLive(state: UploadState): boolean {
  return LIVE.includes(state);
}

/**
 * The one word a row carries, or null for no row or a cancelled one.
 * The wait decides before the state does.
 */
export function badgeFor(
  entry: UploadEntry | undefined | null,
  progress: Pick<Progress, "bytesSent" | "sourceBytes"> | null | undefined,
  plan: CloudPlan | null,
): Badge | null {
  if (!entry || entry.state === "cancelled") return null;
  const base = { percent: null, sub: null };
  if (entry.state === "done") {
    const v = entry.visibility ? visibilityWords(entry.visibility) : null;
    return {
      ...base,
      kind: "done",
      word: "In the cloud",
      icon: "cloud-check",
      tone: "text-text-2",
      sub: v?.word ?? null,
      title: v
        ? `This recording is in your cloud storage. ${v.word}: ${v.plain} As of the last sync.`
        : "This recording is in your cloud storage.",
    };
  }
  if (entry.state === "failed" || entry.state === "over_quota") {
    const f = failureWords(entry, plan);
    return {
      ...base,
      kind: "failed",
      word: "Upload failed",
      icon: "alert",
      tone: f.tone,
      sub: f.short,
      title: f.plain,
    };
  }
  const kind = entry.waiting?.kind;
  if (kind === "backoff") {
    return {
      ...base,
      kind: "retrying",
      word: "Retrying",
      icon: "rotate-cw",
      tone: "text-muted",
      title: "The last attempt did not go through. Kage tries again by itself.",
    };
  }
  if (entry.waiting?.kind === "metered") {
    return {
      ...base,
      kind: "paused",
      word: "Paused",
      icon: "pause",
      tone: "text-muted",
      title: waitWords(entry.waiting, entry, { clock: () => "" }),
    };
  }
  if (kind === "pausedByUser" || entry.state === "paused") {
    return {
      ...base,
      kind: "paused",
      word: "Paused",
      icon: "pause",
      tone: "text-muted",
      title: "Paused. It carries on when you resume.",
    };
  }
  if ((entry.state === "uploading" || entry.state === "completing") && !entry.waiting) {
    const p = progress ?? entry;
    const pct = percent(p.bytesSent, p.sourceBytes);
    return {
      ...base,
      kind: "uploading",
      word: "Uploading",
      icon: "cloud-upload",
      tone: "text-text-2",
      percent: pct,
      title: `Uploading, ${pct}% sent.`,
    };
  }
  return {
    ...base,
    kind: "queued",
    word: "Queued",
    icon: "clock",
    tone: "text-muted",
    title: "Waiting its turn. One recording goes at a time.",
  };
}

/** "4.3 MB/s", the same MB as `formatBytes`; null when the daemon has no rate yet. */
export function rateText(bytesPerSecond: number | null): string | null {
  if (bytesPerSecond === null || !(bytesPerSecond > 0)) return null;
  return `${(bytesPerSecond / 1024 ** 2).toFixed(1)} MB/s`;
}

/** "about 4 min left"; null when the daemon has no estimate yet. */
export function remainingText(seconds: number | null): string | null {
  if (seconds === null || !(seconds >= 0)) return null;
  if (seconds < 60) return "under a minute left";
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `about ${minutes} min left`;
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  return m === 0 ? `about ${h} h left` : `about ${h} h ${m} min left`;
}

/** "893 MB of 1.9 GB · 4.3 MB/s · about 4 min left", leaving out a part that is not known. */
export function progressLine(p: Progress): string {
  return [
    `${formatBytes(p.bytesSent)} of ${formatBytes(p.sourceBytes)}`,
    rateText(p.bytesPerSecond),
    remainingText(p.secondsRemaining),
  ]
    .filter((part): part is string => part !== null)
    .join(" · ");
}

/**
 * The server sends a very large `quotaBytes` (about 2^53) for a plan with no
 * limit, not a marker. 2^50 (1 PiB) is far above any real plan and below
 * either 2^53 or 2^53 - 1, so both read as no limit.
 */
export const UNLIMITED_QUOTA_BYTES = 2 ** 50;

/** The plan has no storage limit. */
export function isUnlimited(plan: Pick<CloudPlan, "quota_bytes">): boolean {
  return plan.quota_bytes >= UNLIMITED_QUOTA_BYTES;
}

/** The Storage row: "1.0 GB of 5.0 GB used", or "4.4 GB used · no limit". */
export function storageWords(plan: CloudPlan, usage: CloudUsage): string {
  return isUnlimited(plan)
    ? `${formatBytes(usage.used_bytes)} used · no limit`
    : `${formatBytes(usage.used_bytes)} of ${formatBytes(plan.quota_bytes)} used`;
}

export interface UsageParts {
  usedPct: number;
  heldPct: number;
  freePct: number;
  /** Used and held between them take the whole quota. */
  full: boolean;
  /** The plan has no limit: there is no track to draw. */
  unlimited: boolean;
  line: string;
}

const share = (part: number, whole: number) =>
  whole > 0 ? Math.max(0, Math.min(100, (part / whole) * 100)) : 0;

export function usageParts(plan: CloudPlan, usage: CloudUsage): UsageParts {
  const quota = plan.quota_bytes;
  if (isUnlimited(plan)) {
    const open = [`${formatBytes(usage.used_bytes)} used`];
    if (usage.reserved_bytes > 0) {
      open.push(`${formatBytes(usage.reserved_bytes)} held for the upload in progress`);
    }
    open.push("no limit");
    return {
      usedPct: 0,
      heldPct: 0,
      freePct: 100,
      full: false,
      unlimited: true,
      line: open.join(" · "),
    };
  }
  const usedPct = share(usage.used_bytes, quota);
  const heldPct = Math.min(share(usage.reserved_bytes, quota), 100 - usedPct);
  const taken = usage.used_bytes + usage.reserved_bytes;
  const free = Math.max(0, quota - taken);
  const parts = [`${formatBytes(usage.used_bytes)} used`];
  if (usage.reserved_bytes > 0) {
    parts.push(`${formatBytes(usage.reserved_bytes)} held for the upload in progress`);
  }
  parts.push(`${formatBytes(free)} free of ${formatBytes(quota)}`);
  return {
    usedPct,
    heldPct,
    freePct: 100 - usedPct - heldPct,
    full: quota > 0 && taken >= quota,
    unlimited: false,
    line: parts.join(" · "),
  };
}

/** The plan's id with its first letter in capitals: "free" is "Free". */
export function planName(plan: CloudPlan): string {
  return plan.id.charAt(0).toUpperCase() + plan.id.slice(1);
}

/**
 * What an upload row calls its recording: "Ahri vs Sylas", the champion alone
 * when the lane opponent is not known, or the recording's own title when it
 * has no champion.
 */
export function recordingName(row: RecordingRow | undefined): string {
  if (!row) return "A recording no longer in the library";
  if (row.champion === null) return vodTitle(row);
  const opponent = laneOpponent(row)?.champion;
  return opponent ? `${row.champion} vs ${opponent}` : row.champion;
}
