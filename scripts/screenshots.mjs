// Rewrites every image in `screenshots/` (`just screenshots`).
//
// Linux only: fonts and rasterisation differ between systems, so an image made
// on Windows or macOS would never match the committed ones. The old images are
// deleted first, so those of a renamed or removed state do not linger.

import { spawnSync } from "node:child_process";
import { readdirSync, rmSync } from "node:fs";
import path from "node:path";

if (process.platform !== "linux") {
  console.error(
    "The screenshots are made and compared on Linux only: fonts differ between systems, so an image made on Windows or macOS is never committed.",
  );
  process.exit(1);
}

const dir = path.join(import.meta.dirname, "..", "screenshots");
for (const file of readdirSync(dir)) {
  if (file.endsWith(".png")) rmSync(path.join(dir, file));
}

const vitest = path.join(import.meta.dirname, "..", "node_modules", "vitest", "vitest.mjs");
const run = spawnSync(
  process.execPath,
  [vitest, "run", "--config", "vitest.screenshots.config.ts", "--update"],
  { stdio: "inherit", cwd: path.join(import.meta.dirname, "..") },
);
process.exit(run.status ?? 1);
