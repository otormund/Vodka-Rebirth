//! Rebirth saves are imported by copying an explicitly selected, stable local
//! tree into the empty owned destination. The legacy merge/switch path is never used.
use super::*;
use crate::pcsetup::SaveSource;
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom};
use std::path::Component;

const MAX_ENTRIES: usize = 8192;
const MAX_BYTES: u64 = 16 * 1024 * 1024 * 1024;

fn local_name(name: &std::ffi::OsStr) -> Result<()> {
    let name = name.to_str().context("Invalid save folder name")?;
    ensure!(!name.contains(':') && !name.ends_with(['.', ' ']) && !name.chars().any(char::is_control),
        "Invalid save folder name");
    let stem = name.split('.').next().unwrap_or_default().to_ascii_uppercase();
    ensure!(!matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !(matches!(stem.get(..3), Some("COM" | "LPT")) && stem.get(3..).is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))),
        "Invalid save folder name");
    Ok(())
}

fn local_path(path: &Path) -> Result<()> {
    ensure!(path.is_absolute() && crate::platform::fixed_drive(path),
        "Choose a folder on a fixed local drive");
    for component in path.components() {
        ensure!(component != Component::ParentDir, "Traversal is not allowed");
        if let Component::Normal(name) = component {
            local_name(name)?;
        }
    }
    Ok(())
}

fn open_plain(path: &Path, directory: bool) -> Result<fs::File> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(!linked(&meta) && if directory { meta.is_dir() } else { meta.is_file() },
        "Choose a plain save folder without links or special files");
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // OPEN_REPARSE_POINT; BACKUP_SEMANTICS for directories. Keep directory
        // names pinned without restricting ordinary directory reads/writes.
        // A file snapshot denies competing writes/deletion while it is copied.
        options.custom_flags(0x0020_0000 | if directory { 0x0200_0000 } else { 0 });
        options.share_mode(if directory { 3 } else { 1 });
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    ensure!(!linked(&meta) && if directory { meta.is_dir() } else { meta.is_file() },
        "Save folder changed or contains a redirected entry");
    Ok(file)
}

// Validate the drive first, then open ancestors from the root downward. A
// symlink/junction in a parent must never be followed to discover its contents.
fn pin_existing(path: &Path, allow_missing: bool) -> Result<Vec<fs::File>> {
    local_path(path)?;
    let mut handles = Vec::new();
    for part in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match fs::symlink_metadata(part) {
            Ok(_) => handles.push(open_plain(part, true)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound && allow_missing => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(handles)
}

// Create only one directory at a time, pinning and validating the parent
// before touching its child. An externally introduced junction is refused.
fn create_owned_title(title: &Path) -> Result<Vec<fs::File>> {
    local_path(title)?;
    let mut pins = Vec::new();
    for part in title.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match fs::symlink_metadata(part) {
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match fs::create_dir(part) {
                    Ok(()) => (),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(error) => return Err(error.into()),
                }
            }
            Err(error) => return Err(error.into()),
        }
        pins.push(open_plain(part, true)?);
    }
    Ok(pins)
}

struct Entry {
    file: Option<fs::File>,
    size: u64,
    digest: String,
    revision: Option<FileRevision>,
}

struct Tree {
    _pins: Vec<fs::File>,
    entries: BTreeMap<PathBuf, Entry>,
}

fn hash_file(file: &mut fs::File) -> Result<(u64, String)> {
    file.seek(SeekFrom::Start(0))?;
    let mut digest = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 { break; }
        total = total.checked_add(n as u64).context("Save file is too large")?;
        ensure!(total <= MAX_BYTES, "Save file is too large");
        digest.update(&buf[..n]);
    }
    file.seek(SeekFrom::Start(0))?;
    Ok((total, format!("{:x}", digest.finalize())))
}

