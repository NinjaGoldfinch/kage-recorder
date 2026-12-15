import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BAR_FIXTURES } from "../../../status-bar-fixtures";
import { setClientFailed, setClientGame } from "../../stores/client.svelte";
import { refreshDiskUsage, refreshLibrary } from "../../stores/library.svelte";
import { settingsSection } from "../../stores/settingsSection.svelte";
import { applyCloudEvent, loadCloud } from "../../stores/uploads.svelte";
import { mockTransport } from "../../transport/mock";
import StatusBar from "./StatusBar.svelte";

/**
 * The status bar over the mock transport: the recorder zone, the upload line
 * for each fixture, where its buttons go, the right zone, and the popover.
 */

const showView = vi.hoisted(() => vi.fn());
vi.mock("../../../router", () => ({ showView }));
const daemonState = vi.hoisted(() => ({ health: { state: "connected" } as { state: string } }));
vi.mock("../../stores/daemon.svelte", () => ({
  daemon: daemonState,
  whenDaemonReachable: (run: () => void) => run(),
}));

let host: HTMLElement;
let instance: Record<string, unknown>;
const sent: { command: string; args?: Record<string, unknown> }[] = [];
const realInvoke = mockTransport.invoke.bind(mockTransport);
const overrides = new Map<string, () => unknown>();

const settle = () => new Promise((r) => setTimeout(r, 20));
const idle = { state: "ClientRunning", last_finalized: null, recording_elapsed_s: null } as const;

beforeEach(async () => {
  sent.length = 0;
  overrides.clear();
  overrides.set("upload_pause_all", () => undefined);
  overrides.set("upload_resume_all", () => undefined);
  showView.mockReset();
  daemonState.health = { state: "connected" };
  settingsSection.current = "appearance";
  setClientGame(idle);
  vi.spyOn(mockTransport, "invoke").mockImplementation((command, args) => {
    sent.push({ command, args });
    const override = overrides.get(command);
    if (override) return Promise.resolve(override()) as never;
    return realInvoke(command, args);
  });
  host = document.createElement("div");
  document.body.append(host);
  await refreshLibrary();
  await refreshDiskUsage();
});

afterEach(async () => {
  await unmount(instance, { outro: false });
  host.remove();
  vi.restoreAllMocks();
});

async function render(key: keyof typeof BAR_FIXTURES | null = null) {
  if (key) {
    const f = BAR_FIXTURES[key];
    overrides.set("upload_list", () => f.uploads);
    overrides.set("cloud_status", () => f.cloud);
    if (f.game) setClientGame(f.game);
  }
  instance = mount(StatusBar, { target: host });
  loadCloud();
  await settle();
  if (key && BAR_FIXTURES[key].progress) applyCloudEvent(BAR_FIXTURES[key].progress);
  flushSync();
  return host;
}

const $ = <T extends Element = HTMLElement>(sel: string) => host.querySelector<T>(sel);
const text = (sel: string) => $(sel)?.textContent?.replace(/\s+/g, " ").trim();
const action = () => $<HTMLButtonElement>(".upload-action");
const calls = (command: string) => sent.filter((s) => s.command === command);

describe("the recorder zone", () => {
  it("waits for a game with a grey dot", async () => {
    await render();
    expect(text(".status-label")).toBe("Waiting for a game");
    expect($(".status-recorder")?.getAttribute("data-tone")).toBe("idle");
    expect($(".status-recorder .rounded-full")?.className).toContain("bg-muted");
    expect($(".status-clock")).toBeNull();
  });

  it("shows a green dot, Recording and the running time in tabular figures", async () => {
    await render();
    setClientGame({ state: "Recording", last_finalized: null, recording_elapsed_s: 1471 });
    flushSync();
    expect(text(".status-label")).toBe("Recording");
    expect(text(".status-clock")).toBe("24:31");
    expect($(".status-clock")?.className).toContain("tabular-nums");
    expect($(".status-recorder .rounded-full")?.className).toContain("bg-ok");
    // The clock is outside the live region.
    expect($('[role="status"]')?.contains($(".status-clock"))).toBe(false);
  });

  it("shows a spinner while saving", async () => {
    await render();
    setClientGame({ state: "Finalizing", last_finalized: null, recording_elapsed_s: null });
    flushSync();
    expect(text(".status-label")).toBe("Saving recording…");
    expect($(".status-recorder svg")).not.toBeNull();
  });

  it("warns when the status could not be read", async () => {
    await render();
    setClientFailed();
    flushSync();
    expect(text(".status-label")).toBe("Status unavailable");
    expect($(".status-recorder .rounded-full")?.className).toContain("bg-warn");
  });
});

