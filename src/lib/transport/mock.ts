/**
 * The in-memory transport, and the fixtures behind it. WS2 task 2.6.
 *
 * Outside the Tauri webview there is no `invoke`, so every command rejects and
 * the whole UI renders as an error state. That makes the plain `vite` dev
 * server, which reloads far faster than a Tauri rebuild, useless for exactly
 * the layout and theming work it is best at. This answers from fixtures
 * instead.
 *
 * It is also what lets Vitest run component tests with neither a daemon nor a
 * WebView2 behind them, which is the reason this is a transport rather than a
 * branch inside `call`: a test picks it explicitly instead of depending on
 * which globals happen to be absent.
 *
 * Moved here wholesale from `bridge.ts`, where it was two thirds of the file
 * and mixed in with the real one.
 */

import type {
  AudioInputDevice,
  AudioLayout,
  AudioPreset,
  LcuStatus,
  MarkerRow,
  RecordingRow,
  SampleRow,
  SupervisorStatus,
  UpdateStatus,
} from "../../types";
import type {
  CaptureCheckReport,
  CaptureStatus,
  CloudPlan,
  CloudPolicy,
  CloudStatus,
  CloudUsage,
  Enqueued,
  GameReview,
  LinkState,
  Note,
  NoteKind,
  Objective,
  ObjectiveCategory,
  ObjectiveStatus,
  ReviewInput,
  Takeaway,
  TakeawayOwner,
  UploadEntry,
  UploadState,
} from "../contract/types";
import type { Transport } from "./index";

function row(
  id: number,
  champion: string | null,
  win: boolean | null,
  overrides: Partial<RecordingRow> = {},
): RecordingRow {
  // Fixed epoch, one day apart, so the fixtures don't shuffle between
  // reloads while you're comparing two versions of a card.
  const day = 24 * 60 * 60 * 1000;
  return {
    id,
    path: `/fixtures/recording-${id}.mp4`,
    started_at: Date.parse("2025-08-01T19:00:00Z") + id * day,
    duration_s: 1500 + id * 97,
    game_id: 5000 + id,
    queue: 420,
    game_mode: "CLASSIC",
    champion,
    role: "MIDDLE",
    win,
    kda_k: 7,
    kda_d: 3,
    kda_a: 11,
    patch: "15.17",
    pinned: false,
    file_pending: false,
    size_bytes: 1_900_000_000,
    audio_tracks_json: JSON.stringify(LAYOUTS.game_mic),
    // What the finalize observed, as against what the file holds. Nothing
    // in the main UI reads it — the dev portal does (#72) — but the mock
    // carries a realistic one so a browser-only session is not the odd
    // case out.
    // Ten champions, ours marked, so a browser-only session has a
    // scoreboard to draw before anyone has played a game — and so the
    // "no scoreboard" case is visibly a different row rather than the
    // only one that ever renders.
    scoreboard_json: JSON.stringify(fixtureScoreboard(champion)),
    cs: champion === null ? null : 180 + id * 11,
    // A ladder on most rows, and deliberately not on all of them: an
    // unranked game and a ranked one have to look different in a
    // browser-only session, or the empty case is the one nobody sees.
    tier: champion === null ? null : id % 3 === 0 ? "MASTER" : "EMERALD",
    division: champion === null || id % 3 === 0 ? null : "III",
    lp_after: champion === null ? null : id % 3 === 0 ? 412 : 38,
    diagnostics_json: JSON.stringify({
      game_id: 5000 + id,
      queue_id: 420,
      is_custom: false,
      polls: 1487,
      first_game_time_s: 0.4,
      last_game_time_s: 1495.2,
      ever_matched: true,
      alignment_offset_s: 18.6,
      backend: "stub",
      markers: 6,
      samples: 1486,
    }),
    ...overrides,
  };
}

// The three shapes the review player has to render: a single track (no stem
// picker at all), a multi-track recording, and an unknown layout.
const LAYOUTS = {
  game: {
    sources: [{ kind: "game" }],
    tracks: [{ label: "Game", sources: [0] }],
  },
  game_mic: {
    sources: [{ kind: "game" }, { kind: "microphone" }],
    tracks: [
      { label: "Everything", sources: [0, 1] },
      { label: "Game", sources: [0] },
      { label: "Mic", sources: [1] },
    ],
  },
} satisfies Record<string, AudioLayout>;

