//! Explicit local VIrage package verification. No benchmark execution here.


use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, BTreeSet}, fs::{self, File}, io::{Cursor, Read, Write}, path::{Path, PathBuf}};

pub(super) const VERSION: &str = "1.0.0";
pub(super) const PACKAGE: &str = "virage-v1.0.0-win-x64";
const COMMIT: &str = "ac46df24c9c05956eea35b88cc5623790ebd05a9";
const ZIP_SIZE: u64 = 9_985_690;
const ZIP_SHA: &str = "c1528d92e49456b59666bdcc07e840b0df37a76dd3feefb3b68e2f5c16348767";
const MANIFEST_SHA: &str = "400ff90ee846305cee01ca1dc3ad0c041ba74ffcfcff2a2eb17155eeb152f16e";
const FILES: usize = 78;
const EXPANDED: u64 = 23_349_426;
const MAX_FILE: u64 = 16 * 1024 * 1024;
const MAX_MANIFEST: u64 = 128 * 1024;
const TRACK_PATHS: &[&str] = &[
    "tracks/virage-reference.toml", "tracks/atlantic.toml", "tracks/atlantic-day-night.toml",
    "tracks/zones/abismo-key-road.toml", "tracks/zones/vice-city-downtown-1.toml",
    "tracks/zones/atlantic-coast.toml", "tracks/zones/port-gellhorn-road.toml",
    "tracks/zones/jason-house.toml", "tracks/zones/fast-drive.toml", "tracks/zones/emerald-spring.toml",
];

// The only production authority is the exact reviewed local ZIP. Fixture
// constructors are private and exist only in tests; no remote URL or caller
// supplied checksum can establish a different package.
struct Spec {
    zip_len: u64,
    zip_sha: String,
    manifest_sha: String,
    file_count: usize,
    expanded: u64,
}

fn reviewed() -> Spec {
    Spec { zip_len: ZIP_SIZE, zip_sha: ZIP_SHA.into(), manifest_sha: MANIFEST_SHA.into(), file_count: FILES, expanded: EXPANDED }
}

fn digest(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }

fn safe_relative(name: &str) -> bool {
    !name.is_empty() && name.len() <= 256 && name.split('/').all(|part| {
        let stem = part.split('.').next().unwrap_or_default().to_ascii_lowercase();
        !part.is_empty() && !part.starts_with('.') && !part.ends_with('.')
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            && !matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
            && !["com", "lpt"].iter().any(|p| stem.strip_prefix(*p).is_some_and(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_digit()))
    })
}

fn is_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    version: String,
    commit: String,
    modified: bool,
    tracks: BTreeMap<String, String>,
    files: BTreeMap<String, String>,
}

fn parse_manifest(raw: &[u8], spec: &Spec) -> Result<Manifest> {
    ensure!((1..=MAX_MANIFEST).contains(&(raw.len() as u64)) && digest(raw) == spec.manifest_sha,
        "VIrage manifest differs from the reviewed local ZIP");
    let m: Manifest = serde_json::from_slice(raw).context("Invalid VIrage manifest")?;
    ensure!(m.schema == 1 && m.version == VERSION && m.commit == COMMIT && !m.modified, "Unexpected VIrage package identity");
    ensure!(m.files.len() + 1 == spec.file_count && m.files.keys().all(|name| name != "manifest.json" && safe_relative(name))
        && m.files.values().all(|hash| is_hash(hash)), "Invalid VIrage manifest inventory");
    let mut names = BTreeSet::new();
    for name in m.files.keys() {
        ensure!(names.insert(name.to_ascii_lowercase()), "Ambiguous VIrage manifest path");
    }
    for name in ["virage.exe", "tools/virage.dll", "tools/VIrage-App.exe", "sdk/virage.h"].into_iter().chain(TRACK_PATHS.iter().copied()) {
        ensure!(m.files.contains_key(name), "Required VIrage member missing: {name}");
    }
    ensure!(m.tracks.keys().map(String::as_str).eq(["atlantic", "atlantic-day-night", "virage-reference"])
        && m.tracks.values().all(|hash| is_hash(hash)), "Unexpected VIrage track manifest");
    Ok(m)
}

