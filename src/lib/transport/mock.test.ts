/**
 * The mock transport, driven through the generated client. WS2 task 2.6.
 *
 * This is the pairing the task exists for: the real `createClient` output,
 * over the in-memory transport, with neither a daemon nor a WebView2 behind
 * it. Before WS2.6 neither half could be exercised from a test at all, because
 * the fixtures were private to `bridge.ts` and reachable only by being outside
 * Tauri with `import.meta.env.DEV` set.
 *
 * It is also the cheapest guard on the exit criterion. "Frontend behaviour
 * unchanged" is mostly a claim about wiring, and the way wiring breaks is a
 * command reaching the transport under the wrong name or with the wrong
 * argument shape.
 */

import { beforeEach, describe, expect, it } from "vitest";

import { createClient } from "../contract/client";
import type { Transport } from "./index";
import { mockTransport } from "./mock";

const client = createClient((command, args) => mockTransport.invoke(command, args));

describe("the generated client over the mock transport", () => {
  it("answers a read with the fixture rows", async () => {
    const rows = await client.list_recordings();
    expect(rows.length).toBeGreaterThan(0);
    expect(rows[0]).toHaveProperty("champion");
  });

  it("returns disk usage that agrees with the rows it reports", async () => {
    const rows = await client.list_recordings();
    const usage = await client.get_disk_usage();
    expect(usage.recording_count).toBe(rows.length);
    expect(usage.total_bytes).toBe(rows.reduce((a, r) => a + r.size_bytes, 0));
  });

  /**
   * Writes mutate the fixtures rather than no-op'ing, which is what makes a
   * two-step delete worth testing at all.
   */
  it("persists a write for the life of the session", async () => {
    const [first] = await client.list_recordings();
    const before = first.pinned;
    await client.set_pinned(first.id, !before);
    const [again] = await client.list_recordings();
    expect(again.pinned).toBe(!before);
    await client.set_pinned(first.id, before);
  });

  it("removes a row on delete", async () => {
    const rows = await client.list_recordings();
    const victim = rows[rows.length - 1];
    await client.delete_recording(victim.id);
    const after = await client.list_recordings();
    expect(after.map((r) => r.id)).not.toContain(victim.id);
  });

  /**
   * Rejecting rather than no-op'ing is deliberate: outside the webview there
   * is nothing to restart into, and a button that silently "worked" would be
   * the one piece of this flow a browser session could not tell apart from
   * the real thing.
   */
  it("refuses an install rather than pretending", async () => {
    await expect(client.install_update()).rejects.toThrow(/not available/i);
  });

  it("says so for a command it has no fixture for", async () => {
    await expect(mockTransport.invoke("no_such_command", {})).rejects.toThrow(/no dev fixture/i);
  });
});

describe("the review over the mock transport", () => {
  it("opens one game per recording and keeps what is saved to it", async () => {
    const [row] = await client.list_recordings();
    const gameId = await client.open_game_for_recording(row.id);
    expect(await client.open_game_for_recording(row.id)).toBe(gameId);

    const review = await client.get_game_review(gameId);
    expect(review?.objectives.length).toBeGreaterThan(0);
    await client.save_game_review(gameId, {
      game_rating: "win",
      lane_rating: null,
      mental_rating: "good",
      first_clear_ms: 178_000,
      smites_at_clear: 1,
      deaths: null,
      free_notes: "",
    });
    expect((await client.get_game_review(gameId))?.review?.game_rating).toBe("win");
  });

  it("promotes a takeaway into an active objective once", async () => {
    const [row] = await client.list_recordings();
    const gameId = await client.open_game_for_recording(row.id);
    const takeaway = await client.add_takeaway({ kind: "game", id: gameId }, "Contest grubs");
    const objective = await client.promote_takeaway(takeaway.id, "macro");
    expect((await client.promote_takeaway(takeaway.id, "macro")).id).toBe(objective.id);
    const active = await client.list_objectives("active");
    expect(active.map((o) => o.body)).toContain("Contest grubs");
  });
});