// Deliberately awkward: nulls everywhere a rescan-imported file has them,
// a champion name long enough to wrap a card, and a filename that would
// break out of an attribute if it were interpolated unescaped.
/**
 * A plausible ten-player scoreboard for the fixtures.
 *
 * `null` champion means the live poller never matched us, which is the
 * shape a rescan import has — no scoreboard at all, so the row has to
 * render without one.
 */
function fixtureScoreboard(champion: string | null) {
  if (champion === null) return null;
  const cast = [
    "Garen",
    "Blitzcrank",
    "Jinx",
    "Thresh",
    "Zed",
    "Lux",
    "Nautilus",
    "Akali",
    "Pantheon",
  ];
  const items = [3089, 3157, 3020, 3135, 3116, 3363];
  return {
    our_team: "ORDER",
    our_runes: {
      keystone_id: 8112,
      keystone: "Electrocute",
      primary_tree_id: 8100,
      secondary_tree_id: 8300,
    },
    players: [champion, ...cast].map((name, i) => ({
      champion: name,
      team: i < 5 ? "ORDER" : "CHAOS",
      is_us: i === 0,
      level: 11 + (i % 5),
      kills: i === 0 ? 15 : (i * 2) % 9,
      deaths: i === 0 ? 3 : (i + 1) % 7,
      assists: i === 0 ? 5 : (i * 3) % 11,
      cs: 120 + i * 17,
      gold: 8_900 + ((i * 1_730) % 6_400),
      damage: 7_200 + ((i * 5_310) % 23_000),
      // Five positions a side, in cast order, so a browser-only session
      // draws a real matchup — the block exists to be looked at, and a mock
      // that never populates it is the one nobody checks.
      position: ["Top", "Jungle", "Middle", "Bottom", "Support"][i % 5],
      items: items.slice(0, 4 + (i % 3)),
      spells: ["Flash", i % 2 === 0 ? "Ignite" : "Teleport"],
    })),
  };
}

const FIXTURE_ROWS: RecordingRow[] = [
  row(1, "Ahri", true, { pinned: true }),
  // Single track: the player must hide the stem picker entirely.
  row(13, "Jinx", true, { audio_tracks_json: JSON.stringify(LAYOUTS.game) }),
  row(2, "Lee Sin", false, { kda_k: 2, kda_d: 9, kda_a: 4 }),
  row(3, "Aurelion Sol", true, { duration_s: 3120 }),
  row(4, "Kai'Sa", false),
  row(5, "Nunu & Willump", true),
  row(6, "Renata Glasc", false, { queue: 440 }),
  row(7, "Yasuo", true, { kda_k: 18, kda_d: 4, kda_a: 6 }),
  row(8, "Gwen", null, { win: null, kda_k: null, kda_d: null, kda_a: null }),
  // Live Client Data only: a Practice Tool game, or one recorded with no
  // LCU summary. There is no queue id to show, so the card has to fall
  // back to the mode rather than going blank.
  row(14, "Ahri", null, { queue: null, game_mode: "PRACTICETOOL", win: null }),
  // What `reconcile` produces for a file dropped into the folder: path and
  // size are all it knows.
  row(9, null, null, {
    champion: null,
    win: null,
    duration_s: null,
    queue: null,
    game_mode: null,
    kda_k: null,
    kda_d: null,
    kda_a: null,
    path: '/fixtures/clip " onerror="alert(1).mp4',
    size_bytes: 240_000_000,
    // A rescan knows nothing about a file's audio.
    audio_tracks_json: null,
  }),
  row(10, "Kled", true, { pinned: true, size_bytes: 3_400_000_000 }),
  row(11, "Zed", false),
  // Still being finished: the review page waits on it. The mock pushes no
  // events, so it never settles, which is what the screenshot wants.
  row(12, "Twisted Fate", true, { duration_s: 880, file_pending: true }),
];

/**
 * How far into the video the game clock starts, in the fixtures.
 *
 * A real recording begins on the loading screen and carries about twenty
 * seconds of it before anything happens — which is exactly what the review
 * player's window has to skip, so a browser-only session has to have one to
 * skip. The old fixtures used five seconds, which is short enough that the
 * behaviour was invisible.
 */
const LOADING_SCREEN_S = 20;

