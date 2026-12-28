<!--
  Minimise, maximise and close, for a window with no native title bar.

  Drawn to sit where Windows puts its own and to behave like them: full height
  of the bar, close filling `loss` on hover. **Close is `close()`, not `destroy()`
  or `hide()`**: it raises `CloseRequested`, which is where the close-to-tray
  setting and the quit prompt already live, so this button and the native one
  it replaces cannot disagree about what closing means.

  Outside the Tauri webview (the browser dev server) there is no window to
  drive, and the buttons are left out rather than drawn doing nothing.
-->

<script lang="ts">
import { getCurrentWindow } from "@tauri-apps/api/window";
import { pressedByPointer } from "../../review/hotkeys";
import { IN_TAURI } from "../../transport/invoke";

// Square, full height, `text-2` at rest. The focus ring is drawn inside the
// button, because the buttons are flush with the edge of the window.
const WC =
  "grid h-full w-12 place-items-center rounded-none text-text-2 transition-colors focus-visible:-outline-offset-2! focus-visible:rounded-none!";

const win = IN_TAURI ? getCurrentWindow() : null;
let maximized = $state(false);

// Minimise and Close let go of focus after a pointer press. The window comes
// back with the same element focused, and Space would press it again instead of
// playing. One pressed from the keyboard keeps focus (`review/hotkeys.ts`).
function press(e: MouseEvent, action: () => Promise<void>) {
  if (pressedByPointer(e)) (e.currentTarget as HTMLElement).blur();
  void action();
}

// Resizing is the one signal that covers every way the window can change
// state: these buttons, a double-click on the bar, Win+Up, and snapping.
$effect(() => {
  if (!win) return;
  const sync = () => void win.isMaximized().then((m) => (maximized = m));
  sync();
  const unlisten = win.onResized(sync);
  return () => void unlisten.then((stop) => stop());
});
</script>

{#if win}
  <div class="window-controls -mr-2 ml-1 flex self-stretch">
    <button
      type="button"
      class="wc-btn {WC} hover:bg-raised hover:text-text"
      aria-label="Minimise"
      title="Minimise"
      onclick={(e) => press(e, () => win.minimize())}
    >
      <svg viewBox="0 0 10 10" width="10" height="10" aria-hidden="true">
        <path d="M0 5.5h10" stroke="currentColor" stroke-width="1" />
      </svg>
    </button>
    <button
      type="button"
      class="wc-btn {WC} hover:bg-raised hover:text-text"
      aria-label={maximized ? "Restore" : "Maximise"}
      title={maximized ? "Restore" : "Maximise"}
      onclick={() => void win.toggleMaximize()}
    >
      {#if maximized}
        <svg viewBox="0 0 10 10" width="10" height="10" aria-hidden="true" fill="none">
          <rect x="0.5" y="2.5" width="7" height="7" stroke="currentColor" stroke-width="1" />
          <path d="M2.5 2.5v-2h7v7h-2" stroke="currentColor" stroke-width="1" />
        </svg>
      {:else}
        <svg viewBox="0 0 10 10" width="10" height="10" aria-hidden="true" fill="none">
          <rect x="0.5" y="0.5" width="9" height="9" stroke="currentColor" stroke-width="1" />
        </svg>
      {/if}
    </button>
    <button
      type="button"
      class="wc-btn wc-close {WC} hover:bg-loss hover:text-bg"
      aria-label="Close"
      title="Close"
      onclick={(e) => press(e, () => win.close())}
    >
      <svg viewBox="0 0 10 10" width="10" height="10" aria-hidden="true">
        <path d="M0 0l10 10M10 0 0 10" stroke="currentColor" stroke-width="1" />
      </svg>
    </button>
  </div>
{/if}