impl Tree {
    fn read(root: &Path) -> Result<Self> {
        let mut pins = pin_existing(root, false)?;
        let mut pending = vec![root.to_owned()];
        let mut entries = BTreeMap::new();
        let mut total = 0u64;
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                local_name(&entry.file_name())?;
                let path = entry.path();
                let name = path.strip_prefix(root)?.to_owned();
                ensure!(name.to_str().is_some() && entries.len() < MAX_ENTRIES,
                    "Save tree exceeds the supported entry limit");
                let meta = entry.metadata()?;
                ensure!(!linked(&meta), "Save tree contains a redirected entry");
                let value = if meta.is_dir() {
                    pins.push(open_plain(&path, true)?);
                    pending.push(path);
                    Entry { file: None, size: 0, digest: String::new(), revision: None }
                } else {
                    ensure!(meta.is_file(), "Save tree contains a special file");
                    ensure!(meta.len() <= MAX_BYTES - total, "Save tree exceeds the supported byte limit");
                    let mut file = open_plain(&path, false)?;
                    let before = file.metadata()?;
                    ensure!(before.len() <= MAX_BYTES - total, "Save tree exceeds the supported byte limit");
                    let (size, digest) = hash_file(&mut file)?;
                    let after = file.metadata()?;
                    ensure!(size == before.len() && after.len() == size
                        && before.modified()? == after.modified()?, "Save changed while reading");
                    total += size;
                    ensure!(total <= MAX_BYTES, "Save tree exceeds the supported byte limit");
                    let revision = Some(FileRevision::new(after.modified()?, size));
                    Entry { file: Some(file), size, digest, revision }
                };
                ensure!(entries.insert(name, value).is_none(), "Duplicate save path");
            }
        }
        Ok(Self { _pins: pins, entries })
    }

    fn fingerprint(&self, timestamps: bool) -> Result<String> {
        let inventory: Vec<_> = self.entries.iter().map(|(name, entry)| {
            (name, entry.file.is_some(), entry.size, &entry.digest,
                if timestamps { entry.revision.as_ref() } else { None })
        }).collect();
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&inventory)?)))
    }

    fn copy(&mut self, dest: &Path) -> Result<u64> {
        fs::create_dir(dest)?;
        // BTreeMap path ordering places parents before their children.
        let mut count = 0;
        for (path, entry) in &mut self.entries {
            let out = dest.join(path);
            if let Some(file) = &mut entry.file {
                let time = file.metadata()?.modified()?;
                file.seek(SeekFrom::Start(0))?;
                let mut output = fs::File::create_new(&out)?;
                ensure!(io::copy(file, &mut output)? == entry.size, "Save changed while copying");
                output.set_modified(time)?;
                output.sync_all()?;
                count += 1;
            } else {
                fs::create_dir(&out)?;
            }
        }
        Ok(count)
    }
}

fn source_tree(source: &Path, data_dir: &Path) -> Result<(PathBuf, Tree)> {
    let saves = source.join(TITLE).join("saves");
    // Hold the path from before canonical identity/containment checks.
    let _ancestors = pin_existing(&saves, false)?;
    let from = separate_source(source, data_dir)?;
    let tree = Tree::read(&saves)?;
    Ok((from, tree))
}

fn owned_data(base: &Path, data_dir: &Path) -> Result<PathBuf> {
    let dir = crate::rebirth::state_path(base, "data", Some(data_dir))?;
    local_path(&dir)?;
    Ok(dir)
}

fn comparison_from(source: &Path, data_dir: &Path, from: &Path, tree: &Tree) -> Result<ImportPreview> {
    check_importable(data_dir)?;
    let incoming = inventory(from);
    ensure!(!playable(from).slots.is_empty(), "No readable story saves for this player profile");
    let mut preview = comparison(source, data_dir, &incoming, &Inventory::default())?;
    preview.source_tree_sha256 = Some(tree.fingerprint(true)?);
    Ok(preview)
}