/**
 * How long the sample game runs, just past its last marker. Both densities of
 * samples reach it, as a real recording's do: the last frame of a match
 * timeline is the game's end.
 */
const GAME_LENGTH_S = 1620;

const FIXTURE_MARKERS: MarkerRow[] = [
  ["first_blood", 132],
  ["kill", 240],
  ["death", 415],
  ["dragon", 602],
  ["assist", 745],
  ["kill", 760],
  ["multikill", 762],
  ["turret", 900],
  ["death", 1105],
  ["voidgrubs", 1150],
  ["herald", 1180],
  ["baron", 1420],
  ["ace", 1444],
  ["kill", 1460],
  ["inhibitor", 1600],
].map(([kind, t], i) => ({
  id: i + 1,
  recording_id: 1,
  game_time_s: t as number,
  video_time_s: (t as number) + LOADING_SCREEN_S,
  kind: kind as string,
  payload_json: "{}",
}));

// A plausible arc: even early, ahead mid, thrown late.
const curve = (t: number) => Math.sin(t / 200) * 4200 + t * 2.4 - 900;

/**
 * Two densities, because that is what the real table holds.
 *
 * Kill and CS diffs are sampled live at 1 Hz; gold comes from the post-game
 * match timeline at one frame a minute and lands as rows of its own with
 * every other metric NULL (`lcu::timeline`). A mock that put all three on
 * every row would hide exactly the case the renderer has to handle — and
 * hide the "no gold data" state entirely. In time order, as the query answers.
 */
const FIXTURE_SAMPLES: SampleRow[] = [
  ...Array.from({ length: GAME_LENGTH_S / 5 + 1 }, (_, i) => {
    const t = i * 5;
    return {
      id: i + 1,
      recording_id: 1,
      game_time_s: t,
      video_time_s: t + LOADING_SCREEN_S,
      our_team: "ORDER",
      gold_diff: null,
      kill_diff: Math.round(curve(t) / 900),
      cs_diff: Math.round(curve(t) / 260),
      our_gold: 300 + (i % 40) * 55,
      our_level: Math.min(18, 1 + Math.floor(i / 17)),
    };
  }),
  ...Array.from({ length: GAME_LENGTH_S / 60 + 1 }, (_, i) => {
    const t = i * 60;
    return {
      id: 1000 + i,
      recording_id: 1,
      game_time_s: t,
      video_time_s: t + LOADING_SCREEN_S,
      our_team: "ORDER",
      gold_diff: curve(t),
      kill_diff: null,
      cs_diff: null,
      our_gold: null,
      our_level: null,
    };
  }),
].sort((a, b) => a.video_time_s - b.video_time_s);

/**
 * A capture check with one problem: the encoder fell back to software. The
 * time is fixed, so the card's muted line is the same on every run.
 */
export const CAPTURE_CHECK_FIXTURE: CaptureCheckReport = {
  ran_at_ms: Date.parse("2025-08-20T11:58:00Z"),
  app_version: "2.0.0",
  windows_build: 26100,
  level: "standard",
  bitrate_bps: 8_000_000,
  audio_preset: "game_mic",
  seconds: 10,
  verdict: "1 problem: the encoder fell back to software",
  parts: [
    {
      part: { kind: "video" },
      label: "Video capture",
      state: "ok",
      detail: "298 new frames in 10 s, 640x360",
    },
    {
      part: { kind: "encoder" },
      label: "Encoder",
      state: "problem",
      detail: "H264 Encoder MFT: fell back to software because no hardware encoder was found",
    },
    {
      part: { kind: "audio", source: "game" },
      label: "Game audio",
      state: "ok",
      detail:
        "Activated (PID 4120, this process, for a check); nothing plays during a check, so no signal is expected.",
    },
    {
      part: { kind: "audio", source: "microphone" },
      label: "Microphone",
      state: "quiet",
      detail: "Working, but silent in these seconds; nothing was playing or said (Blue Yeti).",
    },
    {
      part: { kind: "file" },
      label: "Written file",
      state: "ok",
      detail: "Playable: 3 track(s), 5 fragments, 9437184 bytes; deleted",
    },
  ],
};

