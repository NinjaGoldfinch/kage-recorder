<!--
  The player's keys, on `?`.

  Inside `.player-wrap`, as the controls are, so that it opens in fullscreen
  too. A `<dialog>` opened with `showModal`: focus stays in it, Escape closes
  it, and `hotkeys.ts` keeps the player's own keys quiet while it is up.
-->

<script lang="ts">
import ArrowLeft from "@lucide/svelte/icons/arrow-left";
import ArrowRight from "@lucide/svelte/icons/arrow-right";
import { KEY_HELP } from "../../review/hotkeys";

interface Props {
  open: boolean;
  onclose: () => void;
}

const { open, onclose }: Props = $props();

let dialog = $state<HTMLDialogElement>();

$effect(() => {
  if (!dialog || dialog.open === open) return;
  if (open) dialog.showModal();
  else dialog.close();
});
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions (Escape and Close do it from the keyboard) -->
<dialog
  class="key-help m-auto w-96 max-w-[calc(100%-2rem)] rounded border border-border bg-surface p-0 text-text shadow-2xl backdrop:bg-bg/75"
  aria-labelledby="key-help-title"
  bind:this={dialog}
  {onclose}
  onclick={(e) => {
    // Everything drawn is in the box inside, so a click on the dialog itself
    // is one on the backdrop.
    if (e.target === dialog) onclose();
  }}
>
  <div class="p-5">
    <div class="mb-3 flex items-center justify-between gap-4">
      <h2 id="key-help-title" class="m-0 text-base font-medium">Keyboard shortcuts</h2>
      <button type="button" class="btn btn-secondary" onclick={onclose}>Close</button>
    </div>
    <dl class="m-0 grid grid-cols-[auto_1fr] items-center gap-x-4 gap-y-2 text-sm">
      {#each KEY_HELP as row (row.does)}
        <dt class="flex gap-1">
          {#each row.keys as key (key)}
            <kbd
              class="flex h-6 min-w-6 items-center justify-center rounded border border-border-strong bg-raised px-1.5 font-mono text-xs"
            >
              <!-- The bundled fonts have no arrows. -->
              {#if key === "←"}
                <ArrowLeft size={14} strokeWidth={1.5} aria-label="Left arrow" />
              {:else if key === "→"}
                <ArrowRight size={14} strokeWidth={1.5} aria-label="Right arrow" />
              {:else}{key}{/if}
            </kbd>
          {/each}
        </dt>
        <dd class="m-0 text-text-2">{row.does}</dd>
      {/each}
    </dl>
  </div>
</dialog>