pub(super) fn copy_preview(base: &Path, source: &Path, data_dir: &Path) -> Result<ImportPreview> {
    let data_dir = owned_data(base, data_dir)?;
    let _destination = pin_existing(&data_dir.join(TITLE), true)?;
    let (from, tree) = source_tree(source, &data_dir)?;
    comparison_from(source, &data_dir, &from, &tree)
}

pub(super) fn copy_confirmed(base: &Path, expected: &ImportPreview, label: Option<&str>) -> Result<Imported> {
    copy_confirmed_with_hook(base, expected, label, || Ok(()))
}

fn copy_confirmed_with_hook(base: &Path, expected: &ImportPreview, label: Option<&str>, after_stage: impl FnOnce() -> Result<()>) -> Result<Imported> {
    let data_dir = owned_data(base, &expected.data_dir)?;
    let title = data_dir.join(TITLE);
    let _destination = pin_existing(&title, true)?;
    check_importable(&data_dir)?;
    let (from, mut tree) = source_tree(&expected.source, &data_dir)?;
    ensure!(*expected == comparison_from(&expected.source, &data_dir, &from, &tree)?,
        "Saves changed. Review the import again.");
    let _title = create_owned_title(&title)?;
    let staging = tempfile::tempdir_in(&title)?;
    let _stage_parent = pin_existing(staging.path(), false)?;
    let staged = staging.path().join("saves");
    let files = tree.copy(&staged)?;
    validate_staged_saves(&staged)?;
    let slots = inventory(&staged).slots.len();
    // Keep dates across filesystems but compare staged bytes independently of
    // their timestamp precision. No file outside this exact snapshot is copied.
    let staged_tree = Tree::read(&staged)?;
    ensure!(staged_tree.fingerprint(false)? == tree.fingerprint(false)?,
        "Save copy verification failed");
    drop(staged_tree);
    after_stage()?;
    let again = Tree::read(&from)?;
    ensure!(again.fingerprint(true)? == tree.fingerprint(true)?, "Saves changed. Review the import again.");
    ensure!(*expected == comparison_from(&expected.source, &data_dir, &from, &again)?,
        "Saves changed. Review the import again.");
    // Called whilst the operation, shutdown and install leases are held.
    // backup::install repeats this check just before the active rename.
    check_importable(&data_dir)?;
    let name = label.unwrap_or("Chosen folder").to_owned();
    let backup = backup::install(&staged, &title, Reason::Import(name))?;
    Ok(Imported { slots, files, backup_id: backup.map(|b| b.id),
        message: format!("Imported {files} save files.") })
}

pub(crate) fn find_selected_saves(base: &Path, data_dir: &Path, selected: &Path) -> Result<Vec<SaveSource>> {
    let data_dir = owned_data(base, data_dir)?;
    let _selected = pin_existing(selected, false)?;
    let _destination = pin_existing(&data_dir.join(TITLE), true)?;
    let mut candidates = vec![selected.to_owned(), selected.join("data")];
    let title = if selected.file_name().is_some_and(|name| name.eq_ignore_ascii_case("saves")) {
        selected.parent()
    } else { Some(selected) };
    if let Some(root) = title.filter(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(TITLE))).and_then(Path::parent) {
        candidates.insert(0, root.to_owned());
    }
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for source in candidates {
        let saves = source.join(TITLE).join("saves");
        // Inspect the explicitly selected shape only. Refuse any linked
        // ancestor before even testing the leaf's existence.
        let pins = pin_existing(&saves, true)?;
        if pins.len() != saves.ancestors().count() { continue; }
        let (from, _tree) = source_tree(&source, &data_dir)?;
        if !seen.insert(same_file::Handle::from_path(&from)?) { continue; }
        let (slots, newest, other_profiles) = shown_slots(&from);
        if slots + other_profiles == 0 { continue; }
        found.push(SaveSource { data_dir: source, label: "Chosen folder".into(),
            chosen: true, slots, newest, other_profiles,
            importable: slots > 0 && check_importable(&data_dir).is_ok(), checked: true });
    }
    Ok(found)
}

