<!--
  The objectives list (WS9 P0): what is active, paused and retired, with
  create and retire. Enough to see what a promoted takeaway became and to
  manage it; P2 adds the evidence and the desktop widget.

  It also carries the spreadsheet import, because the objectives are the part
  of the spreadsheet a user sees first: the file is read here, parsed in
  `reviewform/sheet.ts`, and sent to the daemon as rows.
-->

<script lang="ts">
import ArrowLeft from "@lucide/svelte/icons/arrow-left";
import { showView } from "../../../router";
import type { ObjectiveCategory, ObjectiveStatus } from "../../contract/types";
import { whenDaemonReachable } from "../../stores/daemon.svelte";
import {
  createObjective,
  type ImportOutcome,
  importSheet,
  loadObjectives,
  objectives,
  setObjectiveStatus,
} from "../../stores/objectives.svelte";
import Select from "../controls/Select.svelte";

const TABS: { value: ObjectiveStatus; label: string }[] = [
  { value: "active", label: "Active" },
  { value: "paused", label: "Paused" },
  { value: "retired", label: "Retired" },
];

const CATEGORIES: ObjectiveCategory[] = ["macro", "lane", "mental", "mechanics", "other"];

let body = $state("");
let category = $state<ObjectiveCategory>("other");
let fileInput: HTMLInputElement | undefined = $state();
let importing = $state(false);
let outcome = $state<ImportOutcome | null>(null);

async function onFile(input: HTMLInputElement) {
  const file = input.files?.[0];
  input.value = "";
  if (!file) return;
  importing = true;
  try {
    outcome = await importSheet(await file.text());
  } finally {
    importing = false;
  }
}

$effect(() => {
  whenDaemonReachable(() => void loadObjectives());
});

async function submit(event: SubmitEvent) {
  event.preventDefault();
  if (await createObjective(body, category)) body = "";
}
</script>

<div class="mb-4 flex items-center gap-4">
  <button type="button" class="btn btn-secondary" onclick={() => showView("library")}>
    <ArrowLeft size={16} strokeWidth={1.5} aria-hidden="true" />
    Back
  </button>
  <h2 class="m-0 text-2xl font-medium">Objectives</h2>
</div>

<section class="card mb-6 px-6 py-4">
  <h3 class="m-0 mb-3 text-xs tracking-wider text-muted uppercase">New objective</h3>
  <form class="objective-add mt-3 flex items-start gap-3" onsubmit={submit}>
    <input
      type="text"
      class="control h-9 flex-1 px-3 text-sm"
      aria-label="Objective"
      placeholder="e.g. Ward river at 2:45"
      bind:value={body}
    />
    <Select aria-label="Category" class="h-9" bind:value={category}>
      {#each CATEGORIES as c (c)}
        <option value={c}>{c}</option>
      {/each}
    </Select>
    <button type="submit" class="btn btn-primary" disabled={body.trim() === ""}>Add</button>
  </form>
  <p class="mt-3 mb-0 text-13 text-muted">Active objectives are what each new game is reviewed against.</p>
</section>

<section class="card mb-6 px-6 py-4">
  <div class="segmented" role="radiogroup" aria-label="Status">
    {#each TABS as tab (tab.value)}
      <button
        type="button"
        role="radio"
        class="btn h-7 px-3 font-normal {objectives.filter === tab.value
          ? 'btn-secondary'
          : 'btn-ghost'}"
        aria-checked={objectives.filter === tab.value}
        onclick={() => {
          objectives.filter = tab.value;
        }}>{tab.label} ({objectives.count(tab.value)})</button
      >
    {/each}
  </div>

  {#if objectives.visible.length === 0}
    <p class="mt-3 mb-0 text-13 text-muted">Nothing {objectives.filter}.</p>
  {:else}
    <ul class="m-0 mt-3 list-none p-0">
      {#each objectives.visible as objective (objective.id)}
        <li class="flex items-center gap-3 border-t border-border py-2 first:border-t-0">
          <span class="objective-body min-w-0 flex-1 wrap-anywhere">{objective.body}</span>
          <span class="text-13 text-muted">{objective.category}</span>
          {#if objective.status === "active"}
            <button type="button" class="btn h-8 btn-ghost px-3" onclick={() => void setObjectiveStatus(objective.id, "paused")}
              >Pause</button
            >
          {:else}
            <button type="button" class="btn h-8 btn-ghost px-3" onclick={() => void setObjectiveStatus(objective.id, "active")}
              >Activate</button
            >
          {/if}
          {#if objective.status !== "retired"}
            <button type="button" class="btn h-8 btn-ghost px-3" onclick={() => void setObjectiveStatus(objective.id, "retired")}
              >Retire</button
            >
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</section>

<section class="card mb-6 px-6 py-4">
  <h3 class="m-0 mb-3 text-xs tracking-wider text-muted uppercase">Import from the spreadsheet</h3>
  <p class="m-0 mb-3 text-13 text-muted">
    A CSV export with the columns date, time, block, game no, playing, matchup, game, lane,
    mental, clear time, smites, deaths, learning objectives, key takeaways and block takeaways.
    Dates are day first. Importing the same file twice changes nothing.
  </p>
  <input
    bind:this={fileInput}
    type="file"
    accept=".csv,text/csv"
    hidden
    aria-label="Spreadsheet CSV"
    onchange={(e) => void onFile(e.currentTarget)}
  />
  <button type="button" class="btn h-8 btn-ghost px-3" disabled={importing} onclick={() => fileInput?.click()}
    >{importing ? "Importing…" : "Import spreadsheet…"}</button
  >
  {#if outcome}
    <div class="import-outcome mt-3 text-13" role="status">
      {#if outcome.report}
        <p class="m-0 mb-2">
          {outcome.report.rows} rows: {outcome.report.games_created} new games,
          {outcome.report.games_matched} matched to games already here,
          {outcome.report.objectives_created} new objectives,
          {outcome.report.takeaways_created} new takeaways.
        </p>
      {/if}
      {#if outcome.errors.length > 0}
        <p class="m-0 mt-2 font-medium text-loss">Not imported:</p>
        <ul class="import-errors m-0 list-disc pl-5 text-text-2">
          {#each outcome.errors as error (error.line)}
            <li>Line {error.line}: {error.message}</li>
          {/each}
        </ul>
      {/if}
    </div>
  {/if}
</section>
