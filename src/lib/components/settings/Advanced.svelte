<!--
  Settings → Advanced: what is recording, as the daemon reports it.

  Nothing here is a choice. The row says which capture backend is live and
  shows the two things about it a person should know before a game: that it
  is encoding in software, or that it cannot run on this machine at all. The
  reasons and the backend's name come from the daemon, and are interpolated,
  never rendered as markup.
-->

<script lang="ts">
import { refusalNote, softwareNote } from "../../settings/capture";
import { settings } from "../../stores/settings.svelte";
import Callout from "./Callout.svelte";
import SettingsSection from "./SettingsSection.svelte";

const status = $derived(settings.captureStatus);
const refusal = $derived(status ? refusalNote(status) : null);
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
        <p class="mt-0.5 mb-0 text-13 text-muted">
          In use now: <span class="font-mono select-text wrap-anywhere">{status.active}</span>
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
