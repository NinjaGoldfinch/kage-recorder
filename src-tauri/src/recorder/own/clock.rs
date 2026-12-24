//! The timing arithmetic, with no Windows in it.
//!
//! Ported whole from `spikes/p0c-video/src/clock.rs`, which measured it on the
//! box for #8 (DEVELOPMENT.md §16). Everything here is a pure function of
//! timestamps, so it is unit-tested on any host, and the numbers a Windows run
//! reports are not a property of the machine the arithmetic ran on.
//!
//! Two clocks meet in this file:
//!
//! - **Video** is placed on a constant-fps grid measured by the performance
//!   counter (QPC). Tick `k` is at `k / fps` seconds after the first captured
//!   frame, and its sample is whatever WGC last delivered. A tick with no new
//!   frame repeats the previous one, which is what holds the file at CFR.
//! - **Audio** is counted in samples by the device, whose crystal is not the
//!   one QPC runs on. WASAPI stamps every packet with the QPC time of its
//!   first frame, which is what lets the two be compared at all.
//!
//! [`Aligner`] measures the gap between those clocks (the *raw* drift, what a
//! pipeline that trusted the sample count would put in the file) and, in
//! [`AudioClock::Qpc`] mode, corrects it by slipping frames, spread through
//! each packet, so the audio stays on the video's clock. [`AudioClock::Device`] is the fallback
//! for a source whose packets carry no usable QPC stamp: process loopback had
//! never been shown to, so the capture checks its first packet with
//! [`check_stamp`] before choosing. In that mode [`DeviceTimeline`] stamps the
//! packets from the sample count, anchored once at the first packet's
//! arrival, and the audio is then trusted. The endpoint the spike measured
//! drifted -0.2 ppm raw (DEVELOPMENT.md §16), which is what makes trusting it
//! tolerable.

/// Media Foundation's unit, 100 ns, and also the unit WASAPI's QPC positions
/// and WGC's `SystemRelativeTime` are reported in.
pub const HNS_PER_SECOND: i64 = 10_000_000;

/// The start of tick `k` on an exact `fps` grid, in 100 ns units.
///
/// Computed from `k` each time rather than accumulated, so ten minutes of
/// 166 666.67-unit intervals cannot round their way into a frame of error.
pub fn tick_time(k: u64, fps: u32) -> i64 {
    (i128::from(k) * i128::from(HNS_PER_SECOND) / i128::from(fps)) as i64
}

/// The index of the last tick whose start is at or before `rel`, or `None`
/// before tick 0.
pub fn ticks_due(rel: i64, fps: u32) -> Option<u64> {
    if rel < 0 {
        return None;
    }
    // The inverse of `tick_time`, rounded down, then nudged: integer division
    // in `tick_time` rounds down too, so the inverse can land one short.
    let mut k = (i128::from(rel) * i128::from(fps) / i128::from(HNS_PER_SECOND)) as u64;
    while tick_time(k + 1, fps) <= rel {
        k += 1;
    }
    Some(k)
}

/// `hns` as a count of video frames at `fps`.
pub fn hns_to_frames(hns: i64, fps: u32) -> f64 {
    hns as f64 * f64::from(fps) / HNS_PER_SECOND as f64
}

/// `samples` at `rate` as a count of video frames at `fps`.
pub fn samples_to_frames(samples: i64, rate: u32, fps: u32) -> f64 {
    samples as f64 * f64::from(fps) / f64::from(rate)
}

/// `samples` at `rate` in milliseconds.
pub fn samples_to_ms(samples: i64, rate: u32) -> f64 {
    samples as f64 * 1000.0 / f64::from(rate)
}

/// Where a packet's first frame belongs, in samples from the video's origin,
/// rounded to the nearest sample. Rounding rather than truncating matters:
/// a 100 ns stamp is a fifth of a sample at 48 kHz, and truncation toward
/// zero would bias every negative position by one.
pub fn samples_at(rel_hns: i64, rate: u32) -> i64 {
    let hns = i128::from(HNS_PER_SECOND);
    ((i128::from(rel_hns) * i128::from(rate) + hns / 2).div_euclid(hns)) as i64
}

/// Whose clock the audio's timestamps follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioClock {
    /// Placed on QPC, the video's clock, by slipping frames spread through
    /// each packet. What the shipping pipeline has to do in some form, and the
    /// default.
    Qpc,
    /// The device's sample count, uncorrected. Aligned once at the start and
    /// then trusted, so the file's end offset is the raw drift itself.
    ///
    /// The fallback for a source whose packets carry no QPC stamp: no frame is
    /// slipped, so a caller that stamps packets from the sample
    /// count ([`DeviceTimeline`]) gets them appended back to back. Only a
    /// hole or an overlap wider than 50 ms moves the audio, because that is a
    /// stream that stopped delivering, not drift. The raw-drift figures are
    /// then meaningless and should not be reported.
    Device,
}

impl AudioClock {
    pub fn name(self) -> &'static str {
        match self {
            AudioClock::Qpc => "qpc",
            AudioClock::Device => "device",
        }
    }
}

/// What a packet's arrival says about its stamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Nothing special: its stamp is trusted to within drift and jitter.
    Plain,
    /// WASAPI flagged it `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY`. The engine
    /// glitches this way on some devices several times a second, and the
    /// stamps afterwards are as good as before, so it is counted and nothing
    /// else: a step in the stamps is judged like any other.
    Flagged,
    /// The recorder re-anchored the source here: it restarted on a new
    /// process, began again after a hole in device time, or was reopened. The
    /// stream's stamps begin wherever it began, so the packet is placed
    /// exactly where its stamp says and the step is not drift.
    Reanchor,
}

/// What to do with one packet before appending it.
///
/// Applied in order: write `silence` zero frames, then the packet from `skip`
/// onwards with `drop` of its frames left out or `double` of them written
/// twice. The slips are spread through the kept part of the packet, so the
/// step in the audio is a frame at a time and not a click in one place:
/// slip `k` of `n` sits at `skip + (2k+1) * kept / (2n)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Placement {
    pub silence: u64,
    pub double: u32,
    pub drop: u32,
    pub skip: u32,
}

impl Placement {
    /// How many frames this placement appends for a packet of `frames`.
    pub fn appended(&self, frames: u32) -> u64 {
        let kept = u64::from(frames.saturating_sub(self.skip));
        (self.silence + kept + u64::from(self.double)).saturating_sub(u64::from(self.drop))
    }

    /// The indices of the packet's frames in write order: from `skip`, with
    /// the dropped ones missing and the doubled ones twice.
    pub fn frames(&self, frames: u32) -> impl Iterator<Item = u32> {
        let skip = self.skip.min(frames);
        let kept = frames - skip;
        let n = if self.drop > 0 {
            self.drop
        } else {
            self.double
        };
        let slips: Vec<u32> = (0..n)
            .map(|k| skip + (u64::from(2 * k + 1) * u64::from(kept) / (2 * u64::from(n))) as u32)
            .collect();
        let mut out = Vec::with_capacity(kept as usize + self.double as usize);
        let mut next = slips.iter().copied().peekable();
        for i in skip..frames {
            if next.peek() == Some(&i) {
                next.next();
                if self.drop > 0 {
                    continue;
                }
                out.push(i);
            }
            out.push(i);
        }
        out.into_iter()
    }
}

/// The counters the report prints. All sample counts are at the device rate.
#[derive(Clone, Debug, Default)]
pub struct AlignStats {
    pub packets: u64,
    pub received: u64,
    /// Packets WASAPI flagged `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY`, or
    /// that the recorder re-anchored ([`Mark`]).
    pub discontinuities: u64,
    /// The device clock minus QPC since the reference packet, in samples:
    /// positive means the device delivered more samples than the elapsed
    /// time accounts for. It is the samples received against the QPC span,
    /// plus the holes filled and less the frames cut, so it is the clock and
    /// not what the aligner did to the audio; it carries across a re-anchor
    /// and is left unchanged while a step waits. This is the drift a pipeline
    /// would carry if it timestamped by sample count.
    pub raw_drift_last: i64,
    pub raw_drift_worst: i64,
    /// QPC time of the first packet counted, relative to the video origin.
    pub first_rel: Option<i64>,
    /// QPC time of the last packet counted, relative to the video origin.
    pub last_rel: i64,
    /// Audio already written, after the whole packet is placed, minus where
    /// the packet's end belongs: the A/V misalignment the file carries at
    /// packet granularity. A step that is waiting out [`STEP_HOLD_MS`] is
    /// measured against its own stamp, so the worst residual is about the
    /// size of the largest step that came back, and that is expected.
    pub residual_last: i64,
    pub residual_worst: i64,
    /// Frames dropped and frames written twice to keep the audio on QPC.
    pub slips_dropped: u64,
    pub slips_repeated: u64,
    /// Holes filled with silence at once rather than slipped: wider than the
    /// gap threshold, at a re-anchor, or a step that held ([`AlignStats::jumps`]).
    pub gaps: u64,
    pub gap_samples: u64,
    /// Overlaps dropped at once, on the same terms.
    pub overlaps: u64,
    pub overlap_samples: u64,
    /// Of those gaps and overlaps, the steps: the stamps left the sample
    /// count by more than the step threshold and stayed there for
    /// [`STEP_HOLD_MS`], flagged or not, and how far they had moved. A
    /// process-loopback stream can lose samples without a flag, and that is
    /// a hole, not drift.
    pub jumps: u64,
    pub jump_samples: u64,
    /// Steps past the step threshold that came back before they held, how many
    /// of them began at a packet WASAPI flagged, and the longest of them in
    /// frames. A device whose stamps step off the sample count and return
    /// shows here and nowhere else.
    pub steps_returned: u64,
    pub steps_returned_flagged: u64,
    pub step_longest: u64,
    /// Samples discarded because they were captured before the video began.
    pub lead_dropped: u64,
    /// Silence written at the start because audio began after the video.
    pub lead_silence: u64,
    /// Times [`Aligner::hold`] wrote silence because no packet had come, and
    /// how much. A process-loopback stream is not guaranteed to be fed while
    /// its target is silent.
    pub holds: u64,
    pub held_samples: u64,
}

