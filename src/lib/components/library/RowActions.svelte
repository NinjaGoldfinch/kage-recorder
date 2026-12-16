<!--
  The row's menu: Upload (for a recording with no upload), Copy link (for one with a VOD address), Pin, Delete and (behind devtools) Inspect, behind one
  "more" button at the row's right end.

  Delete is a **two-step on the item itself** rather than a modal: the first
  click arms it and keeps the menu open, the second deletes, and it disarms
  itself after four seconds or when the menu closes. Cheaper than a dialog, and
  it keeps the destructive action next to the thing it destroys.

  The arming lives here, per row, rather than in the library's state. Svelte
  keeps the element, so the flag can live where the button does.

  **The menu is not in DESIGN.md.** Its surface is a card with the floating
  shadow of a tooltip, opening down and to the left of the trigger. Keyboard:
  Enter, Space or ArrowDown on the trigger opens it on the first item, ArrowUp
  on the last; arrows move with wrap-around, Home and End jump; Escape closes
  it and returns focus to the trigger; Tab, focus leaving it, or a click outside
  closes it. The open state is local to the row.
-->

<script lang="ts">
import Ellipsis from "@lucide/svelte/icons/ellipsis";
import Link from "@lucide/svelte/icons/link";
import Pin from "@lucide/svelte/icons/pin";
import ScanSearch from "@lucide/svelte/icons/scan-search";
import Trash2 from "@lucide/svelte/icons/trash-2";
import Upload from "@lucide/svelte/icons/upload";
import { tick } from "svelte";
import type { RecordingRow } from "../../../types";

interface Props {
  row: RecordingRow;
  onpin: (row: RecordingRow) => void;
  ondelete: (row: RecordingRow) => void;
  oninspect: (row: RecordingRow) => void;
  showInspect: boolean;
  /** The recording has no upload: the menu offers one. */
  canUpload?: boolean;
  onupload?: (row: RecordingRow) => void;
  /** The VOD's address on the site: the menu offers to copy it. */
  vodUrl?: string | null;
  oncopylink?: (url: string) => void;
}

const {
  row,
  onpin,
  ondelete,
  oninspect,
  showInspect,
  canUpload = false,
  onupload = () => {},
  vodUrl = null,
  oncopylink = () => {},
}: Props = $props();

const uid = $props.id();
const triggerId = `${uid}-trigger`;
const menuId = `${uid}-menu`;

let open = $state(false);
let armed = $state(false);
let armTimer: ReturnType<typeof setTimeout> | undefined;
let root: HTMLElement;
let trigger: HTMLButtonElement;
let menu = $state<HTMLElement | null>(null);

const ITEM = "btn btn-ghost h-8 w-full justify-start rounded-none px-3 font-normal";

function items(): HTMLElement[] {
  return menu ? Array.from(menu.querySelectorAll<HTMLElement>('[role^="menuitem"]')) : [];
}

async function show(at: "first" | "last") {
  open = true;
  await tick();
  const all = items();
  (at === "first" ? all[0] : all[all.length - 1])?.focus();
}

function close(refocus: boolean) {
  open = false;
  disarm();
  if (refocus) trigger?.focus();
}

function onTriggerKey(e: KeyboardEvent) {
  if (e.key === "Enter" || e.key === " " || e.key === "ArrowDown") {
    e.preventDefault();
    if (open) close(false);
    else void show("first");
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    void show("last");
  }
}

function onMenuKey(e: KeyboardEvent) {
  const all = items();
  const at = all.indexOf(document.activeElement as HTMLElement);
  const go = (i: number) => {
    e.preventDefault();
    all[(i + all.length) % all.length]?.focus();
  };
  switch (e.key) {
    case "ArrowDown":
      go(at + 1);
      break;
    case "ArrowUp":
      go(at < 0 ? -1 : at - 1);
      break;
    case "Home":
      go(0);
      break;
    case "End":
      go(-1);
      break;
    case "Escape":
      e.preventDefault();
      close(true);
      break;
    case "Tab":
      close(false);
      break;
  }
}

function onFocusOut(e: FocusEvent) {
  if (open && !root.contains(e.relatedTarget as Node | null)) close(false);
}

function onDelete() {
  if (armed) {
    close(true);
    ondelete(row);
    return;
  }
  armed = true;
  clearTimeout(armTimer);
  armTimer = setTimeout(disarm, 4000);
}

