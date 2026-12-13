<!--
  The title bar. The window has no native one (`lib.rs::create_main_window`),
  so this is where it is dragged from, double-clicked to maximise, and closed.

  Left to right: who we are, the top-level views as tabs (Library, Uploads, Objectives), empty bar to
  drag by, the League client pill (the account only; the recorder's state is in
  the status bar), the settings and dev-portal buttons, and the
  window controls.

  **The drag region is `deep`**, so a press anywhere in the bar drags the
  window unless it lands on something clickable: Tauri's drag script treats a
  button, a link or anything with a `tabindex` as a hole in the region, which
  is what keeps the tabs and the pill working without marking each one.
-->

<script lang="ts">
import CloudUpload from "@lucide/svelte/icons/cloud-upload";
import FlaskConical from "@lucide/svelte/icons/flask-conical";
import ListChecks from "@lucide/svelte/icons/list-checks";
import Settings from "@lucide/svelte/icons/settings";
import SquarePlay from "@lucide/svelte/icons/square-play";
import { call, hasDevCommands } from "../../../bridge";
import { currentView, onViewChange, showView, type View } from "../../../router";
import { settings } from "../../stores/settings.svelte";
import { update } from "../../stores/update.svelte";
import ClientStatus from "./ClientStatus.svelte";
import WindowControls from "./WindowControls.svelte";

let devAvailable = $state(false);
let view = $state<View>(currentView());

// The review belongs to the library tab: it is opened from a library row, and
// the tab is the way back.
const tab = $derived(view === "review" ? "library" : view);

$effect(() => onViewChange((next) => (view = next)));

// **Detected rather than configured.** The portal and its `dev_*` commands
// are compiled out unless the `devtools` Cargo feature is on, so the button
// asks the backend whether they are registered. A rejection is the expected
// outcome in a shipped build, which is why `hasDevCommands` answers `false`
// rather than throwing, and why the frontend carries no second flag that
// could drift from the Rust side.
void hasDevCommands().then((available: boolean) => {
  devAvailable = available;
});

function openDevPortal() {
  void call("dev_open_portal").catch((err) => {
    console.warn("dev portal unavailable:", err);
    devAvailable = false;
  });
}
</script>

<header
  class="app-bar relative z-20 flex h-11 flex-none border-b border-border bg-bg"
  data-tauri-drag-region="deep"
>
  <div class="app-bar-inner flex h-full w-full items-center gap-3 pr-2 pl-3">
    <div class="brand flex min-w-0 items-center gap-2">
      <svg class="flex-none text-accent" viewBox="0 0 24 24" width="16" height="16" fill="none" aria-hidden="true">
        <circle cx="12" cy="12" r="9" stroke="currentColor" stroke-width="2" />
        <circle cx="12" cy="12" r="3.6" fill="currentColor" />
      </svg>
      <span class="text-base font-medium whitespace-nowrap">Kage</span>
      <span
        class="selectable rounded-sm border border-border px-1 text-xs whitespace-nowrap text-muted tabular-nums max-sm:hidden"
        >v{settings.version}</span
      >
    </div>

    <span class="h-5 w-px flex-none bg-border" aria-hidden="true"></span>

    <nav class="flex gap-0.5" aria-label="Views">
      <button
        type="button"
        class="app-tab chip inline-flex h-8 items-center gap-2 px-3 text-sm aria-[current=page]:raised-ring"
        aria-current={tab === "library" ? "page" : undefined}
        onclick={() => showView("library")}
      >
        <SquarePlay class="max-sm:hidden" size={16} strokeWidth={1.5} aria-hidden="true" />
        Library
      </button>
      <button
        type="button"
        class="app-tab chip inline-flex h-8 items-center gap-2 px-3 text-sm aria-[current=page]:raised-ring"
        aria-current={tab === "uploads" ? "page" : undefined}
        onclick={() => showView("uploads")}
      >
        <CloudUpload class="max-sm:hidden" size={16} strokeWidth={1.5} aria-hidden="true" />
        Uploads
      </button>
      <button
        type="button"
        class="app-tab chip inline-flex h-8 items-center gap-2 px-3 text-sm aria-[current=page]:raised-ring"
        aria-current={tab === "objectives" ? "page" : undefined}
        onclick={() => showView("objectives")}
      >
        <ListChecks class="max-sm:hidden" size={16} strokeWidth={1.5} aria-hidden="true" />
        Objectives
      </button>
    </nav>

    <span class="flex-1 self-stretch"></span>

    <ClientStatus />

    <span class="h-5 w-px flex-none bg-border" aria-hidden="true"></span>

    <button
      type="button"
      class="relative grid size-8 place-items-center rounded-md text-text-2 transition-colors hover:bg-raised hover:text-text active:scale-[0.98] aria-[current=page]:raised-ring"
      aria-label="Settings"
      aria-current={tab === "settings" ? "page" : undefined}
      title="Settings"
      onclick={() => showView("settings")}
    >
      <!--
        **The entire announcement that an update exists.** Deliberately not a
        toast or a notification: an alpha is a manual run of ci.yml on
        main, so a newer build can appear at any time.
      -->
      {#if update.offering}
        <span class="update-dot absolute top-1 right-1 size-2 rounded-full bg-text ring-2 ring-bg">
          <span class="sr-only">An update is available</span>
        </span>
      {/if}
      <Settings size={16} strokeWidth={1.5} aria-hidden="true" />
    </button>

    {#if devAvailable}
      <button
        type="button"
        class="relative grid size-8 place-items-center rounded-md text-text-2 transition-colors hover:bg-raised hover:text-text active:scale-[0.98]"
        aria-label="Dev portal"
        title="Dev portal"
        onclick={openDevPortal}
      >
        <FlaskConical size={16} strokeWidth={1.5} aria-hidden="true" />
      </button>
    {/if}

    <WindowControls />
  </div>
</header>
