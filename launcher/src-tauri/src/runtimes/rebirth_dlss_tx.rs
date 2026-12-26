//! Rebirth DLSS-only filesystem transaction. Verified bytes, previous files,
//! rollback and cleanup are all bound to live Windows file handles, not names.
use super::*;
use std::os::windows::io::AsRawHandle;
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
        FILE_RENAME_INFO, FileDispositionInfo, FileRenameInfo, SetFileInformationByHandle,
    },
};

fn mark_delete(file: &File) -> Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: this live file handle has DELETE access; the input is the exact
    // initialized Win32 structure. Only this inode/link is marked for deletion.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&info as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }?;
    Ok(())
}

fn rename_no_replace(file: &File, destination: &Path) -> Result<()> {
    // FILE_RENAME_INFO has a variable-length UTF-16 tail. Use aligned, zeroed
    // storage with room for the struct and a trailing NUL. FileNameLength
    // excludes that terminator. RootDirectory=NULL selects an absolute path.
    let name: Vec<_> = destination.as_os_str().encode_wide().collect();
    let name_bytes = name.len().checked_mul(2).context("DLSS rename path too long")?;
    let name_len = u32::try_from(name_bytes)?;
    let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = (offset + name_bytes + 2).max(size_of::<FILE_RENAME_INFO>());
    let buffer_len = u32::try_from(bytes)?;
    let mut buffer = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let header = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: pointer-aligned zeroed storage covers the header and the entire
    // terminated UTF-16 tail. Flags zero (ReplaceIfExists=false) never clobber
    // a destination; the source is the exact DELETE-capable live file handle.
    unsafe {
        (*header).FileNameLength = name_len;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            buffer.as_mut_ptr().cast::<u8>().add(offset).cast::<u16>(),
            name.len(),
        );
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileRenameInfo,
            buffer.as_ptr().cast(),
            buffer_len,
        )
    }?;
    Ok(())
}

pub(super) struct HeldFile {
    pub(super) file: File,
    path: PathBuf,
    discard_on_drop: bool,
}

impl HeldFile {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    fn checked_metadata(&self) -> Result<fs::Metadata> {
        plain_file_metadata(&self.file)
    }

    pub(super) fn recheck(&self, dir: &Path) -> Result<()> {
        ensure!(self.path.parent() == Some(dir), "DLSS file is outside the runtime directory");
        crate::rebirth::check(&self.path)?;
        self.checked_metadata()?;
        ensure!(
            same_file::Handle::from_file(self.file.try_clone()?)? == same_file::Handle::from_path(&self.path)?,
            "DLSS file changed"
        );
        Ok(())
    }

    // No sharing for DELETE or WRITE: an external caller cannot rename,
    // substitute, truncate or overwrite this exact file while we hold it.
    pub(super) fn existing(dir: &Path, name: &str) -> Result<Option<Self>> {
        let path = dir.join(name);
        crate::rebirth::check(&path)?;
        let file = match File::options()
            .read(true)
            .access_mode((FILE_GENERIC_READ | DELETE).0)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context("Cannot lock the existing DLSS file for repair"),
        };
        let held = Self { file, path, discard_on_drop: false };
        held.recheck(dir)?;
        Ok(Some(held))
    }

    pub(super) fn needs_replacement(&mut self, spec: &DownloadSpec) -> Result<bool> {
        let meta = self.checked_metadata()?;
        self.file.seek(SeekFrom::Start(0))?;
        let verified = valid_size(spec, meta.len())
            && hash(&mut self.file, spec.max_bytes)?.eq_ignore_ascii_case(spec.member.sha256);
        ensure!(verified || !meta.permissions().readonly(), "Runtime file is read-only");
        Ok(!verified)
    }

    pub(super) fn move_to(&mut self, dir: &Path, destination: &Path) -> Result<()> {
        self.recheck(dir)?;
        ensure!(destination.parent() == Some(dir) && destination != self.path, "Unexpected DLSS rename target");
        crate::rebirth::check(destination)?;
        rename_no_replace(&self.file, destination)?;
        self.path = destination.to_owned();
        Ok(())
    }

    pub(super) fn keep(&mut self) {
        self.discard_on_drop = false;
    }

    fn remove(mut self) -> Result<()> {
        // Deleting a final/backup file by pathname would reopen the race.
        // If a retained backup cannot be removed, its handle is closed and the
        // known recovery name remains rather than deleting some other object.
        mark_delete(&self.file)?;
        self.discard_on_drop = false;
        Ok(())
    }
}

impl Drop for HeldFile {
    fn drop(&mut self) {
        if self.discard_on_drop && let Err(error) = mark_delete(&self.file) {
            eprintln!("DLSS staged file cleanup failed at {}: {error:#}", self.path.display());
        }
    }
}

fn create_temp(dir: &Path, prefix: &str) -> Result<HeldFile> {
    let temp = tempfile::Builder::new().prefix(prefix).make_in(dir, |path| {
        File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .access_mode((FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE).0)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)
    })?;
    // Keep tempfile's collision-safe name creation, but disable its pathname
    // destructor. From here cleanup, movement and rollback use our handle.
    let (file, mut path) = temp.into_parts();
    path.disable_cleanup(true);
    let held = HeldFile { file, path: path.to_path_buf(), discard_on_drop: true };
    held.recheck(dir)?;
    Ok(held)
}

