/**
 * Everything the settings view reads that is not a preference - WS4 task 4.4.
 *
 * Preferences have their own module (`prefs.ts`) and their own cache, and this
 * does not duplicate them: `prefsState` below is a reactive mirror that the
 * controls bind to, and every write still goes through `savePref` so the
 * localStorage cache the boot script reads stays in step.
 *
 * What is held here is the half that comes from the backend and can change
 * without anyone touching a control: the registry's autostart entry, the audio
 * preset the recorder will actually use, the capture status, the retention
 * policy, the recordings folder, and the version.
 */

import { call } from "../../bridge";
import { DEFAULT_PREFS, getPrefs, type NotifyPrefKey, type Prefs, savePref } from "../../prefs";
import type {
  AudioInputDevice,
  AudioPreset,
  AudioPresetKey,
  AutostartStatus,
  BackfillReport,
  EnforcementReport,
  RetentionPolicy,
} from "../../types";
import type { CaptureCheckOutcome, CaptureCheckReport, CaptureStatus } from "../contract/types";
import { knownPreset, presetFor, usesMic } from "../settings/audio";
import { backfillSummary } from "../settings/backfill";
import {
  formToPolicy,
  limitsAnything,
  policyToForm,
  previewMessage,
  type RetentionForm,
  savedMessage,
} from "../settings/retention";
import { refreshDiskUsage, refreshLibrary } from "./library.svelte";
import { toast } from "./toast.svelte";

// --- Preferences, mirrored -------------------------------------------------

/**
 * A reactive copy of `getPrefs()`.
 *
 * `prefs.ts` resolves from SQLite a beat after first paint and holds the
 * answer in a plain object, which nothing can subscribe to. `syncFromPrefs`
 * copies it in once it lands, the same moment `settings.ts` used to re-apply
 * every control by hand.
 */
const prefsState = $state<Prefs>({ ...DEFAULT_PREFS });

export function syncFromPrefs() {
  Object.assign(prefsState, getPrefs());
}

/**
 * Writes a preference and mirrors it, in that order.
 *
 * Fire-and-forget by design for everything here: these decide what Rust does
 * next time it reads SQLite, and it re-reads on every use, so a slow write
 * cannot desync anything. The audio preset is the exception and does not go
 * through this.
 */
export function setPref<K extends keyof Prefs>(key: K, value: Prefs[K]) {
  prefsState[key] = value;
  savePref(key, value);
}

export function resetNotices() {
  // Blanked rather than deleted: `set_ui_pref` only writes, and Rust treats an
  // empty value as "not yet shown".
  setPref("notice.closeToTray.seen", "");
  toast("One-time notices will show again.");
}

/** The three per-event switches the master switch gates in Rust. */
export const NOTIFY_KEYS: readonly NotifyPrefKey[] = [
  "notifyRecordingStarted",
  "notifyRecordingFinished",
  "notifyRecordingFailed",
];

// --- Backend-owned state ---------------------------------------------------

let autostart = $state<AutostartStatus | null>(null);
let autostartError = $state<string | null>(null);
let autostartBusy = $state(false);

let audioPreset = $state<AudioPresetKey>("game");
let micDeviceId = $state("");
/** The saved microphone's friendly name, as the daemon stored it. */
let micName = $state<string | null>(null);
let micDevices = $state<AudioInputDevice[]>([]);

let captureStatus = $state<CaptureStatus | null>(null);
let captureStatusError = $state<string | null>(null);

let captureCheck = $state<CaptureCheckReport | null>(null);
let captureCheckBusy = $state(false);
let captureCheckRefusal = $state<string | null>(null);
let captureCheckError = $state<string | null>(null);

let retention = $state<RetentionForm>({
  sizeEnabled: false,
  sizeGb: "",
  ageEnabled: false,
  ageDays: "",
});
let retentionStatus = $state("");
let retentionPreview = $state<string | null>(null);
let retentionReport = $state<string | null>(null);

let recordingsDir = $state<string | null>(null);
let backfillReport = $state<string | null>(null);
let backfillBusy = $state(false);

