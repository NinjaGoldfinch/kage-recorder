<!--
  What the last recording lost to a capture failure (#10): the daemon's
  `captureProblems` event, in words (`library/problems.ts`).

  Beside the recorder strip and styled like it, because it is the same kind of
  thing: true of the whole window, whichever view is showing. It differs in one
  way, which is that it does not clear itself, so it can be dismissed.

  **The text is untrusted.** It carries what a Windows call said, and it is
  interpolated as text, never `{@html}`.
-->

<script lang="ts">
import { captureNotice, dismissCaptureNotice } from "../../stores/capture.svelte";
</script>

{#if captureNotice.notice}
  <div
    class="capture-strip group flex items-center justify-center gap-2 border-b border-border bg-surface px-4 py-2 text-sm text-text-2"
    role="status"
    aria-live="polite"
    data-kind={captureNotice.notice.kind}
  >
    <span class="size-2 flex-none rounded-full bg-warn group-data-[kind=error]:bg-loss" aria-hidden="true"></span>
    <span class="capture-strip-text break-words">{captureNotice.notice.text}</span>
    <button type="button" class="capture-strip-dismiss btn h-8 btn-ghost flex-none px-3" onclick={dismissCaptureNotice}>Dismiss</button>
  </div>
{/if}
