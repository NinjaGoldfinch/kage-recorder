<!--
  Our line: K/D/A, the ratio, and CS with CS per minute.

  Our deaths are drawn in `loss`, as DESIGN.md's match row draws them: the one
  number people look for first. Built from the three integers rather than by
  splitting `formatKda`'s string, so nothing here parses its own output;
  `formatKda` still owns the all-three-or-nothing rule, which is why the
  condition is on it.
-->

<script lang="ts">
import { formatKda, kdaRatio } from "../../../format";
import { csPerMinute } from "../../library/scoreboard";

interface Props {
  kills: number | null;
  deaths: number | null;
  assists: number | null;
  cs: number | null;
  /** The game's length. */
  durationS: number | null;
}

const { kills, deaths, assists, cs, durationS }: Props = $props();

const kda = $derived(formatKda(kills, deaths, assists));
const ratio = $derived(kdaRatio(kills, deaths, assists));
const perMinute = $derived(csPerMinute(cs, durationS));
</script>

<span class="vod-cell vod-stats flex flex-col">
  <span class="vod-value vod-kda text-15 font-medium tabular-nums">
    {#if kda === null}
      <span class="vod-missing text-muted">&mdash;</span>
    {:else}
      {kills}<span class="vod-slash text-muted">{" / "}</span><span class="vod-deaths text-loss"
        >{deaths}</span
      ><span class="vod-slash text-muted">{" / "}</span>{assists}
    {/if}
  </span>
  <span class="vod-sub text-xs text-text-2 tabular-nums">{#if ratio}{ratio}{:else}&nbsp;{/if}</span>
  <span class="vod-sub text-xs text-muted tabular-nums">
    {#if cs === null}&nbsp;{:else}{cs} CS{#if perMinute}&nbsp;&middot; {perMinute}{/if}{/if}
  </span>
</span>