export const settings = {
  get prefs() {
    return prefsState;
  },
  get autostart() {
    return autostart;
  },
  get autostartError() {
    return autostartError;
  },
  get autostartBusy() {
    return autostartBusy;
  },
  get audioPreset() {
    return audioPreset;
  },
  get micDeviceId() {
    return micDeviceId;
  },
  get micName() {
    return micName;
  },
  get micDevices() {
    return micDevices;
  },
  /** Whether the device picker should be usable for the current preset. */
  get micEnabled() {
    return usesMic(audioPreset);
  },
  get captureStatus() {
    return captureStatus;
  },
  get captureStatusError() {
    return captureStatusError;
  },
  get captureCheck() {
    return captureCheck;
  },
  get captureCheckBusy() {
    return captureCheckBusy;
  },
  get captureCheckRefusal() {
    return captureCheckRefusal;
  },
  get captureCheckError() {
    return captureCheckError;
  },
  get retention() {
    return retention;
  },
  get retentionStatus() {
    return retentionStatus;
  },
  get retentionPreview() {
    return retentionPreview;
  },
  get retentionReport() {
    return retentionReport;
  },
  get recordingsDir() {
    return recordingsDir;
  },
  get backfillReport() {
    return backfillReport;
  },
  get backfillBusy() {
    return backfillBusy;
  },
  get version() {
    return __APP_VERSION__;
  },
};

// --- Start on login --------------------------------------------------------

/**
 * The one setting that is not a preference: the registry entry is the source
 * of truth (Rust's `get_autostart` says why), so the checkbox is filled in
 * from the backend rather than from the cached `Prefs`.
 */
export async function loadAutostart(): Promise<void> {
  try {
    autostart = await call<AutostartStatus>("get_autostart");
    autostartError = null;
  } catch (err) {
    // A readable failure, not a silent one: the user is looking at a checkbox
    // whose state we could not determine, and leaving it unticked would claim
    // the app does not start on login.
    console.error("Failed to read the start-on-login setting", err);
    autostart = null;
    autostartError = `Couldn't read this setting: ${err}`;
  }
}

export async function setAutostart(enabled: boolean): Promise<void> {
  autostartBusy = true;
  try {
    // **The returned status is what the platform says afterwards**, which is
    // not necessarily what was asked for: a Run-key write can be overruled by
    // policy. Applying the response rather than the request keeps the checkbox
    // honest.
    autostart = await call<AutostartStatus>("set_autostart", { enabled });
    autostartError = null;
  } catch (err) {
    toast(`Couldn't change start on login: ${err}`, "error");
  } finally {
    autostartBusy = false;
  }
}

// --- Audio -----------------------------------------------------------------

export async function loadAudioSettings(): Promise<void> {
  try {
    // `?? []` is not defensive clutter: this feeds `micOptions`, which maps
    // over it, so anything other than an array here takes out the whole audio
    // panel rather than costing it one row.
    micDevices = (await call<AudioInputDevice[]>("list_audio_inputs")) ?? [];
  } catch (err) {
    console.error("Failed to list audio inputs", err);
  }

  try {
    const preset = await call<AudioPreset>("get_audio_preset");
    audioPreset = knownPreset(preset);
    if ("mic_device_id" in preset && preset.mic_device_id) {
      micDeviceId = preset.mic_device_id;
      micName = ("mic_name" in preset && preset.mic_name) || null;
    }
  } catch (err) {
    console.error("Failed to load the audio preset", err);
    audioPreset = "game";
  }
}

/**
 * Saves the preset, and rolls back if the write fails.
 *
 * **Not fire-and-forget like the preferences above**: this decides what gets
 * recorded, so a failed write must not leave the UI claiming otherwise.
 */
export async function saveAudioPreset(key: AudioPresetKey, mic = micDeviceId): Promise<void> {
  const previousPreset = audioPreset;
  const previousMic = micDeviceId;
  const previousName = micName;
  audioPreset = key;
  micDeviceId = mic;
  // The daemon reads the name of the microphone it saves; until the next load
  // a changed choice has none.
  if (mic !== previousMic) micName = null;

  try {
    await call("set_audio_preset", { preset: presetFor(key, mic) });
  } catch (err) {
    audioPreset = previousPreset;
    micDeviceId = previousMic;
    micName = previousName;
    toast(`Couldn't save the audio setting: ${err}`, "error");
  }
}

// --- Capture status --------------------------------------------------------

/**
 * Which backend the daemon records with, and whether anything is wrong with
 * it. Read from the daemon rather than from the prefs cache for the reason
 * autostart is: it is the daemon's answer, not a stored value.
 */
export async function loadCaptureStatus(): Promise<void> {
  try {
    captureStatus = await call<CaptureStatus>("get_capture_status");
    captureStatusError = null;
  } catch (err) {
    // Readable rather than silent: guessing a status here would claim
    // something nobody read back.
    console.error("Failed to read the capture status", err);
    captureStatus = null;
    captureStatusError = `Couldn't read this: ${err}`;
  }
}