/// How long a step in the stamps must hold before it is filled or cut, in
/// milliseconds.
pub const STEP_HOLD_MS: u32 = 500;

/// Packets the steering error is averaged over.
const STEER_PACKETS: usize = 16;

/// One frame is slipped per this many samples of mean steering error.
const SLIP_GAIN: u64 = 16;

/// A packet slips at most one frame in this many, about 20,800 ppm.
const SLIP_EVERY: u32 = 48;

/// Places audio packets on the video's timeline and measures the clocks.
pub struct Aligner {
    rate: u32,
    clock: AudioClock,
    /// Samples appended to the file so far.
    written: u64,
    /// Samples received since the reference packet, and where it was placed.
    received_since_first: i64,
    first_position: Option<i64>,
    /// Silence filled in, less frames cut, at packets after the reference:
    /// the part of the sample count's offset from the stamps that the
    /// aligner answered, which is not the clock.
    holes: i64,
    /// The raw drift when the reference last moved, and whether a re-anchor
    /// is waiting for its first settled packet to move it.
    carried: i64,
    rebase: bool,
    /// Place packets exactly where their stamps say, with silence or a cut,
    /// until one lands within the slip threshold: set by a re-anchor and by a
    /// step that held.
    realign: bool,
    /// The steering errors of the last packets, their running sum, and where
    /// the next goes.
    errors: [i64; STEER_PACKETS],
    next_error: usize,
    error_count: usize,
    error_sum: i64,
    /// A step more than the step threshold off the line is waiting to see
    /// whether it holds: the frames of the packets that waited, which side
    /// (`true` for audio short of its stamps), the steering error when it
    /// began and whether it began at a flagged packet.
    waiting: bool,
    off_frames: u64,
    off_short: bool,
    off_step: i64,
    off_flagged: bool,
    pub stats: AlignStats,
}

