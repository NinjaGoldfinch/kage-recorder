import path from "node:path";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import tailwindcss from "@tailwindcss/vite";
import { playwright } from "@vitest/browser-playwright";
import { defineConfig } from "vitest/config";

/**
 * The screenshot suite: every view of the window, compared with the PNGs in
 * `screenshots/`.
 *
 * Linux only. Fonts and rasterisation differ between systems, so an image made
 * on Windows or macOS would never match one made here, and is never committed.
 * `just screenshots` rewrites the images; `just test-screenshots` compares.
 *
 * A config of its own, like the layout gate's, so that `npx vitest run` keeps
 * needing no browser.
 */
if (process.platform !== "linux") {
  throw new Error(
    "The screenshots are made and compared on Linux only: fonts differ between systems, so an image made on Windows or macOS is never committed.",
  );
}

const root = import.meta.dirname;

export default defineConfig({
  plugins: [svelte(), tailwindcss()],

  define: {
    // Fixed, not the package's version: the title bar draws it in every image,
    // so a release would otherwise change them all.
    __APP_VERSION__: JSON.stringify("0.1.0"),
  },

  // Found on the first run otherwise, and Vite then reloads the test.
  optimizeDeps: { include: ["@tauri-apps/api/window"] },

  test: {
    include: ["src/**/*.screenshot.test.ts"],
    // Two files drive one viewport each; run them one after the other.
    fileParallelism: false,
    browser: {
      enabled: true,
      headless: true,
      provider: playwright({
        launchOptions: {
          // Chromium reads this file and nothing else for its fonts.
          env: {
            ...process.env,
            FONTCONFIG_FILE: path.join(root, "fixtures", "fonts", "screenshots.fonts.conf"),
          },
          args: ["--font-render-hinting=none", "--disable-lcd-text", "--force-color-profile=srgb"],
        },
        contextOptions: {
          locale: "en-GB",
          timezoneId: "UTC",
          colorScheme: "dark",
          reducedMotion: "reduce",
          deviceScaleFactor: 1,
        },
      }),
      instances: [{ browser: "chromium" }],
      // Larger than the largest image, so a viewport is never clamped.
      viewport: { width: 1920, height: 1080 },
      expect: {
        toMatchScreenshot: {
          // One folder, no browser or platform suffix: only Linux makes them.
          resolveScreenshotPath: ({ root: base, arg, ext }) =>
            path.join(base, "screenshots", `${arg}${ext}`),
          comparatorName: "pixelmatch",
          // No allowed mismatched pixels: any pixel outside pixelmatch's
          // per-pixel tolerance fails.
          comparatorOptions: { threshold: 0.1, includeAA: false },
        },
      },
    },
  },
});
