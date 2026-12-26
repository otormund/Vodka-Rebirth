//! Bounded, checksummed append-only transaction journal. It detects torn
//! trailing records, corruption and impossible transitions; it is not a trust
//! anchor. The engine independently authenticates both signed manifests and
//! reconciles the actual files against them.
use super::*;

const MAGIC: &[u8; 8] = b"RBTX\x01\0\0\0";
const MAX_FRAME: usize = 4096;
const MAX_LOG: u64 = 32 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record { seq: u64, previous: [u8; 32], event: Event }

#[derive(Clone, Copy)]
struct Progress { state: Option<State>, cursor: usize, ever_applied:bool }

struct Transitions {
    plan_digest: String,
    apply: Vec<Event>,
    rollback: Vec<Event>,
}

impl Transitions {
    fn new(plan_digest: String, previous: &[bool]) -> Self {
        let mut apply = Vec::new();
        for (i, &old) in previous.iter().enumerate() {
            if old { apply.extend([Event::BackupIntent(i), Event::BackedUp(i)]); }
            apply.extend([Event::InstallIntent(i), Event::Installed(i)]);
        }
        apply.push(Event::AwaitHealth);
        let mut rollback = Vec::new();
        for i in (0..previous.len()).rev() { rollback.extend([Event::RestoreIntent(i), Event::Restored(i)]); }
        rollback.push(Event::RolledBack);
        Self { plan_digest, apply, rollback }
    }

    fn advance(&self, progress: Progress, event: &Event) -> Result<Progress> {
        let state = |next| Ok(Progress { state: Some(next), cursor: 0, ever_applied:progress.ever_applied || next==State::Applying });
        match progress.state {
            None => {
                ensure!(event == &(Event::Prepared { plan_digest: self.plan_digest.clone() }), "Invalid PREPARED plan digest");
                state(State::Prepared)
            }
            Some(State::Prepared) if *event == Event::Applying => state(State::Applying),
            Some(State::Prepared | State::Applying | State::AwaitHealth | State::RollingBack | State::RecoveryBlocked)
                if *event == Event::RollbackBegin => state(State::RollingBack),
            Some(State::Prepared | State::Applying | State::AwaitHealth | State::RollingBack | State::RecoveryBlocked)
                if *event == Event::RecoveryBlocked => state(State::RecoveryBlocked),
            Some(State::Applying) => {
                ensure!(self.apply.get(progress.cursor) == Some(event), "Unexpected paired apply transition");
                if *event == Event::AwaitHealth { state(State::AwaitHealth) }
                else { Ok(Progress { cursor: progress.cursor + 1, ..progress }) }
            }
            Some(State::AwaitHealth) if *event == Event::Committed => state(State::Committed),
            Some(State::RollingBack) => {
                ensure!(self.rollback.get(progress.cursor) == Some(event), "Unexpected paired rollback transition");
                if *event == Event::RolledBack { state(State::RolledBack) }
                else { Ok(Progress { cursor: progress.cursor + 1, ..progress }) }
            }
            _ => bail!("Invalid paired-update state transition"),
        }
    }
}

// Deterministic test-only I/O failures after a partial frame or after a
// full frame before fsync. No production caller can inject these faults.
#[cfg(test)]
#[derive(Clone, Copy)]
pub(super) enum AppendFault { PartialWrite, SyncFailure }

pub(super) struct Journal {
    file: File,
    transitions: Transitions,
    progress: Progress,
    seq: u64,
    previous: [u8; 32],
    len: u64,
    poisoned: bool,
    #[cfg(test)]
    fault: Option<(u64, AppendFault)>,
}

impl Journal {
    pub(super) fn create(layout: &Layout, path: &Path, plan_digest: String, old: &[bool]) -> Result<Self> {
        let mut file = layout.journal_file(path, true)?;
        file.write_all(MAGIC)?;
        file.sync_all()?;
        let mut journal = Self {
            file, transitions: Transitions::new(plan_digest.clone(), old),
            progress: Progress { state: None, cursor: 0, ever_applied:false }, seq: 0, previous: [0; 32], len: MAGIC.len() as u64, poisoned:false, #[cfg(test)] fault:None,
        };
        journal.append(Event::Prepared { plan_digest })?;
        Ok(journal)
    }