fn member_names(m: &Manifest) -> BTreeSet<String> {
    m.files.keys().cloned().chain(["manifest.json".to_owned()]).collect()
}

fn parent_names(names: &BTreeSet<String>) -> BTreeSet<String> {
    let mut dirs = BTreeSet::new();
    for name in names {
        for (index, _) in name.match_indices('/') { dirs.insert(name[..index].to_owned()); }
    }
    dirs
}

struct VerifiedArchive { files: BTreeMap<String, Vec<u8>> }

fn verify_archive(bytes: &[u8], spec: &Spec) -> Result<VerifiedArchive> {
    ensure!(bytes.len() as u64 == spec.zip_len && digest(bytes) == spec.zip_sha,
        "Choose the exact reviewed VIrage 1.0.0 Windows x64 ZIP (SHA-256 mismatch)");
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).context("Invalid VIrage ZIP")?;
    ensure!(zip.len() <= spec.file_count + 32, "Too many VIrage archive entries");
    let prefix = format!("{PACKAGE}/");
    let mut files = BTreeMap::new();
    let mut dirs = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name().to_owned();
        ensure!(entry.name_raw() == name.as_bytes() && name.is_ascii() && !entry.encrypted() && !entry.is_symlink()
            && seen.insert(name.to_ascii_lowercase()), "Ambiguous, linked or encrypted VIrage archive entry");
        let relative = name.strip_prefix(&prefix).context("VIrage ZIP member outside expected package")?;
        if entry.is_dir() {
            let relative = relative.strip_suffix('/').unwrap_or(relative);
            ensure!(entry.size() == 0 && (relative.is_empty() || safe_relative(relative))
                && entry.unix_mode().is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o040000)),
                "Invalid VIrage archive directory");
            if !relative.is_empty() { dirs.insert(relative.to_owned()); }
            continue;
        }
        ensure!(safe_relative(relative) && (1..=MAX_FILE).contains(&entry.size())
            && entry.unix_mode().is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000)),
            "Invalid VIrage archive member");
        total = total.checked_add(entry.size()).context("VIrage ZIP expansion overflow")?;
        ensure!(total <= spec.expanded && files.len() < spec.file_count, "Unexpected VIrage ZIP expansion");
        let size = entry.size();
        let mut data = Vec::new();
        (&mut entry).take(size + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 == size && files.insert(relative.to_owned(), data).is_none(), "VIrage member size or duplicate mismatch");
    }
    ensure!(total == spec.expanded && files.len() == spec.file_count, "Incomplete VIrage ZIP inventory");
    let manifest = parse_manifest(files.get("manifest.json").context("Missing VIrage manifest")?, spec)?;
    let expected = member_names(&manifest);
    ensure!(files.keys().eq(expected.iter()) && dirs.is_subset(&parent_names(&expected)), "Unexpected VIrage ZIP inventory");
    for (name, hash) in &manifest.files {
        ensure!(digest(&files[name]) == *hash, "VIrage archive member SHA-256 mismatch: {name}");
    }
    Ok(VerifiedArchive { files })
}

