//! Explicit NVIDIA DLSS Super Resolution and the shared held-file transaction
//! used by the separately reviewed official runtime installer.
//! Do not route through the legacy catalog's bulk, automatic or archive download paths.
use super::*;
use reqwest::{StatusCode, Url, redirect::Policy};
use std::os::windows::{
    ffi::OsStrExt,
    fs::{MetadataExt, OpenOptionsExt},
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW,
};
use windows::core::PCWSTR;

#[path = "rebirth_dlss_tx.rs"]
mod transaction;
use transaction::{HeldFile, Ready, new_stage};
#[path = "rebirth_dlss_process.rs"]
mod process_check;
use process_check::ensure_runner_stopped;
#[path = "rebirth_official.rs"]
pub(crate) mod official;
#[path = "rebirth_experimental.rs"]
pub(crate) mod experimental;

struct DownloadSpec {
    member: Member,
    url: &'static str,
    max_bytes: u64,
    exact_bytes: Option<u64>,
}

// NVIDIA/DLSS v310.9.16, commit 9981c6350dc58c0ce21f024fd65e31e851c31689.
// Pins agree with scripts/get-runtimes.ps1 and the verified Rebirth playtest SR DLL.
// Keep the vendor license separate from any existing SDK license files.
const LICENSE: DownloadSpec = DownloadSpec {
    member: Member::new(
        "NVIDIA-DLSS-310.9.16-LICENSE.txt",
        "",
        "d4216e39ebef5f9b50a6712ebb37beeb5379862a67733a9999c651f21592aaf0",
    ),
    url: "https://raw.githubusercontent.com/NVIDIA/DLSS/9981c6350dc58c0ce21f024fd65e31e851c31689/LICENSE.txt",
    max_bytes: 64 * 1024,
    exact_bytes: None,
};
const DLL: DownloadSpec = DownloadSpec {
    member: Member::new(
        "nvngx_dlss.dll",
        "",
        "d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e",
    ),
    url: "https://raw.githubusercontent.com/NVIDIA/DLSS/9981c6350dc58c0ce21f024fd65e31e851c31689/lib/Windows_x86_64/rel/nvngx_dlss.dll",
    max_bytes: 58_956_912,
    exact_bytes: Some(58_956_912),
};
const FILES: &[DownloadSpec] = &[LICENSE, DLL];

fn approved_url(url: &str) -> Result<Url> {
    ensure!(
        url == LICENSE.url || url == DLL.url,
        "Unreviewed DLSS download URL"
    );
    let parsed = Url::parse(url)?;
    ensure!(
        parsed.scheme() == "https" && parsed.host_str() == Some("raw.githubusercontent.com")
            && parsed.username().is_empty() && parsed.password().is_none()
            && parsed.query().is_none() && parsed.fragment().is_none(),
        "Unreviewed DLSS download URL"
    );
    Ok(parsed)
}

fn valid_size(spec: &DownloadSpec, bytes: u64) -> bool {
    bytes > 0 && bytes <= spec.max_bytes && spec.exact_bytes.is_none_or(|size| size == bytes)
}

fn check_response(spec: &DownloadSpec, status: StatusCode, url: &Url, total: Option<u64>) -> Result<()> {
    ensure!(status == StatusCode::OK, "Unexpected NVIDIA download response: HTTP {}", status.as_u16());
    ensure!(*url == approved_url(spec.url)?, "Unreviewed DLSS download URL");
    ensure!(total.is_none_or(|size| valid_size(spec, size)), "{} has an unexpected download size", spec.member.name);
    Ok(())
}

fn check_directory(handle: &File) -> Result<()> {
    let meta = handle.metadata()?;
    ensure!(
        meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
        "Linked or redirected Rebirth runtime directory is not supported"
    );
    Ok(())
}

fn plain_file_metadata(handle: &File) -> Result<fs::Metadata> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle}};
    let meta = handle.metadata()?;
    ensure!(meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
        "Expected a regular runtime file");
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is live and the output structure has its exact size.
    unsafe { GetFileInformationByHandle(HANDLE(handle.as_raw_handle()), &mut info) }?;
    ensure!(info.nNumberOfLinks == 1, "Hard-linked runtime file is not supported");
    Ok(meta)
}

