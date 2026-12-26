//! Pure terminal receipt publication decisions, not filesystem authority.
//! The updater's verified terminal engine must classify each exact held file
//! from the signed original/candidate evidence before requesting a step.
//! Directory renames cannot preserve all child handles on Windows, so move
//! these individual files via the engine's handle-relative no-replace move.
use super::*;

pub(super) const CURRENT_RECEIPT: &str = "updates/current";
pub(super) const STAGED_RECEIPT: &str = "receipt-new";
pub(super) const PREVIOUS_RECEIPT: &str = "receipt-old";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Terminal { Committed, RolledBack }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Slot<'a> { Absent, Exact(&'a str), Unverified }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Member { Manifest, Signature }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pair<'a> { pub(super) manifest: Slot<'a>, pub(super) signature: Slot<'a> }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Snapshot<'a> { pub(super) current: Pair<'a>, pub(super) staged: Pair<'a>, pub(super) previous: Pair<'a> }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step { MoveCurrentToBackup(Member), MoveStageToCurrent(Member), Complete }

fn exact(digest: &str) -> Pair<'_> { Pair { manifest: Slot::Exact(digest), signature: Slot::Exact(digest) } }
const EMPTY: Pair<'static> = Pair { manifest: Slot::Absent, signature: Slot::Absent };

/// A digest is the identity of already-verified *raw receipt bytes*. For an
/// observed signature, the caller can assign Exact(digest) only by comparing
/// its literal bytes with the corresponding authenticated signature.
/// PREPARED requires an exact, flushed candidate receipt; no partial or
/// newly discovered receipt may be adopted in either terminal state.
pub(super) fn reconcile(terminal: Terminal, previous: Option<&str>, candidate: &str, observed: Snapshot<'_>) -> Result<Step> {
    use Member::*;
    use Slot::*;
    use Step::*;
    ensure!(signed::lowercase_hex(candidate,64) && previous.is_none_or(|old| old != candidate && signed::lowercase_hex(old,64)),
        "Invalid or ambiguous authenticated receipt identities");
    let old=previous.map_or(EMPTY,exact);
    let new=exact(candidate);
    let snapshot=|current,staged,previous| Snapshot { current, staged, previous };
    if terminal == Terminal::RolledBack {
        ensure!(observed == snapshot(old,new,EMPTY), "Rolled-back receipt changed; retain transaction evidence");
        return Ok(Complete);
    }
    // COMMITTED is durable before any of these moves. The only safe
    // intermediate states are exact boundaries in the fixed move order.
    if let Some(old_digest)=previous {
        let old_manifest=Pair { manifest: Exact(old_digest), signature: Absent };
        let old_signature=Pair { manifest: Absent, signature: Exact(old_digest) };
        if observed == snapshot(old,new,EMPTY) { return Ok(MoveCurrentToBackup(Manifest)); }
        if observed == snapshot(old_signature,new,old_manifest) { return Ok(MoveCurrentToBackup(Signature)); }
    }
    if observed == snapshot(EMPTY,new,old) { return Ok(MoveStageToCurrent(Manifest)); }
    let new_manifest=Pair { manifest: Exact(candidate), signature: Absent };
    let new_signature=Pair { manifest: Absent, signature: Exact(candidate) };
    if observed == snapshot(new_manifest,new_signature,old) { return Ok(MoveStageToCurrent(Signature)); }
    if observed == snapshot(new,EMPTY,old) { return Ok(Complete); }
    bail!("Receipt publication blocked: unknown, duplicate or unmatched member; retain backups")
}

#[cfg(windows)]
mod publication {
    use super::*;
    use crate::updater::paired_tx::{Layout, HeldFile, TerminalReceipt, ReceiptEvidence, State};
    use crate::updater::signed::{MANIFEST_NAME, MANIFEST_LIMIT, SIGNATURE_NAME, SIGNATURE_LEN};

    /// Cannot be constructed by an IPC caller or from a journal path. A
    /// terminal engine can archive only after this exact proof is rechecked.
    #[derive(Debug)]
    pub(in crate::updater) struct ReceiptPublished {
        txid: String,
        terminal: Terminal,
        installed_digest: Option<String>,
    }
    impl ReceiptPublished {
        pub(in crate::updater) fn matches(&self, txid: &str, terminal: Terminal, installed_digest: Option<&str>) -> bool {
            self.txid == txid && self.terminal == terminal && self.installed_digest.as_deref() == installed_digest
        }
    }

    impl Member {
        fn name(self) -> &'static str {
            match self { Self::Manifest => MANIFEST_NAME, Self::Signature => SIGNATURE_NAME }
        }
        fn limit(self) -> u64 {
            match self { Self::Manifest => MANIFEST_LIMIT, Self::Signature => SIGNATURE_LEN }
        }
        fn expected(self, evidence: &ReceiptEvidence) -> &[u8] {
            match self { Self::Manifest => &evidence.raw, Self::Signature => &evidence.sig }
        }
    }

    fn terminal_state(state: State) -> Result<Terminal> {
        match state {
            State::Committed => Ok(Terminal::Committed),
            State::RolledBack => Ok(Terminal::RolledBack),
            _ => bail!("Receipt publication requires an authenticated terminal transaction"),
        }
    }
    fn installed_digest<'a>(terminal: Terminal, evidence: &TerminalReceipt<'a>) -> Option<&'a str> {
        match terminal {
            Terminal::Committed => Some(&evidence.candidate().reference.digest),
            Terminal::RolledBack => evidence.previous().map(|old|old.reference.digest.as_str()),
        }
    }
    fn check_evidence(terminal: &TerminalReceipt<'_>) -> Result<()> {
        // Signatures and payload were authenticated by Engine; these checks
        // pin the exact evidence identity used for each file classification.
        for evidence in terminal.previous().into_iter().chain([terminal.candidate()]) {
            ensure!(format!("{:x}",Sha256::digest(&evidence.raw)) == evidence.reference.digest
                && (1..=MANIFEST_LIMIT).contains(&(evidence.raw.len() as u64))
                && evidence.sig.len() as u64 == SIGNATURE_LEN, "Invalid authenticated receipt evidence");
        }
        if let Some(old)=terminal.previous() {
            ensure!(old.reference.digest != terminal.candidate().reference.digest
                && old.raw != terminal.candidate().raw && old.sig != terminal.candidate().sig,
                "Ambiguous original/candidate receipt evidence");
        }
        ensure!(signed::lowercase_hex(terminal.txid(),32),"Invalid terminal receipt transaction ID");
        Ok(())
    }

    struct Observed<'a> {
        exists: bool,
        pair: Pair<'a>,
        manifest: Option<HeldFile>,
        signature: Option<HeldFile>,
    }
    impl Observed<'_> {
        fn take(&mut self, member: Member) -> Result<HeldFile> {
            match member { Member::Manifest => self.manifest.take(), Member::Signature => self.signature.take() }
                .context("Missing pinned receipt member")
        }
    }
    fn classify<'a>(bytes: &[u8], member: Member, proof: &TerminalReceipt<'a>) -> Slot<'a> {
        let previous=proof.previous().filter(|old| member.expected(old)==bytes);
        let candidate=member.expected(proof.candidate())==bytes;
        match (previous,candidate) {
            (Some(old),false)=>Slot::Exact(&old.reference.digest),
            (None,true)=>Slot::Exact(&proof.candidate().reference.digest),
            _=>Slot::Unverified,
        }
    }
    fn observe<'a>(layout: &mut Layout, dir: &Path, required: bool, proof: &TerminalReceipt<'a>) -> Result<Observed<'a>> {
        let exists=layout.directory(dir,false)?;
        ensure!(exists || !required,"Missing expected receipt directory; retain transaction evidence");
        if !exists {
            return Ok(Observed { exists:false,pair:EMPTY,manifest:None,signature:None });
        }
        let names=layout.entries(dir,2)?;
        ensure!(names.iter().all(|name| name==std::ffi::OsStr::new(MANIFEST_NAME) || name==std::ffi::OsStr::new(SIGNATURE_NAME))
            && names.iter().collect::<BTreeSet<_>>().len()==names.len(), "Unexpected receipt directory member; retain transaction evidence");
        let mut read=|member: Member| -> Result<(Slot<'a>,Option<HeldFile>)> {
            let listed=names.iter().any(|name|name==std::ffi::OsStr::new(member.name()));
            let file=layout.open_file(&dir.join(member.name()))?;
            ensure!(listed == file.is_some(),"Receipt member changed during inspection");
            match file {
                None=>Ok((Slot::Absent,None)),
                Some(mut held)=>{
                    let bytes=held.read_bounded(member.limit())?;
                    Ok((classify(&bytes,member,proof),Some(held)))
                }
            }
        };
        let (manifest,manifest_pin)=read(Member::Manifest)?;
        let (signature,signature_pin)=read(Member::Signature)?;
        Ok(Observed { exists:true,pair:Pair { manifest,signature },manifest:manifest_pin,signature:signature_pin })
    }
    struct Observation<'a> {
        current_path: PathBuf,
        staged_path: PathBuf,
        previous_path: PathBuf,
        current: Observed<'a>,
        staged: Observed<'a>,
        previous: Observed<'a>,
    }
    impl<'a> Observation<'a> {
        fn inspect(layout: &mut Layout, terminal: Terminal, proof: &TerminalReceipt<'a>) -> Result<Self> {
            let current_path=layout.base().join(CURRENT_RECEIPT);
            let staged_path=layout.active.join(STAGED_RECEIPT);
            let previous_path=layout.active.join(PREVIOUS_RECEIPT);
            // Installed update moves files, NEVER the current directory.
            // Fresh rollback must leave that directory absent.
            let current=observe(layout,&current_path,proof.previous().is_some(),proof)?;
            ensure!(!(terminal==Terminal::RolledBack && proof.previous().is_none() && current.exists),
                "Unexpected current receipt directory after fresh rollback");
            let staged=observe(layout,&staged_path,true,proof)?;
            let previous=observe(layout,&previous_path,true,proof)?;
            Ok(Self { current_path,staged_path,previous_path,current,staged,previous })
        }
        fn snapshot(&self) -> Snapshot<'a> {
            Snapshot { current:self.current.pair,staged:self.staged.pair,previous:self.previous.pair }
        }
        fn step(&mut self,layout: &mut Layout,step: Step) -> Result<()> {
            match step {
                Step::MoveCurrentToBackup(member) => {
                    self.current.take(member)?.move_to(layout,&self.previous_path.join(member.name()))
                }
                Step::MoveStageToCurrent(member) => {
                    // Only the first post-COMMITTED move of a fresh install
                    // may create the stable current directory. No replace.
                    if !self.current.exists {
                        ensure!(layout.directory(&self.current_path,true)?,"Cannot create current receipt directory");
                    }
                    self.staged.take(member)?.move_to(layout,&self.current_path.join(member.name()))
                }
                Step::Complete => bail!("Completed receipt has no move"),
            }
        }
    }

    fn next(terminal: Terminal, proof: &TerminalReceipt<'_>, observation: &Observation<'_>) -> Result<Step> {
        reconcile(terminal,proof.previous().map(|old|old.reference.digest.as_str()),
            &proof.candidate().reference.digest,observation.snapshot())
    }

    /// Called only by Engine::with_terminal_receipt while both installation
    /// leases and verified installed/staged/backup payload pins remain held.
    pub(in crate::updater) fn publish(layout: &mut Layout, proof: TerminalReceipt<'_>) -> Result<ReceiptPublished> {
        publish_with_hook(layout,proof,|_|Ok(()))
    }
    pub(in crate::updater) fn publish_with_hook(layout: &mut Layout, proof: TerminalReceipt<'_>, mut after_move: impl FnMut(Step)->Result<()>) -> Result<ReceiptPublished> {
        let terminal=terminal_state(proof.state())?;
        check_evidence(&proof)?;
        // Four exact no-replace moves at most (two on a fresh install),
        // independently re-observed after every operation. No file deletion.
        for _ in 0..=4 {
            let mut observed=Observation::inspect(layout,terminal,&proof)?;
            let step=next(terminal,&proof,&observed)?;
            if step==Step::Complete {
                return Ok(ReceiptPublished { txid:proof.txid().to_owned(),terminal,
                    installed_digest:installed_digest(terminal,&proof).map(str::to_owned) });
            }
            observed.step(layout,step)?;
            after_move(step)?;
        }
        bail!("Receipt publication did not converge; retain transaction evidence")
    }

    /// Archive permission is not a string path nor a durable unsigned
    /// status marker. Re-observe exact terminal receipt after publication.
    /// This method will not perform any move when rechecking a token.
    pub(in crate::updater) fn confirm_published(layout: &mut Layout, proof: TerminalReceipt<'_>, token: &ReceiptPublished) -> Result<()> {
        let terminal=terminal_state(proof.state())?;
        check_evidence(&proof)?;
        ensure!(token.matches(proof.txid(),terminal,installed_digest(terminal,&proof)),"Receipt publication token differs from terminal transaction");
        let observed=Observation::inspect(layout,terminal,&proof)?;
        ensure!(next(terminal,&proof,&observed)?==Step::Complete,"Current receipt publication is incomplete");
        Ok(())
    }
}
#[cfg(windows)]
pub(super) use publication::{confirm_published, publish, publish_with_hook, ReceiptPublished};
#[cfg(test)]
#[path = "receipt_tests.rs"]
mod tests;