pub(crate) fn request(command: &str, payload: &serde_json::Value) -> Result<()> {
    request_for(&crate::rebirth::root()?, command, payload)
}

fn request_for(base: &Path, command: &str, payload: &serde_json::Value) -> Result<()> {
    ensure!(cfg!(windows), "Copying saves is available on Windows only");
    let map = payload.as_object().context("Expected a save import request")?;
    let (data, source) = match command {
        "find_saves" | "preview_save_import" => {
            ensure!(map.len() == 2, "Only an explicitly selected save folder is allowed");
            let name = if command == "find_saves" { "extra" } else { "source" };
            (PathBuf::from(map.get("dataDir").and_then(|v| v.as_str()).context("Missing data directory")?),
                PathBuf::from(map.get(name).and_then(|v| v.as_str()).context("Missing selected source")?))
        }
        "import_save_slots" => {
            ensure!(map.len() == 2 && map.contains_key("label"), "Invalid save import confirmation");
            validate_label(map.get("label").filter(|v| !v.is_null()).map(|v|
                v.as_str().context("Invalid import label")).transpose()?)?;
            let preview: ImportPreview = serde_json::from_value(map.get("preview").context("Missing import confirmation")?.clone())?;
            ensure!(preview.source_tree_sha256.as_ref().is_some_and(|hash|
                hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))),
                "Review the selected save folder before importing");
            (preview.data_dir, preview.source)
        }
        _ => bail!("Invalid save command"),
    };
    owned_data(base, &data)?;
    local_path(&source)?;
    Ok(())
}

pub(super) fn validate_label(label: Option<&str>) -> Result<()> {
    ensure!(label.is_none_or(|s| s.len() <= 128 && !s.chars().any(char::is_control)),
        "Invalid import label");
    Ok(())
}


#[cfg(all(windows, test))]
mod tests {
    use super::*;