pub(super) fn new_stage(dir: &Path) -> Result<HeldFile> {
    create_temp(dir, ".rebirth-dlss-stage-")
}

pub(super) fn unique_target(dir: &Path, prefix: &str) -> Result<PathBuf> {
    // Reserve a random name and retire the empty reservation by handle.
    // A competing creator of this name can only cause the subsequent
    // no-replace rename to fail, never have their file overwritten.
    let file = create_temp(dir, prefix)?;
    let name = file.path.clone();
    file.remove()?;
    Ok(name)
}

pub(super) struct Ready {
    pub(super) spec: &'static str,
    pub(super) previous: Option<HeldFile>,
    pub(super) staged: HeldFile,
}

pub(super) struct NestedReady {
    pub(super) dir: PathBuf,
    pub(super) spec: &'static str,
    pub(super) previous: Option<HeldFile>,
    pub(super) staged: HeldFile,
}

struct Journal {
    dir: PathBuf,
    destination: PathBuf,
    backup: Option<HeldFile>,
    installed: Option<HeldFile>,
}

impl Journal {
    fn rollback(mut self, check_dirs: &impl Fn() -> Result<()>) -> Result<()> {
        let dir = self.dir.as_path();
        check_dirs()?;
        if let Some(mut installed) = self.installed.take() {
            // Move the installed object out of its final name first, by its
            // exact held handle. This frees the destination for no-replace
            // restoration even if a reader is keeping deletion pending.
            let scratch = unique_target(dir, ".rebirth-dlss-rollback-")?;
            installed.move_to(dir, &scratch)?;
            installed.discard_on_drop = true;
        }
        if let Some(mut backup) = self.backup.take() {
            check_dirs()?;
            backup.move_to(dir, &self.destination)?;
        }
        Ok(())
    }
}

pub(super) fn commit(
    dir: &Path,
    staged: Vec<Ready>,
    batch: &InstallBatch,
    check_dirs: impl Fn() -> Result<()>,
) -> Result<()> {
    commit_nested(staged.into_iter().map(|ready| NestedReady {
        dir: dir.to_owned(), spec: ready.spec, previous: ready.previous, staged: ready.staged,
    }).collect(), batch, check_dirs)
}

/// One journal across only the caller's prevalidated catalog directories.
/// Existing single-directory installers use the same implementation.
pub(super) fn commit_nested(
    staged: Vec<NestedReady>,
    batch: &InstallBatch,
    check_dirs: impl Fn() -> Result<()>,
) -> Result<()> {
    // Block app closure for this bounded transaction; do not stop partway
    // through a package install on cancellation or deadline.
    let _transaction = crate::updater::begin_file_transaction()?;
    batch.remaining()?;
    check_dirs()?;
    let mut journal: Vec<Journal> = Vec::with_capacity(staged.len());
    for mut ready in staged {
        let dir = ready.dir.as_path();
        let mut row = Journal {
            dir: dir.to_owned(),
            destination: dir.join(ready.spec),
            backup: None,
            installed: None,
        };
        let result: Result<()> = (|| {
            check_dirs()?;
            if let Some(mut previous) = ready.previous.take() {
                // Move the original file itself, not a potentially mutable
                // pathname copy. It is retained at this recognizable recovery
                // name until the entire transaction succeeds.
                let prefix = format!(".rebirth-dlss-recovery-{}-", ready.spec);
                let backup = unique_target(dir, &prefix)?;
                previous.move_to(dir, &backup)?;
                row.backup = Some(previous);
            }
            check_dirs()?;
            ready.staged.move_to(dir, &row.destination)?;
            ready.staged.keep();
            row.installed = Some(ready.staged);
            Ok(())
        })();
        journal.push(row);
        if let Err(error) = result {
            let mut error = error.context(format!("Installing {}", ready.spec));
            for row in journal.into_iter().rev() {
                let recovery = row.backup.as_ref().map(|file| file.path.clone());
                if let Err(problem) = row.rollback(&check_dirs) {
                    let location = recovery.as_deref().map(|path| {
                        format!("; previous file retained at {}", path.display())
                    }).unwrap_or_default();
                    error = error.context(format!("Rollback failed{location}: {problem:#}"));
                }
            }
            return Err(error);
        }
    }

    // Both verified files are now installed. If retiring a previous file
    // fails, preserve it and report the recovery path, not a silent cleanup.
    let mut cleanup_error: Option<anyhow::Error> = None;
    for row in journal {
        if let Some(backup) = row.backup {
            let path = backup.path.clone();
            if let Err(error) = backup.remove() {
                let error = error.context(format!(
                    "DLSS files installed; previous file retained at {}",
                    path.display()
                ));
                cleanup_error = Some(match cleanup_error {
                    Some(previous) => previous.context(format!("{error:#}")),
                    None => error,
                });
            }
        }
    }
    cleanup_error.map_or(Ok(()), Err)
}
