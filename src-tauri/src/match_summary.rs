//! Fills in a recording's post-game metadata after it has already been
//! finalized. DEVELOPMENT.md §3.1, §4.
//!
//! ## Why this is not part of the finalize
//!
//! At the instant `Recording → Finalizing` fires, the LCU is still in
//! `WaitingForStats`: `/lol-match-history/v1/games/{gameId}` 404s or
//! answers with a stats block that has not been filled in yet. The same
//! transition also emits `StopGameflowWatch`, so the task that owned the
//! LCU connection is being torn down in the same breath. Fetching inline
//! would block the finalize behind a request that is *expected* to fail.
//!
//! So the row is written exactly as before, from what Live Client Data
//! established during the game, and this patches it afterwards — then the
//! frontend is told the library changed, and the card fills itself in
//! while the user is looking at it.
//!
//! ## Shape
//!
//! Pure decision, thin I/O wrapper (CLAUDE.md). The schedule
//! (`next_delay`), the retryable/hopeless split (`status_is_transient`),
//! the summary→columns mapping (`to_metadata`) and the live-vs-LCU
//! comparison (`disagreements`) are all pure and directly unit-tested;
//! `patch` is the loop that calls them and is deliberately too small to
//! hide a decision.
//!
//! Failure here is silent by design past the last attempt. The row already
//! carries champion, KDA and outcome from the live path — a missing queue
//! id is not worth interrupting somebody's next game over.

use crate::db::documents::DocumentKind;
use crate::db::{Db, MatchMetadata, NewSample};
use crate::lcu::timeline::GoldPoint;
use crate::lcu::{self, MatchDataError, MatchSummary};
use crate::live_client::LiveSummary;
use crate::live_client::{Scoreboard, ScoreboardPlayer, ScoreboardRunes};
use crate::{debug, info, warn};
use std::time::Duration;

/// Everything the patch needs, handed over at finalize.
///
/// A plain data struct on purpose: the supervisor builds one and passes it
/// to a type-erased callback, so it never has to know that an HTTP client,
/// an async runtime or a retry loop exist. See
/// `state_machine::supervisor::SettleRequest`.
#[derive(Debug, Clone)]
pub struct SummaryRequest {
    pub recording_id: i64,
    pub game_id: i64,
    /// A custom game never reaches match history, so asking for it costs a
    /// request and a full retry cycle for a 404 that will never become a
    /// 200. The end-of-game block still answers for one.
    pub is_custom: bool,
    /// Which client to ask. Stashed by the supervisor when the gameflow
    /// watch started rather than rediscovered here: the client can restart
    /// between the game and this patch, and a fresh `discover` would then
    /// answer about a different process than the one that played the game.
    pub lockfile: lcu::LockfileInfo,
    /// Riot's real queue id, from the gameflow session read during the game.
    /// The only thing that can say whether this game had a ladder at all.
    pub queue_id: Option<i64>,
    /// When the game ended, in epoch milliseconds. The rank read is gated on
    /// this rather than on which code path is asking — see `RANK_FRESHNESS`.
    pub game_ended_at_ms: i64,
    /// The ladder as it stood when this game *started*, read by the
    /// supervisor at `InProgress` (#164).
    ///
    /// The other end of the measurement, and the reason a delta is
    /// defensible at all: the two readings bracket one game, so the interval
    /// between them has no room for another game, a dodge or decay. `None`
    /// whenever the app was not there to take it — a game already running
    /// when the app started, an unranked queue, or a client that could not
    /// be read — and a delta is then simply not measured.
    pub standing_before: Option<lcu::ranked::Standing>,
    /// What Live Client Data recorded, so a disagreement can be reported.
    /// Not used to *write* anything — the row already has these.
    pub live: LiveSummary,
}

/// How long to wait before attempt `attempt + 1`, or `None` to give up.
///
/// Roughly 2s, 4s, 8s, then three at 15s — about a 60s ceiling. The front
/// of the schedule is tight because `eog-stats-block` is populated during
/// the `EndOfGame` phase and should answer almost immediately; the tail is
/// flat because if it hasn't by then, the client is doing something slow
/// and hammering it will not help.
pub fn next_delay(attempt: u32) -> Option<Duration> {
    const SCHEDULE_S: [u64; 6] = [2, 4, 8, 15, 15, 15];
    SCHEDULE_S
        .get(attempt as usize)
        .copied()
        .map(Duration::from_secs)
}

/// Whether an HTTP failure with this status is worth waiting out.
///
/// `None` means the request never got a response at all. That is the
/// client being gone, not the stats being late — retrying a dead client
/// for a minute is pointless.
pub fn status_is_transient(status: Option<u16>) -> bool {
    match status {
        // The game is over but the client hasn't written the stats yet.
        // This is the normal answer for the first few seconds and is
        // exactly what the schedule above exists for.
        Some(404) | Some(204) => true,
        Some(status) if status >= 500 => true,
        // 401/403 and friends: our credentials are wrong or the endpoint
        // moved. Neither improves by asking again.
        Some(_) => false,
        None => false,
    }
}

/// The same question for a whole fetch, not just an HTTP status.
fn worth_retrying(error: &MatchDataError) -> bool {
    match error {
        // "The stats aren't there yet" is the literal meaning of this one.
        MatchDataError::NotReady(_) => true,
        // The game exists but we are not in its participant list. Treated
        // as transient rather than fatal because that is what a
        // half-written match-history document looks like — the identities
        // arrive anonymised or empty before the client fills them in. The
        // schedule terminates either way, so being wrong costs a minute of
        // idle polling and never a wrong answer.
        MatchDataError::ParticipantNotFound(_) => true,
        MatchDataError::Client(lcu::LcuClientError::Request(e)) => {
            status_is_transient(e.status().map(|s| s.as_u16()))
        }
        // A body we cannot parse is the wrong *shape*, and shapes don't
        // change while the client runs.
        MatchDataError::Client(_) => false,
    }
}

/// The columns this patch is allowed to write.
///
/// `champion` comes in separately because the LCU answers with a champion
/// *id* and this mapping is pure: resolving one into the display name Live
/// Client Data writes is a request against the client's asset store
/// (`lcu::champions`). `None` — an unresolved id, or a lookup that failed
/// — leaves the column exactly as it was, which is the one direction
/// `update_match_metadata` COALESCEs the other way round.
pub fn to_metadata(summary: &MatchSummary, champion: Option<String>) -> MatchMetadata {
    MatchMetadata {
        game_id: summary.game_id,
        queue: summary.queue_id,
        role: summary.role.clone(),
        patch: summary.patch.clone(),
        win: summary.win,
        kda_k: summary.kills,
        kda_d: summary.deaths,
        kda_a: summary.assists,
        champion,
        platform: summary.platform.clone(),
    }
}

/// Where the LCU and Live Client Data describe the same game differently.
///
/// They should never differ — they are two views of one match — so a
/// disagreement almost certainly means the wrong `gameId` was matched, and
/// that is worth knowing *before* it silently mislabels a library. Only
/// compares fields both sources actually established.
pub fn disagreements(live: &LiveSummary, summary: &MatchSummary) -> Vec<String> {
    let mut out = Vec::new();
    if let (Some(live_win), Some(lcu_win)) = (live.win, summary.win)
        && live_win != lcu_win
    {
        out.push(format!(
            "outcome: the game reported {}, the client reports {}",
            outcome(live_win),
            outcome(lcu_win)
        ));
    }
    if let (Some(live_kda), (Some(k), Some(d), Some(a))) =
        (live.kda, (summary.kills, summary.deaths, summary.assists))
        && (live_kda.kills, live_kda.deaths, live_kda.assists) != (k, d, a)
    {
        out.push(format!(
            "KDA: the game reported {}/{}/{}, the client reports {}/{}/{}",
            live_kda.kills, live_kda.deaths, live_kda.assists, k, d, a
        ));
    }
    out
}

fn outcome(win: bool) -> &'static str {
    if win { "a win" } else { "a loss" }
}

