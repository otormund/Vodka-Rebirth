//! Counts of input's way through the layer, two debug lines per report
//! (`larp_gpu::on_every_report`): the title's reading calls per
//! device and frame, what the gamepad readings it got were (age, how far
//! behind the newest), the poll thread's interval and its host calls, the
//! title's rumble calls, and the time from a change of pad state, as the
//! poll thread reads it, to the title's first read of it and to the
//! presents after. Collect only while this module's DEBUG reports are enabled.
//!
//! The title reads each pad device's
//! current reading once per input update and walks no pad history, so a
//! pad reading's age is the time since the pad last changed: it measures
//! staleness only while the pad moves. The time since the poll thread last
//! finished (`since poll`) is how old the host state behind any current
//! reading is.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use super::{DEVICES, PADS, PadState, now};

/// Samples kept per measure and report (the rest are only counted).
const CAP: usize = 1 << 14;
/// Changes followed to their pickup and presents, per device not yet read
/// by the title (a device the title does not read must not push out
/// another's).
const UNREAD: usize = 128;
/// States kept per host slot for matching another slot's (`trails`).
const KEPT: usize = 128;
/// How far back another slot's state is matched (microseconds).
const TRAIL_WINDOW_US: u64 = 10_000_000;
/// Pad devices of the title's: the one (`super::PAD`).
const PAD_DEVICES: usize = 1;

/// Values (microseconds or counts) since the last report.
#[derive(Default)]
struct Samples {
    values: Vec<u32>,
    count: u64,
    worst: u64,
}

impl Samples {
    fn add(&mut self, value: u64) {
        self.count += 1;
        self.worst = self.worst.max(value);
        if self.values.len() < CAP {
            self.values.push(value.min(u64::from(u32::MAX)) as u32);
        }
    }

    fn add_duration(&mut self, d: Duration) {
        self.add(d.as_micros() as u64);
    }

    /// Count, median and worst, and empties it.
    fn take(&mut self) -> (u64, u64, u64) {
        let mut values = std::mem::take(&mut self.values);
        let median = if values.is_empty() {
            0
        } else {
            let mid = values.len() / 2;
            *values.select_nth_unstable(mid).1 as u64
        };
        let out = (self.count, median, self.worst);
        self.count = 0;
        self.worst = 0;
        out
    }

    /// "median/worst ms" of microsecond samples, or "-" with none.
    fn ms(&mut self) -> String {
        match self.take() {
            (0, ..) => "-".into(),
            (_, median, worst) => format!("{:.1}/{:.1}", median as f64 / 1e3, worst as f64 / 1e3),
        }
    }

    /// "median/worst" of plain counts, or "-" with none.
    fn plain(&mut self) -> String {
        match self.take() {
            (0, ..) => "-".into(),
            (_, median, worst) => format!("{median}/{worst}"),
        }
    }
}

/// The reading functions the title may call, by the table's order.
#[derive(Clone, Copy)]
pub(super) enum Call {
    Current = 0,
    Next = 1,
    Previous = 2,
    Temporal = 3,
}
const CALLS: usize = 4;
const CALL_NAMES: [&str; CALLS] = ["current", "next", "previous", "temporal"];

/// One device's calls (slot `DEVICES`: calls naming no device).
#[derive(Default, Clone, Copy)]
struct Calls {
    total: [u64; CALLS],
    /// The frame the counts below are for.
    frame: u64,
    in_frame: [u32; CALLS],
    /// The most in one frame.
    most: [u32; CALLS],
    /// Answers other than a reading: not found, reference too old.
    not_found: u64,
    too_old: u64,
}

impl Calls {
    fn count(&mut self, call: Call, frame: u64) {
        if frame != self.frame {
            self.frame = frame;
            self.in_frame = [0; CALLS];
        }
        let i = call as usize;
        self.total[i] += 1;
        self.in_frame[i] += 1;
        self.most[i] = self.most[i].max(self.in_frame[i]);
    }
}

/// A change of a pad's state the poll thread read, followed to the title's
/// first read of it (or of a newer one) and to the presents after.
struct Change {
    device: usize,
    sequence: u64,
    at: u64,
    frame: u64,
    /// Presents since the change.
    presents: u32,
    /// When the title first read it (or a newer reading): time, frame, and
    /// the presents since.
    picked: Option<(u64, u64, u32)>,
}

