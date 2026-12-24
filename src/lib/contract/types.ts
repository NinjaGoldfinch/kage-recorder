// GENERATED FILE. Do not edit by hand.
//
// Regenerate with:  cargo run --features contract-gen --bin gen-contract   (from src-tauri/)
// CI runs the same binary with --check and fails if this file is stale.
//
// The declaration lives in Rust:
//   commands  src-tauri/src/core/dispatch.rs   (dispatch_table!)
//   events    src-tauri/src/contract/events.rs (contract_events!)
//   types     src-tauri/src/contract/types.rs  (the boundary list)

export type BackfillReport = { 
/**
 * Rows that were missing metadata when the pass started.
 */
scanned: number, 
/**
 * Games the client offered.
 */
games_considered: number, 
/**
 * Rows resolved to exactly one game: by the `game_id` the row already
 * carried where it had one, and by the clock otherwise.
 */
matched: number, 
/**
 * Rows actually written. Lower than `matched` when a row was deleted
 * mid-pass, or when the matched game said nothing worth writing.
 */
patched: number, 
/**
 * Rows where more than one game overlapped, so nothing was written.
 */
ambiguous: number, 
/**
 * Rows no game overlapped.
 */
unmatched: number, 
/**
 * Rows that regained a gold curve. Separate from `patched` because the
 * two fail independently: the timeline is a different endpoint, and a
 * game old enough to have fallen out of match history can still yield
 * metadata while having no timeline left to fetch.
 */
gold_filled: number, 
/**
 * Rows that gained a scoreboard they did not have — every recording
 * made before the live capture existed.
 */
scoreboards: number, };

export type CaptureCheckOutcome = { "outcome": "ran", report: CaptureCheckReport, } | { "outcome": "refused", reason: string, };

export type CaptureCheckReport = { 
/**
 * When it ran, in milliseconds since the epoch.
 */
ran_at_ms: number, 
/**
 * The app's version, so a report in a bug report names its build.
 */
app_version: string, windows_build: number | null, 
/**
 * The video level the check used: `smaller`, `standard` or `sharper`.
 */
level: string, bitrate_bps: number, 
/**
 * The audio preset's name, as stored.
 */
audio_preset: string, 
/**
 * How long it was meant to record.
 */
seconds: number, 
/**
 * One line: `No problems` or `1 problem: the encoder fell back to software`.
 */
verdict: string, parts: Array<CheckPart>, };

export type CheckPart = { part: PartKind, 
/**
 * The line's name: `Video capture`, `Encoder`, `Game audio`, `Written file`.
 */
label: string, state: PartState, detail: string, };

export type PartKind = { "kind": "video" } | { "kind": "encoder" } | { "kind": "audio", source: string, } | { "kind": "file" };

export type PartState = "ok" | "quiet" | "absent" | "not_reached" | "problem";

export type CloudPlan = { id: string, status: string, quota_bytes: number, max_vod_bytes: number, retention_days: number | null, max_devices: number, };

export type CloudStatus = { 
/**
 * Whether a token is stored. Nothing else decides this.
 */
linked: boolean, 
/**
 * The server address in force.
 */
api_base: string, display_name: string | null, plan: CloudPlan | null, usage: CloudUsage | null, 
/**
 * Why the server could not be asked, when it could not. The account is
 * still linked then.
 */
error: string | null, 
/**
 * Whether the user paused uploads (Pause all), from `cloud.paused`; kept
 * until Resume all, also across a restart. Reported whether or not linked.
 */
uploads_paused: boolean, };

export type CloudUsage = { used_bytes: number, reserved_bytes: number, vod_count: number, };

export type LinkState = { "kind": "idle" } | { "kind": "asking" } | { "kind": "waiting", userCode: string, 
/**
 * What is opened in the browser. `None` when the server's address
 * failed the rule; it is then neither opened nor shown.
 */
address: string | null, 
/**
 * The same address as written on screen: host and path only.
 */
shown: string | null, 
/**
 * Unix milliseconds.
 */
expiresAt: number, deviceName: string, 
/**
 * The last poll got no usable answer.
 */
unreachable: boolean, } | { "kind": "finishing" } | { "kind": "linked" } | { "kind": "expired", early: boolean, } | { "kind": "tooManyDevices" } | { "kind": "clientTooOld" } | { "kind": "notAvailable" } | { "kind": "unreachable" } | { "kind": "leftOnAccount" } | { "kind": "failed", message: string, };

