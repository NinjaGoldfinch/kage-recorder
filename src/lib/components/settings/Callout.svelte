<!--
  A note inside a settings card: a status, a report or a warning. `callout` and
  `callout-warn` are kept as class names with no CSS of their own, as hooks.
-->

<script lang="ts">
import type { Snippet } from "svelte";

interface Props {
  warn?: boolean;
  children: Snippet;
}

const { warn = false, children }: Props = $props();
</script>

<p
  class="callout my-3 rounded-md px-3 py-2 text-sm ring-1 ring-inset {warn
    ? 'callout-warn bg-warn/10 text-warn ring-warn/40'
    : 'bg-raised text-text-2 ring-border'}"
>
  {@render children()}
</p>
