<!--
  The cloud account: link this PC with a device token, unlink it, and the plan
  and storage the server reports.

  **The token goes in once and never comes back.** It is copied from the field
  into a constant, the field is cleared at once, and only then is the daemon
  asked. Nothing else holds it, nothing logs it, and the store never sees it.
  The field is a password field so the value is not drawn on screen; the daemon
  trims it and refuses one with spaces or one that is too long, and its words
  show where the shape error does.
-->

<script lang="ts">
import { formatBytes } from "../../../format";
import { planName } from "../../cloud/words";
import { clearLinkError, linkCloud, unlinkCloud, uploads } from "../../stores/uploads.svelte";
import UsageBar from "../cloud/UsageBar.svelte";
import SettingRow from "./SettingRow.svelte";
import SettingsSection from "./SettingsSection.svelte";

const status = $derived(uploads.status);
const plan = $derived(status?.plan ?? null);
const usage = $derived(status?.usage ?? null);

// An earlier refusal is not this visit's.
clearLinkError();

let token = $state("");
let shapeError = $state<string | null>(null);
const error = $derived(shapeError ?? uploads.linkError);
const errorId = "cloud-token-error";

async function link(e: Event) {
  e.preventDefault();
  if (uploads.linking) return;
  const value = token.trim();
  token = "";
  clearLinkError();
  shapeError = null;
  if (!value.startsWith("kgd_")) {
    shapeError = "That is not a device token. A device token starts with kgd_.";
    return;
  }
  await linkCloud(value);
}

let armed = $state(false);
let armTimer: ReturnType<typeof setTimeout> | undefined;
function onUnlink() {
  if (armed) {
    armed = false;
    clearTimeout(armTimer);
    void unlinkCloud();
    return;
  }
  armed = true;
  clearTimeout(armTimer);
  armTimer = setTimeout(() => (armed = false), 4000);
}
$effect(() => () => clearTimeout(armTimer));
</script>

<div class="flex flex-col gap-4">
{#if status === null}
  <SettingsSection title="Cloud">
    {#if uploads.statusError}
      <p class="m-0 py-3 text-sm text-warn">Couldn't read the account: {uploads.statusError}</p>
    {:else}
      <p class="m-0 py-3 text-sm text-muted">Reading the account…</p>
    {/if}
  </SettingsSection>
{:else if status.linked}
    <SettingsSection title="Account">
      <SettingRow
        label={status.display_name ? `Linked as ${status.display_name}` : "Linked"}
        hint="This PC uploads to that account. The token is kept by Kage and never shown again."
      >
        <button
          type="button"
          class="btn h-8 btn-secondary px-3 {armed ? 'btn-armed' : ''}"
          disabled={uploads.offline}
          onclick={onUnlink}
        >
          {armed ? "Unlink?" : "Unlink"}
        </button>
      </SettingRow>
      <SettingRow label="Server">
        <span class="cloud-server text-sm text-text-2 select-text">{status.api_base}</span>
      </SettingRow>
      {#if status.error}
        <p class="m-0 py-3 text-13 text-warn">
          The server could not be asked: {status.error}
        </p>
      {/if}
    </SettingsSection>

    <SettingsSection title="Plan and storage">
      {#if plan && usage}
        <SettingRow label="Plan"><span class="text-sm text-text-2">{planName(plan)}</span></SettingRow>
        <SettingRow label="Storage">
          <span class="text-sm text-text-2 tabular-nums"
            >{formatBytes(usage.used_bytes)} of {formatBytes(plan.quota_bytes)} used</span
          >
        </SettingRow>
        <SettingRow label="Largest VOD">
          <span class="text-sm text-text-2 tabular-nums">{formatBytes(plan.max_vod_bytes)}</span>
        </SettingRow>
        <SettingRow label="Devices">
          <span class="text-sm text-text-2 tabular-nums">Up to {plan.max_devices}</span>
        </SettingRow>
        <div class="py-3"><UsageBar {plan} {usage} /></div>
      {:else}
        <p class="m-0 py-3 text-sm text-muted">Not known yet</p>
      {/if}
    </SettingsSection>
{:else}
    <SettingsSection title="Link this PC">
      <form class="py-3" onsubmit={link}>
        <p class="m-0 text-13 text-muted">
          Uploading needs this PC linked to your Kage account. Make a device token on kagerec.gg
          under Account → Devices, and paste it here. Recording works the same whether or not this
          PC is linked.
        </p>
        <div class="mt-3 flex items-center gap-2">
          <label class="sr-only" for="cloud-token">Device token</label>
          <input
            id="cloud-token"
            type="password"
            class="control h-9 w-full max-w-sm px-3 text-sm"
            placeholder="kgd_…"
            autocomplete="off"
            spellcheck="false"
            aria-invalid={error ? "true" : undefined}
            aria-describedby={error ? errorId : undefined}
            bind:value={token}
            oninput={() => (shapeError = null)}
          />
          <button type="submit" class="btn btn-primary" disabled={uploads.linking || uploads.offline}>Link</button>
        </div>
        {#if error}
          <p id={errorId} class="cloud-token-error mt-2 mb-0 text-13 text-loss" role="alert">{error}</p>
        {/if}
      </form>
    </SettingsSection>

    <SettingsSection title="Plan and storage">
      <p class="m-0 py-3 text-sm text-muted">Shows once this PC is linked.</p>
    </SettingsSection>
{/if}
</div>