describe("the upload line", () => {
  it("says nothing when not linked and nothing is queued", async () => {
    await render("hidden");
    expect($(".upload-line")).toBeNull();
    expect($(".upload-action")).toBeNull();
  });

  it("says each state in the owner's words", async () => {
    const lead = async (key: keyof typeof BAR_FIXTURES) => {
      await unmountCurrent();
      await render(key);
      return text(".upload-line");
    };
    expect(await lead("done")).toBe("All uploads done");
    expect(await lead("uploading")).toContain("Uploading");
    expect(await lead("uploading")).toContain("4.1 MB/s · about 4 min left · 1 more queued");
    expect(await lead("paused-game")).toContain("Uploads paused for the game");
    expect(await lead("retrying")).toContain("Next try at");
    expect(await lead("failed")).toContain("1 upload failed");
    expect(await lead("storage-full")).toContain("Cloud storage full");
    expect(await lead("not-linked")).toContain("This PC is not linked");
    expect(await lead("paused-user")).toBe("Uploads paused 3 waiting");
    expect(await lead("paused-metered")).toBe("Uploads paused on a metered connection 2 waiting");
  });

  it("shows a progress bar and the percent while uploading", async () => {
    await render("uploading");
    expect(text(".upload-percent")).toBe("45%");
    expect($(".upload-line [aria-hidden='true'].rounded-full")).not.toBeNull();
  });

  it("colours the lead of a failure and of a full store", async () => {
    await render("failed");
    expect($(".upload-lead")?.className).toContain("text-loss");
    await unmountCurrent();
    await render("storage-full");
    expect($(".upload-lead")?.className).toContain("text-warn");
  });

  it("opens Uploads from a failure", async () => {
    await render("failed");
    expect(action()?.textContent?.trim()).toBe("Open Uploads");
    action()?.click();
    expect(showView).toHaveBeenCalledWith("uploads");
  });

  it("opens Settings at Cloud from Manage and from Link in Settings", async () => {
    await render("storage-full");
    expect(action()?.textContent?.trim()).toBe("Manage");
    action()?.click();
    expect(showView).toHaveBeenCalledWith("settings");
    expect(settingsSection.current).toBe("cloud");

    showView.mockReset();
    settingsSection.current = "appearance";
    await unmountCurrent();
    await render("not-linked");
    expect(action()?.textContent?.trim()).toBe("Link in Settings");
    action()?.click();
    expect(showView).toHaveBeenCalledWith("settings");
    expect(settingsSection.current).toBe("cloud");
  });

  it("resumes the uploads, and is disabled while the recorder is away", async () => {
    await render("paused-user");
    expect(action()?.textContent?.trim()).toBe("Resume");
    expect(action()?.disabled).toBe(false);
    action()?.click();
    await settle();
    expect(calls("upload_resume_all")).toHaveLength(1);

    await unmountCurrent();
    daemonState.health = { state: "reconnecting" };
    await render("paused-user");
    expect(action()?.disabled).toBe(true);
    action()?.click();
    await settle();
    expect(calls("upload_resume_all")).toHaveLength(1);
  });

  it("keeps Open Uploads, Manage and Link enabled while the recorder is away", async () => {
    daemonState.health = { state: "reconnecting" };
    await render("failed");
    expect(action()?.disabled).toBe(false);
  });
});

describe("the right zone", () => {
  it("says the free disk space and, while linked, the cloud's use", async () => {
    await render("done");
    expect(text(".status-storage")).toMatch(
      /^Disk \d+(\.\d)? (GB|MB) free · Cloud 1\.2 GB of 5\.0 GB$/,
    );
    expect($(".status-storage")?.className).toContain("tabular-nums");
  });

  it("leaves the cloud part out when not linked", async () => {
    await render("not-linked");
    expect(text(".status-storage")).toMatch(/^Disk .* free$/);
    expect(text(".status-storage")).not.toContain("Cloud");
  });
});