export type CloudPolicy = { trigger: UploadTrigger, 
/**
 * Recordings shorter than this are not uploaded automatically. 0 turns
 * the filter off.
 */
min_duration_s: number, 
/**
 * Whether custom games may be uploaded automatically.
 */
include_custom: boolean, 
/**
 * The most an upload sends, in kilobits a second; none sends as fast as
 * the connection allows. It applies to every upload, manual included.
 */
max_upload_kbps: number | null, 
/**
 * What to do on a metered connection.
 */
metered: MeteredChoice, 
/**
 * Which audio tracks an upload carries.
 */
audio: AudioChoice, };

export type MeteredChoice = "pause" | "upload";

export type AudioChoice = "mix" | "game" | "all";

export type UploadTrigger = "off" | "pinned" | "ranked" | "everything";

export type UploadEntry = { recordingId: number, state: UploadState, reason: UploadReason, queuedAt: number, sourceBytes: number, 
/**
 * Finished parts only.
 */
bytesSent: number, attempts: number, nextAttemptAt: number | null, 
/**
 * The server's text, shortened; shown as text and never as HTML.
 */
lastError: string | null, waiting: UploadWait | null, 
/**
 * As of the last sync; `None` before one has read it, and on a row that
 * is not done.
 */
visibility: VodVisibility | null, 
/**
 * The VOD's address on the site, for a done row whose stored link names a
 * server that has one. See `cloud::address`.
 */
vodUrl: string | null, };

export type UploadWait = { "kind": "clientTooOld" } | { "kind": "unlinked" } | { "kind": "pausedByUser" } | { "kind": "metered" } | { "kind": "game" } | { "kind": "notSettled" } | { "kind": "noDiskSpace" } | { "kind": "backoff", until: number, } | { "kind": "behind", recordingId: number, } | { "kind": "readOnly" } | { "kind": "addressChanged" };

export type Event = { "type": "stateChanged", state: GameState, 
/**
 * Epoch milliseconds at which this state was entered, so a client can
 * render "recording for 4:12" without timing it itself and without
 * drifting when the window was asleep.
 */
sinceMs: number, } | { "type": "lcuPhase", phase: GameflowPhase | null, clientPresent: boolean, } | { "type": "recordingStarted", 
/**
 * `None` until finalize: the library row is written when the recording
 * ends, so nothing has an id while it is still being captured. A
 * client correlates on `file_stem` until `RecordingStopped` names the
 * row.
 */
recordingId: number | null, 
/**
 * **The stem, not the path.** `Recorder::start` returns `Ok(())`; the
 * file it actually wrote — extension and all, which depends on the
 * backend — is only known when `stop` hands back a `RecordingOutput`.
 * The stem is what capture was asked for, it is unique per recording
 * (it carries `started_at_millis`), and it is a substring of the path
 * the library row ends up with. Publishing a guessed path instead
 * would be a value that is sometimes wrong.
 */
fileStem: string, startedAtMs: number, } | { "type": "recordingStopped", recordingId: number | null, outcome: StopOutcome, } | { "type": "markerAdded", recordingId: number | null, marker: SessionMarker, } | { "type": "sampleBatch", recordingId: number | null, samples: Array<SessionSample>, } | { "type": "captureProblems", recordingId: number | null, 
/**
 * The Windows build it happened on, for the report the strip asks
 * for. `None` off Windows, or if it could not be read.
 */
windowsBuild: number | null, problems: Array<CaptureProblem>, } | { "type": "recordingSettled", recordingId: number, } | { "type": "matchSummaryPatched", recordingId: number, } | { "type": "libraryChanged", reason: LibraryChangeReason, } | { "type": "retentionRan", deleted: Array<number>, freedBytes: number, } | { "type": "updateStatus", status: UpdateStatus, } | { "type": "cloudAccountChanged", status: CloudStatus, } | { "type": "cloudLinkChanged", link: LinkState, } | { "type": "uploadStateChanged", recordingId: number, state: UploadState | null, bytesSent: number, sourceBytes: number, } | { "type": "uploadProgress", recordingId: number, bytesSent: number, sourceBytes: number, bytesPerSecond: number | null, secondsRemaining: number | null, } | { "type": "daemonShuttingDown", reason: ShutdownReason, } | { "type": "lagged", dropped: number, } | { "type": "showUi", 
/**
 * The view to land on, in `router.ts`'s vocabulary, or `None` for
 * wherever the window was. `Some("settings")` is the Settings item.
 */
view: string | null, };

