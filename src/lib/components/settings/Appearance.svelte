<!-- Default sort. -->

<script lang="ts">
import type { SortKey } from "../../../prefs";
import { applyDefaultSort } from "../../stores/library.svelte";
import { setPref, settings } from "../../stores/settings.svelte";
import Select from "../controls/Select.svelte";
import SettingRow from "./SettingRow.svelte";
import SettingsSection from "./SettingsSection.svelte";

const SORTS: { value: SortKey; label: string }[] = [
  { value: "newest", label: "Newest first" },
  { value: "oldest", label: "Oldest first" },
  { value: "longest", label: "Longest first" },
  { value: "champion", label: "Champion (A–Z)" },
];

function chooseSort(value: SortKey) {
  setPref("defaultSort", value);
  // The library reads its sort from the store, so the preference and the
  // control the user is looking at in the other view stay in step.
  applyDefaultSort(value);
}
</script>

<SettingsSection title="Appearance">
  <SettingRow label="Default sort" hint="Applied when the app opens.">
    <Select
      aria-label="Default sort"
      value={settings.prefs.defaultSort}
      onchange={(e) => chooseSort((e.currentTarget as HTMLSelectElement).value as SortKey)}
    >
      {#each SORTS as sort (sort.value)}
        <option value={sort.value}>{sort.label}</option>
      {/each}
    </Select>
  </SettingRow>
</SettingsSection>
