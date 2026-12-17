import { mount, unmount } from "svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { formatBytes } from "../../../format";
import type { RecordingRow } from "../../../types";
import type { Badge } from "../../cloud/words";
import Row from "./Row.svelte";

// The badge draws only once its icon is cached, and the cache is filled over
// IPC. Every other lookup is left real, so every other slot stays empty.
vi.mock("../../../icons", async (actual) => ({
  ...(await actual<typeof import("../../../icons")>()),
  positionIcon: (role: string | null) => (role === "Jungle" ? "position-jungle.svg" : null),
}));

/**
 * Parity for the row, against `frontend.md`'s "What a row says when the data is
 * missing" table.
 *
 * Match metadata arrives from two independent sources, so a row can carry
 * either, both or neither, and **a row that hid the slot when a value is
 * missing would be a different shape per recording**. That is the property
 * these tests are about: every column is still there, saying so.
 *
 * They also pin the thing the migration exists for. `library.ts` built this
 * row by concatenating HTML and escaping by hand; a filename reaches the title
 * through `vodTitle` and `db::reconcile` imports whatever the user drops in the
 * folder. The last test is the one that would catch an `{@html}` creeping back.
 */

function row(over: Partial<RecordingRow> = {}): RecordingRow {
  return {
    id: 1,
    path: "C:/vods/recording-1.mp4",
    started_at: Date.now(),
    duration_s: null,
    game_id: null,
    queue: null,
    champion: null,
    role: null,
    win: null,
    kda_k: null,
    kda_d: null,
    kda_a: null,
    patch: null,
    pinned: false,
    size_bytes: 1024,
    audio_tracks_json: null,
    game_mode: null,
    diagnostics_json: null,
    scoreboard_json: null,
    cs: null,
    tier: null,
    division: null,
    lp_after: null,
    lp_before: null,
    lp_delta: null,
    platform: null,
    ...over,
  } as RecordingRow;
}

const noop = () => {};
let host: HTMLElement | null = null;
let instance: Record<string, unknown> | null = null;

function render(
  r: RecordingRow,
  showInspect = false,
  over: Record<string, unknown> = {},
): HTMLElement {
  host = document.createElement("div");
  document.body.append(host);
  instance = mount(Row, {
    target: host,
    props: {
      row: r,
      onopen: noop,
      onpin: noop,
      ondelete: noop,
      oninspect: noop,
      showInspect,
      ...over,
    },
  });
  return host;
}

afterEach(async () => {
  if (instance) await unmount(instance, { outro: false });
  host?.remove();
  instance = null;
  host = null;
});

describe("a row with nothing known", () => {
  it("still renders every column", () => {
    // The shape is the point. An imported file has a path and a size and
    // nothing else, and it has to sit in the same grid as a ranked game.
    const el = render(row());
    // Each is one column, and the row's columns are the list's: a missing
    // block would shift every column after it.
    for (const block of [
      ".vod-meta",
      ".vod-portrait",
      ".vod-perks",
      ".vod-stats",
      ".vod-items",
      ".vod-versus",
      ".vod-slack",
      ".vod-actions",
    ]) {
      expect(el.querySelector(block), block).not.toBeNull();
    }
  });

  it("marks the missing values rather than leaving gaps", () => {
    // Queue, rank, length and KDA are all unknown here. The role says so by
    // having no badge, which the role test covers.
    expect(render(row()).querySelectorAll(".vod-missing").length).toBeGreaterThanOrEqual(4);
  });

  it("badges our portrait with the role, and nothing when it is unknown or has no icon", () => {
    const known = render(row({ champion: "Viego", role: "Jungle" }));
    const badge = known.querySelector(".vod-champion > .vod-portrait-wrap .vod-role");
    expect(badge?.getAttribute("title")).toBe("Jungle");
    // The icon is a mask the stylesheet fills, never an <img> of the gold.
    const glyph = badge?.querySelector<HTMLElement>(".vod-role-glyph");
    expect(glyph?.getAttribute("style")).toContain("position-jungle.svg");
    expect(badge?.querySelector("img, svg")).toBeNull();
    // The opponent played the same role, so theirs carries no badge.
    expect(known.querySelectorAll(".vod-role")).toHaveLength(1);

    // Top is a real role whose icon is not cached yet: offline before the
    // first fetch, which draws no badge rather than a stand-in.
    for (const role of [null, "Arena", "Top"]) {
      expect(
        render(row({ champion: "Viego", role })).querySelector(".vod-role"),
        String(role),
      ).toBeNull();
    }
  });

  it("says the champion and role in words only when there is no portrait", () => {
    // With a champion, the portrait and its badge say both.
    expect(
      render(row({ champion: "Viego", role: "Jungle" })).querySelector(".vod-champ"),
    ).toBeNull();
    // Without one, the title is an imported file's name, drawn nowhere else.
    expect(render(row()).querySelector(".vod-champ")?.textContent).toBe("recording-1.mp4");
  });

  it("says there is no matchup rather than drawing empty boxes", () => {
    // A row of blank boxes beside a "vs" reads as art that failed to load,
    // which is a bug report waiting to happen.
    const el = render(row());
    expect(el.querySelector(".vod-versus")?.getAttribute("data-unknown")).toBe("true");
    expect(el.textContent).toContain("No matchup recorded");
  });

  it("carries no outcome, which is how undecided is said", () => {
    // Absent rather than a third word: a word is on every decided row, so no
    // word means undecided, and the stripe is the neutral one. Nothing in the
    // data tells a remake from an unknown result.
    const el = render(row());
    expect(el.querySelector(".vod-row")?.getAttribute("data-outcome")).toBe("unknown");
    expect(el.querySelector(".vod-outcome")).toBeNull();
    expect(el.querySelector(".vod-stripe")?.classList.contains("bg-muted")).toBe(true);
  });
});

