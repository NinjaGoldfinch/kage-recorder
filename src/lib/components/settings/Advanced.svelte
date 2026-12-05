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

const status = $derived(settings.captureStatus);
const refusal = $derived(status ? refusalNote(status) : null);
const software = $derived(status ? softwareNote(status) : null);
</script>

<section class="settings-group">
  <h3>Advanced</h3>

  <div class="setting-row">
    <div class="setting-copy">
      <span class="setting-label">Capture</span>
      <p class="setting-hint">What records your games.</p>
      {#if settings.captureStatusError}
        <p class="setting-hint">{settings.captureStatusError}</p>
      {:else if status}
        <p class="setting-hint">In use now: <span class="mono">{status.active}</span></p>
      {/if}
    </div>
  </div>

  {#if software}
    <p class="callout callout-warn">{software}</p>
  {/if}

  {#if refusal}
    <p class="callout callout-warn">{refusal}</p>
  {/if}
</section>