/// Gives the live capture's answers back to a rebuilt scoreboard: its
/// position, its trinket and its rune page.
///
/// **Position: the live value wins where both exist**, which is the rule `role` has
/// followed all along and states in `update_match_metadata`: Live Client Data
/// reports where we actually played, while the LCU's `timeline.lane`/`role` is
/// Riot inferring it afterwards from where time was spent. *The inference is a
/// fallback for a game the poller missed, never a correction.*
///
/// Filling only the gaps was not enough, and the failure is quiet rather than
/// obvious: an inference that confuses two lanes produces a *present but
/// wrong* position, the matchup then picks the enemy in the wrong lane, and
/// the row shows a plausible opponent who is not the one you played. An empty
/// matchup announces itself; a wrong one does not.
///
/// Our own entry is matched by `is_us` first, because Live Client Data names a
/// possessing Viego as the possessed champion (both `championName` and
/// `rawChampionName` change). Everyone else is matched on **team and champion
/// together**, because neither is unique alone:
/// a blind-pick game can have the same champion on both sides. A player the
/// old board cannot be matched to unambiguously keeps whatever the LCU gave —
/// the same refusal everything else here makes rather than attaching a
/// position to the wrong player.
///
/// Idempotent across re-runs. The carried value is written back into the
/// board, so a second patch reads it as the previous board's answer and keeps
/// it; the live position propagates rather than decaying to the inference.
///
/// **Trinket and runes: the live value only fills a gap.** Both sources read
/// the same slot and the same page, so neither is an inference and the LCU's
/// is not wrong where it exists; what the replace must not do is erase one
/// the LCU's document happens not to carry, which is the same quiet loss
/// positions suffered (#346).
///
/// **`role_item` is not carried at all.** The Live Client has no such slot,
/// so a live board never holds one to give back, and the LCU's value, or its
/// absence, is the only answer there is.
fn prefer_live_fields(db: &Db, recording_id: i64, players: &mut [ScoreboardPlayer]) {
    let Ok(Some(row)) = db.get_recording(recording_id) else {
        return;
    };
    let Some(previous) = row
        .scoreboard_json
        .as_deref()
        .and_then(|json| serde_json::from_str::<Scoreboard>(json).ok())
    else {
        return;
    };
    carry_live_fields(players, &previous.players);
}

/// `prefer_live_fields`' rule without the database: what a rebuilt board
/// takes from `previous`. Pure, and shared with the re-derivation from
/// archived documents (`derive`), so the two cannot merge differently.
pub(crate) fn carry_live_fields(players: &mut [ScoreboardPlayer], previous: &[ScoreboardPlayer]) {
    for player in players.iter_mut() {
        let Some(old) = previous_entry(player, previous) else {
            continue;
        };
        // Only when the older board actually knew. A live capture that never
        // saw a position must not erase an inference, which is the only thing
        // left at that point.
        if old.position.is_some() {
            player.position = old.position.clone();
        }
        if player.trinket.is_none() {
            player.trinket = old.trinket;
        }
        if player.runes.is_none() {
            player.runes = old.runes.clone();
        }
    }
}

/// The entry of `previous` that `player` is, if it can be told unambiguously.
///
/// Our own entry is matched by `is_us` on the same team first. Two or more
/// such entries is a refusal, with no fall-back to the champion name; none
/// means the older board never knew who we were, so the champion match applies.
/// Everyone else is matched on team and champion, and never takes an entry
/// marked `is_us`: our live entry carries the possessed champion's name, which
/// a teammate may share.
fn previous_entry<'a>(
    player: &ScoreboardPlayer,
    previous: &'a [ScoreboardPlayer],
) -> Option<&'a ScoreboardPlayer> {
    if player.is_us {
        let mut ours = previous
            .iter()
            .filter(|old| old.is_us && old.team == player.team);
        match (ours.next(), ours.next()) {
            (Some(old), None) => return Some(old),
            (Some(_), Some(_)) => return None,
            _ => {}
        }
    }
    let mut matches = previous.iter().filter(|old| {
        old.team == player.team && old.champion == player.champion && (player.is_us || !old.is_us)
    });
    // Exactly one, or nothing: an ambiguous match is not a match.
    match (matches.next(), matches.next()) {
        (Some(old), None) => Some(old),
        _ => None,
    }
}

/// Builds the LCU's version of a scoreboard and makes it the row's.
///
/// **The override in #127.** The live scoreboard is the only one that exists
/// during a game, but the LCU's is better the moment it does: champion *ids*
/// rather than display names — a transformed Gnar arrives as `Mega Gnar` on
/// the live path, which is not a champion — and settled numbers rather than
/// the last poll before the endpoint went away.
///
/// **Empty participants means write nothing.** `fetch_participants` returns
/// that when it could not find us in the document, and a scoreboard that
/// cannot say which half is ours renders with the teams inverted. That is
/// strictly worse than the live one it would have replaced, so the guard
/// matters more than the feature.
///
/// Best effort throughout, like the gold series beside it: a game the client
/// has no document for — a custom, a Practice Tool run — simply keeps the
/// scoreboard the live path wrote.
async fn write_scoreboard(
    db: &Db,
    client: &lcu::LcuHttpClient,
    lockfile: &lcu::LockfileInfo,
    recording_id: i64,
    game_id: i64,
) -> bool {
    // The archived end-of-game block, which the archive step keeps only when
    // it is this game's. Read from there, not fetched again, so the
    // re-derivation from the archive reads the same text.
    let eog = match db.get_document(recording_id, DocumentKind::Eog) {
        Ok(text) => text,
        Err(e) => {
            debug!(
                "match-summary",
                "no archived end-of-game block for {recording_id}: {e}"
            );
            None
        }
    };
    let participants = match lcu::fetch_participants(client, game_id, eog.as_deref()).await {
        Ok(participants) => participants,
        Err(e) => {
            debug!("match-summary", "no participants for game {game_id}: {e}");
            return false;
        }
    };
    if participants.is_empty() {
        return false;
    }

    let mut players = Vec::with_capacity(participants.len());
    for participant in &participants {
        players.push(scoreboard_player(client, lockfile, participant).await);
    }

    // **A field the LCU could not establish must not erase one the live
    // capture did** — the same rule `cs` already follows through this write,
    // applied to the thing that was quietly losing it.
    //
    // `position` comes from the end-of-game block's `detectedTeamPosition`
    // where it joins, and otherwise from Riot's `lane`/`role` pair, which is
    // an inference and is sometimes absent or a pair nothing recognises. Live
    // Client Data reports the position the game assigned, and it is the
    // better source. Replacing the whole scoreboard threw it away, and a row
    // with no positions has no lane opponent — so the matchup silently
    // emptied on every recording the deferred patch touched.
    prefer_live_fields(db, recording_id, &mut players);

    let us = participants.iter().find(|p| p.is_us);
    let scoreboard = Scoreboard {
        our_team: us.and_then(|p| p.team.clone()),
        our_runes: us.and_then(runes_of),
        players,
    };

    let json = match serde_json::to_string(&scoreboard) {
        Ok(json) => json,
        Err(e) => {
            warn!(
                "match-summary",
                "could not serialize a scoreboard for {recording_id}: {e}"
            );
            return false;
        }
    };
    match db.replace_scoreboard(recording_id, &json, us.and_then(|p| p.cs)) {
        Ok(written) => written,
        Err(e) => {
            warn!(
                "match-summary",
                "could not write a scoreboard for {recording_id}: {e}"
            );
            false
        }
    }
}

pub(crate) async fn scoreboard_player(
    client: &lcu::LcuHttpClient,
    lockfile: &lcu::LockfileInfo,
    participant: &lcu::ParticipantSummary,
) -> ScoreboardPlayer {
    // Best effort, like everywhere else this resolves a champion: a name it
    // cannot find costs one label, and the row draws the portrait from the
    // id-less name it does have elsewhere.
    let champion = lcu::champion_name(client, lockfile, participant.champion_id)
        .await
        .unwrap_or_default();
    board_player(participant, champion)
}

/// A participant as the scoreboard stores them, once their champion has a
/// name. Pure, and shared with the re-derivation from archived documents.
pub(crate) fn board_player(
    participant: &lcu::ParticipantSummary,
    champion: String,
) -> ScoreboardPlayer {
    ScoreboardPlayer {
        champion,
        team: participant.team.clone().unwrap_or_default(),
        is_us: participant.is_us,
        level: participant.level,
        kills: participant.kills,
        deaths: participant.deaths,
        assists: participant.assists,
        cs: participant.cs.unwrap_or(0),
        position: participant.position.clone(),
        items: participant.items.clone(),
        // Match history has ids where the live path had names. Both find
        // the art; neither is converted into the other, because that would
        // need the CDN in a path that otherwise only talks to the client.
        spells: Vec::new(),
        spell_ids: participant.spell_ids.clone(),
        trinket: participant.trinket,
        role_item: participant.role_item,
        runes: runes_of(participant),
    }
}