describe("the outcome", () => {
  it("says Victory, in win, and marks the row", () => {
    const el = render(row({ win: true }));
    expect(el.querySelector(".vod-row")?.getAttribute("data-outcome")).toBe("win");
    expect(el.querySelector(".vod-outcome")?.textContent).toBe("Victory");
    expect(el.querySelector(".vod-outcome")?.classList.contains("text-win")).toBe(true);
    expect(el.querySelector(".vod-stripe")?.classList.contains("bg-win")).toBe(true);
  });

  it("says Defeat, in loss, and marks the row", () => {
    const el = render(row({ win: false }));
    expect(el.querySelector(".vod-row")?.getAttribute("data-outcome")).toBe("loss");
    expect(el.querySelector(".vod-outcome")?.textContent).toBe("Defeat");
    expect(el.querySelector(".vod-outcome")?.classList.contains("text-loss")).toBe(true);
    expect(el.querySelector(".vod-stripe")?.classList.contains("bg-loss")).toBe(true);
  });
});

describe("KDA", () => {
  it("shows all three, with deaths picked out", () => {
    const el = render(row({ kda_k: 7, kda_d: 2, kda_a: 11 }));
    const kda = el.querySelector(".vod-kda");
    expect(kda?.textContent?.replace(/\s+/g, "")).toBe("7/2/11");
    expect(kda?.querySelector(".vod-deaths")?.textContent).toBe("2");
  });

  it("is all three or nothing", () => {
    // A partial KDA reads as a real one.
    const el = render(row({ kda_k: 7, kda_d: null, kda_a: 11 }));
    expect(el.querySelector(".vod-kda .vod-missing")).not.toBeNull();
  });
});

describe("the rank column", () => {
  it("shows the tier and division", () => {
    const el = render(row({ tier: "GOLD", division: "II" }));
    expect(el.textContent).toContain("Gold II");
  });

  it("shows no LP without a tier", () => {
    // A number with no scale is not a standing, and a row from before
    // migration 10 has neither.
    const el = render(row({ tier: null, division: null, lp_after: 42 }));
    expect(el.textContent).not.toContain("42 LP");
  });
});

const tick = () => new Promise((r) => setTimeout(r, 0));

async function openMenu(el: HTMLElement) {
  el.querySelector<HTMLButtonElement>('[aria-label="Recording actions"]')?.click();
  await tick();
}

