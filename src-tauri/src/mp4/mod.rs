//! ISO base media files (MP4), read and written by the app itself rather than
//! by ffmpeg, in pure Rust with no Windows calls.
//!
//! `read` summarises a file's top-level boxes. `media` reads the streams' own
//! facts, for the upload pre-flight. `write` is the own backend's muxer:
//! Media Foundation's MP4 sinks hold one audio stream, and every preset except
//! Game needs 2-4 tracks.

pub mod media;
pub mod read;
pub mod write;

pub use read::{Summary, summarize};
