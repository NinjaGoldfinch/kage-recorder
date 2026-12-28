// Drives the player in the app's own WebView2 window, over its debugging port.
//
// Started by scripts/player-webview2.ps1, which starts the app with
// KAGE_WEBVIEW2_DEBUG_PORT set and stops it afterwards. Playing, leaving,
// reopening, and pausing while the window is minimised or hidden are asserted.
// What WebView2 does with a queued `pause` event, and whether the controls hide
// while playing, are recorded and printed, never asserted.
//
//   node scripts/player-webview2.mjs <port> <app process id> <output folder>

import { execFile } from "node:child_process";
import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { promisify } from "node:util";
import { chromium } from "playwright";
import { awayReport, moving, pauseLine } from "./player-report.mjs";

const [port, appPid, folder] = process.argv.slice(2);
if (!port || !appPid || !folder) {
  console.error("usage: node scripts/player-webview2.mjs <port> <process id> <folder>");
  process.exit(2);
}

/** `HIDE_AFTER_MS` in src/lib/review/idle.ts, and a margin for a slow runner. */
const IDLE_MS = 2000 + 1500;
const CALL_MS = 15_000;
const PLAY = '.player-overlay [title="Play (Space)"]';

const diagnosis = { failed: null, addresses: [], version: null, errors: [] };

mkdirSync(folder, { recursive: true });
const consoleLog = path.join(folder, "page-console.log");
writeFileSync(consoleLog, "");

// Written as it changes, so that the harness still has it after killing a hang.
const save = () =>
  writeFileSync(path.join(folder, "diagnosis.json"), JSON.stringify(diagnosis, null, 2));

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const ok = (message) => console.log(`ok: ${message}`);

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

/** `promise`, or an error naming `what` after `ms`. */
function bounded(promise, what, ms = CALL_MS) {
  let timer;
  const late = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`${what}: no answer in ${ms} ms`)), ms);
  });
  return Promise.race([promise, late]).finally(() => clearTimeout(timer));
}

// Polled from here rather than with `waitForFunction`, which waits on animation
// frames that a hidden window may never draw.
async function until(what, check, ms = 30_000) {
  const deadline = Date.now() + ms;
  let last;
  for (;;) {
    try {
      const value = await bounded(Promise.resolve(check()), what);
      if (value) return value;
    } catch (err) {
      last = err;
    }
    if (Date.now() > deadline) {
      throw new Error(`timed out after ${ms} ms: ${what}${last ? ` (${last.message})` : ""}`);
    }
    await sleep(200);
  }
}

let page;
const inPage = (what, fn, arg) => bounded(page.evaluate(fn, arg), what);

// `args` defaults to an empty object: `rpc_call` requires the key, and one that
// is undefined is dropped from the call.
const rpc = (command, args = {}) =>
  inPage(
    command,
    ([name, value]) => window.__TAURI__.core.invoke("rpc_call", { command: name, args: value }),
    [command, args],
  );

const sample = () =>
  inPage("reading the video", () => {
    const v = document.querySelector("#review-video");
    return {
      visibility: document.visibilityState,
      paused: v.paused,
      ended: v.ended,
      currentTime: v.currentTime,
      duration: v.duration,
      readyState: v.readyState,
      error: v.error ? `${v.error.code} ${v.error.message}` : null,
      panel: document.querySelector(".video-error")?.textContent ?? null,
    };
  });

// Clicked through the DOM: a pointer or focus left on the controls would keep
// them drawn, and the idle check would pass for the wrong reason.
const click = (selector) =>
  inPage(
    `clicking ${selector}`,
    (s) => {
      const el = document.querySelector(s);
      if (!el) throw new Error(`nothing matches ${s}`);
      el.click();
    },
    selector,
  );

const controls = () =>
  inPage("reading the controls", () => {
    const overlay = document.querySelector(".player-overlay");
    return overlay
      ? {
          shown: overlay.dataset.shown,
          opacity: getComputedStyle(overlay).opacity,
          pointerOver: overlay.matches(":hover"),
          focusInside: overlay.contains(document.activeElement),
        }
      : null;
  });