describe("the actions", () => {
  it("shows a pin beside the result word only when pinned", () => {
    const pinned = render(row({ pinned: true, win: true }));
    expect(pinned.querySelector(".vod-meta .vod-pinned svg")).not.toBeNull();
    expect(pinned.querySelector(".vod-pinned")?.textContent).toContain("Pinned");
    expect(render(row({ pinned: false, win: true })).querySelector(".vod-pinned")).toBeNull();
  });

  it("reflects the pinned state on the menu's pin item", async () => {
    const pinned = render(row({ pinned: true }));
    await openMenu(pinned);
    expect(pinned.querySelector(".pin-btn")?.getAttribute("aria-checked")).toBe("true");
    const loose = render(row({ pinned: false }));
    await openMenu(loose);
    expect(loose.querySelector(".pin-btn")?.getAttribute("aria-checked")).toBe("false");
  });

  it("passes a VOD address through to the menu's Copy link", async () => {
    const oncopylink = vi.fn();
    const el = render(row(), false, { vodUrl: "https://kagerec.gg/vod/V1", oncopylink });
    await openMenu(el);
    el.querySelector<HTMLButtonElement>(".copy-link-btn")?.click();
    expect(oncopylink).toHaveBeenCalledWith("https://kagerec.gg/vod/V1");
    const none = render(row());
    await openMenu(none);
    expect(none.querySelector(".copy-link-btn")).toBeNull();
  });

  it("hides the inspect item unless the build has the dev commands", async () => {
    const without = render(row(), false);
    await openMenu(without);
    expect(without.querySelector('[aria-label="Inspect in the dev portal"]')).toBeNull();
    const withIt = render(row(), true);
    await openMenu(withIt);
    expect(withIt.querySelector('[aria-label="Inspect in the dev portal"]')).not.toBeNull();
  });
});

describe("a row with no spells", () => {
  it("still draws two empty spell frames, sized", () => {
    const frames = render(row()).querySelectorAll(".vod-perks .vod-slot-empty");
    expect(frames).toHaveLength(2);
    for (const f of frames) expect(f.classList.contains("size-7")).toBe(true);
  });
});

describe("the level badge and the line under the row", () => {
  it("shows our level on the portrait, and nothing when it is unknown", () => {
    const board = JSON.stringify({
      players: [{ champion: "Ahri", team: "ORDER", is_us: true, level: 18, items: [], spells: [] }],
    });
    const el = render(row({ champion: "Ahri", scoreboard_json: board }));
    const badge = el.querySelector(".vod-portrait-wrap .vod-level");
    expect(badge?.textContent?.trim()).toBe("18");
    expect(badge?.getAttribute("title")).toBe("Level 18");
    expect(render(row({ champion: "Ahri" })).querySelector(".vod-level")).toBeNull();
  });

  it("says length, size and age in one line", () => {
    const el = render(row({ duration_s: 1860, size_bytes: 3 * 1024 * 1024 * 1024 }));
    const when = el.querySelector(".vod-when");
    expect(when?.textContent).toContain("31:00");
    expect(when?.querySelector(".vod-size")?.textContent).toBe(formatBytes(3 * 1024 * 1024 * 1024));
    expect(when?.querySelector("time")).not.toBeNull();
    expect(el.querySelector(".vod-slack .vod-size")).toBeNull();
  });
});

