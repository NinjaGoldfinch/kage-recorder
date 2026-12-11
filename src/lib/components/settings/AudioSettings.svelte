<!--
  What gets captured, and on which tracks.

  The preview mirrors `AudioPreset::layout()` in Rust and is **for the preview
  only**: the backend decides what actually gets recorded.
-->

<script lang="ts">
import type { AudioPresetKey } from "../../../types";
import { micOptions, trackPreview } from "../../settings/audio";
import { saveAudioPreset, settings } from "../../stores/settings.svelte";
import Select from "../controls/Select.svelte";
import Callout from "./Callout.svelte";
import SettingRow from "./SettingRow.svelte";
import SettingsSection from "./SettingsSection.svelte";

const PRESETS: { value: AudioPresetKey; label: string }[] = [
  { value: "game", label: "Game" },
  { value: "game_mic", label: "Game + mic" },
  { value: "game_mic_discord", label: "Game + mic + Discord" },
  { value: "desktop", label: "Desktop" },
];

const options = $derived(
  micOptions(settings.micDevices, { id: settings.micDeviceId, name: settings.micName }),
);
</script>

<SettingsSection title="Audio">
  <SettingRow
    label="What to capture"
    hint="Your microphone is only ever recorded on a preset that names it."
  >
    <div class="segmented" role="radiogroup" aria-label="Audio capture">
      {#each PRESETS as preset (preset.value)}
        <button
          type="button"
          role="radio"
          class="btn h-7 px-3 font-normal {settings.audioPreset === preset.value
            ? 'btn-secondary'
            : 'btn-ghost'}"
          aria-checked={settings.audioPreset === preset.value}
          onclick={() => void saveAudioPreset(preset.value)}>{preset.label}</button
        >
      {/each}
    </div>
  </SettingRow>

  <SettingRow
    label="Microphone"
    hint={"“Windows default” follows your default communications device, which is what the recorder asks for."}
  >
    <!--
      A device name comes from the driver, so it is untrusted text in the same
      way a filename is. `settings.ts` built these options as HTML with
      `escapeAttr` on the id and `escapeHtml` on the label; an `{#each}` needs
      neither.
    -->
    <Select
      aria-label="Microphone"
      disabled={!settings.micEnabled}
      value={settings.micDeviceId}
      onchange={(e) =>
        void saveAudioPreset(settings.audioPreset, (e.currentTarget as HTMLSelectElement).value)}
    >
      {#each options as option (option.id)}
        <option value={option.id}>{option.label}</option>
      {/each}
    </Select>
  </SettingRow>

  <div class="py-3">
    <span class="text-sm font-medium">Tracks</span>
    <p class="mt-0.5 mb-0 text-13 text-muted">
      Each recording gets one combined track plus an isolated track per source,
      so you can mute or extract any of them later.
    </p>
    <Callout>{trackPreview(settings.audioPreset)}</Callout>
  </div>
</SettingsSection>