const MOCKS: Record<string, unknown> = {
  get_capture_check: null,
  capture_check: { outcome: "ran", report: CAPTURE_CHECK_FIXTURE },
  get_recording_markers: FIXTURE_MARKERS,
  get_recording_samples: FIXTURE_SAMPLES,
  get_retention_policy: { max_total_bytes: 53_687_091_200, max_age_days: 30 },
  preview_retention_policy: { deleted: [], freed_bytes: 0 },
  set_retention_policy: { deleted: [], freed_bytes: 0 },
  get_ui_prefs: {},
  get_audio_preset: { preset: "game" } satisfies AudioPreset,
  set_audio_preset: null,
  // A daemon off Windows, which records with the stub: nothing to warn about.
  get_capture_status: {
    active: "stub",
    software_encoding: null,
    unavailable: null,
  } satisfies CaptureStatus,
  list_audio_inputs: [
    { id: "mic-usb", name: "Blue Yeti", is_default: true },
    { id: "mic-webcam", name: "HD Webcam Microphone", is_default: false },
    { id: "mic-line", name: "Line In (Realtek(R) Audio)", is_default: false },
  ] satisfies AudioInputDevice[],
  get_recordings_dir: "/fixtures/recordings",
  rescan_recordings: { orphans_removed: 0, imported: 0 },
  lcu_status: {
    connected: true,
    phase: "None",
    summoner: "FixtureSummoner#OCE",
    profile_icon_id: 29,
    error: null,
  } satisfies LcuStatus,
  game_state_status: {
    state: "ClientRunning",
    last_finalized: null,
    recording_elapsed_s: null,
  } satisfies SupervisorStatus,
  // The interesting one to look at: an offer is the only state with a badge,
  // a button and a changelog. The three duller ones are a one-word edit away.
  //
  // Shaped exactly like what CI writes into `latest.json` — a heading the
  // renderer drops, one bullet per commit, and the trailing compare link —
  // so a browser-only session exercises the real parse rather than a
  // tidied-up version of it.
  get_update_status: {
    kind: "available",
    offer: {
      version: "0.9.0",
      notes: [
        "## What's changed",
        "",
        "- feat(review): draw the objective bounty window on the timeline",
        "- fix(lcu): show the Riot ID as the summoner name",
        "- fix(recorder): stop the worker leaking a handle per game",
        "",
        "**Full changelog**: https://github.com/NinjaGoldfinch/kage-recorder/compare/v0.8.0...v0.9.0",
      ].join("\n"),
      pub_date: null,
    },
    installable: true,
    blockedReason: null,
  } satisfies UpdateStatus,
  check_for_update: null,
};

// --- The review (WS9) -----------------------------------------------------
//
// One game per recording, made the first time a review is opened, the way
// `open_game_for_recording` makes one in the daemon. Two objectives to review
// against, so the checklist has something in it.

const OBJECTIVES: Objective[] = [
  {
    id: 2,
    body: "Track the enemy jungler's first clear",
    category: "lane",
    status: "active",
    created_at: 2,
    retired_at: null,
  },
  {
    id: 1,
    body: "Ward river at 2:45",
    category: "macro",
    status: "active",
    created_at: 1,
    retired_at: null,
  },
];
const GAMES = new Map<number, GameReview>();
let nextId = 100;

function reviewFor(gameId: number): GameReview {
  const game = [...GAMES.values()].find((g) => g.game.id === gameId);
  if (!game) throw new Error(`no game ${gameId}`);
  return game;
}

