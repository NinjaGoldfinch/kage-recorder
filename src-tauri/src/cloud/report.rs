//! What the queue and transfer tell the rest of the daemon about the upload
//! rows and the account, as contract events, plus the two daemon-internal
//! notices (`UploadFinished` and `StorageFull`) that are not contract events.
//! docs/cloud.md ("Contract additions").
//!
//! One `Report` is shared by the queue and every transfer call. It reads the
//! row after a write, so what is published is what the row now says. It holds
//! the [`Meter`] that limits `uploadProgress`; one upload runs at a time, so
//! one meter is enough.
//!
//! A [`Report::silent`] publishes nothing, for tests of the code that calls it.

use super::account::CloudStatus;
use super::progress::{Meter, Progress};
use super::transfer::Clock;
use crate::contract::events::Event;
use crate::db::{Db, UploadState};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;

pub type Publisher = Arc<dyn Fn(Event) + Send + Sync>;

/// Daemon-internal notices from the queue, not contract events.
///
/// `uploadStateChanged` with `done` repeats when a wait clears, a visibility
/// changes, a row is claimed or a VOD is adopted, so it cannot mean that an
/// upload has just finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    UploadFinished,
    StorageFull,
}

pub type Notifier = Arc<dyn Fn(Notice) + Send + Sync>;

#[derive(Default)]
struct Metering {
    /// The upload the samples belong to.
    id: Option<i64>,
    meter: Meter,
}

pub struct Report {
    publish: Option<Publisher>,
    on_notice: Option<Notifier>,
    metering: Mutex<Metering>,
    /// A figure is being held, so [`Report::flush`] has something to wait for.
    held: Notify,
}

impl Report {
    pub fn new(publish: Publisher) -> Self {
        Self {
            publish: Some(publish),
            on_notice: None,
            metering: Mutex::new(Metering::default()),
            held: Notify::new(),
        }
    }

    /// Publishes nothing.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn silent() -> Self {
        Self {
            publish: None,
            on_notice: None,
            metering: Mutex::new(Metering::default()),
            held: Notify::new(),
        }
    }

    /// Sets the callback for daemon-internal notices.
    pub fn on_notice(mut self, notify: Notifier) -> Self {
        self.on_notice = Some(notify);
        self
    }

    /// Sends a daemon-internal notice, doing nothing when no callback is set.
    pub fn notice(&self, notice: Notice) {
        if let Some(on_notice) = &self.on_notice {
            on_notice(notice);
        }
    }

    fn send(&self, event: Event) {
        if let Some(publish) = &self.publish {
            publish(event);
        }
    }

    fn metering(&self) -> std::sync::MutexGuard<'_, Metering> {
        self.metering.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn row_event(&self, db: &Db, id: i64) -> Option<(Option<UploadState>, i64)> {
        let row = db.upload_row(id).ok()?;
        let (state, sent, source) = match &row {
            Some(r) => (Some(r.state), r.bytes_sent, r.source_bytes),
            None => (None, 0, 0),
        };
        self.send(Event::UploadStateChanged {
            recording_id: id,
            state,
            bytes_sent: sent,
            source_bytes: source,
        });
        Some((state, sent))
    }

    /// The row's state was written (or the row removed): `uploadStateChanged`.
    /// Samples start again from the row's count when it is `uploading`, and
    /// are dropped for any other state, which also drops a held figure: the
    /// event carries the count.
    pub fn state(&self, db: &Db, id: i64, now: &Clock) {
        let Some((state, sent)) = self.row_event(db, id) else {
            return;
        };
        let mut m = self.metering();
        match state {
            Some(UploadState::Uploading) => {
                m.id = Some(id);
                m.meter.seed(now(), sent);
            }
            // Another row's write says nothing about the upload being metered.
            _ if m.id.is_none() || m.id == Some(id) => {
                m.id = None;
                m.meter.reset();
            }
            _ => {}
        }
    }

    /// Why a row waits was set, changed or cleared: `uploadStateChanged`
    /// again, with no effect on the samples.
    pub fn waiting(&self, db: &Db, id: i64) {
        self.row_event(db, id);
    }

    /// A part was stored.
    pub fn part_stored(&self, db: &Db, id: i64, now: &Clock) {
        let Ok(Some(row)) = db.upload_row(id) else {
            return;
        };
        let mut m = self.metering();
        let figure = if m.id != Some(id) {
            // Samples that are not this upload's: start from its count, with
            // no rate from this part, never from zero.
            m.id = Some(id);
            m.meter.restart(now(), row.bytes_sent, row.source_bytes)
        } else {
            m.meter.stored(now(), row.bytes_sent, row.source_bytes)
        };
        self.after(&m, id, figure);
    }

    /// The row's part list was replaced by what the server holds: those bytes
    /// are not progress, so the samples start from them.
    pub fn parts_replaced(&self, db: &Db, id: i64, now: &Clock) {
        let Ok(Some(row)) = db.upload_row(id) else {
            return;
        };
        let mut m = self.metering();
        m.id = Some(id);
        let figure = m.meter.restart(now(), row.bytes_sent, row.source_bytes);
        self.after(&m, id, figure);
    }

    fn after(&self, m: &Metering, id: i64, figure: Option<Progress>) {
        match figure {
            Some(p) => self.send(progress_event(id, p)),
            None => {
                if m.meter.due_in(0).is_some() {
                    self.held.notify_one();
                }
            }
        }
    }

    /// Waits until a figure the limit held back may go, and publishes it.
    /// Pending while none is held. The queue polls it only while a run is in
    /// flight.
    pub async fn flush(&self, now: &Clock) {
        loop {
            let wait = {
                let mut m = self.metering();
                let at = now();
                match (m.id, m.meter.due_in(at)) {
                    (Some(id), Some(0)) => {
                        if let Some(p) = m.meter.due(at) {
                            self.send(progress_event(id, p));
                        }
                        return;
                    }
                    (_, Some(ms)) => Some(ms),
                    (_, None) => None,
                }
            };
            match wait {
                Some(ms) => {
                    tokio::time::sleep(Duration::from_millis(u64::try_from(ms).unwrap_or(0))).await
                }
                None => self.held.notified().await,
            }
        }
    }

    /// The account or the pause changed: `cloudAccountChanged`.
    pub fn account(&self, status: CloudStatus) {
        self.send(Event::CloudAccountChanged { status });
    }
}

fn progress_event(recording_id: i64, p: Progress) -> Event {
    Event::UploadProgress {
        recording_id,
        bytes_sent: p.bytes_sent,
        source_bytes: p.source_bytes,
        bytes_per_second: p.bytes_per_second,
        seconds_remaining: p.seconds_remaining,
    }
}
