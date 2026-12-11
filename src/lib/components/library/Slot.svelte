<!--
  One art slot: a fixed box that may or may not have a picture in it yet.

  **Empty slots are rendered, not skipped.** A build with four items is a
  different thing from a game with no scoreboard, and a row that shrank to fit
  would say neither. The boxes are the shape of the information.

  Every slot starts blank and fills in when the CDN answers, so a row renders
  identically offline, just without pictures. The `title` carries what each one
  is, which is the whole of what a row with no art can tell you.

  The box owns only its fill and its clip. The caller passes the size and the
  corner in `extra`, since a portrait, a spell and an item differ in both.
-->

<script lang="ts">
import { championIcon, itemIcon, runeIcon, spellIcon, spellIconById } from "../../../icons";
import { iconVersion } from "../../stores/icons.svelte";

interface Props {
  /** Which lookup to use. `null` renders the empty box and asks for nothing. */
  kind?: "champion" | "item" | "spell" | "spell-id" | "rune" | null;
  key?: string | number;
  title?: string;
  /** Utility classes for the box's size and corner. */
  extra?: string;
}

const { kind = null, key = "", title = "", extra = "" }: Props = $props();

// `iconVersion()` is read first and its value discarded: it is the
// subscription. The lookups themselves are synchronous reads of a cache
// that `fillInArt` grows, and nothing else would tell this component the
// answer had changed.
const src = $derived.by(() => {
  iconVersion();
  switch (kind) {
    case "champion":
      return championIcon(String(key));
    case "item":
      return itemIcon(Number(key));
    case "spell":
      return spellIcon(String(key));
    case "spell-id":
      return spellIconById(Number(key));
    case "rune":
      return runeIcon(Number(key));
    default:
      return null;
  }
});
</script>

{#if kind === null}
  <span class="vod-slot vod-slot-empty block overflow-hidden bg-raised ring-1 ring-border ring-inset {extra}"></span>
{:else}
  <span class="vod-slot block overflow-hidden bg-raised {extra}" {title}>
    {#if src}
      <img {src} alt="" loading="lazy" class="block size-full object-cover" />
    {/if}
  </span>
{/if}
