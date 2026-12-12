use super::*;
use crate::mp4::media::{
    self,
    tests::{assert_media_not_read, full},
};
use crate::mp4::write::{Track, Writer};
use serde_json::Value;
use std::io::Cursor;
use std::path::PathBuf;

// ----------------------------------------------------------------- the checks

fn track(handler: &str, entry: &str) -> TrackFacts {
    TrackFacts {
        handler: Some(handler.into()),
        sample_entry: Some(entry.into()),
        width: (handler == "vide").then_some(1920),
        height: (handler == "vide").then_some(1080),
        timescale: 1000,
        duration: 10_000,
        sample_count: 600,
        sample_bytes: 1_000_000,
    }
}

/// A ten-second file that passes: 1.25 MB, so 1 Mbps.
fn passing() -> Media {
    Media {
        file_len: 1_250_000,
        first_box: Some("ftyp".into()),
        brands: vec!["isom".into(), "mp41".into()],
        moov_offset: Some(32),
        moov_complete: true,
        first_mdat_offset: Some(4000),
        first_moof_offset: None,
        mvex: false,
        movie_timescale: 1000,
        movie_duration: 10_000,
        track_count: 2,
        tracks: vec![track("vide", "avc1"), track("soun", "mp4a")],
    }
}

fn refused(media: &Media, declared: f64) -> (&'static str, String) {
    let r = check(media, declared).unwrap_err();
    (r.check, r.detail)
}

#[test]
fn a_file_that_passes_gives_its_figures() {
    let f = check(&passing(), 10.0).unwrap();
    assert_eq!(f.video.codec, "h264");
    assert_eq!((f.video.width, f.video.height), (1920, 1080));
    assert_eq!(f.video.fps, 60.0);
    assert_eq!(f.video.bitrate_kbps, 800);
    assert_eq!(f.audio_kbps, [800]);
}

#[test]
fn container_needs_ftyp_first_and_an_mp4_brand() {
    let mut m = passing();
    m.first_box = Some("free".into());
    assert_eq!(refused(&m, 10.0).0, "container");
    m.first_box = None;
    assert_eq!(refused(&m, 10.0).0, "container");
    let mut m = passing();
    m.brands = vec!["qt  ".into()];
    assert_eq!(refused(&m, 10.0).0, "container");
    m.brands = vec!["qt  ".into(), "mp42".into()];
    assert!(check(&m, 10.0).is_ok(), "a compatible brand is enough");
}

#[test]
fn index_position_needs_moov_first_and_a_file_that_is_not_fragmented() {
    let edits: [fn(&mut Media); 6] = [
        |m| m.moov_offset = None,
        |m| m.moov_complete = false,
        |m| m.first_mdat_offset = None,
        |m| m.first_mdat_offset = Some(8),
        |m| m.mvex = true,
        |m| m.first_moof_offset = Some(5000),
    ];
    for edit in edits {
        let mut m = passing();
        edit(&mut m);
        assert_eq!(refused(&m, 10.0).0, "indexPosition");
    }
}

#[test]
fn video_needs_exactly_one_h264_track() {
    let mut m = passing();
    m.tracks[0].handler = Some("hint".into());
    assert_eq!(refused(&m, 10.0).0, "video");
    let mut m = passing();
    m.tracks.push(track("vide", "avc1"));
    assert_eq!(refused(&m, 10.0).0, "video");
    let mut m = passing();
    m.tracks[0].sample_entry = Some("hvc1".into());
    assert_eq!(
        refused(&m, 10.0),
        ("video", "the codec is hvc1, not avc1".into())
    );
}

#[test]
fn audio_needs_one_to_eight_aac_tracks() {
    let mut m = passing();
    m.tracks.truncate(1);
    assert_eq!(refused(&m, 10.0).0, "audio");
    for n in [1u32, 8] {
        let mut m = passing();
        m.tracks.truncate(1);
        m.tracks.extend((0..n).map(|_| track("soun", "mp4a")));
        m.track_count = 1 + n;
        assert!(check(&m, 10.0).is_ok(), "{n}");
    }
    let mut m = passing();
    m.tracks.extend((0..8).map(|_| track("soun", "mp4a")));
    assert_eq!(refused(&m, 10.0).0, "audio");
    let mut m = passing();
    m.tracks[1].sample_entry = Some("Opus".into());
    assert_eq!(refused(&m, 10.0).0, "audio");
    let mut m = passing();
    m.track_count = 70;
    assert_eq!(refused(&m, 10.0).0, "audio");
}

