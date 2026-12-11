<!--
  Writing or rewriting one timed note: a kind, picked from a dropdown, and
  the text (#258).

  **One key to remember.** `n` opens this at the playhead with the text box
  focused and the kind on "Note"; the dropdown beside it is the only other
  control. The spec's per-kind keys (M, G, ?) were dropped for this: M was
  already mute, and one key plus a picker is less to learn than four.

  Enter saves and Shift+Enter starts a new line, in the text box and on the
  kind dropdown alike: picking a kind leaves the focus on the dropdown, and
  Enter there did nothing, so the note could not be saved from the keyboard
  without tabbing back. Enter on Cancel or Save still presses that button.
  Escape cancels. Every key
  pressed in here stops at this element, so typing never reaches the player's
  hotkeys (`review/hotkeys.ts`, on the document), and `m` in a note is a
  letter rather than a mute.

  The body is plain text (#251), rendered wherever it is shown by Svelte's
  text interpolation. No `{@html}`.
-->

<script lang="ts">
import ChevronDown from "@lucide/svelte/icons/chevron-down";
import { onMount, untrack } from "svelte";
import type { NoteKind } from "../../contract/types";
import { NOTE_KINDS, noteStyle } from "../../review/notes";

interface Props {
  /** Where the note is, as the player shows it: "Note at 6:36". */
  label: string;
  kind?: NoteKind;
  body?: string;
  onsave: (kind: NoteKind, body: string) => void | Promise<unknown>;
  oncancel: () => void;
}

const props: Props = $props();

// Seeded once from the props, deliberately (`untrack`): this is an editor,
// and what the person types is the state from here on.
let kind = $state<NoteKind>(untrack(() => props.kind ?? "note"));
let body = $state(untrack(() => props.body ?? ""));
let saving = $state(false);
let text = $state<HTMLTextAreaElement>();
let picker = $state<HTMLSelectElement>();

const empty = $derived(body.trim() === "");

onMount(() => {
  text?.focus();
  // The cursor after what is there, for an edit.
  text?.setSelectionRange(body.length, body.length);
});

async function save() {
  if (empty || saving) return;
  saving = true;
  try {
    await props.onsave(kind, body.trim());
  } finally {
    saving = false;
  }
}

function onKey(e: KeyboardEvent) {
  e.stopPropagation();
  if (e.key === "Escape") {
    e.preventDefault();
    props.oncancel();
  } else if (e.key === "Enter" && !e.shiftKey && (e.target === text || e.target === picker)) {
    e.preventDefault();
    void save();
  }
}
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div class="note-editor flex flex-col gap-2" role="group" aria-label={props.label} onkeydown={onKey}>
  <div class="note-editor-head flex items-center gap-2">
    <span class="note-editor-label font-medium tabular-nums">{props.label}</span>
    <!-- DESIGN.md's Select, written out here because `bind:this` has to reach
         the `<select>` for the Enter key. The options are the label alone: a
         `<option>` draws no icon. -->
    <span class="relative ml-auto inline-flex">
      <select
        class="note-editor-kind h-8 appearance-none control pr-8 pl-3 text-sm"
        aria-label="Kind"
        bind:this={picker}
        bind:value={kind}
      >
        {#each NOTE_KINDS as k (k)}
          <option value={k}>{noteStyle(k).label}</option>
        {/each}
      </select>
      <ChevronDown
        size={16}
        strokeWidth={1.5}
        aria-hidden="true"
        class="pointer-events-none absolute top-1/2 right-2 -translate-y-1/2 text-muted"
      />
    </span>
  </div>
  <textarea
    class="note-editor-text control max-h-[8lh] min-h-11 w-full resize-none field-sizing-content px-3 py-2 text-sm"
    bind:this={text}
    bind:value={body}
    rows="2"
    placeholder="What happened here?"
    aria-label="Note"
  ></textarea>
  <div class="note-editor-actions flex items-center gap-2">
    <span class="mr-auto text-xs text-muted"
      >Enter saves &middot; Shift+Enter new line &middot; Esc cancels</span
    >
    <button type="button" class="btn btn-ghost" onclick={props.oncancel}>Cancel</button>
    <button type="button" class="btn btn-primary" disabled={empty || saving} onclick={() => void save()}>
      Save
    </button>
  </div>
</div>