/// Archives a game's post-game documents against its recording (#349): the
/// match-history game, its timeline, the current summoner it is read as, and
/// the end-of-game block if the client's current one is this game's.
///
/// Each is fetched and kept as the text it arrived as, independently: one
/// the client cannot give costs that one. Returns how many were written.
///
/// The end-of-game block is the client's *latest* game, not a game by id, so
/// it is kept only when its `gameId` says it is this one. On the deferred
/// patch it usually is; on a later resume sweep it usually is not.
/// What `archive_lcu_documents` did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Archived {
    /// Documents written.
    pub written: usize,
    /// The client answered 404 for the match-history game: it does not have
    /// it, rather than failing to say.
    pub match_not_found: bool,
}

pub(crate) async fn archive_lcu_documents(
    db: &Db,
    client: &lcu::LcuHttpClient,
    lockfile: &lcu::LockfileInfo,
    recording_id: i64,
    game_id: i64,
    now_ms: i64,
) -> Archived {
    let fetches = [
        (
            DocumentKind::Summoner,
            "/lol-summoner/v1/current-summoner".to_string(),
        ),
        (
            DocumentKind::Match,
            format!("/lol-match-history/v1/games/{game_id}"),
        ),
        (
            DocumentKind::Timeline,
            format!("/lol-match-history/v1/game-timelines/{game_id}"),
        ),
        (
            DocumentKind::Eog,
            "/lol-end-of-game/v1/eog-stats-block".to_string(),
        ),
    ];
    let mut written = 0;
    let mut match_not_found = false;
    for (kind, path) in fetches {
        let text = match client.get_text(&path).await {
            Ok(text) => text,
            Err(e) => {
                match_not_found |= kind == DocumentKind::Match && e.is_not_found();
                debug!(
                    "documents",
                    "no {} document for game {game_id}: {e}",
                    kind.as_str()
                );
                continue;
            }
        };
        if kind == DocumentKind::Eog && !is_eog_for(&text, game_id) {
            debug!(
                "documents",
                "the end-of-game block is another game's; not kept for {game_id}"
            );
            continue;
        }
        match db.put_document(recording_id, kind, &text, now_ms) {
            Ok(true) => written += 1,
            Ok(false) => {}
            Err(e) => warn!(
                "documents",
                "could not archive the {} document: {e}",
                kind.as_str()
            ),
        }
    }
    if written > 0 {
        debug!(
            "documents",
            "archived {written} document(s) for recording {recording_id}"
        );
    }
    // The champion names too: the match document names champions by id, and
    // re-deriving it later must not need the client to read them (#349).
    if let Some(names) = lcu::champion_names(client, lockfile).await
        && let Err(e) = db.put_champion_names(&names)
    {
        warn!("documents", "could not keep the champion names: {e}");
    }
    Archived {
        written,
        match_not_found,
    }
}

/// Whether an end-of-game block is the one for `game_id`. Pure.
fn is_eog_for(text: &str, game_id: i64) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v.get("gameId").and_then(serde_json::Value::as_i64))
        == Some(game_id)
}

/// A participant's rune page, if match history said anything about it. A
/// page with no keystone is the shape of a response that did not carry
/// perks, not a game played without one. Called for every participant:
/// match history carries all ten pages.
pub(crate) fn runes_of(participant: &lcu::ParticipantSummary) -> Option<ScoreboardRunes> {
    Some(ScoreboardRunes {
        keystone_id: participant.keystone_id?,
        keystone: String::new(),
        primary_tree_id: participant.primary_tree_id.unwrap_or(0),
        secondary_tree_id: participant.secondary_tree_id.unwrap_or(0),
    })
}

/// How far back a resume sweep will look.
///
/// Generous against the failure it exists for — the real window is the
/// minute between a game ending and its patch landing — and short enough
/// that the sweep never grows a tail of games the client has forgotten.
pub const RESUME_WINDOW: Duration = Duration::from_secs(48 * 60 * 60);

/// Wall clock, in one place, so the pure rule above stays pure.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// How soon after a game a rank reading still describes *that game*.
///
/// **The one rule that keeps `tier` honest**, and it is about time rather
/// than about which code path asked. The live patch runs seconds after a
/// finalize, so it is always inside this. The resume sweep looks back
/// `RESUME_WINDOW` — two days — and a rank read then is the rank held now,
/// which for a game played yesterday is simply a different number.
///
/// Expressing it as a freshness window rather than "only the live path may
/// write it" means a third caller cannot get it wrong by existing. Five
/// minutes is comfortably longer than the patch's own sixty-second ceiling
/// and comfortably shorter than another ranked game.
pub const RANK_FRESHNESS: Duration = Duration::from_secs(5 * 60);

/// Whether a rank read now would still describe a game that ended then.
///
/// Pure, because the rule is the whole of the decision and a clock read
/// inside it would put it beyond a test.
pub fn rank_still_describes(game_ended_at_ms: i64, now_ms: i64) -> bool {
    let age = now_ms.saturating_sub(game_ended_at_ms);
    (0..=RANK_FRESHNESS.as_millis() as i64).contains(&age)
}

/// Finishes the patches an app exit interrupted.
///
/// **Single-shot, not the retry schedule.** `patch` retries because it runs
/// seconds after a game ends, when the client is still assembling the
/// result. By the time this runs the game is minutes or hours old: the LCU
/// either has it or never will, and waiting sixty seconds per recording to
/// re-learn that would make a client restart cost minutes of pointless
/// requests.
///
/// Returns the recordings it completed, so the caller knows whether to tell
/// the frontend anything, and which uploads' review data (scoreboard and gold
/// curve) may have changed.
pub async fn resume_pending(db: &Db, lockfile: &lcu::LockfileInfo, now_ms: i64) -> Vec<i64> {
    let since = now_ms - RESUME_WINDOW.as_millis() as i64;
    let pending = match db.recordings_awaiting_summary(since) {
        Ok(pending) => pending,
        Err(e) => {
            warn!(
                "match-summary",
                "could not look for unfinished patches: {e}"
            );
            return Vec::new();
        }
    };
    if pending.is_empty() {
        return Vec::new();
    }

    let client = match lcu::LcuHttpClient::new(lockfile) {
        Ok(client) => client,
        Err(e) => {
            warn!(
                "match-summary",
                "could not build an LCU client to resume: {e}"
            );
            return Vec::new();
        }
    };

    info!(
        "match-summary",
        "resuming {} unfinished patch(es)",
        pending.len()
    );
    let mut completed = Vec::new();
    for (recording_id, game_id) in pending {
        if resume_one(db, &client, lockfile, recording_id, game_id, now_ms).await {
            completed.push(recording_id);
        }
        // A summary the first pass left `failed` is `done` once the row is
        // complete. Any other state is left as it is.
        match db.complete_failed_summary(recording_id) {
            Ok(true) => debug!(
                "match-summary",
                "recording {recording_id}: summary is now done"
            ),
            Ok(false) => {}
            Err(e) => warn!(
                "match-summary",
                "could not record recording {recording_id}'s summary: {e}"
            ),
        }
    }
    completed
}

