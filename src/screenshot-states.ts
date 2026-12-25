import { expect, vi } from "vitest";
import { userEvent } from "vitest/browser";
import { call } from "./bridge";
import { useLayoutFonts } from "./layout-fonts";
import App from "./lib/App.svelte";
import type { LinkState, UploadEntry } from "./lib/contract/types";
import { client, setClientGame, setClientLcu } from "./lib/stores/client.svelte";
import { initDaemonStatus, whenDaemonReachable } from "./lib/stores/daemon.svelte";
import { addNote } from "./lib/stores/gameReview.svelte";
import { applyDefaultSort, refreshDiskUsage, refreshLibrary } from "./lib/stores/library.svelte";
import { review, setDuration } from "./lib/stores/review.svelte";
import {
  loadAudioSettings,
  loadCaptureCheck,
  refreshCaptureStatus,
  syncFromPrefs,
} from "./lib/stores/settings.svelte";
import { initStatus, stopStatusPolling } from "./lib/stores/status.svelte";
import { clearToast, toast } from "./lib/stores/toast.svelte";
import { refreshUpdateStatus } from "./lib/stores/update.svelte";
import {
  applyCloudEvent,
  loadCloud,
  refreshCloudPolicy,
  refreshCloudStatus,
  refreshLink,
  refreshUploads,
} from "./lib/stores/uploads.svelte";
import {
  CAPTURE_CHECK_FIXTURE,
  CLOUD_LINKED,
  CLOUD_NO_PLAN,
  CLOUD_UNLIMITED,
  CLOUD_UNLINKED,
  LINK_WAITING,
  mockTransport,
} from "./lib/transport/mock";
import { forgetThemeCache, loadPrefs } from "./prefs";
import { initRouting, mountApp, showView } from "./router";
import { BAR_FIXTURES } from "./status-bar-fixtures";

/**
 * What the screenshot suite and the token test both render: the states of the
 * window, the sizes they are drawn at, and the boot that mounts `App.svelte`
 * over the mock transport the way `main.ts` does. If `main.ts` changes, change
 * `boot` with it. To add a state, add an entry to `STATES`.
 *
 * Beside `layout-fonts.ts`, not under `src/lib`: a module only tests import
 * is not part of the application, or of its coverage.
 */
export const SIZES: [number, number][] = [
  [960, 640],
  [1920, 1080],
];
export const NOW = Date.parse("2025-08-20T12:00:00Z");

export const frame = () => new Promise<void>((r) => requestAnimationFrame(() => r()));
export const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
const $ = <T extends Element = HTMLElement>(selector: string) =>
  document.querySelector<T>(selector);

// --- Answers the mock does not give -----------------------------------------

type Answer = (args?: Record<string, unknown>) => unknown;
const overrides = new Map<string, Answer>();