#[test]
fn duration_is_within_two_seconds_and_three_hours() {
    assert!(check(&passing(), 12.0).is_ok());
    assert_eq!(refused(&passing(), 12.1).0, "duration");
    assert_eq!(refused(&passing(), 7.9).0, "duration");
    assert_eq!(refused(&passing(), f64::NAN).0, "duration");
    let edits: [fn(&mut Media); 2] = [|m| m.movie_duration = 0, |m| m.movie_timescale = 0];
    for edit in edits {
        let mut m = passing();
        edit(&mut m);
        assert_eq!(
            refused(&m, 10.0),
            ("duration", "the file gives no duration".into())
        );
    }
    let mut m = passing();
    m.movie_duration = 3 * 3600 * 1000;
    m.file_len = 3 * 3600 * 125_000;
    assert!(check(&m, 10_800.0).is_ok());
    m.movie_duration += 1000;
    assert_eq!(refused(&m, 10_801.0).0, "duration");
}

#[test]
fn frame_size_is_at_most_4k() {
    let mut m = passing();
    (m.tracks[0].width, m.tracks[0].height) = (Some(3840), Some(2160));
    assert!(check(&m, 10.0).is_ok());
    (m.tracks[0].width, m.tracks[0].height) = (Some(3841), Some(2160));
    assert_eq!(refused(&m, 10.0).0, "frameSize");
    (m.tracks[0].width, m.tracks[0].height) = (Some(3840), Some(2161));
    assert_eq!(refused(&m, 10.0).0, "frameSize");
    (m.tracks[0].width, m.tracks[0].height) = (None, None);
    assert_eq!(refused(&m, 10.0).0, "frameSize");
    (m.tracks[0].width, m.tracks[0].height) = (Some(0), Some(1080));
    assert_eq!(refused(&m, 10.0).0, "frameSize");
}

#[test]
fn average_bitrate_is_between_half_and_forty_megabits() {
    let mut m = passing();
    m.file_len = 625_000;
    assert!(check(&m, 10.0).is_ok(), "0.5 Mbps");
    m.file_len = 624_999;
    assert_eq!(refused(&m, 10.0).0, "averageBitrate");
    m.file_len = 50_000_000;
    assert!(check(&m, 10.0).is_ok(), "40 Mbps");
    m.file_len = 50_000_001;
    assert_eq!(refused(&m, 10.0).0, "averageBitrate");
}

#[test]
fn checks_run_in_the_order_of_the_table() {
    let mut m = passing();
    m.movie_duration = 40_000_000;
    m.tracks[0].width = Some(9999);
    assert_eq!(
        refused(&m, 10.0).0,
        "duration",
        "over 3 hours breaks the bitrate too"
    );
    let mut m = passing();
    m.brands = vec![];
    m.mvex = true;
    assert_eq!(refused(&m, 10.0).0, "container");
}

#[test]
fn a_figure_the_file_does_not_give_is_a_refusal_not_a_guess() {
    let mut m = passing();
    m.tracks[0].sample_bytes = 0;
    assert_eq!(refused(&m, 10.0).0, "averageBitrate");
    let mut m = passing();
    m.tracks[1].sample_bytes = 0;
    assert_eq!(refused(&m, 10.0).0, "averageBitrate");
    let mut m = passing();
    m.tracks[0].sample_count = 0;
    assert_eq!(
        refused(&m, 10.0),
        ("video", "the video gives no frame rate".into())
    );
}

#[test]
fn a_track_with_no_duration_of_its_own_uses_the_movies() {
    let mut m = passing();
    m.tracks[0].duration = 0;
    assert_eq!(check(&m, 10.0).unwrap().video.fps, 60.0);
    m.tracks[0].duration = 20_000;
    assert_eq!(check(&m, 10.0).unwrap().video.fps, 30.0);
}

