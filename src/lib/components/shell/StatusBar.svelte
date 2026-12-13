<!--
  The status bar: one line along the bottom of every view.

  Three zones. Left, what the recorder is doing (`recorderStatus`), with the
  recording's running time. Middle, one line about uploads and the popover it
  opens (`StatusUploads.svelte`). Right, free disk space and, while linked,
  the cloud's use (`storageParts`).

  **Where each figure comes from, with nothing new across the boundary.** The
  state and the running time are `client.game` and `client.elapsed`, from the
  1.5 s `game_state_status` poll. Free disk space is `library.usage`'s
  `free_bytes` (`get_disk_usage`). Cloud use is `CloudStatus.usage` and
  `plan.quota_bytes`.

  **At the 960 px minimum the left and right zones never shrink or wrap.** In
  the middle the muted detail truncates first, then the lead; the progress bar,
  its percent and the action button never shrink. No zone is hidden.

  Colours are tokens. A recording is `ok` (the owner's choice, ADR 0032).
-->

<script lang="ts">
import LoaderCircle from "@lucide/svelte/icons/loader-circle";
import { storageParts } from "../../cloud/line";
import { refusalNote, softwareNote } from "../../settings/capture";
import { recorderStatus } from "../../shell/client";
import { client } from "../../stores/client.svelte";
import { daemon } from "../../stores/daemon.svelte";
import { library } from "../../stores/library.svelte";
import { settings } from "../../stores/settings.svelte";
import { uploads } from "../../stores/uploads.svelte";
import StatusUploads from "./StatusUploads.svelte";

const DOT = {
  idle: "bg-muted",
  recording: "bg-ok",
  saving: "bg-text-2",
  warn: "bg-warn",
} as const;

const capture = $derived.by(() => {
  const status = settings.captureStatus;
  return status ? { problem: refusalNote(status), software: softwareNote(status) } : null;
});
const recorder = $derived(
  recorderStatus(client.game, client.elapsed, daemon.health?.state, client.failed, capture),
);
const parts = $derived(storageParts(library.usage?.free_bytes ?? null, uploads.status));
const storage = $derived([parts.disk, parts.cloud].filter((p): p is string => p !== null));
</script>

<footer
  class="status-bar relative z-20 flex h-7 flex-none items-center gap-3 border-t border-border bg-bg px-3 text-xs"
>
  <div class="status-recorder flex flex-none items-center gap-2 whitespace-nowrap" data-tone={recorder.tone} title={recorder.title ?? undefined}>
    {#if recorder.glyph === "spin"}
      <LoaderCircle
        class="flex-none animate-spin text-text-2 motion-reduce:animate-none"
        size={16}
        strokeWidth={1.5}
        aria-hidden="true"
      />
    {:else}
      <span class="size-2 flex-none rounded-full {DOT[recorder.tone]}" aria-hidden="true"></span>
    {/if}
    <span class="status-label text-text-2" role="status" aria-live="polite">{recorder.label}</span>
    {#if recorder.clock}
      <!-- Outside the live region, so a screen reader is not read a new time every poll. -->
      <span class="status-clock text-text-2 tabular-nums">{recorder.clock}</span>
    {/if}
  </div>

  <span class="h-4 w-px flex-none bg-border" aria-hidden="true"></span>

  <StatusUploads />

  <div class="status-storage flex-none whitespace-nowrap text-muted tabular-nums">
    {storage.join(" · ")}
  </div>
</footer>
