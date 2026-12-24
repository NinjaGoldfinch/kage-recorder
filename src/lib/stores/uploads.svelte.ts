/**
 * The upload queue and the cloud account, as the window holds them.
 *
 * The daemon owns both; this is a cache of what it last said, kept current by
 * the four `cloud` events and re-read when they cannot carry the answer. It
 * reads three commands, `upload_list`, `cloud_status` and `cloud_link_status`,
 * and nothing here ever holds a device token or a device code: the daemon
 * mints, checks and stores the token itself.
 *
 * ## Before the first answer, and when the daemon is gone
 *
 * `entries` and `status` are null until the first answer, and the views say
 * so. When the daemon goes away the last answer stays on screen, as the
 * library's rows do, and the views disable their actions while the daemon's
 * health is known and is not `connected`.
 */

import { call, client } from "../../bridge";
import type { Progress } from "../cloud/words";
import type { CloudPolicy, CloudStatus, Event, LinkState, UploadEntry } from "../contract/types";
import { IN_TAURI } from "../transport/invoke";
import { subscribe } from "../transport/pipe";
import { daemon } from "./daemon.svelte";
import { toast } from "./toast.svelte";

let entries = $state<UploadEntry[] | null>(null);
let status = $state<CloudStatus | null>(null);
let progress = $state<Record<number, Progress>>({});
let listError = $state<string | null>(null);
let statusError = $state<string | null>(null);
/** The automatic upload policy as the daemon stores it. Null until read. */
let policy = $state<CloudPolicy | null>(null);
/** Where linking with a code stands, as the daemon last said. */
let link = $state<LinkState>({ kind: "idle" });
/** Why the daemon would not start or cancel a link, and why the page did not open. */
let linkError = $state<string | null>(null);
let openError = $state<string | null>(null);
let startingLink = $state(false);
/** Rows whose cloud copy the daemon has been told to delete and that are still shown. */
let deleting = $state<Record<number, true>>({});

const FINISHED_SHOWN = 5;

const queue = $derived(
  (entries ?? [])
    .filter((e) => e.state !== "done" && e.state !== "cancelled")
    .sort((a, b) => a.queuedAt - b.queuedAt),
);
// `UploadEntry` has no finished time, so the time it was queued stands in.
const finished = $derived(
  (entries ?? [])
    .filter((e) => e.state === "done")
    .sort((a, b) => b.queuedAt - a.queuedAt)
    .slice(0, FINISHED_SHOWN),
);
const byRecording = $derived(new Map((entries ?? []).map((e) => [e.recordingId, e])));
// The daemon reports the flag in `cloud_status` and `cloudAccountChanged`.
const pausedAll = $derived(status?.uploads_paused ?? false);

export const uploads = {
  /** Null before the first answer. */
  get entries() {
    return entries;
  },
  get status() {
    return status;
  },
  get policy() {
    return policy;
  },
  get progress() {
    return progress;
  },
  get listError() {
    return listError;
  },
  get statusError() {
    return statusError;
  },
  get link() {
    return link;
  },
  get linkError() {
    return linkError;
  },
  get openError() {
    return openError;
  },
  get startingLink() {
    return startingLink;
  },
  get deleting() {
    return deleting;
  },
  /** Every live or failed row, oldest first. */
  get queue() {
    return queue;
  },
  /** The newest few done rows. */
  get finished() {
    return finished;
  },
  get byRecording() {
    return byRecording;
  },
  get pausedAll() {
    return pausedAll;
  },
  get hasActive() {
    return queue.some((e) => e.state !== "failed" && e.state !== "over_quota");
  },
  /** The daemon is known to be away. An unknown health is not away. */
  get offline() {
    return daemon.health !== undefined && daemon.health.state !== "connected";
  },
};