#[test]
fn the_refusal_reads_as_the_server_says_it() {
    let r = check(&passing(), 20.0).unwrap_err();
    assert_eq!(r.message(), "duration: 10.0 s in the file, 20.0 s declared");
    assert_eq!(
        r.stored(),
        "refused before upload: NOT_A_RECORDING: duration: 10.0 s in the file, 20.0 s declared"
    );
    assert_eq!(r.to_string(), r.stored());
}

// ------------------------------------------------------------------- fixtures

const SECONDS: f64 = 0.5;
const VIDEO_FRAMES: usize = 15;
const VIDEO_SAMPLE: usize = 3000;
const AUDIO_FRAMES: usize = 24;
const AUDIO_SAMPLE: usize = 320;

fn bx(kind: &str, body: &[u8]) -> Vec<u8> {
    let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind.as_bytes());
    out.extend_from_slice(body);
    out
}

fn mhd(kind: &str, timescale: u32, duration: u32) -> Vec<u8> {
    let mut b = vec![0u8; 8];
    b.extend(timescale.to_be_bytes());
    b.extend(duration.to_be_bytes());
    b.extend([0u8; 4]);
    full(kind, 0, &b)
}

fn tkhd(id: u32, width: u32, height: u32) -> Vec<u8> {
    let mut b = vec![0u8; 8];
    b.extend(id.to_be_bytes());
    b.extend([0u8; 60]);
    b.extend((width << 16).to_be_bytes());
    b.extend((height << 16).to_be_bytes());
    full("tkhd", 0, &b)
}

fn stsz(count: usize, size: usize) -> Vec<u8> {
    let mut b = vec![0u8; 4];
    b.extend((count as u32).to_be_bytes());
    (0..count).for_each(|_| b.extend((size as u32).to_be_bytes()));
    full("stsz", 0, &b)
}

fn flat_track(video: bool, id: u32) -> Vec<u8> {
    let mut entry = vec![0u8; 6];
    entry.extend([0, 1]);
    let (kind, handler, timescale, duration, count, size) = if video {
        entry.extend([0u8; 16]);
        entry.extend([1920u16.to_be_bytes(), 1080u16.to_be_bytes()].concat());
        entry.extend([0u8; 50]);
        ("avc1", b"vide", 90_000, 45_000, VIDEO_FRAMES, VIDEO_SAMPLE)
    } else {
        entry.extend([0u8; 8]);
        entry.extend([0, 2, 0, 16, 0, 0, 0, 0, 0xBB, 0x80, 0, 0]);
        ("mp4a", b"soun", 48_000, 24_576, AUDIO_FRAMES, AUDIO_SAMPLE)
    };
    let mut stsd = 1u32.to_be_bytes().to_vec();
    stsd.extend(bx(kind, &entry));
    let mut stbl = full("stsd", 0, &stsd);
    stbl.extend(stsz(count, size));
    let mut hdlr = vec![0u8; 4];
    hdlr.extend_from_slice(handler);
    hdlr.extend([0u8; 12]);
    let mut mdia = mhd("mdhd", timescale, duration);
    mdia.extend(full("hdlr", 0, &hdlr));
    mdia.extend(bx("minf", &bx("stbl", &stbl)));
    let mut trak = if video {
        tkhd(id, 1920, 1080)
    } else {
        tkhd(id, 0, 0)
    };
    trak.extend(bx("mdia", &mdia));
    bx("trak", &trak)
}

/// A file with the layout `recorder::remux::remux_faststart` gives (`moov`
/// before `mdat`, no fragments), built box by box, with `audio` audio tracks.
fn flat(audio: usize) -> Vec<u8> {
    let mut moov = mhd("mvhd", 1000, (SECONDS * 1000.0) as u32);
    moov.extend(flat_track(true, 1));
    (0..audio).for_each(|i| moov.extend(flat_track(false, 2 + i as u32)));
    let mut mdat = vec![0u8; VIDEO_FRAMES * VIDEO_SAMPLE + audio * AUDIO_FRAMES * AUDIO_SAMPLE];
    // Not zeros, so nothing about the file is a run of one byte.
    mdat.iter_mut()
        .enumerate()
        .for_each(|(i, b)| *b = ((i * 7 + i / 251) % 251) as u8);
    let mut file = bx("ftyp", b"isom\0\0\x02\0isomiso2avc1mp41");
    file.extend(bx("moov", &moov));
    file.extend(bx("mdat", &mdat));
    file
}

