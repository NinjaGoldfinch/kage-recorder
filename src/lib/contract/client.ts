// GENERATED FILE. Do not edit by hand.
//
// Regenerate with:  cargo run --features contract-gen --bin gen-contract   (from src-tauri/)
// CI runs the same binary with --check and fails if this file is stale.
//
// The declaration lives in Rust:
//   commands  src-tauri/src/core/dispatch.rs   (dispatch_table!)
//   events    src-tauri/src/contract/events.rs (contract_events!)
//   types     src-tauri/src/contract/types.rs  (the boundary list)

import type { AudioInputDevice, AudioPreset, AutostartStatus, BackfillReport, CaptureCheckOutcome, CaptureCheckReport, CaptureStatus, CloudPolicy, CloudStatus, DiskUsage, EnforcementReport, Enqueued, GameReview, IconRequest, IconSet, ImportReport, ImportRow, LcuStatus, LinkState, MarkerRow, Note, NoteKind, Objective, ObjectiveCategory, ObjectiveStatus, QuitOutcome, ReconcileReport, RecordingRow, RetentionPolicy, ReviewInput, SampleRow, SupervisorStatus, Takeaway, TakeawayOwner, UpdateStatus, UploadEntry } from "./types";

/**
 * How a command reaches the backend. Supplied by the caller rather
 * than imported, so this file stays free of any transport: the Tauri
 * `invoke` today, a pipe frame under WS3, and a mock in tests.
 */
export type Invoke = (command: string, args: Record<string, unknown>) => Promise<unknown>;