export type LibraryChangeReason = "finalized" | "edited" | "reconciled" | "retention";

export type ShutdownReason = "quit" | "update" | "error";

export type StopOutcome = { "kind": "clean" } | { "kind": "crashed" } | { "kind": "refused", reason: string, };

export type Topic = "recording" | "lcu" | "library" | "update" | "cloud" | "daemon";

export type CurrentRecording = { 
/**
 * The file stem capture is writing to. A stem rather than a path because
 * `Recorder::start` returns `Ok(())` and the extension is not settled
 * until `stop` hands back a `RecordingOutput`.
 */
fileStem: string, 
/**
 * When capture actually started, in epoch milliseconds.
 */
startedAtMillis: number, 
/**
 * Seconds of capture so far. Read from the session rather than timed by
 * the client, so a window opened part-way through a game does not report
 * a counter that started when it happened to look.
 */
elapsedS: number, 
/**
 * Markers collected so far this game.
 */
markerCount: number, 
/**
 * Advantage samples collected so far this game.
 */
sampleCount: number, 
/**
 * The game-time to video-time offset in force, or `None` while the game
 * clock has not been seen to advance.
 *
 * `None` is not zero. "Not yet known" and "aligned" are different states,
 * and reading one as the other is how a marker lands in the wrong place
 * ([docs/recording-pipeline.md](../../../docs/recording-pipeline.md)).
 */
alignmentOffsetS: number | null, };

export type Snapshot = { 
/**
 * The position in the event stream this snapshot was taken at. See the
 * module header: events at or below it are already included here.
 */
seq: number, 
/**
 * What the state machine is doing.
 *
 * Deliberately the bare `GameState` and not `SupervisorStatus`. That type
 * also carries `last_finalized`, which is a whole `FinalizedRecording`
 * including every marker of the last game. A snapshot is sent on every
 * connect and reconnect, so a field that grows with the length of a game
 * is the wrong shape for it, and the library already answers "what did the
 * last game produce" through `list_recordings` and
 * `get_recording_markers`. What is live rather than stored is in
 * `current_recording` below.
 */
state: GameState, 
/**
 * Whether the League client is there, and what it says it is doing.
 */
lcu: LcuStatus, 
/**
 * The recording in flight, when there is one. `None` is the resting
 * state and is not an error.
 */
currentRecording: CurrentRecording | null, 
/**
 * The last thing the background update check found.
 */
update: UpdateStatus, 
/**
 * The `settings_kv` rows the frontend treats as its preference cache.
 *
 * A map rather than a struct because the table is deliberately
 * schemaless: a missing key means "use the frontend default", which is
 * what lets a new preference ship without a migration
 * ([DEVELOPMENT.md §5.1](../../../DEVELOPMENT.md)).
 */
prefs: { [key in string]: string }, };

export type AutostartStatus = { 
/**
 * The platform's answer, re-read after any change — never what was
 * asked for.
 */
enabled: boolean, 
/**
 * False when this build has no autostart control at all, which is the
 * signal to show the row disabled rather than a checkbox that lies.
 */
supported: boolean, };

export type DiskUsage = { total_bytes: number, recording_count: number, free_bytes: number, };

export type LcuStatus = { connected: boolean, phase: string | null, summoner: string | null, 
/**
 * The account's profile icon, as an id for `resolve_icons` rather than
 * a path: resolving it can mean a CDN round trip, and this is polled.
 */
profile_icon_id: number | null, error: string | null, };

export type QuitOutcome = { "outcome": "shuttingDown" } | { "outcome": "recordingInFlight" };

export type MarkerRow = { id: number, recording_id: number, game_time_s: number, video_time_s: number, kind: string, payload_json: string, };