/**
 * The last capture check's report. The daemon writes it and nothing in the
 * window does: it is read here and never saved as a preference.
 */
export async function loadCaptureCheck(): Promise<void> {
  try {
    captureCheck = await call<CaptureCheckReport | null>("get_capture_check");
  } catch (err) {
    console.error("Failed to read the last capture check", err);
    captureCheck = null;
  }
}

/**
 * Runs the check, which takes about fifteen seconds. A refusal (a game is
 * starting or being recorded) is an answer, shown in place; a failure to ask
 * is shown too, since nothing else would say it.
 */
export async function runCaptureCheck(): Promise<void> {
  captureCheckBusy = true;
  captureCheckRefusal = null;
  captureCheckError = null;
  try {
    const outcome = await call<CaptureCheckOutcome>("capture_check");
    if (outcome.outcome === "ran") captureCheck = outcome.report;
    else captureCheckRefusal = outcome.reason;
  } catch (err) {
    console.error("The capture check failed", err);
    captureCheckError = `Couldn't run the check: ${err}`;
  } finally {
    captureCheckBusy = false;
  }
}

/**
 * Re-reads the capture status on a game-state edge, once the view has read
 * it at least once. `status.svelte.ts` calls this.
 *
 * What the daemon reports changes without anyone touching the row: the
 * backend only knows which encoder it has once the League client opens and
 * it warms up, and that is when the software-encoding notice can appear. The
 * view reads the status when the daemon becomes reachable, which is usually
 * long before that. Skipped until then, because the view's own load is what
 * decides when the first read is safe.
 */
export async function refreshCaptureStatus(): Promise<void> {
  if (captureStatus === null) return;
  await loadCaptureStatus();
}

// --- Storage ---------------------------------------------------------------

export async function loadRecordingsDir(): Promise<void> {
  try {
    recordingsDir = await call<string>("get_recordings_dir");
  } catch (err) {
    recordingsDir = `Unavailable: ${err}`;
  }
}

export async function openRecordingsFolder(): Promise<void> {
  try {
    await call("open_recordings_folder");
  } catch (err) {
    toast(`Couldn't open the folder: ${err}`, "error");
  }
}

/**
 * Reads the client's match history and labels whatever it can.
 *
 * Disabled while it runs: it is one request for the history plus one champion
 * lookup, but it walks every unlabelled row and a second click would ask the
 * same questions again to no effect.
 */
export async function runBackfill(): Promise<void> {
  backfillBusy = true;
  backfillReport = null;
  try {
    const report = await call<BackfillReport>("backfill_match_metadata");
    backfillReport = backfillSummary(report);
    // A recovered curve changes the review view rather than the row, but the
    // refresh is cheap and the alternative is a library that disagrees with
    // what the report just said.
    if (report.patched > 0 || report.gold_filled > 0) {
      await Promise.all([refreshLibrary(), refreshDiskUsage()]);
    }
  } catch (err) {
    toast(`Couldn't fill in match data: ${err}`, "error");
  } finally {
    backfillBusy = false;
  }
}

// --- Retention -------------------------------------------------------------

export async function loadRetentionPolicy(): Promise<void> {
  try {
    retention = policyToForm(await call<RetentionPolicy>("get_retention_policy"));
  } catch (err) {
    retentionStatus = `Failed to load policy: ${err}`;
  }
}

/**
 * What saving would delete, asked for as the user types.
 *
 * The form is the one place in the app where a careless edit destroys footage,
 * so it says what saving would do before you save it.
 */
export async function previewRetention(): Promise<void> {
  if (!limitsAnything(retention)) {
    retentionPreview = null;
    return;
  }
  try {
    const report = await call<EnforcementReport>("preview_retention_policy", {
      policy: formToPolicy(retention),
    });
    retentionPreview = previewMessage(report);
  } catch (err) {
    console.error("Retention preview failed", err);
    retentionPreview = null;
  }
}

export async function saveRetentionPolicy(): Promise<void> {
  try {
    retentionStatus = "Saving…";
    const report = await call<EnforcementReport>("set_retention_policy", {
      policy: formToPolicy(retention),
    });
    retentionStatus = "Saved.";
    retentionPreview = null;
    retentionReport = savedMessage(report);
    await Promise.all([refreshLibrary(), refreshDiskUsage()]);
  } catch (err) {
    retentionStatus = `Failed to save: ${err}`;
  }
}
