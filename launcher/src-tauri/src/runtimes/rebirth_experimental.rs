//! Local imports/downloads preserve verified experimental source bytes.
//! An explicit separate operation installs exact catalog members at the
//! original runtime destinations; staging itself never grants activation.
use super::*;
use std::{collections::BTreeSet, path::Component};

#[path = "rebirth_experimental_download.rs"]
mod download;
pub(crate) use download::download;
#[path = "rebirth_experimental_install.rs"]
mod install;
pub(crate) use install::{install, verify_shared_signed_member};
pub(super) use install::inspection_members;

const IDS: &[&str] = EXPERIMENTAL_IDS;
const ROOT_NAME: &str = "experimental-runtimes";
const TOTAL_LIMIT: u64 = 512 * 1024 * 1024;

pub(crate) fn allowed_id(id: &str) -> bool { IDS.contains(&id) }

fn package(id: &str) -> Result<&'static Package> {
    ensure!(allowed_id(id), "Unknown experimental component");
    PACKAGES.iter().find(|p| p.id == id).context("Experimental component unavailable")
}

fn specs(package: &Package) -> Vec<DownloadSpec> {
    package.members.iter().map(|m| {
        let exact = match package.id {
            "dlss-latewarp" => Some(931_952),
            "dlss-nr" => Some(266_424_944),
            "dlss-nr-compat" => Some(276_162_560),
            "mfg" => Some(15_880_704),
            _ => None,
        };
        DownloadSpec { member: *m, url: "", max_bytes: exact.unwrap_or(m.size_limit()), exact_bytes: exact }
    }).collect()
}

fn relative_member(name: &str) -> Result<&Path> {
    let path = Path::new(name);
    ensure!(!name.is_empty() && !name.contains('\\') && path.components().all(|p|
        matches!(p, Component::Normal(n) if !n.to_string_lossy().contains(':') && !n.to_string_lossy().ends_with(['.', ' ']))),
        "Invalid experimental component member");
    Ok(path)
}

fn open_read(path: &Path) -> Result<File> {
    let file = File::options().read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    plain_file_metadata(&file)?;
    ensure!(same_file::Handle::from_file(file.try_clone()?)? == same_file::Handle::from_path(path)?,
        "Experimental component file changed");
    Ok(file)
}

fn check_file(file: &mut File, spec: &DownloadSpec) -> Result<u64> {
    let bytes = plain_file_metadata(file)?.len();
    ensure!(valid_size(spec, bytes), "Unexpected size for {}", spec.member.name);
    file.seek(SeekFrom::Start(0))?;
    verify(&hash(&mut *file, spec.max_bytes)?, spec.member.sha256, spec.member.name)?;
    file.seek(SeekFrom::Start(0))?;
    Ok(bytes)
}

// The only directory creators are below an already-pinned base and exact
// catalog paths. An existing link, device or non-directory is never accepted.
fn ensure_child(parent: &PinnedInstall, name: &std::ffi::OsStr) -> Result<PinnedInstall> {
    parent.recheck()?;
    let path = parent.root().join(name);
    ensure!(path.parent() == Some(parent.root()), "Unexpected experimental storage path");
    match fs::create_dir(&path) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    PinnedInstall::pin(&path)
}

fn expected_tree(files: &[DownloadSpec]) -> Result<BTreeSet<PathBuf>> {
    let mut allowed = BTreeSet::new();
    for spec in files {
        let name = relative_member(spec.member.name)?;
        ensure!(allowed.insert(name.to_owned()), "Duplicate experimental member");
        for parent in name.ancestors().skip(1).filter(|p| !p.as_os_str().is_empty()) {
            allowed.insert(parent.to_owned());
        }
    }
    Ok(allowed)
}

fn exact_tree(dir: &Path, files: &[DownloadSpec], complete: bool) -> Result<()> {
    exact_tree_with_generated(dir,files,complete,false)
}

