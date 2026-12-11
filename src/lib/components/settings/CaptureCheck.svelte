<!--
  The capture check: one button, and what the last run found. Everything in
  the report is interpolated, never `{@html}`: a device's name is not ours.
-->

<script lang="ts">
import { mutedLine, stateTone, stateWord, verdictTone } from "../../settings/captureCheck";
import { runCaptureCheck, settings } from "../../stores/settings.svelte";
import SettingRow from "./SettingRow.svelte";
import SettingsSection from "./SettingsSection.svelte";

const report = $derived(settings.captureCheck);
</script>

<SettingsSection title="Capture check">
  <SettingRow
    label="Check capture"
    hint="Records about ten seconds of a test window with the encoder and the audio sources a game would use, then deletes the file. No game needs to be running. Takes about fifteen seconds."
  >
    <button
      type="button"
      class="btn btn-secondary h-8 px-3"
      disabled={settings.captureCheckBusy}
      onclick={() => void runCaptureCheck()}
    >
      {settings.captureCheckBusy ? "Checking…" : "Check capture"}
    </button>
  </SettingRow>

  {#if settings.captureCheckRefusal}
    <p class="m-0 py-3 text-13 text-warn" role="status">{settings.captureCheckRefusal}</p>
  {/if}
  {#if settings.captureCheckError}
    <p class="m-0 py-3 text-13 text-warn" role="status">{settings.captureCheckError}</p>
  {/if}

  {#if report}
    <div class="py-3" aria-label="The last capture check">
      <p class="m-0 text-sm font-medium {verdictTone(report)}">{report.verdict}</p>
      <p class="mt-0.5 mb-0 text-13 text-muted">{mutedLine(report)}</p>
      <ul class="m-0 mt-3 list-none space-y-2 p-0">
        {#each report.parts as part (part.label)}
          <li class="grid grid-cols-[9rem_6rem_minmax(0,1fr)] items-baseline gap-x-3 text-sm">
            <span class="font-medium text-text">{part.label}</span>
            <span class={stateTone(part.state)}>{stateWord(part.state)}</span>
            <span class="text-13 text-text-2">{part.detail}</span>
          </li>
        {/each}
      </ul>
    </div>
  {:else}
    <p class="m-0 py-3 text-13 text-muted">Not run yet.</p>
  {/if}
</SettingsSection>