describe("a row with a full scoreboard", () => {
  const board = {
    players: [
      {
        champion: "Ahri",
        team: "ORDER",
        position: "Middle",
        is_us: true,
        level: 18,
        kills: 9,
        deaths: 3,
        assists: 7,
        cs: 240,
        items: [3020, 6655, 3157],
        spells: ["Flash", "Ignite"],
      },
      {
        champion: "Zed",
        team: "CHAOS",
        position: "Middle",
        level: 17,
        kills: 4,
        deaths: 6,
        assists: 2,
        cs: 198,
        items: [3006, 6693],
        spells: [],
      },
    ],
    our_runes: {
      keystone_id: 8112,
      keystone: "Electrocute",
      primary_tree_id: 8100,
      secondary_tree_id: 8300,
    },
  };

  const withBoard = (over: Partial<RecordingRow> = {}) =>
    row({ scoreboard_json: JSON.stringify(board), ...over });

  it("draws the lane opponent rather than the whole lobby", () => {
    // Ten champions told you who was in the game; one tells you who you
    // actually played against, which is what a person is reconstructing.
    const el = render(withBoard());
    const versus = el.querySelector(".vod-versus");
    expect(versus?.getAttribute("data-unknown")).toBeNull();
    expect(versus?.textContent).toContain("Zed");
    expect(versus?.textContent?.replace(/\s+/g, "")).toContain("4/6/2");
    expect(versus?.textContent).not.toContain("198 CS");
  });

  const laner = (
    champion: string,
    team: string,
    position: string,
    over: Record<string, unknown> = {},
  ) => ({
    champion,
    team,
    position,
    is_us: team === "ORDER",
    level: 16,
    kills: 1,
    deaths: 2,
    assists: 3,
    cs: 200,
    items: [6672, 3031, 3094, 3363],
    trinket: 3363,
    spells: ["Flash", "Heal"],
    ...over,
  });

  const boxesOf = (el: HTMLElement) =>
    [...el.querySelectorAll(".vod-items")].map((grid) => [...grid.querySelectorAll(".vod-slot")]);

  it("puts the trinket in the fourth box, and gives a bot laner an eighth for boots", () => {
    const board = {
      players: [
        laner("Jinx", "ORDER", "Bottom", { role_item: 3006 }),
        laner("Caitlyn", "CHAOS", "Bottom", { role_item: 3008 }),
      ],
    };
    const grids = boxesOf(render(row({ scoreboard_json: JSON.stringify(board) })));
    // Only our build is in the row; the opponent's is on the review page.
    expect(grids).toHaveLength(1);
    const [ours] = grids;
    expect(ours).toHaveLength(8);
    expect(ours?.[3]?.getAttribute("title")).toBe("Item 3363");
    expect(ours?.[7]?.getAttribute("title")).toBe("Item 3006");
  });

  it("draws seven boxes for every other role, and never its quest token", () => {
    // 1209 is the jungle quest reward: a marker, not an item.
    const board = {
      players: [
        laner("Viego", "ORDER", "Jungle", { role_item: 1209 }),
        laner("Qiyana", "CHAOS", "Jungle", { role_item: 1209 }),
      ],
    };
    const el = render(row({ scoreboard_json: JSON.stringify(board) }));
    const grids = boxesOf(el);
    expect(grids).toHaveLength(1);
    expect(grids[0]).toHaveLength(7);
    expect(el.querySelector('[title="Item 1209"]')).toBeNull();
  });

  it("names the opponent and their K/D/A only", () => {
    const versus = render(withBoard()).querySelector(".vod-versus");
    expect(versus?.querySelector(".vod-versus-name")?.textContent).toBe("Zed");
    expect(versus?.querySelector(".vod-versus-kda")).not.toBeNull();
    for (const part of [".vod-portrait", ".vod-perks", ".vod-stats", ".vod-items"]) {
      expect(versus?.querySelector(part), part).toBeNull();
    }
  });

  it("renders every inventory slot, filled or not", () => {
    // **Empty slots are rendered, not skipped.** A build with three items is a
    // different thing from a game with no scoreboard, and a row that shrank to
    // fit would say neither.
    const el = render(withBoard());
    const ours = el.querySelector(".vod-items");
    expect(ours?.querySelectorAll(".vod-slot")).toHaveLength(7);
    expect(ours?.querySelectorAll(".vod-slot-empty")).toHaveLength(4);
  });

  it("renders two spells and two runes, in that order", () => {
    // Order is load-bearing: the grid fills by column, so these four land as
    // spell 1, spell 2 | keystone, secondary tree.
    const perks = render(withBoard()).querySelector(".vod-perks");
    const slots = perks?.querySelectorAll(".vod-slot") ?? [];
    expect(slots).toHaveLength(4);
    expect(slots[0].getAttribute("title")).toBe("Flash");
    expect(slots[1].getAttribute("title")).toBe("Ignite");
    expect(slots[2].getAttribute("title")).toBe("Electrocute");
    expect(slots[3].getAttribute("title")).toBe("Secondary tree");
  });

  it("draws no rune slots when there is no rune page (#281)", () => {
    // ARAM Mayhem (queue 2400) plays with augments, not runes. The live
    // poller drops a page with no keystone and the match-history rebuild a
    // participant with no perk0, so the stored board has no `our_runes` at
    // all. Two empty frames would draw a page that never existed.
    const mayhem = {
      players: [
        {
          champion: "Jinx",
          team: "ORDER",
          is_us: true,
          level: 18,
          kills: 14,
          deaths: 9,
          assists: 31,
          cs: 88,
          items: [3031, 3094, 3006, 3036],
          spells: ["Flash", "Mark"],
        },
        {
          champion: "Lux",
          team: "CHAOS",
          level: 18,
          kills: 11,
          deaths: 12,
          assists: 27,
          cs: 41,
          items: [6655, 3020],
          spells: ["Flash", "Mark"],
        },
      ],
      our_team: "ORDER",
    };
    const el = render(row({ queue: 2400, scoreboard_json: JSON.stringify(mayhem) }));
    const slots = el.querySelector(".vod-perks")?.querySelectorAll(".vod-slot") ?? [];
    expect(slots).toHaveLength(2);
    expect(slots[0].getAttribute("title")).toBe("Flash");
    expect(slots[1].getAttribute("title")).toBe("Mark");
    expect(el.querySelector(".vod-perks .vod-slot-empty")).toBeNull();
  });

  it("draws no rune slots when there is no scoreboard at all", () => {
    const perks = render(row()).querySelector(".vod-perks");
    expect(perks?.querySelectorAll(".vod-slot")).toHaveLength(2);
  });

  it("uses spell ids when the board was rebuilt from match history", () => {
    // Names when captured live, ids when rebuilt. Both find the art; neither
    // is converted into the other.
    const el = render(
      row({
        scoreboard_json: JSON.stringify({
          players: [{ ...board.players[0], spells: [], spell_ids: [4, 14] }],
        }),
      }),
    );
    const slots = el.querySelector(".vod-perks")?.querySelectorAll(".vod-slot") ?? [];
    expect(slots[0].getAttribute("title")).toBe("Spell 4");
    expect(slots[1].getAttribute("title")).toBe("Spell 14");
  });

  it("names the opponent in the accessible name", () => {
    expect(render(withBoard()).querySelector(".vod-row")?.getAttribute("aria-label")).toContain(
      "Zed",
    );
  });
});