impl Aligner {
    pub fn new(rate: u32, clock: AudioClock) -> Self {
        Aligner {
            rate,
            clock,
            written: 0,
            received_since_first: 0,
            first_position: None,
            holes: 0,
            carried: 0,
            rebase: false,
            realign: false,
            errors: [0; STEER_PACKETS],
            next_error: 0,
            error_count: 0,
            error_sum: 0,
            waiting: false,
            off_frames: 0,
            off_short: false,
            off_step: 0,
            off_flagged: false,
            stats: AlignStats::default(),
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    /// Half a millisecond. A misalignment under this ends a realignment: the
    /// audio is on its stamps and drift takes it from there.
    fn slip_threshold(&self) -> i64 {
        i64::from(self.rate / 2000).max(1)
    }

    /// 50 ms. Past this the stream has a hole or an overlap, not drift, and
    /// slipping would take seconds to close it, so it is filled or cut at
    /// once.
    fn gap_threshold(&self) -> i64 {
        i64::from(self.rate / 20).max(1)
    }

    /// 5 ms. Slips hold real drift, at least 10,000 ppm of it, under this, so
    /// audio further off than this is a step in the stamps. A step waits
    /// [`STEP_HOLD_MS`] and is filled or cut only if it holds, because a
    /// device's stamps can step off the sample count and come back.
    fn step_threshold(&self) -> i64 {
        i64::from(self.rate / 200).max(1)
    }

    /// How many frames a step waits, at the device rate.
    fn step_hold(&self) -> u64 {
        u64::from(self.rate) * u64::from(STEP_HOLD_MS) / 1000
    }

    fn clear_errors(&mut self) {
        self.errors = [0; STEER_PACKETS];
        self.next_error = 0;
        self.error_count = 0;
        self.error_sum = 0;
    }

    fn push_error(&mut self, e: i64) {
        self.error_sum += e - self.errors[self.next_error];
        self.errors[self.next_error] = e;
        self.next_error = (self.next_error + 1) % STEER_PACKETS;
        self.error_count = (self.error_count + 1).min(STEER_PACKETS);
    }

    /// The mean steering error of the packets in the ring.
    fn mean_error(&self) -> i64 {
        if self.error_count == 0 {
            0
        } else {
            self.error_sum / self.error_count as i64
        }
    }

    /// Ends an open wait because the step came back.
    fn return_step(&mut self, frames: u32) {
        self.stats.steps_returned += 1;
        self.stats.steps_returned_flagged += u64::from(self.off_flagged);
        self.stats.step_longest = self
            .stats
            .step_longest
            .max(self.off_frames + u64::from(frames));
        self.waiting = false;
    }

    /// Fills or cuts `error` frames at once: the audio is written before
    /// (positive) or short of (negative) where the packet belongs.
    fn move_at_once(&mut self, error: i64, frames: u32, placement: &mut Placement, counted: bool) {
        if error < 0 {
            placement.silence = error.unsigned_abs();
            self.stats.gaps += 1;
            self.stats.gap_samples += placement.silence;
            if counted {
                self.holes += error.abs();
            }
        } else {
            placement.skip = error.min(i64::from(frames)) as u32;
            self.stats.overlaps += 1;
            self.stats.overlap_samples += u64::from(placement.skip);
            if counted {
                self.holes -= i64::from(placement.skip);
            }
        }
        // Whatever was measured before is from where the audio was.
        self.waiting = false;
        self.clear_errors();
    }

    /// Decide where a packet of `frames` goes. `rel_hns` is the QPC time of
    /// its first frame relative to the video origin (tick 0), which can be
    /// negative for audio captured before the first video frame.
    ///
    /// A [`Mark::Reanchor`] packet is placed exactly where its stamp says,
    /// whatever the distance, as a source that joins late is, and the step is
    /// not counted as drift. Any other packet within the gap threshold is
    /// steered onto its stamp by slips, and a step of more than the step
    /// threshold waits to see whether it holds.
    pub fn place(&mut self, frames: u32, rel_hns: i64, mark: Mark) -> Placement {
        let position = samples_at(rel_hns, self.rate);
        let end = position + i64::from(frames);

        // Before the origin entirely: nothing of it belongs in the file.
        if end <= 0 {
            self.stats.lead_dropped += u64::from(frames);
            return Placement {
                skip: frames,
                ..Placement::default()
            };
        }

        let offset = self.count(frames, position, rel_hns, mark);
        let referenced = offset.is_some();

        let mut placement = Placement::default();
        if self.written == 0 && self.stats.lead_silence == 0 {
            // The first packet that reaches the file lines up with the origin
            // exactly, in either mode: drop what came before tick 0, or pad
            // up to where this packet begins.
            if position < 0 {
                placement.skip = (-position) as u32;
                self.stats.lead_dropped += u64::from(placement.skip);
            } else {
                placement.silence = position as u64;
                self.stats.lead_silence = placement.silence;
            }
        } else {
            // Holes and overlaps are handled in either mode: past the gap
            // threshold the stream stopped delivering or restarted, which is
            // not drift. Steps and slips below it are the QPC mode's alone.
            let error = self.written as i64 - position;
            let qpc = self.clock == AudioClock::Qpc;
            if mark == Mark::Reanchor {
                self.realign = true;
                self.rebase = true;
            }
            let abs = error.abs();
            if abs > self.gap_threshold() || (self.realign && abs > self.slip_threshold()) {
                self.move_at_once(error, frames, &mut placement, referenced);
            } else if qpc {
                let steer = if abs > self.step_threshold() {
                    let short = error < 0;
                    if self.waiting && self.off_short != short {
                        self.return_step(frames);
                    }
                    if self.waiting {
                        self.off_frames += u64::from(frames);
                    } else {
                        self.waiting = true;
                        self.off_short = short;
                        self.off_step = error - self.mean_error();
                        self.off_flagged = mark == Mark::Flagged;
                        self.off_frames = 0;
                    }
                    if self.off_frames >= self.step_hold() {
                        self.realign = true;
                        self.stats.jumps += 1;
                        self.stats.jump_samples += error.unsigned_abs();
                        self.move_at_once(error, frames, &mut placement, referenced);
                        None
                    } else {
                        // A waiting packet steers by the drift alone: the step
                        // is not yet known to be one.
                        Some(error - self.off_step)
                    }
                } else {
                    if self.waiting {
                        self.return_step(frames);
                    }
                    Some(error)
                };
                if let Some(e) = steer {
                    self.steer(e, frames, &mut placement);
                }
            }
        }

        // The residual is where the audio stands after the whole packet
        // against where the packet's end belongs, which is the misalignment a
        // viewer would see at that moment.
        let residual = (self.written + placement.appended(frames)) as i64 - end;
        self.stats.residual_last = residual;
        if residual.abs() > self.stats.residual_worst.abs() {
            self.stats.residual_worst = residual;
        }
        // An overlap longer than the packet leaves the rest to the next one.
        if residual.abs() <= self.slip_threshold() {
            self.realign = false;
        }

        if let Some(offset) = offset {
            self.record_raw(offset, position, frames);
        }
        self.written += placement.appended(frames);
        placement
    }

    /// Slips frames to bring the audio onto its stamps: one per
    /// [`SLIP_GAIN`] samples of the mean of the last [`STEER_PACKETS`]
    /// steering errors, at most one frame in [`SLIP_EVERY`] of the packet,
    /// spread through it. Averaging is what keeps a device's jittery stamps
    /// from being chased and still lets the slips follow the drift.
    fn steer(&mut self, e: i64, frames: u32, placement: &mut Placement) {
        self.push_error(e);
        let kept = frames.saturating_sub(placement.skip);
        let cap = (kept / SLIP_EVERY).max(1);
        let n = (self.error_sum.unsigned_abs() / (STEER_PACKETS as u64 * SLIP_GAIN))
            .min(u64::from(cap)) as u32;
        if self.error_sum > 0 {
            let n = n.min(kept.saturating_sub(1));
            placement.drop = n;
            self.stats.slips_dropped += u64::from(n);
        } else if self.error_sum < 0 && kept > 0 {
            placement.double = n;
            self.stats.slips_repeated += u64::from(n);
        }
    }

    /// Counts a packet in, and returns the device clock against QPC at it:
    /// the samples received before it less how far its stamp has moved since
    /// the reference, in samples. `None` for the first, the reference.
    fn count(&mut self, frames: u32, position: i64, rel_hns: i64, mark: Mark) -> Option<i64> {
        self.stats.packets += 1;
        self.stats.received += u64::from(frames);
        self.stats.last_rel = rel_hns;
        if mark != Mark::Plain {
            self.stats.discontinuities += 1;
        }

        let Some(first) = self.first_position else {
            self.first_position = Some(position);
            self.stats.first_rel = Some(rel_hns);
            self.received_since_first = i64::from(frames);
            return None;
        };

        let offset = self.received_since_first - (position - first);
        self.received_since_first += i64::from(frames);
        Some(offset)
    }

    /// Records the raw drift at a packet: the reference's carried figure, the
    /// samples received against the stamps' span, and the holes the aligner
    /// filled or cut, which are in the stamps and not the clock. Only a
    /// settled packet is a sample: one waiting out a step, or still being
    /// realigned, says nothing yet about the clock. A re-anchor is the one
    /// place the reference moves: at its first settled packet the figure so
    /// far is carried and the count begins again, so a new stream's offset is
    /// never drift.
    fn record_raw(&mut self, offset: i64, position: i64, frames: u32) {
        if self.waiting || self.realign {
            return;
        }
        if self.rebase {
            self.rebase = false;
            self.carried = self.stats.raw_drift_last;
            self.first_position = Some(position);
            self.received_since_first = i64::from(frames);
            self.holes = 0;
            return;
        }
        let drift = self.carried + offset + self.holes;
        self.stats.raw_drift_last = drift;
        if drift.abs() > self.stats.raw_drift_worst.abs() {
            self.stats.raw_drift_worst = drift;
        }
    }

    /// How much silence to append so the audio ends where the video does,
    /// at `end_rel_hns`. Returns `(pad, overhang)`: the frames to append, and
    /// how far the audio already runs past the end (which is left alone,
    /// because an encoder cannot take samples back).
    pub fn finish(&mut self, end_rel_hns: i64) -> (u64, u64) {
        let target = samples_at(end_rel_hns, self.rate).max(0) as u64;
        if self.written < target {
            let pad = target - self.written;
            self.written = target;
            (pad, 0)
        } else {
            (0, self.written - target)
        }
    }

    /// Writes silence up to `until_rel_hns` if the audio has fallen behind
    /// it, and returns how many frames to append. The caller holds audio this
    /// way when no packet has come for a while, with `until` a margin behind
    /// the video, so a quiet source does not leave the muxer waiting on one
    /// track while the other runs ahead. A packet that turns up later for
    /// time already filled is an overlap, and [`Aligner::place`] drops that
    /// part of it.
    pub fn hold(&mut self, until_rel_hns: i64) -> u64 {
        let target = samples_at(until_rel_hns, self.rate).max(0) as u64;
        if self.written >= target {
            return 0;
        }
        let silence = target - self.written;
        if self.written == 0 {
            // Audio that has not begun by now began after the video: the
            // same lead silence the first packet would have written.
            self.stats.lead_silence = silence;
        }
        self.written = target;
        if self.first_position.is_some() {
            self.holes += silence as i64;
        }
        // Whatever was off the line was measured from where the audio was.
        self.waiting = false;
        self.clear_errors();
        self.stats.holds += 1;
        self.stats.held_samples += silence;
        silence
    }

    pub fn clock(&self) -> AudioClock {
        self.clock
    }

    /// Changes whose clock placement follows. The source decides on its
    /// first packet ([`check_stamp`]), which can be after the aligner was
    /// made.
    pub fn set_clock(&mut self, clock: AudioClock) {
        self.clock = clock;
    }

    /// The raw drift as a rate, in parts per million, over the span the
    /// packets covered. `None` until there is a span to divide by.
    pub fn raw_ppm(&self) -> Option<f64> {
        let first = self.stats.first_rel?;
        let span = self.stats.last_rel - first;
        if span <= 0 {
            return None;
        }
        let span_samples = span as f64 * f64::from(self.rate) / HNS_PER_SECOND as f64;
        Some(self.stats.raw_drift_last as f64 / span_samples * 1e6)
    }
}

/// What a packet's QPC stamp turned out to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stamp {
    /// A QPC time plausibly the packet's first frame: not long before the
    /// moment the packet was taken, and not further after it than the
    /// source's lead allows. `lag` is how long before, in 100 ns units, and
    /// negative for a stamp ahead of the read.
    Qpc { lag: i64 },
    /// No stamp at all. What the plan feared process loopback would give.
    Zero,
    /// Non-zero, but not the performance counter this process reads: further
    /// in the future than the source's lead allows, or older than
    /// [`STAMP_MAX_LAG`]. [`rejection`] says which.
    Implausible { lag: i64 },
}

/// How old a stamp may be when its packet is taken and still count as QPC.
/// A shared-mode packet is about 10 ms, and the engine hands it over within
/// a period or two; a second allows for a thread that was descheduled, and
/// is far closer than any other clock's zero would land.
pub const STAMP_MAX_LAG: i64 = HNS_PER_SECOND;

/// How far after the moment it was read a stamp may be, for a source whose
/// stamps are in the past: a microphone, or process loopback. A stamp a
/// little after the read is rounding between two conversions of the same
/// counter, not the future.
pub const STAMP_MAX_LEAD: i64 = 10_000; // 1 ms

/// How far after the moment it was read a stamp may be for **render
/// loopback**, the desktop source.
///
/// A render-loopback stamp is legitimately ahead of the read. `GetBuffer`
/// documents `pu64QPCPosition` as the counter "at the time that the audio
/// endpoint device recorded the device position of the first audio frame",
/// and the device position of a rendering stream as the frame "currently
/// playing through the speakers". Loopback recording, where the hardware has
/// no loopback pin, "copies the output stream from the audio engine into the
/// loopback application's capture buffer, in addition to copying the audio
/// data to the hardware's render pin": the copy reaches this process when
/// the engine mixes it, before the device plays it, so the stamp is the
/// packet's presentation time, up to one render latency ahead. #238's box
/// run measured it 7.5 ms ahead (#295), which the 1 ms [`STAMP_MAX_LEAD`]
/// rejected on every recording.
///
/// 50 ms is several shared-mode engine periods (10 ms by default) past
/// that, for an output with a deeper buffer, and still twenty times tighter
/// than [`STAMP_MAX_LAG`], so another clock's zero is no likelier to land in
/// it than in the past window. A real stamp further ahead fails safe: the
/// source goes to device time and the warning names this limit.
///
/// - <https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer>
/// - <https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording>
pub const LOOPBACK_MAX_LEAD: i64 = 500_000; // 50 ms

/// Whether `stamp_hns`, from `GetBuffer`'s `pu64QPCPosition`, is on the
/// performance counter, judged against `arrival_hns`, the counter read just
/// after `GetBuffer` returned. `max_lead` is how far after that read the
/// stamp may be: [`STAMP_MAX_LEAD`], or [`LOOPBACK_MAX_LEAD`] for render
/// loopback.
pub fn check_stamp(stamp_hns: u64, arrival_hns: i64, max_lead: i64) -> Stamp {
    if stamp_hns == 0 {
        return Stamp::Zero;
    }
    let lag = arrival_hns.saturating_sub(i64::try_from(stamp_hns).unwrap_or(i64::MAX));
    if (-max_lead..=STAMP_MAX_LAG).contains(&lag) {
        Stamp::Qpc { lag }
    } else {
        Stamp::Implausible { lag }
    }
}

/// Which of [`check_stamp`]'s limits a stamp `lag` before its read broke,
/// and by how much, for the log: "7.5 ms in the future; at most 1 ms
/// allowed", or "5000.0 ms old; at most 1000 ms allowed".
pub fn rejection(lag: i64, max_lead: i64) -> String {
    let ms = |hns: i64| hns as f64 / 10_000.0;
    if lag < 0 {
        format!(
            "{:.1} ms in the future; at most {} ms allowed",
            -ms(lag),
            ms(max_lead)
        )
    } else {
        format!(
            "{:.1} ms old; at most {} ms allowed",
            ms(lag),
            ms(STAMP_MAX_LAG)
        )
    }
}

/// Past this, a packet arriving later than the sample count says it should
/// is a stream that stopped and restarted, not jitter. Twice the aligner's
/// gap threshold, because arrival times jitter by a period or two where a
/// real stamp does not.
pub const DEVICE_HOLE: i64 = HNS_PER_SECOND / 10; // 100 ms

/// Stamps packets from the device's sample count, for a source whose own
/// stamps are not QPC ([`AudioClock::Device`]).
///
/// The first packet is anchored where its arrival says it began: the QPC
/// read when it was taken, less its own length. Every later packet is placed
/// that anchor plus the frames counted since, so the device's clock is
/// trusted and nothing is slipped. The one exception is a packet that
/// arrives more than [`DEVICE_HOLE`] later than that: the stream stopped
/// delivering (process loopback may go quiet while its target is silent),
/// so the timeline re-anchors at the packet and reports a discontinuity,
/// which the aligner fills with silence.
pub struct DeviceTimeline {
    rate: u32,
    anchor: Option<i64>,
    counted: i64,
    /// How many times the timeline re-anchored across a hole.
    pub reanchors: u64,
}

impl DeviceTimeline {
    pub fn new(rate: u32) -> Self {
        DeviceTimeline {
            rate,
            anchor: None,
            counted: 0,
            reanchors: 0,
        }
    }

