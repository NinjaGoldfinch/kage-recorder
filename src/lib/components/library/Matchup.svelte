<!--
  The lane matchup: "vs" and the one opponent who played our position, with
  their K/D/A and nothing else.

  **It replaced the ten team portraits**, and the trade is deliberate. Ten
  champions told you who was in the game; one tells you who you actually played
  against, which is the thing a person is reconstructing when they scan a
  library. The other nine, and the opponent's build, are still in
  `scoreboard_json` for the review page.

  One cell in the row's grid. Their numbers are plain text: only our own
  deaths are drawn in `loss`.
-->

<script lang="ts">
import { formatKda } from "../../../format";
import type { RecordingRow } from "../../../types";
import { laneOpponent } from "../../library/scoreboard";

const { row }: { row: RecordingRow } = $props();

const them = $derived(laneOpponent(row));
const kda = $derived(them === null ? null : formatKda(them.kills, them.deaths, them.assists));
</script>

{#if them === null}
  <!--
    No opponent is said in words, not drawn as an empty skeleton: a "vs" with
    nothing after it reads as a failed load, where "no matchup" reads as what
    it is. The cell is there either way, so nothing after it moves.
  -->
  <span class="vod-versus flex flex-col" data-unknown="true">
    <span class="vod-sub vod-versus-none text-xs text-muted">No matchup recorded</span>
  </span>
{:else}
  <span class="vod-versus flex flex-col">
    <span class="flex min-w-0 gap-1.5 text-sm">
      <span class="text-muted">vs</span>
      <span class="vod-versus-name truncate text-text-2">{them.champion}</span>
    </span>
    <span class="vod-versus-kda text-xs whitespace-nowrap text-text-2 tabular-nums">
      {#if kda !== null}{kda}{:else}&mdash;{/if}
    </span>
  </span>
{/if}
