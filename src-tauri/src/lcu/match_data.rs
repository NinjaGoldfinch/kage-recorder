//! Post-game match metadata from the LCU: win/loss, KDA, champion, queue,
//! role and patch. DEVELOPMENT.md §3.1.
//!
//! Champion *name* resolution (id → display name) is out of scope here —
//! this module only surfaces what the LCU itself returns; `champions`
//! turns the id into a name. The common path never needs even that: Live
//! Client Data writes a display name during the game, and only a game
//! whose poller never came up arrives here without one.
//!
//! Called after a finalize, not during one — see `crate::match_summary`
//! for the retry loop and the DB patch that own the timing. At the instant
//! a recording stops, the LCU is still in `WaitingForStats` and neither
//! endpoint below has an answer yet.
//!
//! ## Two endpoints, in this order
//!
//! 1. `/lol-end-of-game/v1/eog-stats-block` is *our own* stats block, not a
//!    ten-player document we have to find ourselves in. `teams[]` carries
//!    `isPlayerTeam` and `isWinningTeam`, so the outcome needs no
//!    participant join at all — which removes the most fragile step in the
//!    whole path. It is also populated during the `EndOfGame` phase,
//!    exactly when a finalize runs, so it usually answers on the first
//!    attempt.
//! 2. `/lol-match-history/v1/games/{gameId}` is authoritative and the only
//!    source for `role` and `patch`, but it is a full match document that
//!    has to be joined back to us, and it lags the end of the game.
//!
//! Whatever the first answers, the second fills the gaps in
//! (`MatchSummary::fill_gaps_from`). Neither endpoint carries a queue *id*
//! we can use — the eog block spells its queue as a string
//! (`RANKED_SOLO_5x5`) — so the `queue` column keeps coming from the
//! gameflow session captured while the game was running (`gameflow`).
//!
//! **Identifying ourselves in the match-history response is the fragile
//! part.** The participant list and the identity list are joined by
//! `participantId`, and the identity has to be matched back to us by
//! *some* account key.
//!
//! A real document (2026-09-07, `fixtures/lcu/match-history-game.json`)
//! settles what the LCU's own OpenAPI spec got wrong in both directions.
//! It **does** send a `puuid`, which that spec says match-history
//! identities do not carry. And it sends `accountId: 0` and
//! `currentAccountId: 0` for every player — so joining on account id would
//! match everyone to everyone, which is exactly what `real_id`'s
//! "zero never joins" rule exists to stop. `summonerName` is empty on
//! every identity too; the name lives in `gameName` + `tagLine`.
//!
//! Every key stays optional and `CurrentSummoner::is_me` tries each in
//! turn, because one capture from one client on one patch is not a
//! promise about the next.
//!
//! **None of these shapes has been seen off a real client.** Both are
//! modelled from that same spec, so every field is optional and an
//! unrecognised response degrades to "this source knew less" rather than
//! failing the fetch.

use super::client::{LcuClientError, LcuHttpClient};
use crate::warn;
use serde::{Deserialize, Serialize};

/// The LCU's `/lol-summoner/v1/current-summoner`. `displayName` has been
/// an empty string ever since Riot IDs replaced summoner names, so the
/// name now lives in `gameName` + `tagLine`; every field is optional so an
/// older (or newer) client shape still parses.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CurrentSummoner {
    /// Optional for the same reason every other field here is: this is the
    /// shape of a client we have never met. It is also one of the three
    /// keys `is_me` joins on, so it earns its place even on a client that
    /// stops sending it.
    #[serde(default)]
    pub puuid: Option<String>,
    #[serde(rename = "summonerId", default)]
    pub summoner_id: Option<i64>,
    #[serde(rename = "accountId", default)]
    pub account_id: Option<i64>,
    #[serde(rename = "displayName", default)]
    pub display_name: Option<String>,
    #[serde(rename = "gameName", default)]
    pub game_name: Option<String>,
    #[serde(rename = "tagLine", default)]
    pub tag_line: Option<String>,
    /// The profile icon the account has chosen, which the app bar's client
    /// card draws beside the Riot ID. Data Dragon files the art under this
    /// id (`ddragon::profile_icon`).
    #[serde(rename = "profileIconId", default)]
    pub profile_icon_id: Option<i64>,
}

impl CurrentSummoner {
    /// The name to show a human: the Riot ID when we have one, otherwise
    /// the legacy display name, and `None` when the client gave us neither.
    pub fn display(&self) -> Option<String> {
        let game_name = non_empty(&self.game_name);
        match (game_name, non_empty(&self.tag_line)) {
            (Some(name), Some(tag)) => Some(format!("{}#{}", name, tag)),
            (Some(name), None) => Some(name.to_string()),
            (None, _) => non_empty(&self.display_name).map(str::to_string),
        }
    }
}

impl CurrentSummoner {
    /// Whether `identity` is us.
    ///
    /// Tries `puuid`, then `summonerId`, then `accountId`, and a key only
    /// counts when **both sides carry it**. Two absent fields are not a
    /// match: the LCU sends `summonerId: 0` for participants whose
    /// identity is hidden, and treating that as equal to a missing value
    /// would attach whichever anonymous player came first in the list.
    ///
    /// Returns false rather than guessing when nothing lines up. The
    /// caller turns that into `ParticipantNotFound`, which leaves the
    /// recording's metadata NULL — the correct outcome, since a VOD
    /// labelled with a stranger's game is worse than one labelled with
    /// nothing.
    fn is_me(&self, identity: &PlayerIdentity) -> bool {
        if let (Some(mine), Some(theirs)) = (non_empty(&self.puuid), non_empty(&identity.puuid)) {
            return mine == theirs;
        }
        if let (Some(mine), Some(theirs)) =
            (real_id(self.summoner_id), real_id(identity.summoner_id))
        {
            return mine == theirs;
        }
        match (real_id(self.account_id), real_id(identity.account_id)) {
            (Some(mine), Some(theirs)) => mine == theirs,
            _ => false,
        }
    }
}

fn non_empty(field: &Option<String>) -> Option<&str> {
    field.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// Riot's numeric account ids are always positive. Zero is what the LCU
/// puts in the slot when it will not say, so it must never join to
/// anything — including another zero.
fn real_id(field: Option<i64>) -> Option<i64> {
    field.filter(|id| *id > 0)
}

// --- `/lol-match-history/v1/games/{gameId}` ----------------------------

#[derive(Debug, Clone, Deserialize)]
struct GameParticipant {
    #[serde(rename = "championId")]
    champion_id: i64,
    #[serde(rename = "participantId")]
    participant_id: i64,
    /// Riot's side id: 100 is blue, 200 is red. Only the gold series reads
    /// it, to know which participant frames to add up. Optional because
    /// everything on this shape is — a response without it costs the gold
    /// curve and nothing else.
    #[serde(rename = "teamId", default)]
    team_id: Option<i64>,
    /// The summoner spells, which sit **beside** `stats` rather than
    /// inside it — confirmed against a real document. Everything else a
    /// scoreboard needs is one level deeper, which is exactly why this was
    /// modelled in the wrong place first.
    #[serde(rename = "spell1Id", default)]
    spell1_id: Option<i64>,
    #[serde(rename = "spell2Id", default)]
    spell2_id: Option<i64>,
    stats: ParticipantStats,
    /// Where `role` comes from. Optional because it is the one part of the
    /// participant this module treats as a nice-to-have — a response
    /// without a timeline still yields a usable summary.
    #[serde(default)]
    timeline: Option<ParticipantTimeline>,
}

#[derive(Debug, Clone, Deserialize)]
struct ParticipantStats {
    kills: i64,
    deaths: i64,
    assists: i64,
    win: bool,

    // Everything below is only read when a recording has no scoreboard of
    // its own — a game played before the live capture existed, or one
    // whose poller never came up. All optional: this endpoint's shape has
    // never been seen off a real client, and a field that is not there
    // costs one slot on a row rather than the whole reconstruction.
    #[serde(rename = "champLevel", default)]
    champ_level: Option<i64>,
    #[serde(rename = "totalMinionsKilled", default)]
    minions: Option<i64>,
    /// Jungle camps. Riot counts them separately, and a jungler's CS is
    /// mostly this — leaving it out would report a jungle game as having
    /// almost no farm.
    #[serde(rename = "neutralMinionsKilled", default)]
    neutral_minions: Option<i64>,
    /// Gold earned over the whole game, starting gold included.
    #[serde(rename = "goldEarned", default)]
    gold_earned: Option<i64>,
    /// Damage dealt to champions, which is what a scoreboard means by damage.
    #[serde(rename = "totalDamageDealtToChampions", default)]
    damage_to_champions: Option<i64>,
    /// The keystone.
    #[serde(default)]
    perk0: Option<i64>,
    #[serde(rename = "perkPrimaryStyle", default)]
    perk_primary_style: Option<i64>,
    #[serde(rename = "perkSubStyle", default)]
    perk_sub_style: Option<i64>,
    #[serde(default)]
    item0: Option<i64>,
    #[serde(default)]
    item1: Option<i64>,
    #[serde(default)]
    item2: Option<i64>,
    #[serde(default)]
    item3: Option<i64>,
    #[serde(default)]
    item4: Option<i64>,
    #[serde(default)]
    item5: Option<i64>,
    /// The trinket (`live_client::events::TRINKET_SLOT`).
    #[serde(default)]
    item6: Option<i64>,
    /// The role quest's slot, on every participant. Boots for a bot laner;
    /// for every other role a zero-gold quest-reward token (1206 mid, 1208
    /// support, 1209 jungle, 1220 top in the 16.19 capture). Read as given,
    /// and the row decides what to draw. `0` is empty, as for `item0`-`6`.
    #[serde(rename = "roleBoundItem", default)]
    role_bound_item: Option<i64>,
}

impl ParticipantStats {
    /// `item6`, or `None` for an empty slot.
    fn trinket(&self) -> Option<i64> {
        self.item6.filter(|id| *id > 0)
    }

    /// `roleBoundItem`, or `None` for an empty slot or a document that
    /// predates the role quests.
    fn role_item(&self) -> Option<i64> {
        self.role_bound_item.filter(|id| *id > 0)
    }

    /// The inventory in slot order, with the empty slots dropped.
    ///
    /// Riot writes `0` into a slot nothing is in, and zero is not an item
    /// id — carrying it through would ask Data Dragon for `0.png`.
    fn items(&self) -> Vec<i64> {
        [
            self.item0, self.item1, self.item2, self.item3, self.item4, self.item5, self.item6,
        ]
        .into_iter()
        .flatten()
        .filter(|id| *id > 0)
        .collect()
    }

    /// Lane minions plus jungle camps, which is what a scoreboard means by
    /// CS. `None` when the response said nothing about either.
    fn cs(&self) -> Option<i64> {
        match (self.minions, self.neutral_minions) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0) + b.unwrap_or(0)),
        }
    }
}