export type RecordingRow = { id: number, path: string, started_at: number, duration_s: number | null, game_id: number | null, queue: number | null, champion: string | null, role: string | null, win: boolean | null, kda_k: number | null, kda_d: number | null, kda_a: number | null, patch: string | null, pinned: boolean, size_bytes: number, 
/**
 * JSON `recorder::audio::AudioLayout`. `None` = unknown, which is the
 * right answer for a file we did not record.
 */
audio_tracks_json: string | null, 
/**
 * Live Client Data's `gameMode`. The library card falls back to this
 * for its Queue label when `queue` is NULL — see migration 6.
 */
game_mode: string | null, 
/**
 * JSON `state_machine::supervisor::RecordingDiagnostics`. `None` for anything
 * recorded before migration 7 and anything `reconcile` imported.
 */
diagnostics_json: string | null, 
/**
 * JSON `live_client::Scoreboard`. `None` for a game whose poller
 * never saw a player list, and for anything `reconcile` imported.
 */
scoreboard_json: string | null, 
/**
 * Our own creep score. Also inside `scoreboard_json`; here as well
 * because the row sorts on it.
 */
cs: number | null, 
/**
 * The ladder this game was played at (#149). `None` on everything that
 * is not a ranked game, everything recorded before migration 10, and
 * any patch that landed too late to be sure the rank still described
 * this game — see `match_summary::RANK_FRESHNESS`.
 */
tier: string | null, 
/**
 * `None` at Master and above, where divisions do not exist.
 */
division: string | null, 
/**
 * LP once the game settled.
 */
lp_after: number | null, 
/**
 * LP when the game started. The other end of the measurement.
 */
lp_before: number | null, 
/**
 * What the game moved, measured across those two readings (#164).
 * `None` wherever a number would have been wrong rather than merely
 * unknown — see `lcu::ranked::lp_delta`.
 */
lp_delta: number | null, 
/**
 * The match document's `platformId`, as the client spells it. `None`
 * until match history answers, and always `None` for a custom game.
 */
platform: string | null, 
/**
 * Whether the daemon still owes this recording's file a remux or a trim,
 * each of which renames a new file onto `path`. Derived from
 * `remux_state` and `trim_state` by `settle::file_may_change`.
 *
 * **The window must not open the file while this is true**: the asset
 * protocol opens the path again for every range request, so a player
 * holding the old file's length and `moov` reads the new one's bytes.
 */
file_pending: boolean, };

export type RetentionPolicy = { max_total_bytes: number | null, max_age_days: number | null, };

export type SampleRow = { id: number, recording_id: number, game_time_s: number, video_time_s: number, our_team: string | null, gold_diff: number | null, kill_diff: number | null, cs_diff: number | null, our_gold: number | null, our_level: number | null, };

export type Enqueued = "new" | "requeued" | "alreadyQueued";

export type UploadReason = "auto" | "manual";

export type UploadState = "queued" | "preparing" | "uploading" | "paused" | "completing" | "done" | "failed" | "over_quota" | "cancelled";

export type VodVisibility = "private" | "unlisted" | "shared" | "public" | "unknown";

export type ReconcileReport = { orphans_removed: number, imported: number, };

export type GameObjective = { objective_id: number, body: string, category: ObjectiveCategory, status: ObjectiveStatus, ticked: boolean, };

export type GameResult = "win" | "loss";

export type GameReview = { game: GameSummary, 
/**
 * `None` until the first save.
 */
review: ReviewInput | null, 
/**
 * Death markers on the recording: the value `deaths` shows when unset.
 * `None` where there is nothing to count, which is not the same as zero:
 * no recording, or a recording the poller never saw.
 */
death_markers: number | null, objectives: Array<GameObjective>, takeaways: Array<Takeaway>, 
/**
 * Timed notes, in game-time order.
 */
notes: Array<Note>, };

export type GameSummary = { id: number, recording_id: number | null, started_at: number, ended_at: number | null, block_id: number | null, champion: string | null, 
/**
 * The lane opponent's champion, or `None` where no board says who.
 */
matchup: string | null, result: GameResult | null, 
/**
 * The game clock when the recording started, in milliseconds: negative
 * when capture began on the loading screen, before the clock started.
 * `None` for a game with no recording, or one nothing ever clocked. See
 * `recording_offset_ms`.
 */
recording_offset_ms: number | null, };

export type LaneRating = "win" | "neutral" | "loss";

export type MentalRating = "good" | "neutral" | "bad";

