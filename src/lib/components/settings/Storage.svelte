<!-- The recordings folder, the backfill, and the retention policy. -->

<script lang="ts">
import {
  openRecordingsFolder,
  previewRetention,
  runBackfill,
  saveRetentionPolicy,
  settings,
} from "../../stores/settings.svelte";
import Callout from "./Callout.svelte";
import SettingRow from "./SettingRow.svelte";
import SettingsSection from "./SettingsSection.svelte";

/**
 * The preview is debounced, not asked for on every keystroke.
 *
 * It is a round trip that walks the library, and the number field fires
 * `input` per digit: typing "120" would ask three questions and race their
 * answers into one callout.
 */
let previewTimer: ReturnType<typeof setTimeout> | undefined;
function schedulePreview() {
  clearTimeout(previewTimer);
  previewTimer = setTimeout(() => void previewRetention(), 350);
}
$effect(() => () => clearTimeout(previewTimer));

function submit(e: Event) {
  e.preventDefault();
  void saveRetentionPolicy();
}
</script>

<SettingsSection title="Storage">
  <SettingRow label="Recordings folder">
    {#snippet copy()}
      <p class="mt-0.5 mb-0 font-mono text-13 text-muted select-text wrap-anywhere">{settings.recordingsDir ?? "—"}</p>
    {/snippet}
    <button type="button" class="btn h-8 btn-secondary px-3" onclick={() => void openRecordingsFolder()}>Open folder</button>
  </SettingRow>

  <SettingRow
    label="Fill in missing match data"
    hint="Adds champion and result to older recordings from your League client’s match history, which needs the client running. It cannot add a timeline to a recording that has none."
  >
    <button type="button" class="btn h-8 btn-secondary px-3" disabled={settings.backfillBusy} onclick={() => void runBackfill()}>
      Fill in
    </button>
  </SettingRow>

  {#if settings.backfillReport}
    <Callout>{settings.backfillReport}</Callout>
  {/if}

  <div class="py-3">
    <span class="text-sm font-medium">Retention policy</span>
    <p class="mt-0.5 mb-0 text-13 text-muted">
      Pinned recordings are never removed. Over the size limit, uploaded
      recordings go first, oldest first, and past the age limit any recording goes.
    </p>

    <form class="mt-3 flex flex-wrap items-center gap-4" onsubmit={submit}>
      <label class="inline-flex items-center gap-2 text-sm text-text-2">
        <input
          type="checkbox"
          role="switch"
          class="switch"
          bind:checked={settings.retention.sizeEnabled}
          onchange={schedulePreview}
        />
        Max total size (GB)
        <input
          type="number"
          class="control h-8 w-20 px-2 text-sm tabular-nums"
          min="1"
          step="1"
          disabled={!settings.retention.sizeEnabled}
          bind:value={settings.retention.sizeGb}
          oninput={schedulePreview}
        />
      </label>
      <label class="inline-flex items-center gap-2 text-sm text-text-2">
        <input
          type="checkbox"
          role="switch"
          class="switch"
          bind:checked={settings.retention.ageEnabled}
          onchange={schedulePreview}
        />
        Max age (days)
        <input
          type="number"
          class="control h-8 w-20 px-2 text-sm tabular-nums"
          min="1"
          step="1"
          disabled={!settings.retention.ageEnabled}
          bind:value={settings.retention.ageDays}
          oninput={schedulePreview}
        />
      </label>
      <button type="submit" class="btn h-8 btn-primary px-3">Save</button>
      <span class="min-h-5 text-sm text-muted">{settings.retentionStatus}</span>
    </form>

    <!--
      **Said before it happens, not after.** This form is the one place in the
      app where a careless edit destroys footage.
    -->
    {#if settings.retentionPreview}
      <Callout warn>{settings.retentionPreview}</Callout>
    {/if}
    {#if settings.retentionReport}
      <Callout>{settings.retentionReport}</Callout>
    {/if}
  </div>
</SettingsSection>