function reviewMock(
  command: string,
  args: Record<string, unknown> = {},
): { value: unknown } | null {
  switch (command) {
    case "open_game_for_recording": {
      const recordingId = args.recordingId as number;
      const row = FIXTURE_ROWS.find((r) => r.id === recordingId);
      if (!row) throw new Error(`no recording ${recordingId}`);
      if (!GAMES.has(recordingId)) {
        GAMES.set(recordingId, {
          game: {
            id: nextId++,
            recording_id: recordingId,
            started_at: row.started_at,
            ended_at: null,
            block_id: 1,
            champion: row.champion,
            matchup: null,
            result: row.win === null ? null : row.win ? "win" : "loss",
            recording_offset_ms: null,
          },
          review: null,
          death_markers: row.kda_d,
          objectives: OBJECTIVES.filter((o) => o.status === "active").map((o) => ({
            objective_id: o.id,
            body: o.body,
            category: o.category,
            status: o.status,
            ticked: false,
          })),
          takeaways: [],
          notes: [],
        });
      }
      return { value: GAMES.get(recordingId)?.game.id };
    }
    case "get_game_review":
      return { value: structuredClone(reviewFor(args.gameId as number)) };
    case "save_game_review":
      reviewFor(args.gameId as number).review = args.review as ReviewInput;
      return { value: null };
    case "set_objective_ticked": {
      const row = reviewFor(args.gameId as number).objectives.find(
        (o) => o.objective_id === args.objectiveId,
      );
      if (row) row.ticked = Boolean(args.ticked);
      return { value: null };
    }
    case "list_objectives":
      return { value: OBJECTIVES.filter((o) => args.status == null || o.status === args.status) };
    case "create_objective": {
      const created: Objective = {
        id: nextId++,
        body: String(args.body).trim(),
        category: args.category as ObjectiveCategory,
        status: "active",
        created_at: Date.now(),
        retired_at: null,
      };
      OBJECTIVES.unshift(created);
      return { value: created };
    }
    case "set_objective_status": {
      const found = OBJECTIVES.find((o) => o.id === args.objectiveId);
      if (!found) throw new Error(`no objective ${String(args.objectiveId)}`);
      found.status = args.status as ObjectiveStatus;
      found.retired_at = found.status === "retired" ? (found.retired_at ?? Date.now()) : null;
      return { value: { ...found } };
    }
    case "add_takeaway": {
      const owner = args.owner as TakeawayOwner;
      const added: Takeaway = {
        id: nextId++,
        game_id: owner.kind === "game" ? owner.id : null,
        block_id: owner.kind === "block" ? owner.id : null,
        body: String(args.body).trim(),
        objective_id: null,
        promoted_to_id: null,
        created_at: Date.now(),
      };
      if (owner.kind === "game") reviewFor(owner.id).takeaways.push(added);
      return { value: added };
    }
    case "add_note": {
      const body = String(args.body).trim();
      if (body === "") throw new Error("a note cannot be empty");
      const added: Note = {
        id: nextId++,
        game_id: args.gameId as number,
        ts_ms: args.tsMs as number,
        kind: args.kind as NoteKind,
        body,
        created_at: Date.now(),
      };
      reviewFor(added.game_id).notes.push(added);
      return { value: added };
    }
    case "update_note":
      for (const game of GAMES.values()) {
        const found = game.notes.find((n) => n.id === args.noteId);
        if (found) {
          found.kind = args.kind as NoteKind;
          found.body = String(args.body).trim();
          return { value: { ...found } };
        }
      }
      throw new Error(`no note ${String(args.noteId)}`);
    case "delete_note":
      for (const game of GAMES.values()) {
        game.notes = game.notes.filter((n) => n.id !== args.noteId);
      }
      return { value: null };
    case "update_takeaway":
      for (const game of GAMES.values()) {
        const found = game.takeaways.find((t) => t.id === args.takeawayId);
        if (found) {
          found.body = String(args.body).trim();
          return { value: { ...found } };
        }
      }
      throw new Error(`no takeaway ${String(args.takeawayId)}`);
    case "delete_takeaway":
      for (const game of GAMES.values()) {
        game.takeaways = game.takeaways.filter((t) => t.id !== args.takeawayId);
      }
      return { value: null };
    // Parsed rows arrive here; the mock counts them rather than inventing
    // games for them, which is all the Objectives view reports.
    case "import_review_rows": {
      const rows = (args.rows as unknown[]) ?? [];
      return {
        value: {
          rows: rows.length,
          games_created: 0,
          games_matched: rows.length,
          objectives_created: 0,
          takeaways_created: 0,
          blocks_merged: 0,
        },
      };
    }
    case "promote_takeaway": {
      const takeaway = [...GAMES.values()]
        .flatMap((g) => g.takeaways)
        .find((t) => t.id === args.takeawayId);
      if (!takeaway) throw new Error(`no takeaway ${String(args.takeawayId)}`);
      const existing = OBJECTIVES.find((o) => o.id === takeaway.promoted_to_id);
      if (existing) return { value: existing };
      const created: Objective = {
        id: nextId++,
        body: takeaway.body,
        category: args.category as ObjectiveCategory,
        status: "active",
        created_at: Date.now(),
        retired_at: null,
      };
      OBJECTIVES.unshift(created);
      takeaway.promoted_to_id = created.id;
      return { value: created };
    }
  }
  return null;
}