/// Riot's two-field spelling of a position: `lane` says where, `role` says
/// what — `BOTTOM` + `DUO_SUPPORT` is a support, `MIDDLE` + `SOLO` a
/// midlaner. Neither field alone is worth storing.
#[derive(Debug, Clone, Default, Deserialize)]
struct ParticipantTimeline {
    #[serde(default)]
    lane: Option<String>,
    #[serde(default)]
    role: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ParticipantIdentity {
    #[serde(rename = "participantId")]
    participant_id: i64,
    player: PlayerIdentity,
}

/// The account keys a match-history identity can carry. All optional and
/// none guaranteed — see this module's header. `summonerName` is
/// deliberately *not* among them: display names are not unique, they
/// change, and matching on one would eventually attach a stranger's KDA
/// to somebody's VOD.
#[derive(Debug, Clone, Default, Deserialize)]
struct PlayerIdentity {
    #[serde(default)]
    puuid: Option<String>,
    #[serde(rename = "summonerId", default)]
    summoner_id: Option<i64>,
    #[serde(rename = "accountId", default)]
    account_id: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
struct GameDto {
    #[serde(rename = "gameId")]
    game_id: i64,
    /// The platform the match was played on, as the client spells it. The
    /// document's top level only: the `platformId` and `currentPlatformId`
    /// on each participant's identity describe that player's account.
    #[serde(rename = "platformId", default)]
    platform_id: Option<String>,
    #[serde(rename = "queueId")]
    queue_id: i64,
    /// `"15.3.412.9873"`. Stored whole rather than trimmed to `15.3`: the
    /// build number is what distinguishes two recordings made either side
    /// of a hotfix, and a display that wants the short form can cut it.
    #[serde(rename = "gameVersion", default)]
    game_version: Option<String>,
    /// Epoch milliseconds. Only the backfill reads it — a patch already
    /// knows which game it asked about, but a backfill is trying to work
    /// out *which* game a file holds and has nothing but the clock.
    #[serde(rename = "gameCreation", default)]
    game_creation: Option<i64>,
    /// Seconds. Same caller, same reason.
    #[serde(rename = "gameDuration", default)]
    game_duration: Option<i64>,
    participants: Vec<GameParticipant>,
    #[serde(rename = "participantIdentities")]
    participant_identities: Vec<ParticipantIdentity>,
}

/// Riot's `lane`/`role` pair reduced to the position a human would name.
///
/// Unrecognised pairs yield `None` rather than a passthrough of whatever
/// the client said. `role` is one column, and a column holding both
/// `"Support"` and `"DUO_SUPPORT"` is one that nothing can group by —
/// the same reason #54 leaves an unknown champion id NULL instead of
/// writing `"Champion 157"`.
fn position(timeline: Option<&ParticipantTimeline>) -> Option<String> {
    let timeline = timeline?;
    let lane = non_empty(&timeline.lane)?.to_ascii_uppercase();
    let role = non_empty(&timeline.role)
        .map(|r| r.to_ascii_uppercase())
        .unwrap_or_default();

    let named = match (lane.as_str(), role.as_str()) {
        ("TOP", _) => "Top",
        ("JUNGLE", _) => "Jungle",
        ("MIDDLE", _) | ("MID", _) => "Middle",
        // **Both spellings.** This was written against `DUO_SUPPORT`, and a
        // real capture shows the client now sending plain `SUPPORT` — so
        // every support was falling through to the arm below and being
        // labelled `Bottom`, in the `role` column as well as here. The old
        // spelling stays because a response that still uses it must not
        // regress.
        ("BOTTOM", "SUPPORT" | "DUO_SUPPORT") | ("BOT", "SUPPORT" | "DUO_SUPPORT") => "Support",
        ("BOTTOM", _) | ("BOT", _) => "Bottom",
        _ => return None,
    };
    Some(named.to_string())
}

// --- `/lol-end-of-game/v1/eog-stats-block` -----------------------------

/// Our own end-of-game stats block. Everything is optional: this shape
/// comes from the LCU's OpenAPI spec rather than a captured response, and
/// a field we cannot read has to mean "ask the other endpoint", never
/// "fail the fetch".
#[derive(Debug, Clone, Default, Deserialize)]
struct EogStatsBlock {
    #[serde(rename = "gameId", default)]
    game_id: Option<i64>,
    /// Our champion, at the top level — the block is already scoped to us.
    #[serde(rename = "championId", default)]
    champion_id: Option<i64>,
    #[serde(rename = "summonerId", default)]
    summoner_id: Option<i64>,
    #[serde(default)]
    teams: Vec<EogTeam>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct EogTeam {
    #[serde(rename = "isPlayerTeam", default)]
    is_player_team: Option<bool>,
    #[serde(rename = "isWinningTeam", default)]
    is_winning_team: Option<bool>,
    #[serde(default)]
    players: Vec<EogPlayer>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct EogPlayer {
    #[serde(rename = "summonerId", default)]
    summoner_id: Option<i64>,
    /// Known from a captured block. It is what joins this player to a
    /// match-history identity.
    #[serde(default)]
    puuid: Option<String>,
    /// Not confirmed on the wire. Only a cross-check when present: a value
    /// that differs from the joined participant's champion refuses the join.
    #[serde(rename = "championId", default)]
    champion_id: Option<i64>,
    /// The position the game assigned, as the client spells it. The
    /// captured block had `selectedPosition` empty for every player, so
    /// that field is deliberately not read.
    #[serde(rename = "detectedTeamPosition", default)]
    detected_team_position: Option<String>,
    /// The scoreboard, as the client's own stats vocabulary spells it.
    /// Left as a map rather than modelled: the keys are a legacy stats
    /// enum (`CHAMPIONS_KILLED`, `NUM_DEATHS`, `ASSISTS`) that this repo
    /// has never seen on the wire, and a struct would turn an unexpected
    /// spelling into a parse failure for the whole block.
    #[serde(default)]
    stats: std::collections::HashMap<String, serde_json::Value>,
}

/// The end-of-game block's `detectedTeamPosition`, in the words `position`
/// uses. `UTILITY` is the support.
///
/// Anything else — empty, `NONE`, a value from a client we have never met —
/// is "no answer" rather than a passthrough, for the same reason `position`
/// never passes one through.
fn detected_position(raw: Option<&str>) -> Option<String> {
    let named = match raw?.trim().to_ascii_uppercase().as_str() {
        "TOP" => "Top",
        "JUNGLE" => "Jungle",
        "MIDDLE" => "Middle",
        "BOTTOM" => "Bottom",
        "UTILITY" => "Support",
        _ => return None,
    };
    Some(named.to_string())
}

/// Whether an end-of-game player is the player behind a match-history
/// identity. Same key order as `CurrentSummoner::is_me`: `puuid` when both
/// sides carry one, otherwise the summoner ids, and a key absent on either
/// side never matches.
fn is_same_player(player: &EogPlayer, identity: &PlayerIdentity) -> bool {
    if let (Some(a), Some(b)) = (non_empty(&player.puuid), non_empty(&identity.puuid)) {
        return a == b;
    }
    matches!(
        (real_id(player.summoner_id), real_id(identity.summoner_id)),
        (Some(a), Some(b)) if a == b
    )
}

/// The position the game assigned to each participant, from the
/// end-of-game block, keyed by `participantId`.
///
/// **It beats Riot's `lane`/`role` guess, which the match document is the
/// only other source of.** The guess put two `JUNGLE`/`NONE` players on each
/// side of a real game; the block named all ten correctly.
///
/// The join is by account, never by list position, and it refuses rather
/// than guesses:
/// - the block must be this game's (`gameId`), or nothing is returned;
/// - a player joins only when exactly one identity matches and no other
///   end-of-game player matched the same identity;
/// - a `championId` that is present and differs from the participant's
///   champion refuses that player;
/// - `isPlayerTeam` must agree with whether the participant is on our side,
///   so a wrong join cannot cross sides;
/// - two joined players on one side with the same position prove the block
///   was misread there, so that whole side's positions are dropped, as
///   `discard_implausible_positions` does for the guess.
fn detected_positions(
    block: &EogStatsBlock,
    game: &GameDto,
    our_participant_id: i64,
) -> std::collections::HashMap<i64, String> {
    let mut found = std::collections::HashMap::new();
    if block.game_id != Some(game.game_id) {
        return found;
    }
    let our_team = game
        .participants
        .iter()
        .find(|p| p.participant_id == our_participant_id)
        .and_then(|p| p.team_id);

    // (participant, position) per end-of-game player that joined.
    let mut joined: Vec<(i64, Option<String>)> = Vec::new();
    for team in &block.teams {
        for player in &team.players {
            let mut matching = game
                .participant_identities
                .iter()
                .filter(|id| is_same_player(player, &id.player));
            let (Some(identity), None) = (matching.next(), matching.next()) else {
                continue;
            };
            let Some(participant) = game
                .participants
                .iter()
                .find(|p| p.participant_id == identity.participant_id)
            else {
                continue;
            };
            let refused = player
                .champion_id
                .filter(|id| *id > 0)
                .is_some_and(|id| id != participant.champion_id)
                || match (team.is_player_team, our_team, participant.team_id) {
                    (Some(theirs), Some(ours), Some(team_id)) => theirs != (team_id == ours),
                    _ => false,
                };
            if refused {
                // Still claims the identity, so a second player on it is
                // refused too.
                joined.push((participant.participant_id, None));
                continue;
            }
            joined.push((
                participant.participant_id,
                detected_position(player.detected_team_position.as_deref()),
            ));
        }
    }

    for (participant_id, position) in &joined {
        let claims = joined.iter().filter(|(id, _)| id == participant_id).count();
        if let (1, Some(position)) = (claims, position) {
            found.insert(*participant_id, position.clone());
        }
    }

    // A side naming one position twice was misread: drop all of it.
    let team_of = |participant_id: i64| {
        game.participants
            .iter()
            .find(|p| p.participant_id == participant_id)
            .and_then(|p| p.team_id)
    };
    let sides: std::collections::BTreeSet<Option<i64>> =
        found.keys().map(|id| team_of(*id)).collect();
    for side in sides {
        let ids: Vec<i64> = found
            .keys()
            .copied()
            .filter(|id| team_of(*id) == side)
            .collect();
        let distinct: std::collections::BTreeSet<&String> =
            ids.iter().filter_map(|id| found.get(id)).collect();
        if distinct.len() != ids.len() {
            for id in ids {
                found.remove(&id);
            }
        }
    }
    found
}

/// One scoreboard number, under whichever of its spellings this client
/// uses, and whether it arrived as a number or a string.
fn stat(
    stats: &std::collections::HashMap<String, serde_json::Value>,
    keys: &[&str],
) -> Option<i64> {
    keys.iter().find_map(|key| {
        let value = stats.get(*key)?;
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
    })
}

/// Pure half of the eog fetch.
///
/// The outcome is the point: `isPlayerTeam` + `isWinningTeam` answers it
/// with no participant join at all, so it holds even on a block whose
/// player list we cannot read.
fn extract_eog(block: &EogStatsBlock) -> MatchSummary {
    let mut summary = MatchSummary {
        champion_id: block.champion_id.filter(|id| *id > 0),
        win: block
            .teams
            .iter()
            .find(|t| t.is_player_team.unwrap_or(false))
            .and_then(|t| t.is_winning_team),
        ..Default::default()
    };

    // Our row on the scoreboard, for the KDA the top level doesn't carry.
    // Matched on `summonerId` like everything else here; a block that
    // doesn't say which player is us keeps its outcome and loses only the
    // numbers, which Live Client Data has usually already written anyway.
    let me = real_id(block.summoner_id).and_then(|mine| {
        block
            .teams
            .iter()
            .flat_map(|t| t.players.iter())
            .find(|p| real_id(p.summoner_id) == Some(mine))
    });
    if let Some(me) = me {
        summary.kills = stat(&me.stats, &["CHAMPIONS_KILLED", "kills"]);
        summary.deaths = stat(&me.stats, &["NUM_DEATHS", "deaths"]);
        summary.assists = stat(&me.stats, &["ASSISTS", "assists"]);
    }
    summary
}

// --- The merged answer -------------------------------------------------

/// What the LCU could tell us about one game of ours.
///
/// Every field is optional because the two endpoints answer different
/// subsets and either may be unavailable: the eog block has the outcome
/// but no queue id or patch, match history has everything but arrives
/// late. A `None` means "this was not established", and the DB patch
/// leaves the column alone rather than nulling it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct MatchSummary {
    pub game_id: Option<i64>,
    pub queue_id: Option<i64>,
    pub champion_id: Option<i64>,
    pub win: Option<bool>,
    pub kills: Option<i64>,
    pub deaths: Option<i64>,
    pub assists: Option<i64>,
    /// `Top` / `Jungle` / `Middle` / `Bottom` / `Support` — see `position`.
    pub role: Option<String>,
    /// `gameVersion`, e.g. `"15.3.412.9873"`.
    pub patch: Option<String>,
    /// The match document's top-level `platformId`, e.g. `"OC1"`, as the
    /// client spells it. Only match history carries it.
    pub platform: Option<String>,
}

impl MatchSummary {
    /// Takes from `other` only what this summary doesn't already have.
    ///
    /// Direction matters: the eog block is fetched first *because* it is
    /// the one that needs no participant join, so where both sources
    /// answer, the one that cannot have matched the wrong player wins.
    fn fill_gaps_from(&mut self, other: MatchSummary) {
        self.game_id = self.game_id.or(other.game_id);
        self.queue_id = self.queue_id.or(other.queue_id);
        self.champion_id = self.champion_id.or(other.champion_id);
        self.win = self.win.or(other.win);
        self.kills = self.kills.or(other.kills);
        self.deaths = self.deaths.or(other.deaths);
        self.assists = self.assists.or(other.assists);
        self.role = self.role.take().or(other.role);
        self.patch = self.patch.take().or(other.patch);
        self.platform = self.platform.take().or(other.platform);
    }