fn pin_directory(path: &Path) -> Result<File> {
    let handle = File::options()
        .read(true)
        .access_mode((FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY).0)
        // Directory mutations are required to stage/commit files. Deny sharing
        // DELETE, however, so none of these ancestors can be renamed/replaced.
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
        .with_context(|| format!("Checking Rebirth runtime directory {}", path.display()))?;
    check_directory(&handle)?;
    Ok(handle)
}

/// Status is read-only, but it still must not hash a file behind an external
/// junction or hard link. Pin each ancestor and read only a plain, held leaf.
/// The legacy catalog (including disabled packages) is informational here;
/// inspection does not grant permission to install any of its entries.
pub(super) fn inspect_members(root: &Path, folder: &str, members: &[InspectionMember]) -> (Vec<&'static str>, Vec<&'static str>) {
    use std::{io::ErrorKind, path::Component};
    enum MemberState { Missing, Unverified, Verified }
    let missing_error = |error: &anyhow::Error| error.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == ErrorKind::NotFound);
    let pinned = match PinnedInstall::pin(root) {
        Ok(pinned) => pinned,
        Err(error) if missing_error(&error) => return (members.iter().map(|m| m.member.name).collect(), vec![]),
        Err(_) => return (vec![], members.iter().map(|m| m.member.name).collect()),
    };
    let inspect = |spec: &InspectionMember| -> MemberState {
        let member = &spec.member;
        let relative = Path::new(folder).join(member.name);
        let mut components = relative.components().peekable();
        let mut dir = pinned.root().to_owned();
        let mut guards = Vec::new();
        while let Some(part) = components.next() {
            let Component::Normal(name) = part else { return MemberState::Unverified; };
            if name.to_string_lossy().contains(':') { return MemberState::Unverified; }
            let path = dir.join(name);
            if components.peek().is_some() {
                match pin_directory(&path) {
                    Ok(guard) => { guards.push(guard); dir = path; }
                    Err(error) if missing_error(&error) => return MemberState::Missing,
                    Err(_) => return MemberState::Unverified,
                }
                continue;
            }
            let file = match File::options().read(true).share_mode(FILE_SHARE_READ.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path) {
                Ok(file) => file,
                Err(error) if error.kind() == ErrorKind::NotFound => return MemberState::Missing,
                Err(_) => return MemberState::Unverified,
            };
            let Ok(metadata) = plain_file_metadata(&file) else { return MemberState::Unverified; };
            if metadata.len() > spec.max_bytes || spec.exact_bytes.is_some_and(|size| metadata.len() != size)
                || pinned.recheck().is_err()
                || guards.iter().any(|guard| check_directory(guard).is_err()) {
                return MemberState::Unverified;
            }
            return if hash(file, spec.max_bytes).is_ok_and(|actual| actual.eq_ignore_ascii_case(member.sha256)) {
                MemberState::Verified
            } else { MemberState::Unverified };
        }
        MemberState::Unverified
    };
    let mut missing = Vec::new();
    let mut mismatched = Vec::new();
    for spec in members {
        match inspect(spec) {
            MemberState::Missing => missing.push(spec.member.name),
            MemberState::Unverified => mismatched.push(spec.member.name),
            MemberState::Verified => (),
        }
    }
    (missing, mismatched)
}

/// Status shares the exact official installer inventory, including its
/// associated license and notice files. Legacy unavailable packages do not
/// acquire install authority by appearing in this UI inventory.
pub(super) fn display_members(id: &str) -> Option<Vec<InspectionMember>> {
    if experimental_id(id) { return experimental::inspection_members(id); }
    let files = if id == "dlss" { FILES } else { official::member_specs(id)? };
    Some(files.iter().map(|file| InspectionMember {
        member: file.member, max_bytes: file.max_bytes, exact_bytes: file.exact_bytes,
    }).collect())
}

/// Hold the installation path's directories before taking the install lock.
/// OPEN_REPARSE_POINT only protects the last component, so walk root-out.
pub(crate) struct PinnedInstall {
    root: PathBuf,
    parents: Vec<File>,
}

impl PinnedInstall {
    pub(crate) fn open(root: &Path) -> Result<Self> {
        ensure!(
            root == crate::rebirth::root()?.join("install"),
            "Only the local Rebirth install is allowed"
        );
        Self::pin(root)
    }

