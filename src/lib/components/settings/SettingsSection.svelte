<!--
  One settings section: a card with a header (DESIGN.md's Cards), its rows
  divided by a rule in the body.
-->

<script lang="ts">
import type { Snippet } from "svelte";

interface Props {
  title: string;
  children: Snippet;
}

const { title, children }: Props = $props();
const id = $props.id();
</script>

<section class="card" aria-labelledby="{id}-title">
  <div class="border-b border-border px-4 py-3">
    <h3 id="{id}-title" class="m-0 text-base font-medium">{title}</h3>
  </div>
  <div class="divide-y divide-border px-4">
    {@render children()}
  </div>
</section>