/// One recording's resume attempt, single-shot. Whether it landed.
async fn resume_one(
    db: &Db,
    client: &lcu::LcuHttpClient,
    lockfile: &lcu::LockfileInfo,
    recording_id: i64,
    game_id: i64,
    now_ms: i64,
) -> bool {
    // `is_custom: false` — the flag exists to skip a match-history
    // request that a custom game will always 404, and nothing on the row
    // records it. Being wrong costs one request that fails immediately,
    // which is why this is a guess worth making rather than a column.
    let summary = match lcu::fetch_match_summary(client, game_id, false).await {
        Ok(summary) => summary,
        Err(e) => {
            debug!("match-summary", "still nothing for game {game_id}: {e}");
            return false;
        }
    };

    let champion = match summary.champion_id {
        Some(id) => lcu::champion_name(client, lockfile, id).await,
        None => None,
    };

    // The gold series first, matching `patch`: it is the slower half and
    // the caller only learns "something changed" once.
    archive_lcu_documents(db, client, lockfile, recording_id, game_id, now_ms).await;
    write_gold_series(db, client, recording_id, game_id).await;
    write_scoreboard(db, client, lockfile, recording_id, game_id).await;

    match db.update_match_metadata(recording_id, &to_metadata(&summary, champion)) {
        Ok(0) => false,
        Ok(_) => {
            info!(
                "match-summary",
                "resumed recording {recording_id} from game {game_id}"
            );
            true
        }
        Err(e) => {
            warn!(
                "match-summary",
                "could not resume recording {recording_id}: {e}"
            );
            false
        }
    }
}

/// Fetches the summary for `request.game_id`, retrying on the schedule
/// above, and patches the recording's row with it.
///
/// Returns whether a patch actually landed, so the caller knows whether
/// telling the frontend the library changed would say anything.
pub async fn patch(db: &Db, request: &SummaryRequest) -> bool {
    let client = match lcu::LcuHttpClient::new(&request.lockfile) {
        Ok(client) => client,
        Err(e) => {
            warn!("match-summary", "could not build an LCU client: {e}");
            return false;
        }
    };

    let mut attempt = 0;
    let summary = loop {
        match lcu::fetch_match_summary(&client, request.game_id, request.is_custom).await {
            Ok(summary) => break summary,
            Err(e) => {
                if !worth_retrying(&e) {
                    warn!(
                        "match-summary",
                        "giving up on game {}: {e}", request.game_id
                    );
                    return false;
                }
                match next_delay(attempt) {
                    Some(delay) => {
                        tokio::time::sleep(delay).await;
                        attempt += 1;
                    }
                    // Out of attempts. Silent on purpose: the row already
                    // carries what the live client saw, and the backfill
                    // pass exists to sweep these up later.
                    None => return false,
                }
            }
        }
    };

    // Last, and best effort. A name is worth less than the outcome and the
    // queue id sitting beside it in the same row, so a lookup that fails
    // resolves to `None` and the rest of the patch lands regardless. The
    // common case never gets here at all: `champion_id` is only set on a
    // summary because the LCU answered, and the column it would fill is
    // usually already holding what Live Client Data wrote during the game.
    let champion = match summary.champion_id {
        Some(id) => lcu::champion_name(&client, &request.lockfile, id).await,
        None => None,
    };

    // An id cannot be possessed. Live Client Data reports a possessed Viego
    // as whoever he possessed, so a game that ended mid-possession wrote the
    // wrong champion during the game; the id the LCU answers with is right.
    // Safe where the live name was already right, because the resolver
    // produces the same display name it does.
    //
    // Only here, never in the backfill: this path knows the game by an exact
    // id, and one that matched on the clock does not.
    if let Some(name) = champion.as_deref() {
        match db.correct_champion(request.recording_id, name) {
            Ok(true) => debug!(
                "match-summary",
                "recording {} champion set from the client's id: {name}", request.recording_id
            ),
            Ok(false) => {}
            Err(e) => warn!("match-summary", "could not correct the champion: {e}"),
        }
    }

    for note in disagreements(&request.live, &summary) {
        eprintln!(
            "[match-summary] game {} disagrees with what was recorded live — {note}. \
             The most likely cause is the wrong game being matched.",
            request.game_id
        );
    }

    // The rank this game was played at, while the reading still describes
    // it. Best effort and last of the optional halves: a missing rank costs
    // the row one line, and a wrong one is a claim about somebody's climb.
    write_ranked_standing(db, &client, request, now_ms()).await;

    // Before the metadata write, because it is the slower half and the
    // caller only learns "something changed" once. Its own failures are
    // logged and swallowed: a game with no timeline still has a name, an
    // outcome and a queue, and those are worth more than a curve.
    // The raw documents, before anything is derived from them, so every
    // field the client has for this game is kept even where nothing here
    // reads it yet (#349). Best effort, like the halves below it.
    archive_lcu_documents(
        db,
        &client,
        &request.lockfile,
        request.recording_id,
        request.game_id,
        now_ms(),
    )
    .await;
    write_gold_series(db, &client, request.recording_id, request.game_id).await;
    // The LCU's scoreboard replaces the live one (#127). Champion *ids*
    // rather than display names, and settled numbers rather than the last
    // poll before the endpoint went away. Safe to overwrite here and not in
    // the backfill: this path knows the game id exactly, from the gameflow
    // session, so there is no chance of writing the wrong game's board.
    write_scoreboard(
        db,
        &client,
        &request.lockfile,
        request.recording_id,
        request.game_id,
    )
    .await;

    match db.update_match_metadata(request.recording_id, &to_metadata(&summary, champion)) {
        // The row was deleted between the finalize and now — retention
        // runs during the same finalize, and the user can delete a card at
        // any point. Nothing went wrong; there is just nothing to say.
        Ok(0) => false,
        Ok(_) => {
            info!(
                "match-summary",
                "patched recording {} from game {}", request.recording_id, request.game_id
            );
            true
        }
        Err(e) => {
            warn!(
                "match-summary",
                "could not patch recording {}: {e}", request.recording_id
            );
            false
        }
    }
}

/// Records the rank a game was played at, when the reading is still about it.
///
/// **Three ways it declines**, and each leaves the columns NULL rather than
/// writing a guess:
///
/// - The queue has no ladder. Normals, ARAM and customs have no rank to read,
///   and `queue_type_for` is the only place that decision is made.
/// - The reading is no longer fresh (`rank_still_describes`). A resumed patch
///   runs against a game hours old, and the client only ever reports the rank
///   held *now*.
/// - The player is unranked in that queue, which arrives as the `""`/`"NA"`
///   sentinels and is normalised to absence by `standing`.
///
/// Fill-only at the database, so a later, staler answer cannot overwrite the
/// one taken closest to the game.
async fn write_ranked_standing(
    db: &Db,
    client: &lcu::LcuHttpClient,
    request: &SummaryRequest,
    now_ms: i64,
) -> bool {
    let Some(queue_id) = request.queue_id else {
        return false;
    };
    let Some(queue_type) = lcu::ranked::queue_type_for(queue_id) else {
        return false;
    };
    if !rank_still_describes(request.game_ended_at_ms, now_ms) {
        debug!(
            "match-summary",
            "not reading a rank for recording {}: the game is older than the reading would describe",
            request.recording_id
        );
        return false;
    }

    let stats: lcu::ranked::RankedStats =
        match client.get_json("/lol-ranked/v1/current-ranked-stats").await {
            Ok(stats) => stats,
            Err(e) => {
                warn!("match-summary", "could not read the ranked standing: {e}");
                return false;
            }
        };
    let Some(standing) = stats.standing(queue_type) else {
        info!(
            "match-summary",
            "no standing in {queue_type} — unranked, or placements"
        );
        return false;
    };

    // Measured only when the app was there for both ends. Every refusal
    // inside `lp_delta` is a case where a number would have been *wrong*
    // rather than merely unknown, so `None` here is a claim rather than a
    // shrug.
    let delta = request
        .standing_before
        .as_ref()
        .and_then(|before| lcu::ranked::lp_delta(before, &standing));

    match db.fill_ranked(
        request.recording_id,
        &standing.tier,
        standing.division.as_deref(),
        standing.league_points,
        request.standing_before.as_ref().map(|b| b.league_points),
        delta,
    ) {
        Ok(true) => {
            info!(
                "match-summary",
                "recording {} was played at {} {} ({} LP){}",
                request.recording_id,
                standing.tier,
                standing.division.as_deref().unwrap_or(""),
                standing.league_points,
                match delta {
                    Some(d) => format!(", {d:+} LP"),
                    None => String::new(),
                }
            );
            true
        }
        // Already holds one, which is the better answer: it was taken closer
        // to the game than this one.
        Ok(false) => false,
        Err(e) => {
            warn!("match-summary", "could not write the ranked standing: {e}");
            false
        }
    }
}

