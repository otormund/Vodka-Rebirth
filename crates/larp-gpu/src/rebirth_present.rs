//! Rebirth's opt-in CPU DXGI present-call cadence. This is NOT GPU-rendered
//! or displayed-frame timing. No file path or activation comes from the game.
//! In particular, do not use this CSV as the `perf.mjs frames` base trace.
use std::{
    fs::{self, OpenOptions},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const ARM_LIMIT: Duration = Duration::from_secs(15 * 60);
const CAPTURE_LIMIT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(250);
const MAX_ROWS: u64 = 65_536;
const CHANNEL_CAP: usize = 1024;

#[derive(Clone, Copy)]
struct Sample { id: u64, us: u64, epoch: u64 }
#[derive(Default)]
struct Trace { last: Option<Sample>, rows: u64, gaps: u64, rejected: u64 }

fn eligible(hr: i32, xefg: bool, asked: u32) -> bool {
    hr == 0 && !xefg && asked == 0
}

impl Trace {
    fn push(&mut self, row: Sample) -> bool {
        if row.id == 0 || row.epoch == 0 || self.last.is_some_and(|p|
            row.id <= p.id || row.us <= p.us || row.epoch < p.epoch)
        {
            self.rejected += 1;
            return false;
        }
        if let Some(p) = self.last {
            self.gaps = self.gaps.saturating_add(row.id - p.id - 1);
        }
        self.last = Some(row);
        self.rows += 1;
        true
    }
}

struct Event { id: u64, entry: Instant, epoch: u64 }

struct Capture {
    send: SyncSender<Event>,
    active: AtomicBool,
    stop: AtomicBool,
    epoch: AtomicU64,
    dropped: AtomicU64,
}

static CAPTURE: OnceLock<Capture> = OnceLock::new();

/// This guard is created only by the validated native internal-playtest entry.
/// On early game shutdown the best-effort stop is nonblocking; a missing
/// footer is an incomplete capture. The writer also flushes periodically.
pub struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(c) = CAPTURE.get() {
            c.stop.store(true, Ordering::Release);
            c.active.store(false, Ordering::Release);
        }
    }
}

fn require_absent(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(_) => Err(io::Error::new(io::ErrorKind::AlreadyExists, "stale present-cadence trigger/output")),
    }
}

/// Caller must supply the verified private data directory and check the
/// explicit enable marker before entering here; no external path is accepted
/// from an environment variable. Trigger and output names are fixed per PID.
/// Merely arming a capture does not write a CSV.
pub fn begin(data: &Path) -> io::Result<Guard> {
    let pid = std::process::id();
    let trigger = data.join(format!("rebirth-present-cadence-start-{pid}"));
    let output = data.join(format!("rebirth-present-cadence-{pid}.csv"));
    require_absent(&trigger)?;
    require_absent(&output)?;
    let (send, recv) = sync_channel(CHANNEL_CAP);
    CAPTURE.set(Capture {
        send, active: AtomicBool::new(false), stop: AtomicBool::new(false),
        epoch: AtomicU64::new(0), dropped: AtomicU64::new(0),
    }).map_err(|_| io::Error::other("present cadence already armed"))?;
    thread::Builder::new().name("rebirth-present-cadence".into()).spawn(move || {
        let Some(c) = CAPTURE.get() else { return };
        let result = capture(c, recv, trigger, output);
        c.active.store(false, Ordering::Release);
        if let Err(e) = result {
            eprintln!("Rebirth present cadence unavailable: {e}");
        }
    })?;
    Ok(Guard)
}

/// True only after the operator creates the fresh per-PID trigger and the
/// writer has opened the exclusive output file.
#[inline]
pub(crate) fn active() -> bool {
    CAPTURE.get().is_some_and(|c| c.active.load(Ordering::Acquire))
}

/// Break a cadence segment on swap-chain creation or attempted resize.
pub(crate) fn mark_epoch() {
    if let Some(c) = CAPTURE.get() {
        c.epoch.fetch_add(1, Ordering::Relaxed);
    }
}

/// Record entry time of a successful direct (not FG) DXGI Present call.
pub(crate) fn record(id: u64, entry: Instant, hr: i32, xefg: bool, asked: u32) {
    let Some(c) = CAPTURE.get() else { return };
    if !c.active.load(Ordering::Acquire) || !eligible(hr, xefg, asked) { return }
    let row = Event { id, entry, epoch: c.epoch.load(Ordering::Relaxed) };
    if let Err(TrySendError::Full(_)) = c.send.try_send(row) {
        c.dropped.fetch_add(1, Ordering::Relaxed);
    }
}