// Only the canonical INT8 install may contain its own generated config and
// logs. The inert download/import stage remains an exact immutable tree.
fn exact_tree_with_generated(dir: &Path, files: &[DownloadSpec], complete: bool, int8:bool) -> Result<()> {
    let expected = expected_tree(files)?;
    let leaves: BTreeSet<_> = files.iter().map(|spec|PathBuf::from(spec.member.name)).collect();
    let mut seen = BTreeSet::new();
    let mut pending = vec![dir.to_owned()];
    while let Some(parent) = pending.pop() {
        let pin = PinnedInstall::pin(&parent)?;
        for entry in fs::read_dir(&parent)? {
            let path = entry?.path();
            let rel = path.strip_prefix(dir)?.to_owned();
            let meta = fs::symlink_metadata(&path)?;
            ensure!(meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0, "Linked experimental storage entry");
            if int8 && rel == Path::new("dlssg_sm86.ini") {
                ensure!(meta.is_file(),"Invalid INT8 generated config"); let _held=open_read(&path)?; continue;
            }
            if int8 && rel == Path::new("dlssg_sm86/logs") {
                ensure!(meta.is_dir(),"Invalid INT8 generated logs directory");
                let logs=PinnedInstall::pin(&path)?;
                for entry in fs::read_dir(&path)? {
                    let p=entry?.path();
                    let m=fs::symlink_metadata(&p)?;
                    ensure!(m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,"Invalid INT8 generated log");
                    let _held=open_read(&p)?;
                }
                logs.recheck()?; continue;
            }
            ensure!(expected.contains(&rel) && seen.insert(rel.clone()), "Unexpected experimental storage entry");
            if leaves.contains(&rel) {
                ensure!(meta.is_file(), "Expected an experimental component file");
            } else {
                ensure!(meta.is_dir(), "Expected an experimental component folder");
                pending.push(path);
            }
        }
        pin.recheck()?;
    }
    ensure!(!complete || seen == expected, "Experimental component is incomplete");
    Ok(())
}

fn staged_dir(base: &Path, id: &str) -> PathBuf { base.join(ROOT_NAME).join(id) }

fn state_at(base: &Path, id: &str, files: &[DownloadSpec]) -> &'static str {
    if PinnedInstall::pin(base).is_err() { return "incomplete"; }
    let storage = base.join(ROOT_NAME);
    match fs::symlink_metadata(&storage) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return "notImported",
        Err(_) => return "incomplete",
        Ok(_) => (),
    }
    let Ok(storage_guard) = PinnedInstall::pin(&storage) else { return "incomplete"; };
    let dir = staged_dir(base, id);
    match fs::symlink_metadata(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return "notImported",
        Err(_) => return "incomplete",
        Ok(_) => (),
    }
    let Ok(dir_guard) = PinnedInstall::pin(&dir) else { return "incomplete"; };
    let result = (|| -> Result<()> {
        exact_tree(&dir, files, true)?;
        let mut pins = Vec::with_capacity(files.len());
        for spec in files {
            let path = dir.join(relative_member(spec.member.name)?);
            let parent = PinnedInstall::pin(path.parent().context("Missing member directory")?)?;
            let mut file = open_read(&path)?;
            check_file(&mut file, spec)?;
            parent.recheck()?;
            pins.push((parent,file));
        }
        exact_tree(&dir, files, true)?;
        for (parent,_) in &pins { parent.recheck()?; }
        storage_guard.recheck()?;
        dir_guard.recheck()?;
        Ok(())
    })();
    if result.is_ok() { "matched" } else { "incomplete" }
}

pub(crate) fn list(base: &Path) -> Result<Vec<ExperimentalStatus>> {
    IDS.iter().map(|id| {
        let files = specs(package(id)?);
        Ok(ExperimentalStatus {
            id, state: state_at(base, id, &files),
            files: files.iter().map(|s| s.member.name).collect(),
        })
    }).collect()
}

struct SourceFile<'a> {
    spec: &'a DownloadSpec,
    parent: PinnedInstall,
    file: File,
}

