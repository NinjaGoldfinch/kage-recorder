<!--
  A table of uploads in a card: the queue, or the finished ones. The Size column
  is left out below `lg` and joins the recording's muted line instead.
-->

<script lang="ts">
import type { CloudPlan, UploadEntry } from "../../contract/types";
import UploadRow from "./UploadRow.svelte";

interface Props {
  entries: UploadEntry[];
  finished?: boolean;
  plan: CloudPlan | null;
  label: string;
}

const { entries, finished = false, plan, label }: Props = $props();
</script>

<div class="card overflow-hidden">
  <table class="w-full table-fixed border-collapse text-left" aria-label={label}>
    <colgroup>
      <col class="w-60" />
      <col class="w-36" />
      <col />
      <col class="w-24 max-lg:hidden" />
      <col class={finished ? "w-48" : "w-44"} />
    </colgroup>
    <thead>
      <tr class="h-9 text-xs text-muted">
        <th class="px-4 text-left font-normal">Recording</th>
        <th class="px-4 text-left font-normal">State</th>
        <th class="px-4 text-left font-normal">Progress</th>
        <th class="px-4 text-right font-normal max-lg:hidden">Size</th>
        <th class="px-4 text-right font-normal"><span class="sr-only">Actions</span></th>
      </tr>
    </thead>
    <tbody>
      {#each entries as entry (entry.recordingId)}
        <UploadRow {entry} {finished} {plan} />
      {/each}
    </tbody>
  </table>
</div>