function disarm() {
  clearTimeout(armTimer);
  armed = false;
}

function choose(act: (row: RecordingRow) => void) {
  close(true);
  act(row);
}

// Copies before the menu closes, so the write is inside the click.
function copyLink(url: string) {
  oncopylink(url);
  close(true);
}

// A click anywhere else closes the menu, as it does the client card.
$effect(() => {
  if (!open) return;
  const away = (e: PointerEvent) => {
    if (!root.contains(e.target as Node)) close(false);
  };
  document.addEventListener("pointerdown", away);
  return () => document.removeEventListener("pointerdown", away);
});

// A row that scrolls out, gets filtered away or is re-sorted takes its timer
// with it. Without this the callback still fires, on a component that is no
// longer rendering anything.
$effect(() => () => clearTimeout(armTimer));
</script>

<!--
  Clicks here must not fall through to opening the VOD. `stopPropagation` on
  the group rather than on each button, at the boundary the row's own handler
  would otherwise cross.
-->
<span
  class="vod-actions relative"
  bind:this={root}
  onclick={(e) => e.stopPropagation()}
  onkeydown={(e) => e.stopPropagation()}
  onfocusout={onFocusOut}
  role="presentation"
>
  <button
    bind:this={trigger}
    id={triggerId}
    type="button"
    class="btn btn-ghost size-8 px-0 aria-expanded:bg-raised aria-expanded:text-text"
    aria-label="Recording actions"
    title="Recording actions"
    aria-haspopup="menu"
    aria-expanded={open}
    aria-controls={open ? menuId : undefined}
    onclick={() => (open ? close(false) : void show("first"))}
    onkeydown={onTriggerKey}
  >
    <Ellipsis size={16} strokeWidth={1.5} aria-hidden="true" />
  </button>

  {#if open}
    <div
      bind:this={menu}
      id={menuId}
      role="menu"
      aria-labelledby={triggerId}
      tabindex="-1"
      class="vod-menu absolute top-full right-0 z-30 mt-1 min-w-44 card py-1 shadow-lg"
      onkeydown={onMenuKey}
    >
      {#if canUpload}
        <button
          class="upload-btn {ITEM}"
          type="button"
          role="menuitem"
          tabindex="-1"
          title="Upload to the cloud"
          onclick={() => choose(onupload)}
        >
          <Upload size={16} strokeWidth={1.5} aria-hidden="true" />
          Upload
        </button>
      {/if}
      {#if vodUrl}
        <button
          class="copy-link-btn {ITEM}"
          type="button"
          role="menuitem"
          tabindex="-1"
          title="Copy the link to this VOD"
          onclick={() => copyLink(vodUrl)}
        >
          <Link size={16} strokeWidth={1.5} aria-hidden="true" />
          Copy link
        </button>
      {/if}
      <button
        class="pin-btn {ITEM}"
        type="button"
        role="menuitemcheckbox"
        aria-checked={row.pinned}
        tabindex="-1"
        title={row.pinned ? "Unpin" : "Pin (exempt from disk retention)"}
        onclick={() => choose(onpin)}
      >
        <Pin size={16} strokeWidth={1.5} aria-hidden="true" />
        {row.pinned ? "Unpin" : "Pin"}
      </button>
      <button
        class={ITEM}
        class:btn-armed={armed}
        type="button"
        role="menuitem"
        tabindex="-1"
        aria-label="Delete recording"
        title="Delete recording"
        onclick={onDelete}
      >
        <Trash2 size={16} strokeWidth={1.5} aria-hidden="true" />
        {armed ? "Delete?" : "Delete"}
      </button>
      <!--
        Devtools only, revealed the same way the portal button is: asked for,
        never configured. The probe's answer is a prop, so the item simply is
        not rendered until it says yes.
      -->
      {#if showInspect}
        <button
          class="dev-only {ITEM}"
          type="button"
          role="menuitem"
          tabindex="-1"
          aria-label="Inspect in the dev portal"
          title="Inspect in the dev portal"
          onclick={() => choose(oninspect)}
        >
          <ScanSearch size={16} strokeWidth={1.5} aria-hidden="true" />
          Inspect in dev portal
        </button>
      {/if}
    </div>
  {/if}
</span>
