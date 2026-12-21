//! Uploading a recording to `kage-api`: see docs/cloud.md.

pub mod account;
pub mod address;
pub mod audio;
pub mod auto;
#[cfg(any(test, feature = "devtools"))]
pub(crate) mod fake_wire;
pub mod metered;
pub mod pace;
pub mod plan;
pub mod preflight;
pub mod progress;
pub mod queue;
pub mod report;
pub mod review;
pub mod skin;
pub mod sync;
pub mod transfer;