fn marker(path: &Path) -> io::Result<bool> {
    let m = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e), Ok(meta) => meta
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Do not follow reparse points or inspect their targets.
        if m.file_attributes() & 0x400 != 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "redirected cadence trigger"));
        }
    }
    if !m.is_file() || m.len() != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "cadence trigger must be an empty regular file"));
    }
    Ok(true)
}

fn capture(c: &Capture, recv: Receiver<Event>, trigger: PathBuf, output: PathBuf) -> io::Result<()> {
    let armed = Instant::now();
    loop {
        if c.stop.load(Ordering::Acquire) || armed.elapsed() >= ARM_LIMIT {
            return Ok(());
        }
        if marker(&trigger)? { break }
        thread::sleep(POLL);
    }
    let mut writer = BufWriter::with_capacity(64 * 1024,
        OpenOptions::new().write(true).create_new(true).open(output)?);
    let start = Instant::now();
    let unix_ms = SystemTime::now().duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    writeln!(writer, "# rebirth-present-call-cadence-v1; not GPU completion; utc_anchor_ms={unix_ms}")?;
    writeln!(writer, "title_present_id,call_entry_us,presentation_epoch")?;
    writer.flush()?;
    c.active.store(true, Ordering::Release);
    let end = start + CAPTURE_LIMIT;
    let mut trace = Trace::default();
    let mut last_flush = Instant::now();
    let mut outside = 0u64;
    let reason = loop {
        if trace.rows >= MAX_ROWS { break "row_limit" }
        if c.stop.load(Ordering::Acquire) { break "early_stop" }
        let remaining = end.saturating_duration_since(Instant::now());
        if remaining.is_zero() { break "elapsed" }
        match recv.recv_timeout(POLL.min(remaining)) {
            Ok(event) => {
                if let Some(d) = event.entry.checked_duration_since(start).filter(|d| *d < CAPTURE_LIMIT) {
                    let row = Sample { id: event.id, us: d.as_micros() as u64, epoch: event.epoch };
                    if trace.push(row) {
                        writeln!(writer, "{},{},{}", row.id, row.us, row.epoch)?;
                    }
                } else {
                    outside += 1;
                }
            }
            Err(RecvTimeoutError::Timeout) => (),
            Err(RecvTimeoutError::Disconnected) => break "disconnected",
        }
        if last_flush.elapsed() >= Duration::from_secs(1) {
            writer.flush()?;
            last_flush = Instant::now();
        }
    };
    c.active.store(false, Ordering::Release);
    // A complete *duration observation* is not a guarantee that every
    // attempted title present succeeded or that the GPU completed a frame.
    // Interior missing IDs and duplicate/non-monotonic rows remain visible.
    let pending = recv.try_iter().take(CHANNEL_CAP).count();
    writeln!(writer, "# end={reason}; rows={}; missing_ids={}; rejected={}; dropped={}; excluded_edges={}; pending_tail={pending}",
        trace.rows, trace.gaps, trace.rejected, c.dropped.load(Ordering::Relaxed), outside)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn successful_direct_fg_off_is_required() {
        assert!(eligible(0, false, 0));
        assert!(!eligible(1, false, 0));
        assert!(!eligible(-1, false, 0));
        assert!(!eligible(0, true, 0));
        assert!(!eligible(0, false, 1));
    }
    #[test]
    fn trace_preserves_title_ids_and_epoch_including_gaps() {
        let mut trace = Trace::default();
        assert!(trace.push(Sample { id: 17, us: 1_010, epoch: 1 }));
        assert!(trace.push(Sample { id: 18, us: 33_678, epoch: 1 }));
        assert!(trace.push(Sample { id: 21, us: 65_900, epoch: 2 }));
        assert_eq!(trace.gaps, 2);
        assert_eq!(trace.rows, 3);
        assert_eq!(trace.last.unwrap().id, 21);
    }
    #[test]
    fn rejects_duplicates_and_nonmonotonic_time() {
        let mut trace = Trace::default();
        assert!(trace.push(Sample { id: 9, us: 234, epoch: 1 }));
        assert!(!trace.push(Sample { id: 9, us: 235, epoch: 1 }));
        assert!(!trace.push(Sample { id: 10, us: 234, epoch: 1 }));
        assert!(trace.push(Sample { id: 10, us: 236, epoch: 2 }));
        assert_eq!(trace.rows, 2);
        assert_eq!(trace.rejected, 2);
        assert_eq!(trace.gaps, 0);
    }
}
