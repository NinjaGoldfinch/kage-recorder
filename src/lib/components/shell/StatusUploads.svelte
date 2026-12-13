<!--
  The status bar's middle zone: one line about uploads, and the popover it
  opens.

  The line is decided by `cloud/line.ts` (`uploadLine`, pure and tested) and
  this only draws it. Nothing renders when the line is null. The action is a
  sibling button after the line, never inside it, because a button cannot hold
  a button.

  **The popover opens on a click only**, never on hover, and closes on Escape,
  on a click outside, or when an action is chosen. Its Escape handler is on
  this root and acts only while the popover is open, so a closed popover never
  swallows the key the review's hotkeys listen for on `document`.

  Everything a recording or the server said is interpolated as text, never
  `{@html}`.
-->

<script lang="ts">
import ArrowRight from "@lucide/svelte/icons/arrow-right";
import Clock from "@lucide/svelte/icons/clock";
import CloudCheck from "@lucide/svelte/icons/cloud-check";
import CloudOff from "@lucide/svelte/icons/cloud-off";
import CloudUpload from "@lucide/svelte/icons/cloud-upload";
import Pause from "@lucide/svelte/icons/pause";
import Play from "@lucide/svelte/icons/play";
import RotateCw from "@lucide/svelte/icons/rotate-cw";
import TriangleAlert from "@lucide/svelte/icons/triangle-alert";
import { showView } from "../../../router";
import { ACTION_LABEL, type LineAction, type LineIcon, uploadLine } from "../../cloud/line";
import {
  badgeFor,
  failureWords,
  formatHm,
  percent,
  progressLine,
  recordingName,
  waitWords,
} from "../../cloud/words";
import { library } from "../../stores/library.svelte";
import { openSettings } from "../../stores/settingsSection.svelte";
import { pauseAll, resumeAll, uploads } from "../../stores/uploads.svelte";
import ProgressBar from "../cloud/ProgressBar.svelte";

const POPOVER_ID = "upload-queue";
const ROWS_SHOWN = 4;

const ICONS = {
  "cloud-check": CloudCheck,
  "cloud-upload": CloudUpload,
  pause: Pause,
  "rotate-cw": RotateCw,
  alert: TriangleAlert,
  "cloud-off": CloudOff,
  clock: Clock,
} satisfies Record<LineIcon, unknown>;

let open = $state(false);
let root: HTMLElement;

const nameOf = (id: number) => recordingName(library.rows.find((r) => r.id === id));

const line = $derived(
  uploadLine({
    entries: uploads.entries,
    status: uploads.status,
    progress: uploads.progress,
    name: nameOf,
    clock: formatHm,
  }),
);
const Icon = $derived(line ? ICONS[line.icon] : null);
const plan = $derived(uploads.status?.plan ?? null);

const shown = $derived(uploads.queue.slice(0, ROWS_SHOWN));
const more = $derived(Math.max(0, uploads.queue.length - ROWS_SHOWN));

function rowView(entry: (typeof shown)[number]) {
  const flight = uploads.progress[entry.recordingId];
  const badge = badgeFor(entry, flight, plan);
  const failed = entry.state === "failed" || entry.state === "over_quota";
  const failure = failed ? failureWords(entry, plan) : null;
  const inFlight = badge?.kind === "uploading";
  const sent = flight?.bytesSent ?? entry.bytesSent;
  const total = flight?.sourceBytes ?? entry.sourceBytes;
  let second: string | null = null;
  if (inFlight) {
    second = progressLine(
      flight ?? {
        bytesSent: sent,
        sourceBytes: total,
        bytesPerSecond: null,
        secondsRemaining: null,
      },
    );
  } else if (failure) {
    second = failure.short;
  } else if (entry.waiting) {
    const ahead = entry.waiting.kind === "behind" ? nameOf(entry.waiting.recordingId) : null;
    second = waitWords(entry.waiting, entry, { clock: formatHm, ahead });
  }
  return {
    entry,
    name: nameOf(entry.recordingId),
    inFlight,
    pct: percent(sent, total),
    right: inFlight ? `${percent(sent, total)}%` : (badge?.word ?? ""),
    rightTone: inFlight ? "text-text-2" : (badge?.tone ?? "text-muted"),
    second,
  };
}

const rows = $derived(shown.map(rowView));

function act(action: LineAction) {
  open = false;
  switch (action) {
    case "openUploads":
      showView("uploads");
      return;
    case "manageCloud":
    case "linkCloud":
      openSettings("cloud");
      return;
    case "resume":
      void resumeAll();
      return;
  }
}

function openUploads() {
  open = false;
  showView("uploads");
}

function togglePause() {
  open = false;
  void (uploads.pausedAll ? resumeAll() : pauseAll());
}

