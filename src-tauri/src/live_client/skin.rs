//! Which skin the recording player wore, read from one `allgamedata`
//! snapshot.
//!
//! Pure: the poll, the archive pass and the tests all call [`our_skin`], so
//! a live read and a later read of the archived document cannot disagree.

use serde_json::Value;

use super::events::{AllGameData, PlayerEntry, names_match};

/// The skin number in `allPlayers[].skinID`, which is the number within the
/// champion (Data Dragon's `skins[].num`). A chroma reports its own number
/// and it is returned as read.
///
/// Only an integer counts. A missing value, a string, a float and a negative
/// number are no skin. A value of 1000 or more is read as Riot's full skin
/// id (champion id times 1000, plus the number) and becomes the number. The
/// live client has not been seen to send one; this is defensive.
pub fn skin_number(raw: &Value) -> Option<i64> {
    let n = raw.as_i64()?;
    (n >= 0).then_some(n % 1000)
}

/// Our own skin, matched on the Riot ID and never on `summonerName`, which is
/// the champion's name for the other nine players and the same for all ten in
/// One for All.
///
/// With a usable `activePlayer.riotId` (not empty and not `#`) the match is
/// on that alone, exactly, so another player with our game name and a
/// different tag is no rival. Only without one does a non-empty
/// `riotIdGameName` stand in. Two entries that match, or none, give `None`:
/// no skin is better than another player's.
pub fn our_skin(snapshot: &AllGameData) -> Option<i64> {
    let active = snapshot.active_player.as_ref()?;
    let id = active.riot_id.trim();
    let mut matches: Vec<&PlayerEntry> = if !id.is_empty() && id != "#" {
        snapshot
            .all_players
            .iter()
            .filter(|p| p.riot_id.trim() == id)
            .collect()
    } else {
        let name = active.riot_id_game_name.trim();
        if name.is_empty() {
            return None;
        }
        snapshot
            .all_players
            .iter()
            .filter(|p| names_match(&p.riot_id_game_name, name))
            .collect()
    };
    if matches.len() != 1 {
        return None;
    }
    skin_number(matches.remove(0).skin_id.as_ref()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(json: &str) -> AllGameData {
        serde_json::from_str(json).unwrap()
    }

    fn captured() -> AllGameData {
        read(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../fixtures/live-client/captured-allgamedata.json"
        )))
    }

    fn same_champion() -> AllGameData {
        read(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../fixtures/live-client/skin-same-champion.json"
        )))
    }

    #[test]
    fn the_captured_game_gives_our_skin() {
        assert_eq!(our_skin(&captured()), Some(6));
    }

    #[test]
    fn a_chroma_is_read_as_the_game_reports_it() {
        let snapshot = captured();
        let nasus = snapshot
            .all_players
            .iter()
            .find(|p| p.champion_name == "Nasus")
            .unwrap();
        assert_eq!(skin_number(nasus.skin_id.as_ref().unwrap()), Some(23));
    }

    #[test]
    fn another_player_on_our_champion_is_not_us() {
        assert_eq!(our_skin(&same_champion()), Some(3));
    }

    #[test]
    fn a_shared_game_name_with_another_tag_does_not_make_it_ambiguous() {
        // The fixture's third player has our `riotIdGameName` and tag OTHER.
        let snapshot = same_champion();
        assert_eq!(snapshot.all_players[2].riot_id_game_name, "Placeholder");
        assert_eq!(our_skin(&snapshot), Some(3));
    }

    #[test]
    fn the_game_name_stands_in_only_without_a_usable_riot_id() {
        let mut snapshot = same_champion();
        snapshot.active_player.as_mut().unwrap().riot_id = "#".into();
        // Two entries share the game name: no guess.
        assert_eq!(our_skin(&snapshot), None);
        snapshot.all_players[2].riot_id_game_name = "Third".into();
        assert_eq!(our_skin(&snapshot), Some(3));
    }

    #[test]
    fn no_riot_id_at_all_is_no_skin() {
        let mut snapshot = same_champion();
        let active = snapshot.active_player.as_mut().unwrap();
        active.riot_id = String::new();
        active.riot_id_game_name = String::new();
        assert_eq!(our_skin(&snapshot), None);
        snapshot.active_player = None;
        assert_eq!(our_skin(&snapshot), None);
    }

    #[test]
    fn two_entries_with_our_riot_id_give_none() {
        let mut snapshot = same_champion();
        snapshot.all_players[0].riot_id = "Placeholder#TAG".into();
        assert_eq!(our_skin(&snapshot), None);
    }

    #[test]
    fn skin_number_reads_only_a_non_negative_integer() {
        assert_eq!(skin_number(&json!(null)), None);
        assert_eq!(skin_number(&json!("6")), None);
        assert_eq!(skin_number(&json!(6.5)), None);
        assert_eq!(skin_number(&json!(-1)), None);
        assert_eq!(skin_number(&json!(0)), Some(0));
        assert_eq!(skin_number(&json!(999)), Some(999));
        assert_eq!(skin_number(&json!(1006)), Some(6));
        assert_eq!(skin_number(&json!(23006)), Some(6));
    }

    #[test]
    fn an_odd_skin_id_costs_the_skin_and_not_the_poll() {
        let mut value: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../fixtures/live-client/skin-same-champion.json"
        )))
        .unwrap();
        value["allPlayers"][1]["skinID"] = json!("three");
        let snapshot: AllGameData = serde_json::from_value(value).unwrap();
        assert_eq!(our_skin(&snapshot), None);
        assert_eq!(snapshot.all_players.len(), 3);
    }
}
