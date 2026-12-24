<!--
  All ten players of the open recording, a table a side: the review rail's
  Scoreboard tab.

  Two lines a player, laid out as the web app's side panel lays them out: the
  champion over the lane, and the numbers over the items. The items are drawn
  under the number columns although they belong to the first cell, so the rail
  at its narrowest still has room for eight of them.

  Gold and damage come from match history alone, so a board that has only the
  live capture shows a dash for both.
-->

<script lang="ts">
import { parseScoreboard } from "../../../icons";
import type { RecordingRow, ScoreboardPlayer } from "../../../types";
import { runesOf } from "../../library/build";
import { boardSides, itemLine, shortFigure } from "../../review/board";
import Perks from "../library/Perks.svelte";
import Slot from "../library/Slot.svelte";

interface Props {
  recording: RecordingRow;
}

const { recording }: Props = $props();

const board = $derived(parseScoreboard(recording.scoreboard_json));
const sides = $derived(board ? boardSides(board, recording.win) : []);

const HEAD = "pr-1 text-right text-xs font-normal whitespace-nowrap text-muted";
const FIGURE = "pt-1.5 pr-1 text-right align-top whitespace-nowrap tabular-nums";
const SMALL = `${FIGURE} text-xs text-text-2`;
</script>

{#snippet short(n: number | null | undefined)}
  <span title={n == null ? "Not known until match history has the game" : n.toLocaleString("en")}
    >{shortFigure(n)}</span
  >
{/snippet}

{#snippet row(player: ScoreboardPlayer)}
  {@const under = [player.position, player.is_us ? "you" : null].filter(Boolean).join(" · ")}
  <tr
    class="board-row h-12 border-t border-border {player.is_us
      ? 'bg-raised shadow-[inset_3px_0_0_var(--color-accent)]'
      : ''}"
  >
    <th scope="row" class="relative pt-1.5 pr-1 pl-3 text-left align-top font-normal">
      <span class="flex h-9 items-center gap-2">
        <span class="relative shrink-0">
          <Slot kind="champion" key={player.champion} title={player.champion} extra="size-8 rounded-sm" />
          <span
            class="board-level absolute -right-1 -bottom-1 h-4 min-w-4 rounded-full bg-bg px-0.5 text-center text-xs leading-4 font-medium text-text tabular-nums ring-1 ring-border-strong"
            title="Level {player.level}">{player.level}</span
          >
        </span>
        <!-- A fixed width: a player with no rune page still lines up. -->
        <span class="w-7.5 shrink-0"><Perks {player} runes={runesOf(board, player)} small /></span>
        <span class="min-w-0 flex-1">
          <span class="board-name block truncate text-13 font-medium text-text" title={player.champion}
            >{player.champion}</span
          >
          {#if under}
            <span class="block truncate text-xs text-muted">{under}</span>
          {/if}
        </span>
      </span>
      <span
        class="board-items absolute top-6 left-full flex w-48 justify-end gap-0.5 pr-3"
        aria-hidden="true"
      >
        {#each itemLine(player) as id, i (i)}
          {@const extra = `size-4.5 rounded-sm${i === itemLine(player).length - 1 ? " ml-1" : ""}`}
          {#if id === null}
            <Slot {extra} />
          {:else}
            <Slot kind="item" key={id} title={`Item ${id}`} {extra} />
          {/if}
        {/each}
      </span>
    </th>
    <td class="{FIGURE} text-13 font-medium text-text"
      >{player.kills}/{player.deaths}/{player.assists}</td
    >
    <td class={SMALL}>{player.cs}</td>
    <td class={SMALL}>{@render short(player.gold)}</td>
    <td class="{SMALL} pr-3">{@render short(player.damage)}</td>
  </tr>
{/snippet}

{#if sides.length === 0}
  <p class="m-0 px-4 py-3 text-sm text-muted">No scoreboard was saved for this recording.</p>
{:else}
  {#each sides as side (side.name)}
    <section class="board-side pb-2">
      <p class="m-0 px-3 pt-3 pb-1 text-xs text-muted tabular-nums">
        <span class="text-sm font-medium text-text">{side.name}</span>
        {#if side.result !== null}
          &middot;
          <span class={side.result === "win" ? "text-win" : "text-loss"}
            >{side.result === "win" ? "Victory" : "Defeat"}</span
          >
        {/if}
        &middot; {side.kills}
        {side.kills === 1 ? "kill" : "kills"}
        {#if side.gold !== null}&middot; {shortFigure(side.gold)} gold{/if}
      </p>
      <table class="w-full table-fixed border-collapse text-sm" aria-label={side.name}>
        <!-- Fixed widths, so the two tables line up and the items, which sit
             under the last four columns, always fit them. -->
        <colgroup>
          <col />
          <col class="w-16" />
          <col class="w-8" />
          <col class="w-10" />
          <col class="w-14" />
        </colgroup>
        <thead>
          <tr class="h-7">
            <th scope="col" class="pl-3 text-left text-xs font-normal text-muted">Champion</th>
            <th scope="col" class={HEAD}>K/D/A</th>
            <th scope="col" class={HEAD}>CS</th>
            <th scope="col" class={HEAD}>Gold</th>
            <th scope="col" class="{HEAD} pr-3" title="Damage to champions">Dmg</th>
          </tr>
        </thead>
        <tbody>
          {#each side.players as player, i (i)}
            {@render row(player)}
          {/each}
        </tbody>
      </table>
    </section>
  {/each}
{/if}
