<!--
  One recording in the library.

  **No `{@html}` anywhere in this file, and that is the point of the
  migration.** `db::reconcile` imports whatever video file the user drops into
  the recordings folder, so a filename is untrusted input and `vodTitle` falls
  back to it. v1 guarded every one of these with `escapeHtml` / `escapeAttr`
  around a template string; Svelte's default text interpolation replaces both,
  and `{@html}` opts straight back out of the thing that made this safe.

  **Every column can be absent, and a row that hid the slot when it is would
  read as a different shape per recording**, which is exactly what makes a list
  scannable or not. An em dash keeps the lines where they are and says so out
  loud. `frontend.md`'s fallback table is the specification for this.

  The row is DESIGN.md's match row: a card with a 3px result stripe at its left
  edge, the result word, the game's queue, patch and rank, our champion with
  its level and lane, our K/D/A and build, the lane opponent as text, and one
  menu. It is a row of the list's grid (see `Library.svelte`): each part below
  is one column, so the columns line up down the list.
-->

<script lang="ts">
import Pin from "@lucide/svelte/icons/pin";
import {
  formatBytes,
  formatClock,
  formatDateTime,
  formatRelative,
  lpLabel,
  patchLabel,
  queueOrModeLabel,
  rankLabel,
  vodHeading,
  vodTitle,
} from "../../../format";
import { parseScoreboard } from "../../../icons";
import type { RecordingRow } from "../../../types";
import type { Badge } from "../../cloud/words";
import { runesOf } from "../../library/build";
import { recordedWithout } from "../../library/problems";
import { laneOpponent, outcomeAttr, selfPlayer } from "../../library/scoreboard";
import Build from "./Build.svelte";
import Matchup from "./Matchup.svelte";
import Perks from "./Perks.svelte";
import RoleIcon from "./RoleIcon.svelte";
import RowActions from "./RowActions.svelte";
import Slot from "./Slot.svelte";
import StatLine from "./StatLine.svelte";
import UploadBadge from "./UploadBadge.svelte";

interface Props {
  row: RecordingRow;
  onopen: (row: RecordingRow) => void;
  onpin: (row: RecordingRow) => void;
  ondelete: (row: RecordingRow) => void;
  oninspect: (row: RecordingRow) => void;
  showInspect: boolean;
  /** What the recording's upload says, or null for none. */
  badge?: Badge | null;
  /** The recording has no upload, so the row offers one. */
  canUpload?: boolean;
  onupload?: (row: RecordingRow) => void;
  /** The VOD's address on the site, for the menu's Copy link. */
  vodUrl?: string | null;
  oncopylink?: (url: string) => void;
}

const {
  row,
  onopen,
  onpin,
  ondelete,
  oninspect,
  showInspect,
  badge = null,
  canUpload = false,
  onupload = () => {},
  vodUrl = null,
  oncopylink = () => {},
}: Props = $props();

const title = $derived(vodTitle(row));
const queue = $derived(queueOrModeLabel(row));
const patch = $derived(patchLabel(row.patch));
const rank = $derived(rankLabel(row.tier, row.division));
// Only beside a rank. LP with no tier is a number with no scale, and the
// column can be in that state: `fill_ranked` writes all three together, but
// a row from before migration 10 has neither.
const lp = $derived(rank === null ? null : lpLabel(row.lp_after));
const length = $derived(row.duration_s === null ? null : formatClock(row.duration_s));

const us = $derived(selfPlayer(row));
const ourRunes = $derived(runesOf(parseScoreboard(row.scoreboard_json), us));
// The scoreboard's own position first; the recording's `role` where a board
// predates positions. It decides whether our build has a boots box.
const ourPosition = $derived(us?.position ?? row.role);

// Said once, in the first block, beside the stripe. The word is what makes the
// row readable without colour, since green and red are exactly the pair a
// red-green deficiency cannot separate.
//
// Absent when the result is unknown, which is unambiguous rather than a gap:
// a word is on every decided row, so no word means undecided. Nothing in the
// data tells a remake from an unknown result, so there is no "Remake".
const outcomeWord = $derived(row.win === null ? null : row.win ? "Victory" : "Defeat");
const stripe = $derived(row.win === null ? "bg-muted" : row.win ? "bg-win" : "bg-loss");
const wordColour = $derived(row.win ? "text-win" : "text-loss");

// What a capture failure cost this recording (#10), from its diagnostics:
// short in the row, every reason in the tooltip. It has the slack column to
// itself, so a row that says it is still the same shape as one that does not.
const without = $derived(recordedWithout(row.diagnostics_json));

function onCardKey(e: KeyboardEvent) {
  if (e.key !== "Enter" && e.key !== " ") return;
  // The menu's buttons are reachable by Tab. Enter on a focused button has to
  // stay the button's, so this must not swallow it.
  if ((e.target as HTMLElement).closest("button")) return;
  e.preventDefault();
  onopen(row);
}
</script>

<!--
  **Inherited, and flagged rather than quietly redesigned.** A focusable,
  clickable `role="listitem"` is what v1's markup already did, and the whole
  row being the click target is the interaction people are used to. ARIA has no
  good role for an activatable list item, so the honest options are to leave it
  as it is or to put a real button inside every row, which is a UX change and
  not what WS4.3 is for. Worth its own issue; not worth a silent decision here.

  The keyboard half is real and is not suppressed: `onCardKey` handles Enter
  and Space and steps aside for the buttons inside.
