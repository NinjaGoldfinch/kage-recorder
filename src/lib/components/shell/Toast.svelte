<!--
  The transient message.

  Replaced `#status-msg`, which sat above the library and carried both progress
  and failures. The failures are why it could not simply be deleted with the
  layout it lived in.
-->

<script lang="ts">
import { toastState } from "../../stores/toast.svelte";
</script>

{#if toastState.message !== null}
  <div
    class="toast fixed bottom-12 left-1/2 z-50 max-w-[min(36rem,calc(100vw-2rem))] -translate-x-1/2 rounded-md border border-border bg-bg/95 px-4 py-3 text-sm text-text shadow-lg data-[kind=error]:border-loss/50 data-[kind=error]:text-loss"
    role="alert"
    data-kind={toastState.kind}
  >
    {toastState.message}
  </div>
{/if}