export type Note = { id: number, game_id: number, ts_ms: number, kind: NoteKind, body: string, created_at: number, };

export type NoteKind = "note" | "mistake" | "good" | "question" | "takeaway";

export type Objective = { id: number, body: string, category: ObjectiveCategory, status: ObjectiveStatus, created_at: number, retired_at: number | null, };

export type ObjectiveCategory = "macro" | "lane" | "mental" | "mechanics" | "other";

export type ObjectiveStatus = "active" | "paused" | "retired";

export type ReviewInput = { game_rating: GameResult | null, lane_rating: LaneRating | null, mental_rating: MentalRating | null, first_clear_ms: number | null, smites_at_clear: number | null, 
/**
 * `None` means "use the death markers", not zero.
 */
deaths: number | null, free_notes: string, };

export type Takeaway = { id: number, game_id: number | null, block_id: number | null, body: string, objective_id: number | null, promoted_to_id: number | null, created_at: number, };

export type TakeawayOwner = { "kind": "game", "id": number } | { "kind": "block", "id": number };

export type ImportReport = { rows: number, games_created: number, games_matched: number, objectives_created: number, takeaways_created: number, blocks_merged: number, };

export type ImportRow = { 
/**
 * The CSV line the row came from, for the report.
 */
line: number, 
/**
 * Unix millis, from the `date` and `time` columns in local time.
 */
started_at: number, 
/**
 * The `block` column, as written. Rows sharing it share a block.
 */
block: string | null, champion: string | null, matchup: string | null, game: GameResult | null, lane: LaneRating | null, mental: MentalRating | null, clear_ms: number | null, smites: number | null, deaths: number | null, objectives: Array<string>, takeaways: Array<string>, block_takeaways: Array<string>, };

export type IconRequest = { champions: Array<string>, items: Array<number>, spells: Array<string>, 
/**
 * The same spells as ids, for a scoreboard rebuilt from match
 * history — it reports ids where the live client reports names.
 */
spellIds: Array<number>, runes: Array<number>, 
/**
 * Roles, as the five words DEVELOPMENT.md §3.1 names. The one kind
 * here that is not Data Dragon's: see `crate::cdragon`.
 */
positions: Array<string>, 
/**
 * The signed-in account's icon, from `LcuStatus::profile_icon_id`.
 */
profileIcons: Array<number>, };

export type IconSet = { champions: { [key in string]: string }, items: { [key in string]: string }, spells: { [key in string]: string }, spell_ids: { [key in string]: string }, runes: { [key in string]: string }, positions: { [key in string]: string }, profile_icons: { [key in string]: string }, };

export type GameflowPhase = "None" | "Lobby" | "Matchmaking" | "CheckedIntoTournament" | "ReadyCheck" | "ChampSelect" | "GameStart" | "FailedToLaunch" | "InProgress" | "Reconnect" | "WaitingForStats" | "PreEndOfGame" | "EndOfGame" | "TerminatedInError" | { "Unknown": string };

export type Marker = { kind: MarkerKind, game_time_s: number, 
/**
 * Structured detail specific to the marker kind (killer/victim/dragon
 * type/etc.) — matches the `payload_json` column planned in
 * DEVELOPMENT.md §4, so this serializes straight into the DB.
 *
 * `unknown` rather than `any` on the TypeScript side, and deliberately:
 * this really is an untyped blob today, and `unknown` forces a consumer
 * to narrow it before use where `any` would let a typo through silently.
 *
 * The shape it *should* have is a discriminated union keyed on `kind` —
 * `Kill { killer, victim }`, `Dragon { kind }`, and so on. That is a real
 * change to this type rather than an annotation, so it is not WS2.2's.
 */
payload: unknown, };

export type MarkerKind = "kill" | "death" | "assist" | "dragon" | "baron" | "herald" | "voidgrubs" | "turret" | "inhibitor" | "ace" | "multikill" | "first_blood";

export type Scoreboard = { 
/**
 * Both teams, in the order the response listed them.
 */
players: Array<ScoreboardPlayer>, 
/**
 * `"ORDER"` or `"CHAOS"`, or absent when we could not be matched —
 * in which case the row cannot say which half is ours and shows
 * neither.
 */
our_team: string | null, 
/**
 * Our page. Every player's is on `ScoreboardPlayer::runes` now, and
 * this is still written because it is the only page every board
 * already on disk carries: a reader takes ours from the player first
 * and falls back to this.
 */
our_runes: ScoreboardRunes | null, };