/// Adds the gold curve, from Riot's own per-participant accounting.
///
/// Best effort throughout. Every early return here is a recording that
/// keeps its kill and CS curves and simply has no gold line, which the
/// review view renders as "no gold data" — never as a flat zero, because
/// zero on that chart means "you were even" and that reading is the entire
/// reason the old estimate had to go (`lcu::timeline`).
///
/// **Custom and practice games end here**, at the empty series: they never
/// reach match history, so there is no timeline to ask for.
pub(crate) async fn write_gold_series(
    db: &Db,
    client: &lcu::LcuHttpClient,
    recording_id: i64,
    game_id: i64,
) -> bool {
    let offset = match db.sample_alignment_offset(recording_id) {
        Ok(Some(offset)) => offset,
        // No samples at all — the live poller never came up. There is no
        // alignment to place frames through, and a guessed one would draw
        // the right curve at the wrong times.
        Ok(None) => return false,
        Err(e) => {
            warn!(
                "match-summary",
                "no alignment for recording {}: {e}", recording_id
            );
            return false;
        }
    };

    let sides = match lcu::fetch_sides(client, game_id).await {
        Ok(sides) => sides,
        Err(e) => {
            warn!(
                "match-summary",
                "could not tell the sides apart for game {}: {e}", game_id
            );
            return false;
        }
    };

    let points = match lcu::fetch_gold_series(client, &sides, game_id).await {
        Ok(points) => points,
        Err(e) => {
            warn!(
                "match-summary",
                "no gold timeline for game {}: {e}", game_id
            );
            return false;
        }
    };
    if points.is_empty() {
        return false;
    }

    let samples: Vec<NewSample> = place_gold_frames(&points, offset)
        .into_iter()
        .map(|p| NewSample {
            game_time_s: p.game_time_s,
            video_time_s: p.video_time_s,
            our_team: sides.our_team.clone(),
            gold_diff: Some(p.gold_diff),
            ..Default::default()
        })
        .collect();

    match db.replace_gold_samples(recording_id, &samples) {
        Ok(()) => {
            info!(
                "match-summary",
                "wrote {} gold points for recording {}",
                samples.len(),
                recording_id
            );
            true
        }
        Err(e) => {
            warn!(
                "match-summary",
                "could not write the gold series for recording {}: {e}", recording_id
            );
            false
        }
    }
}

/// One gold frame, placed on the video's clock.
#[derive(Debug, Clone, PartialEq)]
struct PlacedGold {
    game_time_s: f64,
    video_time_s: f64,
    gold_diff: f64,
}

