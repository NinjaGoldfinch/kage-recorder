import { mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { refreshLibrary } from "../../stores/library.svelte";
import { applyCloudEvent, loadCloud, uploads } from "../../stores/uploads.svelte";
import { CLOUD_UNLIMITED, mockTransport } from "../../transport/mock";
import Uploads from "./Uploads.svelte";

/**
 * The Uploads view over the mock transport: each kind of row, what it offers,
 * and that the commands it sends are the ones the daemon accepts. The mock
 * holds the queue and mutates it as the daemon would.
 */

let host: HTMLElement;
let instance: Record<string, unknown>;
const sent: { command: string; args?: Record<string, unknown> }[] = [];
const realInvoke = mockTransport.invoke.bind(mockTransport);
const overrides = new Map<string, () => unknown>();

const settle = () => new Promise((r) => setTimeout(r, 20));

beforeEach(() => {
  sent.length = 0;
  overrides.clear();
  vi.spyOn(mockTransport, "invoke").mockImplementation((command, args) => {
    sent.push({ command, args });
    const override = overrides.get(command);
    if (override) return Promise.resolve(override()) as never;
    return realInvoke(command, args);
  });
  host = document.createElement("div");
  document.body.append(host);
});

afterEach(async () => {
  await unmount(instance, { outro: false });
  host.remove();
  vi.restoreAllMocks();
});

async function render(load = true) {
  instance = mount(Uploads, { target: host });
  if (load) {
    await refreshLibrary();
    loadCloud();
    await settle();
  }
  return host;
}

const rowOf = (el: HTMLElement, id: number) =>
  el.querySelector<HTMLElement>(`tr.upload-row[data-id="${id}"]`) as HTMLElement;
const buttons = (tr: HTMLElement) =>
  [...tr.querySelectorAll("button")].map((b) => b.textContent?.trim());
const press = async (tr: HTMLElement, word: string) => {
  [...tr.querySelectorAll("button")].find((b) => b.textContent?.trim() === word)?.click();
  await settle();
};
const calls = (command: string) => sent.filter((s) => s.command === command);

describe("the page", () => {
  it("says it is reading until the first answer", async () => {
    const el = await render(false);
    expect(el.textContent).toContain("Reading the queue…");
    expect(el.textContent).toContain("Reading the account…");
  });

  it("has the heading, the muted line, the plan card and the two tables", async () => {
    const el = await render();
    expect(el.querySelector("h2")?.textContent).toBe("Uploads");
    expect(el.textContent?.replace(/\s+/g, " ")).toContain(
      "One recording at a time, oldest first. Nothing is sent from champion select until the end-of-game screen.",
    );
    expect(el.textContent).toContain("Free plan");
    expect(el.querySelector(".usage-line")?.textContent).toBe(
      "1.2 GB used · 1.9 GB held for the upload in progress · 1.9 GB free of 5.0 GB",
    );
    expect(el.textContent).toContain("In the queue");
    expect(el.textContent).toContain("Finished");
  });

  it("says why a row waits, in plain words, with the time of the next try", async () => {
    const el = await render();
    expect(rowOf(el, 11).textContent).toContain("Attempt 3 did not go through. Next try at 12:14.");
    expect(rowOf(el, 11).textContent).toContain("the request timed out");
    expect(rowOf(el, 5).textContent).toContain("still being trimmed");
    expect(rowOf(el, 12).textContent).toContain("champion select or a game");
  });

  it("names the recording ahead", async () => {
    const el = await render();
    expect(rowOf(el, 13).textContent).toMatch(/It goes after Ahri vs Zed\./);
  });

  it("shows the row in flight with its bar and its progress line", async () => {
    const el = await render();
    applyCloudEvent({
      type: "uploadProgress",
      recordingId: 14,
      bytesSent: 893 * 1024 ** 2,
      sourceBytes: Math.round(1.9 * 1024 ** 3),
      bytesPerSecond: 4.3 * 1024 ** 2,
      secondsRemaining: 240,
    });
    await settle();
    expect(rowOf(el, 14).textContent).toContain("893 MB of 1.9 GB · 4.3 MB/s · about 4 min left");
    expect(rowOf(el, 14).textContent).toContain("45%");
  });

  it("says a failure plainly, with the technical reason under it as text", async () => {
    const el = await render();
    expect(rowOf(el, 4).textContent).toContain("Kage gave up after 10 tries.");
    expect(rowOf(el, 4).querySelector(".upload-reason")?.textContent).toBe(
      "gave up after 10 failed attempts: the store answered 503",
    );
    expect(rowOf(el, 10).textContent).toContain("larger than your plan allows (2.0 GB)");
    expect(rowOf(el, 9).textContent).toContain("not enough room left in your cloud storage");
  });

  it("draws a file's name as text, never as markup", async () => {
    const el = await render();
    expect(rowOf(el, 9).textContent).toContain('onerror="alert(1).mp4');
    expect(el.querySelector("[onerror]")).toBeNull();
  });
});

describe("what each row offers", () => {
  it("offers Cancel on every live row", async () => {
    const el = await render();
    for (const id of [14, 13, 12, 5]) expect(buttons(rowOf(el, id))).toEqual(["Cancel"]);
  });

  it("offers Retry now and Cancel while backing off", async () => {
    const el = await render();
    expect(buttons(rowOf(el, 11))).toEqual(["Retry now", "Cancel"]);
    await press(rowOf(el, 11), "Retry now");
    expect(calls("upload_retry")[0]?.args).toEqual({ recordingId: 11 });
  });

  it("offers Retry now on a read-only wait, and Cancel on a completing row", async () => {
    overrides.set("upload_list", () => [
      entry(5, "completing"),
      entry(6, "uploading", { kind: "readOnly" }),
    ]);
    const el = await render();
    expect(buttons(rowOf(el, 5))).toEqual(["Cancel"]);
    expect(buttons(rowOf(el, 6))).toEqual(["Retry now", "Cancel"]);
  });

  it("offers Retry and Remove on a failed row, and Remove is upload_cancel", async () => {
    const el = await render();
    for (const id of [4, 9, 10]) expect(buttons(rowOf(el, id))).toEqual(["Retry", "Remove"]);
    await press(rowOf(el, 4), "Remove");
    expect(calls("upload_cancel")[0]?.args).toEqual({ recordingId: 4 });
    expect(rowOf(el, 4)).toBeNull();
  });

  it("cancels a live row", async () => {
    const el = await render();
    await press(rowOf(el, 13), "Cancel");
    expect(calls("upload_cancel")[0]?.args).toEqual({ recordingId: 13 });
  });

  it("leaves every action enabled while the daemon's health is not yet known", async () => {
    const el = await render();
    expect(uploads.offline).toBe(false);
    for (const b of el.querySelectorAll<HTMLButtonElement>("tbody button")) {
      expect(b.disabled).toBe(false);
    }
  });
});

describe("pause all", () => {
  it("toggles to Resume all, and back, with every row's wait restored", async () => {
    const el = await render();
    const button = () => el.querySelector<HTMLButtonElement>("header button") as HTMLButtonElement;
    expect(button().textContent?.trim()).toBe("Pause all");
    button().click();
    await settle();
    expect(button().textContent?.trim()).toBe("Resume all");
    expect(rowOf(el, 14).textContent).toContain("Paused");
    button().click();
    await settle();
    expect(button().textContent?.trim()).toBe("Pause all");
    expect(rowOf(el, 5).textContent).toContain("still being trimmed");
  });
});

describe("a reported pause", () => {
  it("reads Resume all from the flag, with no row waiting for the person", async () => {
    overrides.set("upload_list", () => []);
    overrides.set("cloud_status", () => ({
      linked: true,
      api_base: "https://x",
      display_name: "Ada",
      plan: null,
      usage: null,
      error: null,
      uploads_paused: true,
    }));
    const el = await render();
    const button = el.querySelector<HTMLButtonElement>("header button") as HTMLButtonElement;
    expect(button.textContent?.trim()).toBe("Resume all");
    expect(button.disabled).toBe(false);
  });
});

describe("the empty and the unlinked page", () => {
  it("says the queue is empty, and that the PC is not linked", async () => {
    overrides.set("upload_list", () => []);
    overrides.set("cloud_status", () => ({
      linked: false,
      api_base: "https://x",
      display_name: null,
      plan: null,
      usage: null,
      error: null,
      uploads_paused: false,
    }));
    const el = await render();
    expect(el.textContent).toContain("Nothing in the queue. Upload a recording from the library.");
    expect(el.textContent).toContain(
      "This PC is not linked. Link it in Settings → Cloud to upload.",
    );
    expect(el.querySelector("header button")?.hasAttribute("disabled")).toBe(true);
  });

  it("says Not known yet, and draws no bar, for a linked account with no plan", async () => {
    overrides.set("cloud_status", () => ({
      linked: true,
      api_base: "https://x",
      display_name: "Ada",
      plan: null,
      usage: null,
      error: "the server did not answer",
      uploads_paused: false,
    }));
    const el = await render();
    expect(el.textContent).toContain("Not known yet");
    expect(el.querySelector(".usage-line")).toBeNull();
  });

  it("says no limit and draws no track for a plan with no limit", async () => {
    overrides.set("cloud_status", () => ({
      ...CLOUD_UNLIMITED,
      plan: {
        ...(CLOUD_UNLIMITED.plan as NonNullable<typeof CLOUD_UNLIMITED.plan>),
        quota_bytes: 2 ** 53 - 1,
      },
    }));
    const el = await render();
    expect(el.querySelector(".usage-line")?.textContent?.endsWith("no limit")).toBe(true);
    expect(el.querySelector(".usage-track")).toBeNull();
  });

  it("says it could not read the queue", async () => {
    overrides.set("upload_list", () => {
      throw new Error("not connected to the recorder");
    });
    const el = await render();
    expect(el.textContent).toContain(
      "Couldn't read the upload queue: not connected to the recorder",
    );
  });
});

describe("Finished", () => {
  it("shows the done rows with In the cloud, and deletes in two steps", async () => {
    // The daemon accepts the delete and leaves the row until the next sync.
    overrides.set("cloud_delete_vod", () => null);
    const el = await render();
    const tr = rowOf(el, 7);
    expect(tr.textContent).toContain("In the cloud");
    expect(buttons(tr)).toEqual(["Copy link", "Delete cloud copy"]);

    await press(tr, "Delete cloud copy");
    expect(buttons(tr)).toEqual(["Copy link", "Delete?"]);
    expect(calls("cloud_delete_vod")).toHaveLength(0);

    await press(tr, "Delete?");
    expect(calls("cloud_delete_vod")[0]?.args).toEqual({ recordingId: 7 });
    // Until the row goes, a second press would only get "no such copy", and a
    // link to a VOD being deleted is not offered.
    expect(buttons(tr)).toEqual(["Delete cloud copy"]);
    expect(tr.querySelector("button")?.disabled).toBe(true);
  });

  it("says who can open a finished VOD, and nothing for one no sync has read", async () => {
    const el = await render();
    expect(rowOf(el, 7).querySelector(".upload-visibility")?.textContent).toBe(
      "Unlisted. Anyone with the link can open it.",
    );
    const unread = rowOf(el, 6);
    expect(unread.querySelector(".upload-visibility")).toBeNull();
    expect(unread.textContent).toContain("—");
  });

  it("copies the address and offers no Copy link without one", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    overrides.set("upload_list", () => [
      done(1, { visibility: "private", vodUrl: "https://kagerec.gg/vod/V1" }),
      done(2, { visibility: "private", vodUrl: null }),
    ]);
    const el = await render();
    expect(buttons(rowOf(el, 2))).toEqual(["Delete cloud copy"]);
    await press(rowOf(el, 1), "Copy link");
    expect(writeText).toHaveBeenCalledWith("https://kagerec.gg/vod/V1");
    vi.unstubAllGlobals();
  });
});

function done(id: number, over: Record<string, unknown>) {
  return { ...entry(id, "uploading"), state: "done", ...over };
}

function entry(id: number, state: "completing" | "uploading", waiting: unknown = null) {
  return {
    recordingId: id,
    state,
    reason: "manual",
    queuedAt: id,
    sourceBytes: 1000,
    bytesSent: 0,
    attempts: 0,
    nextAttemptAt: null,
    lastError: null,
    waiting,
    visibility: null,
    vodUrl: null,
  };
}