export type ScoreboardPlayer = { champion: string, 
/**
 * `"ORDER"` or `"CHAOS"`.
 */
team: string, 
/**
 * True for the row's owner, so the frontend does not have to match
 * names a second time — that question has one answer here (`find_us`)
 * and it should not grow a second one in TypeScript.
 */
is_us?: boolean, level: number, kills: number, deaths: number, assists: number, cs: number, 
/**
 * Gold earned over the game, not the gold in hand.
 *
 * **Match history only.** The Live Client reports no other player's gold,
 * so a board captured live has none and the board the LCU rebuilds does.
 */
gold?: number | null, 
/**
 * Damage dealt to champions. Match history only, as `gold` is.
 */
damage?: number | null, 
/**
 * `Top` / `Jungle` / `Middle` / `Bottom` / `Support`, in the same words
 * the `role` column uses.
 *
 * Carried for every player, not just ours, because it is the only thing
 * that can say which of the five opponents was *the* opponent — the row
 * draws a matchup, and a lane opponent picked by list order would be a
 * guess dressed as a fact. `None` where the game said nothing, which is
 * every recording made before this field existed and any mode with no
 * positions to assign.
 */
position?: string | null, 
/**
 * Item ids in slot order, trinket included. Empty slots are dropped
 * rather than zero-filled: a zero is an item id that does not exist,
 * and the row draws as many boxes as it wants regardless.
 */
items: Array<number>, 
/**
 * Spell display names — `["Flash", "Smite"]`. Names rather than the
 * keys Data Dragon files art under, because the name is the half that
 * survives a response shape changing; mapping one to the other is the
 * art layer's job, as it already is for champions.
 */
spells: Array<string>, 
/**
 * The same two spells as ids, which is all match history gives.
 *
 * A scoreboard captured live has names and no ids; one rebuilt from
 * match history has ids and no names. Both are enough to find the
 * art, so both are stored rather than one being converted into the
 * other — converting would need the CDN, in a path that otherwise
 * only talks to the League client.
 */
spell_ids?: Array<number>, 
/**
 * Slot 6, the trinket, named on its own so the row can put it in the
 * same box on every row (#346). `items` is flattened, so without this
 * the trinket is only "probably the last id", and an empty slot 5 makes
 * it indistinguishable from an item.
 *
 * **Also still inside `items`**, so a build that predates this field
 * reads a newer board exactly as before. `None` when the slot was empty,
 * and on every board written before it existed.
 */
trinket?: number | null, 
/**
 * Match history's `roleBoundItem`: the role quest's slot. Boots for a
 * bot laner; for every other role a quest-reward token that costs
 * nothing and is not on the map, which the row does not draw.
 *
 * **Match history only.** The Live Client reports slots 0-6 and nothing
 * for this one, so a board captured live never has it and a board the
 * LCU rebuilt is the one that does.
 */
role_item?: number | null, 
/**
 * This player's keystone and trees. Every player now, not just us:
 * both sources carry all ten. `Scoreboard::our_runes` stays beside it,
 * because every board already on disk has that and nothing here.
 */
runes?: ScoreboardRunes | null, };

export type ScoreboardRunes = { keystone_id: number, keystone: string, primary_tree_id: number, secondary_tree_id: number, };

export type TeamDiff = { 
/**
 * "ORDER" or "CHAOS" — which side we were on. Persisted alongside the
 * diffs so the sign convention stays auditable after the fact.
 */
our_team: string, 
/**
 * **Estimated.** The Live Client Data API exposes no per-player gold
 * at all — `activePlayer.currentGold` is our own *unspent* gold and is
 * the only gold field in the entire response. This approximates each
 * team's earned gold as the summed price of the items its players are
 * currently holding, plus our unspent gold on our side only. It drifts
 * from true gold via sold items, consumed consumables, component-vs-
 * completed-item pricing, and the enemy's unknowable unspent gold, so
 * it must never be presented to the user as an exact figure.
 * Exact, from `allPlayers[].scores`.
 */
kill_diff: number, 
/**
 * Exact, from `allPlayers[].scores`.
 */
cs_diff: number, };