    /// Whether this is worth writing to a row at all. A summary that
    /// established nothing is not an answer, just a parse that succeeded.
    pub fn is_empty(&self) -> bool {
        self.win.is_none()
            && self.champion_id.is_none()
            && self.kills.is_none()
            && self.role.is_none()
            && self.patch.is_none()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MatchDataError {
    #[error(transparent)]
    Client(#[from] LcuClientError),
    #[error("could not identify our participant in game {0}")]
    ParticipantNotFound(i64),
    #[error("the client has no stats for game {0} yet")]
    NotReady(i64),
}

/// Everything the LCU can say about `game_id`, from whichever of the two
/// endpoints answers.
///
/// `skip_match_history` is for custom games: they never reach match
/// history, so asking costs a request and a retry cycle for a 404 that
/// will never become a 200 (`gameflow::GameIdentity::is_custom`). The eog
/// block still answers for them.
///
/// Errors only when *neither* source established anything. A `NotReady`
/// is the normal answer in the seconds after a game ends and is what the
/// caller's retry loop waits out.
pub async fn fetch_match_summary(
    http: &LcuHttpClient,
    game_id: i64,
    skip_match_history: bool,
) -> Result<MatchSummary, MatchDataError> {
    // Not logged per attempt, deliberately. The caller retries this whole
    // function every few seconds, so "the block isn't ready yet" — the
    // normal answer for the first few of those — would print half a dozen
    // identical lines per game. When both sources fail, the match-history
    // error propagates below and says so once; `dev_fetch_match_summary`
    // makes a single un-retried attempt when the reason matters.
    let mut summary = fetch_eog(http, game_id).await.unwrap_or_default();

    if !skip_match_history {
        match fetch_history(http, game_id).await {
            Ok(history) => summary.fill_gaps_from(history),
            Err(e) if summary.is_empty() => return Err(e),
            // The eog block already answered, so a match history that
            // hasn't caught up only costs `role` and `patch`. Reported at
            // the level it deserves and not retried.
            Err(e) => warn!("lcu", "match history unavailable for game {game_id}: {e}"),
        }
    }

    if summary.is_empty() {
        return Err(MatchDataError::NotReady(game_id));
    }
    summary.game_id = summary.game_id.or(Some(game_id));
    Ok(summary)
}

async fn fetch_eog(http: &LcuHttpClient, game_id: i64) -> Result<MatchSummary, MatchDataError> {
    let block: EogStatsBlock = http.get_json("/lol-end-of-game/v1/eog-stats-block").await?;

    // The block is whatever game the client last showed a scoreboard for,
    // not the one we asked about. A stale one from the previous game would
    // put the wrong result on this recording, which is the single worst
    // thing this feature can do.
    if let Some(block_id) = block.game_id.filter(|id| *id > 0)
        && block_id != game_id
    {
        return Err(MatchDataError::NotReady(game_id));
    }

    let summary = extract_eog(&block);
    if summary.is_empty() {
        return Err(MatchDataError::NotReady(game_id));
    }
    Ok(summary)
}

// --- `/lol-match-history/v1/products/lol/current-summoner/matches` -----

/// One game from the current summoner's match history, reduced to what a
/// backfill needs: when it was played, how long it ran, and what it says
/// about us.
///
/// The summary is extracted here rather than re-fetched per game. The list
/// response carries whole game documents, so a library with forty
/// unlabelled recordings costs two requests rather than forty-two.
#[derive(Debug, Clone)]
pub struct PlayedGame {
    pub game_id: i64,
    /// Epoch milliseconds, or `None` on a client that did not say.
    pub started_at: Option<i64>,
    /// Seconds.
    pub duration_s: Option<i64>,
    pub summary: MatchSummary,
    /// Everyone in the game, for rebuilding a scoreboard on a recording
    /// that has none. Read from the same document the summary came from,
    /// so it costs no extra request.
    pub participants: Vec<ParticipantSummary>,
}

#[derive(Debug, Deserialize)]
struct MatchHistoryResponse {
    #[serde(default)]
    games: MatchHistoryGames,
}

#[derive(Debug, Default, Deserialize)]
struct MatchHistoryGames {
    /// Deliberately not `Vec<GameDto>`. This shape has never been seen off
    /// a real client, and a single game the parse cannot read — one odd
    /// queue, one field a newer client dropped — would otherwise cost the
    /// entire page and with it the whole backfill. Each entry is converted
    /// on its own below and a bad one is skipped.
    #[serde(default)]
    games: Vec<serde_json::Value>,
}

/// The current summoner's most recent `count` games, newest first.
///
/// Games we cannot find ourselves in are dropped rather than returned
/// half-filled: the backfill matches on time and would otherwise be
/// offered a candidate it could never label.
pub async fn fetch_recent_games(
    http: &LcuHttpClient,
    count: u32,
) -> Result<Vec<PlayedGame>, MatchDataError> {
    let me: CurrentSummoner = http.get_json("/lol-summoner/v1/current-summoner").await?;
    let response: MatchHistoryResponse = http
        .get_json(&format!(
            "/lol-match-history/v1/products/lol/current-summoner/matches?begIndex=0&endIndex={}",
            count
        ))
        .await?;

    Ok(response
        .games
        .games
        .into_iter()
        .filter_map(|raw| match serde_json::from_value::<GameDto>(raw) {
            Ok(game) => Some(game),
            Err(e) => {
                warn!("lcu", "skipping an unreadable match-history entry: {e}");
                None
            }
        })
        .filter_map(|game| {
            let summary = extract_summary(&me, &game).ok()?;
            Some(PlayedGame {
                game_id: game.game_id,
                started_at: game.game_creation.filter(|ms| *ms > 0),
                duration_s: game.game_duration.filter(|s| *s > 0),
                // The client's end-of-game block is only ever its latest game,
                // and this matches on the clock, so it is never offered.
                participants: participants(&me, &game, None),
                summary,
            })
        })
        .collect())
}

async fn fetch_history(http: &LcuHttpClient, game_id: i64) -> Result<MatchSummary, MatchDataError> {
    let me: CurrentSummoner = http.get_json("/lol-summoner/v1/current-summoner").await?;
    let game: GameDto = http
        .get_json(&format!("/lol-match-history/v1/games/{}", game_id))
        .await?;

    extract_summary(&me, &game)
}

/// Which participants were on our side of one game, and which were not.
///
/// The match timeline says what every participant had at each frame but
/// never whose side they were on, so it cannot be read without this. It
/// lives here rather than in `timeline` because working out which of ten
/// players is us is this module's job, and must keep having exactly one
/// answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Sides {
    pub our_participant_id: i64,
    /// `"ORDER"` or `"CHAOS"` — Live Client Data's wording, not Riot's
    /// numeric one, because that is what `samples.our_team` already holds
    /// and one column must not carry two vocabularies.
    pub our_team: Option<String>,
    pub ours: Vec<i64>,
    pub theirs: Vec<i64>,
}

/// Riot's side ids in the wording the rest of the app uses. 100 is blue
/// side, which Live Client Data calls `ORDER`; 200 is red, which it calls
/// `CHAOS`. Anything else is not a side we can name, and `None` is the
/// only safe answer — naming it wrong inverts the sign of a whole curve.
fn team_name(team_id: i64) -> Option<String> {
    match team_id {
        100 => Some("ORDER".to_string()),
        200 => Some("CHAOS".to_string()),
        _ => None,
    }
}

fn split_sides(me: &CurrentSummoner, game: &GameDto) -> Result<Sides, MatchDataError> {
    let our_participant_id = game
        .participant_identities
        .iter()
        .find(|id| me.is_me(&id.player))
        .map(|id| id.participant_id)
        .ok_or(MatchDataError::ParticipantNotFound(game.game_id))?;

    let our_team_id = game
        .participants
        .iter()
        .find(|p| p.participant_id == our_participant_id)
        .and_then(|p| p.team_id)
        .ok_or(MatchDataError::ParticipantNotFound(game.game_id))?;

    let (ours, theirs): (Vec<_>, Vec<_>) = game
        .participants
        .iter()
        .partition(|p| p.team_id == Some(our_team_id));

    Ok(Sides {
        our_participant_id,
        our_team: team_name(our_team_id),
        ours: ours.iter().map(|p| p.participant_id).collect(),
        theirs: theirs.iter().map(|p| p.participant_id).collect(),
    })
}

/// One participant as match history describes them, before champion ids
/// have been turned into names.
///
/// The names are the caller's job: resolving one is a lookup against the
/// client's asset store (`lcu::champions`), which is async and cached, and
/// this stays a pure read of a document.
#[derive(Default, Debug, Clone, PartialEq)]
pub struct ParticipantSummary {
    pub champion_id: i64,
    /// `"ORDER"` or `"CHAOS"`, or `None` for a side id we cannot name.
    pub team: Option<String>,
    pub is_us: bool,
    pub level: i64,
    pub kills: i64,
    pub deaths: i64,
    pub assists: i64,
    /// `None` when the response said nothing about minions at all, which
    /// is different from a game where nobody farmed.
    pub cs: Option<i64>,
    /// Gold earned over the game. See `ScoreboardPlayer::gold`.
    pub gold: Option<i64>,
    /// Damage to champions. See `ScoreboardPlayer::damage`.
    pub damage: Option<i64>,
    /// Where this player played, in the same words `role` uses. The only
    /// thing that can name a lane opponent — see `ScoreboardPlayer::position`.
    pub position: Option<String>,
    pub items: Vec<i64>,
    /// `item6` on its own. Also still in `items`: see
    /// `ScoreboardPlayer::trinket`.
    pub trinket: Option<i64>,
    /// `roleBoundItem`. See `ScoreboardPlayer::role_item`.
    pub role_item: Option<i64>,
    pub spell_ids: Vec<i64>,
    pub keystone_id: Option<i64>,
    pub primary_tree_id: Option<i64>,
    pub secondary_tree_id: Option<i64>,
}

/// Every participant in a match-history document, ours flagged.
///
/// For rebuilding a scoreboard for a recording that has none — one played
/// before the live capture existed, or one whose poller never came up.
/// Empty when we cannot find ourselves, because a scoreboard that cannot
/// say which half is ours is not one worth storing.
/// Throws away a set of positions that cannot describe a real game.
///
/// **Riot's `lane`/`role` pair is an inference, and it fails visibly.** A real
/// captured game put a jungler with Smite and 154 camps at `BOTTOM`/`SUPPORT`
/// and a bot-lane Ashe at `JUNGLE` — leaving one team holding two supports and
/// the other two junglers. The `timeline` block it comes from arrives with
/// every one of its per-minute delta maps empty, which is what a field the API
/// has stopped maintaining looks like.
///
/// Five players share five positions, so **duplicates within a side are proof
/// the inference is wrong**, not a close call. When that happens the whole
/// side's positions are dropped rather than kept.
///
/// That trade is the point. A missing position empties the matchup, which
/// announces itself; a *wrong* one picks the enemy in the wrong lane and shows
/// a plausible opponent who is not the one you played. Nothing on the row looks
/// broken in that case, and nobody re-checks a row that looks fine.
///
/// Live Client Data reports the position the game assigned and is unaffected —
/// it wins wherever it exists (`match_summary::prefer_live_fields`). This
/// governs the guess alone: the end-of-game block's position beats it
/// (`overlay_detected`), and the guess is what the LCU contributes only when
/// neither of those has an answer.
fn discard_implausible_positions(summaries: &mut [ParticipantSummary]) {
    let sides: Vec<Option<String>> = summaries
        .iter()
        .filter_map(|p| p.team.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(Some)
        .collect();

    for side in sides {
        let named: Vec<&str> = summaries
            .iter()
            .filter(|p| p.team == side)
            .filter_map(|p| p.position.as_deref())
            .collect();
        let distinct: std::collections::BTreeSet<&str> = named.iter().copied().collect();
        if distinct.len() == named.len() {
            continue;
        }
        for player in summaries.iter_mut().filter(|p| p.team == side) {
            player.position = None;
        }
    }
}

/// Lays the end-of-game positions over the guessed ones, by index.
///
/// An end-of-game position replaces the guess and also fills a gap. If a side
/// still names one position twice afterwards, the duplicate proves the guess
/// wrong, so every guessed position on that side goes and the end-of-game
/// ones stay.
fn overlay_detected(summaries: &mut [ParticipantSummary], detected: &[Option<String>]) {
    let mut from_block = vec![false; summaries.len()];
    for (i, summary) in summaries.iter_mut().enumerate() {
        if let Some(Some(position)) = detected.get(i) {
            summary.position = Some(position.clone());
            from_block[i] = true;
        }
    }
    let sides: std::collections::BTreeSet<Option<String>> =
        summaries.iter().map(|p| p.team.clone()).collect();
    for side in sides {
        let named: Vec<&str> = summaries
            .iter()
            .filter(|p| p.team == side)
            .filter_map(|p| p.position.as_deref())
            .collect();
        let distinct: std::collections::BTreeSet<&str> = named.iter().copied().collect();
        if distinct.len() == named.len() {
            continue;
        }
        for (i, player) in summaries.iter_mut().enumerate() {
            if player.team == side && !from_block[i] {
                player.position = None;
            }
        }
    }
}

fn participants(
    me: &CurrentSummoner,
    game: &GameDto,
    eog: Option<&EogStatsBlock>,
) -> Vec<ParticipantSummary> {
    let Some(our_id) = game
        .participant_identities
        .iter()
        .find(|id| me.is_me(&id.player))
        .map(|id| id.participant_id)
    else {
        return Vec::new();
    };

    let mut summaries: Vec<ParticipantSummary> = game
        .participants
        .iter()
        .map(|p| ParticipantSummary {
            champion_id: p.champion_id,
            team: p.team_id.and_then(team_name),
            // Riot's own `lane`/`role` pair, reduced by the same function
            // that fills our `role` column — so the matchup and the row
            // agree about what position means.
            position: position(p.timeline.as_ref()),
            is_us: p.participant_id == our_id,
            level: p.stats.champ_level.unwrap_or(0),
            kills: p.stats.kills,
            deaths: p.stats.deaths,
            assists: p.stats.assists,
            cs: p.stats.cs(),
            gold: p.stats.gold_earned,
            damage: p.stats.damage_to_champions,
            items: p.stats.items(),
            trinket: p.stats.trinket(),
            role_item: p.stats.role_item(),
            spell_ids: [p.spell1_id, p.spell2_id]
                .into_iter()
                .flatten()
                .filter(|id| *id > 0)
                .collect(),
            keystone_id: p.stats.perk0.filter(|id| *id > 0),
            primary_tree_id: p.stats.perk_primary_style.filter(|id| *id > 0),
            secondary_tree_id: p.stats.perk_sub_style.filter(|id| *id > 0),
        })
        .collect();

    discard_implausible_positions(&mut summaries);
    if let Some(block) = eog {
        let found = detected_positions(block, game, our_id);
        let detected: Vec<Option<String>> = game
            .participants
            .iter()
            .map(|p| found.get(&p.participant_id).cloned())
            .collect();
        overlay_detected(&mut summaries, &detected);
    }
    summaries
}

/// Who was on our side in `game_id`, from the match-history document.
/// Everyone in one game, ours flagged — the LCU's version of a scoreboard.
///
/// Mirrors `fetch_sides` deliberately: same document, same "find ourselves
/// first" rule, same pure function underneath. Working out which of ten
/// players is us is this module's job and must keep having exactly one
/// answer, whichever caller is asking.
///
/// An empty result means we were not in the document. `participants` returns
/// that rather than guessing, and callers must treat it as "write nothing" —
/// a scoreboard that cannot say which half is ours is worse than the live one
/// it would replace, because it renders with the teams the wrong way round.
/// Every participant, ours flagged, from archived documents (#349): the
/// match-history game and the current summoner it was read as, both as the
/// text they arrived as. The same `participants` the live fetch runs.
///
/// `eog_json` is the archived end-of-game block, when there is one. One that
/// does not parse is ignored: the positions fall back to the guess.
pub fn participants_from_documents(
    summoner_json: &str,
    match_json: &str,
    eog_json: Option<&str>,
) -> Result<Vec<ParticipantSummary>, MatchDataError> {
    let me: CurrentSummoner =
        serde_json::from_str(summoner_json).map_err(|e| MatchDataError::Client(e.into()))?;
    let game: GameDto =
        serde_json::from_str(match_json).map_err(|e| MatchDataError::Client(e.into()))?;
    let eog = eog_json.and_then(|text| serde_json::from_str::<EogStatsBlock>(text).ok());
    Ok(participants(&me, &game, eog.as_ref()))
}

pub async fn fetch_participants(
    http: &LcuHttpClient,
    game_id: i64,
    eog_json: Option<&str>,
) -> Result<Vec<ParticipantSummary>, MatchDataError> {
    let me: CurrentSummoner = http.get_json("/lol-summoner/v1/current-summoner").await?;
    let game: GameDto = http
        .get_json(&format!("/lol-match-history/v1/games/{}", game_id))
        .await?;
    let eog = eog_json.and_then(|text| serde_json::from_str::<EogStatsBlock>(text).ok());
    Ok(participants(&me, &game, eog.as_ref()))
}

pub async fn fetch_sides(http: &LcuHttpClient, game_id: i64) -> Result<Sides, MatchDataError> {
    let me: CurrentSummoner = http.get_json("/lol-summoner/v1/current-summoner").await?;
    let game: GameDto = http
        .get_json(&format!("/lol-match-history/v1/games/{}", game_id))
        .await?;
    split_sides(&me, &game)
}

fn extract_summary(me: &CurrentSummoner, game: &GameDto) -> Result<MatchSummary, MatchDataError> {
    let my_participant_id = game
        .participant_identities
        .iter()
        .find(|id| me.is_me(&id.player))
        .map(|id| id.participant_id)
        .ok_or(MatchDataError::ParticipantNotFound(game.game_id))?;

    let participant = game
        .participants
        .iter()
        .find(|p| p.participant_id == my_participant_id)
        .ok_or(MatchDataError::ParticipantNotFound(game.game_id))?;

    Ok(MatchSummary {
        game_id: Some(game.game_id),
        queue_id: Some(game.queue_id),
        champion_id: Some(participant.champion_id),
        win: Some(participant.stats.win),
        kills: Some(participant.stats.kills),
        deaths: Some(participant.stats.deaths),
        assists: Some(participant.stats.assists),
        role: position(participant.timeline.as_ref()),
        patch: non_empty(&game.game_version).map(str::to_string),
        platform: platform(&game.platform_id),
    })
}

/// A platform as the client spelled it. Only an empty string is no platform:
/// it is not trimmed or case-folded, because it is stored as received.
fn platform(raw: &Option<String>) -> Option<String> {
    raw.clone().filter(|p| !p.is_empty())
}

/// The platform a match document names, for a recording whose game id is
/// `game_id`. Pure. `None` for text that is not JSON, a document with no
/// top-level `platformId` or an empty one, and a document of another game:
/// a platform names a match only beside the game id it came with.
pub fn platform_from_match_document(text: &str, game_id: i64) -> Option<String> {
    #[derive(Deserialize)]
    struct Head {
        #[serde(rename = "gameId")]
        game_id: Option<i64>,
        #[serde(rename = "platformId", default)]
        platform_id: Option<String>,
    }
    let head: Head = serde_json::from_str(text).ok()?;
    if head.game_id != Some(game_id) {
        return None;
    }
    platform(&head.platform_id)
}

#[cfg(test)]
mod tests {

    /// A real `/lol-match-history/v1/games/{id}` response, trimmed and with
    /// the ten players' identifiers replaced. Everything structural is as
    /// the client sent it.
    fn real_game() -> GameDto {
        let json = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../fixtures/lcu/match-history-game.json"
        ));
        serde_json::from_str(json).unwrap()
    }

    fn real_me() -> CurrentSummoner {
        CurrentSummoner {
            puuid: Some("00000000-0000-5000-8000-000000000002".into()),
            summoner_id: Some(22222222),
            ..Default::default()
        }
    }

    /// The whole document, read the way the app reads it. This is the test
    /// that would have caught `spell1Id` being modelled inside `stats`
    /// instead of beside it.
    #[test]
    fn a_real_document_yields_our_summary() {
        let summary = extract_summary(&real_me(), &real_game()).unwrap();
        assert_eq!(summary.champion_id, Some(102));
        assert_eq!(summary.queue_id, Some(420));
        assert_eq!(summary.win, Some(true));
        assert_eq!(
            (summary.kills, summary.deaths, summary.assists),
            (Some(15), Some(3), Some(5))
        );
        assert_eq!(summary.patch.as_deref(), Some("16.17.810.4348"));
        // JUNGLE + NONE, which the LCU's own pair maps to Jungle.
        assert_eq!(summary.role.as_deref(), Some("Jungle"));
    }

    #[test]
    fn a_real_document_yields_a_scoreboard() {
        let players = participants(&real_me(), &real_game(), None);
        assert_eq!(players.len(), 3);

        let us = players
            .iter()
            .find(|p| p.is_us)
            .expect("we are in this game");
        assert_eq!(us.champion_id, 102);
        assert_eq!(us.team.as_deref(), Some("ORDER"));
        assert_eq!(us.level, 18);
        // Spells sit beside `stats`, not inside it. Smite and Flash.
        assert_eq!(us.spell_ids, vec![11, 4]);
        assert_eq!(us.items, vec![3111, 3078, 3161, 1082, 4633, 6665, 3364]);
        assert_eq!(us.keystone_id, Some(8005));
        assert_eq!(us.primary_tree_id, Some(8000));
        assert_eq!(us.secondary_tree_id, Some(8300));
    }

    /// A jungler's farm is almost all camps: 23 lane minions and 239
    /// neutral. Counting only `totalMinionsKilled` would report 23 for a
    /// game the scoreboard says was 262.
    #[test]
    fn cs_is_lane_minions_plus_jungle_camps() {
        let players = participants(&real_me(), &real_game(), None);
        let us = players.iter().find(|p| p.is_us).unwrap();
        assert_eq!(us.cs, Some(262));
    }

    /// Every identity in a real document carries `accountId: 0`, so an
    /// account-id join would match the first player in the list to us.
    /// `real_id` is what stops that, and this is the document that proves
    /// it is not hypothetical.
    #[test]
    fn a_zero_account_id_never_identifies_anyone() {
        let by_account_only = CurrentSummoner {
            account_id: Some(0),
            ..Default::default()
        };
        assert!(participants(&by_account_only, &real_game(), None).is_empty());
        assert!(extract_summary(&by_account_only, &real_game()).is_err());
    }

    /// Empty item slots come back as `0`, which is not an item id.
    #[test]
    fn empty_item_slots_are_dropped_rather_than_asked_for() {
        let players = participants(&real_me(), &real_game(), None);
        let enemy = players.iter().find(|p| p.champion_id == 84).unwrap();
        assert!(!enemy.items.contains(&0));
        assert_eq!(enemy.items.len(), 6, "one of the seven slots was empty");
    }

    // --- the paired game (#346) ---------------------------------------

    /// Ranked game 711444953, from match history. Its live half is
    /// `fixtures/live-client/allgamedata-paired.json`: the same game, which
    /// is what lets `the_two_sources_agree_on_the_same_game` exist.
    fn paired_game() -> GameDto {
        let json = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../fixtures/lcu/match-history-paired.json"
        ));
        serde_json::from_str(json).unwrap()
    }