#[derive(Default)]
struct Stats {
    calls: [Calls; DEVICES + 1],
    timestamps: u64,
    /// Gamepad readings handed out: now minus their timestamp, and how many
    /// readings the device has had since.
    age: Samples,
    behind: Samples,
    /// At each current gamepad reading handed out: time since the poll
    /// thread last finished.
    since_poll: Samples,
    threads: Vec<ThreadId>,
    /// The poll thread: start to start; its wait for the host lock; the
    /// keyboard's query; XInputGetState on a connected slot, and on an
    /// empty one.
    interval: Samples,
    poll_wait: Samples,
    keys: Samples,
    get_state: Samples,
    get_state_empty: Samples,
    /// Rumble: XInputSetState, and the title's wait for the host lock.
    set_state: Samples,
    rumble_wait: Samples,
    rumbles: u64,
    /// Changes: to the title's first read (time, frames begun), to the next
    /// present (time, frames begun), from the first read to the first and
    /// second present after it.
    followed: VecDeque<Change>,
    to_pickup: Samples,
    to_pickup_frames: Samples,
    to_present: Samples,
    to_present_frames: Samples,
    pickup_to_first: Samples,
    pickup_to_second: Samples,
    /// Pad readings made per pad device, and those no longer followed
    /// because `UNREAD` newer ones of the device were not read yet.
    made: [u64; PAD_DEVICES],
    dropped: [u64; PAD_DEVICES],
    /// Per host slot: its state at the last poll; its recent active states
    /// (a button held or a stick or trigger past a quarter) and when; and
    /// for each ordered pair of slots, how long after one had a state the
    /// other reached the same: one controller the host lists twice, one
    /// copy late. Joined into the title's pad, the late copy holds a
    /// button or a stick that much longer.
    last: [Option<PadState>; PADS],
    recent: [VecDeque<(PadState, u64)>; PADS],
    trails: [[Samples; PADS]; PADS],
    last_poll_start: u64,
    last_frame: u64,
}

static STATS: LazyLock<Mutex<Stats>> = LazyLock::new(Mutex::default);
/// When the poll thread last finished reading the host, by `now`.
static POLLED: AtomicU64 = AtomicU64::new(0);

/// Match both report events' target, level and message field. Use the
/// tracing callsite's interest rather than the build feature or an env var:
/// diagnostics builds can filter this target out, and a plain release's
/// logger caps it at INFO. Do not cache the result before logging starts.
#[inline]
pub(super) fn enabled() -> bool {
    tracing::event_enabled!(tracing::Level::DEBUG, message)
}

/// Start a diagnostic-only wall clock lazily, before the call being timed.
#[inline]
pub(super) fn timer() -> Option<Instant> {
    enabled().then(Instant::now)
}

fn stats() -> MutexGuard<'static, Stats> {
    #[cfg(test)]
    tests::LOCKS.set(tests::LOCKS.get() + 1);
    STATS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn frame() -> u64 {
    larp_gpu::frame::current()
}

/// A reading call of the title's on `device` (`None`: none named).
pub(super) fn call(call: Call, device: Option<usize>) {
    if !enabled() { return; }
    let frame = frame();
    stats().calls[device.unwrap_or(DEVICES).min(DEVICES)].count(call, frame);
}

/// What a reading call answered instead of a reading.
pub(super) fn failed(device: Option<usize>, too_old: bool) {
    if !enabled() { return; }
    let mut s = stats();
    let c = &mut s.calls[device.unwrap_or(DEVICES).min(DEVICES)];
    if too_old {
        c.too_old += 1;
    } else {
        c.not_found += 1;
    }
}

pub(super) fn timestamp() {
    if !enabled() { return; }
    stats().timestamps += 1;
}

