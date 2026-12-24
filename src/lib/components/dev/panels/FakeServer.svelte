<!--
  A fake `kage-api` and object store, so the upload queue can be driven with no
  server: stall a part, expire an upload, answer "quota exceeded", and start a
  game in the middle of an upload.

  Starting it moves `cloud.api_base` and links a fake token; stopping it puts
  both back. The state shown here is the daemon's, read once a second while the
  panel is open. Every string comes from the daemon, so every one is
  interpolated and none is rendered as markup.

  The game buttons send the Simulate panel's own state events through
  `dev_dispatch_state_event`. A game that really starts the recorder is
  Simulate's.
-->

<script lang="ts">
import { tryCall } from "../../../../dev/ipc";
import type { DispatchReport, FakeServerStatus } from "../../../../dev/types";
import {
  type DispatchEvent,
  endGameEvents,
  parsePart,
  startGameEvents,
} from "../../../dev/fakeServer";
import { bytes } from "../../../dev/format";
import { dev } from "../../../stores/dev.svelte";
import { devToast } from "../../../stores/devToast.svelte";
import Card from "../Card.svelte";
import DataTable from "../DataTable.svelte";
import KeyValues from "../KeyValues.svelte";
import PanelHead from "../PanelHead.svelte";
import Pill from "../Pill.svelte";

let status = $state<FakeServerStatus | null>(null);
let failure = $state<string | null>(null);
let partText = $state("");
let busy = $state(false);

const fake = $derived(status?.fake ?? null);
const machineState = $derived(dev.health?.supervisor.state ?? "Idle");

function take(result: { ok: true; value: FakeServerStatus } | { ok: false; error: string }) {
  if (result.ok) {
    status = result.value;
    failure = null;
    if (result.value.note) devToast(result.value.note);
  } else {
    failure = result.error;
    devToast(result.error, "err");
  }
}

async function refresh() {
  const result = await tryCall<FakeServerStatus>("dev_fake_server_status");
  if (result.ok) {
    status = result.value;
    failure = null;
  } else {
    failure = result.error;
  }
}

$effect(() => {
  void refresh();
  const timer = setInterval(() => void refresh(), 1000);
  return () => clearInterval(timer);
});

async function run(command: string, args?: Record<string, unknown>) {
  if (busy) return;
  busy = true;
  try {
    take(await tryCall<FakeServerStatus>(command, args));
  } finally {
    busy = false;
  }
}

function stall() {
  const parsed = parsePart(partText);
  if ("error" in parsed) {
    devToast(parsed.error, "err");
    return;
  }
  void run("dev_fake_server_stall", { partNumber: parsed.part });
}

async function sendEvents(events: DispatchEvent[], refusal: string | null, done: string) {
  if (refusal) {
    devToast(refusal, "err");
    return;
  }
  for (const event of events) {
    const result = await tryCall<DispatchReport>("dev_dispatch_state_event", { event });
    if (!result.ok) {
      devToast(result.error, "err");
      return;
    }
  }
  devToast(done, "ok");
}

function startGame() {
  const { events, refusal } = startGameEvents(machineState);
  void sendEvents(events, refusal, "Champion select sent: the queue now sees a game");
}

function endGame() {
  const { events, refusal } = endGameEvents();
  void sendEvents(events, refusal, "End of game sent: the queue may go on");
}

const stallText = $derived.by(() => {
  if (!fake) return "none";
  if (fake.stall_part !== null) return `every PUT of part ${fake.stall_part}`;
  if (fake.stall_next) return "the next PUT to arrive";
  return "none";
});
</script>

<PanelHead
  title="Fake server"
  description="A fake kage-api and object store on 127.0.0.1, for driving the upload queue with no server."
/>

<div class="warnbar">
  Start points <code>cloud.api_base</code> at the fake and links a fake token; Stop puts the
  address back and unlinks it. Start is refused while this PC holds a link, and Stop never unlinks
  one the fake did not make. Rows queued against the fake keep its upload ids: cancel them before
  linking a real server.
</div>

