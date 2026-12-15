<!--
  The League client pill, and the card it opens on hover.

  The pill shows the account and nothing else: the Riot ID, or why there is
  none ("League closed"). What the recorder is doing lives in the status bar
  (`StatusBar.svelte`). The card has the rest: who is signed in, where the
  client is on the way to a game, whether the recorder is ready, the last
  game it saved, and the Kage account uploads go to.

  Opens on hover and on keyboard focus, and a click pins it open until the
  next click, Escape, or a click elsewhere. **Every string here is worded by
  `lib/shell/client.ts`**; the raw phase never reaches the markup.

  The Kage account row reads the cloud store and fetches nothing. The summoner
  name comes from the League client and the display name from the server; both
  are interpolated as text, never `{@html}`.
-->

<script lang="ts">
import ArrowRight from "@lucide/svelte/icons/arrow-right";
import ChevronDown from "@lucide/svelte/icons/chevron-down";
import LoaderCircle from "@lucide/svelte/icons/loader-circle";
import { profileIcon } from "../../../icons";
import { refusalNote, softwareNote } from "../../settings/capture";
import {
  type ClientTone,
  clientPill,
  kageAccountRow,
  lastSavedLine,
  PHASE_STEPS,
  phaseLabel,
  phaseStep,
  type RecorderTone,
  recorderLine,
  splitRiotId,
} from "../../shell/client";
import { client } from "../../stores/client.svelte";
import { daemon, whenDaemonReachable } from "../../stores/daemon.svelte";
import { fillInProfileIcon, iconVersion } from "../../stores/icons.svelte";
import { library } from "../../stores/library.svelte";
import { loadCaptureStatus, settings } from "../../stores/settings.svelte";
import { openSettings } from "../../stores/settingsSection.svelte";
import { uploads } from "../../stores/uploads.svelte";

const CARD_ID = "client-card";

// The tone's colour as utilities. A closed client is a hollow dot. A recording
// is `ok`, as it is in the status bar: DESIGN.md's rule 3 gives `ok` to a
// healthy state, and the owner chose it for "the recorder is doing its job".
const PILL_TEXT: Record<ClientTone, string> = {
  checking: "text-muted",
  closed: "text-muted",
  online: "text-ok",
  error: "text-warn",
};
const PILL_DOT: Record<ClientTone, string> = {
  checking: "bg-muted",
  closed: "ring-1 ring-muted ring-inset",
  online: "bg-ok",
  error: "bg-warn",
};
const CHIP_TEXT: Record<RecorderTone, string> = {
  ok: "text-ok",
  busy: "text-text-2",
  recording: "text-ok",
  warn: "text-warn",
};

let hovering = $state(false);
let focused = $state(false);
let pinned = $state(false);
let closeTimer: number | undefined;
let root: HTMLElement;

const open = $derived(hovering || focused || pinned);

const pill = $derived(clientPill(client.lcu, client.failed));
const riotId = $derived(client.lcu?.connected ? splitRiotId(client.lcu.summoner) : null);
const step = $derived(phaseStep(client.lcu));
const capture = $derived.by(() => {
  const status = settings.captureStatus;
  return status ? { problem: refusalNote(status), software: softwareNote(status) } : null;
});
const recorder = $derived(recorderLine(client.game, client.elapsed, daemon.health?.state, capture));
const lastSaved = $derived(lastSavedLine(library.rows));
const account = $derived(kageAccountRow(uploads.status));
const iconId = $derived(client.lcu?.connected ? client.lcu.profile_icon_id : null);
const avatar = $derived.by(() => {
  iconVersion();
  return profileIcon(iconId);
});

// The card says whether the recorder can record, which the capture status
// answers. Settings only reads it when that view opens, so ask here too, once
// the daemon can answer; `refreshCaptureStatus` keeps it current after that.
whenDaemonReachable(() => void loadCaptureStatus());

$effect(() => {
  if (iconId !== null) void fillInProfileIcon(iconId);
});

// A pinned card closes on a click anywhere else, as a menu would.
$effect(() => {
  if (!pinned) return;
  const away = (e: PointerEvent) => {
    if (!root.contains(e.target as Node)) pinned = false;
  };
  document.addEventListener("pointerdown", away);
  return () => document.removeEventListener("pointerdown", away);
});

function enter() {
  window.clearTimeout(closeTimer);
  hovering = true;
}

// A short grace period, so the pointer can cross the gap between the pill and
// the card without the card closing under it.
function leave() {
  window.clearTimeout(closeTimer);
  closeTimer = window.setTimeout(() => (hovering = false), 160);
}

function onFocusOut(e: FocusEvent) {
  if (!root.contains(e.relatedTarget as Node | null)) focused = false;
}

function onKey(e: KeyboardEvent) {
  if (e.key === "Escape" && open) {
    pinned = false;
    hovering = false;
    focused = false;
    (root.querySelector(".client-pill") as HTMLElement | null)?.blur();
  }
}

function openCloud() {
  pinned = false;
  hovering = false;
  openSettings("cloud");
}
</script>

<div
  class="client-status relative flex-none"
  bind:this={root}
  role="presentation"
  onmouseenter={enter}
  onmouseleave={leave}
  onfocusin={() => (focused = true)}
  onfocusout={onFocusOut}
  onkeydown={onKey}