/// A gamepad reading handed out: its device, sequence and timestamp, the
/// device's newest sequence, and whether it was the current reading.
pub(super) fn pad_reading(device: usize, sequence: u64, timestamp: u64, newest: u64, current: bool) {
    if !enabled() { return; }
    let at = now();
    let frame = frame();
    let me = std::thread::current().id();
    let mut s = stats();
    s.age.add(at.saturating_sub(timestamp));
    s.behind.add(newest.saturating_sub(sequence));
    if !current {
        return;
    }
    s.since_poll.add(at.saturating_sub(POLLED.load(Ordering::Relaxed)));
    if s.threads.len() < 16 && !s.threads.contains(&me) {
        s.threads.push(me);
    }
    let s = &mut *s;
    for c in s.followed.iter_mut() {
        if c.device == device && c.sequence <= sequence && c.picked.is_none() {
            c.picked = Some((at, frame, 0));
            s.to_pickup.add(at.saturating_sub(c.at));
            s.to_pickup_frames.add(frame.saturating_sub(c.frame));
        }
    }
}

/// The poll thread begins a poll.
pub(super) fn poll_begins() {
    if !enabled() { return; }
    let at = now();
    let mut s = stats();
    if s.last_poll_start != 0 {
        let interval = at.saturating_sub(s.last_poll_start);
        s.interval.add(interval);
    }
    s.last_poll_start = at;
}

/// The poll thread waited `wait` for the host lock and the keyboard's query
/// took `keys`.
pub(super) fn poll_host(wait: Duration, keys: Duration) {
    if !enabled() { return; }
    let mut s = stats();
    s.poll_wait.add_duration(wait);
    s.keys.add_duration(keys);
}

/// The poll thread has read the host and recorded what changed.
pub(super) fn polled() {
    if !enabled() { return; }
    POLLED.store(now(), Ordering::Relaxed);
}

/// One XInputGetState: how long, and whether the slot had a pad.
pub(super) fn get_state(took: Duration, connected: bool) {
    if !enabled() { return; }
    let mut s = stats();
    if connected {
        s.get_state.add_duration(took);
    } else {
        s.get_state_empty.add_duration(took);
    }
}

/// One XInputSetState.
pub(super) fn set_state(took: Duration) {
    if !enabled() { return; }
    stats().set_state.add_duration(took);
}

/// The title's rumble call took `wait` (it leaves the levels for the rumble thread).
pub(super) fn rumble(wait: Duration) {
    if !enabled() { return; }
    let mut s = stats();
    s.rumbles += 1;
    s.rumble_wait.add_duration(wait);
}

/// A state worth matching across devices: not at rest.
fn active(p: &PadState) -> bool {
    p.buttons != 0
        || [p.left_trigger, p.right_trigger, p.left_x, p.left_y, p.right_x, p.right_y]
            .iter()
            .any(|v| v.abs() > 0.25)
}

/// The same state, to a few hundredths on each axis.
fn same(a: &PadState, b: &PadState) -> bool {
    let axes = |p: &PadState| [p.left_trigger, p.right_trigger, p.left_x, p.left_y, p.right_x, p.right_y];
    a.buttons == b.buttons && axes(a).iter().zip(axes(b)).all(|(x, y)| (x - y).abs() < 0.03)
}

/// The poll thread read the host's pads: a slot's state that changed and
/// is active is matched against the other slots' recent ones (`trails`).
pub(super) fn host_pads(pads: &[Option<PadState>; PADS], at: u64) {
    if !enabled() { return; }
    let mut s = stats();
    let s = &mut *s;
    for (slot, pad) in pads.iter().enumerate() {
        if s.last[slot] == *pad {
            continue;
        }
        s.last[slot] = *pad;
        let Some(state) = pad.as_ref().filter(|p| active(p)) else {
            continue;
        };
        for other in (0..PADS).filter(|&o| o != slot) {
            let found = s.recent[other]
                .iter()
                .rev()
                .take_while(|(_, then)| at.saturating_sub(*then) <= TRAIL_WINDOW_US)
                .find(|(p, _)| same(p, state));
            if let Some((_, then)) = found {
                s.trails[slot][other].add(at.saturating_sub(*then));
            }
        }
        let recent = &mut s.recent[slot];
        if recent.len() == KEPT {
            recent.pop_front();
        }
        recent.push_back((*state, at));
    }
}

