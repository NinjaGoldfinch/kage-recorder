//! Cutting the loading screen off the front of a recording's file.
//! DEVELOPMENT.md §5.4.
//!
//! The review player already *skips* it — it treats a recording as the
//! window `[game start − 2s, end]` and never shows the rest — so this is
//! purely about the twenty-odd megabytes a game that the skipped lead still
//! occupies on disk.
//!
//! ## It only fires when the answer is measured, never guessed
//!
//! The loading screen's length is not estimated: a sample carries both a
//! game clock and a video clock, and the gap between them *is* it. So the
//! two cases split cleanly.
//!
//! - Capture started **before** the game — the normal case — and the gap
//!   says by how much. That is the part to cut.
//! - Capture started **at or after** it: a reconnect, or a client that
//!   reported the game late. The gap is zero or negative, `trim_point_s`
//!   returns `None`, and nothing is touched. There is no loading screen in
//!   the file, so there is nothing to get wrong.
//!
//! A recording whose game start was not measured (`game_start`: no samples, or
//! no clock seen running) is likewise left alone, at both ends.
//!
//! ## What it does not guarantee
//!
//! **A stream copy cuts on a keyframe.** `-ss` lands on the nearest one at
//! or before the requested point, so the amount actually removed is up to a
//! GOP less than the amount asked for. Everything downstream shifts by the
//! *real* figure, which is why this probes the result rather than trusting
//! the request — and refuses outright when the two disagree by more than a
//! keyframe interval could explain.
//!
//! Whether multi-track audio, stream dispositions and the faststart index
//! all survive the copy was the open question here. Real footage has since
//! answered it — trimmed recordings play, seek, and keep their separate
//! stems — though nothing asserts it automatically, because CI runs unit
//! tests rather than video.
//!
//! ## The order of operations is the safety
//!
//! The original is moved aside rather than overwritten, and only deleted
//! once both the file and the database agree. Any failure before that puts
//! it back, so the worst outcome is a recording exactly as it was.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::db::Db;
use crate::game_start;
use crate::{info, warn};

/// Kept in front of the game, matching the player's own lead-in so a
/// trimmed recording opens exactly where an untrimmed one does.
///
/// One second, not more. The alignment comes from a 1 Hz poll so it is only
/// accurate to about that anyway, and nothing happens in the opening
/// seconds of a game that is worth protecting with a wider margin.
const LEAD_IN_S: f64 = 1.0;

/// Below this there is no loading screen worth the rewrite.
const MIN_TRIM_S: f64 = 3.0;

/// How much to keep after the last thing the game reported: nothing.
///
/// Matches `review.ts`'s window so a trimmed recording and an untrimmed one
/// end in the same place.
///
/// **Not the mirror of `LEAD_IN_S`, on purpose.** Two seconds were kept here
/// so the 1 Hz sample cadence could not clip the final moment, and it still
/// left the file ending on black. The ends are not worth the same: the head
/// margin buys the opening of a game, while everything past the last report
/// is the post-game end screen — losing up to a second of that costs nothing
/// anyone goes back for, and a VOD ending on black is a defect people notice.
///
/// The refusals in `tail_point_s` are unchanged, so a gap too wide to be a
/// post-game tail still cuts nothing.
const TAIL_OUT_S: f64 = 0.0;

/// Past this, the gap at the end is not a post-game tail and cutting it would
/// be a guess. Matches `review.ts`.
const MAX_TAIL_CLIP_S: f64 = 60.0;

/// How far the amount actually removed may differ from the amount asked for
/// before this refuses to touch the database.
///
/// A keyframe cut is expected to remove *less* than requested, by up to one
/// GOP — a couple of seconds at the encoder settings this app uses. Five is
/// generous for that and still small enough that a wildly different figure
/// — a re-encode, a truncated file, a probe reading the wrong stream — stops
/// the operation instead of silently rebasing every marker onto a lie.
const MAX_DRIFT_S: f64 = 5.0;