/// Where the boxes at `path` start, in file order.
fn boxes_at(bytes: &[u8], path: &[&str]) -> Vec<usize> {
    fn walk(b: &[u8], start: usize, end: usize, path: &[&str], out: &mut Vec<usize>) {
        let mut at = start;
        while at + 8 <= end {
            let size = u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize;
            if size < 8 || at + size > end {
                break;
            }
            if &b[at + 4..at + 8] == path[0].as_bytes() {
                if path.len() == 1 {
                    out.push(at);
                } else {
                    walk(b, at + 8, at + size, &path[1..], out);
                }
            }
            at += size;
        }
    }
    let mut out = Vec::new();
    walk(bytes, 0, bytes.len(), path, &mut out);
    out
}

fn put(bytes: &mut [u8], at: usize, with: &[u8]) {
    bytes[at..at + with.len()].copy_from_slice(with);
}

/// `good` with one thing changed. Offsets are from the start of a box: the
/// sample entry's type is at 20 in `stsd`, the entry's width and height at 48
/// and 50; `tkhd` holds them in 16.16 at 84 and 88; the handler type is at 16
/// in `hdlr`; `mvhd`'s duration is at 24.
fn broken(name: &str) -> Vec<u8> {
    let mut b = flat(2);
    let stsd = boxes_at(&b, &["moov", "trak", "mdia", "minf", "stbl", "stsd"]);
    let mvhd = boxes_at(&b, &["moov", "mvhd"])[0];
    let tkhd = boxes_at(&b, &["moov", "trak", "tkhd"])[0];
    match name {
        "container-brand" => put(&mut b, 8, b"qt  \0\0\0\0qt  qt  qt  qt  "),
        "container-free-first" => b = [bx("free", &[0; 8]), b].concat(),
        "index-after-mdat" => {
            let moov = boxes_at(&b, &["moov"])[0];
            let mdat = boxes_at(&b, &["mdat"])[0];
            let (head, rest) = b.split_at(moov);
            let (moov_bytes, mdat_bytes) = rest.split_at(mdat - moov);
            b = [head, mdat_bytes, moov_bytes].concat();
        }
        "video-hvc1" => put(&mut b, stsd[0] + 20, b"hvc1"),
        "video-no-track" => {
            let hdlr = boxes_at(&b, &["moov", "trak", "mdia", "hdlr"])[0];
            put(&mut b, hdlr + 16, b"text");
        }
        "audio-opus" => put(&mut b, stsd[1] + 20, b"Opus"),
        "duration-over-3-hours" => put(&mut b, mvhd + 24, &11_000_000u32.to_be_bytes()),
        "frame-size-4096" => {
            put(&mut b, stsd[0] + 48, &4096u16.to_be_bytes());
            put(&mut b, tkhd + 84, &(4096u32 << 16).to_be_bytes());
        }
        "bitrate-too-low" => put(&mut b, mvhd + 24, &5000u32.to_be_bytes()),
        "bitrate-too-high" => put(&mut b, mvhd + 24, &10u32.to_be_bytes()),
        other => panic!("no case {other}"),
    }
    b
}

