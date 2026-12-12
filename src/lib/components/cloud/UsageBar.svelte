<!--
  The cloud storage in use. DESIGN.md's Bars draw a share of a maximum; this one
  has two parts side by side, what is stored and what the upload in progress
  holds, and the rest of the track is free. The stored part is `warn` when the
  two between them fill the plan. The line under it says the figures.
-->

<script lang="ts">
import { usageParts } from "../../cloud/words";
import type { CloudPlan, CloudUsage } from "../../contract/types";

interface Props {
  plan: CloudPlan;
  usage: CloudUsage;
}

const { plan, usage }: Props = $props();
const parts = $derived(usageParts(plan, usage));
</script>

<div>
  <span class="flex h-1 w-full overflow-hidden rounded-full bg-raised" aria-hidden="true">
    <span class="block h-1 {parts.full ? 'bg-warn' : 'bg-text-2'}" style:width="{parts.usedPct}%"></span>
    <span class="block h-1 bg-muted" style:width="{parts.heldPct}%"></span>
  </span>
  <p class="usage-line mt-2 mb-0 text-13 text-muted tabular-nums">{parts.line}</p>
</div>
