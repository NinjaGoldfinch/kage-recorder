<!--
  The upload queue: what is going, what waits and why, what failed and what has
  finished. The daemon owns the queue and this only shows and asks.
-->

<script lang="ts">
import { planName } from "../../cloud/words";
import { pauseAll, resumeAll, uploads } from "../../stores/uploads.svelte";
import UsageBar from "../cloud/UsageBar.svelte";
import UploadTable from "./UploadTable.svelte";

const plan = $derived(uploads.status?.plan ?? null);
const usage = $derived(uploads.status?.usage ?? null);
const loaded = $derived(uploads.entries !== null);
</script>

<header class="mb-2 flex flex-wrap items-end justify-between gap-x-8 gap-y-4">
  <h2 class="m-0 text-32 font-medium">Uploads</h2>
  <button
    type="button"
    class="btn h-8 btn-secondary px-3"
    disabled={uploads.offline || (!uploads.pausedAll && !uploads.hasActive)}
    onclick={() => void (uploads.pausedAll ? resumeAll() : pauseAll())}
  >
    {uploads.pausedAll ? "Resume all" : "Pause all"}
  </button>
</header>
<p class="mt-0 mb-6 text-sm text-muted">
  One recording at a time, oldest first. Nothing is sent from champion select until the
  end-of-game screen.
</p>

<section class="card mb-6 p-4" aria-label="Plan and storage">
  {#if uploads.status === null}
    {#if uploads.statusError}
      <p class="m-0 text-sm text-warn">Couldn't read the account: {uploads.statusError}</p>
    {:else}
      <p class="m-0 text-sm text-muted">Reading the account…</p>
    {/if}
  {:else if !uploads.status.linked}
    <p class="m-0 text-sm text-muted">This PC is not linked. Link it in Settings → Cloud to upload.</p>
  {:else}
    <p class="m-0 mb-3 text-sm font-medium">
      {plan ? `${planName(plan)} plan` : "Plan"}
    </p>
    {#if plan && usage}
      <UsageBar {plan} {usage} />
    {:else}
      <p class="m-0 text-13 text-muted">Not known yet</p>
    {/if}
  {/if}
</section>

<h3 class="m-0 mb-2 text-base font-medium">In the queue</h3>
{#if uploads.listError}
  <p class="m-0 mb-6 text-sm text-warn">Couldn't read the upload queue: {uploads.listError}</p>
{/if}
{#if !loaded}
  {#if !uploads.listError}<p class="m-0 mb-6 text-sm text-muted">Reading the queue…</p>{/if}
{:else if uploads.queue.length === 0}
  <p class="m-0 mb-6 text-sm text-muted">Nothing in the queue. Upload a recording from the library.</p>
{:else}
  <div class="mb-6">
    <UploadTable entries={uploads.queue} {plan} label="In the queue" />
  </div>
{/if}

{#if uploads.finished.length > 0}
  <h3 class="m-0 mb-2 text-base font-medium">Finished</h3>
  <UploadTable entries={uploads.finished} finished {plan} label="Finished" />
{/if}