>
  <button
    type="button"
    class="client-pill chip inline-flex h-8 max-w-88 items-center gap-2 px-3 text-sm whitespace-nowrap aria-expanded:raised-ring"
    data-tone={pill.tone}
    aria-expanded={open}
    aria-controls={CARD_ID}
    onclick={() => (pinned = !pinned)}
  >
    {#if pill.glyph === "league"}
      <svg class="client-glyph flex-none {PILL_TEXT[pill.tone]}" viewBox="0 0 24 24" width="16" height="16" aria-hidden="true">
        <path d="M6 3h4v14h8l-2 4H6z" fill="currentColor" />
        <path d="M12 5.2a7 7 0 0 1 4.9 12H14.6A5.3 5.3 0 0 0 12 7z" fill="currentColor" opacity=".55" />
      </svg>
    {:else if pill.glyph === "spin"}
      <LoaderCircle
        class="flex-none animate-spin motion-reduce:animate-none {PILL_TEXT[pill.tone]}"
        size={16}
        strokeWidth={1.5}
        aria-hidden="true"
      />
    {:else}
      <span class="size-2 flex-none rounded-full {PILL_DOT[pill.tone]}" aria-hidden="true"></span>
    {/if}
    <span class="client-label selectable truncate font-medium">{pill.label}</span>
    {#if pill.detail}
      <span class="client-detail truncate text-muted">{pill.detail}</span>
    {/if}
    <ChevronDown class="flex-none text-muted" size={16} strokeWidth={1.5} aria-hidden="true" />
  </button>

  <div
    class="client-card absolute top-[calc(100%+8px)] right-0 z-30 w-75 card shadow-lg before:absolute before:-top-2 before:right-0 before:left-0 before:h-2 before:content-['']"
    id={CARD_ID}
    data-tone={pill.tone}
    hidden={!open}
  >
    <div class="flex items-center gap-3 border-b border-border px-4 py-3">
      <span class="client-avatar grid size-10 flex-none place-items-center overflow-hidden rounded-lg bg-raised font-medium text-muted">
        {#if avatar}
          <img class="size-full object-cover" src={avatar} alt="" draggable="false" />
        {:else}
          <span aria-hidden="true">{riotId?.name.charAt(0).toUpperCase() ?? "?"}</span>
        {/if}
      </span>
      <div class="flex min-w-0 flex-col gap-1">
        {#if riotId}
          <span class="client-name selectable truncate font-medium"
            >{riotId.name}{#if riotId.tag}<span class="client-tag font-normal text-muted">#{riotId.tag}</span>{/if}</span
          >
        {:else}
          <span class="client-name truncate font-medium">League client</span>
        {/if}
        <span class="client-conn inline-flex items-center gap-2 text-xs {PILL_TEXT[pill.tone]}">
          <span class="size-2 flex-none rounded-full {PILL_DOT[pill.tone]}" aria-hidden="true"></span>
          {#if client.lcu === null}
            Checking…
          {:else if client.lcu.error}
            Can't reach the client
          {:else if client.lcu.connected}
            Connected
          {:else}
            Not running
          {/if}
        </span>
      </div>
    </div>

    {#if step !== null}
      <div class="client-track border-b border-border px-4 py-3" aria-hidden="true">
        <div class="client-track-bar flex gap-1">
          {#each PHASE_STEPS as label, i (label)}
            <i
              class="h-1 flex-1 rounded-full {i < step ? 'bg-muted' : i === step ? 'bg-text' : 'bg-raised'}"
              data-at={i < step ? "done" : i === step ? "now" : "todo"}
            ></i>
          {/each}
        </div>
        <div class="mt-2 flex gap-1 text-xs text-muted">
          {#each PHASE_STEPS as label, i (label)}
            <span class="flex-1 truncate {i === step ? 'font-medium text-text' : ''}">{label}</span>
          {/each}
        </div>
      </div>
    {/if}

    <dl class="py-2">
      {#if client.lcu?.connected}
        <div class="flex justify-between gap-3 px-4 py-1.5 text-sm">
          <dt class="text-muted">Phase</dt>
          <dd class="truncate text-text-2">{phaseLabel(client.lcu.phase)}</dd>
        </div>
      {/if}
      <div class="flex justify-between gap-3 px-4 py-1.5 text-sm">
        <dt class="text-muted">Recorder</dt>
        <dd class="truncate text-text-2">
          <span
            class="client-chip rounded-sm border border-border px-1 text-xs tabular-nums {CHIP_TEXT[recorder.tone]}"
            data-tone={recorder.tone}
            title={recorder.title ?? undefined}>{recorder.text}</span
          >
        </dd>
      </div>
      <div class="flex justify-between gap-3 px-4 py-1.5 text-sm">
        <dt class="text-muted">Last saved</dt>
        <dd class="truncate text-text-2">{lastSaved ?? "Nothing yet"}</dd>
      </div>
    </dl>

    <div class="client-account flex items-center gap-3 border-t border-border px-4 py-2 text-sm">
      <span class="flex-none text-muted">Kage account</span>
      {#if account.text}
        <span class="client-account-name selectable ml-auto min-w-0 truncate text-text-2" title={account.text}
          >{account.text}</span
        >
      {/if}
      {#if account.action}
        <button
          type="button"
          class="client-account-action inline-flex flex-none items-center gap-1 rounded-md px-2 py-1 text-xs text-text-2 transition-colors hover:bg-raised hover:text-text"
          class:ml-auto={!account.text}
          onclick={openCloud}
        >
          {account.action}
          <ArrowRight size={16} strokeWidth={1.5} aria-hidden="true" />
        </button>
      {/if}
    </div>
  </div>
</div>
