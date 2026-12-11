<!--
  The label-plus-hint-plus-control shape every setting uses.

  A component rather than repeated markup because the hint is the part most
  likely to be forgotten, and a row without one reads as a control with no
  explanation. The control goes in the default slot.
-->

<script lang="ts">
import type { Snippet } from "svelte";

interface Props {
  label: string;
  /** The short explanation under the label. Optional: a few rows carry their
   *  hint as richer markup and pass `copy` instead. */
  hint?: string | null;
  /** Replaces `hint` for the rows that need a list or emphasis in it. */
  copy?: Snippet;
  children: Snippet;
}

const { label, hint = null, copy, children }: Props = $props();
</script>

<div class="flex items-center justify-between gap-4 py-3">
  <div class="min-w-0">
    <span class="text-sm font-medium">{label}</span>
    {#if copy}{@render copy()}{:else if hint}<p class="mt-0.5 mb-0 text-13 text-muted">{hint}</p>{/if}
  </div>
  <div class="shrink-0">{@render children()}</div>
</div>
