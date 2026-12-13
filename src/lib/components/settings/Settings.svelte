<!--
  The settings view: a page heading, a list of sections down the left, and the
  chosen section as a card on the right.

  Every section stays mounted and the others are `hidden`, so each keeps its
  effects and timers, and the view's tests see all of them.
-->

<script lang="ts">
import { whenDaemonReachable } from "../../stores/daemon.svelte";
import {
  loadAudioSettings,
  loadAutostart,
  loadCaptureCheck,
  loadCaptureStatus,
  loadRecordingsDir,
  loadRetentionPolicy,
} from "../../stores/settings.svelte";
import { settingsSection } from "../../stores/settingsSection.svelte";
import { update } from "../../stores/update.svelte";
import About from "./About.svelte";
import Advanced from "./Advanced.svelte";
import Appearance from "./Appearance.svelte";
import AudioSettings from "./AudioSettings.svelte";
import BackgroundTray from "./BackgroundTray.svelte";
import Capture from "./Capture.svelte";
import Cloud from "./Cloud.svelte";
import Notifications from "./Notifications.svelte";
import Storage from "./Storage.svelte";

const SECTIONS = [
  { id: "appearance", label: "Appearance" },
  { id: "audio", label: "Audio" },
  { id: "capture", label: "Capture" },
  { id: "background", label: "Background & tray" },
  { id: "notifications", label: "Notifications" },
  { id: "storage", label: "Storage" },
  { id: "cloud", label: "Cloud" },
  { id: "advanced", label: "Advanced" },
  { id: "about", label: "About" },
] as const;

// The section is held in a store so the status bar can open "Cloud" from
// outside this view.
const view = settingsSection;

/**
 * **All five are RPCs, so all five wait for the daemon.**
 *
 * They used to run on load and lost the same race the library did: the
 * window paints before the handshake completes, `Client::call` answers
 * `Disconnected` by design, and each of these reported it as its own
 * failure. The visible one was the start-on-login row reading "Couldn't read
 * this setting: not connected to the recorder" on a perfectly healthy
 * window.
 *
 * Re-running on reconnect is right for a reason beyond symmetry:
 * `get_autostart` reads the registry rather than a cached pref, so what it
 * returns can change while the window is open. `get_capture_status` is the
 * same: the recorder is asked each time, and a reconnect is often a new
 * daemon.
 *
 * In the component rather than at startup because the component is the thing
 * that needs the answers, and mounting it is what makes the view exist.
 */
$effect(() => {
  whenDaemonReachable(() => {
    void loadAutostart();
    void loadRetentionPolicy();
    void loadRecordingsDir();
    void loadAudioSettings();
    void loadCaptureStatus();
    void loadCaptureCheck();
  });
});
</script>

<h2 class="m-0 mb-6 text-32 font-medium">Settings</h2>

<div class="grid items-start gap-4 sm:grid-cols-[12rem_minmax(0,1fr)]">
  <nav aria-label="Settings sections" class="flex flex-col gap-1">
    {#each SECTIONS as section (section.id)}
      <button
        type="button"
        class="btn h-8 w-full justify-start px-3 font-normal {view.current === section.id
          ? 'btn-secondary'
          : 'btn-ghost'}"
        aria-current={view.current === section.id ? "true" : undefined}
        onclick={() => (view.current = section.id)}
      >
        {section.label}
        <!-- The app bar's dot is the only other announcement of an update, and
             this view opens on a section that does not show it. -->
        {#if section.id === "about" && update.offering}
          <span class="size-2 rounded-full bg-text">
            <span class="sr-only">An update is available</span>
          </span>
        {/if}
      </button>
    {/each}
  </nav>

  <div class="min-w-0">
    <div hidden={view.current !== "appearance"}><Appearance /></div>
    <div hidden={view.current !== "audio"}><AudioSettings /></div>
    <div hidden={view.current !== "capture"}><Capture /></div>
    <div hidden={view.current !== "background"}><BackgroundTray /></div>
    <div hidden={view.current !== "notifications"}><Notifications /></div>
    <div hidden={view.current !== "storage"}><Storage /></div>
    <div hidden={view.current !== "cloud"}><Cloud /></div>
    <div hidden={view.current !== "advanced"}><Advanced /></div>
    <div hidden={view.current !== "about"}><About /></div>
  </div>
</div>