#[cfg(windows)]
mod local {
    use super::*;
    use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt};
    use crate::rebirth_native_mod_policy::windows_files::{pin_chain, pin_file};

    fn absent(path: &Path) -> Result<bool> {
        match fs::symlink_metadata(path) {
            Ok(_) => Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(e) => Err(e.into()),
        }
    }

    fn read_bounded(file: &mut File, limit: u64) -> Result<Vec<u8>> {
        let size = file.metadata()?.len();
        ensure!((1..=limit).contains(&size), "Invalid local VIrage member length");
        let mut bytes = Vec::new();
        file.take(limit + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == size, "Local VIrage member changed");
        Ok(bytes)
    }

    pub(super) struct HeldPackage {
        _pins: Vec<File>,
    }

    // Only descend into named manifest directories. Files are pinned from
    // their original path and every byte is authenticated before use.
    pub(super) fn verify_installed(root: &Path, spec: &Spec) -> Result<HeldPackage> {
        let mut pins = pin_chain(root)?;
        let mut manifest_file = pin_file(&root.join("manifest.json"))?;
        let raw = read_bounded(&mut manifest_file, MAX_MANIFEST)?;
        let manifest = parse_manifest(&raw, spec)?;
        pins.push(manifest_file);
        let expected = member_names(&manifest);
        let expected_dirs = parent_names(&expected);
        let mut observed = BTreeSet::new();
        let mut observed_dirs = BTreeSet::new();
        let mut queue = vec![(String::new(), root.to_owned())];
        while let Some((prefix, dir)) = queue.pop() {
            for (index, item) in fs::read_dir(&dir)?.enumerate() {
                ensure!(index < spec.file_count + 32, "Too many installed VIrage entries");
                let item = item?;
                let name = item.file_name().into_string().map_err(|_| anyhow::anyhow!("Invalid VIrage filename"))?;
                let relative = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
                if expected_dirs.contains(&relative) {
                    ensure!(observed_dirs.insert(relative.clone()), "Duplicate VIrage directory");
                    pins.extend(pin_chain(&item.path())?);
                    queue.push((relative, item.path()));
                } else {
                    ensure!(expected.contains(&relative) && observed.insert(relative), "Unexpected installed VIrage path");
                    ensure!(item.file_type()?.is_file(), "Expected a plain VIrage file");
                }
            }
        }
        ensure!(observed == expected && observed_dirs == expected_dirs, "Incomplete installed VIrage tree");
        let mut total = raw.len() as u64;
        for (name, expected) in manifest.files {
            let path = root.join(&name);
            let mut file = pin_file(&path)?;
            let bytes = read_bounded(&mut file, MAX_FILE)?;
            total = total.checked_add(bytes.len() as u64).context("VIrage installed size overflow")?;
            ensure!(total <= spec.expanded && digest(&bytes) == expected, "Installed VIrage member differs: {name}");
            pins.push(file);
        }
        ensure!(total == spec.expanded, "Installed VIrage size differs from reviewed ZIP");
        Ok(HeldPackage { _pins: pins })
    }

    fn create_dir_checked(path: &Path) -> Result<Vec<File>> {
        let parent = path.parent().context("Missing VIrage directory parent")?;
        let _parents = pin_chain(parent)?;
        match fs::create_dir(path) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
        pin_chain(path)
    }

    fn rename_new(from: &Path, to: &Path) -> Result<()> {
        #[link(name = "kernel32")]
        unsafe extern "system" { fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32; }
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        let (from, to) = (wide(from), wide(to));
        // SAFETY: both paths are nul-terminated, under the pinned local
        // tools parent. No flags: never replace or copy cross-volume.
        ensure!(unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } != 0,
            "VIrage publication refused: {}", std::io::Error::last_os_error());
        Ok(())
    }

    pub(super) fn import_at(base: &Path, source: &Path, spec: &Spec) -> Result<()> {
        let _base = pin_chain(base)?;
        let _source_parents = pin_chain(source.parent().context("Choose a local VIrage ZIP")?)?;
        let mut source_file = pin_file(source)?;
        let bytes = read_bounded(&mut source_file, spec.zip_len)?;
        let archive = verify_archive(&bytes, spec)?;
        // Before any creation, the complete ZIP, exact manifest and every
        // member were verified. Only the known tools path can be published.
        let tools = base.join("benchmark-tools");
        let _tools = create_dir_checked(&tools)?;
        let installed = tools.join(PACKAGE);
        if !absent(&installed)? {
            verify_installed(&installed, spec).context("Existing VIrage package is incomplete or differs; nothing was replaced")?;
            return Ok(());
        }
        // Keep failure evidence; never clean a user's pre-existing folder or
        // recursively erase a destination on partial import.
        let stage = tempfile::Builder::new().prefix(".virage-stage-").tempdir_in(&tools)?.keep();
        let stage_pins = pin_chain(&stage)?;
        for (name, bytes) in &archive.files {
            let path = stage.join(name);
            let parent = path.parent().context("Missing VIrage staged parent")?;
            let relative = parent.strip_prefix(&stage)?;
            let mut current = stage.clone();
            let mut parents = Vec::new();
            for part in relative.components() {
                let std::path::Component::Normal(part) = part else { anyhow::bail!("Invalid VIrage stage path") };
                current.push(part);
                parents.extend(create_dir_checked(&current)?);
            }
            let mut file = File::options().write(true).create_new(true).share_mode(0).open(&path)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            drop(parents);
        }
        // Windows will not rename a directory while we own open child
        // handles. Verify the unique staged directory, close only its pins,
        // publish no-replace and independently verify the final tree.
        drop(verify_installed(&stage, spec)?);
        drop(stage_pins);
        ensure!(absent(&installed)?, "VIrage package appeared during import; verified stage retained");
        rename_new(&stage, &installed)?;
        drop(verify_installed(&installed, spec).context("VIrage post-publication verification failed; package not usable")?);
        Ok(())
    }

    pub(super) fn import(base: &Path, source: &Path) -> Result<()> {
        ensure!(base == crate::rebirth::root()? && base == crate::process::public_launch::actual_base()?,
            "VIrage import requires the current user's fixed Rebirth root");
        let _base = pin_chain(base)?;
        let active = base.join("updates/v1/active");
        crate::rebirth::check(&active)?;
        ensure!(absent(&active)?, "Resolve the pending update before VIrage import");
        import_at(base, source, &reviewed())
    }

    pub(super) fn is_installed(base: &Path) -> bool {
        verify_installed(&base.join("benchmark-tools").join(PACKAGE), &reviewed()).is_ok()
    }
}