describe("the actions do not open the recording", () => {
  /**
   * `library.ts` did this by checking `closest(".vod-actions")` in a delegated
   * handler on the grid. Without it, pinning or deleting also opens the VOD,
   * which for delete means opening the thing you just destroyed.
   *
   * Tested through `Row` rather than `RowActions`: Svelte delegates these
   * events to the mount root, so `stopPropagation` in the child is only
   * meaningful against the parent handler it is actually guarding, which is
   * the article's.
   */
  it("opening the menu does not open it", async () => {
    const onopen = vi.fn();
    const el = render(row(), false, { onopen });
    await openMenu(el);
    expect(onopen).not.toHaveBeenCalled();
  });

  it("pinning does not open it", async () => {
    const onopen = vi.fn();
    const el = render(row(), false, { onopen });
    await openMenu(el);
    el.querySelector<HTMLButtonElement>(".pin-btn")?.click();
    await tick();
    expect(onopen).not.toHaveBeenCalled();
  });

  it("arming a delete does not open it", async () => {
    const onopen = vi.fn();
    const el = render(row(), false, { onopen });
    await openMenu(el);
    el.querySelector<HTMLButtonElement>('[aria-label="Delete recording"]')?.click();
    await tick();
    expect(onopen).not.toHaveBeenCalled();
  });

  it("clicking the row itself does open it", async () => {
    // The other half: without this the first two tests would pass on a row
    // that is not clickable at all.
    const onopen = vi.fn();
    const el = render(row(), false, { onopen });
    el.querySelector<HTMLElement>(".vod-champ")?.click();
    await Promise.resolve();
    expect(onopen).toHaveBeenCalledOnce();
  });
});

