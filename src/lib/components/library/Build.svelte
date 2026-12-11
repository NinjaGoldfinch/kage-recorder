<!--
  Our build: a 4×2 grid of 34px slots, the trinket always top right. The last
  column is a little wider and its slots sit against the right edge, so the
  trinket and a bot laner's boots stand clear of the items.

  `buildBoxes` decides which item goes in which box, including the one rule
  worth knowing here: an eighth box exists only for a bot laner, for the boots
  the role quest moves out of the inventory. Every other role's grid simply
  stops at seven, because its role slot holds a quest token rather than an
  item and an empty box would read as a missing one.

  **Empty boxes are rendered, not skipped.** A build with four items is a
  different thing from a game with no scoreboard, and a grid that shrank to
  fit would say neither. The boxes are the shape of the information.
-->

<script lang="ts">
import type { ScoreboardPlayer } from "../../../types";
import { buildBoxes, TRINKET_BOX } from "../../library/build";
import Slot from "./Slot.svelte";

interface Props {
  player: ScoreboardPlayer | null;
  /** The player's own position; see `buildBoxes`. */
  position: string | null | undefined;
}

const { player, position }: Props = $props();

const boxes = $derived(buildBoxes(player, position));

// The fourth column holds the trinket and the boots box; both stand off to
// the right of the three item columns.
function slotClass(i: number): string {
  const base = "size-8.5 rounded";
  const end = i % 4 === 3 ? " justify-self-end" : "";
  return `${base}${i === TRINKET_BOX ? " vod-trinket" : ""}${end}`;
}
</script>

<span
  class="vod-items grid grid-cols-[repeat(3,--spacing(8.5))_--spacing(9.5)] gap-1"
  aria-hidden="true"
>
  {#each boxes as id, i (i)}
    {#if id === null}
      <Slot extra={slotClass(i)} />
    {:else}
      <Slot kind="item" key={id} title={`Item ${id}`} extra={slotClass(i)} />
    {/if}
  {/each}
</span>