fn import_at(base: &Path, id: &str, source: &Path, files: &[DownloadSpec]) -> Result<()> {
    ensure!(allowed_id(id) && !files.is_empty(), "Unknown experimental component");
    expected_tree(files)?;
    ensure!(crate::platform::fixed_drive(source) && source.is_absolute(), "Choose a folder on a fixed local drive");
    let source_guard = PinnedInstall::pin(source)?;
    let base_guard = PinnedInstall::pin(base)?;
    // Import may read a user-chosen copy, never our own active state or runtime
    // folders. Canonical, case-insensitive comparison covers drive case aliases.
    let base_resolved = base.canonicalize()?.to_string_lossy().to_ascii_lowercase();
    let source_resolved = source.canonicalize()?.to_string_lossy().to_ascii_lowercase();
    ensure!(source_resolved != base_resolved && !source_resolved.starts_with(&(base_resolved + "\\")),
        "Choose a separate source folder, not Rebirth's own data");
    let mut total = 0u64;
    let mut sources = Vec::new();
    // Prove every source and pin the exact bytes BEFORE writing any destination.
    for spec in files {
        let mut path = source.join(relative_member(spec.member.name)?);
        if id == "dlss-int8" && spec.member.name == "dlssg_sm86.dll"
            && !path.try_exists()? {
            // The original vendor-community archive calls this specific member
            // version.dll; its exact hash is still mandatory.
            path = source.join("version.dll");
        }
        let parent = PinnedInstall::pin(path.parent().context("Missing source member parent")?)?;
        let mut file = open_read(&path).with_context(|| format!("Missing or inaccessible {}", spec.member.name))?;
        total = total.checked_add(check_file(&mut file, spec)?).context("Experimental package size overflow")?;
        ensure!(total <= TOTAL_LIMIT, "Experimental package exceeds the size limit");
        sources.push(SourceFile { spec, parent, file });
    }
    source_guard.recheck()?;
    publish_guarded(&base_guard, id, files, |spec, dir| {
        let source = sources.iter_mut().find(|source| source.spec.member.name == spec.member.name)
            .context("Missing validated source member")?;
        let mut stage = new_stage(dir)?;
        let expected_size = source.file.metadata()?.len();
        source.parent.recheck()?;
        source.file.seek(SeekFrom::Start(0))?;
        let copied = std::io::copy(&mut (&mut source.file).take(spec.max_bytes+1), &mut stage.file)?;
        ensure!(copied == expected_size && copied <= spec.max_bytes, "Source file changed while importing");
        Ok(stage)
    })
}

// The only publication path for local imports and explicit pinned downloads.
// Every needed member is staged and verified before any final path is added.
// Existing verified files are pinned; conflicting files are never replaced.
fn publish_guarded(base_guard: &PinnedInstall, id: &str, files: &[DownloadSpec],
    mut stage_member: impl FnMut(&DownloadSpec, &Path) -> Result<HeldFile>) -> Result<()> {
    ensure!(allowed_id(id) && !files.is_empty(), "Unknown experimental component");
    expected_tree(files)?;
    let base = base_guard.root();
    let storage = ensure_child(base_guard, ROOT_NAME.as_ref())?;
    let target = ensure_child(&storage, id.as_ref())?;
    exact_tree(target.root(), files, false).with_context(|| format!("Experimental storage contains an unexpected entry. Move or rename {} before retrying; Rebirth did not delete it.", target.root().display()))?;
    let mut staged = Vec::new();
    let mut existing = Vec::new();
    for spec in files {
        let name = relative_member(spec.member.name)?;
        let mut parent_guard = PinnedInstall::pin(target.root())?;
        if let Some(rel_parent) = name.parent() {
            for part in rel_parent.components() {
                let Component::Normal(component) = part else { bail!("Invalid experimental member path"); };
                parent_guard = ensure_child(&parent_guard, component)?;
            }
        }
        let leaf = name.file_name().context("Missing member filename")?.to_str().context("Invalid member filename")?;
        if let Some(mut current) = HeldFile::existing(parent_guard.root(), leaf)? {
            check_file(&mut current.file, spec)
                .context("Existing experimental file differs; nothing was overwritten")?;
            existing.push((parent_guard, current));
            continue;
        }
        let mut stage = stage_member(spec, parent_guard.root())?;
        verify_staged(parent_guard.root(), spec, &mut stage)?;
        staged.push((parent_guard, leaf.to_owned(), stage));
    }
    // Never replace an existing path. On interruption, verified imported
    // members may remain and the uncompleted component is reported incomplete;
    // the next explicit import can fill missing members without overwrites. An
    // abandoned staging file is preserved; the error explains how to recover.
    for (parent, leaf, mut stage) in staged {
        base_guard.recheck()?;
        storage.recheck()?;
        target.recheck()?;
        parent.recheck()?;
        stage.move_to(parent.root(), &parent.root().join(leaf))?;
        stage.keep();
    }
    for (parent, current) in &existing {
        parent.recheck()?;
        current.recheck(parent.root())?;
    }
    drop(existing);
    ensure!(state_at(base, id, files) == "matched", "Experimental import is incomplete; no existing file was overwritten");
    Ok(())
}

