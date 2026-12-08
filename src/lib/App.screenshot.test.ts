import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import regular from "../../fixtures/fonts/selawk.woff2?url";
import { call } from "../bridge";
import { useLayoutFonts } from "../layout-fonts";
import { loadPrefs } from "../prefs";
import { initRouting, mountApp, showView } from "../router";
import { applyThemePref, initTheme } from "../theme";
import App from "./App.svelte";
import { client, setClientGame, setClientLcu } from "./stores/client.svelte";
import { initDaemonStatus, whenDaemonReachable } from "./stores/daemon.svelte";
import { addNote } from "./stores/gameReview.svelte";
import { applyDefaultSort, refreshDiskUsage, refreshLibrary } from "./stores/library.svelte";
import { review, setDuration } from "./stores/review.svelte";
import { loadAudioSettings, syncFromPrefs } from "./stores/settings.svelte";
import { initStatus, stopStatusPolling } from "./stores/status.svelte";
import { clearToast, toast } from "./stores/toast.svelte";
import { refreshUpdateStatus } from "./stores/update.svelte";
import { mockTransport } from "./transport/mock";
import "./styles/app.css";

/**
 * The screenshot suite (R1-01): the whole window, every view, at its smallest
 * and at a wide size, compared with the PNGs in `screenshots/`.
 *
 * **Linux only.** Fonts and rasterisation differ between systems, so an image
 * made on Windows or macOS would never match, and is never committed. The
 * config refuses to load anywhere else. `just screenshots` rewrites the
 * images; `just test-screenshots` (part of `just check` on Linux) compares.
 *
 * **What is mounted.** `App.svelte` over the mock transport, booted the way
 * `main.ts` boots it, minus the Tauri `listen` calls and the status poll's
 * timers. If `main.ts` changes, change `boot` below with it.
 *
 * **Dark theme only.** The light theme is not recorded: it is going.
 *
 * **What is fixed.** The clock (`Date` only, so Svelte's and the toast's timers
 * keep running); the locale, time zone and colour scheme (the config); motion
 * (a style block below, over the context's `reducedMotion`); fonts (the
 * config's fontconfig file gives Chromium no font of its own, so every glyph is
 * Selawik, and the three names `--font-mono` lists are aliased to it here);
 * ids (the window draws none, and the mock's counter starts afresh with the
 * file); the art (`resolve_icons`, which the mock lacks, is answered with flat
 * placeholder tiles); and the pointer (nothing is clicked except through the
 * DOM, so no hover state carries over).
 *
 * **Two states the task names have no counterpart.** "A library row with a
 * missing file": `db::reconcile` removes a row whose file is gone and no row
 * field marks one. The window shows an unreachable file only as the review
 * page's `.video-error` panel, and the browser has no recording to play, so
 * that panel is in both `review-*` images. "The setup state": there is no setup
 * view. Its nearest state is a first launch, which `library-empty` captures.
 *
 * **The review's duration is set here.** No file plays, so the store's duration
 * would stay 0 and the timeline would draw nothing. `setDuration` is the
 * store's own setter, given the row's own length. The recording opened is
 * id 14, the first row in the default sort.
 *
 * **Identical images.** At 1920x1080 `settings-advanced` and
 * `settings-about-update-offered` are the same file: both sections fit, so the
 * scroll clamps to the same maximum. They are kept so each section has an
 * image at each size.
 *
 * Every image carries the settings button's dot, because the mock offers an
 * update by default.
 *
 * To add a state, add an entry to `STATES`; its images appear with
 * `just screenshots`.
 */

const SIZES: [number, number][] = [
  [960, 640],
  [1920, 1080],
];
const NOW = Date.parse("2025-08-20T12:00:00Z");

const frame = () => new Promise<void>((r) => requestAnimationFrame(() => r()));
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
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

async function pause() {
  await frame();
  await frame();
  await sleep(150);
}

async function boot() {
  vi.useFakeTimers({ toFake: ["Date"], now: NOW });
  answerFromTheSuite();
  localStorage.clear();

  const style = document.createElement("style");
  style.textContent = [
    "*,*::before,*::after{animation:none !important;transition:none !important;caret-color:transparent !important}",
    // `--font-mono` names three families and no system font is visible, so
    // mono text is drawn in Selawik.
    ...["SF Mono", "Cascadia Mono", "Segoe UI Mono"].map(
      (family) => `@font-face{font-family:"${family}";src:url("${regular}") format("woff2")}`,
    ),
  ].join("\n");
  document.head.append(style);
  await useLayoutFonts();
  await document.fonts.load('14px "SF Mono"');

  const host = document.createElement("div");
  host.id = "app-root";
  document.body.append(host);

  // Mirrors `main.ts`.
  initTheme();
  initDaemonStatus();
  void refreshUpdateStatus();
  initRouting();
  mountApp(App, host);
  whenDaemonReachable(() => {
    void refreshLibrary();
    void refreshDiskUsage();
    void loadPrefs().then((prefs) => {
      applyThemePref(prefs.theme);
      syncFromPrefs();
      applyDefaultSort(prefs.defaultSort);
    });
  });

  // One poll's worth, the real one, so About reads what `npm run dev` shows.
  initStatus();
  await vi.waitFor(() => expect(client.game).not.toBeNull());
  stopStatusPolling();

  await vi.waitFor(() => expect($("#library-view article")).not.toBeNull());
  await pause();
}

// --- States -----------------------------------------------------------------

interface State {
  name: string;
  enter: () => Promise<void> | void;
  /** Run before each size, for what has a timer of its own. */
  perSize?: () => Promise<void> | void;
  leave?: () => Promise<void> | void;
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
    // After each resize: the offset that puts a heading at the top depends on
    // the layout, so one worked out at the previous size is wrong at this one.
    perSize: async () => {
      const scroll = $(".app-scroll");
      const title = [...document.querySelectorAll("#settings-view h3")].find(
        (h) => h.textContent?.trim() === heading,
      );
      if (!scroll || !title) throw new Error(`no settings section ${heading}`);
      scroll.scrollTop = 0;
      scroll.scrollTop =
        title.getBoundingClientRect().top - scroll.getBoundingClientRect().top + scroll.scrollTop;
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

const STATES: State[] = [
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
  { name: "review-markers", enter: openReview, leave: closeReview, mask: reviewMask },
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
  settings("Storage"),
  settings("Advanced"),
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
];

describe("every view", () => {
  beforeAll(boot, 60_000);
  afterAll(() => {
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  for (const state of STATES) {
    it(state.name, async () => {
      await state.enter();
      for (const [width, height] of SIZES) {
        await page.viewport(width, height);
        state.perSize?.();
        await pause();
        (document.activeElement as HTMLElement | null)?.blur();
        const mask = (state.mask?.() ?? []).map((el) => page.elementLocator(el));
        await expect
          .element(page.elementLocator(document.body))
          .toMatchScreenshot(`${state.name}-${width}x${height}`, { screenshotOptions: { mask } });
      }
      await state.leave?.();
    }, 60_000);
  }
});
