<!--
  Version, the notices file, and the updater.
-->

<script lang="ts">
import { settings } from "../../stores/settings.svelte";
import SettingsSection from "./SettingsSection.svelte";
import Update from "./Update.svelte";

// The row shape SettingRow uses, for a definition list: label left, value right.
const ROW = "flex justify-between gap-4 py-3";
const DT = "text-sm font-medium";
const DD = "m-0 text-right text-sm text-text-2 select-text wrap-anywhere";
</script>

<SettingsSection title="About">
  <dl class="m-0 divide-y divide-border">
    <div class={ROW}><dt class={DT}>Version</dt><dd class={DD}>{settings.version}</dd></div>
    <!-- Static text, and deliberately not a link: the file is in the install
         folder, which the UI has no command to open, and the notices are
         generated rather than written here (docs/licensing.md §5). -->
    <div class={ROW}>
      <dt class={DT}>Third-party notices</dt>
      <dd class={DD}><span class="font-mono">THIRD_PARTY_NOTICES.txt</span>, in the install folder</dd>
    </div>
    <Update />
  </dl>
</SettingsSection>
