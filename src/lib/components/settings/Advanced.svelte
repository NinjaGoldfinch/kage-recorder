<!--
  Settings → Advanced: what is recording, as the daemon reports it.

  Nothing here is a choice. The row names the capture backend in words and
  keeps the daemon's own line under it, selectable, to copy into a bug report.
  The callouts carry the two things a person should know before a game: that
  it is encoding in software, or that it cannot run on this machine at all.
  The reasons and the daemon's line are interpolated, never rendered as
  markup.
-->

<script lang="ts">
import { backendWords, refusalNote, softwareNote } from "../../settings/capture";
import { settings } from "../../stores/settings.svelte";
import Callout from "./Callout.svelte";
import SettingsSection from "./SettingsSection.svelte";

const status = $derived(settings.captureStatus);
const refusal = $derived(status ? refusalNote(status) : null);
const words = $derived(status ? backendWords(status) : null);
const software = $derived(status ? softwareNote(status) : null);
</script>

<SettingsSection title="Advanced">
  <div class="flex items-center justify-between gap-4 py-3">
    <div class="min-w-0">
      <span class="text-sm font-medium">Capture</span>
      <p class="mt-0.5 mb-0 text-13 text-muted">What records your games.</p>
      {#if settings.captureStatusError}
        <p class="mt-0.5 mb-0 text-13 text-muted">{settings.captureStatusError}</p>
      {:else if status}
        {#if words}
          <p class="mt-1 mb-0 text-sm text-text-2">{words}</p>
        {/if}
        <p class="mt-0.5 mb-0 text-13 text-muted">
          For a bug report:
          <span class="font-mono select-text wrap-anywhere">{status.active}</span>
        </p>
      {/if}
    </div>
  </div>

  {#if software}
    <Callout warn>{software}</Callout>
  {/if}

  {#if refusal}
    <Callout warn>{refusal}</Callout>
  {/if}
</SettingsSection>