/** Presses Play and waits until the time moves. */
async function play(what) {
  await click(PLAY);
  return until(`${what} to play`, async () => {
    const first = await sample();
    await sleep(500);
    const second = await sample();
    assert(!second.error && !second.panel, `video error: ${second.error ?? second.panel}`);
    return moving(first, second) ? [first, second] : null;
  });
}

/** Checks it is still playing and leaves in the same call, so that six seconds
 *  of file cannot run out in between. Returns once the file is unloaded. */
async function leaveWhilePlaying() {
  await inPage("leaving the review", () => {
    const v = document.querySelector("#review-video");
    if (v.ended) throw new Error("the recording had ended before we could leave it");
    if (v.paused) throw new Error("the video was paused when we came to leave it");
    window.__kageEvents = [];
    for (const name of ["pause", "emptied"]) {
      v.addEventListener(name, () => window.__kageEvents.push(name), { once: true });
    }
    document.querySelector(".back-btn").click();
  });
  await until("the file to be unloaded", () =>
    inPage("reading the events", () => window.__kageEvents.includes("emptied")),
  );
  await sleep(300);
  return inPage("reading the events", () => window.__kageEvents);
}

const openRecording = async (id) => {
  await click(`.vod-row[data-id="${id}"]`);
  await until(`recording ${id} to load`, async () => {
    const s = await sample();
    assert(!s.error && !s.panel, `video error: ${s.error ?? s.panel}`);
    return s.readyState >= 2;
  });
};

async function assertReopened(what) {
  const s = await sample();
  assert(s.paused, `${what}: the video is not paused`);
  assert(
    await inPage("finding Play", (sel) => !!document.querySelector(sel), PLAY),
    `${what}: no Play`,
  );
  await sleep(IDLE_MS);
  const drawn = await controls();
  assert(
    drawn?.shown === "true" && drawn.opacity === "1",
    `${what}: the controls are not drawn after the idle delay (${JSON.stringify(drawn)})`,
  );
  assert((await sample()).paused, `${what}: the video started by itself`);
  ok(`${what}: Play, video paused, controls drawn after the idle delay`);
}

const windowState = async (restore) => {
  const args = ["-NoProfile", "-File", "scripts/window-state.ps1", "-ProcessId", appPid];
  if (restore) args.push("-Restore");
  const { stdout } = await promisify(execFile)("pwsh", args, { timeout: 30_000 });
  const [state, front] = stdout.trim().split(" ");
  return { state, foreground: front === "foreground" };
};

async function connect() {
  const url = `http://127.0.0.1:${port}`;
  const version = await until(
    `WebView2's debugging port ${port}`,
    async () => {
      const response = await fetch(`${url}/json/version`, { signal: AbortSignal.timeout(2000) });
      return response.ok ? (await response.json()).Browser : null;
    },
    60_000,
  );
  diagnosis.version = version;
  save();
  console.log(`WebView2 ${version} on port ${port}`);

  // `noDefaults`: Playwright otherwise turns on focus emulation, which holds a
  // page visible, and the checks of a window that is away would be false.
  const browser = await bounded(
    chromium.connectOverCDP(url, { noDefaults: true }),
    "connecting over CDP",
    30_000,
  );

  // The port can answer before the main window's page exists.
  return until("the app's own page (tauri.localhost)", () => {
    const pages = browser.contexts().flatMap((context) => context.pages());
    diagnosis.addresses = pages.map((p) => p.url());
    save();
    return pages.find((p) => new URL(p.url()).hostname === "tauri.localhost");
  });
}

function watch(target) {
  const note = (line, isError) => {
    appendFileSync(consoleLog, `${new Date().toISOString()} ${line}\n`);
    if (!isError) return;
    diagnosis.errors = [...diagnosis.errors, line].slice(-10);
    save();
  };
  target.on("console", (m) => note(`${m.type()}: ${m.text()}`, m.type() === "error"));
  target.on("pageerror", (err) => note(`pageerror: ${err.message}`, true));
}