pub(crate) fn import(base: &Path, id: &str, source: &Path) -> Result<Vec<ExperimentalStatus>> {
    ensure!(base == crate::rebirth::root()?, "Only Rebirth's experimental storage is allowed");
    import_at(base, id, source, &specs(package(id)?))?;
    list(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_member(name: &'static str, bytes: &[u8]) -> DownloadSpec {
        let pin: &'static str = Box::leak(format!("{:x}", Sha256::digest(bytes)).into_boxed_str());
        DownloadSpec { member: Member::new(name, "", pin), url: "", max_bytes: 128, exact_bytes: Some(bytes.len() as u64) }
    }

    #[test]
    fn exact_local_import_is_inert_and_idempotent_with_nested_members() {
        let sandbox = tempfile::tempdir().unwrap();
        let base = sandbox.path().join("rebirth");
        let source = sandbox.path().join("source");
        fs::create_dir(&base).unwrap();
        fs::create_dir_all(source.join("nested")).unwrap();
        fs::write(source.join("first.dll"), b"synthetic first").unwrap();
        fs::write(source.join("nested/second.dll"), b"synthetic second").unwrap();
        fs::write(source.join("unrelated.txt"), b"never import").unwrap();
        let files = [fixture_member("first.dll", b"synthetic first"), fixture_member("nested/second.dll", b"synthetic second")];
        assert_eq!(state_at(&base, "mfg", &files), "notImported");
        import_at(&base,"mfg",&source,&files).unwrap();
        let dir=staged_dir(&base,"mfg");
        assert_eq!(state_at(&base,"mfg",&files),"matched");
        import_at(&base,"mfg",&source,&files).unwrap();
        assert_eq!(fs::read(dir.join("nested/second.dll")).unwrap(),b"synthetic second");
        assert_eq!(fs::read(source.join("first.dll")).unwrap(),b"synthetic first");
        assert!(!dir.join("unrelated.txt").exists());
        assert!(!base.join("install").exists());
    }

    #[test]
    fn mismatched_source_fails_before_storage_is_created_and_existing_conflicts_survive() {
        let sandbox = tempfile::tempdir().unwrap();
        let base = sandbox.path().join("rebirth");
        let source = sandbox.path().join("source");
        fs::create_dir(&base).unwrap();
        fs::create_dir(&source).unwrap();
        let files=[fixture_member("test.dll",b"good")];
        fs::write(source.join("test.dll"),b"evil").unwrap();
        assert!(import_at(&base,"mfg",&source,&files).is_err());
        assert!(!base.join(ROOT_NAME).exists());
        fs::write(source.join("test.dll"),b"good").unwrap();
        let target=staged_dir(&base,"mfg");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("test.dll"),b"keep").unwrap();
        assert!(import_at(&base,"mfg",&source,&files).is_err());
        assert_eq!(fs::read(target.join("test.dll")).unwrap(),b"keep");
        assert_eq!(state_at(&base,"mfg",&files),"incomplete");
    }

    #[test]
    fn interrupted_stage_is_preserved_and_reports_safe_manual_recovery() {
        let sandbox = tempfile::tempdir().unwrap();
        let base = sandbox.path().join("rebirth");
        let source = sandbox.path().join("source");
        fs::create_dir(&base).unwrap();
        fs::create_dir(&source).unwrap();
        fs::write(source.join("test.dll"), b"good").unwrap();
        let files=[fixture_member("test.dll", b"good")];
        let target=staged_dir(&base,"mfg");
        fs::create_dir_all(&target).unwrap();
        let interrupted=target.join(".rebirth-dlss-stage-interrupted");
        fs::write(&interrupted,b"partial").unwrap();
        assert_eq!(state_at(&base,"mfg",&files),"incomplete");
        let error=import_at(&base,"mfg",&source,&files).unwrap_err();
        assert!(format!("{error:#}").contains("Move or rename"));
        assert_eq!(fs::read(&interrupted).unwrap(),b"partial");
        assert!(!target.join("test.dll").exists());
    }

    #[test]
    fn unapproved_paths_and_linked_members_are_rejected() {
        assert!(!allowed_id("agility"));
        assert!(relative_member("../outside").is_err());
        assert!(relative_member("C:/outside").is_err());
        let sandbox=tempfile::tempdir().unwrap();
        let base=sandbox.path().join("base");
        let source=sandbox.path().join("source");
        fs::create_dir(&base).unwrap();
        fs::create_dir(&source).unwrap();
        let outside=sandbox.path().join("keep");
        fs::write(&outside,b"good").unwrap();
        fs::hard_link(&outside, source.join("test.dll")).unwrap();
        let files=[fixture_member("test.dll",b"good")];
        assert!(import_at(&base,"mfg",&source,&files).is_err());
        assert!(!base.join(ROOT_NAME).exists());
        assert_eq!(fs::read(&outside).unwrap(),b"good");
    }
}