/// How much longer than asked a removal may read and still be accepted.
///
/// A keyframe cut never removes more than was asked, but the removal is the
/// difference of two probed durations, each rounded to a frame or packet, so
/// an exact cut can read a few hundredths of a second over. 0.1 s is a
/// proposed bound, not a measured one: about six video frames at 60 fps or
/// four to five AAC frames, far below a GOP and far below `MAX_DRIFT_S`, so
/// a cut that landed on a later keyframe is still refused.
const MAX_EXCESS_S: f64 = 0.1;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrimReport {
    /// What the loading screen was measured at, from the samples.
    pub game_starts_at_s: f64,
    /// What was asked of ffmpeg.
    pub requested_s: f64,
    /// Everything that came off, both ends together — what a human means by
    /// "how much shorter is it".
    pub removed_s: f64,
    /// The front alone, which is the only half that shifts timestamps.
    /// Lower than `requested_s` by up to a GOP, because a `-ss` cut lands on
    /// a keyframe at or before the point asked for.
    pub head_removed_s: f64,
    /// The post-game black at the end (#120). Shifts nothing.
    pub tail_removed_s: f64,
    pub duration_before_s: f64,
    pub duration_after_s: f64,
    pub size_before_bytes: i64,
    pub size_after_bytes: i64,
}

/// Where to cut, given where the game starts. `None` when there is nothing
/// worth cutting.
///
/// Pure, and the only place the policy lives: keep `LEAD_IN_S` in front of
/// the game, and do not bother below `MIN_TRIM_S`.
pub fn trim_point_s(game_starts_at_s: f64) -> Option<f64> {
    let point = game_starts_at_s - LEAD_IN_S;
    (point >= MIN_TRIM_S).then_some(point)
}

/// What happened to the loading screen, for the log. `head_cut_s` is what came
/// off the front, where a front cut was made.
///
/// "No loading screen" is said only when there was none; one too short to cut
/// is said with its length.
pub(crate) fn loading_screen_words(game_starts_at_s: f64, head_cut_s: Option<f64>) -> String {
    match head_cut_s {
        Some(cut) => format!("{cut:.1}s loading screen"),
        None if game_starts_at_s > 0.05 => {
            format!("a {game_starts_at_s:.1}s loading screen, too short to cut")
        }
        None => "no loading screen".to_string(),
    }
}

/// What the Live Client polls saw between a recording's last sample and the
/// end of its file — the evidence that gap is post-game at all (#305).
///
/// The last sample is the last moment the game *was reported*, which is not
/// the same thing as the moment it ended. The two only coincide when nothing
/// after the sample could have been game: the endpoint went away, said there
/// was no game (a 404), or answered with a clock that had stopped. A poll that
/// answered with something unreadable is the game still running, and in #305
/// forty-three seconds of it were cut off as "post-game".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailEvidence {
    /// Nothing unreadable came back after the last sample: the gap is bounded
    /// by the game ending, and is the end screen.
    Clean,
    /// The endpoint answered with something unreadable after the last
    /// sample, so the gap is at least partly game.
    Unreadable,
    /// Nothing says either way: a recording made before this was stored, one
    /// a rescan imported, or one whose diagnostics could not be read.
    Unknown,
}

impl TailEvidence {
    /// Reads the evidence the finalize stored in `diagnostics_json`
    /// (`RecordingDiagnostics::unreadable_at_end`).
    ///
    /// Pure, and tolerant the way every reader of that blob is: anything it
    /// cannot read is `Unknown`, which cuts no tail.
    pub fn from_diagnostics(diagnostics_json: Option<&str>) -> Self {
        let stored = diagnostics_json
            .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
            .and_then(|value| {
                value
                    .get("unreadable_at_end")
                    .and_then(serde_json::Value::as_bool)
            });
        match stored {
            Some(false) => TailEvidence::Clean,
            Some(true) => TailEvidence::Unreadable,
            None => TailEvidence::Unknown,
        }
    }
}

/// Where to stop, in video time — the other end of `trim_point_s`.
///
/// A recording brackets the game on both sides. Capture keeps running after
/// the game window is destroyed, because neither signal that ends a recording
/// knows at that instant, and a window that no longer exists captures as
/// **black** under WGC rather than as a frozen last frame (#119).
///
/// `None` means leave the end alone, and it says so in four cases. Each one
/// is the same rule the head applies: act on a measured answer, never a
/// guessed one.
pub fn tail_point_s(game_ends_at_s: f64, duration_s: f64, evidence: TailEvidence) -> Option<f64> {
    // **Not known to be post-game** (#305). The last sample bounds the game
    // only when nothing after it was game; otherwise the gap is measured from
    // the last *readable* poll, and cutting it would delete video of the
    // game itself. Whatever made a poll unreadable, it must never cost footage.
    if evidence != TailEvidence::Clean {
        return None;
    }
    let point = game_ends_at_s + TAIL_OUT_S;
    // Already at or past the end — nothing to remove.
    if point >= duration_s {
        return None;
    }
    // **Not a post-game tail.** One is five to fifteen seconds: five failed
    // polls at 1 Hz, or three times that if the dying game process makes them
    // time out rather than refuse. A much larger gap means something else
    // this cannot see — a game paused at the end, or polls that stopped
    // without saying why. Cutting there would hide the game rather than the
    // black.
    if duration_s - point > MAX_TAIL_CLIP_S {
        return None;
    }
    // Not worth rewriting a gigabyte for.
    (duration_s - point >= MIN_TRIM_S).then_some(point)
}