// Writes mutate the fixture array rather than no-op'ing, so pin and delete
// behave the way they will in the real app — a two-step delete that never
// removes anything is not much of a test.
async function mock<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  switch (command) {
    case "list_recordings":
      return FIXTURE_ROWS as T;
    case "get_disk_usage":
      return {
        total_bytes: FIXTURE_ROWS.reduce((a, r) => a + r.size_bytes, 0),
        recording_count: FIXTURE_ROWS.length,
        free_bytes: 214_000_000_000,
      } as T;
    case "set_pinned": {
      const row = FIXTURE_ROWS.find((r) => r.id === args?.recordingId);
      if (row) row.pinned = Boolean(args?.pinned);
      return undefined as T;
    }
    case "delete_recording": {
      const at = FIXTURE_ROWS.findIndex((r) => r.id === args?.recordingId);
      if (at >= 0) FIXTURE_ROWS.splice(at, 1);
      return undefined as T;
    }
    case "set_ui_pref":
    case "open_recordings_folder":
      return undefined as T;
    // Rejects rather than no-ops: outside the webview there is nothing to
    // restart into, and a button that silently "worked" would be the one
    // piece of this flow a browser session could not tell apart from real.
    case "install_update":
      throw new Error("updates are not available in this build");
  }
  const review = reviewMock(command, args);
  if (review) return review.value as T;
  const cloud = cloudMock(command, args);
  if (cloud) return cloud.value as T;
  if (command in MOCKS) return MOCKS[command] as T;
  throw new Error(`No dev fixture for invoke("${command}")`);
}

// ------------------------------------------------------------------- cloud

/**
 * The device account and the upload queue, from fixtures. The account commands,
 * linking with a code among them, the upload ones and the two that read
 * and set the automatic upload policy. State is held here and mutates, so a
 * view sees what the real daemon would.
 *
 * A code waits until it is cancelled: nothing here approves it. The token a
 * pasted link is given is only checked for its shape and is never kept or
 * returned, as in the daemon.
 */
const GB = 1024 ** 3;
const MB = 1024 ** 2;

const CLOUD_PLAN: CloudPlan = {
  id: "free",
  status: "active",
  quota_bytes: 5 * GB,
  max_vod_bytes: 2 * GB,
  retention_days: null,
  max_devices: 2,
};
// The bytes held are the size of the upload in flight (recording 14).
const CLOUD_USAGE: CloudUsage = {
  used_bytes: Math.round(1.2 * GB),
  reserved_bytes: Math.round(1.9 * GB),
  vod_count: 4,
};

export const LINK_WAITING: Extract<LinkState, { kind: "waiting" }> = {
  kind: "waiting",
  userCode: "KAGE-7Q2M",
  address: "https://kagerec.gg/link?code=KAGE-7Q2M",
  shown: "kagerec.gg/link",
  // Ten minutes after the screenshot suite's clock.
  expiresAt: Date.UTC(2025, 7, 20, 12, 10),
  deviceName: "DESKTOP-ADA",
  unreachable: false,
};
let cloudLink: LinkState = { kind: "idle" };

export const CLOUD_LINKED: CloudStatus = {
  linked: true,
  api_base: "https://api.kagerec.gg",
  display_name: "Ada",
  plan: CLOUD_PLAN,
  usage: CLOUD_USAGE,
  error: null,
  uploads_paused: false,
};
export const CLOUD_UNLINKED: CloudStatus = {
  linked: false,
  api_base: "https://api.kagerec.gg",
  display_name: null,
  plan: null,
  usage: null,
  error: null,
  uploads_paused: false,
};
/** The owner plan: the server's very large quota stands in for no limit. */
export const CLOUD_UNLIMITED: CloudStatus = {
  ...CLOUD_LINKED,
  plan: { ...CLOUD_PLAN, id: "owner", quota_bytes: 2 ** 53 },
  usage: { ...CLOUD_USAGE, used_bytes: Math.round(4.7 * GB) },
};
/** Linked, but the server could not be asked: no plan and no usage. */
export const CLOUD_NO_PLAN: CloudStatus = {
  ...CLOUD_LINKED,
  plan: null,
  usage: null,
  error: "the server did not answer",
};