/// The poll thread made a gamepad reading: the pad's state changed.
pub(super) fn changed(device: usize, sequence: u64, at: u64) {
    if device >= PAD_DEVICES || !enabled() {
        return;
    }
    let frame = frame();
    let mut s = stats();
    s.made[device] += 1;
    let mut unread = s.followed.iter().filter(|c| c.device == device && c.picked.is_none());
    if unread.clone().count() >= UNREAD
        && let Some(oldest) = unread.next().map(|c| c.sequence)
    {
        s.followed.retain(|c| !(c.device == device && c.sequence == oldest));
        s.dropped[device] += 1;
    }
    s.followed.push_back(Change {
        device,
        sequence,
        at,
        frame,
        presents: 0,
        picked: None,
    });
}

/// After each present (`larp_gpu::queue::on_present`).
pub(super) fn presented() {
    if !enabled() { return; }
    let at = now();
    let frame = frame();
    let mut s = stats();
    let s = &mut *s;
    for c in s.followed.iter_mut() {
        c.presents += 1;
        if c.presents == 1 {
            s.to_present.add(at.saturating_sub(c.at));
            s.to_present_frames.add(frame.saturating_sub(c.frame));
        }
        if let Some((picked, _, n)) = &mut c.picked {
            *n += 1;
            match *n {
                1 => s.pickup_to_first.add(at.saturating_sub(*picked)),
                2 => s.pickup_to_second.add(at.saturating_sub(*picked)),
                _ => {}
            }
        }
    }
    // Done with: read, and its second present after.
    s.followed
        .retain(|c| !matches!(c.picked, Some((_, _, n)) if n >= 2));
}