/// How much came off the **front**, given where the cut was told to stop.
///
/// The two halves must stay separable, because only the head shifts
/// timestamps: markers and samples rebase by what came off the front, and a
/// tail cut moves nothing. A single pass reports one duration, so the head
/// component is recovered from the relationship between them —
/// `after` spans exactly `stop_at_s` back to wherever ffmpeg actually
/// started, so what it started past is the difference.
///
/// Uniform across both cases: with no tail cut, `stop_at_s` is the original
/// duration and this reduces to `before - after`, which is what the head-only
/// trim always computed.
pub fn head_removed_s(stop_at_s: f64, after_s: f64) -> f64 {
    stop_at_s - after_s
}

/// Whether a measured removal is close enough to the requested one to act
/// on.
///
/// Pure so the judgement is testable without a video file. A cut that
/// removed *more* than asked is wrong — a keyframe is at or before the
/// point, never after — but an excess up to `MAX_EXCESS_S` is rounding in
/// the two probed durations and is accepted. Anything past that is refused.
pub fn removal_is_plausible(requested_s: f64, removed_s: f64) -> bool {
    removed_s > 0.0
        && removed_s - requested_s <= MAX_EXCESS_S
        && requested_s - removed_s <= MAX_DRIFT_S
}

/// Audio tracks in a recording's stored layout, for the disposition flags.
/// One when the layout is missing or unreadable, which is what a
/// single-track file looks like.
pub(crate) fn audio_track_count(audio_tracks_json: Option<&str>) -> usize {
    audio_tracks_json
        .and_then(|json| serde_json::from_str::<crate::recorder::audio::AudioLayout>(json).ok())
        .map(|layout| layout.tracks.len().max(1))
        .unwrap_or(1)
}

fn cut(
    ffmpeg: &Path,
    input: &Path,
    output: &Path,
    at_s: f64,
    keep_s: Option<f64>,
    audio_tracks: usize,
) -> Result<(), String> {
    let mut command = crate::ffmpeg_command(ffmpeg);
    command
        .arg("-y")
        // Before `-i`, so ffmpeg seeks the input rather than decoding and
        // discarding everything ahead of the cut.
        .args(["-ss", &format!("{at_s:.3}")])
        .arg("-i")
        .arg(input)
        // Same mapping as the faststart remux: default stream selection
        // would keep one audio stream and silently drop every other stem.
        .args(["-map", "0:v?", "-map", "0:a?"])
        .args(["-c", "copy", "-movflags", "+faststart"]);

    // `-t` (how much to write) rather than `-to` (when to stop). With `-ss`
    // ahead of `-i` the output timeline restarts at zero, so `-to` would be
    // measured from the *new* start — an interaction that is easy to get
    // backwards and whose failure mode is a file cut in the wrong place. A
    // duration has no such ambiguity.
    if let Some(keep) = keep_s {
        command.args(["-t", &format!("{keep:.3}")]);
    }

    // Track 0 is the combined mix and has to stay the one a player picks.
    for track in 0..audio_tracks {
        command
            .arg(format!("-disposition:a:{track}"))
            .arg(if track == 0 { "default" } else { "0" });
    }

    let output_result = command
        .arg(output)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("could not launch ffmpeg at {}: {e}", ffmpeg.display()))?;

    if !output_result.status.success() {
        return Err(format!(
            "ffmpeg exited with {}: {}",
            output_result.status,
            String::from_utf8_lossy(&output_result.stderr)
        ));
    }
    Ok(())
}

/// What a trim that did not fail came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Trimmed {
    Cut(TrimReport),
    /// Nothing was cut because there was nothing to cut, or nothing to cut it
    /// by: the recording is gone, its game start was not measured, or it has
    /// no loading screen or tail worth the rewrite. The file is as it was, and the reason says which.
    NothingToCut(String),
}

