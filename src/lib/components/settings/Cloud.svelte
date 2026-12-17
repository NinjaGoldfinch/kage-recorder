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
import { planName, rateText, storageWords } from "../../cloud/words";
import type { AudioChoice, MeteredChoice, UploadTrigger } from "../../contract/types";
import {
  clearLinkError,
  linkCloud,
  setCloudPolicy,
  unlinkCloud,
  uploads,
} from "../../stores/uploads.svelte";
import UsageBar from "../cloud/UsageBar.svelte";
import SettingRow from "./SettingRow.svelte";
import SettingsSection from "./SettingsSection.svelte";

const status = $derived(uploads.status);
const plan = $derived(status?.plan ?? null);
const usage = $derived(status?.usage ?? null);

// An earlier refusal is not this visit's.
clearLinkError();

const TRIGGERS: { value: UploadTrigger; label: string }[] = [
  { value: "off", label: "Off" },
  { value: "pinned", label: "Pinned" },
  { value: "ranked", label: "Ranked" },
  { value: "everything", label: "Everything" },
];

const METERED: { value: MeteredChoice; label: string }[] = [
  { value: "pause", label: "Pause" },
  { value: "upload", label: "Upload" },
];

const AUDIO: { value: AudioChoice; label: string }[] = [
  { value: "mix", label: "Mix" },
  { value: "game", label: "Game only" },
  { value: "all", label: "All tracks" },
];

// What turning the limit on starts at. A chosen value, not a measurement.
const DEFAULT_LIMIT_MBIT = 10;

const policy = $derived(uploads.policy);
// The controls wait for the daemon's answer, and while it is away.
const policyLocked = $derived(policy === null || uploads.offline);
const filtersLocked = $derived(policyLocked || policy?.trigger === "off");
// Shown in whole minutes. A stored value that is not one (the portal can write
// 90 s) shows rounded, and is sent back only when the person changes the field.
const minutes = $derived(policy ? Math.round(policy.min_duration_s / 60) : 0);

// The limit is stored in kilobits a second and shown in whole Mbit/s. A stored
// value that is not one (the portal can write any) shows rounded, and is sent
// back only when the person changes the field.
const limitMbit = $derived(
  policy?.max_upload_kbps != null ? Math.round(policy.max_upload_kbps / 1000) : null,
);
// The same MB/s as the progress the person watches: kilobits to bytes, times 125.
const limitRate = $derived(
  policy?.max_upload_kbps != null ? rateText(policy.max_upload_kbps * 125) : null,
);

function setLimit(mbit: number | null) {
  if (!policy) return;
  void setCloudPolicy({ ...policy, max_upload_kbps: mbit === null ? null : mbit * 1000 });
}

function commitLimit(e: Event) {
  const input = e.currentTarget as HTMLInputElement;
  const value = input.valueAsNumber;
  if (!policy || !Number.isInteger(value) || value < 1 || value > 1000) {
    input.value = String(limitMbit ?? "");
    return;
  }
  if (value === limitMbit) return;
  setLimit(value);
}

function chooseAudio(audio: AudioChoice) {
  if (!policy || audio === policy.audio) return;
  void setCloudPolicy({ ...policy, audio });
}

function chooseMetered(metered: MeteredChoice) {
  if (!policy || metered === policy.metered) return;
  void setCloudPolicy({ ...policy, metered });
}

function chooseTrigger(trigger: UploadTrigger) {
  if (!policy || trigger === policy.trigger) return;
  void setCloudPolicy({ ...policy, trigger });
}