function message(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

let reading = false;
let dirty = false;

/**
 * Reads the queue. A call made while one is out is folded into one more read
 * after it, so a burst of events asks the daemon once more, not once each.
 */
export async function refreshUploads(): Promise<void> {
  if (reading) {
    dirty = true;
    return;
  }
  reading = true;
  try {
    do {
      dirty = false;
      try {
        entries = await client.upload_list();
        listError = null;
        // A copy that is no longer listed as done has gone.
        for (const id of Object.keys(deleting)) {
          if (entries.find((e) => e.recordingId === Number(id))?.state !== "done") {
            delete deleting[Number(id)];
          }
        }
      } catch (err) {
        listError = message(err);
      }
    } while (dirty);
  } finally {
    reading = false;
  }
}

export async function refreshCloudStatus(): Promise<void> {
  try {
    status = await client.cloud_status();
    statusError = null;
  } catch (err) {
    statusError = message(err);
  }
}

/** Takes the daemon's word on the link attempt. */
function applyLink(next: LinkState) {
  const linked = next.kind === "linked" && link.kind !== "linked";
  link = next;
  if (next.kind !== "waiting") openError = null;
  if (linked) void refreshCloudStatus();
}

export async function refreshLink(): Promise<void> {
  try {
    applyLink(await client.cloud_link_status());
  } catch {
    // What is shown stays; the next event or reconnect reads again.
  }
}

export async function refreshCloudPolicy(): Promise<void> {
  try {
    policy = await client.cloud_get_policy();
  } catch {
    // The card stays disabled until a read succeeds.
  }
}

/**
 * Stores a new policy. The value shows at once; the daemon's answer replaces it,
 * and a refusal puts back what was stored, with the daemon's words.
 */
export async function setCloudPolicy(next: CloudPolicy): Promise<void> {
  const stored = policy;
  policy = next;
  try {
    policy = await client.cloud_set_policy(next);
  } catch (err) {
    policy = stored;
    toast(`Couldn't change automatic upload: ${message(err)}`, "error");
  }
}

/** On connect and on every reconnect. */
export function loadCloud() {
  deleting = {};
  void refreshUploads();
  void refreshCloudStatus();
  void refreshCloudPolicy();
  void refreshLink();
}

/** Applies one `cloud` event. Anything else is ignored. */
export function applyCloudEvent(event: Event) {
  switch (event.type) {
    case "uploadStateChanged": {
      const id = event.recordingId;
      if (event.state === null) {
        entries = entries?.filter((e) => e.recordingId !== id) ?? null;
        delete progress[id];
        delete deleting[id];
        return;
      }
      const state = event.state;
      entries =
        entries?.map((e) =>
          e.recordingId === id
            ? { ...e, state, bytesSent: event.bytesSent, sourceBytes: event.sourceBytes }
            : e,
        ) ?? null;
      if (state !== "uploading") delete progress[id];
      // The wait is not in the payload, and a new row needs every field.
      void refreshUploads();
      return;
    }
    case "uploadProgress":
      progress[event.recordingId] = {
        bytesSent: event.bytesSent,
        sourceBytes: event.sourceBytes,
        bytesPerSecond: event.bytesPerSecond,
        secondsRemaining: event.secondsRemaining,
      };
      entries =
        entries?.map((e) =>
          e.recordingId === event.recordingId
            ? { ...e, bytesSent: event.bytesSent, sourceBytes: event.sourceBytes }
            : e,
        ) ?? null;
      return;
    case "cloudAccountChanged":
      status = event.status;
      statusError = null;
      // `vodUrl` follows the stored link, which this event may have changed.
      void refreshUploads();
      return;
    case "cloudLinkChanged":
      applyLink(event.link);
      return;
    case "lagged":
      void refreshUploads();
      void refreshCloudStatus();
      void refreshLink();
      return;
  }
}

/** Outside Tauri there is no daemon to raise an event, and the mock pushes none. */
export function initUploads() {
  if (!IN_TAURI) return;
  subscribe({ onEvent: applyCloudEvent });
}

/**
 * Runs one command and re-reads the queue, because the mock pushes no events
 * and a missed one must not leave a button's effect unseen. A failure says
 * what failed.
 */
async function act(what: string, run: () => Promise<unknown>): Promise<boolean> {
  try {
    await run();
    return true;
  } catch (err) {
    toast(`Couldn't ${what}: ${message(err)}`, "error");
    return false;
  } finally {
    await refreshUploads();
  }
}

/**
 * Puts a VOD's address on the clipboard. Called straight from a click, so the
 * write is inside the user's gesture.
 */
export async function copyVodLink(url: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(url);
    toast("Link copied");
    return true;
  } catch (err) {
    toast(`Couldn't copy the link: ${message(err)}`, "error");
    return false;
  }
}

export const enqueueUpload = (recordingId: number) =>
  act("queue the upload", () => client.upload_enqueue(recordingId));
export const cancelUpload = (recordingId: number) =>
  act("cancel the upload", () => client.upload_cancel(recordingId));
export const retryUpload = (recordingId: number) =>
  act("retry the upload", () => client.upload_retry(recordingId));
/**
 * Pause all and Resume all also re-read `cloud_status`, which holds the flag:
 * the mock pushes no `cloudAccountChanged`, and the daemon has stored the flag
 * before it answers that read.
 */
async function actOnPause(what: string, run: () => Promise<unknown>): Promise<boolean> {
  const ok = await act(what, run);
  await refreshCloudStatus();
  return ok;
}

export const pauseAll = () => actOnPause("pause the uploads", () => client.upload_pause_all());
export const resumeAll = () => actOnPause("resume the uploads", () => client.upload_resume_all());

/** The daemon accepts it and the row stays done until the next sync drops it. */
export async function deleteCloudCopy(recordingId: number): Promise<void> {
  const ok = await act("delete the cloud copy", () => client.cloud_delete_vod(recordingId));
  if (ok) deleting[recordingId] = true;
}

export async function unlinkCloud(): Promise<void> {
  try {
    status = await client.cloud_unlink();
    statusError = null;
  } catch (err) {
    toast(`Couldn't unlink this PC: ${message(err)}`, "error");
  }
  await refreshUploads();
}

/** Opens the waiting code's page in the browser. The window process picks the address. */
export async function openLinkPage(): Promise<void> {
  openError = null;
  try {
    await call("open_link_page", {});
  } catch (err) {
    openError = message(err);
  }
}

/**
 * Asks for a code, and opens its page once: only here, for the press that
 * started the attempt. A window that finds a code already waiting opens nothing.
 */
export async function startLink(): Promise<void> {
  if (startingLink) return;
  startingLink = true;
  linkError = null;
  openError = null;
  try {
    const next = await client.cloud_link_start();
    applyLink(next);
    if (next.kind === "waiting" && next.address !== null) await openLinkPage();
  } catch (err) {
    linkError = message(err);
  } finally {
    startingLink = false;
  }
}

export async function cancelLink(): Promise<void> {
  linkError = null;
  try {
    applyLink(await client.cloud_link_cancel());
  } catch (err) {
    linkError = message(err);
  }
}