#[cfg(all(test, windows))]
use local::{import_at, verify_installed};

/// Install the single reviewed local package after the caller takes the
/// operation and installation lease. This never starts VIrage or any DLL.
pub(super) fn import(base: &Path, source: &Path) -> Result<()> {
    #[cfg(windows)]
    { local::import(base, source) }
    #[cfg(not(windows))]
    { let _ = (base, source); anyhow::bail!("VIrage requires Windows") }
}

pub(super) fn is_installed(base: &Path) -> bool {
    #[cfg(windows)]
    { local::is_installed(base) }
    #[cfg(not(windows))]
    { let _ = base; false }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(extra: Option<&str>) -> (Vec<u8>, Spec) {
        let mut files = BTreeMap::from([
            ("virage.exe".to_owned(), b"synthetic executable (not runnable)".to_vec()),
            ("tools/virage.dll".to_owned(), b"synthetic benchmark dll".to_vec()),
            ("tools/VIrage-App.exe".to_owned(), b"synthetic monitor".to_vec()),
            ("sdk/virage.h".to_owned(), b"synthetic header".to_vec()),
        ]);
        for name in TRACK_PATHS { files.insert((*name).to_owned(), b"synthetic track".to_vec()); }
        let manifest_files: BTreeMap<_,_> = files.iter().map(|(name, bytes)| (name.clone(), digest(bytes))).collect();
        let track_hashes = BTreeMap::from([
            ("atlantic", "a".repeat(64)), ("atlantic-day-night", "b".repeat(64)), ("virage-reference", "c".repeat(64)),
        ]);
        let manifest = serde_json::to_vec(&serde_json::json!({
            "schema": 1, "version": VERSION, "commit": COMMIT, "modified": false,
            "tracks": track_hashes, "files": manifest_files,
        })).unwrap();
        let manifest_sha = digest(&manifest);
        files.insert("manifest.json".to_owned(), manifest);
        let count = files.len();
        let expanded = files.values().map(|bytes| bytes.len() as u64).sum();
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, bytes) in &files {
            writer.start_file(format!("{PACKAGE}/{name}"), zip::write::SimpleFileOptions::default()).unwrap();
            writer.write_all(bytes).unwrap();
        }
        if let Some(name) = extra {
            writer.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            writer.write_all(b"unlisted").unwrap();
        }
        let bytes = writer.finish().unwrap().into_inner();
        let spec = Spec { zip_len: bytes.len() as u64, zip_sha: digest(&bytes), manifest_sha, file_count: count, expanded };
        (bytes, spec)
    }

    #[test]
    fn benchmark_zip_must_match_exact_reviewed_bytes_manifest_and_inventory() {
        let (bytes, spec) = fixture(None);
        let package = verify_archive(&bytes, &spec).unwrap();
        assert_eq!(package.files.len(), spec.file_count);
        let mut wrong = bytes.clone();
        wrong[30] ^= 1;
        assert!(verify_archive(&wrong, &spec).is_err());
        for name in [format!("{PACKAGE}/unknown.dll"), "outside.exe".into(), format!("{PACKAGE}/VIRAGE.EXE")] {
            let (bytes, spec) = fixture(Some(&name));
            assert!(verify_archive(&bytes, &spec).is_err(), "{name}");
        }
        // A ZIP writer may itself reject unsafe or duplicate names. Alter a
        // same-length synthetic member name in the local+central headers to
        // exercise the verifier rather than testing writer validation.
        for (old, new) in [
            (format!("{PACKAGE}/aa/escape"), format!("{PACKAGE}/../escape")),
            (format!("{PACKAGE}/VIRAGE.EXE"), format!("{PACKAGE}/virage.exe")),
        ] {
            let (mut bytes, mut spec) = fixture(Some(&old));
            let mut replaced = 0;
            for offset in 0..=bytes.len() - old.len() {
                if &bytes[offset..offset + old.len()] == old.as_bytes() {
                    bytes[offset..offset + old.len()].copy_from_slice(new.as_bytes());
                    replaced += 1;
                }
            }
            assert_eq!(replaced, 2);
            spec.zip_sha = digest(&bytes);
            assert!(verify_archive(&bytes, &spec).is_err(), "{new}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn exact_local_package_import_is_idempotent_and_tamper_never_overwritten() {
        let exe = std::env::current_exe().unwrap();
        let temp = tempfile::Builder::new().prefix("virage-fixture-").tempdir_in(exe.parent().unwrap()).unwrap();
        let base = temp.path().join("base");
        fs::create_dir(&base).unwrap();
        let (bytes, spec) = fixture(None);
        let source = temp.path().join("fixture.zip");
        fs::write(&source, bytes).unwrap();
        import_at(&base, &source, &spec).unwrap();
        import_at(&base, &source, &spec).unwrap();
        let root = base.join("benchmark-tools").join(PACKAGE);
        let verified = verify_installed(&root, &spec).unwrap();
        assert!(fs::rename(root.join("virage.exe"), root.join("other.exe")).is_err());
        drop(verified);
        fs::write(root.join("virage.exe"), b"tampered but preserve").unwrap();
        assert!(verify_installed(&root, &spec).is_err());
        assert!(import_at(&base, &source, &spec).is_err());
        assert_eq!(fs::read(root.join("virage.exe")).unwrap(), b"tampered but preserve");
        assert!(!base.join("data").exists());
        assert!(!base.join("cache").exists());
    }

    #[cfg(windows)]
    #[test]
    fn source_and_installed_hardlinks_are_refused_before_publish() {
        let exe = std::env::current_exe().unwrap();
        let temp = tempfile::Builder::new().prefix("virage-link-").tempdir_in(exe.parent().unwrap()).unwrap();
        let base = temp.path().join("base");
        fs::create_dir(&base).unwrap();
        let (bytes, spec) = fixture(None);
        let source = temp.path().join("fixture.zip");
        let linked = temp.path().join("linked.zip");
        fs::write(&source, bytes).unwrap();
        fs::hard_link(&source, &linked).unwrap();
        assert!(import_at(&base, &linked, &spec).is_err());
        assert!(!base.join("benchmark-tools").exists());
        fs::remove_file(&linked).unwrap();
        import_at(&base, &source, &spec).unwrap();
        let root = base.join("benchmark-tools").join(PACKAGE);
        let outside = temp.path().join("outside.dll");
        fs::hard_link(root.join("tools/virage.dll"), &outside).unwrap();
        assert!(verify_installed(&root, &spec).is_err());
        assert!(import_at(&base, &source, &spec).is_err());
    }
}
