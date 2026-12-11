<!--
  One rating: a segmented control. A lit Win or Loss wears the result colour;
  every other lit answer is the current-item look the audio presets use.
  Clicking the lit answer again unsets it, because "not rated yet" is a real
  answer.
-->

<script lang="ts" generics="T extends string">
import { type Choice, toggle } from "../../reviewform/ratings";

interface Props {
  label: string;
  choices: Choice<T>[];
  value: T | null;
  /** The lit answer was filled in from the recording, not chosen. */
  auto?: boolean;
  onchange: (next: T | null) => void;
}

const { label, choices, value, auto = false, onchange }: Props = $props();

/** `win` and `loss` are a game's result, so they keep its colour. Mental's
 *  answers are `good`, `neutral` and `bad`, and Lane's `neutral` is no result:
 *  those are the plain current item. */
function lit(choice: Choice<T>): string {
  if (choice.value === "win") return "bg-win/15 text-win";
  if (choice.value === "loss") return "bg-loss/15 text-loss";
  return "btn-secondary";
}
</script>

<div class="flex items-center justify-between gap-3 py-1">
  <span class="inline-flex items-center gap-2 text-sm font-medium"
    >{label}
    {#if auto && value !== null}
      <span
        class="auto-tag rounded-sm border border-border px-1 text-xs font-normal text-muted"
        title="From the match result. Click to change it."
        >auto</span>
    {/if}</span
  >
  <div class="segmented" role="radiogroup" aria-label={label}>
    {#each choices as choice (choice.value)}
      <button
        type="button"
        role="radio"
        class="btn h-7 px-3 font-normal {value === choice.value ? lit(choice) : 'btn-ghost'}"
        aria-checked={value === choice.value}
        data-tone={choice.tone}
        onclick={() => onchange(toggle(value, choice.value))}>{choice.label}</button
      >
    {/each}
  </div>
</div>