    fn pin(root: &Path) -> Result<Self> {
        ensure!(
            root.is_absolute()
                && matches!(root.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
                && !root.components().any(|part| match part {
                    std::path::Component::ParentDir => true,
                    std::path::Component::Normal(name) => name.to_string_lossy().contains(':'),
                    _ => false,
                }),
            "Choose a local Rebirth drive"
        );
        let ancestors: Vec<_> = root.ancestors().collect();
        let drive = ancestors.last().context("Missing Rebirth drive")?;
        let drive_w: Vec<_> = drive.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: null-terminated UTF-16 drive root. DRIVE_FIXED (3) excludes
        // remote/mapped, optical and removable volumes.
        ensure!(unsafe { GetDriveTypeW(PCWSTR(drive_w.as_ptr())) } == 3, "Choose a local Rebirth drive");
        let mut parents = Vec::with_capacity(ancestors.len());
        for dir in ancestors.into_iter().rev() {
            parents.push(pin_directory(dir)?);
        }
        Ok(Self { root: root.to_owned(), parents })
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    fn recheck(&self) -> Result<()> {
        for handle in &self.parents {
            check_directory(handle)?;
        }
        crate::rebirth::check(&self.root)?;
        Ok(())
    }

    fn prepare_runtime_dir(&self, folder: &str) -> Result<(PathBuf, File)> {
        self.recheck()?;
        ensure!(matches!(folder, "" | "D3D12" | "dlss" | "fsr" | "xess" | "streamline"), "Unreviewed runtime directory");
        let dir = if folder.is_empty() { self.root.clone() } else { self.root.join(folder) };
        // Never create arbitrary ancestors or follow linked runtime directories.
        if !folder.is_empty() {
            match fs::create_dir(&dir) {
                Ok(()) => (),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error.into()),
            }
        }
        let guard = pin_directory(&dir)?;
        self.recheck()?;
        Ok((dir, guard))
    }
}

fn member_metadata(dir: &Path, spec: &DownloadSpec) -> Result<Option<fs::Metadata>> {
    let path = dir.join(spec.member.name);
    crate::rebirth::check(&path)?;
    match fs::symlink_metadata(&path) {
        Ok(meta) => {
            ensure!(
                meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
                "Expected a regular DLSS runtime file"
            );
            Ok(Some(meta))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn verify_staged(dir: &Path, spec: &DownloadSpec, file: &mut HeldFile) -> Result<()> {
    file.recheck(dir)?;
    ensure!(valid_size(spec, file.file.metadata()?.len()), "{} has an unexpected download size", spec.member.name);
    file.file.seek(SeekFrom::Start(0))?;
    verify(&hash(&mut file.file, spec.max_bytes)?, spec.member.sha256, spec.member.name)?;
    file.file.sync_all()?;
    Ok(())
}

// The fixture transport supplies only bytes; the actual verification,
// path guards, idempotence and transaction are exercised in tests.
fn install_guarded(
    pinned: &PinnedInstall,
    folder: &str,
    specs: &[DownloadSpec],
    batch: &InstallBatch,
    mut fetch: impl FnMut(&DownloadSpec, &Path, &InstallBatch) -> Result<HeldFile>,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    ensure!(!batch.automatic, "Runtime requires explicit installation");
    batch.remaining()?;
    // All approved destinations are single file names in one pinned directory.
    // Check this before even creating the directory.
    let mut names = std::collections::HashSet::new();
    for spec in specs {
        let name = spec.member.name;
        ensure!(!name.is_empty() && !name.contains(['/', '\\', ':']) && name != "." && name != ".."
            && names.insert(name.to_ascii_lowercase()), "Invalid or duplicate runtime destination");
    }
    let (dir, guard) = pinned.prepare_runtime_dir(folder)?;
    let check_dirs = || -> Result<()> {
        pinned.recheck()?;
        check_directory(&guard)?;
        crate::rebirth::check(&dir)?;
        Ok(())
    };
    let recheck = || -> Result<()> {
        check_dirs()?;
        for spec in specs {
            member_metadata(&dir, spec)?;
        }
        Ok(())
    };
    recheck()?;
    // Pin existing members before the first transfer. A prior reader
    // denying DELETE or a writer cannot be silently overwritten. Keep
    // unchanged verified members pinned too, so their names are stable.
    let mut needed = Vec::new();
    let mut unchanged = Vec::new();
    for spec in specs {
        let mut previous = HeldFile::existing(&dir, spec.member.name)?;
        if previous.as_mut().map(|file| file.needs_replacement(spec)).transpose()?.unwrap_or(true) {
            needed.push((spec, previous));
        } else {
            unchanged.push(previous);
        }
    }
    let mut staged = Vec::new();
    for (spec, previous) in needed {
        batch.remaining()?;
        recheck()?;
        let mut file = fetch(spec, &dir, batch)?;
        verify_staged(&dir, spec, &mut file)?;
        staged.push(Ready { spec: spec.member.name, previous, staged: file });
    }
    batch.remaining()?;
    recheck()?;
    for item in &staged {
        item.staged.recheck(&dir)?;
        if let Some(previous) = &item.previous {
            previous.recheck(&dir)?;
        }
    }
    for file in unchanged.iter().flatten() {
        file.recheck(&dir)?;
    }
    if staged.is_empty() {
        return Ok(());
    }
    before_commit()?;
    // All licensed files were verified. Every move and cleanup is now by
    // the exact held file handle, without overwriting a racing destination.
    transaction::commit(&dir, staged, batch, check_dirs)
}

#[cfg(test)]
fn install_with(
    root: &Path,
    specs: &[DownloadSpec],
    batch: &InstallBatch,
    fetch: impl FnMut(&DownloadSpec, &Path, &InstallBatch) -> Result<HeldFile>,
) -> Result<()> {
    let pinned = PinnedInstall::pin(root)?;
    install_guarded(&pinned, "dlss", specs, batch, fetch, || Ok(()))
}

fn transfer(
    app: &AppHandle,
    client: &Client,
    package: &Package,
    spec: &DownloadSpec,
    dir: &Path,
    batch: &InstallBatch,
) -> Result<HeldFile> {
    let url = approved_url(spec.url)?;
    let problem = |error: reqwest::Error| {
        anyhow::anyhow!("Could not download {}. {}", package.title, transfer_problem(&error))
    };
    let transfer = async {
        let mut response = client.get(url).timeout(batch.remaining()?).send().await.map_err(problem)?;
        let total = response.content_length();
        check_response(spec, response.status(), response.url(), total)?;
        let mut file = new_stage(dir)?;
        let mut bytes = 0u64;
        let mut last = Instant::now();
        progress(app, package, spec.member.name, 0, total);
        while let Some(chunk) = response.chunk().await.map_err(problem)? {
            batch.remaining()?;
            bytes = bytes.checked_add(chunk.len() as u64).context("DLSS download size overflow")?;
            ensure!(bytes <= spec.max_bytes, "{} exceeds the download size limit", spec.member.name);
            file.file.write_all(&chunk)?;
            if last.elapsed() >= Duration::from_millis(100) {
                progress(app, package, spec.member.name, bytes, total);
                last = Instant::now();
            }
        }
        ensure!(valid_size(spec, bytes), "{} has an unexpected download size", spec.member.name);
        progress(app, package, "Verifying downloaded files", bytes, total);
        Ok(file)
    };
    tauri::async_runtime::block_on(batch.cancel.run_until_cancelled(transfer))
        .context(InstallCancelled)?
}

pub(crate) fn install(app: &AppHandle, pinned: &PinnedInstall) -> Result<()> {
    let exe = pinned.root().join("vodka.exe");
    ensure_runner_stopped(&exe)?;
    let package = lookup("dlss")?;
    let batch = InstallBatch::new(false);
    // Always the two reviewed direct URLs, never the inherited redirects,
    // archives, a user-supplied URL, or a system proxy. TLS validation remains on.
    let client = Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(900))
        .user_agent("Vodka Rebirth Launcher/0.0.1")
        .build()?;
    install_guarded(pinned, "dlss", FILES, &batch,
        |spec, dir, batch| transfer(app, &client, package, spec, dir, batch),
        || ensure_runner_stopped(&exe))
}

#[cfg(test)]
#[path = "rebirth_dlss_tests.rs"]
mod tests;