async function seed() {
  await until(
    "the window to reach a daemon",
    () =>
      inPage("rpc_health", async () => {
        const health = await window.__TAURI__?.core.invoke("rpc_health");
        return health?.state === "connected";
      }),
    60_000,
  );
  const report = await rpc("dev_seed_library", {
    spec: {
      count: 2,
      duration_min_s: 6,
      duration_max_s: 6,
      markers_min: 0,
      markers_max: 0,
      samples: false,
      file_bytes: 0,
      use_sample_mp4: true,
      spread_days: 1,
      pinned_every: 0,
      messy: false,
      seed: Date.now() % 1_000_000_000,
    },
  });
  seeded.push(...report.recording_ids);
  assert(seeded.length === 2, `seeded ${seeded.length} recordings, not 2`);
  assert(report.used_sample_mp4, "the seed did not use fixtures/sample.mp4");

  // Seeding sends `library-changed`, which the window may not be listening for
  // yet, so it is loaded again rather than relied on to have heard it.
  await bounded(page.reload(), "reloading the page", 30_000);
  await until("both seeded rows", () =>
    inPage(
      "finding the rows",
      (ids) => ids.every((id) => document.querySelector(`.vod-row[data-id="${id}"]`)),
      seeded,
    ),
  );
  ok(`seeded recordings ${seeded.join(" and ")} from fixtures/sample.mp4`);
}

async function playAndLeave([a, b]) {
  await openRecording(a);
  const [first, second] = await play(`recording ${a}`);
  ok(
    `recording ${a} plays (${first.currentTime.toFixed(2)} s to ` +
      `${second.currentTime.toFixed(2)} s), no video error`,
  );

  // Slowed, or the file would end before the controls had time to hide. The
  // player keeps the rate for the next recording too.
  await inPage("slowing playback", () => {
    document.querySelector("#review-video").playbackRate = 0.25;
  });
  console.log("recorded: playback rate set to 0.25 for the leaving checks");
  let hid = false;
  try {
    await until(
      "the controls to hide",
      async () => (await controls())?.shown === "false",
      IDLE_MS + 2000,
    );
    hid = true;
  } catch {
    // Recorded below: it says whether the later idle checks could have failed.
  }
  console.log(`recorded: controls hid while playing: ${hid ? "yes" : "no"}`);
  if (!hid) console.log(`recorded: controls while playing: ${JSON.stringify(await controls())}`);

  console.log(pauseLine(await leaveWhilePlaying()));

  await openRecording(b);
  await assertReopened(`recording ${b} after leaving ${a}`);

  await play(`recording ${b}`);
  await leaveWhilePlaying();
  await openRecording(b);
  await assertReopened(`recording ${b} after leaving ${b}`);
}

// One listener that runs before the player's and one that runs after it, so
// that `awayReport` can tell who paused the video.
const listenForChanges = () =>
  inPage("listening for visibilitychange", () => {
    const note = (at) => () => {
      const { paused } = document.querySelector("#review-video");
      window.__kageChanges.push({ at, visibility: document.visibilityState, paused });
    };
    window.__kageChanges = [];
    window.addEventListener("visibilitychange", note("first"), true);
    document.addEventListener("visibilitychange", note("last"));
  });

// Focused and then clicked as a pointer would (`detail` 1), which is what leaves
// a window button holding the focus unless it lets go.
const pressWindowButton = (label) =>
  inPage(
    `pressing ${label}`,
    (name) => {
      const button = document.querySelector(`.window-controls [aria-label="${name}"]`);
      if (!button) throw new Error(`no ${name} button`);
      button.focus();
      button.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
    },
    label,
  );

const showWindow = () =>
  inPage("dev_show_window", () => window.__TAURI__.core.invoke("dev_show_window"));

const pageSize = () =>
  inPage("reading the page size", () => ({
    width: window.innerWidth,
    height: window.innerHeight,
  }));

const twice = async () => {
  await sleep(2000);
  const first = await sample();
  await sleep(2000);
  return [first, await sample()];
};

const waitForWindow = (wanted) =>
  until(`the window to be ${wanted}`, async () => {
    const now = await windowState();
    return now.state === wanted ? now : null;
  });

/** Sends the window away by `leave`, brings it back by `comeBack`, and checks
 *  what the page and the video did. */
