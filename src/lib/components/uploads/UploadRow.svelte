<!--
  One upload in the queue, or one finished. Recording, state, progress, size and
  actions.

  The sentence that says why a row waits, or why it failed, goes in the Progress
  column with the bar. Everything the server said is interpolated as text, and
  a recording's title can be a file's name, so there is no `{@html}` here.
-->

<script lang="ts">
import { formatBytes, formatRelative, queueOrModeLabel } from "../../../format";
import type { RecordingRow } from "../../../types";
import {
  badgeFor,
  failureWords,
  formatHm,
  percent,
  progressLine,
  queuedWhy,
  recordingName,
  visibilityWords,
  waitWords,
} from "../../cloud/words";
import type { CloudPlan, UploadEntry } from "../../contract/types";
import { library } from "../../stores/library.svelte";
import {
  cancelUpload,
  copyVodLink,
  deleteCloudCopy,
  retryUpload,
  uploads,
} from "../../stores/uploads.svelte";
import ProgressBar from "../cloud/ProgressBar.svelte";
import UploadBadge from "../library/UploadBadge.svelte";

interface Props {
  entry: UploadEntry;
  finished?: boolean;
  plan: CloudPlan | null;
}

const { entry, finished = false, plan }: Props = $props();

const recording = $derived<RecordingRow | undefined>(
  library.rows.find((r) => r.id === entry.recordingId),
);
const flight = $derived(uploads.progress[entry.recordingId]);
const badge = $derived(badgeFor(entry, flight, plan));
const failed = $derived(entry.state === "failed" || entry.state === "over_quota");
const failure = $derived(failed ? failureWords(entry, plan) : null);
const inFlight = $derived(badge?.kind === "uploading");
const sent = $derived(flight?.bytesSent ?? entry.bytesSent);
const total = $derived(flight?.sourceBytes ?? entry.sourceBytes);

const matchup = $derived(recordingName(recording));

const detail = $derived.by(() => {
  const parts: string[] = [];
  if (recording) {
    parts.push(queueOrModeLabel(recording) ?? "—");
    parts.push(recording.win === null ? "—" : recording.win ? "Victory" : "Defeat");
    parts.push(formatRelative(recording.started_at));
  }
  const why = queuedWhy(entry.reason);
  if (why) parts.push(why);
  return parts.join(" · ");
});

// The recording ahead of this one, for the sentence of a row that waits behind it.
const ahead = $derived.by(() => {
  if (entry.waiting?.kind !== "behind") return null;
  const id = entry.waiting.recordingId;
  const row = library.rows.find((r) => r.id === id);
  return row ? recordingName(row) : null;
});

const sentence = $derived(
  failure
    ? failure.plain
    : entry.waiting
      ? waitWords(entry.waiting, entry, { clock: formatHm, ahead })
      : null,
);
const retryable = $derived(
  failed || entry.waiting?.kind === "backoff" || entry.waiting?.kind === "readOnly",
);

const visibility = $derived(entry.visibility ? visibilityWords(entry.visibility) : null);
// A link to a VOD that is being deleted is not offered.
const copyUrl = $derived(uploads.deleting[entry.recordingId] ? null : entry.vodUrl);

const BUTTON = "btn btn-ghost h-8 px-2";

let armed = $state(false);
let armTimer: ReturnType<typeof setTimeout> | undefined;
function onDeleteCopy() {
  if (armed) {
    armed = false;
    clearTimeout(armTimer);
    void deleteCloudCopy(entry.recordingId);
    return;
  }
  armed = true;
  clearTimeout(armTimer);
  armTimer = setTimeout(() => (armed = false), 4000);
}
$effect(() => () => clearTimeout(armTimer));
</script>

<tr class="upload-row border-t border-border align-top first:border-t-0" data-id={entry.recordingId}>
  <td class="min-w-0 px-4 py-3">
    <span class="block truncate text-sm font-medium" title={matchup}>{matchup}</span>
    <span class="mt-0.5 block text-13 text-muted"
      >{detail}<span class="tabular-nums lg:hidden">{detail ? " · " : ""}{formatBytes(entry.sourceBytes)}</span></span
    >
  </td>
  <td class="px-4 py-3">
    {#if badge}<span class="inline-flex"><UploadBadge {badge} compact /></span>{/if}
  </td>
  <td class="min-w-0 px-4 py-3">
    {#if finished}
      {#if visibility}
        <span class="upload-visibility text-13 text-muted">{visibility.word}. {visibility.plain}</span>
      {:else}
        <span class="text-13 text-muted">&mdash;</span>
      {/if}
    {:else}
      {#if inFlight || sent > 0}
        <span class="flex items-center gap-3">
          <ProgressBar percent={percent(sent, total)} active={inFlight} />
          <span class="text-13 text-text-2 tabular-nums">{percent(sent, total)}%</span>
        </span>
      {/if}
      {#if inFlight}
        <p class="mt-1 mb-0 text-13 text-muted tabular-nums">
          {progressLine({
            bytesSent: sent,
            sourceBytes: total,
            bytesPerSecond: flight?.bytesPerSecond ?? null,
            secondsRemaining: flight?.secondsRemaining ?? null,
          })}
        </p>
      {:else if sentence}
        <p class="upload-sentence m-0 text-13 {inFlight || sent > 0 ? 'mt-1' : ''} {failure ? failure.tone : 'text-text-2'}">
          {sentence}
        </p>
      {/if}
      {#if entry.lastError && (failed || entry.waiting?.kind === "backoff")}
        <p class="upload-reason mt-0.5 mb-0 text-13 text-muted wrap-anywhere">{entry.lastError}</p>
      {/if}
    {/if}
  </td>
  <td class="px-4 py-3 text-right text-sm whitespace-nowrap text-text-2 tabular-nums max-lg:hidden"
    >{formatBytes(entry.sourceBytes)}</td
  >
  <td class="px-4 py-3">
    <span class="flex justify-end gap-1">
      {#if finished}
        {#if copyUrl}
          <button type="button" class="{BUTTON} copy-link-btn" onclick={() => void copyVodLink(copyUrl)}>
            Copy link
          </button>
        {/if}
        <button
          type="button"
          class="{BUTTON} {armed ? 'btn-armed' : ''}"
          disabled={uploads.offline || uploads.deleting[entry.recordingId] === true}
          onclick={onDeleteCopy}
        >
          {armed ? "Delete?" : "Delete cloud copy"}
        </button>
      {:else}
        {#if retryable}
          <button
            type="button"
            class={BUTTON}
            disabled={uploads.offline}
            onclick={() => void retryUpload(entry.recordingId)}
          >
            {failed ? "Retry" : "Retry now"}
          </button>
        {/if}
        <button
          type="button"
          class={BUTTON}
          disabled={uploads.offline}
          onclick={() => void cancelUpload(entry.recordingId)}
        >
          {failed ? "Remove" : "Cancel"}
        </button>
      {/if}
    </span>
  </td>
</tr>
