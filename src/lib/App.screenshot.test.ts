import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { boot, pause, SIZES, STATES } from "../screenshot-states";
import "./styles/main.css";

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
 * timers. The boot, the states and the sizes are in `../screenshot-states.ts`,
 * which the token test shares.
 *
 * **One theme.** There is only the dark one, so each state is recorded once.
 *
 * **What is fixed.** The clock (`Date` only, so Svelte's and the toast's timers
 * keep running); the locale, time zone and colour scheme (the config); motion
 * (a style block below, over the context's `reducedMotion`); fonts (the
 * config's fontconfig file gives Chromium no font of its own, so every glyph is
 * IBM Plex, bundled by `main.css`);
 * ids (the window draws none, and the mock's counter starts afresh with the
 * file); the art (`resolve_icons`, which the mock lacks, is answered with flat
 * placeholder tiles); and the pointer (nothing is clicked except through the
 * DOM, and only `library-row-upload-hover` moves it, then moves it away, so no
 * hover state carries over).
 *
 * **Two states the task names have no counterpart.** "A library row with a
 * missing file": `db::reconcile` removes a row whose file is gone and no row
 * field marks one. The window shows an unreachable file only as the review
 * page's `.video-error` panel, and the browser has no recording to play, so
 * that panel is in every image of an open review whose file the page loads, and
 * `review-video-error` draws it with a path like a real one. The panel takes the
 * player's controls away, so `review-controls` opens the recording still being
 * finished, which loads no file, to draw them. "The setup state": there is no setup
 * view. Its nearest state is a first launch, which `library-empty` captures.
 *
 * **The review's duration is set here.** No file plays, so the store's duration
 * would stay 0 and the timeline would draw nothing. `setDuration` is the
 * store's own setter, given the row's own length. The recording opened is
 * id 14, the first row in the default sort.
 *
 * Every image carries the settings button's dot, because the mock offers an
 * update by default.
 *
 * To add a state, add an entry to `STATES` there; its images appear with
 * `just screenshots`.
 */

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
        await state.perSize?.();
        await pause();
        // An open select list is closed by a blur, so a state that shows one
        // keeps its focus.
        if (!state.keepFocus) (document.activeElement as HTMLElement | null)?.blur();
        const mask = (state.mask?.() ?? []).map((el) => page.elementLocator(el));
        await expect
          .element(page.elementLocator(document.body))
          .toMatchScreenshot(`${state.name}-${width}x${height}`, { screenshotOptions: { mask } });
      }
      await state.leave?.();
    }, 60_000);
  }
});