describe("untrusted input", () => {
  /**
   * **The reason WS4 replaced this template.** `db::reconcile` imports whatever
   * video file the user drops into the recordings folder, `vodTitle` falls back
   * to the filename, and `library.ts` built the row by concatenating HTML with
   * `escapeHtml` / `escapeAttr` applied by hand at each site. Svelte's default
   * interpolation is what replaces both, and this is the test that fails if an
   * `{@html}` is ever introduced here.
   */
  it("renders a filename that looks like markup as text", () => {
    const nasty = "<img src=x onerror=alert(1)>";
    const el = render(row({ path: `C:/vods/${nasty}.mp4` }));

    // Nothing was parsed as markup: no element came out of it, and the
    // champion cell holds the string itself.
    expect(el.querySelectorAll("img")).toHaveLength(0);
    expect(el.querySelector(".vod-champ")?.textContent).toBe(`${nasty}.mp4`);

    // Asserting on `innerHTML` here would be a trap worth naming: the same
    // string is also a `title` attribute, and serializing an attribute
    // escapes `&` and `"` but not `<`, so `innerHTML` legitimately contains
    // `<img` inside a quoted value. That is not markup and never becomes
    // markup; what matters is that it is an attribute Svelte *set*, rather
    // than characters concatenated into a template.
    expect(el.querySelector(".vod-champ")?.getAttribute("title")).toBe(`${nasty}.mp4`);
  });

  it("puts it in the accessible name as text too", () => {
    const nasty = '" onmouseover="alert(1)';
    const el = render(row({ path: `C:/vods/${nasty}.mp4` }));
    const article = el.querySelector(".vod-row");
    expect(article?.getAttribute("onmouseover")).toBeNull();
    expect(article?.getAttribute("aria-label")).toContain(nasty);
  });

  /**
   * A capture problem's reason is what a Windows call said (#10): untrusted
   * in the same way a filename is, and shown the same way.
   */
  it("renders a capture problem's reason as text", () => {
    const nasty = '<img src=x onerror=alert(1)>" onmouseover="alert(2)';
    const el = render(
      row({
        diagnostics_json: JSON.stringify({
          capture_problems: [{ kind: "sourceFailed", source: "<b>game</b>", reason: nasty }],
        }),
      }),
    );
    const line = el.querySelector(".vod-without");
    expect(el.querySelectorAll("img, b")).toHaveLength(0);
    expect(line?.textContent).toBe("Recorded without <b>game</b> audio");
    expect(line?.getAttribute("title")).toContain(nasty);
    expect(line?.getAttribute("onmouseover")).toBeNull();
  });
});

describe("what a capture failure cost", () => {
  it("says nothing on a clean row, and keeps the slack column", () => {
    const el = render(row({ diagnostics_json: JSON.stringify({ backend: "own", markers: 2 }) }));
    expect(el.querySelector(".vod-without")).toBeNull();
    expect(el.querySelector(".vod-slack")).not.toBeNull();
  });

  it("says what the recording is without, with every reason in the tooltip", () => {
    const el = render(
      row({
        diagnostics_json: JSON.stringify({
          capture_problems: [
            {
              kind: "sourceFailed",
              source: "game",
              reason: "process-loopback activation for PID 7 was refused: (0x80070005)",
            },
          ],
          windows_build: 19045,
        }),
      }),
    );
    const line = el.querySelector(".vod-without");
    // In the slack column, so the row keeps its shape.
    expect(line?.closest(".vod-slack")).not.toBeNull();
    expect(line?.textContent).toBe("Recorded without game audio");
    expect(line?.getAttribute("title")).toBe(
      "Recorded without game audio (process-loopback activation for PID 7 was refused: (0x80070005)).",
    );
  });
});

describe("the upload badge and the Upload button", () => {
  const badge = (over: Partial<Badge>): Badge => ({
    kind: "uploading",
    word: "Uploading",
    icon: "cloud-upload",
    tone: "text-text-2",
    percent: 45,
    sub: null,
    title: "Uploading, 45% sent.",
    ...over,
  });

  it("says the one word, with the percentage, in the slack column", () => {
    const el = render(row(), false, { badge: badge({}) });
    const b = el.querySelector(".upload-badge");
    expect(b?.closest(".vod-slack")).not.toBeNull();
    expect(b?.textContent?.replace(/\s+/g, " ").trim()).toBe("Uploading 45%");
    expect(b?.className).toContain("text-text-2");
    expect(el.querySelector(".vod-upload")).toBeNull();
  });

  it("puts a failure's short reason under the word, in its tone", () => {
    const el = render(row(), false, {
      badge: badge({
        kind: "failed",
        word: "Upload failed",
        icon: "alert",
        tone: "text-loss",
        percent: null,
        sub: "Gave up after 10 tries",
      }),
    });
    expect(el.querySelector(".badge-word")?.textContent).toBe("Upload failed");
    expect(el.querySelector(".badge-sub")?.textContent).toBe("Gave up after 10 tries");
    expect(el.querySelector(".upload-badge")?.className).toContain("text-loss");
  });

  it("offers an Upload button that does not open the row", () => {
    const onopen = vi.fn();
    const onupload = vi.fn();
    const r = row({ id: 7 });
    const el = render(r, false, { canUpload: true, onopen, onupload });
    el.querySelector<HTMLButtonElement>(".vod-upload")?.click();
    expect(onupload).toHaveBeenCalledWith(r);
    expect(onopen).not.toHaveBeenCalled();
  });

  it("has no Upload button for a recording that cannot be uploaded, or has a badge", () => {
    expect(render(row()).querySelector(".vod-upload")).toBeNull();
  });
});
