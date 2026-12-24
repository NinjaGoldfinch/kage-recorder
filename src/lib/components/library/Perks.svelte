<!--
  A player's summoner spells and rune page, as a 2×2 block beside the portrait.

  Order is load-bearing: the grid fills by column, so the four slots land as
  spell 1, spell 2 | keystone, secondary tree. Each slot is 28px, or 14px when
  `small`, for the review's scoreboard; spells have rounded corners and runes are round, which is how the game draws each.

  **A game with no rune page draws no rune slots** (#281). Augment modes such
  as ARAM Mayhem have none, so two empty frames would stand for a page that
  never existed rather than one that is missing. The column is `auto`, and the
  shared grid keeps every other column where it is.

  Only our block is drawn in the library; everybody's is on the review page.
-->

<script lang="ts">
import type { ScoreboardPlayer, ScoreboardRunes } from "../../../types";
import Slot from "./Slot.svelte";

interface Props {
  player: ScoreboardPlayer | null;
  runes: ScoreboardRunes | null;
  /** 14px slots, for a table row. */
  small?: boolean;
}

const { player, runes, small = false }: Props = $props();

const size = $derived(small ? "size-3.5" : "size-7");

type SlotSpec = {
  kind: "spell" | "spell-id" | "rune" | null;
  key: string | number;
  title: string;
  extra: string;
};

// Names when the scoreboard was captured live, ids when it was rebuilt from
// match history. Both find the art; neither is converted into the other,
// because that would need the CDN in a path that only talks to the League
// client.
const spells = $derived.by((): SlotSpec[] => {
  const named =
    player === null
      ? []
      : player.spells.length > 0
        ? player.spells.map((s) => ({
            kind: "spell" as const,
            key: s,
            title: s,
            extra: `vod-spell ${size} rounded`,
          }))
        : (player.spell_ids ?? []).map((id) => ({
            kind: "spell-id" as const,
            key: id,
            title: `Spell ${id}`,
            extra: `vod-spell ${size} rounded`,
          }));
  const empty: SlotSpec = { kind: null, key: "", title: "", extra: `vod-spell ${size} rounded` };
  return [...named.slice(0, 2), ...Array(Math.max(0, 2 - named.length)).fill(empty)];
});

const page = $derived(
  runes === null
    ? []
    : [
        {
          kind: "rune" as const,
          key: runes.keystone_id,
          title: runes.keystone || "Keystone",
          extra: `vod-rune ${size} rounded-full`,
        },
        {
          kind: "rune" as const,
          key: runes.secondary_tree_id,
          title: "Secondary tree",
          extra: `vod-rune ${size} rounded-full`,
        },
      ],
);
</script>

<span class="vod-perks grid grid-flow-col grid-rows-2 {small ? 'gap-px' : 'gap-1'}" aria-hidden="true">
  {#each [...spells, ...page] as slot, i (i)}
    <Slot kind={slot.kind} key={slot.key} title={slot.title} extra={slot.extra} />
  {/each}
</span>