describe("the cloud over the mock transport", () => {
  it("links, refuses a token of the wrong shape, and unlinks", async () => {
    const start = await client.cloud_status();
    expect(start.linked).toBe(true);
    expect(start.plan).not.toBeNull();

    const unlinked = await client.cloud_unlink();
    expect(unlinked.linked).toBe(false);
    expect(unlinked.plan).toBeNull();
    expect(unlinked.usage).toBeNull();
    expect((await client.cloud_status()).linked).toBe(false);

    await expect(client.cloud_link_with_token("not-a-token")).rejects.toThrow();
    expect((await client.cloud_status()).linked).toBe(false);

    const linked = await client.cloud_link_with_token("kgd_example_token");
    expect(linked.linked).toBe(true);
    expect(linked.plan).not.toBeNull();
    // Never returned, in whatever shape.
    expect(JSON.stringify(linked)).not.toContain("kgd_example_token");
    await expect(client.cloud_link_with_token("kgd_other")).rejects.toThrow();
  });

  it("waits with a code until it is cancelled", async () => {
    await client.cloud_unlink();
    expect(await client.cloud_link_status()).toEqual({ kind: "idle" });
    const waiting = await client.cloud_link_start();
    expect(waiting.kind).toBe("waiting");
    expect(await client.cloud_link_status()).toEqual(waiting);
    expect(await client.cloud_link_cancel()).toEqual({ kind: "idle" });
    // Linked again for the tests that follow, which share this state.
    await client.cloud_link_with_token("kgd_example_token");
  });

  it("lists the fixture rows and enqueues a new one", async () => {
    const before = await client.upload_list();
    const states = before.map((u) => u.state);
    for (const state of [
      "uploading",
      "done",
      "failed",
      "queued",
      "paused",
      "over_quota",
    ] as const) {
      expect(states).toContain(state);
    }
    expect(before.find((u) => u.state === "queued")?.waiting).toEqual({
      kind: "behind",
      recordingId: 14,
    });

    expect(await client.upload_enqueue(900)).toBe("new");
    expect(await client.upload_enqueue(900)).toBe("alreadyQueued");
    const after = await client.upload_list();
    expect(after.find((u) => u.recordingId === 900)?.state).toBe("queued");
  });

  it("retries a failed row, cancels a live one and leaves a done one", async () => {
    expect(await client.upload_retry(10)).toBe(true);
    expect((await client.upload_list()).find((u) => u.recordingId === 10)?.state).toBe("queued");
    expect(await client.upload_retry(10)).toBe(false);

    await client.upload_cancel(10);
    expect((await client.upload_list()).find((u) => u.recordingId === 10)?.state).toBe("cancelled");
    expect(await client.upload_enqueue(10)).toBe("requeued");

    await client.upload_cancel(7);
    expect((await client.upload_list()).find((u) => u.recordingId === 7)?.state).toBe("done");
    await expect(client.upload_cancel(12345)).rejects.toThrow();
  });

  it("retries a row that is backing off now", async () => {
    const row = () => client.upload_list().then((l) => l.find((u) => u.recordingId === 11));
    expect((await row())?.waiting?.kind).toBe("backoff");
    expect(await client.upload_retry(11)).toBe(true);
    expect((await row())?.waiting).toBeNull();
    expect((await row())?.nextAttemptAt).toBeNull();
  });

  it("pauses and resumes every live row, and restores what each waited for", async () => {
    const wait = (id: number) =>
      client.upload_list().then((l) => l.find((u) => u.recordingId === id)?.waiting);
    const before = await wait(12);
    await client.upload_pause_all();
    expect(await wait(14)).toEqual({ kind: "pausedByUser" });
    expect(await wait(7)).toBeNull();
    expect((await client.cloud_status()).uploads_paused).toBe(true);
    await client.cloud_unlink();
    expect((await client.cloud_status()).uploads_paused).toBe(true);
    await client.cloud_link_with_token("kgd_example_token");
    expect((await client.cloud_status()).uploads_paused).toBe(true);
    await client.upload_resume_all();
    expect(await wait(14)).toBeNull();
    expect(await wait(12)).toEqual(before);
    expect((await client.cloud_status()).uploads_paused).toBe(false);
  });

  it("keeps the upload limit and the metered choice, and refuses a limit out of range", async () => {
    const was = await client.cloud_get_policy();
    expect(was).toMatchObject({ max_upload_kbps: null, metered: "pause" });
    for (const bad of [0, 999, 1_000_001, 2500.5]) {
      await expect(client.cloud_set_policy({ ...was, max_upload_kbps: bad })).rejects.toThrow(
        "the upload limit must be between 1 and 1000 Mbit/s",
      );
    }
    expect(await client.cloud_get_policy()).toEqual(was);
    for (const kbps of [1000, 1_000_000]) {
      const next = { ...was, max_upload_kbps: kbps, metered: "upload" as const };
      expect(await client.cloud_set_policy(next)).toEqual(next);
    }
    expect(await client.cloud_set_policy(was)).toEqual(was);
  });

  it("keeps the audio choice, mix until set, and refuses one it does not know", async () => {
    const was = await client.cloud_get_policy();
    expect(was.audio).toBe("mix");
    await expect(client.cloud_set_policy({ ...was, audio: "microphone" as never })).rejects.toThrow(
      "the audio choice must be mix, game or all",
    );
    const next = { ...was, audio: "game" as const };
    expect(await client.cloud_set_policy(next)).toEqual(next);
    expect(await client.cloud_set_policy(was)).toEqual(was);
  });

  it("deletes the cloud copy of a done row only", async () => {
    await expect(client.cloud_delete_vod(14)).rejects.toThrow("has not finished");
    await expect(client.cloud_delete_vod(12345)).rejects.toThrow();
    await client.cloud_delete_vod(7);
    expect((await client.upload_list()).some((u) => u.recordingId === 7)).toBe(false);
  });
});

describe("the argument names the client sends", () => {
  /**
   * The one thing that breaks silently. `rename_all = "camelCase"` on the
   * generated `Args` struct means Rust parses `recordingId`; a client sending
   * `recording_id` would deserialize to a default and the command would act on
   * the wrong row. The mock reads the same key, so this pins both halves.
   */
  let seen: { command: string; args: Record<string, unknown> } | null = null;
  const spy: Transport = {
    invoke(command, args) {
      seen = { command, args };
      return Promise.resolve(null);
    },
  };
  const spied = createClient((command, args) => spy.invoke(command, args));

  beforeEach(() => {
    seen = null;
  });

  it("camelCases an argument, and leaves the command name alone", async () => {
    await spied.get_recording_markers(42);
    expect(seen).toEqual({ command: "get_recording_markers", args: { recordingId: 42 } });
  });

  it("sends every argument of a multi-argument command", async () => {
    await spied.set_pinned(7, true);
    expect(seen).toEqual({ command: "set_pinned", args: { recordingId: 7, pinned: true } });
  });

  it("sends an empty object for a command that takes nothing", async () => {
    await spied.list_recordings();
    expect(seen).toEqual({ command: "list_recordings", args: {} });
  });
});
