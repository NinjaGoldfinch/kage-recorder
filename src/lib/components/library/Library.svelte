<!--
  The library view - WS4 task 4.3.

  Replaces `library.ts` and the `#library-view` markup, which are both deleted.

  **`render()` is gone rather than ported.** The old module recomputed the
  visible rows and rebuilt the grid with `innerHTML` whenever anything changed,
  and had to defer that by hand while another view was showing (`pendingRender`)
  because rebuilding a hidden grid is wasted work and doing it as the user
  navigated back would yank the card they came from out from under them. Svelte
  does not render a component that is not mounted and keeps the elements it
  already has, so both problems and the machinery for them are gone.
-->

<script lang="ts">
import FolderSearch from "@lucide/svelte/icons/folder-search";
import RefreshCw from "@lucide/svelte/icons/refresh-cw";
import { call, hasDevCommands } from "../../../bridge";
import { showView } from "../../../router";
import type { RecordingRow } from "../../../types";
import { badgeFor } from "../../cloud/words";
import { fillInArt } from "../../stores/icons.svelte";
import {
  clearFilters,
  deleteRecording,
  library,
  refreshDiskUsage,
  refreshLibrary,
  rescanRecordings,
  togglePin,
} from "../../stores/library.svelte";
import { openRecording } from "../../stores/review.svelte";
import { copyVodLink, enqueueUpload, uploads } from "../../stores/uploads.svelte";
import { LIST_CLASS } from "./list";
import Row from "./Row.svelte";
import StatsBar from "./StatsBar.svelte";
import Toolbar from "./Toolbar.svelte";

let rescanning = $state(false);

async function rescan() {
  rescanning = true;
  try {
    await rescanRecordings();
  } finally {
    rescanning = false;
  }
}

function refresh() {
  // Both, as the button always has: the figure under "On disk" is free
  // space, which a refresh of the row set alone would leave stale.
  void refreshLibrary();
  void refreshDiskUsage();
}

const rows = $derived(library.visible);
const filtering = $derived(library.filtersActive && library.rows.length > 0);

// Asked for, never configured. Resolves once per session; a row renders
// without the button until it answers, which is the same order the class
// toggle used to happen in.
let showInspect = $state(false);
void hasDevCommands().then((yes) => {
  showInspect = yes;
});

// Art is a second pass over whatever is currently visible. `library.ts` had
// to re-run this after every render because `innerHTML` threw the images
// away; here it re-runs when the row set changes, which is the only time
// there is anything new to fetch.
$effect(() => {
  void fillInArt(rows);
});
</script>

<header class="mb-6 flex flex-wrap items-end justify-between gap-x-8 gap-y-4">
  <h1 class="m-0 text-32 font-medium">Library</h1>
  <div class="flex flex-wrap items-end gap-x-8 gap-y-4">
    <StatsBar stats={library.stats} />
    <div class="flex items-center gap-2">
      <button type="button" class="btn h-8 btn-secondary px-3" disabled={rescanning} onclick={rescan}>
        <FolderSearch size={16} strokeWidth={1.5} aria-hidden="true" />
        Rescan folder
      </button>
      <button
        type="button"
        class="btn size-8 btn-secondary px-0"
        aria-label="Refresh library"
        title="Refresh library"
        onclick={refresh}
      >
        <RefreshCw size={16} strokeWidth={1.5} aria-hidden="true" />
      </button>
    </div>
  </div>
</header>

<Toolbar />

{#if rows.length === 0}
  <!--
    "Nothing recorded yet" and "everything is filtered out" are different
    problems with different next steps. The first message was the only one
    there used to be, which read as data loss the moment a filter matched
    nothing.
  -->
  {#if filtering}
    <div class="empty-state card p-5">
      <p class="m-0 text-base font-medium text-text">No recordings match these filters</p>
      <p class="mt-1 mb-0 text-sm text-muted">
        {#if library.rows.length === 1}
          The one recording in the library does not match.
        {:else}
          {library.rows.length} recordings in the library &mdash; none of them match.
        {/if}
      </p>
      <button type="button" class="btn btn-secondary mt-4" onclick={clearFilters}>Clear filters</button>
    </div>
  {:else}
    <div class="empty-state card p-5">
      <p class="m-0 text-base font-medium text-text">No recordings yet</p>
      <p class="mt-1 mb-0 text-sm text-muted">
        Recordings appear here once a game finishes &mdash; or any video file dropped
        into the recordings folder, via &ldquo;Rescan folder&rdquo; above.
      </p>
    </div>
  {/if}
{:else}
  <!--
    One grid for the whole list, and every row a subgrid of it, so the columns
    line up down the list: result, champion with spells and runes, score, items,
    versus, slack and menu.
  -->
  <div class={LIST_CLASS} role="list">
    {#each rows as row (row.id)}
      <Row
        {row}
        {showInspect}
        badge={badgeFor(
          uploads.byRecording.get(row.id),
          uploads.progress[row.id],
          uploads.status?.plan ?? null,
        )}
        canUpload={uploads.entries !== null &&
          (uploads.byRecording.get(row.id) === undefined ||
            uploads.byRecording.get(row.id)?.state === "cancelled")}
        onupload={(r: RecordingRow) => void enqueueUpload(r.id)}
        vodUrl={uploads.deleting[row.id] ? null : (uploads.byRecording.get(row.id)?.vodUrl ?? null)}
        oncopylink={(url: string) => void copyVodLink(url)}
        onopen={(r: RecordingRow) => {
          void openRecording(r);
          showView("review");
        }}
        onpin={(r: RecordingRow) => void togglePin(r)}
        ondelete={(r: RecordingRow) => void deleteRecording(r)}
        oninspect={(r: RecordingRow) =>
          void call("dev_open_portal", { recordingId: r.id }).catch((err) =>
            console.warn("dev portal unavailable:", err),
          )}
      />
    {/each}
  </div>
{/if}