let cloudAccount: CloudStatus = { ...CLOUD_LINKED };
let cloudPolicy: CloudPolicy = {
  trigger: "off",
  min_duration_s: 300,
  include_custom: false,
  max_upload_kbps: null,
  metered: "pause",
  audio: "mix",
};

function upload(
  recordingId: number,
  state: UploadState,
  over: Partial<UploadEntry> = {},
): UploadEntry {
  return {
    recordingId,
    state,
    reason: "manual",
    queuedAt: 1_764_870_000_000 + recordingId,
    sourceBytes: 800 * MB,
    bytesSent: 0,
    attempts: 0,
    nextAttemptAt: null,
    lastError: null,
    waiting: null,
    visibility: null,
    vodUrl: null,
    ...over,
  };
}

// A fixed time of day, so the sentence it is in reads the same wherever the
// fixtures are drawn.
const RETRY_AT = Date.parse("2025-08-20T12:14:00Z");

/**
 * A catalogue of row kinds, keyed to the newest library rows, and not a queue
 * the daemon would hold at once: with one upload in flight every other row
 * that could go waits `behind`, and a game pauses the one in flight. Rows 1, 2,
 * 3 and 8 have no upload, so they show the Upload button.
 */
const UPLOADS: UploadEntry[] = [
  upload(14, "uploading", { bytesSent: 893 * MB, sourceBytes: Math.round(1.9 * GB) }),
  upload(13, "queued", { waiting: { kind: "behind", recordingId: 14 } }),
  upload(12, "paused", { waiting: { kind: "game" } }),
  upload(11, "uploading", {
    bytesSent: 200 * MB,
    attempts: 3,
    nextAttemptAt: RETRY_AT,
    lastError: "the request timed out",
    waiting: { kind: "backoff", until: RETRY_AT },
  }),
  upload(10, "over_quota", {
    sourceBytes: Math.round(3.4 * GB),
    lastError: "QUOTA_EXCEEDED: this recording is larger than the plan allows",
  }),
  upload(9, "over_quota", {
    sourceBytes: 240 * MB,
    lastError: "QUOTA_EXCEEDED: not enough storage left",
  }),
  upload(7, "done", {
    bytesSent: 800 * MB,
    visibility: "unlisted",
    vodUrl: "https://kagerec.gg/vod/01JE4W3M7Y8QK2V9T1B6N0R5XH",
  }),
  // No sync has read its visibility yet.
  upload(6, "done", {
    bytesSent: 800 * MB,
    vodUrl: "https://kagerec.gg/vod/01JE4W3M7Y8QK2V9T1B6N0R5XJ",
  }),
  upload(5, "queued", { waiting: { kind: "notSettled" } }),
  upload(4, "failed", {
    attempts: 10,
    lastError: "gave up after 10 failed attempts: the store answered 503",
  }),
];

// Queued in the order they are listed above, so the row in flight is the oldest.
UPLOADS.forEach((u, i) => {
  u.queuedAt = 1_764_870_000_000 + i * 60_000;
});

function uploadAt(recordingId: unknown): number {
  return UPLOADS.findIndex((u) => u.recordingId === recordingId);
}

// What each row waited for before a pause, so a resume puts it back.
const beforePause = new Map<number, UploadEntry["waiting"]>();

function pauseAll(paused: boolean) {
  cloudAccount = { ...cloudAccount, uploads_paused: paused };
  for (const u of UPLOADS) {
    const live =
      u.state === "queued" ||
      u.state === "preparing" ||
      u.state === "uploading" ||
      u.state === "paused" ||
      u.state === "completing";
    if (!live) continue;
    if (paused) {
      if (u.waiting?.kind !== "pausedByUser") {
        beforePause.set(u.recordingId, u.waiting);
        u.waiting = { kind: "pausedByUser" };
      }
    } else if (u.waiting?.kind === "pausedByUser") {
      u.waiting = beforePause.get(u.recordingId) ?? null;
      beforePause.delete(u.recordingId);
    }
  }
}