/// Places the match timeline's per-minute frames on the video, through the
/// recording's alignment `offset` (video time minus game time).
///
/// Every frame inside the video is kept as it is. A frame from before the
/// recording started is outside the video and is not kept, **but it is not
/// ignored either** (#292): the recording starts when Live Client Data first
/// answers, a fraction of a second after the game clock does, so the offset
/// is always slightly negative and the 0:00 frame always lands just before
/// the video. Dropping it left the chart nothing to draw until the 1:00
/// frame. So when there is a frame on each side of the start, a point is
/// added at video time 0, its gold interpolated linearly between the two,
/// and its game time the one the video starts at. The same rule covers a
/// recording that starts mid-game (#198): the two frames either side of
/// its start are whichever minutes those are.
///
/// Nothing is added when a frame lands exactly on 0, since that frame is the
/// start already, or when no frame precedes the start, since there is then
/// nothing to interpolate *from* and extending the first value backwards
/// would be a number Riot never sent. Frames after the video's end are kept,
/// as they always were: the chart maps times through the viewing window and
/// Riot's last frame is the game's end, which the recording outlives.
///
/// `points` is sorted by game time, which `lcu::timeline::gold_series`
/// guarantees. The new point's `video_time_s - game_time_s` is `offset`
/// exactly, which matters because `Db::sample_alignment_offset` recovers the
/// offset from the earliest sample, and a rerun must find the same one.
fn place_gold_frames(points: &[GoldPoint], offset: f64) -> Vec<PlacedGold> {
    let first_inside = points.partition_point(|p| p.game_time_s + offset < 0.0);
    let mut placed = Vec::with_capacity(points.len() - first_inside + 1);

    if first_inside > 0
        && let Some(after) = points.get(first_inside)
    {
        let before = &points[first_inside - 1];
        let start = -offset;
        if after.game_time_s > start {
            let span = after.game_time_s - before.game_time_s;
            let fraction = (start - before.game_time_s) / span;
            placed.push(PlacedGold {
                game_time_s: start,
                video_time_s: 0.0,
                gold_diff: before.gold_diff + fraction * (after.gold_diff - before.gold_diff),
            });
        }
    }

    placed.extend(points[first_inside..].iter().map(|p| PlacedGold {
        game_time_s: p.game_time_s,
        video_time_s: p.game_time_s + offset,
        gold_diff: p.gold_diff,
    }));
    placed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::NewRecording;
    use crate::live_client::Kda;

    // --- placing the gold frames (#292) -----------------------------------

    fn frames(points: &[(f64, f64)]) -> Vec<GoldPoint> {
        points
            .iter()
            .map(|&(game_time_s, gold_diff)| GoldPoint {
                game_time_s,
                gold_diff,
            })
            .collect()
    }

    fn placed(game_time_s: f64, video_time_s: f64, gold_diff: f64) -> PlacedGold {
        PlacedGold {
            game_time_s,
            video_time_s,
            gold_diff,
        }
    }

    /// The recording from the issue: capture began 0.393 s after the game
    /// clock, so the 0:00 frame lands before the video. It used to be
    /// dropped and the curve began at 1:00; now the curve begins at 0.
    #[test]
    fn the_frame_before_the_start_becomes_a_point_at_zero() {
        let offset = -0.393;
        let got = place_gold_frames(
            &frames(&[(0.0, 0.0), (60.0, 132.0), (120.0, 400.0)]),
            offset,
        );
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].video_time_s, 0.0);
        assert_eq!(got[0].game_time_s, 0.393);
        assert!((got[0].gold_diff - 132.0 * 0.393 / 60.0).abs() < 1e-9);
        // The alignment survives: a rerun recovers the same offset from
        // the earliest sample.
        assert_eq!(got[0].video_time_s - got[0].game_time_s, offset);
        assert_eq!(got[1], placed(60.0, 60.0 + offset, 132.0));
        assert_eq!(got[2], placed(120.0, 120.0 + offset, 400.0));
    }

    #[test]
    fn a_frame_exactly_at_the_start_is_used_and_nothing_is_added() {
        let got = place_gold_frames(&frames(&[(0.0, 50.0), (60.0, 100.0)]), -60.0);
        assert_eq!(got, vec![placed(60.0, 0.0, 100.0)]);

        let got = place_gold_frames(&frames(&[(0.0, 0.0), (60.0, 100.0)]), 0.0);
        assert_eq!(got, vec![placed(0.0, 0.0, 0.0), placed(60.0, 60.0, 100.0)]);
    }

    /// Nothing to interpolate from, and carrying the first value backwards
    /// would be a number Riot never sent.
    #[test]
    fn no_frame_before_the_start_adds_nothing() {
        let got = place_gold_frames(&frames(&[(0.0, 0.0), (60.0, 100.0)]), 2.0);
        assert_eq!(got, vec![placed(0.0, 2.0, 0.0), placed(60.0, 62.0, 100.0)]);
    }

    /// #198's mid-game start: the video begins at game 150 s, between the
    /// 2:00 and 3:00 frames, and every earlier frame stays out.
    #[test]
    fn a_mid_game_start_interpolates_between_the_frames_either_side() {
        let got = place_gold_frames(
            &frames(&[
                (0.0, 0.0),
                (60.0, 500.0),
                (120.0, 1000.0),
                (180.0, -200.0),
                (240.0, 300.0),
            ]),
            -150.0,
        );
        assert_eq!(
            got,
            vec![
                placed(150.0, 0.0, 400.0),
                placed(180.0, 30.0, -200.0),
                placed(240.0, 90.0, 300.0),
            ]
        );
    }

    #[test]
    fn an_empty_series_places_nothing() {
        assert!(place_gold_frames(&[], -0.393).is_empty());
    }

    /// One frame has no neighbour to interpolate with: kept if it is in the
    /// video, and not otherwise.
    #[test]
    fn a_single_frame_is_kept_only_inside_the_video() {
        assert_eq!(
            place_gold_frames(&frames(&[(60.0, 100.0)]), -0.393),
            vec![placed(60.0, 60.0 - 0.393, 100.0)]
        );
        assert!(place_gold_frames(&frames(&[(0.0, 0.0)]), -0.393).is_empty());
    }

    /// Frames after the video's end are not trimmed, as before this change.
    #[test]
    fn frames_after_the_end_are_kept() {
        let got = place_gold_frames(&frames(&[(0.0, 0.0), (60.0, 100.0), (90.5, 50.0)]), -0.5);
        assert_eq!(got.last(), Some(&placed(90.5, 90.0, 50.0)));
    }

    // --- the schedule -----------------------------------------------------

    #[test]
    fn the_schedule_starts_tight_and_then_flattens() {
        assert_eq!(next_delay(0), Some(Duration::from_secs(2)));
        assert_eq!(next_delay(1), Some(Duration::from_secs(4)));
        assert_eq!(next_delay(2), Some(Duration::from_secs(8)));
        assert_eq!(next_delay(3), Some(Duration::from_secs(15)));
    }

    /// The point of a schedule rather than a loop: it has to stop. A
    /// retry that never terminates is a task per game, forever, on a
    /// process the user leaves running all evening.
    #[test]
    fn the_schedule_terminates() {
        assert_eq!(next_delay(6), None);
        assert_eq!(next_delay(1000), None);
    }

    #[test]
    fn the_whole_schedule_is_about_a_minute() {
        let total: u64 = (0..).map_while(next_delay).map(|d| d.as_secs()).sum();
        assert_eq!(total, 59);
    }

    // --- transient vs hopeless -------------------------------------------

    /// The normal answer in the seconds after a game ends.
    #[test]
    fn a_404_is_the_stats_not_being_written_yet() {
        assert!(status_is_transient(Some(404)));
        assert!(status_is_transient(Some(204)));
        assert!(status_is_transient(Some(503)));
    }

    /// Retrying these for a minute achieves nothing but load on a client
    /// the user is trying to play on.
    #[test]
    fn an_auth_failure_or_a_dead_client_stops_immediately() {
        assert!(!status_is_transient(Some(401)));
        assert!(!status_is_transient(Some(403)));
        assert!(!status_is_transient(Some(400)));
        assert!(
            !status_is_transient(None),
            "no response at all: the client is gone"
        );
    }

    #[test]
    fn a_participant_we_cannot_find_yet_is_worth_another_look() {
        assert!(worth_retrying(&MatchDataError::ParticipantNotFound(555)));
        assert!(worth_retrying(&MatchDataError::NotReady(555)));
    }

    #[test]
    fn a_body_we_cannot_parse_is_never_going_to_parse() {
        let json = serde_json::from_str::<i32>("not a number").unwrap_err();
        assert!(!worth_retrying(&MatchDataError::Client(json.into())));
    }

    // --- summary → columns ------------------------------------------------

    /// The id on the summary is never the thing written — the resolved
    /// name is, and only if the asset store had one. An id that resolved
    /// to nothing has to leave the column alone rather than fall back to
    /// something id-shaped.
    #[test]
    fn an_unresolved_champion_id_writes_no_champion() {
        let meta = to_metadata(
            &MatchSummary {
                champion_id: Some(62),
                queue_id: Some(420),
                ..Default::default()
            },
            None,
        );
        assert_eq!(meta.champion, None);
        assert_eq!(meta.queue, Some(420));
    }

    #[test]
    fn a_resolved_name_is_the_one_that_gets_written() {
        let meta = to_metadata(
            &MatchSummary {
                champion_id: Some(62),
                ..Default::default()
            },
            Some("Wukong".into()),
        );
        assert_eq!(meta.champion.as_deref(), Some("Wukong"));
    }

    #[test]
    fn every_column_the_lcu_answers_for_is_carried_across() {
        let meta = to_metadata(
            &MatchSummary {
                game_id: Some(555),
                queue_id: Some(420),
                champion_id: Some(62),
                win: Some(true),
                kills: Some(7),
                deaths: Some(2),
                assists: Some(5),
                role: Some("Middle".into()),
                patch: Some("15.3.412.9873".into()),
                platform: Some("OC1".into()),
            },
            None,
        );

        assert_eq!(
            meta,
            MatchMetadata {
                game_id: Some(555),
                queue: Some(420),
                role: Some("Middle".into()),
                patch: Some("15.3.412.9873".into()),
                win: Some(true),
                kda_k: Some(7),
                kda_d: Some(2),
                kda_a: Some(5),
                champion: None,
                platform: Some("OC1".into()),
            }
        );
    }

    // --- disagreement -----------------------------------------------------

    fn live(win: Option<bool>, kda: Option<Kda>) -> LiveSummary {
        LiveSummary {
            champion: Some("Ahri".into()),
            kda,
            game_mode: Some("CLASSIC".into()),
            win,
            role: Some("Middle".into()),
            viego: false,
            skin: None,
        }
    }

    #[test]
    fn two_views_of_the_same_game_agree_and_say_nothing() {
        let summary = MatchSummary {
            win: Some(true),
            kills: Some(7),
            deaths: Some(2),
            assists: Some(5),
            ..Default::default()
        };
        let kda = Kda {
            kills: 7,
            deaths: 2,
            assists: 5,
        };
        assert!(disagreements(&live(Some(true), Some(kda)), &summary).is_empty());
    }

    /// The signal that matters: the two sources cannot legitimately
    /// disagree about who won, so if they do, the wrong game was matched.
    #[test]
    fn a_contradicted_outcome_is_reported() {
        let summary = MatchSummary {
            win: Some(false),
            ..Default::default()
        };
        let notes = disagreements(&live(Some(true), None), &summary);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("a win"), "{}", notes[0]);
        assert!(notes[0].contains("a loss"), "{}", notes[0]);
    }

    #[test]
    fn a_contradicted_kda_is_reported() {
        let summary = MatchSummary {
            kills: Some(1),
            deaths: Some(9),
            assists: Some(0),
            ..Default::default()
        };
        let kda = Kda {
            kills: 7,
            deaths: 2,
            assists: 5,
        };
        let notes = disagreements(&live(None, Some(kda)), &summary);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("7/2/5"), "{}", notes[0]);
        assert!(notes[0].contains("1/9/0"), "{}", notes[0]);
    }

    /// A field only one side established is not a disagreement. Most
    /// recordings are this case — Practice Tool never reaches the LCU, and
    /// a game whose poller never came up has no live values at all.
    #[test]
    fn a_field_only_one_source_knows_is_not_a_disagreement() {
        let summary = MatchSummary {
            win: Some(true),
            kills: Some(7),
            ..Default::default()
        };
        assert!(disagreements(&live(None, None), &summary).is_empty());
        assert!(disagreements(&live(Some(true), None), &MatchSummary::default()).is_empty());
    }

    // --- the write --------------------------------------------------------

    /// End to end over the pure half plus the DB write, which is
    /// everything in this module except the HTTP call itself.
    #[test]
    fn a_patched_row_gains_the_lcu_columns_and_keeps_the_live_ones() {
        let db = Db::open_temporary().unwrap();
        let id = db
            .insert_recording(&NewRecording {
                path: "/game.mp4".into(),
                started_at: 1,
                champion: Some("Ahri".into()),
                win: Some(true),
                pinned: true,
                ..Default::default()
            })
            .unwrap();

        // Deliberately handed a *different* name than the row already
        // holds: the live path's value wins, so a lookup that disagreed
        // must not be able to rewrite it.
        let meta = to_metadata(
            &MatchSummary {
                game_id: Some(555),
                queue_id: Some(420),
                champion_id: Some(103),
                win: Some(true),
                role: Some("Middle".into()),
                patch: Some("15.3.412.9873".into()),
                ..Default::default()
            },
            Some("Wukong".into()),
        );
        assert_eq!(db.update_match_metadata(id, &meta).unwrap(), 1);

        let row = db.get_recording(id).unwrap().unwrap();
        assert_eq!(row.queue, Some(420));
        assert_eq!(row.role.as_deref(), Some("Middle"));
        assert_eq!(row.champion.as_deref(), Some("Ahri"));
        assert!(row.pinned);
    }

    // --- the rank freshness rule ------------------------------------

    const MIN: i64 = 60 * 1000;

    /// The live patch: seconds after a finalize, comfortably inside.
    #[test]
    fn a_rank_read_right_after_the_game_describes_it() {
        assert!(rank_still_describes(0, 0));
        assert!(rank_still_describes(0, 30 * 1000));
        assert!(rank_still_describes(0, RANK_FRESHNESS.as_millis() as i64));
    }

    /// The resume sweep, which looks back two days. A rank read then is the
    /// rank held *now*, and for yesterday's game that is a different number
    /// — the exact stale-label failure #56 refuses.
    #[test]
    fn a_rank_read_long_after_the_game_does_not() {
        assert!(!rank_still_describes(0, 6 * MIN));
        assert!(!rank_still_describes(0, 48 * 60 * MIN));
        assert!(
            !rank_still_describes(0, RESUME_WINDOW.as_millis() as i64),
            "the whole resume window must fall outside"
        );
    }

    /// A clock that has gone backwards is not a licence to write. Negative
    /// age means the two readings disagree about when now is, and a rank is
    /// not worth trusting a broken clock for.
    #[test]
    fn a_reading_from_before_the_game_is_refused() {
        assert!(!rank_still_describes(10 * MIN, 0));
    }

    /// The rule is about elapsed time, not about which caller asked — so a
    /// third caller cannot get it wrong by existing.
    #[test]
    fn the_rule_is_the_same_whoever_asks() {
        let ended = 1_700_000_000_000;
        for now in [ended, ended + MIN, ended + 5 * MIN] {
            assert!(rank_still_describes(ended, now));
        }
        for now in [ended + 5 * MIN + 1, ended + 60 * MIN] {
            assert!(!rank_still_describes(ended, now));
        }
    }

    // --- positions surviving the LCU rebuild -------------------------

    /// A row carrying a scoreboard, which is what the rebuild replaces.
    fn a_row_with_scoreboard(db: &Db, players: &[ScoreboardPlayer]) -> i64 {
        let id = db
            .insert_recording(&crate::db::NewRecording {
                path: "/a.mp4".into(),
                started_at: 1,
                ..Default::default()
            })
            .unwrap();
        let board = Scoreboard {
            our_team: Some("ORDER".into()),
            our_runes: None,
            players: players.to_vec(),
        };
        db.replace_scoreboard(id, &serde_json::to_string(&board).unwrap(), None)
            .unwrap();
        id
    }

    fn board_player(champion: &str, team: &str, position: Option<&str>) -> ScoreboardPlayer {
        ScoreboardPlayer {
            champion: champion.into(),
            team: team.into(),
            position: position.map(str::to_string),
            ..Default::default()
        }
    }

    fn us(champion: &str, team: &str, position: Option<&str>) -> ScoreboardPlayer {
        ScoreboardPlayer {
            is_us: true,
            ..board_player(champion, team, position)
        }
    }

    #[test]
    fn a_possessing_viego_keeps_his_live_position() {
        let live = vec![
            us("Taliyah", "ORDER", Some("Jungle")),
            board_player("Gangplank", "ORDER", Some("Top")),
            board_player("Taliyah", "CHAOS", Some("Middle")),
        ];
        let mut rebuilt = vec![
            us("Viego", "ORDER", None),
            board_player("Gangplank", "ORDER", None),
            board_player("Taliyah", "CHAOS", None),
        ];
        carry_live_fields(&mut rebuilt, &live);
        assert_eq!(rebuilt[0].position.as_deref(), Some("Jungle"));
        assert_eq!(rebuilt[1].position.as_deref(), Some("Top"));
        assert_eq!(rebuilt[2].position.as_deref(), Some("Middle"));

        // A second run reads the rebuilt board as the previous one.
        let mut again = vec![
            us("Viego", "ORDER", None),
            board_player("Gangplank", "ORDER", None),
            board_player("Taliyah", "CHAOS", None),
        ];
        carry_live_fields(&mut again, &rebuilt);
        assert_eq!(again[0].position.as_deref(), Some("Jungle"));
        assert_eq!(again[1].position.as_deref(), Some("Top"));
        assert_eq!(again[2].position.as_deref(), Some("Middle"));
    }

    #[test]
    fn a_blind_pick_teammate_named_like_the_possession_keeps_theirs() {
        let live = vec![
            us("Taliyah", "ORDER", Some("Jungle")),
            board_player("Taliyah", "ORDER", Some("Support")),
            board_player("Taliyah", "CHAOS", Some("Middle")),
        ];
        let mut rebuilt = vec![
            us("Viego", "ORDER", None),
            board_player("Taliyah", "ORDER", None),
            board_player("Taliyah", "CHAOS", None),
        ];
        carry_live_fields(&mut rebuilt, &live);
        assert_eq!(rebuilt[0].position.as_deref(), Some("Jungle"));
        assert_eq!(rebuilt[1].position.as_deref(), Some("Support"));
        assert_eq!(rebuilt[2].position.as_deref(), Some("Middle"));
    }

    #[test]
    fn two_entries_marked_us_carry_nothing() {
        let live = vec![
            us("Taliyah", "ORDER", Some("Jungle")),
            us("Viego", "ORDER", Some("Top")),
        ];
        let mut rebuilt = vec![us("Viego", "ORDER", None)];
        carry_live_fields(&mut rebuilt, &live);
        assert_eq!(rebuilt[0].position, None);
    }

    /// A previous board that never knew who we were still gives us our
    /// entry by team and champion.
    #[test]
    fn with_no_previous_entry_marked_us_we_match_on_champion() {
        let live = vec![
            board_player("Viego", "ORDER", Some("Jungle")),
            board_player("Gangplank", "ORDER", Some("Top")),
        ];
        let mut rebuilt = vec![
            us("Viego", "ORDER", None),
            board_player("Gangplank", "ORDER", None),
        ];
        carry_live_fields(&mut rebuilt, &live);
        assert_eq!(rebuilt[0].position.as_deref(), Some("Jungle"));
        assert_eq!(rebuilt[1].position.as_deref(), Some("Top"));
    }

    /// **The matchup bug.** The LCU rebuild takes `position` from Riot's
    /// `lane`/`role` inference, which is sometimes absent — and replacing the
    /// whole scoreboard then threw away the positions the live capture had,
    /// leaving every patched recording with no lane opponent.
    #[test]
    fn a_position_the_lcu_lacks_is_kept_from_the_live_capture() {
        let db = Db::open_temporary().unwrap();
        let id = a_row_with_scoreboard(
            &db,
            &[
                board_player("Viego", "ORDER", Some("Jungle")),
                board_player("Vi", "CHAOS", Some("Jungle")),
            ],
        );

        let mut rebuilt = vec![
            board_player("Viego", "ORDER", None),
            board_player("Vi", "CHAOS", None),
        ];
        prefer_live_fields(&db, id, &mut rebuilt);

        assert_eq!(rebuilt[0].position.as_deref(), Some("Jungle"));
        assert_eq!(rebuilt[1].position.as_deref(), Some("Jungle"));
    }

    /// **The live capture wins where both know.** Filling only the gaps left
    /// the quieter half of the bug in place: Riot's inference can produce a
    /// *present but wrong* position, the matchup then picks the enemy in the
    /// wrong lane, and the row shows a plausible opponent who is not the one
    /// you played. An empty matchup announces itself; a wrong one does not.
    ///
    /// This is the rule `role` already follows — the inference is a fallback
    /// for a game the poller missed, never a correction.
    #[test]
    fn the_live_position_wins_over_the_lcus_inference() {
        let db = Db::open_temporary().unwrap();
        let id = a_row_with_scoreboard(&db, &[board_player("Viego", "ORDER", Some("Jungle"))]);

        let mut rebuilt = vec![board_player("Viego", "ORDER", Some("Top"))];
        prefer_live_fields(&db, id, &mut rebuilt);
        assert_eq!(rebuilt[0].position.as_deref(), Some("Jungle"));
    }

    /// The other direction still holds: a live capture that never saw a
    /// position must not erase the inference, which is all there is then.
    #[test]
    fn an_inference_survives_a_live_capture_that_knew_nothing() {
        let db = Db::open_temporary().unwrap();
        let id = a_row_with_scoreboard(&db, &[board_player("Viego", "ORDER", None)]);

        let mut rebuilt = vec![board_player("Viego", "ORDER", Some("Jungle"))];
        prefer_live_fields(&db, id, &mut rebuilt);
        assert_eq!(rebuilt[0].position.as_deref(), Some("Jungle"));
    }

    /// Re-running the patch must not decay the answer back to the inference.
    /// The carried value is written into the board, so the second run reads
    /// it as the previous board's and keeps it.
    #[test]
    fn re_running_the_patch_keeps_the_live_position() {
        let db = Db::open_temporary().unwrap();
        let id = a_row_with_scoreboard(&db, &[board_player("Viego", "ORDER", Some("Jungle"))]);

        // First rebuild: the inference is overridden.
        let mut first = vec![board_player("Viego", "ORDER", Some("Top"))];
        prefer_live_fields(&db, id, &mut first);
        let board = Scoreboard {
            our_team: Some("ORDER".into()),
            our_runes: None,
            players: first,
        };
        db.replace_scoreboard(id, &serde_json::to_string(&board).unwrap(), None)
            .unwrap();

        // Second rebuild, against the board the first one wrote.
        let mut second = vec![board_player("Viego", "ORDER", Some("Top"))];
        prefer_live_fields(&db, id, &mut second);
        assert_eq!(
            second[0].position.as_deref(),
            Some("Jungle"),
            "must not decay"
        );
    }

    /// Team *and* champion, because neither is unique alone — a blind-pick
    /// game can have the same champion on both sides, and carrying a
    /// position across sides would put the wrong player in the lane.
    #[test]
    fn the_same_champion_on_both_sides_is_matched_by_side() {
        let db = Db::open_temporary().unwrap();
        let id = a_row_with_scoreboard(
            &db,
            &[
                board_player("Yasuo", "ORDER", Some("Middle")),
                board_player("Yasuo", "CHAOS", Some("Top")),
            ],
        );

        let mut rebuilt = vec![
            board_player("Yasuo", "CHAOS", None),
            board_player("Yasuo", "ORDER", None),
        ];
        prefer_live_fields(&db, id, &mut rebuilt);
        assert_eq!(rebuilt[0].position.as_deref(), Some("Top"), "the CHAOS one");
        assert_eq!(
            rebuilt[1].position.as_deref(),
            Some("Middle"),
            "the ORDER one"
        );
    }

    /// An ambiguous match is not a match. Attaching a position to the wrong
    /// player is worse than leaving it absent, which is what every other
    /// refusal in this file already says.
    #[test]
    fn an_ambiguous_match_carries_nothing() {
        let db = Db::open_temporary().unwrap();
        let id = a_row_with_scoreboard(
            &db,
            &[
                board_player("Yasuo", "ORDER", Some("Middle")),
                board_player("Yasuo", "ORDER", Some("Top")),
            ],
        );

        let mut rebuilt = vec![board_player("Yasuo", "ORDER", None)];
        prefer_live_fields(&db, id, &mut rebuilt);
        assert_eq!(rebuilt[0].position, None);
    }

    /// A row that never had a scoreboard is not an error — a rebuild is
    /// exactly what such a row is waiting for.
    #[test]
    fn a_row_with_no_previous_scoreboard_carries_nothing() {
        let db = Db::open_temporary().unwrap();
        let id = db
            .insert_recording(&crate::db::NewRecording {
                path: "/a.mp4".into(),
                started_at: 1,
                ..Default::default()
            })
            .unwrap();

        let mut rebuilt = vec![board_player("Viego", "ORDER", None)];
        prefer_live_fields(&db, id, &mut rebuilt);
        assert_eq!(rebuilt[0].position, None);
    }

    // --- trinket, runes and the role slot (#346) ---------------------

    fn page(keystone_id: i64) -> ScoreboardRunes {
        ScoreboardRunes {
            keystone_id,
            keystone: String::new(),
            primary_tree_id: 8000,
            secondary_tree_id: 8200,
        }
    }

    /// The same quiet loss positions suffered: a document without the field
    /// must not erase what the live capture read.
    #[test]
    fn a_trinket_and_runes_the_lcu_lacks_are_kept_from_the_live_capture() {
        let db = Db::open_temporary().unwrap();
        let live = ScoreboardPlayer {
            trinket: Some(3340),
            runes: Some(page(9923)),
            ..board_player("Viego", "ORDER", Some("Jungle"))
        };
        let id = a_row_with_scoreboard(&db, &[live]);

        let mut rebuilt = vec![board_player("Viego", "ORDER", None)];
        prefer_live_fields(&db, id, &mut rebuilt);
        assert_eq!(rebuilt[0].trinket, Some(3340));
        assert_eq!(rebuilt[0].runes.as_ref().map(|r| r.keystone_id), Some(9923));
    }

    /// Unlike a position, neither of these is an inference: both sources read
    /// the same slot and the same page. So the LCU's own value stands, and the
    /// live one only fills a gap.
    #[test]
    fn the_lcus_trinket_and_runes_are_not_overwritten() {
        let db = Db::open_temporary().unwrap();
        let live = ScoreboardPlayer {
            trinket: Some(3340),
            runes: Some(page(9923)),
            ..board_player("Viego", "ORDER", None)
        };
        let id = a_row_with_scoreboard(&db, &[live]);

        let mut rebuilt = vec![ScoreboardPlayer {
            trinket: Some(3364),
            runes: Some(page(8010)),
            ..board_player("Viego", "ORDER", None)
        }];
        prefer_live_fields(&db, id, &mut rebuilt);
        assert_eq!(rebuilt[0].trinket, Some(3364));
        assert_eq!(rebuilt[0].runes.as_ref().map(|r| r.keystone_id), Some(8010));
    }

    /// The Live Client has no role slot, so there is nothing to carry, and a
    /// value that somehow sat on the old board must not outlive the LCU saying
    /// there is none. The LCU is the only source of this field.
    #[test]
    fn the_role_item_is_the_lcus_alone() {
        let db = Db::open_temporary().unwrap();
        let old = ScoreboardPlayer {
            role_item: Some(3006),
            ..board_player("Twitch", "CHAOS", Some("Bottom"))
        };
        let id = a_row_with_scoreboard(&db, &[old]);

        let mut rebuilt = vec![board_player("Twitch", "CHAOS", None)];
        prefer_live_fields(&db, id, &mut rebuilt);
        assert_eq!(rebuilt[0].role_item, None);
    }

    /// Every board on disk was written before these fields existed. It has to
    /// read back with all three absent and nothing else disturbed, and a new
    /// board must not write keys for values it does not have, so that a build
    /// predating the fields reads it exactly as it reads an old one.
    #[test]
    fn boards_from_before_the_new_fields_read_back_unchanged() {
        let old = r#"{"players":[{"champion":"Viego","team":"ORDER","is_us":true,
            "level":17,"kills":11,"deaths":3,"assists":5,"cs":197,
            "position":"Jungle","items":[6676,3036,3340],"spells":["Flash"]}],
            "our_team":"ORDER"}"#;
        let board: Scoreboard = serde_json::from_str(old).unwrap();
        let us = &board.players[0];
        assert_eq!((us.trinket, us.role_item), (None, None));
        assert!(us.runes.is_none());
        assert_eq!(
            us.items,
            vec![6676, 3036, 3340],
            "items keep their old meaning"
        );

        let written = serde_json::to_string(&board).unwrap();
        for key in ["trinket", "role_item", "runes"] {
            assert!(
                !written.contains(key),
                "{key} written with no value: {written}"
            );
        }
    }

    /// The end-of-game block is the client's latest game, whatever was asked
    /// for, so it is only archived when it says it is this one.
    #[test]
    fn an_end_of_game_block_is_kept_only_for_its_own_game() {
        assert!(is_eog_for(
            r#"{"gameId": 711444953, "teams": []}"#,
            711444953
        ));
        assert!(!is_eog_for(r#"{"gameId": 1, "teams": []}"#, 711444953));
        assert!(!is_eog_for(r#"{"teams": []}"#, 711444953));
        assert!(!is_eog_for("not json", 711444953));
    }
}
