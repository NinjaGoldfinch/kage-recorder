use super::*;
use crate::db::documents::DocumentKind;
use crate::db::review::ReviewInput;
use crate::db::{Db, NewMarker, NewRecording, NewSample};
use serde_json::json;
use std::collections::BTreeSet;

fn marker(id: i64, game: f64, video: f64, payload: &str) -> MarkerRow {
    MarkerRow {
        id,
        recording_id: 1,
        game_time_s: game,
        video_time_s: video,
        kind: "kill".into(),
        payload_json: payload.into(),
    }
}

fn sample(game: f64, video: f64) -> SampleRow {
    SampleRow {
        id: 1,
        recording_id: 1,
        game_time_s: game,
        video_time_s: video,
        our_team: Some("ORDER".into()),
        gold_diff: Some(-120.5),
        kill_diff: Some(2),
        cs_diff: Some(-4),
        our_gold: Some(1500.0),
        our_level: Some(6),
    }
}

fn keys(v: &Value) -> BTreeSet<String> {
    v.as_object().unwrap().keys().cloned().collect()
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| s.to_string()).collect()
}

#[test]
fn the_offset_is_worked_out_from_the_rows_sent() {
    // One sample, with a marker or without, is not a running clock.
    let both = document(&[marker(1, 60.0, 68.0, "{}")], &[sample(12.0, 20.25)], None);
    assert_eq!(both.recording_offset_ms, None);
    assert_eq!(
        document(&[], &[sample(12.0, 20.25)], None).recording_offset_ms,
        None
    );
    // Three in a row are, and an earlier marker with another offset does not
    // decide it.
    let run = [
        sample(12.0, 20.25),
        sample(13.0, 21.25),
        sample(14.0, 22.25),
    ];
    assert_eq!(
        document(&[marker(1, 1.0, 3.0, "{}")], &run, None).recording_offset_ms,
        Some(-8_250)
    );
    // Gold-only rows were placed through an earlier offset, so a run of them
    // before the samples does not decide it either.
    let gold = [1.0, 2.0, 3.0].map(|t| SampleRow {
        gold_diff: Some(100.0),
        kill_diff: None,
        cs_diff: None,
        ..sample(t, t + 0.9)
    });
    let rows: Vec<SampleRow> = gold.into_iter().chain(run).collect();
    assert_eq!(document(&[], &rows, None).recording_offset_ms, Some(-8_250));
    assert_eq!(document(&[], &[], None).recording_offset_ms, None);
    // No row with two finite clocks.
    let nan = document(
        &[marker(1, f64::NAN, 1.0, "{}")],
        &[sample(f64::INFINITY, 2.0)],
        None,
    );
    assert_eq!(nan.recording_offset_ms, None);
}

#[test]
fn nan_and_infinity_go_as_null_the_times_included() {
    let mut s = sample(f64::NAN, f64::INFINITY);
    s.gold_diff = Some(f64::NEG_INFINITY);
    s.our_gold = Some(f64::NAN);
    let doc = document(&[marker(1, f64::NAN, 3.0, "{}")], &[s], None);
    let wire: Value = serde_json::from_slice(&encode(&doc).unwrap()).unwrap();
    assert_eq!(wire["markers"][0]["gameTimeS"], Value::Null);
    assert_eq!(wire["markers"][0]["videoTimeS"], json!(3.0));
    let s = &wire["samples"][0];
    for key in ["gameTimeS", "videoTimeS", "goldDiff", "ourGold"] {
        assert_eq!(s[key], Value::Null, "{key}");
    }
    assert_eq!(s["killDiff"], json!(2));
}