{#if status?.points_at_dead_fake}
  <div class="warnbar warnbar-danger">
    The daemon points at {status.api_base ?? "the fake's address"} but no fake is listening, as after
    a restart. Press Stop to put the address back and unlink.
  </div>
{/if}

{#if failure}
  <div class="warnbar warnbar-danger">{failure}</div>
{/if}

<Card title="Server">
  <div class="row" style="margin-bottom:.7rem">
    <Pill
      label="fake"
      value={status?.running ? "running" : "stopped"}
      tone={status?.running ? "ok" : ""}
    />
    <Pill
      label="link"
      value={status?.linked ? "linked" : "not linked"}
      tone={status?.linked ? "ok" : ""}
    />
    {#if fake?.quota_exceeded}<Pill label="quota" value="exceeded" tone="warn" />{/if}
  </div>

  <div class="row">
    <button type="button" disabled={busy || status?.running} onclick={() => void run("dev_fake_server_start")}>
      Start
    </button>
    <button type="button" class="danger" disabled={busy} onclick={() => void run("dev_fake_server_stop")}>
      Stop
    </button>
  </div>

  <div style="margin-top:.8rem">
    <KeyValues
      pairs={[
        ["Address", status?.address ?? "not running"],
        ["cloud.api_base now", status?.api_base ?? "absent"],
        [
          "To put back",
          status?.previous_saved ? (status.previous_api_base ?? "absent") : "nothing saved",
        ],
        ["Linked to", status?.linked_api_base ?? "not linked"],
      ]}
    />
  </div>
</Card>

<Card title="Link codes">
  <p class="hint">
    Unlink in Settings while the fake runs, press Link this PC, then act on the newest code here.
  </p>
  <div class="row" style="margin-top:.5rem">
    {#each ["approve", "refuse", "expire"] as action (action)}
      <button
        type="button"
        disabled={busy || !status?.running}
        onclick={() => void run("dev_fake_server_link_code", { action })}
      >
        {action[0].toUpperCase() + action.slice(1)}
      </button>
    {/each}
  </div>
  {#each fake?.codes ?? [] as code (code.user_code)}
    <div class="row" style="margin-top:.5rem">
      <Pill label={code.user_code} value={code.state} tone={code.state === "approved" ? "ok" : ""} />
    </div>
  {/each}
</Card>

<Card title="Controls">
  <div class="row">
    <label class="field field-inline">
      <span>Part</span>
      <input type="text" inputmode="numeric" style="width:5rem" placeholder="next" bind:value={partText} />
    </label>
    <button type="button" disabled={busy || !status?.running} onclick={stall}>Stall</button>
    <button type="button" disabled={busy || !status?.running} onclick={() => void run("dev_fake_server_release")}>
      Release
    </button>
    <span class="hint">holding: {stallText}</span>
  </div>

  <div class="row" style="margin-top:.7rem">
    <button
      type="button"
      class="danger"
      disabled={busy || !status?.running}
      onclick={() => void run("dev_fake_server_expire")}
    >
      Expire uploads
    </button>
    <label class="check">
      <input
        type="checkbox"
        checked={fake?.quota_exceeded ?? false}
        disabled={busy || !status?.running}
        onchange={(e) => void run("dev_fake_server_quota", { exceeded: e.currentTarget.checked })}
      />
      Quota exceeded
    </label>
  </div>

  <div class="row" style="margin-top:.7rem">
    <button type="button" onclick={startGame}>Start a game</button>
    <button type="button" onclick={endGame}>End the game</button>
    <span class="hint">supervisor: {machineState}</span>
  </div>

  <p class="hint-block">
    Stall with a part number holds every PUT of that part, a re-sent one included, until Release.
    Stall with no number holds only the next PUT to arrive. Expire makes every upload in progress
    answer 410 UPLOAD_EXPIRED. Quota exceeded answers 409 QUOTA_EXCEEDED to a new upload. The game
    buttons send champion select and end of game through the Simulate panel's state events: the
    queue counts champion select as a game and pauses, and a game that really starts the recorder
    is Simulate's InProgress.
  </p>
</Card>

{#if fake}
  <Card title="Uploads">
    <DataTable
      columns={["upload", "state", "parts held", "expires"]}
      rows={fake.uploads.map((u) => [
        u.upload_id,
        u.state,
        `${u.parts_held} of ${u.part_count}`,
        new Date(u.expires_at).toLocaleString(),
      ])}
      numericColumns={new Set(["parts held"])}
      emptyMessage="No uploads yet."
    />
    {#if fake.held.length > 0}
      <p class="hint-block">
        Held now: {fake.held.map((h) => `part ${h.part} of ${h.upload_id}`).join(", ")}
      </p>
    {/if}
  </Card>

  <Card title="VODs">
    <DataTable
      columns={["vod", "clientVodId", "status", "size", "review"]}
      rows={fake.vods.map((v) => [
        v.vod_id,
        v.client_vod_id,
        v.status,
        bytes(v.size_bytes),
        v.has_review ? "sent" : "none",
      ])}
      emptyMessage="No VODs yet."
    />
  </Card>
{/if}