    /// The same synthetic identity `real_me` uses: participant 2.
    fn paired_players() -> Vec<ParticipantSummary> {
        participants(&real_me(), &paired_game(), None)
    }

    fn by_champion(players: &[ParticipantSummary], champion_id: i64) -> &ParticipantSummary {
        players
            .iter()
            .find(|p| p.champion_id == champion_id)
            .unwrap()
    }

    // --- the end-of-game positions --------------------------------------

    const PAIRED_EOG: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../fixtures/lcu/eog-stats-block-paired.json"
    ));

    /// The paired block with `edit` applied to its JSON first.
    fn paired_eog_with(edit: impl FnOnce(&mut serde_json::Value)) -> EogStatsBlock {
        let mut value: serde_json::Value = serde_json::from_str(PAIRED_EOG).unwrap();
        edit(&mut value);
        serde_json::from_value(value).unwrap()
    }

    /// The end-of-game player for a participant's puuid, to edit in place.
    fn eog_player<'a>(
        value: &'a mut serde_json::Value,
        participant: u32,
    ) -> &'a mut serde_json::Value {
        let puuid = format!("00000000-0000-5000-8000-{participant:012}");
        value["teams"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .flat_map(|t| t["players"].as_array_mut().unwrap().iter_mut())
            .find(|p| p["puuid"] == puuid.as_str())
            .unwrap()
    }

    fn paired_players_with(eog: &EogStatsBlock) -> Vec<ParticipantSummary> {
        participants(&real_me(), &paired_game(), Some(eog))
    }

    fn positions(players: &[ParticipantSummary], team: &str) -> Vec<Option<String>> {
        players
            .iter()
            .filter(|p| p.team.as_deref() == Some(team))
            .map(|p| p.position.clone())
            .collect()
    }

    #[test]
    fn detected_positions_use_the_same_words_as_lane_and_role() {
        for (raw, named) in [
            ("TOP", "Top"),
            ("JUNGLE", "Jungle"),
            ("MIDDLE", "Middle"),
            ("BOTTOM", "Bottom"),
            ("UTILITY", "Support"),
            (" utility ", "Support"),
        ] {
            assert_eq!(detected_position(Some(raw)).as_deref(), Some(named));
        }
        for raw in ["", "NONE", "SUPPORT", "SOMETHING_NEW"] {
            assert_eq!(detected_position(Some(raw)), None, "{raw:?}");
        }
        assert_eq!(detected_position(None), None);
    }

    /// The guess gives two JUNGLE/NONE players a side and is discarded; the
    /// block names all ten, in a list order that is not the document's.
    #[test]
    fn the_block_names_all_ten_where_the_guess_cannot() {
        let guessed = paired_players();
        assert!(guessed.iter().all(|p| p.position.is_none()));

        let players = paired_players_with(&paired_eog_with(|_| {}));
        let named = |champion| by_champion(&players, champion).position.as_deref();
        assert_eq!(named(106), Some("Top"));
        assert_eq!(named(234), Some("Jungle"));
        assert_eq!(named(910), Some("Middle"));
        assert_eq!(named(429), Some("Bottom"));
        assert_eq!(named(223), Some("Support"));
        assert_eq!(named(48), Some("Top"));
        assert_eq!(named(246), Some("Jungle"));
        assert_eq!(named(80), Some("Middle"));
        assert_eq!(named(29), Some("Bottom"));
        assert_eq!(named(26), Some("Support"));
    }

    /// Joined by account: swapping two players' positions in the block moves
    /// them with the players, wherever they sit in the list.
    #[test]
    fn the_join_is_by_account_not_list_order() {
        let block = paired_eog_with(|v| {
            eog_player(v, 6)["detectedTeamPosition"] = "JUNGLE".into();
            eog_player(v, 7)["detectedTeamPosition"] = "TOP".into();
        });
        let players = paired_players_with(&block);
        assert_eq!(
            by_champion(&players, 48).position.as_deref(),
            Some("Jungle")
        );
        assert_eq!(by_champion(&players, 246).position.as_deref(), Some("Top"));
    }

    #[test]
    fn another_games_block_changes_nothing() {
        let block = paired_eog_with(|v| v["gameId"] = 1.into());
        assert_eq!(paired_players_with(&block), paired_players());
    }

    #[test]
    fn a_player_who_matches_no_identity_gets_nothing() {
        let block = paired_eog_with(|v| {
            let p = eog_player(v, 8);
            p["puuid"] = "00000000-0000-5000-8000-0000000000ff".into();
            p["summonerId"] = 1.into();
        });
        let players = paired_players_with(&block);
        assert_eq!(by_champion(&players, 80).position, None);
        assert_eq!(by_champion(&players, 48).position.as_deref(), Some("Top"));
    }

    #[test]
    fn two_players_on_one_account_get_nothing() {
        let block = paired_eog_with(|v| {
            let theirs = eog_player(v, 9)["puuid"].clone();
            eog_player(v, 10)["puuid"] = theirs;
        });
        let players = paired_players_with(&block);
        assert_eq!(by_champion(&players, 29).position, None);
        assert_eq!(by_champion(&players, 26).position, None);
        assert_eq!(by_champion(&players, 48).position.as_deref(), Some("Top"));
    }

    #[test]
    fn summoner_ids_join_when_neither_side_has_a_puuid_to_compare() {
        let block = paired_eog_with(|v| {
            eog_player(v, 8).as_object_mut().unwrap().remove("puuid");
        });
        let players = paired_players_with(&block);
        assert_eq!(
            by_champion(&players, 80).position.as_deref(),
            Some("Middle")
        );
        let block = paired_eog_with(|v| {
            let p = eog_player(v, 8);
            p.as_object_mut().unwrap().remove("puuid");
            p["summonerId"] = 0.into();
        });
        assert_eq!(by_champion(&paired_players_with(&block), 80).position, None);
    }

    #[test]
    fn a_champion_that_differs_refuses_that_player() {
        let block = paired_eog_with(|v| eog_player(v, 8)["championId"] = 99.into());
        let players = paired_players_with(&block);
        assert_eq!(by_champion(&players, 80).position, None);
        assert_eq!(
            by_champion(&players, 29).position.as_deref(),
            Some("Bottom")
        );
    }

    #[test]
    fn a_player_on_the_wrong_side_is_refused() {
        // Participant 8 is on the enemy team; the block puts them on ours.
        let block = paired_eog_with(|v| {
            let mut moved = eog_player(v, 8).clone();
            moved["detectedTeamPosition"] = "MIDDLE".into();
            v["teams"][1]["players"].as_array_mut().unwrap().push(moved);
            let enemy = v["teams"][0]["players"].as_array_mut().unwrap();
            enemy.retain(|p| p["puuid"] != "00000000-0000-5000-8000-000000000008");
        });
        let players = paired_players_with(&block);
        assert_eq!(by_champion(&players, 80).position, None);
    }

    /// Two players on one side with one position prove the block was misread
    /// there; that side's positions go and the other side keeps its own.
    #[test]
    fn a_side_whose_block_positions_repeat_loses_them() {
        let block = paired_eog_with(|v| {
            eog_player(v, 7)["detectedTeamPosition"] = "TOP".into();
        });
        let players = paired_players_with(&block);
        assert!(positions(&players, "CHAOS").iter().all(Option::is_none));
        assert!(positions(&players, "ORDER").iter().all(Option::is_some));
    }

    /// A block that names only some of a side keeps those, and the guess
    /// goes from the whole side where it collides: a duplicate proves it wrong.
    #[test]
    fn a_partial_block_keeps_its_own_positions_and_drops_every_guess_on_the_side() {
        let mut game = paired_game();
        // A guess that is plausible on its own: five distinct positions on the
        // enemy side, with the block naming only the support.
        let lanes = [
            ("TOP", "NONE"),
            ("JUNGLE", "NONE"),
            ("MIDDLE", "SOLO"),
            ("BOTTOM", "CARRY"),
            ("BOTTOM", "SUPPORT"),
        ];
        let mut enemies = game
            .participants
            .iter_mut()
            .filter(|p| p.team_id == Some(200));
        for (lane, role) in lanes {
            let timeline = enemies.next().unwrap().timeline.as_mut().unwrap();
            timeline.lane = Some(lane.into());
            timeline.role = Some(role.into());
        }
        drop(enemies);
        let alone = participants(&real_me(), &game, None);
        assert!(
            positions(&alone, "CHAOS").iter().all(Option::is_some),
            "the guess alone is complete"
        );

        // The block says Trundle (the guessed Top) is the Jungle.
        let mut value: serde_json::Value = serde_json::from_str(PAIRED_EOG).unwrap();
        value["teams"][0]["players"] = serde_json::json!([{
            "puuid": "00000000-0000-5000-8000-000000000006",
            "championId": 48,
            "detectedTeamPosition": "JUNGLE"
        }]);
        let block: EogStatsBlock = serde_json::from_value(value).unwrap();
        let players = participants(&real_me(), &game, Some(&block));
        assert_eq!(
            by_champion(&players, 48).position.as_deref(),
            Some("Jungle")
        );
        for champion in [246, 80, 29, 26] {
            assert_eq!(by_champion(&players, champion).position, None);
        }
    }

    /// Nothing the block does can make an unreadable or other-game document
    /// differ from having none.
    #[test]
    fn an_unreadable_or_absent_block_gives_todays_output() {
        let summoner =
            r#"{"puuid": "00000000-0000-5000-8000-000000000002", "summonerId": 22222222}"#;
        let game = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../fixtures/lcu/match-history-paired.json"
        ));
        let none = participants_from_documents(summoner, game, None).unwrap();
        assert_eq!(none, paired_players());
        let broken = participants_from_documents(summoner, game, Some("{not json")).unwrap();
        assert_eq!(broken, none);
        let with = participants_from_documents(summoner, game, Some(PAIRED_EOG)).unwrap();
        assert_ne!(with, none);
    }

    /// `item6` is the trinket for all ten, and it is kept in `items` too, so
    /// a board read by an older build still carries it.
    #[test]
    fn the_trinket_is_item6() {
        let players = paired_players();
        assert_eq!(players.len(), 10);
        for player in &players {
            let trinket = player.trinket.expect("every player carried a trinket");
            assert!(
                [3340, 3363, 3364].contains(&trinket),
                "{trinket} is not a trinket"
            );
            assert_eq!(player.items.last(), Some(&trinket));
        }
    }

    /// An empty slot is `0` in place. Twitch (29) ended with slot 5 empty, and
    /// flattening drops it, which is exactly why the trinket needs its own
    /// field: `items` alone cannot say it was slot 6.
    #[test]
    fn an_empty_slot_does_not_move_the_trinket() {
        let players = paired_players();
        let twitch = by_champion(&players, 29);
        assert_eq!(twitch.items, vec![1086, 6676, 3031, 2512, 3035, 3340]);
        assert_eq!(twitch.trinket, Some(3340));
    }

    /// `roleBoundItem` is on every participant: real boots for a bot laner,
    /// a zero-gold quest token for everyone else. It is stored as given, and
    /// the row decides what to draw.
    #[test]
    fn the_role_slot_is_read_for_every_participant() {
        let players = paired_players();
        // Kalista (429) and Twitch (29): Gluttonous and Berserker's Greaves.
        assert_eq!(by_champion(&players, 429).role_item, Some(3008));
        assert_eq!(by_champion(&players, 29).role_item, Some(3006));
        // Us, on Viego (234): the jungle token, which is not an item to draw.
        assert_eq!(by_champion(&players, 234).role_item, Some(1209));
        assert!(players.iter().all(|p| p.role_item.is_some()));
    }

    /// Every participant's page, not just ours: `runes_of` used to be called
    /// for us alone, and the document always had all ten.
    #[test]
    fn every_participant_has_a_rune_page() {
        let players = paired_players();
        assert!(players.iter().all(|p| p.keystone_id.is_some()));
        // Qiyana (246), the lane opponent: First Strike, Inspiration/Domination.
        let qiyana = by_champion(&players, 246);
        assert_eq!(
            (
                qiyana.keystone_id,
                qiyana.primary_tree_id,
                qiyana.secondary_tree_id
            ),
            (Some(8369), Some(8300), Some(8100))
        );
    }

    /// **Both sources, the same game.** For each player, the live capture and
    /// match history must agree on the trinket, the page, and the items the
    /// live capture saw. A disagreement here is a parser reading the wrong
    /// slot or the wrong field, on real data, before it reaches a row.
    ///
    /// Joined on team and KDA, not champion: match history gives ids and the
    /// live capture names, and the two are only mapped at runtime. All ten
    /// KDA lines in this game are distinct within a team.
    #[test]
    fn the_two_sources_agree_on_the_same_game() {
        let live: crate::live_client::AllGameData = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../fixtures/live-client/allgamedata-paired.json"
        )))
        .unwrap();
        let live = crate::live_client::events::scoreboard(&live).unwrap();
        let lcu = paired_players();
        assert_eq!(live.players.len(), lcu.len());

        for seen in &live.players {
            let kda = (seen.kills, seen.deaths, seen.assists);
            let mut matches = lcu.iter().filter(|p| {
                p.team.as_deref() == Some(seen.team.as_str())
                    && (p.kills, p.deaths, p.assists) == kda
            });
            let (Some(rebuilt), None) = (matches.next(), matches.next()) else {
                panic!(
                    "{} {kda:?} does not match exactly one participant",
                    seen.champion
                );
            };

            assert_eq!(seen.trinket, rebuilt.trinket, "{}: trinket", seen.champion);
            assert_eq!(seen.items, rebuilt.items, "{}: items", seen.champion);
            let page = seen.runes.as_ref().expect("a live page for every player");
            assert_eq!(
                (
                    Some(page.keystone_id),
                    Some(page.primary_tree_id),
                    Some(page.secondary_tree_id)
                ),
                (
                    rebuilt.keystone_id,
                    rebuilt.primary_tree_id,
                    rebuilt.secondary_tree_id
                ),
                "{}: runes",
                seen.champion
            );
            // The one field only match history has.
            assert_eq!(
                seen.role_item, None,
                "{}: the live capture has no role slot",
                seen.champion
            );
        }
    }

    use super::*;

    fn fixture_me() -> CurrentSummoner {
        serde_json::from_str(
            r#"{"puuid": "my-puuid", "displayName": "", "gameName": "ninja", "tagLine": "NA1"}"#,
        )
        .unwrap()
    }

    #[test]
    fn prefers_the_riot_id_over_the_hollowed_out_display_name() {
        let me: CurrentSummoner = serde_json::from_str(
            r#"{"puuid": "p", "displayName": "", "gameName": "ninja", "tagLine": "NA1"}"#,
        )
        .unwrap();
        assert_eq!(me.display().as_deref(), Some("ninja#NA1"));
    }

    #[test]
    fn reads_the_profile_icon_and_tolerates_its_absence() {
        let me: CurrentSummoner =
            serde_json::from_str(r#"{"gameName": "ninja", "profileIconId": 5367}"#).unwrap();
        assert_eq!(me.profile_icon_id, Some(5367));
        let bare: CurrentSummoner = serde_json::from_str(r#"{"gameName": "ninja"}"#).unwrap();
        assert_eq!(bare.profile_icon_id, None);
    }

    #[test]
    fn falls_back_to_the_display_name_on_a_pre_riot_id_client() {
        let me: CurrentSummoner =
            serde_json::from_str(r#"{"puuid": "p", "displayName": "ninja"}"#).unwrap();
        assert_eq!(me.display().as_deref(), Some("ninja"));
    }

    #[test]
    fn has_no_name_when_the_client_gives_us_nothing_usable() {
        let me: CurrentSummoner =
            serde_json::from_str(r#"{"puuid": "p", "displayName": "  "}"#).unwrap();
        assert_eq!(me.display(), None);
    }

    fn fixture_game(json: &str) -> GameDto {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn extracts_our_stats_from_a_game_with_multiple_participants() {
        let game = fixture_game(
            r#"{
                "gameId": 555,
                "queueId": 420,
                "participants": [
                    {"championId": 1, "participantId": 1, "stats": {"kills": 1, "deaths": 9, "assists": 0, "win": false}},
                    {"championId": 99, "participantId": 2, "stats": {"kills": 7, "deaths": 2, "assists": 5, "win": true}}
                ],
                "participantIdentities": [
                    {"participantId": 1, "player": {"puuid": "someone-else"}},
                    {"participantId": 2, "player": {"puuid": "my-puuid"}}
                ]
            }"#,
        );

        let summary = extract_summary(&fixture_me(), &game).unwrap();
        assert_eq!(
            summary,
            MatchSummary {
                game_id: Some(555),
                queue_id: Some(420),
                champion_id: Some(99),
                win: Some(true),
                kills: Some(7),
                deaths: Some(2),
                assists: Some(5),
                role: None,
                patch: None,
                platform: None,
            }
        );
    }

    /// The shape the LCU's own OpenAPI spec describes: identities carry
    /// `accountId`/`summonerId`/`summonerName` and no `puuid` at all. This
    /// used to fail at *deserialize*, not at the match — `puuid` was a
    /// required `String` — so `fetch_match_summary` would have returned a
    /// parse error for every game ever played.
    #[test]
    fn matches_on_summoner_id_when_the_response_carries_no_puuid() {
        let me: CurrentSummoner = serde_json::from_str(
            r#"{"summonerId": 42, "accountId": 7, "gameName": "ninja", "tagLine": "NA1"}"#,
        )
        .unwrap();
        let game = fixture_game(
            r#"{
                "gameId": 555,
                "queueId": 420,
                "participants": [
                    {"championId": 1, "participantId": 1, "stats": {"kills": 1, "deaths": 9, "assists": 0, "win": false}},
                    {"championId": 99, "participantId": 2, "stats": {"kills": 7, "deaths": 2, "assists": 5, "win": true}}
                ],
                "participantIdentities": [
                    {"participantId": 1, "player": {"summonerId": 11, "accountId": 12, "summonerName": "Someone"}},
                    {"participantId": 2, "player": {"summonerId": 42, "accountId": 7, "summonerName": "Ninja"}}
                ]
            }"#,
        );

        let summary = extract_summary(&me, &game).unwrap();
        assert_eq!(summary.champion_id, Some(99));
        assert_eq!(summary.win, Some(true));
    }

    /// Third key down. A client that sends neither of the first two still
    /// resolves rather than silently losing every game's metadata.
    #[test]
    fn falls_all_the_way_through_to_account_id() {
        let me: CurrentSummoner = serde_json::from_str(r#"{"accountId": 7}"#).unwrap();
        let game = fixture_game(
            r#"{
                "gameId": 555,
                "queueId": 420,
                "participants": [
                    {"championId": 99, "participantId": 2, "stats": {"kills": 7, "deaths": 2, "assists": 5, "win": true}}
                ],
                "participantIdentities": [
                    {"participantId": 2, "player": {"accountId": 7}}
                ]
            }"#,
        );

        assert_eq!(extract_summary(&me, &game).unwrap().champion_id, Some(99));
    }

    /// The LCU writes `summonerId: 0` for a participant it will not name.
    /// If zero joined to zero, the first anonymous player in the list
    /// would become "us" and their KDA would land on our VOD.
    #[test]
    fn a_zeroed_out_identity_never_matches_even_another_zero() {
        let me: CurrentSummoner =
            serde_json::from_str(r#"{"summonerId": 0, "accountId": 0}"#).unwrap();
        let game = fixture_game(
            r#"{
                "gameId": 555,
                "queueId": 420,
                "participants": [
                    {"championId": 99, "participantId": 2, "stats": {"kills": 7, "deaths": 2, "assists": 5, "win": true}}
                ],
                "participantIdentities": [
                    {"participantId": 2, "player": {"summonerId": 0, "accountId": 0}}
                ]
            }"#,
        );

        assert!(matches!(
            extract_summary(&me, &game),
            Err(MatchDataError::ParticipantNotFound(555))
        ));
    }

    /// Two people who both have a puuid and whose puuids differ are two
    /// different people, full stop. Falling through to the next key on a
    /// mismatch would let a stale or shared account id override the most
    /// authoritative identifier in the response.
    #[test]
    fn a_puuid_mismatch_does_not_fall_through_to_the_weaker_keys() {
        let me: CurrentSummoner =
            serde_json::from_str(r#"{"puuid": "mine", "summonerId": 42}"#).unwrap();
        let identity: PlayerIdentity =
            serde_json::from_str(r#"{"puuid": "theirs", "summonerId": 42}"#).unwrap();

        assert!(!me.is_me(&identity));
    }

    #[test]
    fn errors_when_our_puuid_is_not_in_the_game() {
        let game = fixture_game(
            r#"{
                "gameId": 555,
                "queueId": 420,
                "participants": [
                    {"championId": 1, "participantId": 1, "stats": {"kills": 1, "deaths": 9, "assists": 0, "win": false}}
                ],
                "participantIdentities": [
                    {"participantId": 1, "player": {"puuid": "someone-else"}}
                ]
            }"#,
        );

        assert!(matches!(
            extract_summary(&fixture_me(), &game),
            Err(MatchDataError::ParticipantNotFound(555))
        ));
    }

    // --- role -----------------------------------------------------------

    fn timeline(json: &str) -> ParticipantTimeline {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_bottom_lane_duo_is_told_apart_by_its_role() {
        assert_eq!(
            position(Some(&timeline(
                r#"{"lane": "BOTTOM", "role": "DUO_SUPPORT"}"#
            ))),
            Some("Support".to_string())
        );
        assert_eq!(
            position(Some(&timeline(
                r#"{"lane": "BOTTOM", "role": "DUO_CARRY"}"#
            ))),
            Some("Bottom".to_string())
        );
    }

    #[test]
    fn a_solo_lane_needs_no_role_at_all() {
        assert_eq!(
            position(Some(&timeline(r#"{"lane": "MIDDLE", "role": "SOLO"}"#))),
            Some("Middle".to_string())
        );
        assert_eq!(
            position(Some(&timeline(r#"{"lane": "JUNGLE"}"#))),
            Some("Jungle".to_string())
        );
    }

    /// A lane this mapping doesn't know is left NULL rather than written
    /// through raw. One column holding both `"Support"` and `"DUO_SUPPORT"`
    /// is one nothing can group by.
    #[test]
    fn an_unrecognized_lane_is_nothing_rather_than_a_passthrough() {
        assert_eq!(position(Some(&timeline(r#"{"lane": "NONE"}"#))), None);
        assert_eq!(position(Some(&timeline("{}"))), None);
        assert_eq!(position(None), None);
    }

    #[test]
    fn the_patch_comes_off_the_game_version_whole() {
        let game = fixture_game(
            r#"{
                "gameId": 555,
                "queueId": 420,
                "gameVersion": "15.3.412.9873",
                "participants": [
                    {"championId": 99, "participantId": 2, "timeline": {"lane": "TOP", "role": "SOLO"},
                     "stats": {"kills": 7, "deaths": 2, "assists": 5, "win": true}}
                ],
                "participantIdentities": [{"participantId": 2, "player": {"puuid": "my-puuid"}}]
            }"#,
        );

        let summary = extract_summary(&fixture_me(), &game).unwrap();
        assert_eq!(summary.patch.as_deref(), Some("15.3.412.9873"));
        assert_eq!(summary.role.as_deref(), Some("Top"));
    }

    // --- the end-of-game stats block ------------------------------------

    fn eog(json: &str) -> EogStatsBlock {
        serde_json::from_str(json).unwrap()
    }

    /// The reason this endpoint is tried first: the outcome falls out of
    /// two booleans, with no participant list to join ourselves against.
    #[test]
    fn the_outcome_comes_off_the_team_flags_with_no_join() {
        let block = eog(r#"{
                "gameId": 555,
                "championId": 99,
                "summonerId": 42,
                "teams": [
                    {"isPlayerTeam": false, "isWinningTeam": false, "players": []},
                    {"isPlayerTeam": true, "isWinningTeam": true, "players": [
                        {"summonerId": 42, "stats": {"CHAMPIONS_KILLED": 7, "NUM_DEATHS": 2, "ASSISTS": 5}}
                    ]}
                ]
            }"#);

        let summary = extract_eog(&block);
        assert_eq!(summary.win, Some(true));
        assert_eq!(summary.champion_id, Some(99));
        assert_eq!(
            (summary.kills, summary.deaths, summary.assists),
            (Some(7), Some(2), Some(5))
        );
    }

    /// The stats keys are a legacy enum this repo has never seen on the
    /// wire, and the values may arrive as strings. Neither may cost us the
    /// outcome, which is the field that actually matters.
    #[test]
    fn an_unreadable_scoreboard_still_yields_the_outcome() {
        let block = eog(r#"{
                "gameId": 555,
                "summonerId": 42,
                "teams": [
                    {"isPlayerTeam": true, "isWinningTeam": false, "players": [
                        {"summonerId": 42, "stats": {"SOME_FUTURE_SPELLING": 7}}
                    ]}
                ]
            }"#);

        let summary = extract_eog(&block);
        assert_eq!(summary.win, Some(false));
        assert_eq!(summary.kills, None);
        assert!(
            !summary.is_empty(),
            "an outcome on its own is worth writing"
        );
    }

    #[test]
    fn scoreboard_numbers_sent_as_strings_still_parse() {
        let block = eog(r#"{
                "summonerId": 42,
                "teams": [{"isPlayerTeam": true, "isWinningTeam": true, "players": [
                    {"summonerId": 42, "stats": {"CHAMPIONS_KILLED": "7", "NUM_DEATHS": "2", "ASSISTS": "5"}}
                ]}]
            }"#);

        let summary = extract_eog(&block);
        assert_eq!(
            (summary.kills, summary.deaths, summary.assists),
            (Some(7), Some(2), Some(5))
        );
    }

    /// A block with no player team flagged tells us nothing, and "nothing"
    /// must not read as a loss.
    #[test]
    fn a_block_that_names_no_player_team_is_empty_not_a_loss() {
        let block = eog(r#"{"teams": [{"isWinningTeam": true, "players": []}]}"#);
        let summary = extract_eog(&block);
        assert_eq!(summary.win, None);
        assert!(summary.is_empty());
    }

    #[test]
    fn an_unrecognized_block_shape_degrades_to_empty() {
        assert!(extract_eog(&eog("{}")).is_empty());
    }

    // --- merging the two sources ----------------------------------------

    /// The eog block cannot have matched the wrong player, so where both
    /// sources answer it keeps its answer; match history only fills what
    /// it left blank.
    #[test]
    fn match_history_fills_the_gaps_without_overwriting_the_eog_block() {
        let mut summary = MatchSummary {
            champion_id: Some(99),
            win: Some(true),
            kills: Some(7),
            ..Default::default()
        };
        summary.fill_gaps_from(MatchSummary {
            game_id: Some(555),
            queue_id: Some(420),
            champion_id: Some(1),
            win: Some(false),
            kills: Some(0),
            deaths: Some(9),
            assists: Some(1),
            role: Some("Middle".to_string()),
            patch: Some("15.3.412.9873".to_string()),
            platform: Some("OC1".to_string()),
        });

        assert_eq!(
            summary.platform.as_deref(),
            Some("OC1"),
            "the eog block has none"
        );
        assert_eq!(summary.win, Some(true), "the un-joined source wins");
        assert_eq!(summary.champion_id, Some(99));
        assert_eq!(summary.kills, Some(7));
        // Everything the eog block had no answer for comes across.
        assert_eq!(summary.deaths, Some(9));
        assert_eq!(summary.queue_id, Some(420));
        assert_eq!(summary.role.as_deref(), Some("Middle"));
        assert_eq!(summary.patch.as_deref(), Some("15.3.412.9873"));
    }

    #[test]
    fn a_summary_carrying_only_a_platform_is_still_empty() {
        let summary = MatchSummary {
            platform: Some("OC1".to_string()),
            ..Default::default()
        };
        assert!(summary.is_empty());
    }

    const GAME_DOC: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../fixtures/lcu/match-history-game.json"
    ));
    const PAIRED_DOC: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../fixtures/lcu/match-history-paired.json"
    ));

    fn game_id_of(doc: &str) -> i64 {
        serde_json::from_str::<serde_json::Value>(doc).unwrap()["gameId"]
            .as_i64()
            .unwrap()
    }

    #[test]
    fn the_summary_carries_the_documents_platform() {
        let game = real_game();
        let summary = extract_summary(&real_me(), &game).unwrap();
        assert_eq!(summary.platform.as_deref(), Some("OC1"));
        let summary = extract_summary(&real_me(), &paired_game()).unwrap();
        assert_eq!(summary.platform.as_deref(), Some("OC1"));
    }

    #[test]
    fn a_match_document_names_its_platform() {
        for doc in [GAME_DOC, PAIRED_DOC] {
            assert_eq!(
                platform_from_match_document(doc, game_id_of(doc)).as_deref(),
                Some("OC1")
            );
        }
    }

    /// The participants' identities carry a `platformId` too, and it is an
    /// account's, not the match's.
    #[test]
    fn only_the_top_level_key_is_the_platform() {
        let mut doc: serde_json::Value = serde_json::from_str(PAIRED_DOC).unwrap();
        let id = doc["gameId"].as_i64().unwrap();
        doc.as_object_mut().unwrap().remove("platformId");
        let text = doc.to_string();
        assert!(text.contains("platformId"), "the players still carry one");
        assert_eq!(platform_from_match_document(&text, id), None);
    }

    #[test]
    fn a_platform_is_stored_as_spelled_and_empty_is_none() {
        let id = game_id_of(PAIRED_DOC);
        let with = |value: &str| {
            let mut doc: serde_json::Value = serde_json::from_str(PAIRED_DOC).unwrap();
            doc["platformId"] = serde_json::Value::String(value.to_string());
            doc.to_string()
        };
        assert_eq!(platform_from_match_document(&with(""), id), None);
        assert_eq!(
            platform_from_match_document(&with("euw1"), id).as_deref(),
            Some("euw1")
        );
        assert_eq!(
            platform_from_match_document(&with(" OC1"), id).as_deref(),
            Some(" OC1")
        );
    }

    #[test]
    fn a_document_of_another_game_or_no_json_has_no_platform() {
        let id = game_id_of(PAIRED_DOC);
        assert_eq!(platform_from_match_document(PAIRED_DOC, id + 1), None);
        assert_eq!(platform_from_match_document("not json", id), None);
        assert_eq!(platform_from_match_document("{}", id), None);
    }

    /// A summary that established nothing is not an answer. Writing one
    /// would burn the retry loop's budget on a row that gained no columns.
    #[test]
    fn a_summary_carrying_only_a_queue_id_is_still_empty() {
        let summary = MatchSummary {
            game_id: Some(555),
            queue_id: Some(420),
            ..Default::default()
        };
        assert!(summary.is_empty());
    }

    // --- position vocabulary and the plausibility guard ----------------

    fn timeline_of(lane: &str, role: &str) -> ParticipantTimeline {
        timeline(&format!(r#"{{"lane": "{lane}", "role": "{role}"}}"#))
    }

    /// **The client sends `SUPPORT`, not `DUO_SUPPORT`.** This was written
    /// against the older spelling, so every support fell through to the
    /// bottom-lane arm and was labelled `Bottom` — in the `role` column as
    /// well as in the matchup. Confirmed against a real captured game.
    #[test]
    fn a_support_is_recognised_under_both_spellings() {
        assert_eq!(
            position(Some(&timeline_of("BOTTOM", "SUPPORT"))).as_deref(),
            Some("Support")
        );
        assert_eq!(
            position(Some(&timeline_of("BOTTOM", "DUO_SUPPORT"))).as_deref(),
            Some("Support")
        );
        assert_eq!(
            position(Some(&timeline_of("BOT", "SUPPORT"))).as_deref(),
            Some("Support")
        );
        // The carry spellings both still land on Bottom, which is the arm
        // below and was never the problem.
        assert_eq!(
            position(Some(&timeline_of("BOTTOM", "CARRY"))).as_deref(),
            Some("Bottom")
        );
        assert_eq!(
            position(Some(&timeline_of("BOTTOM", "DUO_CARRY"))).as_deref(),
            Some("Bottom")
        );
    }

    fn with_positions(side: &str, pairs: &[(&str, &str)]) -> Vec<ParticipantSummary> {
        pairs
            .iter()
            .map(|(lane, role)| ParticipantSummary {
                team: Some(side.to_string()),
                position: position(Some(&timeline_of(lane, role))),
                ..Default::default()
            })
            .collect()
    }

    /// **The real game that exposed this.** Riot put a jungler with Smite and
    /// 154 camps at `BOTTOM`/`SUPPORT` and a bot-lane Ashe at `JUNGLE`,
    /// leaving one side holding two supports and the other two junglers. Five
    /// players share five positions, so a duplicate is proof the inference is
    /// wrong rather than a close call — and the whole side is dropped.
    #[test]
    fn a_side_with_duplicate_positions_is_discarded_whole() {
        // Team 100 as the client actually reported it.
        let mut ours = with_positions(
            "ORDER",
            &[
                ("JUNGLE", "NONE"),
                ("BOTTOM", "SUPPORT"),
                ("TOP", "SOLO"),
                ("BOTTOM", "CARRY"),
                ("BOTTOM", "SUPPORT"),
            ],
        );
        assert!(
            ours.iter().any(|p| p.position.is_some()),
            "two supports before"
        );
        discard_implausible_positions(&mut ours);
        assert!(
            ours.iter().all(|p| p.position.is_none()),
            "a side with two supports describes no real game"
        );

        // Team 200, which had two junglers.
        let mut theirs = with_positions(
            "CHAOS",
            &[
                ("TOP", "SOLO"),
                ("JUNGLE", "NONE"),
                ("MIDDLE", "SOLO"),
                ("JUNGLE", "NONE"),
                ("BOTTOM", "SOLO"),
            ],
        );
        discard_implausible_positions(&mut theirs);
        assert!(theirs.iter().all(|p| p.position.is_none()));
    }

    /// A coherent side is left exactly as it came — the guard must not cost
    /// the matchup on games where the inference actually worked.
    #[test]
    fn a_coherent_side_keeps_its_positions() {
        let mut side = with_positions(
            "ORDER",
            &[
                ("TOP", "SOLO"),
                ("JUNGLE", "NONE"),
                ("MIDDLE", "SOLO"),
                ("BOTTOM", "CARRY"),
                ("BOTTOM", "SUPPORT"),
            ],
        );
        discard_implausible_positions(&mut side);
        let named: Vec<&str> = side.iter().filter_map(|p| p.position.as_deref()).collect();
        assert_eq!(named, vec!["Top", "Jungle", "Middle", "Bottom", "Support"]);
    }

    /// One broken side does not cost the other one its positions: they are
    /// separate inferences and only one of them has failed.
    #[test]
    fn one_broken_side_does_not_take_the_other_with_it() {
        let mut both = with_positions(
            "ORDER",
            &[
                ("TOP", "SOLO"),
                ("JUNGLE", "NONE"),
                ("MIDDLE", "SOLO"),
                ("BOTTOM", "CARRY"),
                ("BOTTOM", "SUPPORT"),
            ],
        );
        both.extend(with_positions(
            "CHAOS",
            &[("JUNGLE", "NONE"), ("JUNGLE", "NONE")],
        ));

        discard_implausible_positions(&mut both);
        assert!(
            both.iter()
                .filter(|p| p.team.as_deref() == Some("ORDER"))
                .all(|p| p.position.is_some()),
            "the coherent side survives"
        );
        assert!(
            both.iter()
                .filter(|p| p.team.as_deref() == Some("CHAOS"))
                .all(|p| p.position.is_none()),
            "the broken one does not"
        );
    }
}