/// The report's line (`larp_gpu::on_every_report`).
pub(super) fn report() {
    if !enabled() { return; }
    let packets: Vec<u64> =
        super::HOST_PACKETS.iter().map(|n| n.swap(0, std::sync::atomic::Ordering::Relaxed)).collect();
    let steps: Vec<u64> =
        super::HOST_PACKET_STEPS.iter().map(|n| n.swap(0, std::sync::atomic::Ordering::Relaxed)).collect();
    tracing::debug!(
        "host pads since the last line: packet number changes per slot {packets:?}, its rise per slot {steps:?} \
         (a rise above the changes: several changes of the host's state between two polls); a host pad used since \
         the start: {}",
        super::HOST_PAD_USED.load(std::sync::atomic::Ordering::Relaxed),
    );
    let frame = frame();
    let mut s = stats();
    let s = &mut *s;
    let frames = frame.saturating_sub(s.last_frame).max(1);
    s.last_frame = frame;
    let mut devices = String::new();
    for (i, c) in s.calls.iter_mut().enumerate() {
        if c.total.iter().all(|&n| n == 0) && c.not_found == 0 && c.too_old == 0 {
            continue;
        }
        let name = if i == DEVICES {
            "none named".to_string()
        } else {
            format!("device {i}")
        };
        let per: Vec<String> = (0..CALLS)
            .filter(|&k| c.total[k] != 0)
            .map(|k| {
                format!(
                    "{} {:.2}/frame (most {})",
                    CALL_NAMES[k],
                    c.total[k] as f64 / frames as f64,
                    c.most[k]
                )
            })
            .collect();
        devices.push_str(&format!(
            "; {name}: {}, not found {}, reference too old {}",
            per.join(", "),
            c.not_found,
            c.too_old
        ));
        let frame = c.frame;
        *c = Calls {
            frame,
            ..Calls::default()
        };
    }
    let threads = std::mem::take(&mut s.threads).len();
    let mut made = Vec::new();
    for i in 0..PAD_DEVICES {
        let (n, dropped) = (std::mem::take(&mut s.made[i]), std::mem::take(&mut s.dropped[i]));
        if n != 0 || dropped != 0 {
            let unread = s.followed.iter().filter(|c| c.device == i && c.picked.is_none()).count();
            made.push(format!(
                "device {i} {n} ({unread} not read by the title yet, {dropped} no longer followed)"
            ));
        }
    }
    let mut trails = Vec::new();
    for (late, row) in s.trails.iter_mut().enumerate() {
        for (early, t) in row.iter_mut().enumerate() {
            let n = t.count;
            if n != 0 {
                trails.push(format!("host slot {late} after host slot {early} {} ms ({n})", t.ms()));
            }
        }
    }
    let empty_calls = s.get_state_empty.count;
    tracing::debug!(
        "input over {frames} frames: reading calls{devices}{}; GetCurrentTimestamp {}; gamepad readings \
         handed out: age {} ms, readings behind the newest {}, since the poll thread last read the host {} ms \
         (median/worst; current readings from {threads} threads); poll thread: interval {} ms, its wait for \
         the host lock {} ms, keyboard query {} ms, XInputGetState {} ms on a pad, {} on an empty slot on a thread of its own ({} calls); \
         rumble: {:.2} calls/frame, XInputSetState {} ms on the rumble thread, the call itself {} ms; pad changes by device: \
         {}; the same active state reached by another host slot later: {}; from a change: to the title's first read {} ms ({} frames \
         begun), to the next present {} ms ({} frames begun), the first read to the first present after it {} ms, \
         to the second {} ms",
        if devices.is_empty() { ": none" } else { "" },
        std::mem::take(&mut s.timestamps),
        s.age.ms(),
        s.behind.plain(),
        s.since_poll.ms(),
        s.interval.ms(),
        s.poll_wait.ms(),
        s.keys.ms(),
        s.get_state.ms(),
        s.get_state_empty.ms(),
        empty_calls,
        std::mem::take(&mut s.rumbles) as f64 / frames as f64,
        s.set_state.ms(),
        s.rumble_wait.ms(),
        if made.is_empty() { "none".into() } else { made.join(", ") },
        if trails.is_empty() { "none".into() } else { trails.join(", ") },
        s.to_pickup.ms(),
        s.to_pickup_frames.plain(),
        s.to_present.ms(),
        s.to_present_frames.plain(),
        s.pickup_to_first.ms(),
        s.pickup_to_second.ms(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::Arc;

    thread_local! {
        pub(super) static LOCKS: Cell<usize> = const { Cell::new(0) };
    }

    // The production logger filters DEBUG by target, independently of the
    // feature flag. Exercise the actual tracing gates, including a second
    // subscriber after the first, without installing a process-wide logger.
    #[derive(Clone, Default)]
    struct Log {
        stats: bool,
        edges: bool,
        lines: Arc<Mutex<Vec<String>>>,
    }

    impl tracing::Subscriber for Log {
        fn enabled(&self, meta: &tracing::Metadata<'_>) -> bool {
            if !meta.is_event() || meta.fields().field("message").is_none() || *meta.level() != tracing::Level::DEBUG {
                return false;
            }
            match meta.target() {
                "larp_hle::modules::gameinput::stats" => self.stats,
                "larp_hle::modules::gameinput" => self.edges,
                _ => false,
            }
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id { tracing::span::Id::from_u64(1) }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            let mut line = String::new();
            event.record(&mut |_: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                line.push_str(&format!("{value:?}"));
            });
            self.lines.lock().unwrap().push(line);
        }
    }

    // Input statistics are process-wide. Other input tests must not affect
    // the exact counts on either side of this test's filter changes.
    fn alone() -> bool {
        const CHILD: &str = "LARP_TEST_INPUT_STATS_FILTER";
        if std::env::var_os(CHILD).is_some() { return true; }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
            .env(CHILD, "1")
            .output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("1 passed;"),
            "{stdout}{}", String::from_utf8_lossy(&output.stderr));
        false
    }

    fn sample_all() {
        use super::super::PAD;
        call(Call::Current, Some(PAD));
        call(Call::Next, Some(PAD));
        failed(None, false);
        failed(Some(PAD), true);
        timestamp();
        poll_begins();
        poll_begins();
        let duration = Duration::from_micros(1234);
        poll_host(duration, duration);
        get_state(duration, true);
        get_state(duration, false);
        set_state(duration);
        rumble(duration);
        let mut pads = [None; PADS];
        pads[0] = Some(PadState { buttons: 1, ..Default::default() });
        host_pads(&pads, 100);
        pads[1] = pads[0];
        host_pads(&pads, 200);
        changed(PAD, 1, 200);
        polled();
        pad_reading(PAD, 1, 200, 2, true);
        presented();
        presented();
    }

    #[test]
    fn hidden_statistics_skip_all_locks_but_debug_still_reports_real_samples() {
        if !alone() { return; }
        let off = Log::default();
        let debug = Log { stats: true, ..Log::default() };
        tracing::subscriber::with_default(off.clone(), || {
            assert!(timer().is_none());
            // Count work, not elapsed time: 1,000 synthetic batches must not
            // enter the statistics mutex once when the report is hidden.
            for _ in 0..1_000 {
                sample_all();
                report();
            }
            assert_eq!(LOCKS.get(), 0, "invisible input telemetry acquired stats mutexes");
            assert!(off.lines.lock().unwrap().is_empty());
            assert_eq!(POLLED.load(Ordering::Relaxed), 0);
        });
        tracing::subscriber::with_default(debug.clone(), || {
            assert!(timer().is_some());
            sample_all();
            assert_eq!(LOCKS.get(), 18);
            {
                let s = STATS.lock().unwrap();
                assert_eq!(s.calls[0].total, [1, 1, 0, 0]);
                assert_eq!(s.calls[0].too_old, 1);
                assert_eq!(s.calls[DEVICES].not_found, 1);
                assert_eq!((s.get_state.count, s.get_state.worst), (1, 1234));
                assert_eq!(s.get_state_empty.count, 1);
                assert_eq!(s.rumbles, 1);
                assert_eq!((s.behind.count, s.behind.worst), (1, 1));
                assert_eq!((s.trails[1][0].count, s.trails[1][0].worst), (1, 100));
                assert_eq!(s.to_pickup.count, 1);
                assert_eq!(s.pickup_to_second.count, 1);
                assert!(s.followed.is_empty());
            }
            report();
            assert_eq!(LOCKS.get(), 19);
            let lines = debug.lines.lock().unwrap();
            assert_eq!(lines.len(), 2, "{lines:?}");
            assert!(lines[0].contains("host pads since the last line"));
            assert!(lines[1].contains("input over") && lines[1].contains("reference too old 1"));
            assert!(lines[1].contains("1.2/1.2") && lines[1].contains("host slot 1 after host slot 0"), "{lines:?}");
        });
        tracing::subscriber::with_default(off, || {
            assert!(timer().is_none());
            sample_all();
            report();
            assert_eq!(LOCKS.get(), 19);
        });
    }

    #[test]
    fn packet_reports_and_edge_logging_follow_their_own_targets() {
        if !alone() { return; }
        use super::super::{HOST_PACKETS, HOST_PACKET_STEPS, Packets};
        let counts = || (HOST_PACKETS[0].load(Ordering::Relaxed), HOST_PACKET_STEPS[0].load(Ordering::Relaxed));
        let mut packets = Packets::default();
        tracing::subscriber::with_default(Log::default(), || {
            packets.read(0, 1, 1);
            assert_eq!(counts(), (0, 0), "disabled packet report counted a packet");
            assert_eq!(packets.packet[0], None);
        });
        let edge = Log { edges: true, ..Log::default() };
        tracing::subscriber::with_default(edge.clone(), || {
            packets.read(0, 10, 1);
            packets.read(0, 12, 0);
            packets.gone(0);
            assert_eq!(counts(), (0, 0));
            let lines = edge.lines.lock().unwrap();
            assert_eq!(lines.len(), 2);
            assert!(lines[1].contains("packet number up 2"), "{lines:?}");
        });
        let stats = Log { stats: true, ..Log::default() };
        tracing::subscriber::with_default(stats.clone(), || {
            packets.read(0, 20, 1);
            packets.read(0, 23, 0);
            assert_eq!(counts(), (2, 3));
            assert!(stats.lines.lock().unwrap().is_empty());
            report();
            assert_eq!(counts(), (0, 0));
            let lines = stats.lines.lock().unwrap();
            assert_eq!(lines.len(), 2, "{lines:?}");
            assert!(lines[0].contains("[2, 0") && lines[0].contains("[3, 0"), "{lines:?}");
        });
    }
}
