import { beforeEach, describe, expect, it, vi } from "vitest";
import type { CloudStatus, UploadEntry } from "../contract/types";

/**
 * The window's copy of the upload queue and the account: what it reads, how
 * each of the four `cloud` events changes it, and that the link page is opened
 * once, for the press that started the attempt.
 */

const client = vi.hoisted(() => ({
  upload_list: vi.fn(),
  cloud_status: vi.fn(),
  cloud_link_start: vi.fn(),
  cloud_link_cancel: vi.fn(),
  cloud_link_status: vi.fn(),
  cloud_unlink: vi.fn(),
  upload_enqueue: vi.fn(),
  upload_cancel: vi.fn(),
  upload_retry: vi.fn(),
  upload_pause_all: vi.fn(),
  upload_resume_all: vi.fn(),
  cloud_delete_vod: vi.fn(),
}));
const call = vi.hoisted(() => vi.fn());
vi.mock("../../bridge", () => ({ client, call }));
const toast = vi.hoisted(() => vi.fn());
vi.mock("./toast.svelte", () => ({ toast }));
const daemon = vi.hoisted(() => ({ health: undefined as { state: string } | undefined }));
vi.mock("./daemon.svelte", () => ({ daemon }));

let store: typeof import("./uploads.svelte");

function entry(id: number, over: Partial<UploadEntry> = {}): UploadEntry {
  return {
    recordingId: id,
    state: "queued",
    reason: "manual",
    queuedAt: id,
    sourceBytes: 1000,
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

const linked: CloudStatus = {
  linked: true,
  api_base: "https://api.example",
  display_name: "Ada",
  plan: null,
  usage: null,
  error: null,
  uploads_paused: false,
};

const progressEvent = (id: number, sent: number, total: number) =>
  ({
    type: "uploadProgress",
    recordingId: id,
    bytesSent: sent,
    sourceBytes: total,
    bytesPerSecond: 10,
    secondsRemaining: 60,
  }) as const;

const removed = (id: number) =>
  ({
    type: "uploadStateChanged",
    recordingId: id,
    state: null,
    bytesSent: 0,
    sourceBytes: 0,
  }) as const;

beforeEach(async () => {
  vi.resetModules();
  for (const fn of Object.values(client)) fn.mockReset();
  toast.mockReset();
  daemon.health = undefined;
  store = await import("./uploads.svelte");
});

describe("before and after the first answer", () => {
  it("holds nothing until the daemon answers", () => {
    expect(store.uploads.entries).toBeNull();
    expect(store.uploads.status).toBeNull();
    expect(store.uploads.queue).toEqual([]);
  });

  it("loads the queue and the account", async () => {
    client.upload_list.mockResolvedValue([entry(2), entry(1), entry(3, { state: "done" })]);
    client.cloud_status.mockResolvedValue(linked);
    await store.refreshUploads();
    await store.refreshCloudStatus();
    expect(store.uploads.queue.map((e) => e.recordingId)).toEqual([1, 2]);
    expect(store.uploads.finished.map((e) => e.recordingId)).toEqual([3]);
    expect(store.uploads.byRecording.get(3)?.state).toBe("done");
    expect(store.uploads.status?.display_name).toBe("Ada");
  });

  it("shows the newest five finished rows, newest first", async () => {
    client.upload_list.mockResolvedValue(
      [1, 2, 3, 4, 5, 6, 7].map((id) => entry(id, { state: "done" })),
    );
    await store.refreshUploads();
    expect(store.uploads.finished.map((e) => e.recordingId)).toEqual([7, 6, 5, 4, 3]);
  });

  it("keeps the last good answer when a read fails, and says why", async () => {
    client.upload_list.mockResolvedValueOnce([entry(1)]);
    await store.refreshUploads();
    client.upload_list.mockRejectedValueOnce(new Error("not connected to the recorder"));
    await store.refreshUploads();
    expect(store.uploads.entries).toHaveLength(1);
    expect(store.uploads.listError).toBe("not connected to the recorder");
    client.upload_list.mockResolvedValueOnce([entry(1)]);
    await store.refreshUploads();
    expect(store.uploads.listError).toBeNull();
  });

  it("is offline only when the health is known and is not connected", () => {
    expect(store.uploads.offline).toBe(false);
    daemon.health = { state: "reconnecting" };
    expect(store.uploads.offline).toBe(true);
    daemon.health = { state: "connected" };
    expect(store.uploads.offline).toBe(false);
  });

  it("reads once more, not once each, when reads pile up", async () => {
    let release: (v: UploadEntry[]) => void = () => {};
    client.upload_list.mockReturnValueOnce(new Promise((r) => (release = r)));
    client.upload_list.mockResolvedValue([entry(1), entry(2)]);
    const first = store.refreshUploads();
    void store.refreshUploads();
    void store.refreshUploads();
    release([entry(1)]);
    await first;
    expect(client.upload_list).toHaveBeenCalledTimes(2);
    expect(store.uploads.entries).toHaveLength(2);
  });
});

describe("the events", () => {
  beforeEach(async () => {
    client.upload_list.mockResolvedValue([entry(1, { state: "uploading" }), entry(2)]);
    await store.refreshUploads();
    client.upload_list.mockClear();
  });

  it("patches progress and the bytes on a known row", () => {
    store.applyCloudEvent(progressEvent(1, 400, 1000));
    expect(store.uploads.progress[1]).toEqual({
      bytesSent: 400,
      sourceBytes: 1000,
      bytesPerSecond: 10,
      secondsRemaining: 60,
    });
    expect(store.uploads.byRecording.get(1)?.bytesSent).toBe(400);
  });

  it("removes a row, and its progress, on a state of null", () => {
    store.applyCloudEvent(progressEvent(1, 1, 2));
    store.applyCloudEvent(removed(1));
    expect(store.uploads.byRecording.has(1)).toBe(false);
    expect(store.uploads.progress[1]).toBeUndefined();
    expect(client.upload_list).not.toHaveBeenCalled();
  });

  it("patches the state and re-reads, because the wait is not in the event", async () => {
    store.applyCloudEvent({
      type: "uploadStateChanged",
      recordingId: 2,
      state: "uploading",
      bytesSent: 5,
      sourceBytes: 1000,
    });
    expect(store.uploads.byRecording.get(2)?.state).toBe("uploading");
    await vi.waitFor(() => expect(client.upload_list).toHaveBeenCalledTimes(1));
  });

  it("drops the progress of a row that is no longer uploading", () => {
    store.applyCloudEvent(progressEvent(1, 1, 2));
    store.applyCloudEvent({
      type: "uploadStateChanged",
      recordingId: 1,
      state: "failed",
      bytesSent: 1,
      sourceBytes: 2,
    });
    expect(store.uploads.progress[1]).toBeUndefined();
  });

  it("replaces the account on cloudAccountChanged", () => {
    store.applyCloudEvent({ type: "cloudAccountChanged", status: linked });
    expect(store.uploads.status).toEqual(linked);
  });

  it("re-reads the list on cloudAccountChanged, because vodUrl follows the link", async () => {
    client.upload_list.mockResolvedValue([entry(1, { state: "done", vodUrl: null })]);
    store.applyCloudEvent({ type: "cloudAccountChanged", status: linked });
    await vi.waitFor(() => expect(client.upload_list).toHaveBeenCalled());
    await vi.waitFor(() => expect(store.uploads.entries?.[0]?.state).toBe("done"));
  });

  it("copies a VOD's address and says so, or says why it could not", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    expect(await store.copyVodLink("https://kagerec.gg/vod/V1")).toBe(true);
    expect(writeText).toHaveBeenCalledWith("https://kagerec.gg/vod/V1");
    expect(toast).toHaveBeenLastCalledWith("Link copied");

    writeText.mockRejectedValue(new Error("denied"));
    expect(await store.copyVodLink("https://kagerec.gg/vod/V1")).toBe(false);
    expect(toast).toHaveBeenLastCalledWith("Couldn't copy the link: denied", "error");
    vi.unstubAllGlobals();
  });

  it("re-reads both after a lag", async () => {
    client.cloud_status.mockResolvedValue(linked);
    store.applyCloudEvent({ type: "lagged", dropped: 3 });
    await vi.waitFor(() => expect(client.upload_list).toHaveBeenCalled());
    await vi.waitFor(() => expect(client.cloud_status).toHaveBeenCalled());
  });

  it("reads the pause from cloud_status and from cloudAccountChanged", async () => {
    expect(store.uploads.pausedAll).toBe(false);
    client.cloud_status.mockResolvedValue({ ...linked, uploads_paused: true });
    await store.refreshCloudStatus();
    expect(store.uploads.pausedAll).toBe(true);
    store.applyCloudEvent({ type: "cloudAccountChanged", status: linked });
    expect(store.uploads.pausedAll).toBe(false);
    store.applyCloudEvent({
      type: "cloudAccountChanged",
      status: { ...linked, uploads_paused: true },
    });
    expect(store.uploads.pausedAll).toBe(true);
  });

  it("does not guess the pause from a row that waits for the person", async () => {
    client.cloud_status.mockResolvedValue(linked);
    await store.refreshCloudStatus();
    client.upload_list.mockResolvedValue([entry(1, { waiting: { kind: "pausedByUser" } })]);
    await store.refreshUploads();
    expect(store.uploads.pausedAll).toBe(false);
  });

  it("re-reads cloud_status after Pause all and Resume all", async () => {
    client.upload_list.mockResolvedValue([]);
    client.cloud_status.mockResolvedValue({ ...linked, uploads_paused: true });
    await store.pauseAll();
    expect(client.upload_pause_all).toHaveBeenCalled();
    expect(client.cloud_status).toHaveBeenCalled();
    expect(store.uploads.pausedAll).toBe(true);

    client.cloud_status.mockResolvedValue(linked);
    await store.resumeAll();
    expect(client.upload_resume_all).toHaveBeenCalled();
    expect(store.uploads.pausedAll).toBe(false);
  });
});

describe("the actions", () => {
  it("run the command and re-read, and say what failed", async () => {
    client.upload_list.mockResolvedValue([]);
    await store.cancelUpload(4);
    expect(client.upload_cancel).toHaveBeenCalledWith(4);
    expect(client.upload_list).toHaveBeenCalled();

    client.upload_enqueue.mockRejectedValue(new Error("no such recording"));
    await store.enqueueUpload(9);
    expect(toast).toHaveBeenCalledWith("Couldn't queue the upload: no such recording", "error");
  });

  it("remembers a cloud copy it asked to delete until the row goes", async () => {
    client.upload_list.mockResolvedValue([entry(7, { state: "done" })]);
    await store.refreshUploads();
    await store.deleteCloudCopy(7);
    expect(client.cloud_delete_vod).toHaveBeenCalledWith(7);
    expect(store.uploads.deleting[7]).toBe(true);
    store.applyCloudEvent(removed(7));
    expect(store.uploads.deleting[7]).toBeUndefined();
  });

  it("forgets what it asked to delete on a reconnect", async () => {
    client.upload_list.mockResolvedValue([entry(7, { state: "done" })]);
    client.cloud_status.mockResolvedValue(linked);
    await store.refreshUploads();
    await store.deleteCloudCopy(7);
    store.loadCloud();
    expect(store.uploads.deleting[7]).toBeUndefined();
  });
});

describe("linking", () => {
  const waiting = {
    kind: "waiting",
    userCode: "ABCD-1234",
    address: "https://kagerec.gg/link?code=ABCD-1234",
    shown: "kagerec.gg/link",
    expiresAt: 0,
    deviceName: "PC",
    unreachable: false,
  } as const;

  it("opens the page once for the press that started it", async () => {
    client.cloud_link_start.mockResolvedValue(waiting);
    await store.startLink();
    expect(store.uploads.link).toEqual(waiting);
    store.applyCloudEvent({ type: "cloudLinkChanged", link: { ...waiting, unreachable: true } });
    expect(call.mock.calls).toEqual([["open_link_page", {}]]);
  });

  it("opens nothing for a code it only found waiting, or with a refused address", async () => {
    client.cloud_link_status.mockResolvedValue(waiting);
    await store.refreshLink();
    store.applyCloudEvent({ type: "cloudLinkChanged", link: waiting });
    client.cloud_link_start.mockResolvedValue({ ...waiting, address: null, shown: null });
    await store.startLink();
    expect(call).not.toHaveBeenCalled();
  });

  it("keeps the code and says so when the page does not open", async () => {
    client.cloud_link_start.mockResolvedValue(waiting);
    call.mockRejectedValueOnce(new Error("no browser"));
    await store.startLink();
    expect(store.uploads.link).toEqual(waiting);
    expect(store.uploads.openError).toBe("no browser");
  });

  it("keeps the daemon's refusal to start", async () => {
    client.cloud_link_start.mockRejectedValue(new Error("unlink it first"));
    await store.startLink();
    expect(store.uploads.linkError).toBe("unlink it first");
    expect(store.uploads.startingLink).toBe(false);
  });

  it("reads the account again once linked, and after a lag reads the link", async () => {
    client.cloud_status.mockResolvedValue(linked);
    client.cloud_link_status.mockResolvedValue({ kind: "idle" });
    client.upload_list.mockResolvedValue([]);
    store.applyCloudEvent({ type: "cloudLinkChanged", link: { kind: "linked" } });
    expect(client.cloud_status).toHaveBeenCalledTimes(1);
    store.applyCloudEvent({ type: "lagged" } as never);
    expect(client.cloud_link_status).toHaveBeenCalledTimes(1);
  });

  it("unlinks, and says what failed", async () => {
    client.cloud_unlink.mockResolvedValue({ ...linked, linked: false });
    client.upload_list.mockResolvedValue([]);
    await store.unlinkCloud();
    expect(store.uploads.status?.linked).toBe(false);
    client.cloud_unlink.mockRejectedValue(new Error("busy"));
    await store.unlinkCloud();
    expect(toast).toHaveBeenCalledWith("Couldn't unlink this PC: busy", "error");
  });
});