function cloudMock(
  command: string,
  args?: Record<string, unknown>,
): { value: unknown } | undefined {
  switch (command) {
    case "cloud_status":
      return { value: { ...cloudAccount } };
    case "cloud_get_policy":
      return { value: { ...cloudPolicy } };
    case "cloud_set_policy": {
      const next = args?.policy as CloudPolicy;
      if (!Number.isInteger(next.min_duration_s) || next.min_duration_s < 0) {
        throw new Error("the shortest game must be a whole number of seconds");
      }
      if (next.min_duration_s > 3600) {
        throw new Error("the shortest game can be at most 60 minutes");
      }
      const cap = next.max_upload_kbps;
      if (cap !== null && (!Number.isInteger(cap) || cap < 1000 || cap > 1_000_000)) {
        throw new Error("the upload limit must be between 1 and 1000 Mbit/s");
      }
      if (!["mix", "game", "all"].includes(next.audio)) {
        throw new Error("the audio choice must be mix, game or all");
      }
      cloudPolicy = { ...next };
      return { value: { ...cloudPolicy } };
    }
    case "cloud_link_with_token": {
      if (cloudAccount.linked) throw new Error("this PC is already linked; unlink it first");
      const token = String(args?.token ?? "").trim();
      if (!token.startsWith("kgd_")) throw new Error("that is not a device token");
      cloudAccount = { ...CLOUD_LINKED, uploads_paused: cloudAccount.uploads_paused };
      return { value: { ...cloudAccount } };
    }
    case "cloud_link_start":
      if (cloudAccount.linked) throw new Error("this PC is already linked; unlink it first");
      cloudLink = { ...LINK_WAITING };
      return { value: { ...cloudLink } };
    case "cloud_link_cancel":
      cloudLink = { kind: "idle" };
      return { value: { ...cloudLink } };
    case "cloud_link_status":
      return { value: { ...cloudLink } };
    case "open_link_page":
      return { value: null };
    case "cloud_unlink":
      cloudAccount = { ...CLOUD_UNLINKED, uploads_paused: cloudAccount.uploads_paused };
      return { value: { ...cloudAccount } };
    case "upload_list":
      return { value: UPLOADS.map((u) => ({ ...u })) };
    case "upload_enqueue": {
      const at = uploadAt(args?.recordingId);
      if (at >= 0) {
        const u = UPLOADS[at];
        if (u.state === "failed" || u.state === "over_quota" || u.state === "cancelled") {
          UPLOADS[at] = upload(u.recordingId, "queued");
          return { value: "requeued" satisfies Enqueued };
        }
        return { value: "alreadyQueued" satisfies Enqueued };
      }
      UPLOADS.push(upload(Number(args?.recordingId), "queued"));
      return { value: "new" satisfies Enqueued };
    }
    case "upload_cancel": {
      const at = uploadAt(args?.recordingId);
      if (at < 0) throw new Error("there is no upload for this recording");
      if (UPLOADS[at].state !== "done" && UPLOADS[at].state !== "cancelled") {
        UPLOADS[at] = { ...UPLOADS[at], state: "cancelled", waiting: null };
      }
      return { value: null };
    }
    case "upload_retry": {
      const at = uploadAt(args?.recordingId);
      if (at < 0) return { value: false };
      const u = UPLOADS[at];
      if (u.state === "failed" || u.state === "over_quota") {
        UPLOADS[at] = { ...u, state: "queued", attempts: 0, lastError: null, nextAttemptAt: null };
        return { value: true };
      }
      // A live row waiting to retry or on a read-only account goes now.
      if (u.waiting?.kind === "backoff" || u.waiting?.kind === "readOnly") {
        UPLOADS[at] = { ...u, nextAttemptAt: null, waiting: null };
        return { value: true };
      }
      return { value: false };
    }
    case "upload_pause_all":
      pauseAll(true);
      return { value: null };
    case "upload_resume_all":
      pauseAll(false);
      return { value: null };
    case "cloud_delete_vod": {
      const at = uploadAt(args?.recordingId);
      if (at < 0) throw new Error("there is no upload for this recording");
      if (UPLOADS[at].state !== "done") {
        throw new Error("the upload has not finished; cancel it instead");
      }
      // The real command writes no row and the next sync drops it; the mock
      // plays that sync at once.
      UPLOADS.splice(at, 1);
      return { value: null };
    }
  }
  return undefined;
}

/**
 * The mock as a `Transport`.
 *
 * Writes mutate the fixture arrays, so pinning and deleting persist for the
 * life of the session exactly as they will against a real daemon.
 */
export const mockTransport: Transport = {
  invoke: (command, args) => mock(command, args),
};