/** Every command, as one object. The key is the wire name. */
export function createClient(invoke: Invoke) {
  return {
    start_recording: (): Promise<null> =>
      invoke("start_recording", {}) as Promise<null>,
    stop_recording: (): Promise<string> =>
      invoke("stop_recording", {}) as Promise<string>,
    is_recording: (): Promise<boolean> =>
      invoke("is_recording", {}) as Promise<boolean>,
    list_recordings: (): Promise<Array<RecordingRow>> =>
      invoke("list_recordings", {}) as Promise<Array<RecordingRow>>,
    rescan_recordings: (): Promise<ReconcileReport> =>
      invoke("rescan_recordings", {}) as Promise<ReconcileReport>,
    get_recording_markers: (recordingId: number): Promise<Array<MarkerRow>> =>
      invoke("get_recording_markers", { recordingId }) as Promise<Array<MarkerRow>>,
    get_recording_samples: (recordingId: number): Promise<Array<SampleRow>> =>
      invoke("get_recording_samples", { recordingId }) as Promise<Array<SampleRow>>,
    get_disk_usage: (): Promise<DiskUsage> =>
      invoke("get_disk_usage", {}) as Promise<DiskUsage>,
    get_retention_policy: (): Promise<RetentionPolicy> =>
      invoke("get_retention_policy", {}) as Promise<RetentionPolicy>,
    set_retention_policy: (policy: RetentionPolicy): Promise<EnforcementReport> =>
      invoke("set_retention_policy", { policy }) as Promise<EnforcementReport>,
    set_pinned: (recordingId: number, pinned: boolean): Promise<null> =>
      invoke("set_pinned", { recordingId, pinned }) as Promise<null>,
    preview_retention_policy: (policy: RetentionPolicy): Promise<EnforcementReport> =>
      invoke("preview_retention_policy", { policy }) as Promise<EnforcementReport>,
    delete_recording: (recordingId: number): Promise<null> =>
      invoke("delete_recording", { recordingId }) as Promise<null>,
    get_recordings_dir: (): Promise<string> =>
      invoke("get_recordings_dir", {}) as Promise<string>,
    get_ui_prefs: (): Promise<{ [key in string]: string }> =>
      invoke("get_ui_prefs", {}) as Promise<{ [key in string]: string }>,
    set_ui_pref: (key: string, value: string): Promise<null> =>
      invoke("set_ui_pref", { key, value }) as Promise<null>,
    get_autostart: (): Promise<AutostartStatus> =>
      invoke("get_autostart", {}) as Promise<AutostartStatus>,
    set_autostart: (enabled: boolean): Promise<AutostartStatus> =>
      invoke("set_autostart", { enabled }) as Promise<AutostartStatus>,
    get_audio_preset: (): Promise<AudioPreset> =>
      invoke("get_audio_preset", {}) as Promise<AudioPreset>,
    set_audio_preset: (preset: AudioPreset): Promise<null> =>
      invoke("set_audio_preset", { preset }) as Promise<null>,
    get_capture_status: (): Promise<CaptureStatus> =>
      invoke("get_capture_status", {}) as Promise<CaptureStatus>,
    capture_check: (): Promise<CaptureCheckOutcome> =>
      invoke("capture_check", {}) as Promise<CaptureCheckOutcome>,
    get_capture_check: (): Promise<CaptureCheckReport | null> =>
      invoke("get_capture_check", {}) as Promise<CaptureCheckReport | null>,
    list_audio_inputs: (): Promise<Array<AudioInputDevice>> =>
      invoke("list_audio_inputs", {}) as Promise<Array<AudioInputDevice>>,
    extract_audio_track: (recordingPath: string, trackIndex: number): Promise<string> =>
      invoke("extract_audio_track", { recordingPath, trackIndex }) as Promise<string>,
    lcu_status: (): Promise<LcuStatus> =>
      invoke("lcu_status", {}) as Promise<LcuStatus>,
    backfill_match_metadata: (): Promise<BackfillReport> =>
      invoke("backfill_match_metadata", {}) as Promise<BackfillReport>,
    resolve_icons: (request: IconRequest): Promise<IconSet> =>
      invoke("resolve_icons", { request }) as Promise<IconSet>,
    game_state_status: (): Promise<SupervisorStatus> =>
      invoke("game_state_status", {}) as Promise<SupervisorStatus>,
    get_update_status: (): Promise<UpdateStatus> =>
      invoke("get_update_status", {}) as Promise<UpdateStatus>,
    check_for_update: (): Promise<null> =>
      invoke("check_for_update", {}) as Promise<null>,
    install_update: (): Promise<null> =>
      invoke("install_update", {}) as Promise<null>,
    quit_recorder: (force: boolean): Promise<QuitOutcome> =>
      invoke("quit_recorder", { force }) as Promise<QuitOutcome>,
    open_game_for_recording: (recordingId: number): Promise<number> =>
      invoke("open_game_for_recording", { recordingId }) as Promise<number>,
    get_game_review: (gameId: number): Promise<GameReview | null> =>
      invoke("get_game_review", { gameId }) as Promise<GameReview | null>,
    save_game_review: (gameId: number, review: ReviewInput): Promise<null> =>
      invoke("save_game_review", { gameId, review }) as Promise<null>,
    set_objective_ticked: (gameId: number, objectiveId: number, ticked: boolean): Promise<null> =>
      invoke("set_objective_ticked", { gameId, objectiveId, ticked }) as Promise<null>,
    list_objectives: (status: ObjectiveStatus | null): Promise<Array<Objective>> =>
      invoke("list_objectives", { status }) as Promise<Array<Objective>>,
    create_objective: (body: string, category: ObjectiveCategory): Promise<Objective> =>
      invoke("create_objective", { body, category }) as Promise<Objective>,
    update_objective: (objectiveId: number, body: string, category: ObjectiveCategory): Promise<Objective> =>
      invoke("update_objective", { objectiveId, body, category }) as Promise<Objective>,
    set_objective_status: (objectiveId: number, status: ObjectiveStatus): Promise<Objective> =>
      invoke("set_objective_status", { objectiveId, status }) as Promise<Objective>,
    add_takeaway: (owner: TakeawayOwner, body: string): Promise<Takeaway> =>
      invoke("add_takeaway", { owner, body }) as Promise<Takeaway>,
    update_takeaway: (takeawayId: number, body: string): Promise<Takeaway> =>
      invoke("update_takeaway", { takeawayId, body }) as Promise<Takeaway>,
    delete_takeaway: (takeawayId: number): Promise<null> =>
      invoke("delete_takeaway", { takeawayId }) as Promise<null>,
    add_note: (gameId: number, tsMs: number, kind: NoteKind, body: string): Promise<Note> =>
      invoke("add_note", { gameId, tsMs, kind, body }) as Promise<Note>,
    update_note: (noteId: number, kind: NoteKind, body: string): Promise<Note> =>
      invoke("update_note", { noteId, kind, body }) as Promise<Note>,
    delete_note: (noteId: number): Promise<null> =>
      invoke("delete_note", { noteId }) as Promise<null>,
    promote_takeaway: (takeawayId: number, category: ObjectiveCategory): Promise<Objective> =>
      invoke("promote_takeaway", { takeawayId, category }) as Promise<Objective>,
    split_block: (gameId: number): Promise<number> =>
      invoke("split_block", { gameId }) as Promise<number>,
    merge_blocks: (intoBlockId: number, fromBlockId: number): Promise<null> =>
      invoke("merge_blocks", { intoBlockId, fromBlockId }) as Promise<null>,
    import_review_rows: (rows: Array<ImportRow>): Promise<ImportReport> =>
      invoke("import_review_rows", { rows }) as Promise<ImportReport>,
    cloud_get_policy: (): Promise<CloudPolicy> =>
      invoke("cloud_get_policy", {}) as Promise<CloudPolicy>,
    cloud_set_policy: (policy: CloudPolicy): Promise<CloudPolicy> =>
      invoke("cloud_set_policy", { policy }) as Promise<CloudPolicy>,
    cloud_status: (): Promise<CloudStatus> =>
      invoke("cloud_status", {}) as Promise<CloudStatus>,
    cloud_link_start: (): Promise<LinkState> =>
      invoke("cloud_link_start", {}) as Promise<LinkState>,
    cloud_link_cancel: (): Promise<LinkState> =>
      invoke("cloud_link_cancel", {}) as Promise<LinkState>,
    cloud_link_status: (): Promise<LinkState> =>
      invoke("cloud_link_status", {}) as Promise<LinkState>,
    cloud_link_with_token: (token: string): Promise<CloudStatus> =>
      invoke("cloud_link_with_token", { token }) as Promise<CloudStatus>,
    cloud_unlink: (): Promise<CloudStatus> =>
      invoke("cloud_unlink", {}) as Promise<CloudStatus>,
    upload_enqueue: (recordingId: number): Promise<Enqueued> =>
      invoke("upload_enqueue", { recordingId }) as Promise<Enqueued>,
    upload_cancel: (recordingId: number): Promise<null> =>
      invoke("upload_cancel", { recordingId }) as Promise<null>,
    upload_retry: (recordingId: number): Promise<boolean> =>
      invoke("upload_retry", { recordingId }) as Promise<boolean>,
    upload_pause_all: (): Promise<null> =>
      invoke("upload_pause_all", {}) as Promise<null>,
    upload_resume_all: (): Promise<null> =>
      invoke("upload_resume_all", {}) as Promise<null>,
    upload_list: (): Promise<Array<UploadEntry>> =>
      invoke("upload_list", {}) as Promise<Array<UploadEntry>>,
    cloud_delete_vod: (recordingId: number): Promise<null> =>
      invoke("cloud_delete_vod", { recordingId }) as Promise<null>,
  };
}
