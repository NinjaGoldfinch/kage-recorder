<!-- Start on login, and what the close button does. -->

<script lang="ts">
import type { CloseActionPref } from "../../../prefs";
import { setAutostart, setPref, settings } from "../../stores/settings.svelte";
import Select from "../controls/Select.svelte";
import SettingRow from "./SettingRow.svelte";
import SettingsSection from "./SettingsSection.svelte";

const DEFAULT_HINT =
  "Launch Kage into the tray when you sign in, with no window, " +
  "so a game is recorded even if you never opened it.";

// Three states, and they are not the same thing: a read that failed leaves
// an error here and a later success has to clear it, which is why the hint
// is derived rather than written into and restored.
const hint = $derived(
  settings.autostartError ??
    (settings.autostart && !settings.autostart.supported
      ? "Not available in this build."
      : DEFAULT_HINT),
);

const CLOSE_ACTIONS: { value: CloseActionPref; label: string }[] = [
  { value: "close-window", label: "Close the window (keeps recording)" },
  { value: "hide", label: "Hide the window (keeps recording)" },
  { value: "quit", label: "Quit Kage (stops recording)" },
];
</script>

<SettingsSection title="Background &amp; tray">
  <SettingRow label="Start on login" {hint}>
    <input
      type="checkbox"
      role="switch"
      class="switch"
      aria-label="Start on login"
      checked={settings.autostart?.enabled ?? false}
      disabled={settings.autostartBusy ||
        settings.autostartError !== null ||
        !(settings.autostart?.supported ?? false)}
      onchange={(e) => void setAutostart((e.currentTarget as HTMLInputElement).checked)}
    />
  </SettingRow>

  <SettingRow
    label="Close button"
    hint="Closing or hiding the window keeps recording, and hiding reopens faster but keeps using memory. Quitting stops recording until you open Kage again."
  >
    <!--
      Fire-and-forget, unlike the audio preset: this only decides what the
      close button does, and Rust re-reads it from SQLite on every close, so a
      slow write cannot desync anything.
    -->
    <Select
      aria-label="Close button"
      value={settings.prefs.closeAction}
      onchange={(e) =>
        setPref("closeAction", (e.currentTarget as HTMLSelectElement).value as CloseActionPref)}
    >
      {#each CLOSE_ACTIONS as action (action.value)}
        <option value={action.value}>{action.label}</option>
      {/each}
    </Select>
  </SettingRow>
</SettingsSection>