export type CaptureProblem = { "kind": "sourceFailed", source: string, reason: string, explained?: Explained, } | { "kind": "sourceEnded", source: string, reason: string, explained?: Explained, } | { "kind": "sourceSubstituted", source: string, reason: string, explained?: Explained, } | { "kind": "endedEarly", reason: string, explained?: Explained, } | { "kind": "waitingForWindow", reason: string, } | { "kind": "notStarted", reason: string, } | { "kind": "notSaved", reason: string, };

export type CaptureStatus = { 
/**
 * What the live backend says it is (`Recorder::backend_name`), e.g.
 * `own (ready: …)` or `unavailable (…)`.
 */
active: string, 
/**
 * Why the live backend is encoding video in software, or `null` when it
 * is not (`Recorder::software_encoding`): recording then costs
 * noticeably more CPU, and Settings shows a notice with this reason
 * while it is set (DEVELOPMENT.md §2.4). The same reason `active` gives
 * after "because", so the two lines cannot disagree (#296).
 */
software_encoding: string | null, 
/**
 * Why nothing will be recorded here, or `null` when capture can run
 * (`Recorder::unavailable`): a Windows below the backend's floor. A
 * reason rather than a flag, because a bare "unavailable" gives nobody
 * anything to act on.
 */
unavailable: string | null, };

export type Explained = { 
/**
 * What happened, as a phrase: `the microphone was disconnected`.
 */
text: string, 
/**
 * What to do about it, as a sentence, when there is something to do.
 */
fix: string | null, 
/**
 * Whether it is worth a bug report. `false` for what the user or their
 * machine did (a device unplugged, a privacy setting), which no report
 * can fix; `true` for what should not happen, which only a report can.
 */
report: boolean, };

export type AudioInputDevice = { 
/**
 * The endpoint id the capture backend wants, verbatim.
 */
id: string, name: string, is_default: boolean, };

export type AudioLayout = { sources: Array<AudioSourceKind>, tracks: Array<AudioTrackSpec>, };

export type AudioPreset = { "preset": "game" } | { "preset": "game_mic", mic_device_id?: string | null, 
/**
 * The microphone's friendly name, written by the daemon when it
 * stores the preset; whatever the window sends is ignored.
 */
mic_name?: string | null, 
/**
 * The microphone's container id, written the same way.
 */
mic_container_id?: string | null, } | { "preset": "game_mic_discord", mic_device_id?: string | null, mic_name?: string | null, mic_container_id?: string | null, } | { "preset": "desktop" } | { "preset": "custom", sources: Array<AudioSourceKind>, tracks: Array<AudioTrackSpec>, } | { "preset": "unknown" };

export type AudioSourceKind = { "kind": "game" } | { "kind": "desktop" } | { "kind": "microphone", device_id?: string | null, 
/**
 * The friendly name the device had when it was chosen, for finding it
 * again when its endpoint id has changed.
 */
name?: string | null, 
/**
 * The physical device's container id when it was chosen.
 */
container_id?: string | null, } | { "kind": "application", exe: string, };

export type AudioTrackSpec = { label: string, sources: Array<number>, };

export type EnforcementReport = { deleted: Array<number>, freed_bytes: number, };

export type GameState = "Idle" | "ClientRunning" | "WaitingForGame" | "Recording" | "Finalizing";

export type FinalizedRecording = { recording_id: number | null, path: string, markers: Array<SessionMarker>, };

