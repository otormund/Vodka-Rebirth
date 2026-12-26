use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::{cell::Cell, io::Cursor, os::windows::fs::symlink_file};
use zip::{ZipWriter, write::SimpleFileOptions};

fn sha(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }
fn fixture_pe(launcher: bool, tag: &str, build: &str) -> Vec<u8> {
    let mut data = vec![0u8; 0x80 + 24 + 0xf0];
    data[..2].copy_from_slice(b"MZ");
    data[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    data[0x80..0x84].copy_from_slice(b"PE\0\0");
    data[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
    data[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
    data[0x94..0x96].copy_from_slice(&0xf0u16.to_le_bytes());
    data[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
    data.extend_from_slice(format!("VODKA-BUILD-ID:{build};").as_bytes());
    data.extend_from_slice(PRODUCT.as_bytes());
    if launcher {
        let version = release_version(tag).unwrap();
        let ms = (version.major as u32) << 16 | version.minor as u32;
        let ls = (version.patch as u32) << 16;
        for unit in "VS_VERSION_INFO\0\0".encode_utf16() { data.extend_from_slice(&unit.to_le_bytes()); }
        for word in [0xfeef04bdu32, 0x10000, ms, ls, ms, ls] { data.extend_from_slice(&word.to_le_bytes()); }
    }
    data
}
pub(in crate::updater) struct Package {
    pub(in crate::updater) files: BTreeMap<String, Vec<u8>>,
    pub(in crate::updater) raw: Vec<u8>, pub(in crate::updater) sig: Vec<u8>, pub(in crate::updater) zip: Vec<u8>,
    pub(in crate::updater) receipt: ReceiptRef, pub(in crate::updater) key: [u8; 32],
}
fn package(tag: &str, build: &str, extra: bool, retire: bool) -> Package {
    package_with_launcher(tag,build,extra,retire,None)
}
pub(in crate::updater) fn package_with_launcher(tag: &str, build: &str, extra: bool, retire: bool, executable: Option<Vec<u8>>) -> Package {
    let mut files = BTreeMap::from([
        ("vodka.exe".to_owned(), fixture_pe(false, tag, build)),
        (LAUNCHER_NAME.to_owned(), executable.unwrap_or_else(|| fixture_pe(true, tag, build))),
    ]);
    for path in [
        "LICENSE", "README.md", "CHANGELOG.md", "licenses/Archivo-OFL.txt",
        "licenses/D3D12MA-LICENSE.txt", "licenses/D3D12MA-NOTICES.txt",
        "licenses/NIS-LICENSE.txt", "licenses/VI-Ultrawide-CREDITS.txt",
        "shader-replace/0123456789abcdef.pixel.dxil",
    ] { files.insert(path.to_owned(), format!("{tag}/{path}").into_bytes()); }
    if extra || retire { files.insert("shader-replace/1122334455667788.compute.dxil".into(), b"new shader".to_vec()); }
    if extra { files.insert(format!("shader-replace/{}", crate::pcsetup::SHADOW_OD), b"new NVIDIA shader".to_vec()); }
    if retire { files.remove("shader-replace/0123456789abcdef.pixel.dxil"); }
    let mut zipper = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in &files {
        zipper.start_file(name, SimpleFileOptions::default()).unwrap();
        zipper.write_all(bytes).unwrap();
    }
    let zip = zipper.finish().unwrap().into_inner();
    let entry = |path: &str, bytes: &[u8]| FileDigest { path: path.into(), size: bytes.len() as u64, sha256: sha(bytes) };
    let manifest = Manifest {
        schema: 1, product: PRODUCT.into(), repository: REPOSITORY.into(), target: TARGET.into(), tag: tag.into(),
        build_id: build.into(), archive: entry(ZIP_NAME, &zip), files: files.iter().map(|(path, data)| entry(path, data)).collect(),
    };
    let raw = serde_json::to_vec(&manifest).unwrap();
    // Public test key, never a release signing identity.
    let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let key = pair.public_key().as_ref().try_into().unwrap();
    let sig = pair.sign(&raw).as_ref().to_vec();
    let receipt = ReceiptRef { tag: tag.into(), digest: sha(&raw), zip_size: zip.len() as u64 };
    Package { files, raw, sig, zip, receipt, key }
}
pub(in crate::updater) struct Fixture {
    _temp: tempfile::TempDir, pub(in crate::updater) base: PathBuf,
    pub(in crate::updater) old: Package, pub(in crate::updater) new: Package,
    selection: Selection, unrelated: Vec<(PathBuf, Vec<u8>)>,
}
impl Fixture {
    pub(in crate::updater) fn new() -> Self { Self::make(false) }
    pub(in crate::updater) fn fresh() -> Self { Self::make(true) }
    fn make(fresh: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("rebirth");
        let root = base.join("install");
        fs::create_dir_all(&root).unwrap();
        let old = package("v0.0.1", "abcdef123456-20261225000000", false, false);
        let new = package("v0.0.2", "abcdef123456-20261225000001", true, false);
        if !fresh {
            for (path, bytes) in &old.files {
                let dest = root.join(path);
                fs::create_dir_all(dest.parent().unwrap()).unwrap();
                fs::write(dest, bytes).unwrap();
            }
            let current = base.join(CURRENT_RECEIPT);
            fs::create_dir_all(&current).unwrap();
            fs::write(current.join(MANIFEST_NAME), &old.raw).unwrap();
            fs::write(current.join(SIGNATURE_NAME), &old.sig).unwrap();
        }
        let mut unrelated = Vec::new();
        for path in ["launcher-config.json", "data/settings.ini", "data/7952987A/saves/slot", "cache/shaders/preserved",
            "install/mods/private.dll", "install/dlss/nvngx_dlss.dll", "install/shader-replace/ffffffffffffffff.pixel.dxil", "install/notes.txt"] {
            if fresh && path.starts_with("install/"){continue;}
            let dest = base.join(path);
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            let bytes = format!("unrelated fixture/{path}").into_bytes();
            fs::write(&dest, &bytes).unwrap();
            unrelated.push((dest, bytes));
        }
        let selection = Selection { previous: if fresh { Previous::EmptyPrevious } else { Previous::Installed(old.receipt.clone()) }, candidate: new.receipt.clone() };
        Self { _temp: temp, base, old, new, selection, unrelated }
    }
    pub(in crate::updater) fn root(&self) -> PathBuf { self.base.join("install") }
    pub(in crate::updater) fn active(&self) -> PathBuf { self.base.join("updates/v1/active") }
    fn input(&self) -> Input<'_> { Input { previous: if self.selection.previous == Previous::EmptyPrevious { None } else { Some((&self.old.raw, &self.old.sig)) }, new_raw: &self.new.raw, new_sig: &self.new.sig, zip: &self.new.zip } }
    pub(in crate::updater) fn prepare(&self) -> Result<Engine> { Engine::prepare(&self.base, &self.old.key, &self.selection, self.input()) }
    pub(in crate::updater) fn resume(&self) -> Result<Engine> { Engine::resume(&self.base, &self.old.key, &self.selection) }
    pub(in crate::updater) fn assert_unrelated(&self) {
        for (path, bytes) in &self.unrelated { assert_eq!(&fs::read(path).unwrap(), bytes, "{}", path.display()); }
    }
    pub(in crate::updater) fn assert_previous(&self) {
        if self.selection.previous == Previous::EmptyPrevious {
            for path in self.new.files.keys() { assert!(!self.root().join(path).exists(), "{path}"); }
        } else {
            for (path, bytes) in &self.old.files { assert_eq!(&fs::read(self.root().join(path)).unwrap(), bytes, "{path}"); }
            for path in self.new.files.keys().filter(|path| !self.old.files.contains_key(*path)) { assert!(!self.root().join(path).exists(), "{path}"); }
        }
        self.assert_unrelated();
    }
    pub(in crate::updater) fn assert_candidate(&self) {
        for (path, bytes) in &self.new.files { assert_eq!(&fs::read(self.root().join(path)).unwrap(), bytes, "{path}"); }
        self.assert_unrelated();
    }
    fn index(&self, path: &str) -> usize { self.new.files.keys().position(|name| name == path).unwrap() }
    fn backup(&self, path: &str) -> PathBuf { self.active().join("backup").join(format!("{:04}.bin", self.index(path))) }
}
fn no_cut(_: Point) -> Result<()> { Ok(()) }

#[test]
fn prepared_apply_commit_preserves_unrelated_and_signed_prior_backups() {
    let fixture = Fixture::new();
    let mut engine = fixture.prepare().unwrap();
    assert_eq!(engine.state(), State::Prepared);
    fixture.assert_previous();
    engine.apply(no_cut).unwrap();
    assert_eq!(engine.state(), State::AwaitHealth);
    fixture.assert_candidate();
    let ack = engine.health_ack_fixture();
    engine.commit(&ack, no_cut).unwrap();
    assert_eq!(engine.state(), State::Committed);
    drop(engine);
    let mut recovered = fixture.resume().unwrap();
    assert_eq!(recovered.recover(no_cut).unwrap(), State::Committed);
    fixture.assert_candidate();
    for (name, bytes) in &fixture.old.files { assert_eq!(&fs::read(fixture.backup(name)).unwrap(), bytes, "{name}"); }
}
#[test]
fn cross_version_update_and_rollback_preserve_default_and_selected_alternate_caches() {
    // These are path/byte sentinels, not executable shader or driver blobs. The
    // transaction must leave them alone; compatibility belongs to the core.
    fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        let mut entries = BTreeMap::new();
        let mut pending = vec![root.to_owned()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                let relative = path.strip_prefix(root).unwrap().to_owned();
                let ty = entry.file_type().unwrap();
                if ty.is_dir() {
                    entries.insert(relative, None);
                    pending.push(path);
                } else {
                    assert!(ty.is_file(), "unexpected fixture entry: {}", path.display());
                    entries.insert(relative, Some(fs::read(path).unwrap()));
                }
            }
        }
        entries
    }

    fn seed(root: &Path, label: &str) {
        let paths = [
            format!("shaders/00/{}", "1".repeat(62)),
            format!("pipelines/blobs/aa/{}", "2".repeat(30)),
            format!("pipelines/blobs/warm-manifest-v2-{}.bin", "3".repeat(64)),
            "pipelines/created-pipelines.bin".into(),
            "pipelines/created-shaders.bin".into(),
            "pipelines/drawn-pipelines.txt".into(),
            "pipelines/quad-pipelines.txt".into(),
            "shaders/prep-inflight/v1/offline/recovery".into(),
            "shaders/prep-crashes.log".into(),
        ];
        for relative in paths {
            let path = root.join(&relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, format!("{label}/{relative}")).unwrap();
        }
    }

    for select_alternate in [false, true] {
        for commit in [false, true] {
            let mut fixture = Fixture::new(); // signed v0.0.1 -> v0.0.2
            let default = fixture.base.join("cache");
            let canonical = fixture._temp.path().canonicalize().unwrap();
            let canonical = canonical.to_str().unwrap();
            let ordinary = PathBuf::from(canonical.strip_prefix(r"\\?\").unwrap_or(canonical));
            let alternate = crate::rebirth::register_state_root(
                &fixture.base, "cache", &ordinary.join("alternate-cache"),
                &fixture.base.join("data"), None, "0123456789abcdef0123456789abcdef",
            ).unwrap();
            seed(&default, "default");
            seed(&alternate, "alternate");

            let selected = if select_alternate { &alternate } else { &default };
            let mut config = crate::config::fixture::at(&fixture.base);
            config.paths.larp_exe = fixture.root().join("vodka.exe");
            config.paths.cache_dir = selected.clone();
            config.launch.auto_runtimes = false;
            let config_path = fixture.base.join("launcher-config.json");
            let config_bytes = serde_json::to_vec_pretty(&config).unwrap();
            fs::write(&config_path, &config_bytes).unwrap();
            // Replace only the fixture's synthetic config sentinel with the
            // valid config; the common unrelated-state assertion still applies.
            fixture.unrelated.iter_mut().find(|(path, _)| path == &config_path).unwrap().1 =
                config_bytes.clone();

            let registry = fixture.base.join("state-roots-v1");
            let default_before = snapshot(&default);
            let alternate_before = snapshot(&alternate);
            let registry_before = snapshot(&registry);
            let assert_preserved = || {
                assert_eq!(snapshot(&default), default_before, "default cache changed");
                assert_eq!(snapshot(&alternate), alternate_before, "alternate cache changed");
                assert_eq!(snapshot(&registry), registry_before, "state ownership changed");
                assert_eq!(fs::read(&config_path).unwrap(), config_bytes, "config changed");
                let saved = crate::config::Config::read_saved(&fixture.base).unwrap().unwrap();
                assert_eq!(&saved.paths.cache_dir, selected, "selected cache path changed");
                assert!(!fixture.root().join("cache").exists(), "unexpected install-local cache");
            };

            assert_preserved();
            let mut engine = fixture.prepare().unwrap();
            fixture.assert_previous();
            assert_preserved();
            engine.apply(no_cut).unwrap();
            fixture.assert_candidate();
            assert_preserved();
            if commit {
                engine.commit(&engine.health_ack_fixture(), no_cut).unwrap();
                assert_preserved();
            }
            drop(engine);
            let mut recovered = fixture.resume().unwrap();
            let expected = if commit { State::Committed } else { State::RolledBack };
            assert_eq!(recovered.recover(no_cut).unwrap(), expected);
            if commit { fixture.assert_candidate(); } else { fixture.assert_previous(); }
            assert_preserved();
            assert_eq!(recovered.recover(no_cut).unwrap(), expected);
            assert_preserved();
        }
    }
}

#[test]
fn all_apply_interruption_points_recover_previous_idempotently() {
    let baseline = Fixture::new();
    let mut engine = baseline.prepare().unwrap();
    let mut points = Vec::new();
    engine.apply(|point| { points.push(point); Ok(()) }).unwrap();
    drop(engine);
    assert!(points.iter().any(|point| matches!(point, Point::AfterMove { kind: MoveKind::Backup, .. })));
    assert!(points.iter().any(|point| matches!(point, Point::AfterMove { kind: MoveKind::Install, .. })));
    assert!(points.iter().any(|point| matches!(point, Point::AfterDirectory { .. })));
    for cut in 0..points.len() {
        let fixture = Fixture::new();
        let mut engine = fixture.prepare().unwrap();
        let index = Cell::new(0);
        assert!(engine.apply(|point| {
            let i = index.get(); index.set(i + 1);
            if i == cut { assert_eq!(point, points[cut]); bail!("fixture interruption") }
            Ok(())
        }).is_err(), "{cut}");
        drop(engine);
        let mut recovery = fixture.resume().unwrap_or_else(|e| panic!("resume at {:?}: {e:#}", points[cut]));
        assert_eq!(recovery.recover(no_cut).unwrap_or_else(|e| panic!("recover at {:?}: {e:#}", points[cut])), State::RolledBack);
        fixture.assert_previous();
        assert_eq!(recovery.recover(no_cut).unwrap(), State::RolledBack);
    }
    println!("Tested {} apply cut points", points.len());
}
#[test]
fn rollback_interruption_points_recover_previous_again() {
    let baseline = Fixture::new();
    let mut engine = baseline.prepare().unwrap();
    engine.apply(no_cut).unwrap();
    let mut points = Vec::new();
    assert_eq!(engine.recover(|point| { points.push(point); Ok(()) }).unwrap(), State::RolledBack);
    drop(engine);
    assert!(points.iter().any(|point| matches!(point, Point::AfterMove { kind: MoveKind::Quarantine, .. })));
    for cut in 0..points.len() {
        let fixture = Fixture::new();
        let mut engine = fixture.prepare().unwrap();
        engine.apply(no_cut).unwrap();
        let index = Cell::new(0);
        assert!(engine.recover(|point| {
            let i = index.get(); index.set(i + 1);
            if i == cut { assert_eq!(point, points[cut]); bail!("fixture interruption") }
            Ok(())
        }).is_err(), "{cut}");
        drop(engine);
        let mut recovery = fixture.resume().unwrap();
        assert_eq!(recovery.recover(no_cut).unwrap_or_else(|e| panic!("recover at {:?}: {e:#}", points[cut])), State::RolledBack);
        fixture.assert_previous();
    }
    println!("Tested {} rollback cut points", points.len());
}
#[test]
fn commit_only_with_exact_ack_and_durable_marker() {
    for after in [false, true] {
        let fixture = Fixture::new();
        let mut engine = fixture.prepare().unwrap();
        engine.apply(no_cut).unwrap();
        let mut bad = engine.health_ack_fixture();
        bad.manifest_digest = "0".repeat(64);
        assert!(engine.commit(&bad, no_cut).is_err());
        let mut bad = engine.health_ack_fixture();
        bad.txid = "0".repeat(32);
        assert!(engine.commit(&bad, no_cut).is_err());
        let ack = engine.health_ack_fixture();
        assert!(engine.commit(&ack, |point| {
            if point == if after { Point::AfterRecord(Event::Committed) } else { Point::BeforeRecord(Event::Committed) } {
                bail!("fixture interruption");
            }
            Ok(())
        }).is_err());
        drop(engine);
        let mut recovery = fixture.resume().unwrap();
        if after {
            assert_eq!(recovery.recover(no_cut).unwrap(), State::Committed);
            fixture.assert_candidate();
        } else {
            assert_eq!(recovery.recover(no_cut).unwrap(), State::RolledBack);
            fixture.assert_previous();
        }
    }
}
#[test]
fn unexpected_destination_blocks_recovery_and_preserves_original_backup() {
    let fixture = Fixture::new();
    let path = "README.md";
    let target = fixture.root().join(path);
    let mut engine = fixture.prepare().unwrap();
    let index = fixture.index(path);
    assert!(engine.apply(|point| {
        if point == (Point::AfterMove { index, kind: MoveKind::Backup }) {
            fs::write(&target, b"another writer").unwrap();
        }
        Ok(())
    }).is_err());
    drop(engine);
    let mut recovery = fixture.resume().unwrap();
    assert!(recovery.recover(no_cut).is_err());
    assert_eq!(recovery.state(), State::RecoveryBlocked);
    assert_eq!(fs::read(&target).unwrap(), b"another writer");
    assert_eq!(&fs::read(fixture.backup(path)).unwrap(), &fixture.old.files[path]);
    fixture.assert_unrelated();
    fs::remove_file(target).unwrap(); // only the synthetic conflicting file
    assert_eq!(recovery.recover(no_cut).unwrap(), State::RolledBack);
    fixture.assert_previous();
}
#[test]
fn manifest_selection_and_existing_unowned_paths_rejected_before_mutation() {
    let fixture = Fixture::new();
    let mut bad = fixture.selection.clone(); bad.candidate.digest = "0".repeat(64);
    assert!(Engine::prepare(&fixture.base, &fixture.old.key, &bad, fixture.input()).is_err());
    let mut damaged = fixture.new.zip.clone(); damaged.push(1);
    assert!(Engine::prepare(&fixture.base, &fixture.old.key, &fixture.selection, Input { zip: &damaged, ..fixture.input() }).is_err());
    fixture.assert_previous();
    let added = fixture.root().join("shader-replace/1122334455667788.compute.dxil");
    fs::write(&added, b"custom file").unwrap();
    assert!(fixture.prepare().is_err());
    assert_eq!(fs::read(&added).unwrap(), b"custom file");
    fixture.assert_unrelated();
}
#[test]
fn signed_target_removal_is_not_implicit_retirement() {
    let fixture = Fixture::new();
    let retired = package("v0.0.2", "abcdef123456-20261225000001", true, true);
    let selection = Selection { previous: Previous::Installed(fixture.old.receipt.clone()), candidate: retired.receipt.clone() };
    let input = Input { previous: Some((&fixture.old.raw, &fixture.old.sig)), new_raw: &retired.raw, new_sig: &retired.sig, zip: &retired.zip };
    assert!(Engine::prepare(&fixture.base, &fixture.old.key, &selection, input).is_err());
    fixture.assert_previous();
}
#[test]
fn busy_install_and_reparse_member_refused_without_touching_referent() {
    let fixture = Fixture::new();
    let lock = crate::instance::lock_install(&fixture.root()).unwrap();
    assert!(fixture.prepare().is_err());
    drop(lock);
    let path = fixture.root().join("README.md");
    let outside = fixture.base.join("outside");
    fs::write(&outside, b"outside fixture").unwrap();
    fs::remove_file(&path).unwrap();
    symlink_file(&outside, &path).unwrap();
    assert!(fixture.prepare().is_err());
    assert_eq!(fs::read(&outside).unwrap(), b"outside fixture");
    fixture.assert_unrelated();
}
#[test]
fn torn_journal_tail_recovers_but_invalid_complete_record_is_blocked() {
    for torn in [true, false] {
        let fixture = Fixture::new();
        let mut engine = fixture.prepare().unwrap();
        engine.apply(no_cut).unwrap();
        drop(engine);
        let mut journal = File::options().append(true).open(fixture.active().join("journal.bin")).unwrap();
        if torn { journal.write_all(&[9, 0]).unwrap(); } else {
            journal.write_all(&1u32.to_le_bytes()).unwrap(); journal.write_all(b"x").unwrap(); journal.write_all(&[0; 32]).unwrap();
        }
        journal.sync_all().unwrap();
        drop(journal);
        if torn {
            let mut recovery = fixture.resume().unwrap();
            assert_eq!(recovery.recover(no_cut).unwrap(), State::RolledBack);
            fixture.assert_previous();
        } else {
            assert!(fixture.resume().is_err());
            fixture.assert_candidate();
        }
    }
}
#[test]
fn staged_identity_replacement_and_forged_plan_are_refused() {
    let fixture = Fixture::new();
    let engine = fixture.prepare().unwrap();
    drop(engine);
    let file = fixture.active().join("stage/0000.bin");
    let swapped = fixture.active().join("displaced.bin");
    let bytes = fs::read(&file).unwrap();
    fs::rename(&file, &swapped).unwrap();
    fs::write(&file, &bytes).unwrap(); // equal contents, different NTFS identity
    let mut engine = fixture.resume().unwrap();
    assert!(engine.apply(no_cut).is_err());
    fixture.assert_previous();
    drop(engine);
    let plan = fixture.active().join("plan.json");
    let mut raw: serde_json::Value = serde_json::from_slice(&fs::read(&plan).unwrap()).unwrap();
    raw["entries"][0]["path"] = serde_json::json!("../launcher-config.json");
    fs::write(plan, serde_json::to_vec(&raw).unwrap()).unwrap();
    assert!(fixture.resume().is_err());
    fixture.assert_previous();
}

#[test]
fn staged_and_original_handles_refuse_path_substitution_during_apply() {
    let fixture = Fixture::new();
    let mut engine = fixture.prepare().unwrap();
    engine.apply(|point| {
        if point == Point::BeforeRecord(Event::Applying) {
            assert!(fs::rename(fixture.active().join("stage/0000.bin"), fixture.active().join("evil")).is_err());
            assert!(fs::rename(fixture.root().join("README.md"), fixture.root().join("evil")).is_err());
        }
        Ok(())
    }).unwrap();
    fixture.assert_candidate();
    assert_eq!(engine.recover(no_cut).unwrap(), State::RolledBack);
    fixture.assert_previous();
}

#[test]
fn tampered_backup_or_signed_receipt_never_causes_unsafe_rollback() {
    for signed_receipt in [false, true] {
        let fixture = Fixture::new();
        let mut engine = fixture.prepare().unwrap();
        engine.apply(no_cut).unwrap();
        drop(engine);
        if signed_receipt {
            fs::write(fixture.active().join("new.sig"), [0u8; 64]).unwrap();
            assert!(fixture.resume().is_err());
        } else {
            let backup = fixture.backup("README.md");
            let displaced = fixture.active().join("displaced-backup.bin");
            let bytes = fs::read(&backup).unwrap();
            fs::rename(&backup, &displaced).unwrap();
            fs::write(&backup, &bytes).unwrap();
            let mut recovery = fixture.resume().unwrap();
            assert!(recovery.recover(no_cut).is_err());
            assert_eq!(recovery.state(), State::RecoveryBlocked);
            assert_eq!(fs::read(displaced).unwrap(), bytes);
        }
        fixture.assert_candidate();
    }
}

#[test]
fn incomplete_preparation_cannot_become_an_apply_or_modify_originals() {
    let fixture = Fixture::new();
    let active = fixture.active();
    // Simulated interruption before the authenticated PREPARED record.
    for name in ["stage", "backup", "quarantine"] { fs::create_dir_all(active.join(name)).unwrap(); }
    fs::write(active.join("stage/0000.bin"), b"incomplete").unwrap();
    assert!(fixture.resume().is_err());
    assert!(fixture.prepare().is_err());
    fixture.assert_previous();
    assert_eq!(fs::read(active.join("stage/0000.bin")).unwrap(), b"incomplete");
}

#[test]
fn journal_io_failure_poison_blocks_live_recovery_until_reopen() {
    use paired_journal::AppendFault;
    for fault in [AppendFault::PartialWrite, AppendFault::SyncFailure] {
        let fixture = Fixture::new();
        let mut engine = fixture.prepare().unwrap();
        // PREPARED=1, APPLYING=2, BackupIntent(0)=3: the original has
        // actually moved before the injected BackedUp(0) write/sync failure.
        engine.journal.inject_fault(4, fault);
        let error = engine.apply(no_cut).unwrap_err();
        assert!(format!("{error:#}").contains("journal write/sync failed"), "{error:#}");
        let first = fixture.new.files.keys().next().unwrap();
        assert!(!fixture.root().join(first).exists());
        assert_eq!(&fs::read(fixture.backup(first)).unwrap(), &fixture.old.files[first]);
        let path = fixture.active().join("journal.bin");
        let before = fs::read(&path).unwrap();
        let error = engine.recover(no_cut).unwrap_err();
        assert!(format!("{error:#}").contains("close, reopen and reconcile"), "{error:#}");
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(!fixture.root().join(first).exists());
        drop(engine);
        let mut recovery = fixture.resume().unwrap();
        assert_eq!(recovery.recover(no_cut).unwrap(), State::RolledBack);
        fixture.assert_previous();
    }
}

#[test]
fn phase_c_fresh_install_empty_previous_commits_and_rolls_back() {
    for commit in [false, true] {
        let fixture = Fixture::fresh();
        let selection = Selection {
            previous: Previous::EmptyPrevious,
            candidate: fixture.new.receipt.clone(),
        };
        let mut engine = Engine::prepare(&fixture.base, &fixture.new.key, &selection,
            Input { previous: None, ..fixture.input() }).unwrap();
        assert_eq!(engine.state(), State::Prepared);
        assert!(!fixture.active().join("old.json").exists());
        assert!(!fixture.active().join("old.sig").exists());
        engine.apply(no_cut).unwrap();
        fixture.assert_candidate();
        if commit {
            engine.commit(&engine.health_ack_fixture(), no_cut).unwrap();
        }
        drop(engine);
        let mut resumed = Engine::resume(&fixture.base, &fixture.new.key, &selection).unwrap();
        assert_eq!(resumed.recover(no_cut).unwrap(), if commit { State::Committed } else { State::RolledBack });
        resumed.with_terminal_receipt(|_, receipt| {
            assert_eq!(receipt.state, if commit { State::Committed } else { State::RolledBack });
            assert!(receipt.previous.is_none());
            assert_eq!(receipt.candidate.reference, fixture.new.receipt);
            assert_eq!(receipt.candidate.raw, fixture.new.raw);
            assert_eq!(receipt.candidate.sig, fixture.new.sig);
            Ok(())
        }).unwrap();
        if commit { fixture.assert_candidate(); }
        else {
            for name in fixture.new.files.keys() { assert!(!fixture.root().join(name).exists(), "{name}"); }
            fixture.assert_unrelated();
        }
    }
}
#[test]
fn phase_c_empty_previous_never_adopts_occupied_signed_path_or_current() {
    let fixture = Fixture::new();
    // Remove only the fixture current receipt, leaving its occupied signed
    // installation. EmptyPrevious must not adopt those files as originals.
    let current = fixture.base.join(CURRENT_RECEIPT);
    fs::remove_file(current.join(MANIFEST_NAME)).unwrap();
    fs::remove_file(current.join(SIGNATURE_NAME)).unwrap();
    fs::remove_dir(&current).unwrap();
    let selection = Selection { previous: Previous::EmptyPrevious, candidate: fixture.new.receipt.clone() };
    assert!(Engine::prepare(&fixture.base, &fixture.new.key, &selection,
        Input { previous: None, ..fixture.input() }).is_err());
    fixture.assert_previous();
    for name in fixture.old.files.keys() { fs::remove_file(fixture.root().join(name)).unwrap(); }
    let current = fixture.base.join("updates/current");
    fs::create_dir_all(&current).unwrap();
    fs::write(current.join("unknown"), b"unrelated fixture").unwrap();
    assert!(Engine::prepare(&fixture.base, &fixture.new.key, &selection,
        Input { previous: None, ..fixture.input() }).is_err());
    assert_eq!(fs::read(current.join("unknown")).unwrap(), b"unrelated fixture");
    assert!(!fixture.active().exists());
}

#[test]
fn phase_c_terminal_receipt_requires_exact_terminal_inventory_and_keeps_lease() {
    for commit in [false, true] {
        let fixture = Fixture::new();
        let mut engine = fixture.prepare().unwrap();
        assert!(engine.with_terminal_receipt(|_, _| Ok(())).is_err());
        engine.apply(no_cut).unwrap();
        assert!(engine.with_terminal_receipt(|_, _| Ok(())).is_err());
        if commit { engine.commit(&engine.health_ack_fixture(), no_cut).unwrap(); }
        else { engine.recover(no_cut).unwrap(); }
        drop(engine);
        let mut resumed = fixture.resume().unwrap();
        resumed.with_terminal_receipt(|_, terminal| {
            assert_eq!(terminal.txid.len(), 32);
            assert_eq!(terminal.state, if commit { State::Committed } else { State::RolledBack });
            let old = terminal.previous.unwrap();
            assert_eq!(old.reference, fixture.old.receipt);
            assert_eq!(old.raw, fixture.old.raw);
            assert_eq!(old.sig, fixture.old.sig);
            assert_eq!(terminal.candidate.reference, fixture.new.receipt);
            assert_eq!(terminal.candidate.raw, fixture.new.raw);
            assert_eq!(terminal.candidate.sig, fixture.new.sig);
            assert!(crate::instance::lock_install(&fixture.root()).is_err());
            assert!(fs::rename(fixture.root().join("README.md"), fixture.root().join("substitute")).is_err());
            Ok(())
        }).unwrap();
        // Even equal bytes with a new file ID are not terminal evidence.
        let target = fixture.root().join("README.md");
        let displaced = fixture.root().join("displaced");
        let bytes = fs::read(&target).unwrap();
        fs::rename(&target, &displaced).unwrap();
        fs::write(&target, bytes).unwrap();
        assert!(resumed.with_terminal_receipt(|_, _| Ok(())).is_err());
    }
}

#[test]
fn phase_c_fresh_can_create_install_root_and_preserves_existing_base_data() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("rebirth");
    fs::create_dir(&base).unwrap();
    fs::write(base.join("unrelated.txt"), b"keep").unwrap();
    let new = package("v0.0.1", "abcdef123456-20261225000001", true, false);
    let selection = Selection { previous: Previous::EmptyPrevious, candidate: new.receipt.clone() };
    let input = Input { previous: None, new_raw: &new.raw, new_sig: &new.sig, zip: &new.zip };
    let mut engine = Engine::prepare(&base, &new.key, &selection, input).unwrap();
    engine.apply(no_cut).unwrap();
    for (name, bytes) in &new.files {
        assert_eq!(&fs::read(base.join("install").join(name)).unwrap(), bytes);
    }
    drop(engine);
    let mut engine = Engine::resume(&base, &new.key, &selection).unwrap();
    assert_eq!(engine.recover(no_cut).unwrap(), State::RolledBack);
    for name in new.files.keys() { assert!(!base.join("install").join(name).exists()); }
    assert_eq!(fs::read(base.join("unrelated.txt")).unwrap(), b"keep");
}
#[test]
fn phase_c_prepare_and_commit_refuse_tampered_receipt_without_publishing() {
    let fixture = Fixture::new();
    let current = fixture.base.join(CURRENT_RECEIPT);
    fs::write(current.join(SIGNATURE_NAME), [0u8; 64]).unwrap();
    assert!(fixture.prepare().is_err());
    assert!(!fixture.active().exists());
    fixture.assert_previous();
    fs::write(current.join(SIGNATURE_NAME), &fixture.old.sig).unwrap();

    let mut engine = fixture.prepare().unwrap();
    engine.apply(no_cut).unwrap();
    let stage = fixture.active().join(STAGED_RECEIPT).join(SIGNATURE_NAME);
    fs::write(&stage, [0u8; 64]).unwrap();
    let ack = engine.health_ack_fixture();
    assert!(engine.commit(&ack, no_cut).is_err());
    assert_eq!(engine.state(), State::AwaitHealth);
    assert_eq!(fs::read(current.join(SIGNATURE_NAME)).unwrap(), fixture.old.sig);
    assert_eq!(engine.recover(no_cut).unwrap(), State::RolledBack);
    fixture.assert_previous();
}

#[test]
fn phase_c_archive_requires_terminal_published_receipt_and_retains_all_evidence() {
    for fresh in [false,true] {
        for commit in [false,true] {
            let fixture = if fresh { Fixture::fresh() } else { Fixture::new() };
            let mut engine=fixture.prepare().unwrap();
            engine.apply(no_cut).unwrap();
            if commit { engine.commit(&engine.health_ack_fixture(),no_cut).unwrap(); }
            else { engine.recover(no_cut).unwrap(); }
            let txid=engine.plan.txid.clone();
            let token=engine.with_terminal_receipt(crate::updater::receipt::publish).unwrap();
            fs::write(fixture.active().join("health-fixture-log"), b"retained").unwrap();
            let archived=engine.archive_after_receipt(token).unwrap();
            assert_eq!(archived, fixture.base.join("updates/v1/archive").join(&txid));
            assert!(!fixture.active().exists());
            assert_eq!(fs::read(archived.join("health-fixture-log")).unwrap(), b"retained");
            assert_eq!(fs::read(archived.join("new.json")).unwrap(), fixture.new.raw);
            assert_eq!(fs::read(archived.join("new.sig")).unwrap(), fixture.new.sig);
            assert!(archived.join("journal.bin").is_file());
            let current=fixture.base.join(CURRENT_RECEIPT);
            if commit {
                fixture.assert_candidate();
                assert_eq!(fs::read(current.join(MANIFEST_NAME)).unwrap(), fixture.new.raw);
                assert_eq!(fs::read(current.join(SIGNATURE_NAME)).unwrap(), fixture.new.sig);
                if !fresh {
                    for (name,bytes) in &fixture.old.files {
                        assert_eq!(&fs::read(archived.join("backup").join(index_name(fixture.index(name)))).unwrap(), bytes);
                    }
                }
            } else {
                fixture.assert_previous();
                if fresh { assert!(!current.exists()); }
                else { assert_eq!(fs::read(current.join(MANIFEST_NAME)).unwrap(), fixture.old.raw); }
            }
            assert!(crate::instance::lock_install(&fixture.root()).is_ok());
        }
    }
}
#[test]
fn phase_c_archive_never_replaces_existing_archive_or_accepts_stale_publication() {
    let fixture=Fixture::new();
    let mut engine=fixture.prepare().unwrap();
    engine.apply(no_cut).unwrap();
    engine.commit(&engine.health_ack_fixture(),no_cut).unwrap();
    let token=engine.with_terminal_receipt(crate::updater::receipt::publish).unwrap();
    let txid=engine.plan.txid.clone();
    let collision=fixture.base.join("updates/v1/archive").join(&txid);
    fs::create_dir_all(&collision).unwrap();
    fs::write(collision.join("unrelated"),b"keep").unwrap();
    assert!(engine.archive_after_receipt(token).is_err());
    assert!(fixture.active().is_dir());
    assert_eq!(fs::read(collision.join("unrelated")).unwrap(),b"keep");
    // Remove only the explicitly-created synthetic conflicting fixture.
    fs::remove_file(collision.join("unrelated")).unwrap(); fs::remove_dir(&collision).unwrap();
    let mut resumed=fixture.resume().unwrap();
    let token=resumed.with_terminal_receipt(crate::updater::receipt::publish).unwrap();
    let current=fixture.base.join(CURRENT_RECEIPT).join(SIGNATURE_NAME);
    fs::write(&current,[0u8;64]).unwrap();
    assert!(resumed.archive_after_receipt(token).is_err());
    assert!(fixture.active().is_dir());
    fs::write(&current,&fixture.new.sig).unwrap();
    let mut resumed=fixture.resume().unwrap();
    let token=resumed.with_terminal_receipt(crate::updater::receipt::publish).unwrap();
    assert_eq!(resumed.archive_after_receipt(token).unwrap(),collision);
    assert!(!fixture.active().exists());
    fixture.assert_candidate();
}

#[test]
fn phase_c_prepare_crash_never_publishes_incomplete_active_and_retry_preserves_orphan() {
    for fresh in [false,true] {
        let baseline=if fresh{Fixture::fresh()}else{Fixture::new()};
        let mut points=Vec::new();
        let engine=Engine::prepare_with_hook(&baseline.base,&baseline.old.key,&baseline.selection,baseline.input(),
            |point|{points.push(point);Ok(())}).unwrap();
        drop(engine);
        assert_eq!(points.last(),Some(&PreparePoint::Published));
        assert!(points.contains(&PreparePoint::Prepared));
        for cut in 0..points.len() {
            let fixture=if fresh{Fixture::fresh()}else{Fixture::new()};
            let at=Cell::new(0);
            let result=Engine::prepare_with_hook(&fixture.base,&fixture.old.key,&fixture.selection,fixture.input(),|point|{
                let index=at.get();at.set(index+1);
                if index==cut { assert_eq!(point,points[cut]);bail!("Fixture preparation interruption"); }
                Ok(())
            });
            assert!(result.is_err(),"{cut}");
            fixture.assert_previous();
            if points[cut]==PreparePoint::Published {
                assert!(fixture.active().is_dir(),"Published PREPARED must be recoverable");
                let mut recovery=fixture.resume().unwrap();
                assert_eq!(recovery.state(),State::Prepared);
                assert_eq!(recovery.recover(no_cut).unwrap(),State::RolledBack);
            } else {
                assert!(!fixture.active().exists(),"Incomplete prepare published active at {:?}",points[cut]);
                let preparing=fixture.base.join("updates/v1/preparing");
                let orphan=fs::read_dir(&preparing).unwrap().next().unwrap().unwrap().path();
                assert!(orphan.is_dir());
                let retry=fixture.prepare().unwrap();
                assert_eq!(retry.state(),State::Prepared);
                assert!(fixture.active().is_dir());
                assert!(orphan.is_dir(),"Retry removed retained preparation evidence");
            }
            fixture.assert_previous();
        }
        println!("Tested {} {:?} preparation cut points",points.len(),if fresh{"fresh"}else{"existing"});
    }
}

#[test]
fn phase_c_fresh_structural_retry_and_occupied_extra_after_preflight_refused(){
    let fresh=Fixture::fresh();
    fs::create_dir_all(fresh.root().join("licenses")).unwrap();
    fs::create_dir_all(fresh.root().join("shader-replace/nvidia-od")).unwrap();
    let mut engine=fresh.prepare().unwrap();
    // Unknown file appeared AFTER the initial bridge/prepare preflight.
    fs::write(fresh.root().join("unowned.bin"),b"keep").unwrap();
    assert!(engine.apply(no_cut).is_err());
    assert_eq!(engine.state(),State::Prepared);
    assert_eq!(fs::read(fresh.root().join("unowned.bin")).unwrap(),b"keep");
    fs::remove_file(fresh.root().join("unowned.bin")).unwrap();
    fs::create_dir(fresh.root().join("unowned-dir")).unwrap();
    assert!(engine.apply(no_cut).is_err());
    assert_eq!(engine.state(),State::Prepared);
    fs::remove_dir(fresh.root().join("unowned-dir")).unwrap();
    engine.apply(no_cut).unwrap();
    assert_eq!(engine.recover(no_cut).unwrap(),State::RolledBack);
    let token=engine.with_terminal_receipt(crate::updater::receipt::publish).unwrap();
    engine.archive_after_receipt(token).unwrap();
    // Exact empty release skeleton is deliberately retained; retry works
    // without deleting directories, adopting extras or moving user files.
    assert!(fresh.root().join("shader-replace/nvidia-od").is_dir());
    let retry=fresh.prepare().unwrap();
    assert_eq!(retry.state(),State::Prepared);
}

#[test]
fn phase_c_no_go_terminal_replay_does_not_revoke_untouched_approval(){
    let fixture=Fixture::new();
    let approval=crate::rebirth_native_mod_policy::Approval {
        build_id:"abcdef123456-20261225000000".into(),inventory_digest:"a".repeat(64),
    };
    crate::rebirth_native_mod_policy::write_approval(&fixture.base,Some(&approval)).unwrap();
    let mut engine=fixture.prepare().unwrap();
    assert_eq!(engine.recover_for_bootstrap().unwrap(),State::RolledBack);
    drop(engine);
    // Interrupt AFTER rollback terminal marker but before receipt publication.
    let mut replay=fixture.resume().unwrap();
    assert_eq!(replay.recover_for_bootstrap().unwrap(),State::RolledBack);
    assert_eq!(crate::rebirth_native_mod_policy::read_approval(&fixture.base).unwrap(),Some(approval));
    fixture.assert_previous();
}
