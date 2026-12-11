<!--
  The four figures beside the "Library" heading: Games, Win rate, Recorded and
  On disk. Plain figures with a small label above and a small line below, with
  no tiles, cards or bars.

  Computed over the **filtered** rows so they track the filters. The win rate's
  small line is only the wins and losses, never a caption naming the filter;
  `libraryStats` owns that rule and has the tests for it.
-->

<script lang="ts">
import { formatBytes, formatSpan } from "../../../format";
import type { LibraryStats } from "../../library/stats";

const { stats }: { stats: LibraryStats } = $props();
</script>

<dl class="stats-bar flex flex-wrap gap-x-8 gap-y-4">
  {#each [
    { label: "Games", value: String(stats.games), sub: stats.gamesSub },
    { label: "Win rate", value: stats.winrate, sub: stats.winrateSub },
    { label: "Recorded", value: formatSpan(stats.playtime), sub: stats.playtimeSub },
    {
      label: "On disk",
      value: formatBytes(stats.diskBytes),
      sub: stats.diskFreeBytes !== null ? `${formatBytes(stats.diskFreeBytes)} free` : "",
    },
  ] as stat (stat.label)}
    <div class="stat flex flex-col gap-0.5">
      <dt class="stat-label text-xs text-muted">{stat.label}</dt>
      <dd class="stat-value m-0 font-mono text-xl font-medium tabular-nums">{stat.value}</dd>
      <dd class="stat-sub m-0 min-h-4 text-xs text-muted tabular-nums">{stat.sub}</dd>
    </div>
  {/each}
</dl>