/// Where the original waits while its cut copy is swapped in.
fn untrimmed_path(video: &Path) -> PathBuf {
    video.with_extension("untrimmed.mp4")
}

/// Where the cut copy is written before it replaces the original.
fn trim_tmp_path(video: &Path) -> PathBuf {
    video.with_extension("trim.tmp.mp4")
}

/// Puts back the original of every trim a kill interrupted, at daemon start.
///
/// A recording whose `trim_state` is still `pending` never committed its
/// rebase (`Db::apply_trim` writes `done` in the same transaction), so the
/// `.untrimmed.mp4` beside it is the untouched original. Run again over a file
/// that was already cut with samples not yet rebased, `trim_recording` would
/// cut a second time and overwrite that backup. So the backup goes back over
/// the recording's path, the temp file is removed, and the trim then starts
/// from the original as if for the first time. Runs before `reconcile`, which
/// would otherwise delete a row with nothing at its path and import both
/// leftovers as recordings.
///
/// Returns how many recordings it put back.
pub fn restore_interrupted_trims(db: &Db) -> usize {
    let paths = match db.pending_trim_paths() {
        Ok(paths) => paths,
        Err(e) => {
            warn!("trim", "could not look for interrupted trims: {e}");
            return 0;
        }
    };
    let mut restored = 0;
    for path in paths {
        let video = PathBuf::from(&path);
        let backup = untrimmed_path(&video);
        let tmp = trim_tmp_path(&video);
        if backup.exists() {
            match std::fs::rename(&backup, &video) {
                Ok(()) => {
                    info!(
                        "trim",
                        "put back the original of an interrupted trim: {}",
                        video.display()
                    );
                    restored += 1;
                }
                Err(e) => {
                    warn!("trim", "could not put back {}: {e}", backup.display());
                    continue;
                }
            }
        }
        match std::fs::remove_file(&tmp) {
            Ok(()) => info!("trim", "removed a stale trim temp file {}", tmp.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => warn!("trim", "could not remove stale {}: {e}", tmp.display()),
        }
    }
    restored
}

/// Cuts the loading screen off one recording and rebases its markers and
/// samples onto what is left.
///
/// `Err` is a failure, and every early return leaves the recording exactly as
/// it was. A recording with nothing to cut is `Ok(NothingToCut)`.
pub fn trim_recording(db: &Db, ffmpeg: &Path, recording_id: i64) -> Result<Trimmed, String> {
    let Some(row) = db.get_recording(recording_id).map_err(|e| e.to_string())? else {
        return Ok(Trimmed::NothingToCut(format!(
            "no recording {recording_id}"
        )));
    };
    // What the polls saw after the last sample, stored by the finalize. The
    // post-game tail is cut only when it is `Clean` (#305).
    let evidence = TailEvidence::from_diagnostics(row.diagnostics_json.as_deref());

    let video = PathBuf::from(&row.path);
    // An original still aside means an earlier cut never committed its
    // rebase, so the file at the path may already be cut. Cutting it again
    // would take the same length off the game itself, and the swap below
    // would then replace the only copy of the original. Refused before
    // anything is measured: "nothing to cut" would leave the original aside
    // for good.
    let backup = untrimmed_path(&video);
    if backup.exists() {
        return Err(format!(
            "{} is still there from a trim that did not finish, so this file may already be cut",
            backup.display()
        ));
    }

    // The same number the player uses, by the same rule: the gap between a
    // running game clock and the video clock is the loading screen.
    let points = db.live_points(recording_id).map_err(|e| e.to_string())?;
    let Some(game_starts_at) = game_start::measure(&points) else {
        return Ok(Trimmed::NothingToCut(game_start::words(None, points.len())));
    };

    let before = crate::probe::duration_s(ffmpeg, &video)
        .ok_or_else(|| "could not read the recording's duration".to_string())?;

    // Both ends are measured from the same samples the timeline already has,
    // and either can decline independently.
    let head = trim_point_s(game_starts_at);
    let tail = db
        .last_sample_video_time_s(recording_id)
        .map_err(|e| e.to_string())?
        .and_then(|game_ends_at| tail_point_s(game_ends_at, before, evidence));
    // The one refusal worth a line: it is the answer to "why does this VOD end
    // on the end screen", and the evidence behind it exists nowhere else.
    if evidence == TailEvidence::Unreadable {
        info!(
            "trim",
            "keeping the end of recording {recording_id}: the Live Client poll was \
             unreadable after the last sample, so that stretch is game, not post-game"
        );
    }

    if head.is_none() && tail.is_none() {
        return Ok(Trimmed::NothingToCut(format!(
            "nothing worth cutting: {}, and no tail to cut",
            loading_screen_words(game_starts_at, None)
        )));
    }

    // Zero rather than `None` for the head: ffmpeg is asked for one cut
    // either way, and starting at zero is the same as not seeking.
    let requested = head.unwrap_or(0.0);
    // Where the output stops, in the *original* file's timeline. Defaults to
    // the end, which is what makes `head_removed_s` uniform across both.
    let stop_at = tail.unwrap_or(before);

    let tmp = trim_tmp_path(&video);
    cut(
        ffmpeg,
        &video,
        &tmp,
        requested,
        tail.map(|stop| stop - requested),
        audio_track_count(row.audio_tracks_json.as_deref()),
    )
    .inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;

    let after = match crate::probe::duration_s(ffmpeg, &tmp) {
        Some(after) => after,
        None => {
            let _ = std::fs::remove_file(&tmp);
            return Err("could not read the trimmed file's duration".to_string());
        }
    };

    let removed = before - after;
    // **Only the head shifts timestamps.** Markers and samples rebase by what
    // came off the front; a tail cut moves nothing. So the check — and the
    // number handed to `apply_trim` — is the head component, recovered from
    // where the cut was told to stop.
    let head_removed = head_removed_s(stop_at, after);
    // Only checked when a front cut was actually asked for. A tail-only trim
    // legitimately removes nothing from the front, which
    // `removal_is_plausible` reads as a failure — it exists to catch a `-ss`
    // that landed somewhere unexpected, and there was no `-ss`.
    if head.is_some() && !removal_is_plausible(requested, head_removed) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!(
            "refusing to rebase: asked ffmpeg to skip {requested:.3}s but {head_removed:.3}s \
             came off the front ({before:.1}s → {after:.1}s, stopping at {stop_at:.1}s)"
        ));
    }
    // A tail-only cut must not have moved the front. If it did, every marker
    // is about to be rebased by a number nobody asked for.
    if head.is_none() && head_removed.abs() > MAX_DRIFT_S {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!(
            "refusing to rebase: no front cut was asked for but the file starts \
             {head_removed:.1}s later than it did"
        ));
    }

    // The original moves aside rather than being overwritten, so every
    // failure below can put it back.
    std::fs::rename(&video, &backup).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("could not move the original aside: {e}")
    })?;
    if let Err(e) = std::fs::rename(&tmp, &video) {
        let _ = std::fs::rename(&backup, &video);
        return Err(format!("could not put the trimmed file in place: {e}"));
    }

    // Read after the rename, so it is the size of what is actually there.
    // Falling back to the row's old size would tell the library the file is
    // bigger than it is, which is the same lie in a quieter form.
    let new_size = std::fs::metadata(&video)
        .map(|m| m.len() as i64)
        .unwrap_or(row.size_bytes);

    if let Err(e) = db.apply_trim(recording_id, head_removed, after, new_size) {
        // The file is already trimmed and the database is not, which would
        // leave every marker out by the length of a loading screen. Put the
        // original back rather than leave that behind.
        let _ = std::fs::remove_file(&video);
        let _ = std::fs::rename(&backup, &video);
        return Err(format!(
            "could not rebase markers, so the file was restored: {e}"
        ));
    }

    if let Err(e) = std::fs::remove_file(&backup) {
        warn!(
            "trim",
            "trimmed recording {recording_id} but could not remove {}: {e}",
            backup.display()
        );
    }

    info!(
        "trim",
        "cut {removed:.1}s off recording {recording_id} ({before:.1}s → {after:.1}s)"
    );
    Ok(Trimmed::Cut(TrimReport {
        game_starts_at_s: game_starts_at,
        requested_s: requested,
        removed_s: removed,
        head_removed_s: head_removed,
        tail_removed_s: (removed - head_removed).max(0.0),
        duration_before_s: before,
        duration_after_s: after,
        size_before_bytes: row.size_bytes,
        size_after_bytes: new_size,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::NewRecording;
    use crate::settle::{Step, StepState};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kage-trim-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn row_at(db: &Db, video: &Path, trim: StepState) -> i64 {
        let id = db
            .insert_recording(&NewRecording {
                path: video.display().to_string(),
                started_at: 1,
                finished_at: Some(2),
                ..Default::default()
            })
            .unwrap();
        db.record_settle_step(id, Step::Trim, trim).unwrap();
        id
    }

    #[test]
    fn a_pending_trim_with_a_cut_file_at_the_path_gets_the_original_back() {
        let db = Db::open_temporary().unwrap();
        let dir = temp("restore-cut");
        let video = dir.join("game.mp4");
        std::fs::write(&video, b"the cut file").unwrap();
        std::fs::write(untrimmed_path(&video), b"the original").unwrap();
        std::fs::write(trim_tmp_path(&video), b"half a copy").unwrap();
        row_at(&db, &video, StepState::Pending);

        assert_eq!(restore_interrupted_trims(&db), 1);

        assert_eq!(std::fs::read(&video).unwrap(), b"the original");
        assert!(!untrimmed_path(&video).exists() && !trim_tmp_path(&video).exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_pending_trim_with_nothing_at_the_path_gets_the_original_back_and_keeps_its_row() {
        let db = Db::open_temporary().unwrap();
        let dir = temp("restore-missing");
        let video = dir.join("game.mp4");
        std::fs::write(untrimmed_path(&video), b"the original").unwrap();
        std::fs::write(trim_tmp_path(&video), b"the cut copy").unwrap();
        let id = row_at(&db, &video, StepState::Pending);

        assert_eq!(restore_interrupted_trims(&db), 1);

        assert_eq!(std::fs::read(&video).unwrap(), b"the original");
        assert!(!untrimmed_path(&video).exists() && !trim_tmp_path(&video).exists());
        // What startup runs next: the row is not an orphan any more, and
        // nothing is imported from the leftovers.
        let report = crate::db::reconcile::reconcile(&db, &dir, None).unwrap();
        assert_eq!((report.orphans_removed, report.imported), (0, 0));
        assert_eq!(db.list_recordings().unwrap().len(), 1);
        assert_eq!(db.list_recordings().unwrap()[0].id, id);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_pending_trim_with_only_a_temp_file_loses_the_temp_file_and_nothing_else() {
        let db = Db::open_temporary().unwrap();
        let dir = temp("restore-tmp");
        let video = dir.join("game.mp4");
        std::fs::write(&video, b"the recording").unwrap();
        std::fs::write(trim_tmp_path(&video), b"half a copy").unwrap();
        row_at(&db, &video, StepState::Pending);

        assert_eq!(restore_interrupted_trims(&db), 0);

        assert_eq!(std::fs::read(&video).unwrap(), b"the recording");
        assert!(!trim_tmp_path(&video).exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_trim_that_is_done_touches_nothing() {
        let db = Db::open_temporary().unwrap();
        let dir = temp("restore-done");
        let video = dir.join("game.mp4");
        std::fs::write(&video, b"the cut file").unwrap();
        std::fs::write(untrimmed_path(&video), b"the original").unwrap();
        row_at(&db, &video, StepState::Done);

        assert_eq!(restore_interrupted_trims(&db), 0);

        assert_eq!(std::fs::read(&video).unwrap(), b"the cut file");
        assert!(untrimmed_path(&video).exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_recording_whose_original_is_still_aside_is_not_cut_again() {
        let db = Db::open_temporary().unwrap();
        let dir = temp("refuse-recut");
        let video = dir.join("game.mp4");
        std::fs::write(&video, b"the cut file").unwrap();
        std::fs::write(untrimmed_path(&video), b"the original").unwrap();
        let id = row_at(&db, &video, StepState::Pending);
        let sample = crate::db::NewSample {
            video_time_s: 12.0,
            ..Default::default()
        };
        db.insert_samples(id, &[sample]).unwrap();

        let refused = trim_recording(&db, Path::new("/no/ffmpeg"), id).unwrap_err();

        assert!(refused.contains("untrimmed.mp4"), "{refused}");
        assert_eq!(std::fs::read(&video).unwrap(), b"the cut file");
        assert_eq!(
            std::fs::read(untrimmed_path(&video)).unwrap(),
            b"the original"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_recording_with_no_samples_has_nothing_to_cut_and_a_gone_one_too() {
        let db = Db::open_temporary().unwrap();
        let id = row_at(&db, Path::new("/nowhere/game.mp4"), StepState::Pending);
        let ffmpeg = Path::new("/no/ffmpeg");

        let no_samples = trim_recording(&db, ffmpeg, id).unwrap();
        assert!(
            matches!(no_samples, Trimmed::NothingToCut(_)),
            "{no_samples:?}"
        );
        let gone = trim_recording(&db, ffmpeg, id + 100).unwrap();
        assert!(matches!(gone, Trimmed::NothingToCut(_)), "{gone:?}");
    }

    #[test]
    fn an_unmeasured_start_cuts_neither_end() {
        let db = Db::open_temporary().unwrap();
        let id = row_at(&db, Path::new("/nowhere/game.mp4"), StepState::Pending);
        let samples =
            [(0.0, 7.9), (0.1, 8.0)].map(|(game_time_s, video_time_s)| crate::db::NewSample {
                game_time_s,
                video_time_s,
                ..Default::default()
            });
        db.insert_samples(id, &samples).unwrap();

        // No ffmpeg and no file: nothing may be probed, however clean the end.
        let outcome = trim_recording(&db, Path::new("/no/ffmpeg"), id).unwrap();

        assert!(
            matches!(&outcome, Trimmed::NothingToCut(why) if why.contains("2 samples")),
            "{outcome:?}"
        );
    }

    #[test]
    fn a_loading_screen_too_short_to_cut_is_not_called_none() {
        assert_eq!(
            loading_screen_words(20.0, Some(19.0)),
            "19.0s loading screen"
        );
        assert_eq!(
            loading_screen_words(0.9, None),
            "a 0.9s loading screen, too short to cut"
        );
        assert_eq!(loading_screen_words(0.0, None), "no loading screen");
        assert_eq!(loading_screen_words(-599.8, None), "no loading screen");
    }

    #[test]
    fn keeps_a_lead_in_and_ignores_a_short_one() {
        // The ordinary case: twenty seconds of loading screen, one kept.
        assert_eq!(trim_point_s(20.0), Some(19.0));
        // Exactly on the floor still cuts.
        assert_eq!(trim_point_s(4.0), Some(3.0));
        // 3.5 − 1 is under it: not worth rewriting a file to save 2.5s.
        assert_eq!(trim_point_s(3.5), None);
        assert_eq!(trim_point_s(0.0), None);
        // A reconnect: capture started after the game did, so there is no
        // loading screen in the file at all.
        assert_eq!(trim_point_s(-30.0), None);
    }

    /// A keyframe is at or before the requested point, so a cut always
    /// removes the same or less. More coming off means something other than
    /// a stream copy happened, and rebasing on it would put every marker
    /// out.
    /// The tail exists because capture outlives the game window and a
    /// destroyed window captures as black (#119).
    #[test]
    fn the_tail_is_cut_when_there_is_a_real_one() {
        // Game ends at 1500s in a 1520s file: 20s of black, all of it cut.
        // The cut lands on the last reported moment, with no margin after it.
        assert_eq!(
            tail_point_s(1500.0, 1520.0, TailEvidence::Clean),
            Some(1500.0)
        );
    }

    /// Each refusal falls back to keeping the whole file, never to a guess —
    /// the same rule the head end applies.
    #[test]
    fn the_tail_is_left_alone_when_the_answer_is_not_measured() {
        // Already at or past the end: nothing to remove.
        assert_eq!(tail_point_s(1500.0, 1500.0, TailEvidence::Clean), None);
        // Below the rewrite threshold: not worth a gigabyte of I/O for two
        // seconds. This is now the only thing keeping a short tail — the
        // margin used to absorb it.
        assert_eq!(tail_point_s(1500.0, 1502.0, TailEvidence::Clean), None);
        // **Not a post-game tail.** A real one is 5-15s. A gap this wide
        // means something this cannot see, and the video is kept.
        assert_eq!(tail_point_s(1500.0, 1600.0, TailEvidence::Clean), None);
    }

    /// #305, as it happened: the poll became unreadable 36.5s into a 79.8s
    /// file and stayed that way until the game ended. The last sample was at
    /// 36.5s, the gap was under the 60s cap, and 43.3s of real gameplay were
    /// cut as "post-game". An unreadable poll after the last sample means the
    /// gap is game, so nothing comes off the end.
    #[test]
    fn polls_unreadable_at_the_end_cut_no_tail() {
        assert_eq!(tail_point_s(36.5, 79.8, TailEvidence::Unreadable), None);
        // However short the gap: the rule is about what it is, not its size.
        assert_eq!(tail_point_s(1500.0, 1520.0, TailEvidence::Unreadable), None);
    }

    /// A recording with no record of its last polls — made before they were
    /// stored, or imported by a rescan — is not known to end in post-game,
    /// so its tail stays.
    #[test]
    fn an_unknown_end_cuts_no_tail() {
        assert_eq!(tail_point_s(1500.0, 1520.0, TailEvidence::Unknown), None);
    }

    /// The finalize stores the answer in the diagnostics; anything that
    /// cannot say `false` there is not a clean end.
    #[test]
    fn the_evidence_is_read_from_the_stored_diagnostics() {
        let read = |json: &str| TailEvidence::from_diagnostics(Some(json));
        assert_eq!(
            read(r#"{"polls":80,"unreadable_at_end":false}"#),
            TailEvidence::Clean
        );
        assert_eq!(
            read(r#"{"polls":38,"unreadable_polls":42,"unreadable_at_end":true}"#),
            TailEvidence::Unreadable
        );
        // A row from before #305, one with no diagnostics, and a broken blob.
        assert_eq!(read(r#"{"polls":80}"#), TailEvidence::Unknown);
        assert_eq!(TailEvidence::from_diagnostics(None), TailEvidence::Unknown);
        assert_eq!(read("not json"), TailEvidence::Unknown);
    }

    /// The same gap as #305 with a clean end — the endpoint went away, or
    /// said there was no game — is the end screen and is cut as before.
    #[test]
    fn a_clean_end_cuts_the_tail_as_before() {
        assert_eq!(tail_point_s(36.5, 79.8, TailEvidence::Clean), Some(36.5));
        assert_eq!(
            tail_point_s(1500.0, 1512.0, TailEvidence::Clean),
            Some(1500.0)
        );
    }

    /// The two halves must stay separable: markers rebase by what came off
    /// the *front*, and a tail cut shifts nothing.
    #[test]
    fn the_head_component_is_recovered_from_where_the_cut_stopped() {
        // Asked to skip 20s and stop at 1502s; 1482s came out, so the front
        // lost exactly 20s.
        assert_eq!(head_removed_s(1502.0, 1482.0), 20.0);
        // A keyframe landed early: only 18s actually came off the front,
        // which is what markers must rebase by — not the 38s the file lost.
        assert_eq!(head_removed_s(1502.0, 1484.0), 18.0);
    }

    /// With no tail cut the formula has to reduce to what the head-only trim
    /// always computed, or every existing recording rebases by the wrong
    /// number the first time both ends are cut.
    #[test]
    fn with_no_tail_cut_the_head_component_is_the_whole_removal() {
        let before = 1520.0;
        let after = 1500.0;
        assert_eq!(head_removed_s(before, after), before - after);
    }

    #[test]
    fn a_cut_may_remove_less_than_asked_but_not_more_than_rounding() {
        assert!(removal_is_plausible(18.0, 18.0));
        assert!(
            removal_is_plausible(16.7, 16.703),
            "a few milliseconds over is probe rounding"
        );
        assert!(removal_is_plausible(18.0, 18.05), "within the tolerance");
        assert!(
            !removal_is_plausible(18.0, 18.2),
            "past the tolerance is refused"
        );
        assert!(removal_is_plausible(18.0, 16.0), "one GOP short is normal");
        assert!(
            !removal_is_plausible(18.0, 18.5),
            "well past the request is refused"
        );
        assert!(!removal_is_plausible(18.0, 12.0), "too far short to trust");
        assert!(!removal_is_plausible(18.0, 0.0), "nothing came off");
        assert!(!removal_is_plausible(18.0, -3.0), "the file got longer");
    }

    #[test]
    fn the_excess_tolerance_stays_far_below_the_drift_bound() {
        assert!(MAX_EXCESS_S * 10.0 <= MAX_DRIFT_S);
    }

    #[test]
    fn a_missing_or_unreadable_layout_counts_one_track() {
        assert_eq!(audio_track_count(None), 1);
        assert_eq!(audio_track_count(Some("not json")), 1);
        assert_eq!(audio_track_count(Some("{}")), 1);
    }

    #[test]
    fn a_multi_track_layout_is_counted_from_its_tracks() {
        let json = serde_json::json!({
            "sources": [{ "kind": "game" }, { "kind": "microphone" }],
            "tracks": [
                { "label": "Everything", "sources": [0, 1] },
                { "label": "Game", "sources": [0] },
                { "label": "Mic", "sources": [1] }
            ]
        })
        .to_string();
        assert_eq!(audio_track_count(Some(&json)), 3);
    }
}