#[test]
fn a_marker_payload_is_an_object_and_one_that_does_not_parse_is_null() {
    let doc = document(
        &[
            marker(1, 1.0, 2.0, r#"{"victim":"Ahri"}"#),
            marker(2, 1.0, 2.0, "not json"),
        ],
        &[],
        None,
    );
    assert_eq!(doc.markers[0].payload, json!({ "victim": "Ahri" }));
    assert_eq!(doc.markers[1].payload, Value::Null);
}

#[test]
fn a_document_over_the_limit_is_not_encoded() {
    let big = "x".repeat(MAX_BYTES);
    let doc = document(&[], &[], Some(&json!({ "players": big }).to_string()));
    match encode(&doc) {
        Err(Unsendable::TooLarge(len)) => assert!(len > MAX_BYTES),
        other => panic!("{other:?}"),
    }
    let small = document(&[], &[], Some(r#"{"players":[]}"#));
    assert!(encode(&small).unwrap().len() < MAX_BYTES);
}

/// The exact set of fields, and nothing from the places that are never sent.
#[test]
fn the_fields_are_exactly_these_and_nothing_private_is_in_the_bytes() {
    let db = Db::open_temporary().unwrap();
    let id = db
        .insert_recording(&NewRecording {
            path: "a.mp4".into(),
            started_at: 1,
            finished_at: Some(2),
            diagnostics_json: Some(r#"{"device":"SENTINEL-DIAGNOSTICS-MIC"}"#.into()),
            audio_tracks_json: Some(r#"[{"name":"SENTINEL-AUDIO-HEADSET"}]"#.into()),
            scoreboard_json: Some(
                r#"{"our_team":"ORDER","players":[{"champion":"Ahri","gold_earned":10}]}"#.into(),
            ),
            ..Default::default()
        })
        .unwrap();
    // `games` is given an offset that is not the one the rows say, to show
    // that the document works its own out and never reads it.
    let run = |offset: f64| {
        [12.0, 13.0, 14.0].map(|game_time_s| NewSample {
            game_time_s,
            video_time_s: game_time_s + offset,
            our_team: Some("ORDER".into()),
            gold_diff: Some(5.0),
            kill_diff: Some(1),
            ..Default::default()
        })
    };
    db.insert_samples(id, &run(8.0)).unwrap();
    let game = db.open_game_for_review(id, 5).unwrap();
    assert_eq!(
        db.get_game_review(game)
            .unwrap()
            .unwrap()
            .game
            .recording_offset_ms,
        Some(-8_000)
    );
    db.delete_samples(id).unwrap();
    db.insert_markers(
        id,
        &[NewMarker {
            game_time_s: 12.0,
            video_time_s: 20.25,
            kind: "kill".into(),
            payload_json: r#"{"victim":"Ahri"}"#.into(),
        }],
    )
    .unwrap();
    db.insert_samples(id, &run(8.25)).unwrap();
    db.put_document(id, DocumentKind::Match, r#"{"note":"SENTINEL-ARCHIVE"}"#, 1)
        .unwrap();
    db.upsert_review(
        game,
        &ReviewInput {
            free_notes: "SENTINEL-NOTES".into(),
            ..Default::default()
        },
    )
    .unwrap();

    let recording = db.get_recording(id).unwrap().unwrap();
    let doc = document(
        &db.get_markers(id).unwrap(),
        &db.get_samples(id).unwrap(),
        recording.scoreboard_json.as_deref(),
    );
    let bytes = encode(&doc).unwrap();
    let wire: Value = serde_json::from_slice(&bytes).unwrap();

    assert_eq!(
        keys(&wire),
        set(&[
            "schemaVersion",
            "recordingOffsetMs",
            "markers",
            "samples",
            "scoreboard"
        ])
    );
    assert_eq!(wire["schemaVersion"], json!(1));
    assert_eq!(wire["recordingOffsetMs"], json!(-8_250));
    assert_eq!(
        keys(&wire["markers"][0]),
        set(&["kind", "gameTimeS", "videoTimeS", "payload"])
    );
    assert!(wire["markers"][0]["payload"].is_object());
    assert_eq!(
        keys(&wire["samples"][0]),
        set(&[
            "gameTimeS",
            "videoTimeS",
            "ourTeam",
            "goldDiff",
            "killDiff",
            "csDiff",
            "ourGold",
            "ourLevel"
        ])
    );
    // The recorder's own keys, not re-keyed.
    assert_eq!(keys(&wire["scoreboard"]), set(&["our_team", "players"]));
    assert_eq!(
        keys(&wire["scoreboard"]["players"][0]),
        set(&["champion", "gold_earned"])
    );

    let text = String::from_utf8(bytes).unwrap();
    assert!(!text.contains("SENTINEL"), "{text}");
}

#[test]
fn a_recording_with_no_scoreboard_sends_null() {
    let wire = serde_json::to_value(document(&[], &[], None)).unwrap();
    assert_eq!(wire["scoreboard"], Value::Null);
    assert_eq!(wire["markers"], json!([]));
}

#[test]
fn only_identifier_characters_make_a_vod_path() {
    assert!(usable("VOD1"));
    assert!(usable("a_b-C9"));
    assert!(!usable(""));
    assert!(!usable("../x"));
    assert!(!usable("a/b"));
}