describe("the popover", () => {
  const popover = () => $<HTMLElement>(".upload-popover");

  it("is closed until the line is pressed", async () => {
    await render("uploading");
    expect(popover()?.hidden).toBe(true);
    $<HTMLButtonElement>(".upload-line")?.click();
    flushSync();
    expect(popover()?.hidden).toBe(false);
    expect($(".upload-line")?.getAttribute("aria-expanded")).toBe("true");
  });

  it("does not open on hover", async () => {
    await render("uploading");
    $(".status-uploads")?.dispatchEvent(new MouseEvent("mouseenter", { bubbles: true }));
    $(".upload-line")?.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
    flushSync();
    expect(popover()?.hidden).toBe(true);
  });

  it("lists the queue: the name, the percent or the word, and a bar under the one in flight", async () => {
    await render("uploading");
    $<HTMLButtonElement>(".upload-line")?.click();
    flushSync();
    const rows = [...host.querySelectorAll(".popover-row")];
    expect(rows).toHaveLength(2);
    expect(rows[0].textContent).toContain("45%");
    expect(rows[0].querySelector(".rounded-full")).not.toBeNull();
    expect(rows[1].textContent).toContain("Queued");
  });

  it("shows four rows and then 'and N more'", async () => {
    await render();
    overrides.set("upload_list", () => [
      ...BAR_FIXTURES.retrying.uploads,
      ...BAR_FIXTURES["storage-full"].uploads.map((u) => ({
        ...u,
        recordingId: u.recordingId + 20,
      })),
      ...BAR_FIXTURES["paused-user"].uploads.map((u) => ({
        ...u,
        recordingId: u.recordingId + 40,
      })),
    ]);
    overrides.set("cloud_status", () => BAR_FIXTURES.retrying.cloud);
    loadCloud();
    await settle();
    $<HTMLButtonElement>(".upload-line")?.click();
    flushSync();
    expect(host.querySelectorAll(".popover-row")).toHaveLength(4);
    expect(text(".popover-more")).toBe("and 4 more");
  });

  it("closes on Escape, and stops that Escape", async () => {
    await render("uploading");
    const onDocument = vi.fn();
    document.addEventListener("keydown", onDocument);
    $<HTMLButtonElement>(".upload-line")?.click();
    flushSync();
    $(".upload-line")?.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
    flushSync();
    document.removeEventListener("keydown", onDocument);
    expect(popover()?.hidden).toBe(true);
    expect(onDocument).not.toHaveBeenCalled();
  });

  it("lets an Escape through while it is closed", async () => {
    await render("uploading");
    const onDocument = vi.fn();
    document.addEventListener("keydown", onDocument);
    $(".upload-line")?.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
    document.removeEventListener("keydown", onDocument);
    expect(onDocument).toHaveBeenCalledTimes(1);
  });

  it("closes on a press outside, not inside", async () => {
    await render("uploading");
    $<HTMLButtonElement>(".upload-line")?.click();
    flushSync();
    popover()?.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    flushSync();
    expect(popover()?.hidden).toBe(false);
    document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    flushSync();
    expect(popover()?.hidden).toBe(true);
  });

  it("pauses all, and closes", async () => {
    await render("uploading");
    $<HTMLButtonElement>(".upload-line")?.click();
    flushSync();
    expect(text(".popover-pause")).toBe("Pause all");
    $<HTMLButtonElement>(".popover-pause")?.click();
    await settle();
    expect(calls("upload_pause_all")).toHaveLength(1);
    expect(popover()?.hidden).toBe(true);
  });

  it("offers Resume all while paused, and disables it while the recorder is away", async () => {
    await render("paused-user");
    $<HTMLButtonElement>(".upload-line")?.click();
    flushSync();
    expect(text(".popover-pause")).toBe("Resume all");
    expect($<HTMLButtonElement>(".popover-pause")?.disabled).toBe(false);
    await unmountCurrent();
    daemonState.health = { state: "reconnecting" };
    await render("paused-user");
    expect($<HTMLButtonElement>(".popover-pause")?.disabled).toBe(true);
  });

  it("opens Uploads from its link", async () => {
    await render("uploading");
    $<HTMLButtonElement>(".upload-line")?.click();
    flushSync();
    $<HTMLButtonElement>(".popover-open")?.click();
    flushSync();
    expect(showView).toHaveBeenCalledWith("uploads");
    expect(popover()?.hidden).toBe(true);
  });
});

async function unmountCurrent() {
  await unmount(instance, { outro: false });
  host.replaceChildren();
}