const pauseDisabled = $derived(uploads.offline || (!uploads.pausedAll && !uploads.hasActive));

function onKey(e: KeyboardEvent) {
  // Only while open: a closed popover must not swallow the key.
  if (e.key !== "Escape" || !open) return;
  e.stopPropagation();
  open = false;
  (root.querySelector(".upload-line") as HTMLElement | null)?.focus();
}

$effect(() => {
  if (!open) return;
  const away = (e: PointerEvent) => {
    if (!root.contains(e.target as Node)) open = false;
  };
  document.addEventListener("pointerdown", away);
  return () => document.removeEventListener("pointerdown", away);
});

// A line that goes away takes its popover with it.
$effect(() => {
  if (!line) open = false;
});

const GHOST =
  "inline-flex flex-none items-center gap-1 rounded-md px-2 py-1 text-xs whitespace-nowrap text-text-2 transition-colors hover:bg-raised hover:text-text disabled:cursor-not-allowed disabled:opacity-50 disabled:hover:bg-transparent disabled:hover:text-text-2";
</script>

<div
  class="status-uploads relative flex min-w-0 flex-1 items-center gap-2"
  bind:this={root}
  role="presentation"
  onkeydown={onKey}
>
  {#if line && Icon}
    <button
      type="button"
      class="upload-line chip flex h-6 min-w-0 shrink items-center gap-2 px-2 whitespace-nowrap aria-expanded:raised-ring"
      data-kind={line.kind}
      title={line.title ?? undefined}
      aria-expanded={open}
      aria-controls={POPOVER_ID}
      onclick={() => (open = !open)}
    >
      <Icon class="flex-none {line.tone === 'text-text' ? 'text-text-2' : line.tone}" size={16} strokeWidth={1.5} aria-hidden="true" />
      <span class="upload-lead min-w-16 shrink truncate font-medium {line.tone}">{line.lead}</span>
      {#if line.percent !== null}
        <span class="w-16 flex-none"><ProgressBar percent={line.percent} active={true} /></span>
        <span class="upload-percent flex-none text-text-2 tabular-nums">{line.percent}%</span>
      {/if}
      {#if line.detail}
        <span class="upload-detail min-w-0 shrink-[10] truncate text-muted tabular-nums" title={line.detail}
          >{line.detail}</span
        >
      {/if}
    </button>
    {#if line.action}
      <button
        type="button"
        class="upload-action {GHOST}"
        disabled={line.action === "resume" && uploads.offline}
        onclick={() => line.action && act(line.action)}
      >
        {ACTION_LABEL[line.action]}
      </button>
    {/if}

    <div
      class="upload-popover absolute bottom-[calc(100%+8px)] left-0 z-30 w-80 card shadow-lg before:absolute before:right-0 before:-bottom-2 before:left-0 before:h-2 before:content-['']"
      id={POPOVER_ID}
      tabindex="-1"
      hidden={!open}
    >
      <div class="flex items-center gap-2 border-b border-border px-4 py-3">
        <span class="mr-auto font-medium">Uploads</span>
        <button type="button" class="popover-pause {GHOST}" disabled={pauseDisabled} onclick={togglePause}>
          {#if uploads.pausedAll}
            <Play size={16} strokeWidth={1.5} aria-hidden="true" />
            Resume all
          {:else}
            <Pause size={16} strokeWidth={1.5} aria-hidden="true" />
            Pause all
          {/if}
        </button>
        <button type="button" class="popover-open {GHOST}" onclick={openUploads}>
          Open Uploads
          <ArrowRight size={16} strokeWidth={1.5} aria-hidden="true" />
        </button>
      </div>

      {#if rows.length === 0}
        <p class="m-0 px-4 py-3 text-sm text-muted">Nothing in the queue</p>
      {:else}
        <ul class="m-0 list-none p-0 py-1">
          {#each rows as row (row.entry.recordingId)}
            <li class="popover-row px-4 py-2" data-id={row.entry.recordingId}>
              <div class="flex items-baseline justify-between gap-3 text-sm">
                <span class="truncate" title={row.name}>{row.name}</span>
                <span class="flex-none text-xs tabular-nums {row.rightTone}">{row.right}</span>
              </div>
              {#if row.inFlight}
                <div class="mt-1"><ProgressBar percent={row.pct} active={true} /></div>
              {/if}
              {#if row.second}
                <div class="mt-1 truncate text-xs text-muted tabular-nums" title={row.second}>{row.second}</div>
              {/if}
            </li>
          {/each}
        </ul>
        {#if more > 0}
          <p class="popover-more m-0 px-4 pb-3 text-xs text-muted">and {more} more</p>
        {/if}
      {/if}
    </div>
  {/if}
</div>