async function awayAndBack({ label, button, state, leave, comeBack }) {
  await inPage("starting the video again", () => {
    const v = document.querySelector("#review-video");
    // The trip before this one leaves it playing, and `play` needs the Play
    // button, which is drawn again only once the `pause` event has arrived.
    v.pause();
    v.currentTime = 0;
    v.playbackRate = 0.1;
    window.__kageChanges = [];
  });
  console.log(`recorded: playback rate set to 0.1 for the check of a window ${label}`);
  await until("the Play button", () =>
    inPage("finding Play", (sel) => !!document.querySelector(sel), PLAY),
  );
  await play(`the recording, before being ${label}`);

  const before = await sample();
  const sizeBefore = await pageSize();
  await leave();
  await waitForWindow(state);
  const away = await twice();
  assert((await windowState()).state === state, `the window did not stay ${state}`);

  await comeBack();
  await waitForWindow("normal");
  const back = await twice();
  const changes = await inPage("reading the changes", () => window.__kageChanges);
  const sizes = { before: sizeBefore, after: await pageSize() };

  const report = awayReport(label, { before, away, back, changes, sizes });
  for (const line of report.lines) console.log(line);
  assert(!report.failure, report.failure);

  await inPage(
    "drawing a frame",
    () => new Promise((resolve) => requestAnimationFrame(() => resolve())),
  );
  assert(
    await inPage(
      "reading the focus",
      (name) => document.activeElement?.getAttribute("aria-label") !== name,
      button,
    ),
    `${label}: the ${button} button still has the focus, so Space would press it`,
  );
  if ((await windowState()).foreground) {
    await until("the page to have the focus", () =>
      inPage("asking for the focus", () => document.hasFocus()),
    );
    ok(`${label}: the page has the focus again`);
  } else {
    console.log(`recorded: ${label}: the window is not in the foreground, focus not checked`);
  }
  ok(`${label}: the page hid, the player paused, and it resumed on return`);
}

/** The close action as it was before this run changed it. */
let closeActionBefore;

async function minimiseAndClose() {
  await listenForChanges();

  await awayAndBack({
    label: "minimised",
    button: "Minimise",
    state: "minimised",
    leave: () => pressWindowButton("Minimise"),
    comeBack: () => windowState(true),
  });

  closeActionBefore = (await rpc("get_ui_prefs")).closeAction ?? "";
  await rpc("set_ui_pref", { key: "closeAction", value: "hide" });
  await awayAndBack({
    label: "hidden by the close button",
    button: "Close",
    state: "hidden",
    leave: () => pressWindowButton("Close"),
    comeBack: showWindow,
  });
}

const seeded = [];

/** Puts the close action back, and deletes only what this run seeded, so a run
 *  by hand keeps the rest. */
async function cleanUp() {
  if (closeActionBefore !== undefined) {
    try {
      // An empty value reads as the default, as an unset one does.
      await rpc("set_ui_pref", { key: "closeAction", value: closeActionBefore });
    } catch (err) {
      console.log(`could not put the close action back: ${err.message}`);
    }
  }
  if (!seeded.length) return;
  try {
    await inPage("leaving the review", () => {
      if (document.querySelector("#review-video")?.getAttribute("src")) {
        document.querySelector(".back-btn").click();
      }
    });
    for (const id of seeded) await rpc("delete_recording", { recordingId: id });
  } catch (err) {
    console.log(`could not delete the seeded recordings: ${err.message}`);
  }
}

try {
  page = await connect();
  watch(page);
  ok(`the page is the app's own (${page.url()})`);
  await seed();
  await playAndLeave(seeded);
  await minimiseAndClose();
  await cleanUp();
} catch (err) {
  diagnosis.failed = err.message;
  console.log(`FAIL: ${err.message}`);
  if (page) {
    try {
      // A hidden or minimised window draws nothing to photograph.
      await showWindow();
      await windowState(true);
    } catch (restoreError) {
      console.log(`could not restore the window: ${restoreError.message}`);
    }
    try {
      await bounded(page.screenshot({ path: path.join(folder, "page.png") }), "screenshot");
    } catch (shotError) {
      console.log(`no page screenshot: ${shotError.message}`);
    }
    await cleanUp();
  }
}

save();
// Leaves the app running: the harness stops it, and closing over CDP is not
// needed for that.
process.exit(diagnosis.failed ? 1 : 0);
