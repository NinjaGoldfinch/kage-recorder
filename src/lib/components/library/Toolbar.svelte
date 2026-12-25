<!--
  Search, the three derived filters, the result filter, pinned-only and sort.
  The two folder actions, rescan and refresh, are in the library's heading
  line, so this row fits one line on a wide window.

  Where the toolbar itself is narrower than 66rem, "Pinned only" becomes an
  icon (its words stay for a screen reader, and as the tooltip) and the selects
  and result buttons lose some padding. With ranked, draft and ARAM games the
  full row needs about 1029px, more than the smallest window has. The width is
  the toolbar's own, so a scrollbar is counted. The search box is never under
  11.5rem, which its placeholder needs beside the room Chromium keeps for the
  clear button. A longer queue name can still wrap the row.

  The result filter is DESIGN.md's segmented control, with one departure: its
  items are buttons with `aria-pressed`, not links with `aria-current`, because
  the window has no URLs. "Pinned only" is a toggle button on the same
  pressed/ghost pair.

  The three derived filters used to ship with only their "All" option in the
  markup, and `library.ts` filled the rest from the rows actually in the
  library, because patch cannot be enumerated ahead of time and the other two
  would otherwise offer choices that match nothing. They are still built from
  the rows; what has gone is the hand-written `select.remove(1)` loop that
  rebuilt the `<option>` list in place.
-->

<script lang="ts">
import ChevronDown from "@lucide/svelte/icons/chevron-down";
import Pin from "@lucide/svelte/icons/pin";
import Search from "@lucide/svelte/icons/search";
import { ANY } from "../../library/filters";
import { library } from "../../stores/library.svelte";

const controls = library.controls;

const RESULTS = [
  { value: ANY, label: "All" },
  { value: "wins", label: "Wins" },
  { value: "losses", label: "Losses" },
] as const;
</script>

<div class="toolbar @container mb-4 flex flex-wrap items-center gap-2">
  <div class="search-field relative min-w-46 flex-1">
    <Search
      size={16}
      strokeWidth={1.5}
      class="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted"
      aria-hidden="true"
    />
    <input
      type="search"
      class="h-9 w-full control pr-3 pl-9 [font-family:inherit] text-sm"
      placeholder="Search champion&hellip;"
      aria-label="Search champion"
      bind:value={controls.champion}
    />
  </div>

  {#each library.facets as facet (facet.id)}
    <span class="relative inline-flex">
      <select
        class="h-8 appearance-none control pr-8 pl-3 [font-family:inherit] text-sm @max-[66rem]:pr-7 @max-[66rem]:pl-2 disabled:cursor-not-allowed disabled:opacity-50"
        aria-label={facet.ariaLabel}
        disabled={facet.disabled}
        bind:value={controls[facet.id]}
      >
        {#each facet.options as option (option.value)}
          <!-- The label is a text node, never markup: `game_mode` reaches it
               straight from Live Client Data. -->
          <option value={option.value}>{option.label}</option>
        {/each}
      </select>
      <ChevronDown
        size={16}
        strokeWidth={1.5}
        class="pointer-events-none absolute top-1/2 right-2 -translate-y-1/2 text-muted"
        aria-hidden="true"
      />
    </span>
  {/each}

  <div
    role="group"
    aria-label="Filter by result"
    class="inline-flex flex-wrap gap-0.5 rounded-[10px] bg-surface p-0.5 ring-1 ring-border ring-inset"
  >
    {#each RESULTS as result (result.value)}
      {@const pressed = controls.outcome === result.value}
      <button
        type="button"
        aria-pressed={pressed}
        class="btn h-7 px-3 font-normal @max-[66rem]:px-2 {pressed ? 'btn-secondary' : 'btn-ghost'}"
        onclick={() => (controls.outcome = result.value)}
      >
        {result.label}
      </button>
    {/each}
  </div>

  <button
    type="button"
    aria-pressed={controls.pinnedOnly}
    title="Pinned only"
    class="pinned-only btn relative h-8 px-3 @max-[66rem]:w-8 @max-[66rem]:px-0 {controls.pinnedOnly ? 'btn-secondary' : 'btn-ghost'}"
    onclick={() => (controls.pinnedOnly = !controls.pinnedOnly)}
  >
    <Pin size={16} strokeWidth={1.5} aria-hidden="true" />
    <span class="@max-[66rem]:sr-only">Pinned only</span>
  </button>

  <span class="relative inline-flex">
    <select
      class="h-8 appearance-none control pr-8 pl-3 [font-family:inherit] text-sm @max-[66rem]:pr-7 @max-[66rem]:pl-2"
      aria-label="Sort order"
      bind:value={controls.sort}
    >
      <option value="newest">Newest first</option>
      <option value="oldest">Oldest first</option>
      <option value="longest">Longest first</option>
      <option value="champion">Champion (A&ndash;Z)</option>
    </select>
    <ChevronDown
      size={16}
      strokeWidth={1.5}
      class="pointer-events-none absolute top-1/2 right-2 -translate-y-1/2 text-muted"
      aria-hidden="true"
    />
  </span>
</div>

<!--
  The one control this file deliberately does not own is "Clear filters": it
  lives in the no-matches empty state, which is the only place it is useful.
-->
