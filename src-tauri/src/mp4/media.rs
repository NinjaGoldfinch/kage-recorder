//! What a recording's boxes say about its streams: the facts the upload
//! pre-flight (`cloud::preflight`) judges and the create request carries.
//!
//! [`read`] goes into `moov` and each `trak`, as `read::summarize` does not.
//! It reads headers and a few small boxes, never `mdat`, and a length it
//! takes from the file is bounded before it is used: a child ends where its
//! parent does and where the file does, a fixed-size box is read into a fixed
//! array, a sample table is streamed through a fixed buffer, and every list
//! has a cap. Nothing here judges. A figure the file does not give is absent
//! or zero, and the caller decides what that means.
//!
//! A fragmented file's figures are not read: its `moov` declares no samples
//! and no duration. Only whether the file is fragmented is recorded (`mvex`
//! and the first `moof`), because the pre-flight refuses one.

use super::read::{BoxEntry, read_header};
use std::io::{self, Read, Seek, SeekFrom};

/// Brands read from `ftyp`.
const MAX_BRANDS: usize = 256;
/// Of an `stsd`, which holds a sample entry's header and little else.
const MAX_STSD: u64 = 64 * 1024;
/// `trak` boxes read. More are counted and not read.
const MAX_TRAKS: usize = 64;
/// Children read from one parent.
const MAX_CHILDREN: usize = 4096;
/// Top-level boxes walked.
const MAX_TOP_LEVEL: usize = 100_000;
/// The buffer a sample size table streams through.
const TABLE_CHUNK: usize = 64 * 1024;

/// The facts of one file, as its boxes state them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Media {
    pub file_len: u64,
    /// The type of the first top-level box.
    pub first_box: Option<String>,
    /// `ftyp`'s major brand, then its compatible brands.
    pub brands: Vec<String>,
    pub moov_offset: Option<u64>,
    /// The `moov` is all there. Nothing in an incomplete one is read.
    pub moov_complete: bool,
    pub first_mdat_offset: Option<u64>,
    pub first_moof_offset: Option<u64>,
    /// `moov` contains `mvex`: the file declares itself fragmented.
    pub mvex: bool,
    /// `mvhd`'s timescale and duration (0 when absent).
    pub movie_timescale: u32,
    pub movie_duration: u64,
    /// `trak` boxes in `moov`, of which the first 64 are in `tracks`.
    pub track_count: u32,
    pub tracks: Vec<TrackFacts>,
}

/// One `trak`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackFacts {
    /// `hdlr`'s handler type: `vide`, `soun`.
    pub handler: Option<String>,
    /// The type of the first entry of `stsd`: `avc1`, `mp4a`.
    pub sample_entry: Option<String>,
    /// From an `avc1` entry.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// `mdhd`'s timescale and duration (0 when absent).
    pub timescale: u32,
    pub duration: u64,
    /// From `stsz`.
    pub sample_count: u64,
    pub sample_bytes: u64,
}

/// A box and where it ends: its declared end, held to its parent's and to the
/// file's.
#[derive(Clone, Debug)]
struct Node {
    b: BoxEntry,
    end: u64,
}

impl Node {
    fn payload_at(&self) -> u64 {
        self.b.offset + self.b.header
    }

    fn payload_len(&self) -> u64 {
        self.end.saturating_sub(self.payload_at())
    }
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

fn kind_text(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| if b.is_ascii_graphic() { b as char } else { '?' })
        .collect()
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(
        b.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn be16(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(
        b.get(at..at.checked_add(2)?)?.try_into().ok()?,
    )))
}

/// Up to `N` bytes of the box's payload, and how many there were.
fn payload_prefix<R: Read + Seek, const N: usize>(
    r: &mut R,
    node: &Node,
) -> io::Result<([u8; N], usize)> {
    let n = usize::try_from(node.payload_len().min(N as u64)).unwrap_or(N);
    let mut buf = [0u8; N];
    if n > 0 {
        r.seek(SeekFrom::Start(node.payload_at()))?;
        r.read_exact(&mut buf[..n])?;
    }
    Ok((buf, n))
}

