//! Windows signed paired update transaction. The verified worker requires
//! private handoff/health proofs; synthetic fault and authority hooks are test-only.
use super::*;
use super::signed::*;
use ring::rand::{SecureRandom, SystemRandom};
use std::collections::BTreeMap;
#[path = "paired_fs.rs"]
mod paired_fs;
use paired_fs::FileId;
pub(super) use paired_fs::{HeldFile, Layout, LeaseBundle, HelperBundle, ProvisionPoint, Provisioned,
    open_helper_bundle, provision_helper};
use super::receipt::{CURRENT_RECEIPT, STAGED_RECEIPT, PREVIOUS_RECEIPT};
#[path = "paired_journal.rs"]
mod paired_journal;
use paired_journal::Journal;

const PLAN_LIMIT: u64 = 4 * 1024 * 1024;
fn sha(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReceiptRef { pub(super) tag: String, pub(super) digest: String, pub(super) zip_size: u64 }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Selection { pub(super) previous: Previous, pub(super) candidate: ReceiptRef }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) enum Previous { EmptyPrevious, Installed(ReceiptRef) }
pub(super) struct Input<'a> {
    pub(super) previous: Option<(&'a [u8], &'a [u8])>,
    pub(super) new_raw: &'a [u8], pub(super) new_sig: &'a [u8], pub(super) zip: &'a [u8],
}
pub(super) struct ReceiptEvidence {
    pub(super) reference: ReceiptRef,
    pub(super) raw: Vec<u8>,
    pub(super) sig: Vec<u8>,
}
pub(super) struct TerminalReceipt<'a> {
    txid: &'a str, state:State, previous:Option<&'a ReceiptEvidence>, candidate:&'a ReceiptEvidence,
}
impl<'a> TerminalReceipt<'a> {
    pub(super) fn txid(&self)->&'a str{ self.txid }
    pub(super) fn state(&self)->State{ self.state }
    pub(super) fn previous(&self)->Option<&'a ReceiptEvidence>{ self.previous }
    pub(super) fn candidate(&self)->&'a ReceiptEvidence{ self.candidate }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) enum Event {
    Prepared { plan_digest: String }, Applying,
    BackupIntent(usize), BackedUp(usize), InstallIntent(usize), Installed(usize),
    AwaitHealth, RollbackBegin, RestoreIntent(usize), Restored(usize),
    RecoveryBlocked, RolledBack, Committed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MoveKind { Backup, Install, Quarantine, Restore }
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Point { BeforeRecord(Event), AfterRecord(Event), AfterDirectory { index: usize }, AfterMove { index: usize, kind: MoveKind } }
#[derive(Clone,Debug,PartialEq,Eq)]
enum PreparePoint { Directory, Evidence(&'static str), Receipt, Stage(usize), Plan, Prepared, Published }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State { Prepared, Applying, AwaitHealth, RollingBack, RecoveryBlocked, RolledBack, Committed }

// Only fixtures can construct a health acknowledgement in Phase B. The
// actual helper/PID-bound private-channel acknowledgement belongs to Phase C.
#[cfg(test)]
pub(super) struct HealthAck { txid:String, manifest_digest:String }
#[cfg(not(test))]
struct HealthAck { txid:String, manifest_digest:String }

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry { path: String, old_id: Option<FileId>, new_id: FileId }
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan { schema: u32, txid: String, selection: Selection, entries: Vec<Entry> }

type Inventory = BTreeMap<String, FileDigest>;
struct Authenticated {
    old_manifest: Option<VerifiedManifest>,
    new_manifest: VerifiedManifest,
    old: Inventory,
    new: Inventory,
    payload: BTreeMap<String, Vec<u8>>,
}
fn authorize(key: &[u8; 32], selection: &Selection, input: &Input<'_>) -> Result<Authenticated> {
    let old_manifest = match (&selection.previous, input.previous) {
        (Previous::EmptyPrevious, None) => None,
        (Previous::Installed(previous), Some((raw, sig))) => {
            let old = verify_manifest(raw, sig, key, &previous.tag, previous.zip_size)?;
            ensure!(old.digest() == previous.digest, "Old receipt does not match the confirmed signed selection");
            Some(old)
        }
        _ => bail!("Previous receipt evidence does not match the confirmed selection"),
    };
    let new = verify_manifest(input.new_raw, input.new_sig, key, &selection.candidate.tag, selection.candidate.zip_size)?;
    ensure!(new.digest() == selection.candidate.digest && old_manifest.as_ref().is_none_or(|old| old.digest() != new.digest()),
        "Paired update does not match the confirmed signed receipts");
    let payload = validate_archive(std::io::Cursor::new(input.zip), &new)?.into_files();
    let inventory = |verified: &VerifiedManifest| verified.files().iter().map(|file| (file.path.clone(), file.clone())).collect::<Inventory>();
    let old = old_manifest.as_ref().map(inventory).unwrap_or_default();
    let next = inventory(&new);
    // Never implicitly retire a previously signed path.
    ensure!(old.keys().all(|path| next.contains_key(path)), "Target omits a previously signed member; retirement is not authorized");
    Ok(Authenticated { old_manifest, new_manifest: new, old, new: next, payload })
}

fn evidence(selection: &Selection, input: &Input<'_>) -> (Option<ReceiptEvidence>, ReceiptEvidence) {
    let previous = match (&selection.previous, input.previous) {
        (Previous::Installed(reference), Some((raw, sig))) => Some(ReceiptEvidence { reference: reference.clone(), raw: raw.to_vec(), sig: sig.to_vec() }),
        _ => None, // authorize already checked the evidence/selection pairing
    };
    let candidate = ReceiptEvidence { reference: selection.candidate.clone(), raw: input.new_raw.to_vec(), sig: input.new_sig.to_vec() };
    (previous, candidate)
}

/// Pin an exact receipt, or require the whole directory absent for a fresh
/// previous. Unexplained files/dirs are never adopted. Pins live through the
/// caller's PREPARED or COMMITTED journal record.
fn pin_receipt(layout: &mut Layout, directory: &Path, expected: Option<&ReceiptEvidence>) -> Result<Vec<HeldFile>> {
    let exists = layout.directory(directory, false)?;
    let Some(expected) = expected else {
        ensure!(!exists, "A fresh install requires the current receipt directory to be absent");
        return Ok(Vec::new());
    };
    ensure!(exists, "Missing signed paired-update receipt directory");
    let mut names = vec![std::ffi::OsString::from(MANIFEST_NAME), std::ffi::OsString::from(SIGNATURE_NAME)];
    names.sort();
    ensure!(layout.entries(directory, 2)? == names, "Unexpected entries in signed receipt directory");
    let mut held = Vec::with_capacity(2);
    for (name, bytes, limit) in [(MANIFEST_NAME, expected.raw.as_slice(), MANIFEST_LIMIT),
        (SIGNATURE_NAME, expected.sig.as_slice(), SIGNATURE_LEN)] {
        let mut file = layout.open_file(&directory.join(name))?.context("Missing signed receipt member")?;
        ensure!(file.read_bounded(limit)? == bytes, "Signed receipt differs from confirmed evidence");
        held.push(file);
    }
    Ok(held)
}

impl Plan {
    fn validate(&self, auth: &Authenticated, selection: &Selection) -> Result<()> {
        ensure!(self.schema == 1 && &self.selection == selection
            && self.txid.len() == 32 && self.txid.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
            "Invalid paired-update transaction selection");
        ensure!(self.entries.len() == auth.new.len(), "Invalid paired-update inventory count");
        let mut ids = BTreeSet::new();
        for (entry, path) in self.entries.iter().zip(auth.new.keys()) {
            ensure!(&entry.path == path && entry.old_id.is_some() == auth.old.contains_key(path),
                "Paired plan differs from signed inventory");
            ensure!(ids.insert(&entry.new_id), "Duplicate staged file identity");
            if let Some(old) = &entry.old_id {
                ensure!(ids.insert(old), "Duplicate original file identity");
            }
        }
        Ok(())
    }
    fn old_flags(&self) -> Vec<bool> { self.entries.iter().map(|e| e.old_id.is_some()).collect() }
}

struct Paths { dest: PathBuf, stage: PathBuf, backup: PathBuf, quarantine: PathBuf }
enum Live { Old(HeldFile), New(HeldFile) }
struct Slot { dest: Option<Live>, stage: Option<HeldFile>, backup: Option<HeldFile>, quarantine: Option<HeldFile> }
impl Slot {
    fn old_dest(&self) -> bool { matches!(self.dest, Some(Live::Old(_))) }
    fn new_dest(&self) -> bool { matches!(self.dest, Some(Live::New(_))) }
    fn check(&self, old: bool) -> Result<()> {
        let old_count = usize::from(self.old_dest()) + usize::from(self.backup.is_some());
        let new_count = usize::from(self.new_dest()) + usize::from(self.stage.is_some()) + usize::from(self.quarantine.is_some());
        ensure!(old_count == usize::from(old) && new_count == 1, "Missing or ambiguous paired-update file");
        Ok(())
    }
}

pub(super) struct PinnedRelay {
    path:PathBuf,
    _launcher:HeldFile,
    _members:Vec<HeldFile>,
    _receipts:Vec<HeldFile>,
    _layout:Layout,
}
impl PinnedRelay {pub(super) fn path(&self)->&Path{&self.path}}
pub(super) fn pin_current_relay(base:&Path,key:&[u8;32],expected:Option<&ReceiptRef>)->Result<PinnedRelay>{
    // Idle acquisition creates only known lease files, refuses any active
    // transaction, and holds all three leases through the exact spawn.
    let mut layout=Layout::open(base,true,false)?;
    let current=base.join(CURRENT_RECEIPT);
    ensure!(layout.directory(&current,false)?,"Missing installed signed release receipt");
    let mut names=vec![std::ffi::OsString::from(MANIFEST_NAME),std::ffi::OsString::from(SIGNATURE_NAME)];
    names.sort();
    ensure!(layout.entries(&current,2)?==names,"Unexpected installed receipt directory members");
    let mut raw_pin=layout.open_file(&current.join(MANIFEST_NAME))?.context("Missing installed manifest")?;
    let mut sig_pin=layout.open_file(&current.join(SIGNATURE_NAME))?.context("Missing installed signature")?;
    let raw=raw_pin.read_bounded(MANIFEST_LIMIT)?;
    let sig=sig_pin.read_bounded(SIGNATURE_LEN)?;
    let manifest=verify_current_receipt(&raw,&sig,key)?;
    if let Some(expected)=expected {
        ensure!(manifest.digest()==expected.digest && manifest.tag()==expected.tag && manifest.archive_size()==expected.zip_size,
            "Installed receipt changed after terminal update");
    }
    // A stable helper may be older than the signed current launcher. Verify
    // the signed inventory and actual binary pair, not helper source's shader
    // list or helper's compiled application version.
    let mut held=BTreeMap::new();
    for digest in manifest.files(){
        let path=layout.install.join(&digest.path);
        ensure!(layout.member_parent(&path,false)?,"Missing signed installed member parent");
        let mut file=layout.open_file(&path)?.context("Missing signed installed member")?;
        file.verify(digest)?;
        held.insert(digest.path.clone(),file);
    }
    let core_digest=manifest.files().iter().find(|d|d.path=="vodka.exe").context("Missing signed core descriptor")?;
    let launcher_digest=manifest.files().iter().find(|d|d.path==LAUNCHER_NAME).context("Missing signed launcher descriptor")?;
    let core=held.get_mut("vodka.exe").context("Missing signed core")?.verified_bytes(core_digest)?;
    let launcher=held.get_mut(LAUNCHER_NAME).context("Missing signed launcher")?.verified_bytes(launcher_digest)?;
    manifest.verify_pair_bytes(&core,&launcher)?;
    drop(core);drop(launcher);
    let old_pin=held.remove(LAUNCHER_NAME).context("Missing exact launcher pin")?;
    let id=old_pin.id.clone();
    drop(old_pin);
    let path=layout.install.join(LAUNCHER_NAME);
    let launcher=layout.pin_launch(&path,&id,launcher_digest)?;
    Ok(PinnedRelay{path,_launcher:launcher,_members:held.into_values().collect(),_receipts:vec![raw_pin,sig_pin],_layout:layout})
}

pub(super) struct PinnedCandidate{path:PathBuf,_pin:HeldFile}
impl PinnedCandidate { pub(super) fn path(&self)->&Path{&self.path} }
pub(super) struct PreparedHandoff {
    pub(super) leases: LeaseBundle,
    pub(super) txid: String,
    pub(super) candidate: ReceiptRef,
}
pub(super) struct Engine {
    layout: Layout,
    plan: Plan,
    old_manifest: Option<VerifiedManifest>,
    new_manifest: VerifiedManifest,
    previous: Option<ReceiptEvidence>,
    candidate: ReceiptEvidence,
    old: Inventory,
    new: Inventory,
    journal: Journal,
}

impl Engine {
    pub(super) fn prepare(base: &Path, key: &[u8; 32], selection: &Selection, input: Input<'_>) -> Result<Self> {
        Self::prepare_with_hook(base,key,selection,input,|_|Ok(()))
    }
    fn prepare_with_hook(base: &Path, key: &[u8;32], selection:&Selection, input:Input<'_>,
        mut hook:impl FnMut(PreparePoint)->Result<()>) -> Result<Self> {
        // Authenticate every byte before creating any transaction directory.
        let auth = authorize(key, selection, &input)?;
        let (previous, candidate) = evidence(selection, &input);
        let mut layout = Layout::open(base, true, selection.previous == Previous::EmptyPrevious)?;
        if selection.previous==Previous::EmptyPrevious{layout.empty_install_skeleton()?;}
        let current = layout.base().join(CURRENT_RECEIPT);
        let current_pins = pin_receipt(&mut layout, &current, previous.as_ref())?;
        let needed = selection.candidate.zip_size + auth.new.values().map(|d| d.size).sum::<u64>() + 64 * 1024 * 1024;
        layout.available(needed)?;
        // Pin every existing original and fail on a new member's unexplained
        // destination before the first staged payload write.
        let mut originals = Vec::with_capacity(auth.new.len());
        for path in auth.new.keys() {
            let dest = layout.install.join(path);
            let mut file = if layout.member_parent(&dest, false)? { layout.open_read_file(&dest)? } else { None };
            match (&mut file, auth.old.get(path)) {
                (Some(file), Some(old)) => { file.verify(old)?; file.movable()?; },
                (None, None) => (),
                (Some(_), None) => bail!("An unowned file occupies a signed destination: {path}"),
                (None, Some(_)) => bail!("Missing previously signed file: {path}"),
            }
            originals.push(file);
        }
        if let Some(old_manifest) = &auth.old_manifest {
            let core_index = auth.new.keys().position(|name| name == "vodka.exe").context("Missing signed core")?;
            let launcher_index = auth.new.keys().position(|name| name == LAUNCHER_NAME).context("Missing signed launcher")?;
            let core = originals[core_index].as_mut().context("Missing original core")?.verified_bytes(&auth.old["vodka.exe"])?;
            let launcher = originals[launcher_index].as_mut().context("Missing original launcher")?.verified_bytes(&auth.old[LAUNCHER_NAME])?;
            old_manifest.verify_pair_bytes(&core, &launcher)?;
        }
        let mut nonce = [0u8; 16];
        SystemRandom::new().fill(&mut nonce).map_err(|_| anyhow!("Cannot create paired-update transaction ID"))?;
        let txid = nonce.iter().map(|b| format!("{b:02x}")).collect::<String>();
        ensure!(nonce != [0;16],"Invalid zero paired-update transaction ID");
        layout.begin_preparing(&txid)?;
        hook(PreparePoint::Directory)?;
        // Retain raw signed evidence and exact ZIP for independent revalidation
        // after interruption. Nothing here comes from an untrusted journal path.
        if let Some((old_raw, old_sig)) = input.previous {
            layout.create_file(&layout.active.join("old.json"), old_raw)?;
            hook(PreparePoint::Evidence("old.json"))?;
            layout.create_file(&layout.active.join("old.sig"), old_sig)?;
            hook(PreparePoint::Evidence("old.sig"))?;
        }
        for (name, bytes) in [("new.json", input.new_raw), ("new.sig", input.new_sig), ("package.zip", input.zip)] {
            layout.create_file(&layout.active.join(name), bytes)?;
            hook(PreparePoint::Evidence(name))?;
        }
        let staged_receipt = layout.active.join(STAGED_RECEIPT);
        let backup_receipt = layout.active.join(PREVIOUS_RECEIPT);
        ensure!(layout.directory(&staged_receipt, true)? && layout.directory(&backup_receipt, true)?,
            "Cannot stage paired-update receipt directories");
        layout.create_file(&staged_receipt.join(MANIFEST_NAME), input.new_raw)?;
        layout.create_file(&staged_receipt.join(SIGNATURE_NAME), input.new_sig)?;
        let staged_receipt_pins = pin_receipt(&mut layout, &staged_receipt, Some(&candidate))?;
        ensure!(layout.entries(&backup_receipt, 1)?.is_empty(), "Unexpected backed-up receipt");
        hook(PreparePoint::Receipt)?;
        let mut entries = Vec::with_capacity(auth.new.len());
        let mut staged = Vec::with_capacity(auth.new.len());
        for (i, (path, digest)) in auth.new.iter().enumerate() {
            let mut file = layout.create_file(&layout.active.join("stage").join(index_name(i)), &auth.payload[path])?;
            file.verify(digest)?;
            entries.push(Entry { path: path.clone(), old_id: originals[i].as_ref().map(|f| f.id.clone()), new_id: file.id.clone() });
            staged.push(file);
            hook(PreparePoint::Stage(i))?;
        }
        let plan = Plan { schema: 1, txid, selection: selection.clone(), entries };
        plan.validate(&auth, selection)?;
        let raw = serde_json::to_vec(&plan)?;
        ensure!(raw.len() as u64 <= PLAN_LIMIT, "Paired-update plan exceeds limit");
        layout.create_file(&layout.active.join("plan.json"), &raw)?;
        hook(PreparePoint::Plan)?;
        let journal = Journal::create(&layout, &layout.active.join("journal.bin"), sha(&raw), &plan.old_flags())?;
        hook(PreparePoint::Prepared)?;
        // Windows directory rename requires all children closed. The staged
        // files and receipt are authenticated and fsynced; PREPARED is
        // durable. Keep originals and current receipt pinned until publish.
        drop(journal); drop(staged); drop(staged_receipt_pins);
        layout.publish_prepared(&plan.txid)?;
        hook(PreparePoint::Published)?;
        // Re-open the exact published transaction rather than retaining a
        // path that no longer names its underlying directory object.
        let journal=Journal::open(&layout,&layout.active.join("journal.bin"),sha(&raw),&plan.old_flags())?;
        drop(originals);drop(current_pins);
        let mut engine=Self {layout,plan,old_manifest:auth.old_manifest,new_manifest:auth.new_manifest,
            previous,candidate,old:auth.old,new:auth.new,journal};
        engine.verify_prepared()?;
        Ok(engine)
    }

    pub(super) fn resume(base: &Path, key: &[u8; 32], selection: &Selection) -> Result<Self> {
        Self::resume_layout(Layout::open(base,false,false)?,key,selection)
    }
    fn resume_layout(layout:Layout,key:&[u8;32],selection:&Selection)->Result<Self>{
        let old_bytes = match &selection.previous {
            Previous::EmptyPrevious => {
                ensure!(layout.open_file(&layout.active.join("old.json"))?.is_none()
                    && layout.open_file(&layout.active.join("old.sig"))?.is_none(),
                    "Unexpected old receipt evidence for a fresh transaction");
                None
            }
            Previous::Installed(_) => Some((
                layout.read_blob(&layout.active.join("old.json"), MANIFEST_LIMIT)?,
                layout.read_blob(&layout.active.join("old.sig"), SIGNATURE_LEN)?,
            )),
        };
        let new_raw = layout.read_blob(&layout.active.join("new.json"), MANIFEST_LIMIT)?;
        let new_sig = layout.read_blob(&layout.active.join("new.sig"), SIGNATURE_LEN)?;
        let zip = layout.read_blob(&layout.active.join("package.zip"), MAX_RELEASE_ZIP)?;
        let input = Input { previous: old_bytes.as_ref().map(|(raw,sig)| (raw.as_slice(),sig.as_slice())),
            new_raw: &new_raw, new_sig: &new_sig, zip: &zip };
        let auth = authorize(key, selection, &input)?;
        let (previous, candidate) = evidence(selection, &input);
        let raw = layout.read_blob(&layout.active.join("plan.json"), PLAN_LIMIT)?;
        let plan: Plan = serde_json::from_slice(&raw).context("Invalid paired-update plan")?;
        plan.validate(&auth, selection)?;
        let journal = Journal::open(&layout, &layout.active.join("journal.bin"), sha(&raw), &plan.old_flags())?;
        Ok(Self { layout, plan, old_manifest: auth.old_manifest, new_manifest: auth.new_manifest,
            previous, candidate, old: auth.old, new: auth.new, journal })
    }

    pub(super) fn state(&self) -> State { self.journal.state() }
    fn paths(&self, i: usize) -> Paths {
        let index = index_name(i);
        Paths {
            dest: self.layout.install.join(&self.plan.entries[i].path),
            stage: self.layout.active.join("stage").join(&index),
            backup: self.layout.active.join("backup").join(&index),
            quarantine: self.layout.active.join("quarantine").join(index),
        }
    }
    fn record(&mut self, event: Event, hook: &mut impl FnMut(Point) -> Result<()>) -> Result<()> {
        hook(Point::BeforeRecord(event.clone()))?;
        self.journal.append(event.clone())?;
        hook(Point::AfterRecord(event))
    }

    // Classify each individual exact held object using both authenticated
    // bytes and the captured NTFS identity. No pathname in a journal grants
    // access. Reject unexpected files without hashing their contents.
    fn inspect(&mut self)->Result<Vec<Slot>>{self.inspect_mode(true)}
    fn inspect_mode(&mut self,movable:bool) -> Result<Vec<Slot>> {
        self.layout.recheck()?;
        let mut slots = Vec::with_capacity(self.plan.entries.len());
        for i in 0..self.plan.entries.len() {
            let p = self.paths(i);
            let entry = &self.plan.entries[i];
            let old = self.old.get(&entry.path);
            let new = &self.new[&entry.path];
            let dest = if self.layout.member_parent(&p.dest,false)? {
                if movable{self.layout.open_file(&p.dest)?}else{self.layout.open_read_file(&p.dest)?}
            }else{None};
            let dest = match dest {
                Some(mut file) if entry.old_id.as_ref() == Some(&file.id) => {
                    file.verify(old.context("Missing signed original descriptor")?)?;
                    Some(Live::Old(file))
                }
                Some(mut file) if entry.new_id == file.id => { file.verify(new)?; Some(Live::New(file)) }
                Some(_) => bail!("Unexpected destination identity: {}", entry.path),
                None => None,
            };
            let slot = Slot {
                dest,
                stage: exact(&self.layout, &p.stage, Some((&entry.new_id, new)),movable)?,
                backup: exact(&self.layout, &p.backup, entry.old_id.as_ref().zip(old),movable)?,
                quarantine: exact(&self.layout, &p.quarantine, Some((&entry.new_id, new)),movable)?,
            };
            slot.check(old.is_some())?;
            slots.push(slot);
        }
        // Verify the actual binary pair(s) from their pinned slot objects,
        // including fresh installs and terminal replay, not merely plan bytes.
        let pair = |slots: &mut [Slot], path: &str, previous: bool| -> Result<Vec<u8>> {
            let index = self.plan.entries.iter().position(|entry| entry.path == path).context("Missing signed pair member")?;
            let slot = &mut slots[index];
            if previous {
                let file = match &mut slot.dest {
                    Some(Live::Old(file)) => file,
                    _ => slot.backup.as_mut().context("Missing previous pair member")?,
                };
                file.verified_bytes(&self.old[path])
            } else {
                let file = match &mut slot.dest {
                    Some(Live::New(file)) => file,
                    _ => slot.stage.as_mut().or(slot.quarantine.as_mut()).context("Missing candidate pair member")?,
                };
                file.verified_bytes(&self.new[path])
            }
        };
        if let Some(old_manifest) = &self.old_manifest {
            let core = pair(&mut slots, "vodka.exe", true)?;
            let launcher = pair(&mut slots, LAUNCHER_NAME, true)?;
            old_manifest.verify_pair_bytes(&core, &launcher)?;
        }
        let core = pair(&mut slots, "vodka.exe", false)?;
        let launcher = pair(&mut slots, LAUNCHER_NAME, false)?;
        self.new_manifest.verify_pair_bytes(&core, &launcher)?;
        Ok(slots)
    }

    #[cfg(test)]
    pub(super) fn apply(&mut self,hook:impl FnMut(Point)->Result<()>)->Result<()>{ self.apply_inner(hook) }
    fn apply_inner(&mut self, mut hook: impl FnMut(Point) -> Result<()>) -> Result<()> {
        ensure!(self.state() == State::Prepared, "Only PREPARED is eligible for apply");
        if self.plan.selection.previous==Previous::EmptyPrevious{self.layout.empty_install_skeleton()?;}
        let mut slots = self.inspect()?;
        for (entry, slot) in self.plan.entries.iter().zip(&slots) {
            ensure!(slot.stage.is_some() && slot.quarantine.is_none() && slot.backup.is_none()
                && slot.old_dest() == entry.old_id.is_some() && !slot.new_dest(), "Prepared member changed");
            if let Some(Live::Old(file)) = &slot.dest { file.movable()?; }
            if let Some(file) = &slot.stage { file.movable()?; }
        }
        // All original/stage objects are pinned before the first apply record.
        self.record(Event::Applying, &mut hook)?;
        for (i, slot) in slots.iter_mut().enumerate() {
            let p = self.paths(i);
            if let Some(Live::Old(mut old)) = slot.dest.take() {
                self.record(Event::BackupIntent(i), &mut hook)?;
                old.move_to(&self.layout, &p.backup)?;
                slot.backup = Some(old);
                hook(Point::AfterMove { index: i, kind: MoveKind::Backup })?;
                self.record(Event::BackedUp(i), &mut hook)?;
            }
            self.record(Event::InstallIntent(i), &mut hook)?;
            // New signed release parents may be missing. Only create the
            // exact signed parent here. Empty release dirs are retained on
            // rollback rather than guessing ownership and deleting a directory.
            let missing_parent = !self.layout.member_parent(&p.dest, false)?;
            ensure!(self.layout.member_parent(&p.dest, true)?, "Missing signed install parent");
            if missing_parent { hook(Point::AfterDirectory { index: i })?; }
            let mut new = slot.stage.take().context("Missing pinned new file")?;
            new.move_to(&self.layout, &p.dest)?;
            slot.dest = Some(Live::New(new));
            hook(Point::AfterMove { index: i, kind: MoveKind::Install })?;
            self.record(Event::Installed(i), &mut hook)?;
        }
        self.record(Event::AwaitHealth, &mut hook)
    }

    pub(super) fn recover(&mut self, mut hook: impl FnMut(Point) -> Result<()>) -> Result<State> {
        let mut slots = match self.inspect() {
            Ok(slots) => slots,
            Err(error) => {
                if !matches!(self.state(), State::Committed | State::RolledBack) {
                    self.record(Event::RecoveryBlocked, &mut hook)?;
                }
                return Err(error.context("Paired recovery blocked; existing files and backups retained"));
            }
        };
        if self.state() == State::Committed {
            self.check_committed(&slots)?;
            return Ok(State::Committed);
        }
        if self.state() == State::RolledBack {
            self.check_rolled_back(&slots)?;
            return Ok(State::RolledBack);
        }
        // Recovery always rolls back pre-COMMIT. The log position only
        // constrains legal transitions; actual identities establish each
        // operation still needed, including interruption between two moves.
        self.record(Event::RollbackBegin, &mut hook)?;
        for i in (0..slots.len()).rev() {
            let p = self.paths(i);
            let slot = &mut slots[i];
            self.record(Event::RestoreIntent(i), &mut hook)?;
            if slot.new_dest() {
                let Some(Live::New(mut new)) = slot.dest.take() else { unreachable!() };
                if let Err(error) = new.move_to(&self.layout, &p.quarantine) {
                    self.record(Event::RecoveryBlocked, &mut hook)?;
                    return Err(error.context("Cannot quarantine candidate; original backup retained"));
                }
                slot.quarantine = Some(new);
                hook(Point::AfterMove { index: i, kind: MoveKind::Quarantine })?;
            }
            if let Some(mut old) = slot.backup.take() {
                if let Err(error) = old.move_to(&self.layout, &p.dest) {
                    self.record(Event::RecoveryBlocked, &mut hook)?;
                    return Err(error.context(format!("Cannot restore original; backup retained at {}", p.backup.display())));
                }
                slot.dest = Some(Live::Old(old));
                hook(Point::AfterMove { index: i, kind: MoveKind::Restore })?;
            }
            self.record(Event::Restored(i), &mut hook)?;
        }
        if let Err(error) = self.check_rolled_back(&slots) {
            self.record(Event::RecoveryBlocked, &mut hook)?;
            return Err(error);
        }
        self.record(Event::RolledBack, &mut hook)?;
        Ok(State::RolledBack)
    }

    fn check_committed(&self, slots: &[Slot]) -> Result<()> {
        for (entry, slot) in self.plan.entries.iter().zip(slots) {
            ensure!(slot.new_dest() && slot.backup.is_some() == entry.old_id.is_some()
                && slot.stage.is_none() && slot.quarantine.is_none(), "Committed pair differs from authenticated inventory");
        }
        Ok(())
    }

    fn check_rolled_back(&mut self, slots: &[Slot]) -> Result<()> {
        for (i, (entry, slot)) in self.plan.entries.iter().zip(slots).enumerate() {
            ensure!(slot.old_dest() == entry.old_id.is_some() && !slot.new_dest()
                && slot.backup.is_none() && (slot.stage.is_some() ^ slot.quarantine.is_some()),
                "Rollback did not restore the authenticated previous inventory");
            if entry.old_id.is_none() {
                let p = self.paths(i);
                if self.layout.member_parent(&p.dest, false)? {
                    ensure!(self.layout.open_file(&p.dest)?.is_none(), "Unexpected new member appeared during rollback: {}", entry.path);
                }
            }
        }
        Ok(())
    }

    pub(super) fn with_terminal_receipt<T>(&mut self, f: impl FnOnce(&mut Layout, TerminalReceipt<'_>) -> Result<T>) -> Result<T> {
        let state = self.state();
        ensure!(matches!(state, State::Committed | State::RolledBack), "Receipt publication requires a durable terminal transaction");
        let slots = self.inspect()?;
        match state {
            State::Committed => self.check_committed(&slots)?,
            State::RolledBack => self.check_rolled_back(&slots)?,
            _ => unreachable!(),
        }
        let terminal = TerminalReceipt { txid: &self.plan.txid, state, previous: self.previous.as_ref(), candidate: &self.candidate };
        let outcome = f(&mut self.layout, terminal)?;
        // Hold all exact terminal payload handles through receipt publication.
        drop(slots);
        Ok(outcome)
    }

    fn verify_prepared(&mut self)->Result<()> {
        ensure!(self.state()==State::Prepared,"Only a durable PREPARED transaction may be transferred");
        if self.plan.selection.previous==Previous::EmptyPrevious{self.layout.empty_install_skeleton()?;}
        // PREPARE and READY run before the real predecessor process exits.
        // Verify read-only pins denying writes/deletes, never request DELETE
        // access on an executable currently mapped into that old process.
        let slots=self.inspect_mode(false)?;
        for (entry,slot) in self.plan.entries.iter().zip(&slots) {
            ensure!(slot.stage.is_some() && slot.quarantine.is_none() && slot.backup.is_none()
                && slot.old_dest()==entry.old_id.is_some() && !slot.new_dest(),"Prepared member changed before handoff");
        }
        let current=self.layout.base().join(CURRENT_RECEIPT);
        let staged=self.layout.active.join(STAGED_RECEIPT);
        let backup=self.layout.active.join(PREVIOUS_RECEIPT);
        let current_pins=pin_receipt(&mut self.layout,&current,self.previous.as_ref())?;
        let staged_pins=pin_receipt(&mut self.layout,&staged,Some(&self.candidate))?;
        ensure!(self.layout.directory(&backup,false)? && self.layout.entries(&backup,1)?.is_empty(),
            "Unexpected backed-up receipt before handoff");
        drop(slots);drop(current_pins);drop(staged_pins);
        Ok(())
    }
    pub(super) fn into_handoff(mut self) -> Result<PreparedHandoff> {
        self.verify_prepared()?;
        let txid=self.plan.txid.clone();
        let candidate=self.plan.selection.candidate.clone();
        let Self{layout,journal,..}=self;
        // The helper cannot reopen an active directory while the parent
        // still holds its movable DELETE pin. Hand off only the lock files,
        // never a mutable journal or a path-derived file handle.
        drop(journal);
        Ok(PreparedHandoff{leases:layout.into_leases(),txid,candidate})
    }
    pub(super) fn resume_adopted(base: &Path, key: &[u8;32], leases: LeaseBundle, txid: &str, digest: &str) -> Result<Self> {
        let layout=Layout::adopt(base,leases)?;
        let raw=layout.read_blob(&layout.active.join("plan.json"),PLAN_LIMIT)?;
        let plan:Plan=serde_json::from_slice(&raw).context("Invalid private worker plan")?;
        ensure!(plan.txid==txid && plan.selection.candidate.digest==digest,"Pending plan does not match the exact parent challenge");
        let selection=plan.selection;
        let mut engine=Self::resume_layout(layout,key,&selection)?;
        engine.verify_prepared()?;
        Ok(engine)
    }
    pub(super) fn apply_verified(&mut self, permit: super::paired_worker::ApplyPermit) -> Result<()> {
        ensure!(permit.txid()==self.plan.txid && permit.digest()==self.plan.selection.candidate.digest,
            "Worker GO/parent-exit proof belongs to a different transaction");
        self.layout.reacquire_after_parent_exit()?;
        self.revoke_native_approval()?;
        self.apply_inner(|_|Ok(()))
    }
    pub(super) fn apply_fresh(&mut self,permit:super::paired_bootstrap::FreshPermit)->Result<()> {
        ensure!(self.plan.selection.previous==Previous::EmptyPrevious && permit.matches(&self.plan.selection.candidate),
            "Fresh installation requires the confirmed exact signed helper release");
        self.revoke_native_approval()?;
        self.apply_inner(|_|Ok(()))
    }
    fn revoke_native_approval(&self)->Result<()> {
        // Existing approvals become OFF even on a later rollback. Both
        // helpers preserve absent records and never remove runtime/mod files.
        crate::mods::consent::revoke(self.layout.base())?;
        crate::experimental_activation::revoke(self.layout.base())?;
        Ok(())
    }
    pub(super) fn has_previous(&self)->bool{self.previous.is_some()}
    pub(super) fn resume_pending(base:&Path,key:&[u8;32])->Result<Self>{
        let layout=Layout::open(base,false,false)?;
        let raw=layout.read_blob(&layout.active.join("plan.json"),PLAN_LIMIT)?;
        let plan:Plan=serde_json::from_slice(&raw).context("Invalid pending signed transaction")?;
        let mut engine=Self::resume_layout(layout,key,&plan.selection)?;
        if !matches!(engine.state(),State::Committed|State::RolledBack){
            let current=engine.layout.base().join(CURRENT_RECEIPT);
            pin_receipt(&mut engine.layout,&current,engine.previous.as_ref())?;
        }
        Ok(engine)
    }
    pub(super) fn recover_for_bootstrap(&mut self)->Result<State>{
        // PREPARED never changed a build, so a canceled old approval remains
        // valid. After APPLYING or terminal replay require fresh review.
        if self.journal.ever_applied() { self.revoke_native_approval()?; }
        self.recover(|_|Ok(()))
    }
    pub(super) fn candidate_executable(&mut self) -> Result<PinnedCandidate> {
        ensure!(self.state()==State::AwaitHealth,"Only a fully applied pair may enter private health");
        let slots=self.inspect()?;
        self.check_committed(&slots)?;
        let entry=self.plan.entries.iter().find(|entry|entry.path==LAUNCHER_NAME).context("Missing signed launcher")?;
        let path=self.layout.install.join(LAUNCHER_NAME);
        // Close DELETE-access pins before opening a read-only execution pin.
        // Recheck signed digest and recorded identity to prevent replacement
        // in this narrow window; held pin then outlives CreateProcessW.
        drop(slots);
        let file=self.layout.pin_launch(&path,&entry.new_id,&self.new[LAUNCHER_NAME])?;
        Ok(PinnedCandidate{path,_pin:file})
    }
    pub(super) fn txid(&self) -> &str { &self.plan.txid }
    pub(super) fn candidate_digest(&self) -> &str { &self.plan.selection.candidate.digest }
    pub(super) fn commit_verified(&mut self, health: super::paired_worker::VerifiedHealth) -> Result<()> {
        let ack=HealthAck{txid:health.txid(),manifest_digest:health.digest()};
        self.commit_inner(&ack,|_|Ok(()))
    }
    pub(super) fn archive_after_receipt(mut self, token: super::receipt::ReceiptPublished) -> Result<PathBuf> {
        self.with_terminal_receipt(|layout, proof| super::receipt::confirm_published(layout, proof, &token))?;
        let state = self.state();
        let slots = self.inspect()?;
        match state {
            State::Committed => self.check_committed(&slots)?,
            State::RolledBack => self.check_rolled_back(&slots)?,
            _ => bail!("Only terminal paired transactions can be archived"),
        }
        // Hold every live installed member during archive, but close the
        // pins INSIDE active (backup/stage/quarantine) before moving the
        // exact directory HANDLE. Current receipt is outside active too.
        let live: Vec<HeldFile> = slots.into_iter().filter_map(|slot| match slot.dest {
            Some(Live::Old(file) | Live::New(file)) => Some(file),
            None => None,
        }).collect();
        let current = self.layout.base().join(CURRENT_RECEIPT);
        let expected = if state == State::Committed { Some(&self.candidate) } else { self.previous.as_ref() };
        let current_pins = pin_receipt(&mut self.layout, &current, expected)?;
        let txid = self.plan.txid.clone();
        let Self { mut layout, journal, .. } = self;
        drop(journal);
        let result = layout.archive_active(&txid);
        // The live pair, receipt and both leases outlive the atomic rename.
        drop(live); drop(current_pins); drop(layout);
        result
    }

    #[cfg(test)]
    pub(super) fn health_ack_fixture(&self) -> HealthAck {
        HealthAck { txid: self.plan.txid.clone(), manifest_digest: self.plan.selection.candidate.digest.clone() }
    }
    #[cfg(test)]
    pub(super) fn commit(&mut self,ack:&HealthAck,hook:impl FnMut(Point)->Result<()>)->Result<()> {
        self.commit_inner(ack,hook)
    }
    fn commit_inner(&mut self, ack: &HealthAck, mut hook: impl FnMut(Point) -> Result<()>) -> Result<()> {
        ensure!(self.state() == State::AwaitHealth && ack.txid == self.plan.txid
            && ack.manifest_digest == self.plan.selection.candidate.digest, "Invalid paired-update health acknowledgement");
        let slots = self.inspect()?;
        self.check_committed(&slots)?;
        let current = self.layout.base().join(CURRENT_RECEIPT);
        let staged = self.layout.active.join(STAGED_RECEIPT);
        let backup = self.layout.active.join(PREVIOUS_RECEIPT);
        let current_pins = pin_receipt(&mut self.layout, &current, self.previous.as_ref())?;
        let staged_pins = pin_receipt(&mut self.layout, &staged, Some(&self.candidate))?;
        ensure!(self.layout.directory(&backup, false)? && self.layout.entries(&backup, 1)?.is_empty(),
            "Unexpected receipt backup before commit");
        self.record(Event::Committed, &mut hook)?;
        drop(current_pins); drop(staged_pins); drop(slots);
        Ok(())
        // Retain authenticated raw receipts, ZIP, previous originals and
        // terminal journal. Phase C must safely archive/finalize the active
        // transaction and commit the current installed receipt; never delete
        // backups, cache, mods, saves or unrelated state as part of this engine.
    }
}

fn index_name(i: usize) -> String { format!("{i:04}.bin") }
fn exact(layout:&Layout,path:&Path,expected:Option<(&FileId,&FileDigest)>,movable:bool)->Result<Option<HeldFile>>{
    let Some(mut file)=(if movable{layout.open_file(path)?}else{layout.open_read_file(path)?}) else{return Ok(None)};
    let (id, digest) = expected.context("Unexpected file in paired recovery slot")?;
    ensure!(&file.id == id, "Unexpected paired recovery file identity: {}", path.display());
    file.verify(digest)?;
    Ok(Some(file))
}

#[cfg(test)]
#[path = "paired_tx_tests.rs"]
pub(super) mod tests;
