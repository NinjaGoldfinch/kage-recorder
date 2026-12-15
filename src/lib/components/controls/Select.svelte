<!--
  DESIGN.md's Select: a native `<select>` with the platform arrow replaced by a
  chevron. The closed control is that. The open list is not in DESIGN.md: where
  the webview supports it (`appearance: base-select`) it is the customizable
  select, drawn from tokens by `.select-base` in main.css, and elsewhere it is
  the native list. Everything but the options goes onto the `<select>` itself, so a
  label, `disabled` or a change handler lands where a test or a screen reader
  looks for it.

  The options are the caller's `{#each}` text. A device name or a channel label
  is data, never markup.
-->

<script lang="ts">
import ChevronDown from "@lucide/svelte/icons/chevron-down";
import type { Snippet } from "svelte";
import type { HTMLSelectAttributes } from "svelte/elements";

interface Props extends Omit<HTMLSelectAttributes, "children" | "value"> {
  value?: string | null;
  children: Snippet;
}

let { value = $bindable(), children, class: extra = "", ...rest }: Props = $props();
</script>

<span class="relative inline-flex">
  <select
    class="select-base h-8 items-center control pr-8 pl-3 text-sm {extra}"
    bind:value
    {...rest}
  >
    {@render children()}
  </select>
  <ChevronDown
    size={16}
    strokeWidth={1.5}
    aria-hidden="true"
    class="pointer-events-none absolute top-1/2 right-2 -translate-y-1/2 text-muted"
  />
</span>
