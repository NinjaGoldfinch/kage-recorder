<!--
  The one word a recording's upload carries in the library and in the Uploads
  table: an icon, the word, a percentage for a row in flight, and for a failure
  a short reason under it. Never in the accent. The icon does not shrink; the
  words truncate, with the full ones in the tooltip.
-->

<script lang="ts">
import AlertTriangle from "@lucide/svelte/icons/alert-triangle";
import Clock from "@lucide/svelte/icons/clock";
import CloudCheck from "@lucide/svelte/icons/cloud-check";
import CloudUpload from "@lucide/svelte/icons/cloud-upload";
import Pause from "@lucide/svelte/icons/pause";
import RotateCw from "@lucide/svelte/icons/rotate-cw";
import type { Badge } from "../../cloud/words";

interface Props {
  badge: Badge;
  /** Leave the short reason out, for a table that says it elsewhere. */
  compact?: boolean;
}

const { badge, compact = false }: Props = $props();

const ICONS = {
  "cloud-upload": CloudUpload,
  clock: Clock,
  pause: Pause,
  "rotate-cw": RotateCw,
  alert: AlertTriangle,
  "cloud-check": CloudCheck,
} as const;
const Icon = $derived(ICONS[badge.icon]);
</script>

<span class="upload-badge flex max-w-full min-w-0 flex-col items-end {badge.tone}" title={badge.title}>
  <span class="inline-flex max-w-full items-center gap-1 text-xs">
    <Icon class="shrink-0" size={16} strokeWidth={1.5} aria-hidden="true" />
    <span class="badge-word truncate">{badge.word}</span>
    {#if badge.percent !== null}<span class="tabular-nums">{badge.percent}%</span>{/if}
  </span>
  {#if badge.sub && !compact}
    <span class="badge-sub block max-w-full truncate text-xs">{badge.sub}</span>
  {/if}
</span>