    pub(super) fn open(layout: &Layout, path: &Path, plan_digest: String, old: &[bool]) -> Result<Self> {
        let mut file = layout.journal_file(path, false)?;
        ensure!(file.metadata()?.len() <= MAX_LOG, "Paired-update journal exceeds limit");
        let mut bytes = Vec::new();
        (&mut file).take(MAX_LOG + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= MAX_LOG && bytes.starts_with(MAGIC), "Invalid paired-update journal header");
        let transitions = Transitions::new(plan_digest, old);
        let mut progress = Progress { state: None, cursor: 0, ever_applied:false };
        let mut seq = 0u64;
        let mut previous = [0u8; 32];
        let mut at = MAGIC.len();
        // Only an incomplete final frame is a recoverable torn tail. A
        // complete bad frame or impossible transition is never skipped.
        while at < bytes.len() {
            if bytes.len() - at < 4 { break; }
            let len = u32::from_le_bytes(bytes[at..at+4].try_into().unwrap()) as usize;
            ensure!((1..=MAX_FRAME).contains(&len), "Invalid paired-update journal frame length");
            let end = at + 4 + len + 32;
            if end > bytes.len() { break; }
            let payload = &bytes[at+4..at+4+len];
            let hash: [u8; 32] = Sha256::digest(payload).into();
            ensure!(hash.as_slice() == &bytes[end-32..end], "Corrupt paired-update journal frame");
            let record: Record = serde_json::from_slice(payload).context("Malformed paired-update journal record")?;
            ensure!(record.seq == seq + 1 && record.previous == previous, "Paired-update journal sequence mismatch");
            progress = transitions.advance(progress, &record.event)?;
            seq = record.seq; previous = hash; at = end;
        }
        ensure!(progress.state.is_some(), "Paired update never reached PREPARED");
        if at < bytes.len() {
            // After authenticating the plan and all complete records, remove
            // only the incomplete trailing bytes in our held journal file.
            file.set_len(at as u64)?;
            file.sync_all()?;
        }
        file.seek(SeekFrom::Start(at as u64))?;
        Ok(Self { file, transitions, progress, seq, previous, len: at as u64, poisoned:false, #[cfg(test)] fault:None })
    }

    pub(super) fn state(&self) -> State { self.progress.state.expect("validated PREPARED journal") }
    pub(super) fn ever_applied(&self)->bool{self.progress.ever_applied}

    #[cfg(test)]
    pub(super) fn inject_fault(&mut self, seq:u64,fault:AppendFault){
        self.fault = Some((seq, fault));
    }

    pub(super) fn append(&mut self, event: Event) -> Result<()> {
        ensure!(!self.poisoned, "Paired-update journal I/O failed; close, reopen and reconcile before proceeding");
        let next = self.transitions.advance(self.progress, &event)?;
        let record = Record { seq: self.seq + 1, previous: self.previous, event };
        let payload = serde_json::to_vec(&record)?;
        ensure!(payload.len() <= MAX_FRAME, "Paired-update journal frame exceeds limit");
        let hash: [u8; 32] = Sha256::digest(&payload).into();
        let mut frame = Vec::with_capacity(4 + payload.len() + hash.len());
        frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        frame.extend_from_slice(&payload);
        frame.extend_from_slice(&hash);
        let len = self.len + frame.len() as u64;
        ensure!(len <= MAX_LOG, "Paired-update journal exceeds limit");
        #[cfg(test)]
        let fault = if self.fault.is_some_and(|(seq, _)| seq == record.seq) {
            self.fault.take().map(|(_, fault)| fault)
        } else { None };
        let persisted: Result<()> = (|| {
            #[cfg(test)]
            if matches!(fault, Some(AppendFault::PartialWrite)) {
                self.file.write_all(&frame[..frame.len()/2])?;
                bail!("Fixture partial journal write");
            }
            self.file.write_all(&frame)?;
            #[cfg(test)]
            if matches!(fault, Some(AppendFault::SyncFailure)) {
                bail!("Fixture journal sync failure");
            }
            self.file.sync_all()?;
            Ok(())
        })();
        if let Err(error) = persisted {
            // A failed write/sync may have advanced the real file even though
            // in-memory state is unchanged. Never append with stale sequence
            // or offset. Recovery must reopen and reconcile the durable tail.
            self.poisoned = true;
            return Err(error.context("Paired-update journal write/sync failed"));
        }
        self.progress = next; self.seq = record.seq; self.previous = hash; self.len = len;
        Ok(())
    }
}