    fn span(&self, frames: i64) -> i64 {
        (i128::from(frames) * i128::from(HNS_PER_SECOND) / i128::from(self.rate)) as i64
    }

    /// The stamp for a packet of `frames` taken at `arrival_hns`, and
    /// whether it follows a hole.
    pub fn stamp(&mut self, frames: u32, arrival_hns: i64) -> (i64, bool) {
        let began = arrival_hns - self.span(i64::from(frames));
        let Some(anchor) = self.anchor else {
            self.anchor = Some(began);
            self.counted = i64::from(frames);
            return (began, false);
        };
        let expected = anchor + self.span(self.counted);
        if began - expected > DEVICE_HOLE {
            self.anchor = Some(began);
            self.counted = i64::from(frames);
            self.reanchors += 1;
            return (began, true);
        }
        self.counted += i64::from(frames);
        (expected, false)
    }
}

/// Chooses a source's clock from its first packet, and stamps every packet
/// on it: what a capture thread runs each packet through before sending it.
///
/// **The question is answered at runtime, per source, per recording.** If
/// the first packet's `pu64QPCPosition` passes [`check_stamp`], the source
/// is on QPC and the aligner holds it to the video by slipping frames. If it
/// is 0, or not this process's counter, the source goes to
/// [`AudioClock::Device`] and [`DeviceTimeline`] stamps it from the sample
/// count. The choice is made once: a stream whose clock changed halfway
/// would move its audio by however far apart the two had drifted.
///
/// In QPC mode a later packet whose stamp fails the check is stamped from
/// its arrival instead, and counted in [`Stamper::substituted`]: one bad
/// stamp should cost that packet's placement, not the recording's clock.
pub struct Stamper {
    rate: u32,
    max_lead: i64,
    clock: Option<AudioClock>,
    timeline: DeviceTimeline,
    /// What the first packet's stamp was: the answer to the question.
    pub first: Option<Stamp>,
    /// QPC-mode packets whose own stamp failed the check.
    pub substituted: u64,
}

impl Stamper {
    /// A stamper for a source whose stamps may run up to `max_lead` ahead
    /// of the read ([`check_stamp`]).
    pub fn new(rate: u32, max_lead: i64) -> Self {
        Stamper {
            rate,
            max_lead,
            clock: None,
            timeline: DeviceTimeline::new(rate),
            first: None,
            substituted: 0,
        }
    }

    /// The clock chosen, once the first packet has been seen.
    pub fn clock(&self) -> Option<AudioClock> {
        self.clock
    }

    pub fn reanchors(&self) -> u64 {
        self.timeline.reanchors
    }

    /// How far ahead of the read this source's stamps may be.
    pub fn max_lead(&self) -> i64 {
        self.max_lead
    }

    fn began_at(&self, frames: u32, arrival_hns: i64) -> i64 {
        let span = i128::from(frames) * i128::from(HNS_PER_SECOND) / i128::from(self.rate);
        arrival_hns - span as i64
    }

