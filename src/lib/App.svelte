<!--
  The Svelte root - WS4 task 4.1, filling up from WS4.3.

  It renders every view. `index.html` is down to the two stylesheets.

  **Each migrated view registers itself with the router.** `main.ts` registers
  the sections it still owns by `el("#id")`; a Svelte view has no id to look
  up, so it hands its own node over on mount. Either way `showView` stays the
  one thing that decides which section is showing, which is the invariant it
  was written for.

  Every view lives here now.

  It imports no stylesheet. `index.html` links `styles/main.css`, the
  window's only stylesheet, before first paint; a stylesheet arriving later over a JS import would paint unstyled first.

  **No `{@html}` on any recording-derived string** anywhere below this point.
  `db::reconcile` imports whatever video file the user drops into the folder,
  so a filename is untrusted input. Default interpolation is what replaces v1's
  `escapeHtml` and `escapeAttr`.
-->

<script lang="ts">
import { registerView } from "../router";
import Library from "./components/library/Library.svelte";
import Objectives from "./components/objectives/Objectives.svelte";
import Review from "./components/review/Review.svelte";
import Settings from "./components/settings/Settings.svelte";
import AppBar from "./components/shell/AppBar.svelte";
import CaptureStrip from "./components/shell/CaptureStrip.svelte";
import DaemonStrip from "./components/shell/DaemonStrip.svelte";
import QuitDialog from "./components/shell/QuitDialog.svelte";
import StatusBar from "./components/shell/StatusBar.svelte";
import Toast from "./components/shell/Toast.svelte";
import Uploads from "./components/uploads/Uploads.svelte";
import { setQuitAsker } from "./stores/quit.svelte";

let libraryNode: HTMLElement;
let reviewNode: HTMLElement;
let settingsNode: HTMLElement;
let objectivesNode: HTMLElement;
let uploadsNode: HTMLElement;
let quitDialog: ReturnType<typeof QuitDialog> | undefined;

// On mount, not in `main.ts`: these nodes do not exist until this renders,
// which is *after* `initRouting` has read the URL fragment. That ordering is
// why `registerView` sets `hidden` from the current view rather than trusting
// a node's default: a window opened at `#settings` would otherwise show the
// settings section and the library at once, because neither node was there
// for the `showView` that hid everything else.
$effect(() => {
  registerView("library", libraryNode);
  registerView("uploads", uploadsNode);
  registerView("review", reviewNode);
  registerView("settings", settingsNode);
  registerView("objectives", objectivesNode);
});

// `quit.ts` owns the flow and this owns the dialog, so the flow is given a
// way to ask rather than a way to find an element.
$effect(() => {
  const dialog = quitDialog;
  setQuitAsker(dialog ? () => dialog.ask() : null);
  return () => setQuitAsker(null);
});
</script>

<AppBar />

<!-- The app bar is the title bar and stays put; this is what scrolls. -->
<div class="app-scroll">
  <DaemonStrip />

  <CaptureStrip />

  <main class="app-main">
    <section bind:this={libraryNode} id="library-view">
      <Library />
    </section>

    <section bind:this={uploadsNode} id="uploads-view" class="view" hidden>
      <Uploads />
    </section>

    <section bind:this={reviewNode} id="review-view" class="review-view" hidden>
      <Review />
    </section>

    <section bind:this={settingsNode} id="settings-view" class="view" hidden>
      <Settings />
    </section>

    <section bind:this={objectivesNode} id="objectives-view" class="view" hidden>
      <Objectives />
    </section>
  </main>
</div>

<StatusBar />

<QuitDialog bind:this={quitDialog} />
<Toast />
