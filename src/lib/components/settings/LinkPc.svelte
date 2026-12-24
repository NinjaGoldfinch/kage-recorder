<!--
  Linking this PC with a code. The daemon runs the attempt, so closing the
  window does not stop it, and this card only shows where it stands. Every
  string from the server is interpolated, never rendered as markup.
-->

<script lang="ts">
import {
  cancelLink,
  openLinkPage,
  refreshLink,
  startLink,
  uploads,
} from "../../stores/uploads.svelte";
import SettingsSection from "./SettingsSection.svelte";

const link = $derived(uploads.link);
const busy = $derived(uploads.startingLink || uploads.offline);
// The daemon answers the start only once the server has, and until then this
// window hears no event and can send no Cancel. So the press says it is asking.
const pressed = $derived(uploads.startingLink && link.kind !== "waiting");

// A code may already be waiting: the window may have been closed meanwhile.
void refreshLink();

const time = (millis: number) =>
  new Date(millis).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });

// How an attempt that is over ended, and what its button says.
const ending = $derived.by((): { words: string; again: string } | null => {
  switch (link.kind) {
    case "expired":
      return {
        words: link.early
          ? "The server no longer has this code. If you approved it, this PC may already be listed on your account; you can remove it there."
          : "The code expired before this PC was linked.",
        again: "Get a new code",
      };
    case "tooManyDevices":
      return {
        words:
          "Your account already has as many devices as it allows. Remove one on your account, then get a new code.",
        again: "Get a new code",
      };
    case "clientTooOld":
      return {
        words: "This version of Kage is too old to link. Update it, then try again.",
        again: "Try again",
      };
    case "notAvailable":
      return { words: "This server does not offer linking with a code.", again: "Try again" };
    case "unreachable":
      return {
        words: "The server can't be reached. Check your connection, then try again.",
        again: "Try again",
      };
    case "leftOnAccount":
      return {
        words:
          "The link was not completed. This PC may be listed on your account; you can remove it there.",
        again: "Get a new code",
      };
    case "failed":
      return { words: `Linking failed: ${link.message}`, again: "Try again" };
    default:
      return null;
  }
});
</script>

{#snippet cancel()}
  <button
    type="button"
    class="btn h-8 btn-secondary px-3"
    disabled={uploads.offline}
    onclick={() => void cancelLink()}>Cancel</button
  >
{/snippet}

<SettingsSection title="Link this PC">
  <div class="cloud-link py-3">
    {#if pressed}
      <p class="m-0 text-sm text-muted" role="status">Asking the server for a code…</p>
    {:else if link.kind === "idle"}
      <p class="m-0 text-13 text-muted">
        Uploading needs this PC linked to your Kage account. Link this PC gets a code from the
        server and opens the page where you approve it. This PC's name is sent, so you can tell it
        apart on your account. Recording works the same whether or not this PC is linked.
      </p>
      <button
        type="button"
        class="btn mt-3 btn-primary"
        disabled={busy}
        onclick={() => void startLink()}>Link this PC</button
      >
    {:else if link.kind === "asking"}
      <p class="m-0 mb-3 text-sm text-muted" role="status">Asking the server for a code…</p>
      {@render cancel()}
    {:else if link.kind === "waiting"}
      <p class="m-0 text-13 text-muted">Approve this code to link this PC:</p>
      <p class="cloud-code my-2 font-mono text-xl tabular-nums select-text">{link.userCode}</p>
      <p class="m-0 text-13 text-text-2">
        {#if link.shown}
          Approve it on the page that opens, or go to
          <span class="cloud-page select-text">{link.shown}</span> on any device and enter it.
        {:else}
          Open the link page of your server and enter the code.
        {/if}
      </p>
      <p class="mt-1 mb-0 text-13 text-muted">
        The code expires at {time(link.expiresAt)}. This PC's name, {link.deviceName}, was sent to
        the server.
      </p>
      {#if link.unreachable}
        <p class="mt-2 mb-0 text-13 text-warn" role="status">
          The server can't be reached. Still trying until the code expires.
        </p>
      {/if}
      {#if uploads.openError}
        <p class="mt-2 mb-0 text-13 text-warn" role="alert">
          Couldn't open the browser: {uploads.openError}
        </p>
      {/if}
      <div class="mt-3 flex gap-2">
        {#if link.address}
          <button type="button" class="btn h-8 btn-secondary px-3" onclick={() => void openLinkPage()}
            >Open the page again</button
          >
        {/if}
        {@render cancel()}
      </div>
    {:else if link.kind === "finishing"}
      <p class="m-0 mb-3 text-sm text-muted" role="status">Approved. Finishing the link…</p>
      {@render cancel()}
    {:else if link.kind === "linked"}
      <p class="m-0 text-sm text-muted" role="status">This PC is linked.</p>
    {:else if ending}
      <p class="m-0 mb-3 text-13 text-warn" role="alert">{ending.words}</p>
      <button type="button" class="btn btn-primary" disabled={busy} onclick={() => void startLink()}
        >{ending.again}</button
      >
    {/if}
    {#if uploads.linkError}
      <p class="mt-2 mb-0 text-13 text-loss" role="alert">{uploads.linkError}</p>
    {/if}
  </div>
</SettingsSection>