-->
<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<article
  class="vod-row group card relative col-span-full grid cursor-pointer grid-cols-subgrid items-center py-3 pr-3 pl-5 transition-colors *:min-w-0 hover:border-border-strong hover:bg-raised"
  role="listitem"
  tabindex="0"
  data-id={row.id}
  data-outcome={outcomeAttr(row.win)}
  aria-label={vodHeading(row, laneOpponent(row)?.champion ?? null)}
  onclick={() => onopen(row)}
  onkeydown={onCardKey}
>
  <span
    class="vod-stripe absolute top-3 bottom-3 left-0 w-0.75 rounded-r-full {stripe}"
    aria-hidden="true"
  ></span>

  <!--
    What the game was and how it went, in a few short lines rather than
    columns: none of them is a number worth comparing down the list. They
    answer "is this the game I mean", which is read once per row.
  -->
  <span class="vod-meta flex flex-col gap-0.5">
    {#if outcomeWord !== null || row.pinned}
      <span class="flex items-center gap-1.5">
        {#if outcomeWord !== null}
          <span class="vod-outcome font-medium {wordColour}">{outcomeWord}</span>
        {/if}
        {#if row.pinned}
          <span class="vod-pinned inline-flex text-muted" title="Pinned">
            <Pin size={12} strokeWidth={1.5} aria-hidden="true" />
            <span class="sr-only">Pinned</span>
          </span>
        {/if}
      </span>
    {/if}
    <span class="vod-line text-sm text-text-2">
      {#if queue === null}
        <span class="vod-queue vod-missing text-muted">&mdash;</span>
      {:else}
        <span class="vod-queue">{queue}</span>
      {/if}{#if patch !== null}<span class="vod-sub">&nbsp;&middot; {patch}</span>{/if}
    </span>
    <span class="vod-rank text-xs text-text-2">
      {#if rank === null}
        <span class="vod-missing text-muted">&mdash;</span>
      {:else}
        <span title="The rank this game was played at">{rank}</span>{#if lp !== null}&nbsp;&middot;
          <span class="font-mono text-accent">{lp}</span>{/if}
      {/if}
    </span>
    <!--
      The champion is the portrait and the role its badge, so a row that has
      one says neither in words. A recording with no champion gets its title
      instead, which for a file `reconcile` imported is the filename: the one
      thing that identifies it, and drawn nowhere else. It is kept out of the
      column's width, so a long filename truncates instead of widening it.
    -->
    {#if row.champion === null}
      <span class="vod-sub text-xs text-muted">
        <span class="vod-champ block w-0 min-w-full truncate" {title}>{title}</span>
      </span>
    {/if}
    <span class="vod-when text-xs whitespace-nowrap text-muted tabular-nums">
      {#if length === null}
        <span class="vod-missing">&mdash;</span>
      {:else}{length}{/if}
      &middot;
      <span class="vod-size">{formatBytes(row.size_bytes)}</span>
      &middot;
      <time datetime={new Date(row.started_at).toISOString()} title={formatDateTime(row.started_at)}
        >{formatRelative(row.started_at)}</time
      >
    </span>
  </span>

  <!--
    Our level and role on our portrait, and nothing of the opponent's: the
    opponent is the one who played the same lane, so a second badge would say
    the same thing twice.
  -->
  <span class="vod-champion flex items-center gap-3">
    <span class="vod-portrait-wrap relative">
      <Slot
        kind="champion"
        key={row.champion ?? ""}
        title={row.champion ?? ""}
        extra="vod-portrait size-14 rounded-md"
      />
      <RoleIcon role={row.role} />
      {#if us?.level}
        <span
          class="vod-level absolute -right-2 -bottom-2 flex h-5 min-w-5 items-center justify-center rounded-sm bg-bg px-1 font-mono text-xs font-medium ring-1 ring-border-strong ring-inset"
          title={`Level ${us.level}`}>{us.level}</span
        >
      {/if}
    </span>
    <Perks player={us} runes={ourRunes} />
  </span>

  <StatLine kills={row.kda_k} deaths={row.kda_d} assists={row.kda_a} cs={row.cs} durationS={row.duration_s} />

  <Build player={us} position={ourPosition} />

  <Matchup {row} />

  <span class="vod-slack flex flex-col items-end justify-center gap-0.5">
    {#if without}
      <span class="vod-without max-w-full truncate text-xs text-warn" title={without.full}>{without.short}</span>
    {/if}
    {#if badge}
      <UploadBadge {badge} />
    {:else if canUpload}
      <!-- Shown by the row's hover or focus, with no transition: a hover may
           change colour and background only. Still focusable while hidden. -->
      <button
        type="button"
        class="vod-upload btn btn-ghost h-8 px-3 opacity-0 group-focus-within:opacity-100 group-hover:opacity-100 focus-visible:opacity-100"
        onclick={(e) => {
          e.stopPropagation();
          onupload(row);
        }}
        onkeydown={(e) => e.stopPropagation()}
      >
        Upload
      </button>
    {/if}
  </span>

  <RowActions
    {row}
    {onpin}
    {ondelete}
    {oninspect}
    {showInspect}
    {canUpload}
    {onupload}
    {vodUrl}
    {oncopylink}
  />
</article>