/** A flat tile, its colour taken from the key: no text, so no font is needed. */
function tile(key: string): string {
  let h = 0;
  for (const c of key) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" fill="hsl(${h % 360} 45% 45%)"/></svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

function iconSet(request: Record<string, unknown>) {
  const out: Record<string, Record<string, string>> = {};
  const fields: [string, string][] = [
    ["champions", "champions"],
    ["items", "items"],
    ["spells", "spells"],
    ["spellIds", "spell_ids"],
    ["runes", "runes"],
    ["positions", "positions"],
    ["profileIcons", "profile_icons"],
  ];
  for (const [from, to] of fields) {
    out[to] = {};
    for (const key of (request[from] as unknown[] | undefined) ?? []) {
      out[to][String(key)] = tile(`${to}:${key}`);
    }
  }
  return out;
}

const realInvoke = mockTransport.invoke.bind(mockTransport);

function answerFromTheSuite() {
  vi.spyOn(mockTransport, "invoke").mockImplementation((command, args) => {
    const override = overrides.get(command);
    if (override) return Promise.resolve(override(args as Record<string, unknown>)) as never;
    if (command === "resolve_icons") {
      const request = (args as { request?: Record<string, unknown> } | undefined)?.request ?? {};
      return Promise.resolve(iconSet(request)) as never;
    }
    if (command === "get_autostart") {
      return Promise.resolve({ enabled: false, supported: true }) as never;
    }
    return realInvoke(command, args);
  });
}

// --- Boot -------------------------------------------------------------------

export async function pause() {
  await frame();
  await frame();
  await sleep(150);
}

export async function boot() {
  vi.useFakeTimers({ toFake: ["Date"], now: NOW });
  answerFromTheSuite();
  localStorage.clear();

  const style = document.createElement("style");
  style.textContent =
    "*,*::before,*::after{animation:none !important;transition:none !important;caret-color:transparent !important}";
  document.head.append(style);
  await useLayoutFonts();

  const host = document.createElement("div");
  host.id = "app-root";
  document.body.append(host);

  // Mirrors `main.ts`.
  forgetThemeCache();
  initDaemonStatus();
  void refreshUpdateStatus();
  initRouting();
  mountApp(App, host);
  whenDaemonReachable(() => {
    void refreshLibrary();
    void refreshDiskUsage();
    loadCloud();
    void loadPrefs().then((prefs) => {
      syncFromPrefs();
      applyDefaultSort(prefs.defaultSort);
    });
  });

  // One poll's worth, the real one, so the client pill reads what `npm run dev` shows.
  initStatus();
  await vi.waitFor(() => expect(client.game).not.toBeNull());
  stopStatusPolling();

  await vi.waitFor(() => expect($("#library-view article")).not.toBeNull());
  await pause();
}

// --- States -----------------------------------------------------------------

export interface State {
  name: string;
  enter: () => Promise<void> | void;
  /** Run before each size, for what has a timer of its own. */
  perSize?: () => Promise<void> | void;
  leave?: () => Promise<void> | void;
  /** Leave focus where the state put it, instead of blurring before the capture. */
  keepFocus?: boolean;
  /** Elements whose text varies between machines. */
  mask?: () => Element[];
}

const fixtureLcu = () => call<Parameters<typeof setClientLcu>[0]>("lcu_status");
const fixtureGame = () => call<Parameters<typeof setClientGame>[0]>("game_state_status");

async function restoreClient() {
  setClientLcu(await fixtureLcu());
  setClientGame(await fixtureGame());
}

function scrollTop() {
  const scroll = $(".app-scroll");
  if (scroll) scroll.scrollTop = 0;
}

async function backToLibrary() {
  showView("library");
  scrollTop();
  await pause();
}

async function openReview(): Promise<void> {
  showView("library");
  await vi.waitFor(() => expect($("#library-view article")).not.toBeNull());
  const rows = await call<{ id: number; duration_s: number | null }[]>("list_recordings");
  $<HTMLElement>("#library-view article")?.click();
  await vi.waitFor(() => expect($(".video-error")).not.toBeNull());
  // The row's own length, so the timeline agrees with the header.
  setDuration(rows.find((r) => r.id === 14)?.duration_s ?? 1700);
  await vi.waitFor(() => expect(review.shown.length).toBeGreaterThan(0));
  await pause();
}

async function closeReview() {
  $<HTMLElement>("#review-view .back-btn")?.click();
  await backToLibrary();
}

const reviewMask = () => Array.from(document.querySelectorAll(".video-error code"));

function settings(heading: string): State {
  return {
    name: `settings-${heading
      .toLowerCase()
      .replace(/&/g, "")
      .replace(/\s+/g, "-")
      .replace(/-+/g, "-")}`,
    enter: async () => {
      showView("settings");
      await pause();
    },
    // After each resize: the section is chosen through the list, which is how
    // a person reaches it, and the page is put back at the top.
    perSize: async () => {
      const scroll = $(".app-scroll");
      const item = [
        ...document.querySelectorAll<HTMLButtonElement>("#settings-view nav button"),
      ].find((b) => b.textContent?.trim().startsWith(heading));
      if (!scroll || !item) throw new Error(`no settings section ${heading}`);
      item.click();
      scroll.scrollTop = 0;
      await pause();
    },
    leave: backToLibrary,
  };
}

const lcuClosed = {
  connected: false,
  phase: null,
  summoner: null,
  profile_icon_id: null,
  error: null,
};

function clientCard(
  lcu: Parameters<typeof setClientLcu>[0],
  game: Parameters<typeof setClientGame>[0],
): State {
  return {
    name: "",
    enter: async () => {
      setClientLcu(lcu);
      setClientGame(game);
      $<HTMLElement>(".client-pill")?.click();
      await pause();
    },
    leave: async () => {
      $<HTMLElement>(".client-pill")?.click();
      await restoreClient();
      await pause();
    },
  };
}

/**
 * The client card over an account the mock does not have. The other client
 * states show the mock's own account, which is linked and named.
 */
function kageCard(status: () => unknown): State {
  const card = clientCard(
    {
      connected: true,
      phase: "ChampSelect",
      summoner: "FixtureSummoner#OCE",
      profile_icon_id: 29,
      error: null,
    },
    { state: "ClientRunning", last_finalized: null, recording_elapsed_s: null },
  );
  return {
    ...card,
    enter: async () => {
      overrides.set("cloud_status", status);
      await refreshCloudStatus();
      await card.enter();
    },
    leave: async () => {
      await card.leave?.();
      overrides.delete("cloud_status");
      await refreshCloudStatus();
      await pause();
    },
  };
}

/** Back to the mock's own account, which is linked. */
async function restoreCloudStatus() {
  overrides.delete("cloud_status");
  await refreshCloudStatus();
  await backToLibrary();
}

const settingsCloudPerSize = settings("Cloud").perSize as () => Promise<void>;
const settingsBackgroundPerSize = settings("Background").perSize as () => Promise<void>;

/** The row in flight, as the daemon's `uploadProgress` would say it. */
function applyFlightProgress() {
  applyCloudEvent({
    type: "uploadProgress",
    recordingId: 14,
    bytesSent: 893 * 1024 ** 2,
    sourceBytes: Math.round(1.9 * 1024 ** 3),
    bytesPerSecond: 4.3 * 1024 ** 2,
    secondsRemaining: 240,
  });
}

async function leaveUploads() {
  // Drops the progress the state applied; the re-read puts the rows back.
  applyCloudEvent({
    type: "uploadStateChanged",
    recordingId: 14,
    state: "queued",
    bytesSent: 0,
    sourceBytes: 0,
  });
  await refreshUploads();
  await backToLibrary();
}

/**
 * The status bar's upload line, in one of `BAR_FIXTURES`' states, on the
 * library. The queue and the account are answered from the fixture, as the
 * daemon would; `leave` puts the mock's own back.
 */
function barState(key: keyof typeof BAR_FIXTURES): State {
  const fixture = BAR_FIXTURES[key];
  return {
    name: `status-bar-${key}`,
    enter: async () => {
      overrides.set("upload_list", () => fixture.uploads);
      overrides.set("cloud_status", () => fixture.cloud);
      await refreshUploads();
      await refreshCloudStatus();
      if (fixture.progress) applyCloudEvent(fixture.progress);
      if (fixture.game) setClientGame(fixture.game);
      await pause();
    },
    leave: async () => {
      if (fixture.progress) {
        applyCloudEvent({
          type: "uploadStateChanged",
          recordingId: fixture.progress.recordingId,
          state: null,
          bytesSent: 0,
          sourceBytes: 0,
        });
      }
      overrides.delete("upload_list");
      overrides.delete("cloud_status");
      await refreshUploads();
      await refreshCloudStatus();
      await restoreClient();
      await pause();
    },
  };
}

const uploadsButton = (word: string) =>
  [...document.querySelectorAll<HTMLButtonElement>("#uploads-view header button")].find(
    (b) => b.textContent?.trim() === word,
  );

export const STATES: State[] = [
  {
    name: "library-empty",
    enter: async () => {
      overrides.set("list_recordings", () => []);
      overrides.set("get_disk_usage", () => ({
        total_bytes: 0,
        recording_count: 0,
        free_bytes: 214_000_000_000,
      }));
      setClientLcu(lcuClosed);
      setClientGame({ state: "Idle", last_finalized: null, recording_elapsed_s: null });
      await refreshLibrary();
      await refreshDiskUsage();
      await pause();
    },
    leave: async () => {
      overrides.delete("list_recordings");
      overrides.delete("get_disk_usage");
      await restoreClient();
      await refreshLibrary();
      await refreshDiskUsage();
      await pause();
    },
  },
  { name: "library-rows", enter: pause },
  {
    name: "review-markers",
    enter: async () => {
      await openReview();
      $<HTMLElement>("#rail-tab-review")?.click();
      await pause();
    },
    leave: closeReview,
    mask: reviewMask,
  },
  {
    // The fixture row whose file the daemon still owes a trim: the page waits.
    name: "review-finishing",
    enter: async () => {
      showView("library");
      await vi.waitFor(() => expect($('#library-view article[data-id="12"]')).not.toBeNull());
      $<HTMLElement>('#library-view article[data-id="12"]')?.click();
      await vi.waitFor(() => expect($(".video-finishing")).not.toBeNull());
      await pause();
    },
    leave: closeReview,
  },
  {
    // The finishing row loads no file, so no error takes the controls away:
    // the bar over the video, with a dot for each event, and the timeline.
    name: "review-controls",
    enter: async () => {
      showView("library");
      await vi.waitFor(() => expect($('#library-view article[data-id="12"]')).not.toBeNull());
      $<HTMLElement>('#library-view article[data-id="12"]')?.click();
      await vi.waitFor(() => expect($(".video-finishing")).not.toBeNull());
      setDuration(1700);
      await vi.waitFor(() => expect(review.shown.length).toBeGreaterThan(0));
      await pause();
    },
    leave: closeReview,
  },
  {
    // The error panel with a path like a real one. The address has no test
    // server's port in it, so the technical line is not masked.
    name: "review-video-error",
    enter: async () => {
      const rows = await call<{ id: number; path: string }[]>("list_recordings");
      const file =
        "C:/Users/FixtureSummoner/AppData/Roaming/gg.kagerec/recordings/2025-08-20_11-02-33_Viego.mp4";
      const windows = file.split("/").join(String.fromCharCode(92));
      const path = `http://asset.localhost/${encodeURIComponent(windows)}`;
      overrides.set("list_recordings", () =>
        rows.map((row) => (row.id === 14 ? { ...row, path } : row)),
      );
      await refreshLibrary();
      await openReview();
    },
    leave: async () => {
      await closeReview();
      overrides.delete("list_recordings");
      await refreshLibrary();
      await pause();
    },
  },
  {
    name: "review-notes",
    enter: async () => {
      await openReview();
      await addNote(240_000, "good", "Clean trade into the first dragon");
      await addNote(1_105_000, "mistake", "Walked up with no vision");
      $<HTMLElement>("#rail-tab-events")?.click();
      await pause();
    },
    leave: closeReview,
    mask: reviewMask,
  },
  {
    name: "review-scoreboard",
    enter: async () => {
      await openReview();
      $<HTMLElement>("#rail-tab-scoreboard")?.click();
      await pause();
    },
    leave: closeReview,
    mask: reviewMask,
  },
  {
    name: "review-key-help",
    enter: async () => {
      await openReview();
      // Not masked: a mask is drawn over the dialog too.
      const error = $<HTMLElement>(".video-error code");
      if (error) error.style.visibility = "hidden";
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "?" }));
      await vi.waitFor(() => expect($("dialog.key-help[open]")).not.toBeNull());
      await pause();
    },
    leave: async () => {
      $<HTMLElement>("dialog.key-help button")?.click();
      await closeReview();
    },
  },
  {
    name: "uploads",
    enter: async () => {
      showView("uploads");
      applyFlightProgress();
      await pause();
    },
    leave: leaveUploads,
  },
  {
    name: "uploads-paused-all",
    enter: async () => {
      showView("uploads");
      applyFlightProgress();
      await pause();
      uploadsButton("Pause all")?.click();
      await vi.waitFor(() => expect(uploadsButton("Resume all")).toBeDefined());
      await pause();
    },
    leave: async () => {
      uploadsButton("Resume all")?.click();
      await vi.waitFor(() => expect(uploadsButton("Pause all")).toBeDefined());
      await leaveUploads();
    },
  },
  {
    // Finished rows with each visibility, an unreadable one, and one with no
    // address, so no Copy link.
    name: "uploads-finished-visibility",
    enter: async () => {
      const done = (id: number, visibility: UploadEntry["visibility"], vodUrl: string | null) => ({
        recordingId: id,
        state: "done" as const,
        reason: "manual" as const,
        queuedAt: 1_764_870_000_000 + id,
        sourceBytes: 800 * 1024 ** 2,
        bytesSent: 800 * 1024 ** 2,
        attempts: 0,
        nextAttemptAt: null,
        lastError: null,
        waiting: null,
        visibility,
        vodUrl,
      });
      const at = (id: number) => `https://kagerec.gg/vod/01JE4W3M7Y8QK2V9T1B6N0R5X${id}`;
      overrides.set("upload_list", () => [
        done(7, "private", at(7)),
        done(6, "shared", at(6)),
        done(5, "public", at(5)),
        done(4, "unknown", at(4)),
        done(3, "private", null),
      ]);
      await refreshUploads();
      showView("uploads");
      await pause();
    },
    leave: async () => {
      overrides.delete("upload_list");
      await refreshUploads();
      await backToLibrary();
    },
  },
  {
    // Nothing in the queue, on a PC that is not linked.
    name: "uploads-empty-unlinked",
    enter: async () => {
      overrides.set("upload_list", () => []);
      overrides.set("cloud_status", () => CLOUD_UNLINKED);
      await refreshUploads();
      await refreshCloudStatus();
      showView("uploads");
      await pause();
    },
    leave: async () => {
      overrides.delete("upload_list");
      overrides.delete("cloud_status");
      await refreshUploads();
      await refreshCloudStatus();
      await backToLibrary();
    },
  },
  {
    // A recording with no upload, with the pointer over its row: the Upload
    // button shows.
    name: "library-row-upload-hover",
    enter: () => {},
    perSize: async () => {
      const row = $<HTMLElement>('#library-view article[data-id="8"]');
      if (!row) throw new Error("no row 8");
      row.scrollIntoView({ block: "center" });
      await frame();
      await userEvent.hover(row);
    },
    leave: async () => {
      await userEvent.unhover(document.body);
      await backToLibrary();
    },
  },
  {
    // The menu of a finished upload that has an address: Copy link is in it.
    name: "library-row-menu-copy-link",
    // A blur closes the menu.
    keepFocus: true,
    enter: () => {},
    perSize: async () => {
      const row = $<HTMLElement>('#library-view article[data-id="7"]');
      if (!row) throw new Error("no row 7");
      row.scrollIntoView({ block: "center" });
      await frame();
      if (!$('#library-view [role="menu"]')) {
        row.querySelector<HTMLButtonElement>('[aria-label="Recording actions"]')?.click();
      }
      await vi.waitFor(() => expect($('#library-view [role="menu"]')).not.toBeNull());
      await pause();
    },
    leave: async () => {
      document.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
      await backToLibrary();
    },
  },
  settings("Appearance"),
  settings("Background & tray"),
  settings("Notifications"),
  settings("Audio"),
  {
    // The saved microphone is not among the active inputs: the picker still
    // shows it, by the name the daemon stored.
    ...settings("Audio"),
    name: "settings-audio-mic-not-connected",
    enter: async () => {
      overrides.set("get_audio_preset", () => ({
        preset: "game_mic",
        mic_device_id: "{0.0.1.00000000}.{9d1f0c52-unplugged}",
        mic_name: "Rode NT-USB",
      }));
      await loadAudioSettings();
      showView("settings");
      await pause();
    },
    leave: async () => {
      overrides.delete("get_audio_preset");
      await loadAudioSettings();
      await backToLibrary();
    },
  },
  settings("Capture"),
  {
    // The Capture check card with a report that has one problem.
    ...settings("Capture"),
    name: "settings-capture-check",
    enter: async () => {
      overrides.set("get_capture_check", () => CAPTURE_CHECK_FIXTURE);
      await loadCaptureCheck();
      showView("settings");
      await pause();
    },
    leave: async () => {
      overrides.delete("get_capture_check");
      await loadCaptureCheck();
      await backToLibrary();
    },
  },
  settings("Storage"),
  settings("Cloud"),
  {
    // The automatic upload card with every policy control in use.
    ...settings("Cloud"),
    name: "settings-cloud-automatic",
    enter: async () => {
      overrides.set("cloud_get_policy", () => ({
        trigger: "everything",
        min_duration_s: 300,
        include_custom: true,
        max_upload_kbps: null,
        metered: "pause",
        audio: "mix",
      }));
      await refreshCloudPolicy();
      showView("settings");
      await pause();
    },
    // The card is below the fold at the small size: bring it into view.
    perSize: async () => {
      await settingsCloudPerSize();
      const card = [...document.querySelectorAll("#settings-view section.card")].find(
        (s) => s.querySelector("h3")?.textContent?.trim() === "Automatic upload",
      );
      if (!card) throw new Error("no automatic upload card");
      card.scrollIntoView({ block: "end" });
      await pause();
    },
    leave: async () => {
      overrides.delete("cloud_get_policy");
      await refreshCloudPolicy();
      await backToLibrary();
    },
  },
  {
    // The Network card with a limit on and the upload choice made.
    ...settings("Cloud"),
    name: "settings-cloud-network",
    enter: async () => {
      overrides.set("cloud_get_policy", () => ({
        trigger: "off",
        min_duration_s: 300,
        include_custom: false,
        max_upload_kbps: 10000,
        metered: "upload",
        audio: "mix",
      }));
      await refreshCloudPolicy();
      showView("settings");
      await pause();
    },
    // The card is further below the fold than Automatic upload at the small
    // size: bring it into view.
    perSize: async () => {
      await settingsCloudPerSize();
      const card = [...document.querySelectorAll("#settings-view section.card")].find(
        (s) => s.querySelector("h3")?.textContent?.trim() === "Network",
      );
      if (!card) throw new Error("no network card");
      card.scrollIntoView({ block: "end" });
      await pause();
    },
    leave: async () => {
      overrides.delete("cloud_get_policy");
      await refreshCloudPolicy();
      await backToLibrary();
    },
  },
  {
    // The Audio card with game audio only chosen.
    ...settings("Cloud"),
    name: "settings-cloud-audio",
    enter: async () => {
      overrides.set("cloud_get_policy", () => ({
        trigger: "off",
        min_duration_s: 300,
        include_custom: false,
        max_upload_kbps: null,
        metered: "pause",
        audio: "game",
      }));
      await refreshCloudPolicy();
      showView("settings");
      await pause();
    },
    // Below the fold at the small size: bring the card into view. The
    // Recording section's own "Audio" card is in the page too, hidden, so the
    // card is found by its row.
    perSize: async () => {
      await settingsCloudPerSize();
      const card = [...document.querySelectorAll("#settings-view section.card")].find((s) =>
        [...s.querySelectorAll("*")].some((e) => e.textContent?.trim() === "Audio uploaded"),
      );
      if (!card) throw new Error("no audio card");
      card.scrollIntoView({ block: "end" });
      await pause();
    },
    leave: async () => {
      overrides.delete("cloud_get_policy");
      await refreshCloudPolicy();
      await backToLibrary();
    },
  },
  {
    // Linked, but the server could not be asked: no plan and no usage.
    ...settings("Cloud"),
    name: "settings-cloud-no-plan",
    enter: async () => {
      overrides.set("cloud_status", () => CLOUD_NO_PLAN);
      await refreshCloudStatus();
      showView("settings");
      await pause();
    },
    leave: restoreCloudStatus,
  },
  {
    // The owner plan: the server's stand-in for no limit.
    ...settings("Cloud"),
    name: "settings-cloud-unlimited",
    enter: async () => {
      overrides.set("cloud_status", () => CLOUD_UNLIMITED);
      await refreshCloudStatus();
      showView("settings");
      await pause();
    },
    leave: restoreCloudStatus,
  },
  {
    ...settings("Cloud"),
    name: "settings-cloud-not-linked",
    enter: async () => {
      overrides.set("cloud_status", () => CLOUD_UNLINKED);
      await refreshCloudStatus();
      showView("settings");
      await pause();
    },
    leave: restoreCloudStatus,
  },
  ...(
    [
      ["waiting", LINK_WAITING],
      ["waiting-offline", { ...LINK_WAITING, unreachable: true }],
      ["expired", { kind: "expired", early: false }],
      ["too-many-devices", { kind: "tooManyDevices" }],
      ["offline", { kind: "unreachable" }],
    ] satisfies [string, LinkState][]
  ).map(([name, link]) => ({
    ...settings("Cloud"),
    name: `settings-cloud-link-${name}`,
    enter: async () => {
      overrides.set("cloud_status", () => CLOUD_UNLINKED);
      overrides.set("cloud_link_status", () => link);
      await refreshCloudStatus();
      await refreshLink();
      showView("settings");
      await pause();
    },
    leave: async () => {
      overrides.set("cloud_link_status", () => ({ kind: "idle" }));
      await refreshLink();
      overrides.delete("cloud_link_status");
      await restoreCloudStatus();
    },
  })),
  {
    // The mock's daemon records with the stub, which no user sees. This is the
    // line a Windows build with a graphics card encoder reports.
    ...settings("Advanced"),
    enter: async () => {
      overrides.set("get_capture_status", () => ({
        active: "own (ready: NVIDIA H.264 Encoder MFT [VEN_10DE])",
        software_encoding: null,
        unavailable: null,
      }));
      await refreshCaptureStatus();
      showView("settings");
      await pause();
    },
    leave: async () => {
      overrides.delete("get_capture_status");
      await refreshCaptureStatus();
      await backToLibrary();
    },
  },
  { ...settings("About"), name: "settings-about-update-offered" },
  {
    name: "objectives",
    enter: async () => {
      showView("objectives");
      await pause();
    },
    leave: backToLibrary,
  },
  {
    ...clientCard(lcuClosed, { state: "Idle", last_finalized: null, recording_elapsed_s: null }),
    name: "client-closed",
  },
  {
    ...clientCard(
      {
        connected: true,
        phase: "ChampSelect",
        summoner: "FixtureSummoner#OCE",
        profile_icon_id: 29,
        error: null,
      },
      { state: "ClientRunning", last_finalized: null, recording_elapsed_s: null },
    ),
    name: "client-champ-select",
  },
  {
    ...clientCard(
      {
        connected: true,
        phase: "InProgress",
        summoner: "FixtureSummoner#OCE",
        profile_icon_id: 29,
        error: null,
      },
      { state: "Recording", last_finalized: null, recording_elapsed_s: 754 },
    ),
    name: "client-recording",
  },
  {
    ...kageCard(() => ({ ...CLOUD_LINKED, display_name: null })),
    name: "client-kage-unnamed",
  },
  { ...kageCard(() => CLOUD_UNLINKED), name: "client-kage-not-linked" },
  barState("done"),
  barState("uploading"),
  barState("paused-game"),
  barState("retrying"),
  barState("failed"),
  barState("storage-full"),
  barState("not-linked"),
  barState("paused-user"),
  barState("paused-metered"),
  barState("hidden"),
  {
    // The mock's own queue, with the popover open over the library.
    name: "status-bar-queue",
    enter: async () => {
      applyFlightProgress();
      $<HTMLElement>(".upload-line")?.click();
      await pause();
    },
    leave: async () => {
      $<HTMLElement>(".upload-line")?.click();
      await leaveUploads();
    },
  },
  {
    name: "toast-info",
    enter: () => {},
    perSize: () => toast("Rescanned the recordings folder: nothing new."),
    leave: () => clearToast(),
  },
  {
    name: "toast-error",
    enter: () => {},
    perSize: () => toast("Couldn't delete the recording: the file is in use.", "error"),
    leave: () => clearToast(),
  },
  // Last: the click moves the pointer, and a state after this one would show
  // the row under it hovered.
  {
    // The open list of a Select, which is not in DESIGN.md. Opened once per
    // size: a second click on an open select closes it.
    ...settings("Background"),
    name: "settings-close-button-open",
    keepFocus: true,
    perSize: async () => {
      await settingsBackgroundPerSize();
      const select = $<HTMLSelectElement>('select[aria-label="Close button"]');
      if (!select) throw new Error("no Close button select");
      if (select.matches(":open")) {
        await userEvent.keyboard("{Escape}");
        await pause();
      }
      await userEvent.click(select);
      await pause();
      if (!select.matches(":open")) throw new Error("the Close button list did not open");
    },
    leave: async () => {
      await userEvent.keyboard("{Escape}");
      await backToLibrary();
    },
  },
];
