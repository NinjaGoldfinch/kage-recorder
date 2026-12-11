<!--
  The update row in Settings → About.

  **Quiet about interrupting, not about telling.** An alpha is a manual run
  of `ci.yml` on `main` with `publish_release` set, so a newer build can appear
  at any time, and a toast on each one is noise the user learns to dismiss without reading. The
  announcement is a dot; what this row says is as much as it has, because
  deciding whether to restart mid-session is the user's call and they cannot
  make it from a version number alone. See DEVELOPMENT.md §14.
-->

<script lang="ts">
import type { UpdateChannelPref } from "../../../prefs";
import { setPref, settings } from "../../stores/settings.svelte";
import {
  checkNow,
  install,
  installingText,
  recheckForChannel,
  update,
} from "../../stores/update.svelte";
import Select from "../controls/Select.svelte";
import UpdateNotes from "./UpdateNotes.svelte";

const CHANNELS: { value: UpdateChannelPref; label: string }[] = [
  { value: "stable", label: "Stable — releases only" },
  { value: "alpha", label: "Alpha — between releases" },
];

// A download in flight owns the row. `update.installing` is what stops a
// background check putting the buttons back under the user mid-install.
const text = $derived(update.installing ? installingText() : (update.row?.text ?? ""));

function chooseChannel(value: UpdateChannelPref) {
  setPref("updateChannel", value);
  // Check straight away rather than leaving the panel describing the channel
  // they just left. `savePref` is fire-and-forget, but Rust reads the pref
  // from SQLite when the check runs, so the write has to land first.
  void recheckForChannel();
}
</script>

<div class="flex justify-between gap-4 py-3">
  <dt class="min-w-0">
    <span class="text-sm font-medium">Update channel</span>
    <p id="update-channel-hint" class="mt-0.5 mb-0 text-13 font-normal text-muted">
      Alpha is published by hand from main and is not tested before release.
      Switching back to Stable offers nothing until a release overtakes the
      alpha you are on.
    </p>
  </dt>
  <dd class="m-0 shrink-0">
    <Select
      aria-describedby="update-channel-hint"
      value={settings.prefs.updateChannel}
      onchange={(e) =>
        chooseChannel((e.currentTarget as HTMLSelectElement).value as UpdateChannelPref)}
    >
      {#each CHANNELS as channel (channel.value)}
        <option value={channel.value}>{channel.label}</option>
      {/each}
    </Select>
  </dd>
</div>

<div class="flex flex-wrap justify-between gap-x-4 py-3">
  <dt class="text-sm font-medium">Updates</dt>
  <dd class="m-0 text-right text-sm text-text-2">
    <span class="select-text">{text}</span>
    <span class="ml-2 inline-flex gap-2 align-middle">
      <button
        type="button"
        class="btn h-8 btn-ghost px-3"
        disabled={update.checking || update.installing}
        onclick={() => void checkNow()}>Check now</button
      >
      {#if update.row?.offering}
        <button
          type="button"
          class="btn h-8 btn-primary px-3"
          disabled={!update.row.installable || update.installing}
          onclick={() => void install()}>Install and restart</button
        >
      {/if}
    </span>
  </dd>
  <!--
    The changelog stays up while a download runs. It is what the user was
    reading to decide, and removing it the instant they act is the one moment
    it is least welcome.
  -->
  {#if update.row?.offering}
    <dd class="m-0 w-full">
      <UpdateNotes notes={update.row.notes} />
    </dd>
  {/if}
</div>