/// What the recorder's own writer leaves: a fragmented file.
fn fragmented() -> Vec<u8> {
    const SPS: [u8; 27] = [
        0x67, 0x64, 0x00, 0x2a, 0xac, 0xd9, 0x40, 0x78, 0x02, 0x27, 0xe5, 0xc0, 0x44, 0x00, 0x00,
        0x03, 0x00, 0x04, 0x00, 0x00, 0x03, 0x01, 0xe0, 0x3c, 0x60, 0xc6, 0x58,
    ];
    const PPS: [u8; 4] = [0x68, 0xeb, 0xe3, 0xcb];
    let dir = std::env::temp_dir().join(format!("kage-preflight-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("fragmented.mp4");
    let tracks = vec![
        Track::h264(&SPS, &PPS).unwrap(),
        Track::aac_lc(48_000, 2).unwrap(),
    ];
    let mut w = Writer::create(&path, tracks).unwrap();
    for i in 0..VIDEO_FRAMES {
        let mut sample = vec![0, 0, 0, 1, if i == 0 { 0x65 } else { 0x41 }];
        sample.resize(VIDEO_SAMPLE, 0x5A);
        w.write_sample(0, i as u64 * 3000, 3000, i == 0, &sample)
            .unwrap();
    }
    for i in 0..AUDIO_FRAMES {
        w.write_sample(1, i as u64 * 1024, 1024, true, &[0x21; AUDIO_SAMPLE])
            .unwrap();
    }
    w.finish().unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    bytes
}

/// Every committed file, as the generator makes it now.
fn made() -> Vec<(&'static str, Vec<u8>)> {
    let mut files = vec![
        ("good", flat(2)),
        ("fragmented", fragmented()),
        ("audio-none", flat(0)),
        ("audio-nine", flat(9)),
    ];
    for name in [
        "container-brand",
        "container-free-first",
        "index-after-mdat",
        "video-hvc1",
        "video-no-track",
        "audio-opus",
        "duration-over-3-hours",
        "frame-size-4096",
        "bitrate-too-low",
        "bitrate-too-high",
    ] {
        files.push((name, broken(name)));
    }
    files
}

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/preflight")
}

/// Writes `fixtures/preflight/*.mp4`. Run by hand after the layout of a file
/// changes: `cargo test cloud::preflight::tests::write_the_fixtures -- --ignored`.
#[test]
#[ignore = "writes the committed fixtures"]
fn write_the_fixtures() {
    std::fs::create_dir_all(dir()).unwrap();
    for (name, bytes) in made() {
        std::fs::write(dir().join(format!("{name}.mp4")), bytes).unwrap();
    }
}

#[test]
fn the_committed_files_are_what_the_generator_makes_now() {
    let mut expected: Vec<String> = Vec::new();
    for (name, bytes) in made() {
        let committed = std::fs::read(dir().join(format!("{name}.mp4"))).unwrap_or_default();
        assert!(
            committed == bytes,
            "{name}.mp4 differs from what the generator makes: run write_the_fixtures"
        );
        expected.push(format!("{name}.mp4"));
    }
    let mut on_disk: Vec<String> = std::fs::read_dir(dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".mp4"))
        .collect();
    on_disk.sort();
    expected.sort();
    assert_eq!(on_disk, expected, "a file nothing makes");
}

#[test]
fn every_case_in_the_table_gives_its_expected_result() {
    let table: Value =
        serde_json::from_slice(&std::fs::read(dir().join("cases.json")).unwrap()).unwrap();
    let cases = table.as_array().unwrap();
    assert!(cases.len() >= 14);
    for case in cases {
        let (name, file) = (
            case["case"].as_str().unwrap(),
            case["file"].as_str().unwrap(),
        );
        let bytes = std::fs::read(dir().join(file)).unwrap();
        let declared = case["durationS"].as_f64().unwrap();
        let media = media::read(&mut Cursor::new(bytes)).unwrap();
        match (&case["expect"], check(&media, declared)) {
            (Value::String(s), Ok(figures)) if s == "pass" => {
                let video = &case["video"];
                assert_eq!(video["codec"], "h264", "{name}");
                assert_eq!(video["width"], figures.video.width, "{name}");
                assert_eq!(video["height"], figures.video.height, "{name}");
                assert_eq!(video["fps"].as_f64().unwrap(), figures.video.fps, "{name}");
                assert_eq!(video["bitrateKbps"], figures.video.bitrate_kbps, "{name}");
                let audio = case["audio"].as_array().unwrap();
                assert_eq!(audio.len(), figures.audio_kbps.len(), "{name}");
                for (i, (want, kbps)) in audio.iter().zip(&figures.audio_kbps).enumerate() {
                    assert_eq!(want["index"], i, "{name}");
                    assert_eq!(want["codec"], "aac", "{name}");
                    assert_eq!(want["bitrateKbps"], *kbps, "{name}");
                }
            }
            (Value::Object(o), Err(r)) => {
                assert_eq!(o["refused"], r.check, "{name}: {}", r.message())
            }
            (want, got) => panic!("{name}: wanted {want}, got {got:?}"),
        }
    }
}

#[test]
fn the_good_file_is_read_without_reading_its_media() {
    assert_media_not_read(std::fs::read(dir().join("good.mp4")).unwrap());
    let mut big = flat(2);
    big.extend(bx("mdat", &vec![9u8; 3_000_000]));
    assert_media_not_read(big);
}