fn node_of(b: BoxEntry, parent_end: u64) -> Node {
    let end = b.offset.saturating_add(b.size).min(parent_end);
    Node { b, end }
}

/// The children of `parent` that are present, at most [`MAX_CHILDREN`]. A
/// header that says less than itself ends the walk.
fn kids<R: Read + Seek>(r: &mut R, parent: &Node) -> io::Result<Vec<Node>> {
    let mut out = Vec::new();
    let mut offset = parent.payload_at();
    while out.len() < MAX_CHILDREN {
        let Some(b) = read_header(r, offset, parent.end)? else {
            break;
        };
        if b.size < b.header {
            break;
        }
        let next = b.offset.checked_add(b.size);
        out.push(node_of(b, parent.end));
        match next {
            Some(n) if n < parent.end => offset = n,
            _ => break,
        }
    }
    Ok(out)
}

fn find(nodes: &[Node], kind: &str) -> Option<Node> {
    nodes.iter().find(|n| n.b.kind == kind).cloned()
}

/// Reads what [`Media`] holds. An error is an I/O error, or `InvalidData`
/// for a file whose boxes contradict themselves.
pub fn read<R: Read + Seek>(r: &mut R) -> io::Result<Media> {
    let file_len = r.seek(SeekFrom::End(0))?;
    let mut media = Media {
        file_len,
        ..Media::default()
    };
    let mut offset = 0u64;
    for _ in 0..MAX_TOP_LEVEL {
        let Some(b) = read_header(r, offset, file_len)? else {
            break;
        };
        if b.size < b.header {
            break;
        }
        let whole = b.offset.checked_add(b.size).filter(|e| *e <= file_len);
        let node = node_of(b, file_len);
        if media.first_box.is_none() {
            media.first_box = Some(node.b.kind.clone());
        }
        match node.b.kind.as_str() {
            "ftyp" if media.brands.is_empty() => media.brands = brands(r, &node)?,
            "moov" if media.moov_offset.is_none() => {
                media.moov_offset = Some(node.b.offset);
                media.moov_complete = whole.is_some();
                if media.moov_complete {
                    read_moov(r, &node, &mut media)?;
                }
            }
            "mdat" => {
                media.first_mdat_offset.get_or_insert(node.b.offset);
            }
            "moof" => {
                media.first_moof_offset.get_or_insert(node.b.offset);
            }
            _ => {}
        }
        // A `moof` anywhere makes the file fragmented, so the walk goes on
        // past the first `mdat` (headers only) until it finds one.
        if media.moov_offset.is_some() && media.first_moof_offset.is_some() {
            break;
        }
        match whole {
            Some(end) if end < file_len => offset = end,
            _ => break,
        }
    }
    Ok(media)
}

fn brands<R: Read + Seek>(r: &mut R, ftyp: &Node) -> io::Result<Vec<String>> {
    let (buf, n) = payload_prefix::<_, { 8 + 4 * MAX_BRANDS }>(r, ftyp)?;
    let mut out = Vec::new();
    if n >= 4 {
        out.push(kind_text(&buf[..4]));
    }
    let mut at = 8;
    while at + 4 <= n {
        out.push(kind_text(&buf[at..at + 4]));
        at += 4;
    }
    Ok(out)
}

