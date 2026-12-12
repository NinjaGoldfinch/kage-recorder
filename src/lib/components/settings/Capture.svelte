<!-- Video quality: how sharp the recording is, and what that costs in disk. -->

<script lang="ts">
import { thirtyMinuteGb, VIDEO_LEVELS } from "../../settings/video";
import { setPref, settings } from "../../stores/settings.svelte";
import CaptureCheck from "./CaptureCheck.svelte";
import SettingRow from "./SettingRow.svelte";
import SettingsSection from "./SettingsSection.svelte";
</script>

<div class="flex flex-col gap-4">
<SettingsSection title="Video">
  <SettingRow
    label="Video quality"
    hint="Applies from the next recording, never to one in progress. Higher quality takes more disk and more cloud storage."
  >
    <div class="segmented" role="radiogroup" aria-label="Video quality">
      {#each VIDEO_LEVELS as level (level.value)}
        <button
          type="button"
          role="radio"
          class="btn h-7 px-3 font-normal {settings.prefs.videoQuality === level.value
            ? 'btn-secondary'
            : 'btn-ghost'}"
          aria-checked={settings.prefs.videoQuality === level.value}
          onclick={() => setPref("videoQuality", level.value)}>{level.label}</button
        >
      {/each}
    </div>
  </SettingRow>

  <div class="py-3">
    <table class="w-full text-sm" aria-label="What each level costs">
      <thead>
        <tr class="h-9 text-xs text-muted">
          <th class="pr-4 text-left font-normal" scope="col">Level</th>
          <th class="px-4 text-right font-normal" scope="col">Bitrate</th>
          <th class="pl-4 text-right font-normal" scope="col">A 30-minute game</th>
        </tr>
      </thead>
      <tbody>
        {#each VIDEO_LEVELS as level (level.value)}
          <tr class="h-10 border-t border-border">
            <th class="pr-4 text-left font-medium text-text" scope="row">
              {level.label}
              {#if level.value === "standard"}<span class="ml-2 text-xs font-normal text-muted"
                  >default</span
                >{/if}
            </th>
            <td class="px-4 text-right tabular-nums text-text-2">{level.mbps} Mbps</td>
            <td class="pl-4 text-right tabular-nums text-text-2">{thirtyMinuteGb(level.mbps)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
</SettingsSection>

<CaptureCheck />
</div>