    /// The stamp for a packet of `frames` whose `GetBuffer` gave `qpc_stamp`,
    /// taken at `arrival_hns`; whether it follows a hole in device time; and
    /// the clock it is on.
    ///
    /// `qpc_stamp` is `None` for a packet the engine flagged
    /// `AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR`, which WASAPI documents for the
    /// first packet after a start among others. Such a packet is stamped from
    /// its arrival (or the count, in device mode), counted as substituted,
    /// and never decides the clock: the first unflagged packet does.
    pub fn stamp(
        &mut self,
        frames: u32,
        qpc_stamp: Option<u64>,
        arrival_hns: i64,
    ) -> (i64, bool, AudioClock) {
        let Some(qpc_stamp) = qpc_stamp else {
            self.substituted += 1;
            return match self.clock {
                Some(AudioClock::Device) => {
                    let (hns, hole) = self.timeline.stamp(frames, arrival_hns);
                    (hns, hole, AudioClock::Device)
                }
                // Undecided, the aligner places a first packet the same way
                // in either mode, so QPC is as good a label as any.
                Some(AudioClock::Qpc) | None => {
                    (self.began_at(frames, arrival_hns), false, AudioClock::Qpc)
                }
            };
        };
        let check = check_stamp(qpc_stamp, arrival_hns, self.max_lead);
        let clock = match self.clock {
            Some(clock) => clock,
            None => {
                let clock = match check {
                    Stamp::Qpc { .. } => AudioClock::Qpc,
                    Stamp::Zero | Stamp::Implausible { .. } => AudioClock::Device,
                };
                self.first = Some(check);
                self.clock = Some(clock);
                clock
            }
        };
        match clock {
            AudioClock::Qpc => match check {
                Stamp::Qpc { .. } => (qpc_stamp as i64, false, clock),
                Stamp::Zero | Stamp::Implausible { .. } => {
                    self.substituted += 1;
                    (self.began_at(frames, arrival_hns), false, clock)
                }
            },
            AudioClock::Device => {
                let (hns, hole) = self.timeline.stamp(frames, arrival_hns);
                (hns, hole, clock)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const PACKET: u32 = 480; // 10 ms

    fn hns_of(samples: i64) -> i64 {
        samples * HNS_PER_SECOND / i64::from(RATE)
    }

    /// What a device-time timeline's hole is to the aligner.
    fn mark(hole: bool) -> Mark {
        if hole { Mark::Reanchor } else { Mark::Plain }
    }

    #[test]
    fn ticks_land_on_an_exact_grid() {
        assert_eq!(tick_time(0, 60), 0);
        assert_eq!(tick_time(60, 60), HNS_PER_SECOND);
        // Ten minutes: no accumulated rounding.
        assert_eq!(tick_time(36_000, 60), 600 * HNS_PER_SECOND);
        assert_eq!(tick_time(1, 60), 166_666);
        assert_eq!(tick_time(2, 60), 333_333);
    }

    #[test]
    fn ticks_due_inverts_tick_time() {
        assert_eq!(ticks_due(-1, 60), None);
        assert_eq!(ticks_due(0, 60), Some(0));
        for k in [1u64, 2, 3, 59, 60, 61, 35_999, 36_000] {
            let t = tick_time(k, 60);
            assert_eq!(ticks_due(t, 60), Some(k), "at tick {k}");
            assert_eq!(ticks_due(t - 1, 60), Some(k - 1), "just before tick {k}");
        }
    }

    #[test]
    fn a_perfect_clock_has_no_drift_and_no_corrections() {
        let mut a = Aligner::new(RATE, AudioClock::Qpc);
        for i in 0..60_000i64 {
            let p = a.place(PACKET, hns_of(i * i64::from(PACKET)), Mark::Plain);
            assert_eq!(p, Placement::default(), "packet {i}");
        }
        assert_eq!(a.stats.raw_drift_worst, 0);
        assert_eq!(a.stats.residual_worst, 0);
        assert_eq!(a.stats.slips_dropped + a.stats.slips_repeated, 0);
        assert_eq!(a.written(), 60_000 * u64::from(PACKET));
    }

    /// A device running 50 ppm fast delivers its samples early by QPC: after
    /// ten minutes it is 30 ms ahead, which is almost two frames at 60 fps.
    fn fast_device(clock: AudioClock) -> Aligner {
        let mut a = Aligner::new(RATE, clock);
        let packets = 60_000i64; // ten minutes of 10 ms packets
        for i in 0..packets {
            let device_samples = i * i64::from(PACKET);
            // QPC time at which the device had produced that many samples.
            let rel = (device_samples as f64 / (1.0 + 50e-6) * HNS_PER_SECOND as f64
                / f64::from(RATE)) as i64;
            a.place(PACKET, rel, Mark::Plain);
        }
        a
    }

    #[test]
    fn raw_drift_is_measured_whichever_clock_is_written() {
        for clock in [AudioClock::Qpc, AudioClock::Device] {
            let a = fast_device(clock);
            let ms = samples_to_ms(a.stats.raw_drift_last, RATE);
            assert!((ms - 30.0).abs() < 0.5, "{clock:?}: {ms} ms");
            let ppm = a.raw_ppm().unwrap();
            assert!((ppm - 50.0).abs() < 1.0, "{clock:?}: {ppm} ppm");
        }
    }

    #[test]
    fn the_device_clock_carries_the_drift_into_the_file() {
        let a = fast_device(AudioClock::Device);
        let frames = samples_to_frames(a.stats.residual_last, RATE, 60);
        assert!(frames > 1.5, "residual {frames} frames");
        assert_eq!(a.stats.slips_dropped, 0);
    }

    #[test]
    fn the_qpc_clock_holds_the_residual_under_the_slip_threshold() {
        let a = fast_device(AudioClock::Qpc);
        // One frame more than the threshold, at most: a packet is corrected
        // after it has crossed it.
        assert!(
            a.stats.residual_worst.abs() <= 25,
            "{}",
            a.stats.residual_worst
        );
        assert!(a.stats.slips_dropped > 1_000, "{}", a.stats.slips_dropped);
        assert_eq!(a.stats.slips_repeated, 0);
        assert_eq!(a.stats.gaps + a.stats.overlaps, 0);
    }

    #[test]
    fn a_slow_device_is_corrected_by_repeating() {
        let mut a = Aligner::new(RATE, AudioClock::Qpc);
        for i in 0..60_000i64 {
            let device_samples = i * i64::from(PACKET);
            let rel = (device_samples as f64 / (1.0 - 50e-6) * HNS_PER_SECOND as f64
                / f64::from(RATE)) as i64;
            a.place(PACKET, rel, Mark::Plain);
        }
        assert!(a.stats.slips_repeated > 1_000);
        assert!(a.stats.residual_worst.abs() <= 25);
        assert!(samples_to_ms(a.stats.raw_drift_last, RATE) < -29.0);
    }

    #[test]
    fn audio_before_the_origin_is_dropped_and_after_it_is_padded() {
        let mut early = Aligner::new(RATE, AudioClock::Qpc);
        // Entirely before tick 0.
        assert_eq!(early.place(PACKET, hns_of(-1000), Mark::Plain).skip, PACKET);
        // Straddling it: the 100 samples before 0 go.
        let p = early.place(PACKET, hns_of(-100), Mark::Plain);
        assert_eq!(p.skip, 100);
        assert_eq!(early.written(), 380);
        assert_eq!(early.stats.residual_last, 0);

        let mut late = Aligner::new(RATE, AudioClock::Device);
        let p = late.place(PACKET, hns_of(2_400), Mark::Plain);
        assert_eq!(p.silence, 2_400);
        assert_eq!(late.written(), 2_880);
        assert_eq!(late.stats.residual_last, 0);
    }

    #[test]
    fn a_hole_is_filled_with_silence_and_not_counted_as_drift() {
        let mut a = Aligner::new(RATE, AudioClock::Qpc);
        a.place(PACKET, 0, Mark::Plain);
        // 200 ms go missing, and the engine says so.
        let p = a.place(PACKET, hns_of(480 + 9_600), Mark::Flagged);
        assert_eq!(p.silence, 9_600);
        assert_eq!(a.stats.gaps, 1);
        assert_eq!(a.stats.discontinuities, 1);
        assert_eq!(a.stats.raw_drift_last, 0);
        let p = a.place(PACKET, hns_of(480 + 9_600 + 480), Mark::Plain);
        assert_eq!(p, Placement::default());
    }

    #[test]
    fn an_unflagged_hole_past_the_gap_threshold_is_not_counted_as_drift_either() {
        let mut a = Aligner::new(RATE, AudioClock::Qpc);
        a.place(PACKET, 0, Mark::Plain);
        // 200 ms go missing and nothing says so: a hole all the same.
        assert_eq!(
            a.place(PACKET, hns_of(480 + 9_600), Mark::Plain).silence,
            9_600
        );
        a.place(PACKET, hns_of(480 + 9_600 + 480), Mark::Plain);
        assert_eq!(
            (
                a.stats.gaps,
                a.stats.raw_drift_last,
                a.stats.raw_drift_worst
            ),
            (1, 0, 0)
        );
    }

    /// The game's source restarted on a new process mid-recording. The new
    /// stream's stamps begin wherever it began, not where the old one would
    /// have gone on to, and the first packet with a real stamp is a re-anchor.
    /// An offset under the gap threshold is placed exactly, as a source that
    /// joins late is, and is not walked there by slips and counted as drift.
    #[test]
    fn a_restarted_source_is_reanchored_not_slipped() {
        // 30 ms after where the old stream would have been, 30 ms before it
        // (an overlap longer than a packet), a step just past the jump
        // threshold, one under the slip threshold, and a long outage.
        for offset in [1_440i64, -1_440, 300, 10, 4 * i64::from(RATE)] {
            let mut a = Aligner::new(RATE, AudioClock::Qpc);
            for i in 0..1_000i64 {
                a.place(PACKET, hns_of(i * 480), Mark::Plain);
            }
            let restart = 1_000 * 480 + offset;
            for i in 0..3_000i64 {
                let mark = if i == 0 { Mark::Reanchor } else { Mark::Plain };
                a.place(PACKET, hns_of(restart + i * 480), mark);
            }
            let s = &a.stats;
            assert_eq!(s.slips_dropped + s.slips_repeated, 0, "{offset}: {s:?}");
            assert_eq!(
                (s.raw_drift_last, s.raw_drift_worst, s.jumps),
                (0, 0, 0),
                "{offset}"
            );
            assert_eq!(
                s.residual_last,
                if offset == 10 { -10 } else { 0 },
                "{offset}"
            );
            if offset != 10 {
                assert_eq!(a.written(), (restart + 3_000 * 480) as u64, "{offset}");
            }
            assert_eq!(s.discontinuities, 1);
        }
    }

    /// The restart as the session sees it: the old source goes quiet, the
    /// mixer holds its feed with silence behind the video, and the new one
    /// resumes a little past the hold, well inside the gap threshold.
    #[test]
    fn a_restart_after_a_hold_lands_where_its_stamp_says() {
        let mut a = Aligner::new(RATE, AudioClock::Qpc);
        for i in 0..100i64 {
            a.place(PACKET, hns_of(i * 480), Mark::Plain);
        }
        a.hold(hns_of(48_000 + 4 * 48_000));
        let restart = 48_000 + 4 * 48_000 + 960;
        let p = a.place(PACKET, hns_of(restart), Mark::Reanchor);
        assert_eq!(
            p,
            Placement {
                silence: 960,
                ..Placement::default()
            }
        );
        for i in 1..500i64 {
            assert_eq!(
                a.place(PACKET, hns_of(restart + i * 480), Mark::Plain),
                Placement::default()
            );
        }
        assert_eq!(a.stats.slips_dropped + a.stats.slips_repeated, 0);
        assert_eq!(a.stats.raw_drift_worst, 0);
    }

    /// The stamps step 10.9 ms past the sample count with nothing flagged and
    /// stay there: samples went missing. It waits half a second (50 packets)
    /// to be sure it is not a step that comes back, and is then filled at
    /// once: no slips on the way, because the drift is nil, and not drift.
    #[test]
    fn an_unflagged_jump_is_filled_at_once_once_it_holds_and_not_counted_as_drift() {
        let jump = 523i64;
        let mut a = Aligner::new(RATE, AudioClock::Qpc);
        let mut filled_at = None;
        for i in 0..1_800i64 {
            let late = if i >= 600 { jump } else { 0 };
            let p = a.place(PACKET, hns_of(i * 480 + late), Mark::Plain);
            if p.silence > 0 {
                filled_at = Some(i);
            }
        }
        let s = &a.stats;
        assert_eq!(filled_at, Some(650), "600 and the 50 packets it waited");
        assert_eq!(s.slips_dropped + s.slips_repeated, 0);
        assert_eq!((s.jumps, s.gaps, s.overlaps), (1, 1, 0));
        assert_eq!(s.gap_samples, jump as u64);
        assert_eq!(s.jump_samples, s.gap_samples);
        assert_eq!(
            (s.raw_drift_last, s.raw_drift_worst, s.residual_last),
            (0, 0, 0)
        );
        assert!((s.residual_worst + jump).abs() <= 1, "{}", s.residual_worst);
        assert_eq!((s.steps_returned, s.step_longest), (0, 0));
        assert_eq!(a.raw_ppm(), Some(0.0));
        assert_eq!(a.written(), (1_800 * 480 + jump) as u64);
    }

    #[test]
    fn a_jump_backwards_is_cut_at_once_once_it_holds() {
        let mut a = Aligner::new(RATE, AudioClock::Qpc);
        for i in 0..1_000i64 {
            let early = if i >= 300 { 600 } else { 0 };
            a.place(PACKET, hns_of(i * 480 - early), Mark::Plain);
        }
        let s = &a.stats;
        // 600 frames to cut, more than a packet: the next packet finishes it.
        // Nothing is slipped while it waits, because the drift is nil.
        assert_eq!((s.jumps, s.overlaps, s.gaps), (1, 2, 0));
        assert_eq!(s.overlap_samples, 600);
        assert_eq!(s.slips_dropped + s.slips_repeated, 0);
        assert_eq!((s.raw_drift_last, s.residual_last), (0, 0));
        assert_eq!(a.written(), 1_000 * 480 - 600);
    }

    /// One stamp far out on its own (say, one taken from its packet's
    /// arrival) is not a jump: it waits, comes back, and is no drift sample
    /// either.
    #[test]
    fn one_stray_stamp_is_not_a_jump() {
        let mut a = Aligner::new(RATE, AudioClock::Qpc);
        for i in 0..1_000i64 {
            let late = if i == 500 { 400 } else { 0 };
            a.place(PACKET, hns_of(i * 480 + late), Mark::Plain);
        }
        let s = &a.stats;
        assert_eq!(
            (s.jumps, s.gaps, s.overlaps, s.slips_repeated),
            (0, 0, 0, 0)
        );
        assert_eq!(
            (s.steps_returned, s.steps_returned_flagged, s.step_longest),
            (1, 0, 480)
        );
        assert_eq!(s.raw_drift_worst, 0);
    }

    /// Real drift, even far past what a sound card is expected to show, is
    /// still held by slips and measured.
    #[test]
    fn drift_within_what_slips_can_hold_is_still_drift() {
        let mut a = Aligner::new(RATE, AudioClock::Qpc);
        for i in 0..6_000i64 {
            let device_samples = i * i64::from(PACKET);
            let rel = (device_samples as f64 / (1.0 - 1_500e-6) * HNS_PER_SECOND as f64
                / f64::from(RATE)) as i64;
            a.place(PACKET, rel, Mark::Plain);
        }
        let s = &a.stats;
        assert_eq!((s.jumps, s.gaps), (0, 0));
        assert!(s.slips_repeated > 4_000, "{}", s.slips_repeated);
        let ppm = a.raw_ppm().unwrap();
        assert!((ppm + 1_500.0).abs() < 5.0, "{ppm}");
    }

    #[test]
    fn unit_conversions_and_names() {
        assert_eq!(hns_to_frames(HNS_PER_SECOND, 60), 60.0);
        assert_eq!(samples_to_frames(i64::from(RATE), RATE, 60), 60.0);
        assert_eq!(samples_to_ms(480, RATE), 10.0);
        assert_eq!(AudioClock::Qpc.name(), "qpc");
        assert_eq!(AudioClock::Device.name(), "device");
        assert_eq!(Aligner::new(RATE, AudioClock::Qpc).rate(), RATE);
    }

    #[test]
    fn finish_pads_to_the_video_end() {
        let mut a = Aligner::new(RATE, AudioClock::Qpc);
        a.place(PACKET, 0, Mark::Plain);
        assert_eq!(a.finish(hns_of(1_000)), (520, 0));
        assert_eq!(a.written(), 1_000);
        assert_eq!(a.finish(hns_of(900)), (0, 100));
    }

    #[test]
    fn the_device_clock_fills_a_hole_but_never_slips() {
        let mut a = Aligner::new(RATE, AudioClock::Device);
        a.place(PACKET, 0, Mark::Plain);
        // 30 ms late: under the gap threshold, so trusted as it is.
        assert_eq!(
            a.place(PACKET, hns_of(480 + 1_440), Mark::Plain),
            Placement::default()
        );
        // 200 ms late: a stream that stopped, filled with silence.
        let p = a.place(PACKET, hns_of(960 + 9_600), Mark::Flagged);
        assert_eq!(p.silence, 9_600);
        assert_eq!(
            (a.stats.gaps, a.stats.slips_dropped + a.stats.slips_repeated),
            (1, 0)
        );
    }

    #[test]
    fn hold_fills_a_quiet_source_and_a_late_packet_overlaps_it() {
        let mut a = Aligner::new(RATE, AudioClock::Qpc);
        // Nothing yet at 100 ms: hold to 100 ms, counted as the lead.
        assert_eq!(a.hold(hns_of(4_800)), 4_800);
        assert_eq!(a.stats.lead_silence, 4_800);
        assert_eq!(a.hold(hns_of(4_000)), 0, "never backwards");
        // A packet from 90 ms: within the gap threshold of what was held,
        // so it waits to see whether the step holds, and nothing is cut.
        let p = a.place(PACKET, hns_of(4_320), Mark::Plain);
        assert_eq!((p.skip, p.silence), (0, 0));
        // Hold again past a long quiet stretch, then a packet from inside it:
        // the part already filled is dropped as an overlap.
        a.hold(hns_of(48_000));
        let p = a.place(PACKET, hns_of(48_000 - 4_800), Mark::Plain);
        assert_eq!(p.skip, PACKET);
        assert_eq!(a.stats.overlaps, 1);
        assert_eq!(
            (a.stats.holds, a.stats.held_samples),
            (2, 4_800 + 48_000 - 5_280)
        );
    }

    #[test]
    fn stamps_are_checked_against_the_moment_the_packet_was_taken() {
        let now = 1_000 * HNS_PER_SECOND;
        assert_eq!(check_stamp(0, now, STAMP_MAX_LEAD), Stamp::Zero);
        assert_eq!(
            check_stamp((now - 100_000) as u64, now, STAMP_MAX_LEAD),
            Stamp::Qpc { lag: 100_000 }
        );
        // Rounding between two conversions of the counter is not the future.
        assert_eq!(
            check_stamp((now + 5_000) as u64, now, STAMP_MAX_LEAD),
            Stamp::Qpc { lag: -5_000 }
        );
        assert_eq!(
            check_stamp((now + HNS_PER_SECOND) as u64, now, STAMP_MAX_LEAD),
            Stamp::Implausible {
                lag: -HNS_PER_SECOND
            }
        );
        assert_eq!(
            check_stamp((now - 5 * HNS_PER_SECOND) as u64, now, STAMP_MAX_LEAD),
            Stamp::Implausible {
                lag: 5 * HNS_PER_SECOND
            }
        );
        // A device position in frames is not a QPC time.
        assert!(matches!(
            check_stamp(96_000, now, STAMP_MAX_LEAD),
            Stamp::Implausible { .. }
        ));
        assert!(matches!(
            check_stamp(u64::MAX, now, STAMP_MAX_LEAD),
            Stamp::Implausible { .. }
        ));
    }

    #[test]
    fn a_render_loopback_stamp_may_run_ahead_of_the_read() {
        // #295's desktop source, from #238's box run: the first packet's
        // stamp was 75,057 units (7.5 ms) after the moment it was taken.
        let (stamp, taken) = (840_066_364_720u64, 840_066_289_663i64);
        assert_eq!(
            check_stamp(stamp, taken, STAMP_MAX_LEAD),
            Stamp::Implausible { lag: -75_057 }
        );
        assert_eq!(
            check_stamp(stamp, taken, LOOPBACK_MAX_LEAD),
            Stamp::Qpc { lag: -75_057 }
        );
        // The lead widens only the future side: old is as old as ever, and
        // a stamp past the loopback lead is still not this counter.
        let now = 1_000 * HNS_PER_SECOND;
        assert_eq!(
            check_stamp((now + LOOPBACK_MAX_LEAD) as u64, now, LOOPBACK_MAX_LEAD),
            Stamp::Qpc {
                lag: -LOOPBACK_MAX_LEAD
            }
        );
        assert_eq!(
            check_stamp((now + LOOPBACK_MAX_LEAD + 1) as u64, now, LOOPBACK_MAX_LEAD),
            Stamp::Implausible {
                lag: -LOOPBACK_MAX_LEAD - 1
            }
        );
        assert_eq!(
            check_stamp((now - STAMP_MAX_LAG - 1) as u64, now, LOOPBACK_MAX_LEAD),
            Stamp::Implausible {
                lag: STAMP_MAX_LAG + 1
            }
        );
    }

    #[test]
    fn a_rejection_names_the_limit_that_failed() {
        // What #295's warning should have said.
        assert_eq!(
            rejection(-75_057, STAMP_MAX_LEAD),
            "7.5 ms in the future; at most 1 ms allowed"
        );
        assert_eq!(
            rejection(-600_000, LOOPBACK_MAX_LEAD),
            "60.0 ms in the future; at most 50 ms allowed"
        );
        assert_eq!(
            rejection(5 * HNS_PER_SECOND, STAMP_MAX_LEAD),
            "5000.0 ms old; at most 1000 ms allowed"
        );
    }

    #[test]
    fn a_loopback_stamper_puts_a_stamp_ahead_of_the_read_on_qpc() {
        let now = 500 * HNS_PER_SECOND;
        let stamp = (now + 75_057) as u64;
        let mut s = Stamper::new(RATE, LOOPBACK_MAX_LEAD);
        assert_eq!(
            s.stamp(PACKET, Some(stamp), now),
            (stamp as i64, false, AudioClock::Qpc)
        );
        assert_eq!(
            (s.first, s.max_lead()),
            (Some(Stamp::Qpc { lag: -75_057 }), LOOPBACK_MAX_LEAD)
        );
        // The same stamp on a source held to the 1 ms lead is device time.
        let mut s = Stamper::new(RATE, STAMP_MAX_LEAD);
        assert_eq!(s.stamp(PACKET, Some(stamp), now).2, AudioClock::Device);
        assert_eq!(s.first, Some(Stamp::Implausible { lag: -75_057 }));
    }

    #[test]
    fn the_device_timeline_counts_from_the_first_arrival_and_reanchors_across_a_hole() {
        let mut t = DeviceTimeline::new(RATE);
        let t0 = 50 * HNS_PER_SECOND;
        // The first packet began one packet before it was taken.
        assert_eq!(t.stamp(PACKET, t0), (t0 - hns_of(480), false));
        // Arrival jitter does not move the count.
        assert_eq!(t.stamp(PACKET, t0 + hns_of(480) + 300_000), (t0, false));
        assert_eq!(t.stamp(PACKET, t0 + hns_of(960)), (t0 + hns_of(480), false));
        // A second of nothing, then packets again: re-anchored.
        let back = t0 + hns_of(960) + HNS_PER_SECOND + hns_of(480);
        assert_eq!(t.stamp(PACKET, back), (back - hns_of(480), true));
        assert_eq!(t.reanchors, 1);
        assert_eq!(t.stamp(PACKET, back + hns_of(480)), (back, false));
    }

    #[test]
    fn a_device_timeline_through_the_aligner_is_seamless_and_fills_the_hole() {
        let mut t = DeviceTimeline::new(RATE);
        let mut a = Aligner::new(RATE, AudioClock::Device);
        let origin = 10 * HNS_PER_SECOND;
        for i in 0..100i64 {
            // Arrivals jitter by up to 4 ms, one way only.
            let arrival = origin + hns_of(480 * (i + 1)) + (i % 3) * 20_000;
            let (stamp, hole) = t.stamp(PACKET, arrival);
            assert_eq!(
                a.place(PACKET, stamp - origin, mark(hole)),
                Placement::default(),
                "{i}"
            );
        }
        assert_eq!(a.written(), 100 * 480);
        // Half a second with no packets, then the stream resumes.
        let arrival = origin + hns_of(480 * 101) + HNS_PER_SECOND / 2;
        let (stamp, hole) = t.stamp(PACKET, arrival);
        let p = a.place(PACKET, stamp - origin, mark(hole));
        assert!(hole && p.silence > 20_000, "{p:?}");
        assert_eq!(a.stats.residual_last, 0);
    }

    #[test]
    fn real_stamps_put_the_source_on_qpc_and_a_bad_one_is_substituted() {
        let mut s = Stamper::new(RATE, STAMP_MAX_LEAD);
        assert_eq!(s.clock(), None);
        let now = 500 * HNS_PER_SECOND;
        let stamp = (now - 150_000) as u64;
        assert_eq!(
            s.stamp(PACKET, Some(stamp), now),
            (stamp as i64, false, AudioClock::Qpc)
        );
        assert_eq!(s.first, Some(Stamp::Qpc { lag: 150_000 }));
        // One zero stamp later on costs that packet only.
        let later = now + hns_of(480);
        let from_arrival = (later - hns_of(480), false, AudioClock::Qpc);
        assert_eq!(s.stamp(PACKET, Some(0), later), from_arrival);
        assert_eq!(s.substituted, 1);
        assert_eq!(s.clock(), Some(AudioClock::Qpc));
    }

    #[test]
    fn zero_stamps_put_the_source_on_device_time_for_good() {
        let mut s = Stamper::new(RATE, STAMP_MAX_LEAD);
        let now = 500 * HNS_PER_SECOND;
        let first = (now - hns_of(480), false, AudioClock::Device);
        assert_eq!(s.stamp(PACKET, Some(0), now), first);
        assert_eq!(s.first, Some(Stamp::Zero));
        // A real-looking stamp later does not switch the clock back.
        let later = now + hns_of(480);
        let (hns, _, clock) = s.stamp(PACKET, Some(later as u64), later);
        assert_eq!((hns, clock), (now, AudioClock::Device));
        // A flagged one in device mode is still counted into the timeline.
        let (hns, _, clock) = s.stamp(PACKET, None, later + hns_of(480));
        assert_eq!((hns, clock), (later, AudioClock::Device));
        assert_eq!((s.substituted, s.reanchors()), (1, 0));
        // And a stamp on some other clock is treated as none.
        let mut s = Stamper::new(RATE, STAMP_MAX_LEAD);
        s.stamp(PACKET, Some(12_345), now);
        assert!(matches!(s.first, Some(Stamp::Implausible { .. })));
        assert_eq!(s.clock(), Some(AudioClock::Device));
    }

    #[test]
    fn a_flagged_first_packet_does_not_decide_the_clock() {
        let mut s = Stamper::new(RATE, STAMP_MAX_LEAD);
        let now = 500 * HNS_PER_SECOND;
        // WASAPI may flag the first packet after a start as a timestamp
        // error: it is placed from its arrival and the question stays open.
        assert_eq!(
            s.stamp(PACKET, None, now),
            (now - hns_of(480), false, AudioClock::Qpc)
        );
        assert_eq!((s.clock(), s.first, s.substituted), (None, None, 1));
        let later = now + hns_of(480);
        let stamp = (later - hns_of(480) - 20_000) as u64;
        assert_eq!(s.stamp(PACKET, Some(stamp), later).2, AudioClock::Qpc);
        assert_eq!(
            s.first,
            Some(Stamp::Qpc {
                lag: hns_of(480) + 20_000
            })
        );
    }

    /// A test-only xorshift, so the jitter is the same every run and needs no
    /// dependency.
    struct Rng(u64);

    impl Rng {
        /// A whole number in `-max..=max`.
        fn jitter(&mut self, max: i64) -> i64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % (2 * max as u64 + 1)) as i64 - max
        }
    }

    /// Where packet `i` of a device `ppm` off QPC is stamped, in samples: it
    /// has made `480 i` samples by then. Offset so the first packet is
    /// positive and on the line.
    fn stamp_of(i: i64, ppm: f64) -> i64 {
        (480.0 * i as f64 / (1.0 + ppm * 1e-6)).round() as i64 + 100
    }

    /// Runs `packets` packets of a device `ppm` off QPC through an aligner,
    /// stamped with `jitter` samples of noise either way, and `shape` says
    /// how packet `i` departs from that: how many samples late its stamp is,
    /// and what the packet is marked.
    fn run(packets: i64, ppm: f64, jitter: i64, shape: impl Fn(i64) -> (i64, Mark)) -> Aligner {
        let mut a = Aligner::new(RATE, AudioClock::Qpc);
        let mut rng = Rng(0x2545_F491_4F6C_DD1D);
        for i in 0..packets {
            let (late, mark) = shape(i);
            let noise = if i == 0 { 0 } else { rng.jitter(jitter) };
            a.place(PACKET, hns_of(stamp_of(i, ppm) + noise + late), mark);
        }
        a
    }

    /// The QPC span the packets arrived in less the samples the device
    /// delivered in it (the last packet's own frames are not in the span):
    /// what the slips have to add to the audio, net.
    fn net_to_slip(a: &Aligner) -> i64 {
        let span = a.stats.last_rel - a.stats.first_rel.unwrap();
        let received = a.stats.received as i64 - i64::from(PACKET);
        span * i64::from(RATE) / HNS_PER_SECOND - received
    }

    /// The slips a drifting source needs, and nothing more: the net is the
    /// drift and the total is not far above it.
    fn assert_slips_follow_the_drift(a: &Aligner) {
        let need = net_to_slip(a);
        let net = a.stats.slips_repeated as i64 - a.stats.slips_dropped as i64;
        assert!(
            (net - need).abs() * 100 <= need.abs(),
            "net {net}, need {need}"
        );
        let total = a.stats.slips_repeated + a.stats.slips_dropped;
        assert!(
            total as f64 <= need.abs() as f64 * 1.1,
            "total {total}, need {need}"
        );
    }

    /// The owner's headset, source 1 as the log reads: a microphone 2000 ppm
    /// slow, and a packet flagged every 24th with its own stamp 6 ms early,
    /// whose neighbours are on the line. On the box that was 2,499 jumps in
    /// ten minutes, 15.1 s of silence and 14.1 s cut, and -1697 ppm reported.
    #[test]
    fn source_1_flagged_stamps_6_ms_early_are_steps_that_come_back() {
        let a = run(60_000, -2_000.0, 24, |i| {
            if i % 24 == 0 && i > 0 {
                (-288, Mark::Flagged)
            } else {
                (0, Mark::Plain)
            }
        });
        let s = &a.stats;
        assert_eq!((s.jumps, s.gaps, s.overlaps), (0, 0, 0), "{s:?}");
        let ppm = a.raw_ppm().unwrap();
        assert!((ppm + 2_000.0).abs() < 100.0, "{ppm}");
        assert_slips_follow_the_drift(&a);
        // The audio stands a little short of its stamps, so a stamp 288 early
        // is not always more than the step threshold from it.
        assert_eq!(s.steps_returned, s.steps_returned_flagged);
        assert!(s.steps_returned >= 2_400, "{}", s.steps_returned);
        // The worst residual is about the size of the largest step that came
        // back (295 samples here), not a small one.
        assert!(s.residual_worst.abs() > 200, "{}", s.residual_worst);
    }

    /// Source 2: the same microphone, with the stamps 6 ms late and unflagged
    /// for twelve packets after each flag, and back on the line at the next.
    /// On the box: 2,500 jumps, 16.1 s of silence, 15.1 s cut, -1707 ppm.
    #[test]
    fn source_2_unflagged_steps_6_ms_late_are_steps_that_come_back() {
        let a = run(60_000, -2_000.0, 24, |i| match i % 24 {
            0 if i > 0 => (0, Mark::Flagged),
            12..=23 => (298, Mark::Plain),
            _ => (0, Mark::Plain),
        });
        let s = &a.stats;
        assert_eq!((s.jumps, s.gaps, s.overlaps), (0, 0, 0), "{s:?}");
        let ppm = a.raw_ppm().unwrap();
        assert!((ppm + 2_000.0).abs() < 100.0, "{ppm}");
        assert_slips_follow_the_drift(&a);
        assert_eq!(s.steps_returned_flagged, 0);
        assert!(s.steps_returned >= 2_400, "{}", s.steps_returned);
        assert_eq!(s.step_longest, 12 * 480);
        assert!(s.residual_worst.abs() > 200, "{}", s.residual_worst);
    }

    /// Source 1's microphone with 960 samples (20 ms) going missing at a
    /// flagged packet, and staying missing: the step waits half a second and
    /// is filled once. The fill is the confirming packet's own error, so it
    /// is not exactly 960: the audio already stood a little short of its
    /// stamps, and the stamp has its jitter.
    #[test]
    fn a_flagged_hole_that_stays_is_filled_once_after_the_wait() {
        let a = run(6_000, -2_000.0, 24, |i| {
            if i >= 3_000 {
                (
                    960,
                    if i == 3_000 {
                        Mark::Flagged
                    } else {
                        Mark::Plain
                    },
                )
            } else {
                (0, Mark::Plain)
            }
        });
        let s = &a.stats;
        assert_eq!((s.jumps, s.gaps, s.overlaps), (1, 1, 0), "{s:?}");
        assert!(
            (s.gap_samples as i64 - 960).abs() <= 72,
            "{}",
            s.gap_samples
        );
        assert_eq!(s.steps_returned, 0);
        let ppm = a.raw_ppm().unwrap();
        assert!((ppm + 2_000.0).abs() < 100.0, "{ppm}");
    }

    /// A device 10,000 ppm off QPC, either way, on clean stamps: held without
    /// a jump, a gap or an overlap, and measured exactly. The worst residual
    /// the slips leave is about 1.8 ms, well under the step threshold.
    #[test]
    fn drift_of_10000_ppm_is_held_without_a_jump() {
        for ppm in [-10_000.0, 10_000.0] {
            let a = run(6_000, ppm, 0, |_| (0, Mark::Plain));
            let s = &a.stats;
            assert_eq!((s.jumps, s.gaps, s.overlaps), (0, 0, 0), "{ppm}: {s:?}");
            assert_eq!(s.steps_returned, 0, "{ppm}");
            let got = a.raw_ppm().unwrap();
            assert!((got - ppm).abs() < 5.0, "{ppm}: {got}");
            // Measured: 86 samples either way.
            assert!(s.residual_worst.abs() <= 90, "{ppm}: {}", s.residual_worst);
            assert_slips_follow_the_drift(&a);
        }
    }

    /// The same drift with jittery stamps and source 1's flagged early ones:
    /// still no jump, gap or overlap. At this drift the audio stands about
    /// 80 samples short, so none of those stamps is a step.
    #[test]
    fn drift_of_10000_ppm_with_jitter_and_flagged_stamps_is_still_held() {
        for ppm in [-10_000.0, 10_000.0] {
            let a = run(6_000, ppm, 24, |i| {
                if i % 24 == 0 && i > 0 {
                    (-288, Mark::Flagged)
                } else {
                    (0, Mark::Plain)
                }
            });
            let s = &a.stats;
            assert_eq!((s.jumps, s.gaps, s.overlaps), (0, 0, 0), "{ppm}: {s:?}");
            let got = a.raw_ppm().unwrap();
            assert!((got - ppm).abs() < 100.0, "{ppm}: {got}");
        }
    }

    /// A flagged packet whose stamp is only a little off the sample count is
    /// not placed exactly: no small gap or cut. On the box the engine flags
    /// about four packets a second, and each wrote a gap of about 1 ms.
    #[test]
    fn a_small_flagged_step_is_neither_a_gap_nor_a_cut() {
        let a = run(30_000, -2_000.0, 48, |i| {
            if i % 25 == 0 && i > 0 {
                (0, Mark::Flagged)
            } else {
                (0, Mark::Plain)
            }
        });
        let s = &a.stats;
        assert_eq!((s.gaps, s.overlaps, s.jumps), (0, 0, 0), "{s:?}");
        assert!(s.discontinuities >= 1_000);
        let ppm = a.raw_ppm().unwrap();
        assert!((ppm + 2_000.0).abs() < 100.0, "{ppm}");
    }

    /// A re-anchor that arrives while a step waits places the packet exactly
    /// and closes the wait: it did not come back, so it is not counted as
    /// a step that did.
    #[test]
    fn a_reanchor_during_a_wait_closes_it_uncounted() {
        let mut a = Aligner::new(RATE, AudioClock::Qpc);
        for i in 0..100i64 {
            a.place(PACKET, hns_of(i * 480), Mark::Plain);
        }
        // 600 samples late, waiting.
        for i in 100..103i64 {
            a.place(PACKET, hns_of(i * 480 + 600), Mark::Plain);
        }
        let p = a.place(PACKET, hns_of(103 * 480 + 600), Mark::Reanchor);
        assert_eq!(p.silence, 600);
        for i in 104..300i64 {
            a.place(PACKET, hns_of(i * 480 + 600), Mark::Plain);
        }
        let s = &a.stats;
        assert_eq!((s.steps_returned, s.jumps, s.gaps), (0, 0, 1));
        assert_eq!(s.raw_drift_worst, 0);
    }

    /// A hold while a step waits writes its silence up to the watermark and
    /// closes the wait, because what was off the line was measured from where
    /// the audio was.
    #[test]
    fn a_hold_during_a_wait_closes_it_uncounted() {
        let mut a = Aligner::new(RATE, AudioClock::Qpc);
        for i in 0..100i64 {
            a.place(PACKET, hns_of(i * 480), Mark::Plain);
        }
        for i in 100..103i64 {
            a.place(PACKET, hns_of(i * 480 + 600), Mark::Plain);
        }
        // The audio stands 600 short of the next packet's stamp; the hold
        // fills those 600, and the next packet on the line is no step back.
        a.hold(hns_of(103 * 480 + 600));
        for i in 103..300i64 {
            a.place(PACKET, hns_of(i * 480 + 600), Mark::Plain);
        }
        let s = &a.stats;
        assert_eq!((s.steps_returned, s.jumps), (0, 0));
        assert_eq!(s.raw_drift_worst, 0);
    }

    #[test]
    fn a_placement_lists_its_frames_with_the_slips_spread_through_them() {
        let none = Placement::default();
        assert_eq!(none.frames(4).collect::<Vec<_>>(), [0, 1, 2, 3]);

        // Two drops in 8 frames sit at 2 and 6; skip moves them on.
        let drop = Placement {
            drop: 2,
            ..Placement::default()
        };
        assert_eq!(drop.frames(8).collect::<Vec<_>>(), [0, 1, 3, 4, 5, 7]);
        assert_eq!(drop.appended(8), 6);
        let skipped = Placement { skip: 3, ..drop };
        // Kept 3..8, five frames: slips at 3 + 5/4 = 4 and 3 + 15/4 = 6.
        assert_eq!(skipped.frames(8).collect::<Vec<_>>(), [3, 5, 7]);
        assert_eq!(skipped.appended(8), 3);

        let double = Placement {
            double: 2,
            ..Placement::default()
        };
        assert_eq!(
            double.frames(8).collect::<Vec<_>>(),
            [0, 1, 2, 2, 3, 4, 5, 6, 6, 7]
        );
        assert_eq!(double.appended(8), 10);

        // A full packet: the right length, every index once or twice, and
        // the slips' centres evenly through it.
        let many = Placement {
            drop: 10,
            skip: 5,
            ..Placement::default()
        };
        let kept: Vec<u32> = many.frames(480).collect();
        assert_eq!(kept.len() as u64, many.appended(480));
        assert!(kept.windows(2).all(|w| w[0] < w[1]));
        let missing: Vec<u32> = (5..480).filter(|i| !kept.contains(i)).collect();
        assert_eq!(missing.len(), 10);
        assert_eq!(missing[0], 5 + 475 / 20);
        assert_eq!(missing[9], 5 + 19 * 475 / 20);
    }
}