    const SLOT: &str = "7952987A/saves/0009000000000001/00000000-0000-0000-0000-00007952987a/SARC0001/save";

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("rebirth");
        let data = base.join("data");
        let source = tmp.path().join("old").join("data");
        let file = source.join(SLOT);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"story").unwrap();
        (tmp, base, data, source)
    }

    #[test]
    fn selected_layouts_copy_only_without_creating_destination_during_preview() {
        let (_tmp, base, data, source) = fixture();
        for path in [source.as_path(), source.parent().unwrap(), &source.join(TITLE), &source.join(TITLE).join("saves")] {
            let found = find_selected_saves(&base, &data, path).unwrap();
            assert_eq!(found.len(), 1, "{path:?}");
            assert_eq!(found[0].data_dir, source);
            assert!(found[0].chosen && found[0].importable);
        }
        let preview = copy_preview(&base, &source, &data).unwrap();
        assert!(!base.exists(), "preview must be read-only");
        assert!(preview.source_tree_sha256.is_some());
        let copied = copy_confirmed(&base, &preview, Some("Chosen folder")).unwrap();
        assert_eq!(copied.files, 1);
        assert_eq!(fs::read(data.join(SLOT)).unwrap(), b"story");
        assert_eq!(fs::read(source.join(SLOT)).unwrap(), b"story");
        assert!(copy_preview(&base, &source, &data).is_err());
        assert!(copy_confirmed(&base, &preview, None).is_err());
    }

    #[test]
    fn source_same_size_and_timestamp_change_refuses_stale_confirmation() {
        let (_tmp, base, data, source) = fixture();
        let preview = copy_preview(&base, &source, &data).unwrap();
        let file = source.join(SLOT);
        let time = fs::metadata(&file).unwrap().modified().unwrap();
        fs::write(&file, b"other").unwrap();
        fs::File::options().write(true).open(&file).unwrap().set_modified(time).unwrap();
        assert!(copy_confirmed(&base, &preview, None).unwrap_err().to_string().contains("Review the import"));
        assert!(!base.exists());
        assert_eq!(fs::read(file).unwrap(), b"other");
    }

    #[test]
    fn new_hidden_source_entry_invalidates_the_preview() {
        let (_tmp, base, data, source) = fixture();
        let preview = copy_preview(&base, &source, &data).unwrap();
        let extra = source.join(TITLE).join("saves").join("unrelated.bin");
        fs::write(&extra, b"added").unwrap();
        assert!(copy_confirmed(&base, &preview, None).is_err());
        assert!(!base.exists());
        assert_eq!(fs::read(extra).unwrap(), b"added");
    }

    #[test]
    fn any_existing_progress_or_foreign_entry_blocks_import_including_racing_stage() {
        let (_tmp, base, data, source) = fixture();
        let preview = copy_preview(&base, &source, &data).unwrap();
        let active = data.join(SLOT);
        let error = copy_confirmed_with_hook(&base, &preview, None, || {
            fs::create_dir_all(active.parent().unwrap())?;
            fs::write(&active, b"new progress")?;
            Ok(())
        }).unwrap_err();
        assert!(error.to_string().contains("already has saves"), "{error}");
        assert_eq!(fs::read(&active).unwrap(), b"new progress");
        assert_eq!(fs::read(source.join(SLOT)).unwrap(), b"story");
        assert_eq!(fs::read_dir(data.join(TITLE)).unwrap().count(), 1);
        assert!(copy_preview(&base, &source, &data).is_err());
    }

    #[test]
    fn rejects_nonlocal_relative_mismatched_destination_and_malformed_preview() {
        let (_tmp, base, data, source) = fixture();
        for path in [Path::new(r"\\server\share"), Path::new(r"C:relative"), Path::new("data")] {
            assert!(local_path(path).is_err(), "{path:?}");
        }
        assert!(copy_preview(&base, &source, &base.join("foreign")).is_err());
        let mut preview = copy_preview(&base, &source, &data).unwrap();
        preview.source_tree_sha256 = None;
        assert!(copy_confirmed(&base, &preview, None).is_err());
        assert!(!base.exists());
    }

    #[test]
    fn exact_requests_refuse_automatic_scan_extra_keys_and_legacy_preview() {
        use serde_json::json;
        let (_tmp, base, data, source) = fixture();
        let selected = json!({"dataDir":data,"extra":source});
        assert!(request_for(&base,"find_saves",&selected).is_ok());
        for payload in [json!({"dataDir":data,"extra":source,"previous":null}),json!({"dataDir":data,"extra":null}),json!({"dataDir":data}),json!({"dataDir":source,"extra":source}),json!([])] {
            assert!(request_for(&base,"find_saves",&payload).is_err(),"{payload}");
        }
        let confirmed = copy_preview(&base,&source,&data).unwrap();
        let payload = json!({"preview":confirmed,"label":null});
        assert!(request_for(&base,"import_save_slots",&payload).is_ok());
        assert!(request_for(&base,"import_saves",&payload).is_err());
        assert!(request_for(&base,"check_save_folder",&selected).is_err());
        assert!(!base.exists());
    }

    #[test]
    fn no_redirected_ancestor_is_followed_before_leaf_inspection() {
        let (tmp, base, data, source) = fixture();
        let alias = tmp.path().join("alias");
        // A directory symlink requires developer mode or the Windows symlink
        // privilege. Use the existing fixture's junction route where available.
        let result = crate::process::command("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&alias).arg(&source).output().unwrap();
        assert!(result.status.success(), "fixture junction could not be created: {:?}",result);
        assert!(copy_preview(&base, &alias, &data).is_err());
        assert!(find_selected_saves(&base,&data,&alias).is_err());
        assert!(!base.exists());
        assert_eq!(fs::read(source.join(SLOT)).unwrap(),b"story");
        fs::remove_dir(&alias).unwrap();
    }
}