function commitMinutes(e: Event) {
  const input = e.currentTarget as HTMLInputElement;
  const value = input.valueAsNumber;
  if (!policy || !Number.isInteger(value) || value < 0 || value > 60) {
    input.value = String(minutes);
    return;
  }
  if (value === minutes) return;
  void setCloudPolicy({ ...policy, min_duration_s: value * 60 });
}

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
          <span class="text-sm text-text-2 tabular-nums">{storageWords(plan, usage)}</span>
        </SettingRow>
        <SettingRow label="Largest upload">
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

    <SettingsSection title="Automatic upload">
      <SettingRow
        label="Upload automatically"
        hint="Applies to recordings that finish, or that you pin, from now on. Turning it on queues nothing already recorded. The Upload button always works."
      >
        <div class="segmented" role="radiogroup" aria-label="Upload automatically">
          {#each TRIGGERS as t (t.value)}
            <button
              type="button"
              role="radio"
              class="btn h-7 px-3 font-normal {policy?.trigger === t.value ? 'btn-secondary' : 'btn-ghost'}"
              aria-checked={policy?.trigger === t.value}
              disabled={policyLocked}
              onclick={() => chooseTrigger(t.value)}>{t.label}</button
            >
          {/each}
        </div>
      </SettingRow>
      <SettingRow
        label="Shortest game"
        hint="Shorter recordings, such as remakes, are not uploaded automatically."
      >
        <div class="flex items-center gap-2">
          <input
            type="number"
            class="control h-8 w-20 px-2 text-sm tabular-nums"
            aria-label="Shortest game, in minutes"
            min="0"
            max="60"
            step="1"
            value={minutes}
            disabled={filtersLocked}
            onchange={commitMinutes}
          />
          <span class="text-sm text-muted">min</span>
        </div>
      </SettingRow>
      <SettingRow label="Custom games" hint="While this is off, the Practice Tool is never uploaded automatically.">
        <input
          type="checkbox"
          role="switch"
          class="switch"
          aria-label="Upload custom games"
          checked={policy?.include_custom ?? false}
          disabled={filtersLocked}
          onchange={(e) => {
            if (policy) void setCloudPolicy({ ...policy, include_custom: (e.currentTarget as HTMLInputElement).checked });
          }}
        />
      </SettingRow>
    </SettingsSection>

    <SettingsSection title="Audio">
      <SettingRow
        label="Audio uploaded"
        hint="The mix carries your microphone and any voice chat you recorded. Game only keeps both on this PC; a recording with no game-only track is then not uploaded. All tracks uploads every track."
      >
        <div class="segmented" role="radiogroup" aria-label="Audio uploaded">
          {#each AUDIO as a (a.value)}
            <button
              type="button"
              role="radio"
              class="btn h-7 px-3 font-normal {policy?.audio === a.value ? 'btn-secondary' : 'btn-ghost'}"
              aria-checked={policy?.audio === a.value}
              disabled={policyLocked}
              onclick={() => chooseAudio(a.value)}>{a.label}</button
            >
          {/each}
        </div>
      </SettingRow>
    </SettingsSection>

    <SettingsSection title="Network">
      <SettingRow
        label="Limit upload speed"
        hint="Applies to every upload, from its next part. Off sends as fast as the connection allows."
      >
        <div class="flex flex-col items-end gap-1">
          <div class="flex items-center gap-2">
            <input
              type="checkbox"
              role="switch"
              class="switch"
              aria-label="Limit upload speed"
              checked={limitMbit !== null}
              disabled={policyLocked}
              onchange={(e) => setLimit((e.currentTarget as HTMLInputElement).checked ? DEFAULT_LIMIT_MBIT : null)}
            />
            <input
              type="number"
              class="control h-8 w-20 px-2 text-sm tabular-nums"
              aria-label="Upload speed limit, in megabits a second"
              min="1"
              max="1000"
              step="1"
              value={limitMbit ?? ""}
              disabled={policyLocked || limitMbit === null}
              onchange={commitLimit}
            />
            <span class="text-sm text-muted">Mbit/s</span>
          </div>
          {#if limitRate}
            <span class="text-sm text-muted tabular-nums">About {limitRate}</span>
          {/if}
        </div>
      </SettingRow>
      <SettingRow
        label="On a metered connection"
        hint="Windows marks some connections as metered, such as a phone hotspot. Paused uploads carry on once the connection is not metered."
      >
        <div class="segmented" role="radiogroup" aria-label="On a metered connection">
          {#each METERED as m (m.value)}
            <button
              type="button"
              role="radio"
              class="btn h-7 px-3 font-normal {policy?.metered === m.value ? 'btn-secondary' : 'btn-ghost'}"
              aria-checked={policy?.metered === m.value}
              disabled={policyLocked}
              onclick={() => chooseMetered(m.value)}>{m.label}</button
            >
          {/each}
        </div>
      </SettingRow>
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
            oninput={() => {
              shapeError = null;
              clearLinkError();
            }}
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