export type RecordingDiagnostics = { 
/**
 * What the gameflow session said, and `game_id: None` is itself the
 * answer to "why is queue NULL".
 */
game_id: number | null, queue_id: number | null, is_custom: boolean, 
/**
 * Successful Live Client Data polls. Not the same as `samples`, which
 * only grow when the game clock advances — a gap between the two is a
 * loading screen, a pause, or a stalled clock.
 */
polls: number, first_game_time_s: number | null, last_game_time_s: number | null, 
/**
 * Whether we were ever found in `allPlayers`. `false` is the whole
 * explanation for a NULL champion, a NULL KDA and an empty advantage
 * curve, and it is otherwise invisible — see `find_us`.
 */
ever_matched: boolean, 
/**
 * The game-time-to-video-time offset in force at the end, or `None`
 * if the clock was never seen to advance. A marker that seeks to the
 * wrong moment is this number being wrong.
 */
alignment_offset_s: number | null, 
/**
 * Which capture backend was actually live, which on Windows may be
 * `FailedRecorder` carrying its init error.
 */
backend: string, 
/**
 * What the finalize wrote. The row and its markers and samples are
 * written in one transaction, so these are the counts it stored; a later
 * difference from the tables is something written afterwards, such as
 * the gold series.
 */
markers: number, samples: number, 
/**
 * What the recording lost to a failure (#10): a source that should have
 * opened and did not, one that stopped part-way, an early end. The
 * library row and the review page show it as "Recorded without …".
 * Left out when empty, so a clean recording's JSON is what it always
 * was, and read as empty from a row written before it existed.
 */
capture_problems?: Array<CaptureProblem>, 
/**
 * The Windows build this was recorded on, which a capture problem is
 * not diagnosable without. `None` off Windows, and on older rows.
 */
windows_build?: number | null, 
/**
 * Polls the endpoint answered but that could not be read as a snapshot
 * (#305). Not counted in `polls`. Left out when zero, so a clean
 * recording's JSON is what it always was.
 */
unreadable_polls?: number, 
/**
 * Whether an unreadable poll came **after the last sample** (#305):
 * whether the stretch from the last sample to the end of the file was
 * still game, rather than the post-game screen it otherwise looks like.
 *
 * The trim cuts a post-game tail only on `Some(false)`
 * (`trim::TailEvidence`), and the player does not clip one on
 * `Some(true)`. `None` is a row from before this existed, or a recording
 * that never polled at all.
 */
unreadable_at_end?: boolean | null, 
/**
 * The video bitrate the encoder was asked for, in bits per second: the
 * daemon's figure, sent in `Start`. Not a measurement of the file, and an
 * encoder can refuse the `ICodecAPI` property, which the worker's start
 * line in `worker.log` then names. `None` is unknown, never 8 Mbps: a
 * row from before this existed, or a backend that wrote no video. Left
 * out when unknown.
 */
video_bitrate_bps?: number | null, };

export type SessionMarker = { video_time_s: number, kind: MarkerKind, game_time_s: number, 
/**
 * Structured detail specific to the marker kind (killer/victim/dragon
 * type/etc.) — matches the `payload_json` column planned in
 * DEVELOPMENT.md §4, so this serializes straight into the DB.
 *
 * `unknown` rather than `any` on the TypeScript side, and deliberately:
 * this really is an untyped blob today, and `unknown` forces a consumer
 * to narrow it before use where `any` would let a typo through silently.
 *
 * The shape it *should* have is a discriminated union keyed on `kind` —
 * `Kill { killer, victim }`, `Dragon { kind }`, and so on. That is a real
 * change to this type rather than an annotation, so it is not WS2.2's.
 */
payload: unknown, };

export type SessionSample = { game_time_s: number, video_time_s: number, 
/**
 * `None` when the active player couldn't be matched in `allPlayers` —
 * see `live_client::events::team_diff` for why that isn't guessed.
 */
diff: TeamDiff | null, our_gold: number, our_level: number, };

export type SupervisorStatus = { state: GameState, last_finalized: FinalizedRecording | null, 
/**
 * Seconds since capture actually started, or `None` when nothing is
 * recording. Read from the session rather than timed by the UI: the
 * window can be opened part-way through a game, and a counter that
 * starts at zero when the UI first looks would misreport how much has
 * been captured.
 */
recording_elapsed_s: number | null, };

export type UpdateOffer = { version: string, 
/**
 * The release notes, as `latest.json` carried them. Shown verbatim and
 * therefore escaped by the caller — this is remote text.
 */
notes: string | null, pub_date: string | null, };

export type UpdateStatus = { "kind": "unsupported" } | { "kind": "checking" } | { "kind": "upToDate" } | { "kind": "available", offer: UpdateOffer, 
/**
 * Whether clicking Install right now is safe. Recomputed on every
 * read rather than stored, so a status first built mid-game does not
 * stay blocked after the game ends.
 */
installable: boolean, 
/**
 * Why not, when `installable` is false. Rendered next to the
 * disabled button — a greyed-out control with no reason is the
 * version of this that generates bug reports.
 */
blockedReason: string | null, } | { "kind": "failed", error: string, };