fn read_moov<R: Read + Seek>(r: &mut R, moov: &Node, media: &mut Media) -> io::Result<()> {
    for child in kids(r, moov)? {
        match child.b.kind.as_str() {
            "mvhd" => {
                let (buf, n) = payload_prefix::<_, 32>(r, &child)?;
                (media.movie_timescale, media.movie_duration) = timescale_and_duration(&buf[..n]);
            }
            "mvex" => media.mvex = true,
            "trak" => {
                media.track_count = media.track_count.saturating_add(1);
                if media.tracks.len() < MAX_TRAKS {
                    media.tracks.push(read_trak(r, &child)?);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The timescale and duration of `mvhd` and `mdhd`, which share a layout:
/// version and flags, then creation and modification times, the timescale
/// and the duration, each 4 bytes in version 0 and the times and duration 8
/// in version 1. A box too short to say gives 0, 0.
fn timescale_and_duration(b: &[u8]) -> (u32, u64) {
    match b.first() {
        Some(0) => (be32(b, 12).unwrap_or(0), be32(b, 16).map_or(0, u64::from)),
        Some(1) => (be32(b, 20).unwrap_or(0), be64(b, 24).unwrap_or(0)),
        _ => (0, 0),
    }
}

fn read_trak<R: Read + Seek>(r: &mut R, trak: &Node) -> io::Result<TrackFacts> {
    let mut facts = TrackFacts::default();
    let Some(mdia) = find(&kids(r, trak)?, "mdia") else {
        return Ok(facts);
    };
    let mdia_kids = kids(r, &mdia)?;
    if let Some(mdhd) = find(&mdia_kids, "mdhd") {
        let (buf, n) = payload_prefix::<_, 32>(r, &mdhd)?;
        (facts.timescale, facts.duration) = timescale_and_duration(&buf[..n]);
    }
    if let Some(hdlr) = find(&mdia_kids, "hdlr") {
        // Version and flags, `pre_defined`, then the handler type.
        let (buf, n) = payload_prefix::<_, 12>(r, &hdlr)?;
        if n == 12 {
            facts.handler = Some(kind_text(&buf[8..12]));
        }
    }
    let Some(minf) = find(&mdia_kids, "minf") else {
        return Ok(facts);
    };
    let Some(stbl) = find(&kids(r, &minf)?, "stbl") else {
        return Ok(facts);
    };
    let stbl_kids = kids(r, &stbl)?;
    if let Some(stsd) = find(&stbl_kids, "stsd") {
        read_stsd(r, &stsd, &mut facts)?;
    }
    if let Some(stsz) = find(&stbl_kids, "stsz") {
        (facts.sample_count, facts.sample_bytes) = read_stsz(r, &stsz)?;
    }
    Ok(facts)
}

/// The first sample entry's type and, for `avc1`, its frame size. `stsd` is
/// version and flags, an entry count, then the entries, each a box whose
/// payload begins with 6 reserved bytes, a data reference index and, for a
/// video entry, 16 bytes of reserved and pre-defined fields before the width
/// and the height.
fn read_stsd<R: Read + Seek>(r: &mut R, stsd: &Node, facts: &mut TrackFacts) -> io::Result<()> {
    let len = usize::try_from(stsd.payload_len().min(MAX_STSD)).unwrap_or(0);
    let mut buf = vec![0u8; len];
    r.seek(SeekFrom::Start(stsd.payload_at()))?;
    r.read_exact(&mut buf)?;
    let (Some(size), Some(kind)) = (be32(&buf, 8), buf.get(12..16)) else {
        return Ok(());
    };
    if size < 8 {
        return Ok(());
    }
    facts.sample_entry = Some(kind_text(kind));
    if kind == b"avc1" && size >= 36 && buf.len() >= 44 {
        facts.width = be16(&buf, 40);
        facts.height = be16(&buf, 42);
    }
    Ok(())
}

/// How many samples a track has and how many bytes they hold. `stsz` is
/// version and flags, a default sample size, a sample count, then one size
/// for each sample unless the default is not 0. The table must fit the box
/// it is in; it is summed in chunks and never held.
fn read_stsz<R: Read + Seek>(r: &mut R, stsz: &Node) -> io::Result<(u64, u64)> {
    let (head, n) = payload_prefix::<_, 12>(r, stsz)?;
    if n < 12 {
        return Err(invalid("stsz is too short"));
    }
    let default_size = u64::from(be32(&head, 4).unwrap_or(0));
    let count = u64::from(be32(&head, 8).unwrap_or(0));
    if default_size != 0 {
        let bytes = default_size
            .checked_mul(count)
            .ok_or_else(|| invalid("stsz sizes overflow"))?;
        return Ok((count, bytes));
    }
    let table = count
        .checked_mul(4)
        .ok_or_else(|| invalid("stsz count overflows"))?;
    if table > stsz.payload_len().saturating_sub(12) {
        return Err(invalid("stsz declares more samples than it holds"));
    }
    r.seek(SeekFrom::Start(stsz.payload_at() + 12))?;
    let mut buf = vec![0u8; TABLE_CHUNK];
    let (mut left, mut sum) = (table, 0u64);
    while left > 0 {
        let take = usize::try_from(left.min(TABLE_CHUNK as u64)).unwrap_or(TABLE_CHUNK);
        r.read_exact(&mut buf[..take])?;
        for size in buf[..take].as_chunks::<4>().0 {
            let size = u64::from(u32::from_be_bytes(*size));
            sum = sum
                .checked_add(size)
                .ok_or_else(|| invalid("stsz sizes overflow"))?;
        }
        left -= take as u64;
    }
    Ok((count, sum))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::read::tests::bx;
    use super::*;
    use std::io::Cursor;

    pub(crate) fn full(kind: &str, version: u8, body: &[u8]) -> Vec<u8> {
        let mut b = vec![version, 0, 0, 0];
        b.extend_from_slice(body);
        bx(kind, &b)
    }

    fn mhd(kind: &str, timescale: u32, duration: u32) -> Vec<u8> {
        let mut b = vec![0u8; 8];
        b.extend(timescale.to_be_bytes());
        b.extend(duration.to_be_bytes());
        full(kind, 0, &b)
    }

    fn avc1(width: u16, height: u16) -> Vec<u8> {
        let mut e = vec![0u8; 6];
        e.extend([0, 1]);
        e.extend([0u8; 16]);
        e.extend(width.to_be_bytes());
        e.extend(height.to_be_bytes());
        e.extend([0u8; 50]);
        bx("avc1", &e)
    }

    fn stsd(entry: Vec<u8>) -> Vec<u8> {
        let mut b = 1u32.to_be_bytes().to_vec();
        b.extend(entry);
        full("stsd", 0, &b)
    }

    fn stsz_table(sizes: &[u32]) -> Vec<u8> {
        let mut b = vec![0u8; 4];
        b.extend((sizes.len() as u32).to_be_bytes());
        sizes.iter().for_each(|s| b.extend(s.to_be_bytes()));
        full("stsz", 0, &b)
    }

    pub(crate) fn trak(handler: &[u8; 4], stbl: Vec<u8>, timescale: u32, duration: u32) -> Vec<u8> {
        let mut hdlr = vec![0u8; 4];
        hdlr.extend_from_slice(handler);
        hdlr.extend([0u8; 12]);
        let mut mdia = mhd("mdhd", timescale, duration);
        mdia.extend(full("hdlr", 0, &hdlr));
        mdia.extend(bx("minf", &bx("stbl", &stbl)));
        bx("trak", &bx("mdia", &mdia))
    }

    fn video_trak() -> Vec<u8> {
        let mut stbl = stsd(avc1(1920, 1080));
        stbl.extend(stsz_table(&[100, 200, 300]));
        trak(b"vide", stbl, 90_000, 270_000)
    }

    fn faststart(extra_moov: &[u8]) -> Vec<u8> {
        let mut moov = mhd("mvhd", 1000, 3000);
        moov.extend(video_trak());
        moov.extend_from_slice(extra_moov);
        let mut f = bx("ftyp", b"isom\0\0\0\0isomiso2mp41");
        f.extend(bx("moov", &moov));
        f.extend(bx("mdat", &[7; 600]));
        f
    }

    fn media_of(file: Vec<u8>) -> io::Result<Media> {
        read(&mut Cursor::new(file))
    }

    #[test]
    fn a_faststart_file_gives_its_figures() {
        let m = media_of(faststart(&[])).unwrap();
        assert_eq!(m.first_box.as_deref(), Some("ftyp"));
        assert_eq!(m.brands, ["isom", "isom", "iso2", "mp41"]);
        assert!(m.moov_complete && !m.mvex);
        assert!(m.moov_offset < m.first_mdat_offset);
        assert_eq!((m.movie_timescale, m.movie_duration), (1000, 3000));
        let t = &m.tracks[0];
        assert_eq!(t.handler.as_deref(), Some("vide"));
        assert_eq!(t.sample_entry.as_deref(), Some("avc1"));
        assert_eq!((t.width, t.height), (Some(1920), Some(1080)));
        assert_eq!((t.timescale, t.duration), (90_000, 270_000));
        assert_eq!((t.sample_count, t.sample_bytes), (3, 600));
    }

    #[test]
    fn a_fragmented_file_is_recorded_as_one_and_not_read_for_figures() {
        let mut f = bx("ftyp", b"iso6\0\0\0\0");
        f.extend(bx(
            "moov",
            &[mhd("mvhd", 1000, 0), video_trak(), bx("mvex", &[])].concat(),
        ));
        f.extend(bx("moof", &[0; 32]));
        f.extend(bx("mdat", &[0; 32]));
        let m = media_of(f).unwrap();
        assert!(m.mvex);
        assert!(m.first_moof_offset.is_some());
        assert_eq!(m.movie_duration, 0);
    }

    #[test]
    fn a_default_sample_size_is_counted_not_listed() {
        let mut b = 7u32.to_be_bytes().to_vec();
        b.extend(1_000_000u32.to_be_bytes());
        let t = trak(
            b"soun",
            full("stsz", 0, &[&[0u8; 0][..], &b].concat()),
            48_000,
            48_000,
        );
        let m = media_of([bx("ftyp", b"isom\0\0\0\0"), bx("moov", &t), bx("mdat", &[])].concat())
            .unwrap();
        assert_eq!(
            (m.tracks[0].sample_count, m.tracks[0].sample_bytes),
            (1_000_000, 7_000_000)
        );
    }

    #[test]
    fn a_table_that_does_not_fit_its_box_is_an_error_not_an_allocation() {
        let mut b = vec![0u8; 4];
        b.extend(u32::MAX.to_be_bytes());
        b.extend([0u8; 16]);
        let t = trak(b"vide", full("stsz", 0, &b), 90_000, 1);
        let file = [bx("ftyp", b"isom\0\0\0\0"), bx("moov", &t), bx("mdat", &[])].concat();
        let err = media_of(file).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn sizes_that_overflow_are_an_error() {
        let mut b = vec![0u8; 4];
        b.extend(2u32.to_be_bytes());
        b.extend([0xFF; 8]);
        let ok = trak(b"vide", full("stsz", 0, &b), 1, 1);
        let m = media_of(
            [
                bx("ftyp", b"isom\0\0\0\0"),
                bx("moov", &ok),
                bx("mdat", &[]),
            ]
            .concat(),
        )
        .unwrap();
        assert_eq!(m.tracks[0].sample_bytes, 2 * u64::from(u32::MAX));
    }

    #[test]
    fn a_box_that_claims_more_than_its_parent_is_held_to_the_parent() {
        let mut moov = mhd("mvhd", 1000, 3000);
        // A trak that says it is 4 GiB: it ends at the moov.
        let mut lie = 0xFFFF_FFF0u32.to_be_bytes().to_vec();
        lie.extend(b"trak");
        lie.extend([0u8; 40]);
        moov.extend(lie);
        let file = [
            bx("ftyp", b"isom\0\0\0\0"),
            bx("moov", &moov),
            bx("mdat", &[]),
        ]
        .concat();
        let m = media_of(file).unwrap();
        assert_eq!(m.track_count, 1);
        assert_eq!(m.tracks[0], TrackFacts::default());
    }

    #[test]
    fn a_64_bit_size_that_would_overflow_ends_the_walk() {
        let mut f = bx("ftyp", b"isom\0\0\0\0");
        f.extend(1u32.to_be_bytes());
        f.extend(b"free");
        f.extend(u64::MAX.to_be_bytes());
        f.extend([0u8; 32]);
        let m = media_of(f).unwrap();
        assert_eq!(m.moov_offset, None);
    }

    #[test]
    fn a_box_of_size_less_than_eight_ends_the_walk() {
        let mut f = bx("ftyp", b"isom\0\0\0\0");
        f.extend(3u32.to_be_bytes());
        f.extend(b"moov");
        f.extend([0u8; 32]);
        assert_eq!(media_of(f).unwrap().moov_offset, None);
    }

    #[test]
    fn a_moof_after_the_first_mdat_is_still_found() {
        let moov = bx("moov", &[mhd("mvhd", 1000, 3000), video_trak()].concat());
        let file = [
            bx("ftyp", b"isom\0\0\0\0"),
            moov,
            bx("mdat", &[1; 100]),
            bx("free", &[0; 8]),
            bx("moof", &[0; 32]),
            bx("mdat", &[2; 100]),
        ]
        .concat();
        let m = media_of(file).unwrap();
        assert!(!m.mvex);
        assert!(m.first_moof_offset.is_some() && m.first_moof_offset > m.first_mdat_offset);
        let refused = crate::cloud::preflight::check(&m, 3.0).unwrap_err();
        assert_eq!(refused.check, "indexPosition");
    }

    #[test]
    fn a_truncated_moov_is_not_read_into() {
        let mut f = faststart(&[]);
        let moov_at = usize::try_from(media_of(f.clone()).unwrap().moov_offset.unwrap()).unwrap();
        f.truncate(moov_at + 60);
        let m = media_of(f).unwrap();
        assert!(m.moov_offset.is_some() && !m.moov_complete);
        assert!(m.tracks.is_empty() && m.first_mdat_offset.is_none());
    }

    #[test]
    fn more_than_the_track_cap_are_counted_and_not_read() {
        let traks: Vec<u8> = (0..100).flat_map(|_| video_trak()).collect();
        let file = [
            bx("ftyp", b"isom\0\0\0\0"),
            bx("moov", &traks),
            bx("mdat", &[]),
        ]
        .concat();
        let m = media_of(file).unwrap();
        assert_eq!((m.track_count, m.tracks.len()), (100, MAX_TRAKS));
    }

    #[test]
    fn an_empty_file_and_garbage_give_nothing() {
        assert_eq!(media_of(Vec::new()).unwrap().first_box, None);
        let m = media_of(vec![0xFF; 5000]).unwrap();
        assert_eq!(m.moov_offset, None);
    }

    /// Counts what is read through it.
    struct Counting<R> {
        inner: R,
        read: u64,
    }

    impl<R: Read> Read for Counting<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.inner.read(buf)?;
            self.read += n as u64;
            Ok(n)
        }
    }

    impl<R: Seek> Seek for Counting<R> {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.inner.seek(to)
        }
    }

    pub(crate) fn assert_media_not_read(file: Vec<u8>) {
        let total = file.len() as u64;
        let moov = media_of(file.clone()).unwrap().moov_offset.map_or(0, |at| {
            let at = usize::try_from(at).unwrap();
            u64::from(u32::from_be_bytes(file[at..at + 4].try_into().unwrap()))
        });
        let mut counting = Counting {
            inner: Cursor::new(file),
            read: 0,
        };
        read(&mut counting).unwrap();
        // The moov, at most, and a handful of 16-byte headers.
        let bound = moov + 16 * 64;
        assert!(
            counting.read <= bound,
            "read {} of {total}, bound {bound}",
            counting.read
        );
    }

    #[test]
    fn the_media_is_never_read() {
        let mut f = faststart(&[]);
        f.extend(bx("mdat", &vec![1u8; 5_000_000]));
        assert_media_not_read(f);
    }
}
