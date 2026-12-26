//! Exact Windows paired-update filesystem boundary. Every operation below
//! the fixed local drive root uses a pinned parent and a single relative
//! name. Reparse or sharing violations fail closed; no path-based fallback.
use super::*;
use std::{ffi::{OsStr, OsString}, os::windows::{ffi::{OsStrExt, OsStringExt}, fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle}};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{HANDLE, ERROR_NO_MORE_FILES},
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_ID_128, FILE_ID_INFO,
            FILE_ID_BOTH_DIR_INFO, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_SHARE_DELETE, SYNCHRONIZE,
            FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo, FileIdInfo,
            GetDiskFreeSpaceExW, GetDriveTypeW, GetFileInformationByHandle, GetFileInformationByHandleEx,
            GetVolumeInformationByHandleW,
        },
    },
};
#[path = "paired_nt.rs"]
mod nt;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::updater) struct FileId { volume: u64, id: [u8; 16] }

fn file_id(file: &File) -> Result<FileId> {
    let meta = file.metadata()?;
    ensure!(meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
        "Expected a regular paired-update file");
    let mut details = BY_HANDLE_FILE_INFORMATION::default();
    let mut raw = FILE_ID_INFO { VolumeSerialNumber: 0, FileId: FILE_ID_128 { Identifier: [0; 16] } };
    // SAFETY: live handle; both buffers have the exact initialized Win32 types.
    unsafe {
        GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut details)?;
        GetFileInformationByHandleEx(HANDLE(file.as_raw_handle()), FileIdInfo,
            (&mut raw as *mut FILE_ID_INFO).cast(), size_of::<FILE_ID_INFO>() as u32)?;
    }
    ensure!(details.nNumberOfLinks == 1, "Hard-linked paired-update files are not supported");
    Ok(FileId { volume: raw.VolumeSerialNumber, id: raw.FileId.Identifier })
}

fn check_directory(file: &File) -> Result<()> {
    let meta = file.metadata()?;
    ensure!(meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
        "Linked or redirected paired-update directory");
    Ok(())
}


const DIR_ACCESS: u32 = FILE_READ_ATTRIBUTES.0 | FILE_LIST_DIRECTORY.0 | SYNCHRONIZE.0;
const DIR_SHARE: u32 = FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0;

fn pin_drive_root(path: &Path) -> Result<File> {
    let handle = File::options().read(true).access_mode(DIR_ACCESS).share_mode(DIR_SHARE)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path).context("Cannot pin paired-update drive root")?;
    check_directory(&handle)?;
    let mut filesystem = [0u16; 32];
    // SAFETY: live directory handle and writable fixed UTF-16 buffer.
    unsafe { GetVolumeInformationByHandleW(HANDLE(handle.as_raw_handle()), None, None, None, None, Some(&mut filesystem)) }?;
    let name = String::from_utf16_lossy(&filesystem[..filesystem.iter().position(|&c| c == 0).unwrap_or(filesystem.len())]);
    ensure!(name.eq_ignore_ascii_case("NTFS"), "Paired updates require a supported local NTFS volume");
    Ok(handle)
}

/// Pin a fixed local NTFS directory root-out without following any
/// reparse component. The source download folder and destination base use
/// the same boundary as the paired install transaction.
fn pin_absolute_tree(base:&Path)->Result<(PathBuf,BTreeMap<PathBuf,File>)>{
        let mut components = base.components();
        ensure!(matches!(components.next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
            && components.next() == Some(Component::RootDir), "Paired update requires a fixed local drive");
        for component in components {
            let Component::Normal(name) = component else { bail!("Invalid paired-update base path"); };
            nt::leaf(name)?;
        }
        let ancestors: Vec<_> = base.ancestors().collect();
        let drive = ancestors.last().context("Missing drive")?.to_path_buf();
        let name: Vec<u16> = drive.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: terminated drive root. DRIVE_FIXED = 3, not a mapped share.
        ensure!(unsafe { GetDriveTypeW(PCWSTR(name.as_ptr())) } == 3, "Paired update requires a fixed local drive");
        let mut dirs = BTreeMap::new();
        dirs.insert(drive.clone(), pin_drive_root(&drive)?);
        for path in ancestors.into_iter().rev().skip(1) {
            let parent = dirs.get(path.parent().context("Missing paired-update parent")?).context("Unpinned paired-update parent")?;
            let handle = directory_at(parent, path.file_name().context("Missing directory name")?, nt::OPEN, false)?
                .context("Missing paired-update base directory")?;
            dirs.insert(path.to_owned(), handle);
        }
    Ok((drive,dirs))
}

fn directory_at(parent: &File, name: &OsStr, mode: u32, movable: bool) -> Result<Option<File>> {
    check_directory(parent)?;
    let handle = match nt::open(parent, name, DIR_ACCESS | if movable { DELETE.0 } else { 0 }, DIR_SHARE, mode, true)? {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && mode == nt::OPEN => return Ok(None),
        Err(error) => return Err(error).context("Cannot pin paired-update directory"),
    };
    check_directory(&handle)?;
    Ok(Some(handle))
}

fn lock(parent: &File, name: &OsStr) -> Result<File> {
    check_directory(parent)?;
    let file = nt::open(parent, name, (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0, 0, nt::OPEN_IF, false)?
        .context("Paired update is busy or the lock cannot be opened")?;
    file_id(&file)?;
    file.try_lock().map_err(|error| anyhow!("Paired update is busy: {error}"))?;
    Ok(file)
}

/// Re-open read attributes only through the exact pinned parent. NTFS
/// permits this identity query even against an existing deny-share lock;
/// a data-read open must still fail specifically with sharing violation.
fn inherited_lock(parent:&File, name:&OsStr, file:File) -> Result<File> {
    check_directory(parent)?;
    let share = (FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0;
    let attributes = nt::open(parent,name,FILE_READ_ATTRIBUTES.0|SYNCHRONIZE.0,share,nt::OPEN,false)??;
    ensure!(file_id(&attributes)? == file_id(&file)?, "Inherited paired-update lease has wrong file identity");
    drop(attributes);
    let data = nt::open(parent,name,FILE_GENERIC_READ.0,share,nt::OPEN,false)?;
    ensure!(data.is_err_and(|err|err.raw_os_error()==Some(32)), "Inherited paired-update lease is not exclusively deny-share");
    Ok(file)
}
fn acquire_or_adopt(parent:&File,name:&OsStr,inherited:Option<File>) -> Result<File> {
    match inherited { Some(file)=>inherited_lock(parent,name,file), None=>lock(parent,name) }
}
fn directory_names(handle:&File,limit:usize)->Result<Vec<OsString>>{
        check_directory(handle)?;
        let mut names = Vec::new();
        let mut class = FileIdBothDirectoryRestartInfo;
        let mut storage = vec![0u64; 8192];
        let capacity = storage.len() * size_of::<u64>();
        let name_offset = std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
        loop {
            storage.fill(0);
            // SAFETY: live LIST_DIRECTORY handle and aligned writable buffer.
            let result = unsafe { GetFileInformationByHandleEx(HANDLE(handle.as_raw_handle()), class,
                storage.as_mut_ptr().cast(), capacity as u32) };
            if let Err(error) = result {
                if error.code() == windows::core::HRESULT::from_win32(ERROR_NO_MORE_FILES.0) { break; }
                return Err(error.into());
            }
            class = FileIdBothDirectoryInfo;
            let mut at = 0usize;
            loop {
                ensure!(at % size_of::<u64>() == 0 && capacity - at >= size_of::<FILE_ID_BOTH_DIR_INFO>(),
                    "Invalid directory enumeration record");
                // SAFETY: aligned full initialized header fits in buffer.
                let entry = unsafe { &*storage.as_ptr().cast::<u8>().add(at).cast::<FILE_ID_BOTH_DIR_INFO>() };
                let len = entry.FileNameLength as usize;
                ensure!(len > 0 && len % 2 == 0 && len <= 510 && name_offset + len <= capacity - at,
                    "Invalid paired-update directory entry");
                // SAFETY: initialized UTF-16 name lies fully in aligned buffer.
                let wide = unsafe { std::slice::from_raw_parts(storage.as_ptr().cast::<u8>().add(at + name_offset).cast::<u16>(), len / 2) };
                let name = OsString::from_wide(wide);
                if name != "." && name != ".." {
                    ensure!(names.len() < limit, "Unexpected entries in paired-update directory");
                    names.push(name);
                }
                if entry.NextEntryOffset == 0 { break; }
                let next = entry.NextEntryOffset as usize;
                ensure!(next >= name_offset + len && next < capacity - at, "Invalid directory enumeration offset");
                at += next;
            }
        }
        check_directory(handle)?;
        names.sort();
        Ok(names)
}

pub(in crate::updater) struct LeaseBundle {
    pub(in crate::updater) install: File,
    pub(in crate::updater) update: File,
    pub(in crate::updater) session: File,
}
pub(in crate::updater) struct Layout {
    base: PathBuf,
    drive: PathBuf,
    pub(in crate::updater) install: PathBuf,
    pub(in crate::updater) active: PathBuf,
    dirs: BTreeMap<PathBuf, File>,
    leases: LeaseBundle,
}

impl Layout {
    pub(super) fn open(base: &Path, prepare: bool, create_install: bool) -> Result<Self> {
        Self::open_inner(base,prepare,create_install,None)
    }
    pub(super) fn adopt(base:&Path,leases:LeaseBundle)->Result<Self> {
        Self::open_inner(base,false,false,Some(leases))
    }
    fn open_inner(base: &Path, prepare: bool, create_install: bool, inherited:Option<LeaseBundle>) -> Result<Self> {
        let (install_inherited, update_inherited, session_inherited) = match inherited {
            Some(LeaseBundle{install,update,session}) => (Some(install),Some(update),Some(session)),
            None => (None,None,None),
        };
        let (drive,mut dirs)=pin_absolute_tree(base)?;
        let install = base.join("install");
        let install_handle = directory_at(&dirs[base], OsStr::new("install"),
            if prepare && create_install { nt::OPEN_IF } else { nt::OPEN }, false)?
            .context("Missing paired-update installation")?;
        let install_lock = acquire_or_adopt(&install_handle, OsStr::new(".vodka-install.lock"), install_inherited)?;
        dirs.insert(install.clone(), install_handle);
        let updates = base.join("updates");
        let version = updates.join("v1");
        for path in [&updates, &version] {
            let parent = &dirs[path.parent().context("Missing updates parent")?];
            let handle = directory_at(parent, path.file_name().context("Missing updates name")?,
                if prepare { nt::OPEN_IF } else { nt::OPEN }, false)?.context("Missing paired-update directory")?;
            dirs.insert(path.clone(), handle);
        }
        let update_lock = acquire_or_adopt(&dirs[&version], OsStr::new("update.lock"), update_inherited)?;
        let instance = base.join("instance");
        let session_dir = directory_at(&dirs[base], OsStr::new("instance"),
            if prepare { nt::OPEN_IF } else { nt::OPEN }, false)?.context("Missing paired-update session directory")?;
        let session_lock = acquire_or_adopt(&session_dir, OsStr::new("running.lock"), session_inherited)?;
        dirs.insert(instance,session_dir);
        let active = version.join("active");
        let mut layout = Self { base: base.to_owned(), drive, install, active, dirs,
            leases:LeaseBundle{install:install_lock,update:update_lock,session:session_lock} };
        if prepare {
            ensure!(!layout.directory(&layout.active.clone(), false)?, "An existing paired-update transaction must be reconciled before preparing another");
        } else {
            layout.transaction_dirs(false)?;
        }
        Ok(layout)
    }

    /// Consume all directory pins for transfer, but return the exact three
    /// open no-share lock objects. Their duplicates remain exclusive during
    /// the parent/worker gap even after process-owned LockFileEx locks end.
    pub(super) fn into_leases(self)->LeaseBundle { self.leases }

    pub(super) fn reacquire_after_parent_exit(&self)->Result<()> {
        for lock in [&self.leases.install,&self.leases.update,&self.leases.session] {
            lock.try_lock().map_err(|error|anyhow!("Cannot reacquire inherited paired-update byte lock: {error}"))?;
        }
        Ok(())
    }

    /// Stage outside the startup gate. Any ordinary interrupted preparation
    /// leaves only a retained orphan here, never a partially published active
    /// transaction that prevents the old signed installation from starting.
    pub(super) fn begin_preparing(&mut self,txid:&str)->Result<()> {
        ensure!(txid.len()==32 && txid.bytes().all(|c|c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
            "Invalid paired-update preparation identity");
        let final_path=self.base.join("updates/v1/active");
        ensure!(self.active==final_path && !self.directory(&final_path,false)?,
            "An active paired update must be reconciled before preparing another");
        let parent=self.base.join("updates/v1/preparing");
        ensure!(self.directory(&parent,true)?,"Cannot create preparation directory");
        let staging=parent.join(txid);
        let handle=directory_at(&self.dirs[&parent],OsStr::new(txid),nt::CREATE,true)?
            .context("Cannot create uniquely owned preparation")?;
        self.active=staging.clone();
        self.dirs.insert(staging,handle);
        self.transaction_dirs(true)
    }

    /// Called only after durable PREPARED. Windows requires all staging
    /// descendants closed for the exact directory rename. No replacement,
    /// deleting, path-based fallback or orphan cleanup.
    pub(super) fn publish_prepared(&mut self,txid:&str)->Result<()> {
        let staged=self.base.join("updates/v1/preparing").join(txid);
        let active=self.base.join("updates/v1/active");
        ensure!(self.active==staged,"Preparation directory differs from transaction identity");
        self.recheck()?;
        self.dirs.retain(|path,_|path==&staged || !path.starts_with(&staged));
        let source=self.dirs.get(&staged).context("Missing exact preparation directory handle")?;
        let parent=self.parent_pin(&active)?;
        check_directory(source)?;
        nt::rename(source,parent,OsStr::new("active"))?;
        let pin=self.dirs.remove(&staged).context("Missing published preparation handle")?;
        self.dirs.insert(active.clone(),pin);
        self.active=active;
        self.transaction_dirs(false)
    }

    #[cfg(test)]
    pub(super) fn begin_active(&mut self) -> Result<()> {
        self.recheck()?;
        let handle = directory_at(self.parent_pin(&self.active)?, OsStr::new("active"), nt::CREATE, true)?
            .context("Cannot create paired-update active transaction")?;
        self.dirs.insert(self.active.clone(), handle);
        self.transaction_dirs(true)
    }

    fn transaction_dirs(&mut self, create: bool) -> Result<()> {
        for path in [self.active.clone(), self.active.join("stage"), self.active.join("backup"), self.active.join("quarantine")] {
            ensure!(self.directory(&path, create)?, "Missing paired-update transaction directory");
        }
        Ok(())
    }

    pub(in crate::updater) fn base(&self) -> &Path { &self.base }

    pub(super) fn recheck(&self) -> Result<()> {
        for handle in self.dirs.values() { check_directory(handle)?; }
        Ok(())
    }

    fn below_root(&self, path: &Path) -> Result<()> {
        ensure!(path.is_absolute(), "Paired update requires an absolute path");
        let rel = path.strip_prefix(&self.base).context("Paired update path outside root")?;
        for part in rel.components() {
            let Component::Normal(name) = part else { bail!("Ambiguous paired-update path"); };
            nt::leaf(name)?;
        }
        Ok(())
    }
    fn parent_pin(&self, path: &Path) -> Result<&File> {
        self.below_root(path)?;
        let parent = path.parent().context("Missing paired-update parent")?;
        let handle = self.dirs.get(parent).context("Paired-update parent is not pinned")?;
        check_directory(handle)?;
        Ok(handle)
    }

    /// Root-out pin of an exact directory, even if another writer races an
    /// open/create. No path-based metadata or creation after pinning drive.
    pub(in crate::updater) fn directory(&mut self, path: &Path, create: bool) -> Result<bool> {
        self.below_root(path)?;
        if let Some(handle) = self.dirs.get(path) {
            check_directory(handle)?;
            return Ok(true);
        }
        if !self.directory(path.parent().context("Missing paired-update parent")?, create)? { return Ok(false); }
        let parent = self.parent_pin(path)?;
        let Some(handle) = directory_at(parent, path.file_name().context("Missing paired-update directory name")?,
            if create { nt::OPEN_IF } else { nt::OPEN }, path == self.active)? else { return Ok(false); };
        self.dirs.insert(path.to_owned(), handle);
        Ok(true)
    }

    /// EmptyPrevious never adopts an unreceipted occupied install. The
    /// fixed, EMPTY signed release parent skeleton is allowed because a
    /// previous fresh rollback deliberately retains empty directories.
    /// Exact names only; relative no-follow directory opens reject files,
    /// junctions, extras and occupied directories under the actual leases.
    pub(super) fn empty_install_skeleton(&mut self)->Result<()> {
        let install=self.install.clone();
        let names=self.entries(&install,3)?;
        ensure!(names.iter().any(|n|n==".vodka-install.lock")
            && names.iter().all(|n|n==".vodka-install.lock" || n=="licenses" || n=="shader-replace"),
            "Fresh Rebirth install is occupied without a signed receipt; preserve it and migrate explicitly");
        let licenses=install.join("licenses");
        if names.iter().any(|n|n=="licenses"){
            ensure!(self.directory(&licenses,false)? && self.entries(&licenses,1)?.is_empty(),
                "Fresh Rebirth license directory is occupied");
        }
        let shaders=install.join("shader-replace");
        if names.iter().any(|n|n=="shader-replace"){
            ensure!(self.directory(&shaders,false)?,"Invalid fresh shader directory");
            let entries=self.entries(&shaders,1)?;
            ensure!(entries.iter().all(|n|n=="nvidia-od"),"Fresh Rebirth shader directory is occupied");
            if !entries.is_empty(){
                let od=shaders.join("nvidia-od");
                ensure!(self.directory(&od,false)? && self.entries(&od,1)?.is_empty(),"Fresh NVIDIA replacement directory is occupied");
            }
        }
        Ok(())
    }

    pub(super) fn member_parent(&mut self, path: &Path, create: bool) -> Result<bool> {
        ensure!(path.starts_with(&self.install), "Paired update member outside install");
        self.directory(path.parent().context("Missing member parent")?, create)
    }

    pub(in crate::updater) fn open_file(&self,path:&Path)->Result<Option<HeldFile>> {self.open_member(path,true)}
    pub(super) fn open_read_file(&self,path:&Path)->Result<Option<HeldFile>> {self.open_member(path,false)}
    fn open_member(&self, path: &Path, movable:bool) -> Result<Option<HeldFile>> {
        let parent = self.parent_pin(path)?;
        let file = match nt::open(parent, path.file_name().context("Missing member name")?,
            FILE_GENERIC_READ.0|if movable{DELETE.0}else{0}, FILE_SHARE_READ.0, nt::OPEN, false)? {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).with_context(|| format!("Cannot pin {}", path.display())),
        };
        let id = file_id(&file)?;
        Ok(Some(HeldFile { file, path: path.to_owned(), id }))
    }

    /// Read-only pin for CreateProcess. Opening with DELETE access is not
    /// needed here; deny WRITE/DELETE sharing while comparing the exact
    /// recorded NTFS identity and authenticated executable bytes.
    pub(super) fn pin_launch(&self,path:&Path,expected:&FileId,digest:&FileDigest)->Result<HeldFile>{
        let parent=self.parent_pin(path)?;
        let file=nt::open(parent,path.file_name().context("Missing candidate executable name")?,
            FILE_GENERIC_READ.0,FILE_SHARE_READ.0,nt::OPEN,false)??;
        let id=file_id(&file)?;
        ensure!(&id==expected,"Candidate executable identity changed before spawn");
        let mut held=HeldFile{file,path:path.to_owned(),id};
        held.verify(digest)?;
        Ok(held)
    }

    pub(in crate::updater) fn create_file(&self, path: &Path, bytes: &[u8]) -> Result<HeldFile> {
        let parent = self.parent_pin(path)?;
        let mut file = nt::open(parent, path.file_name().context("Missing member name")?,
            (FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE).0, FILE_SHARE_READ.0, nt::CREATE, false)??;
        let id = file_id(&file)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(HeldFile { file, path: path.to_owned(), id })
    }

    pub(in crate::updater) fn read_blob(&self, path: &Path, limit: u64) -> Result<Vec<u8>> {
        self.open_file(path)?.context("Missing paired-update evidence")?.read_bounded(limit)
    }

    pub(super) fn journal_file(&self, path: &Path, create: bool) -> Result<File> {
        let parent = self.parent_pin(path)?;
        let file = nt::open(parent, path.file_name().context("Missing journal name")?,
            (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0, FILE_SHARE_READ.0,
            if create { nt::CREATE } else { nt::OPEN }, false)??;
        file_id(&file)?;
        Ok(file)
    }

    /// Names only, via the exact pinned directory HANDLE. Never enumerate
    /// through an absolute path or adopt unknown names as owned content.
    pub(in crate::updater) fn entries(&self, path: &Path, limit: usize) -> Result<Vec<OsString>> {
        self.below_root(path)?;
        let handle = self.dirs.get(path).context("Unpinned paired-update directory")?;
        directory_names(handle,limit)
    }

    /// Only Engine calls this after terminal receipt and installed inventory
    /// revalidation. The entire owned active transaction is retained; no
    /// recursive cleanup, and an existing archive is never replaced.
    pub(super) fn archive_active(&mut self, txid: &str) -> Result<PathBuf> {
        ensure!(txid.len() == 32 && txid.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
            "Invalid paired-update archive identity");
        let archive = self.active.parent().context("Missing updates directory")?.join("archive");
        ensure!(self.directory(&archive, true)?, "Cannot create paired-update archive directory");
        self.recheck()?;
        // Windows directory rename forbids any open descendant handle,
        // even if that child allowed DELETE sharing. Engine has closed its
        // journal and old/staged payload pins; release only our directory
        // descendants, never the exact movable active directory or leases.
        self.dirs.retain(|path, _| path == &self.active || !path.starts_with(&self.active));
        let active = self.dirs.get(&self.active).context("Missing exact active transaction handle")?;
        let parent = self.dirs.get(&archive).context("Missing pinned archive directory")?;
        check_directory(active)?;
        check_directory(parent)?;
        let deadline=std::time::Instant::now()+Duration::from_secs(2);
        loop{
            match nt::rename(active,parent,OsStr::new(txid)){
                Ok(())=>break,
                Err(error) if error.downcast_ref::<std::io::Error>().is_some_and(|e|matches!(e.raw_os_error(),Some(5|32)))
                    && std::time::Instant::now()<deadline=>{
                    // WebView descendants may briefly retain profile files.
                    // Retry the same pinned no-replace move only; no delete,
                    // process termination or relocation of an unknown file.
                    std::thread::sleep(Duration::from_millis(50));
                    check_directory(active)?;check_directory(parent)?;
                }
                Err(error)=>return Err(error),
            }
        }
        Ok(archive.join(txid))
    }

    pub(super) fn available(&self, required: u64) -> Result<()> {
        let path: Vec<u16> = self.drive.as_os_str().encode_wide().chain([0]).collect();
        let mut available = 0u64;
        // SAFETY: terminated fixed drive path and writable output u64.
        unsafe { GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut available), None, None) }?;
        ensure!(available >= required, "Insufficient free space for paired update staging");
        Ok(())
    }
}

use crate::updater::signed_helper::{self,HELPER_NAME,HELPER_MANIFEST,HELPER_SIGNATURE,HELPER_LIMIT,HELPER_MANIFEST_LIMIT};

/// Exact independently authenticated bootstrap bytes and held source file
/// identities. Construction is possible only through the signed verifier.
pub(in crate::updater) struct HelperBundle {
    pub(in crate::updater) path:PathBuf,
    pub(in crate::updater) tag:String,
    pub(in crate::updater) digest:String,
    pub(in crate::updater) raw:Vec<u8>,
    pub(in crate::updater) sig:Vec<u8>,
    pub(in crate::updater) exe:Vec<u8>,
    _pins:Vec<File>,
}
fn helper_names()->Vec<OsString>{
    let mut names=vec![OsString::from(HELPER_NAME),OsString::from(HELPER_MANIFEST),OsString::from(HELPER_SIGNATURE)];
    names.sort();names
}
fn immutable_helper_file(parent:&File,name:&str,limit:u64)->Result<(Vec<u8>,File)>{
    check_directory(parent)?;
    let mut file=nt::open(parent,OsStr::new(name),FILE_GENERIC_READ.0,FILE_SHARE_READ.0,nt::OPEN,false)??;
    let id=file_id(&file)?;
    let len=file.metadata()?.len();
    ensure!(len<=limit,"Signed helper member exceeds its size limit");
    let mut bytes=Vec::new();
    (&mut file).take(limit+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64==len && file_id(&file)?==id,"Signed helper member identity changed");
    Ok((bytes,file))
}
pub(in crate::updater) fn open_helper_bundle(folder:&Path,key:&[u8;32],exact:bool)->Result<HelperBundle>{
    let (_,dirs)=pin_absolute_tree(folder)?;
    let parent=&dirs[folder];
    if exact { ensure!(directory_names(parent,3)?==helper_names(),"Unexpected member in fixed bootstrap helper directory"); }
    // Download folder may contain unrelated downloads; read only the three
    // exact signed names, no discovery or copying extra files.
    let (raw,raw_pin)=immutable_helper_file(parent,HELPER_MANIFEST,HELPER_MANIFEST_LIMIT)?;
    let (sig,sig_pin)=immutable_helper_file(parent,HELPER_SIGNATURE,SIGNATURE_LEN)?;
    let descriptor=signed_helper::verify_descriptor(&raw,&sig,key,None,None)?;
    let (exe,exe_pin)=immutable_helper_file(parent,HELPER_NAME,HELPER_LIMIT)?;
    descriptor.verify_bytes(&exe)?;
    let tag=descriptor.tag().to_owned();
    let digest=descriptor.digest().to_owned();
    let mut pins:Vec<_>=dirs.into_values().collect();
    pins.extend([raw_pin,sig_pin,exe_pin]);
    Ok(HelperBundle{path:folder.join(HELPER_NAME),tag,digest,raw,sig,exe,_pins:pins})
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub(in crate::updater) enum ProvisionPoint { StageCreated,File(&'static str),BeforePublish,AfterPublish }
pub(in crate::updater) struct Provisioned { pub(in crate::updater) bundle:HelperBundle, pub(in crate::updater) installed:bool }
pub(in crate::updater) fn provision_helper(source:&HelperBundle,base:&Path,key:&[u8;32],consented:bool,
    mut hook:impl FnMut(ProvisionPoint)->Result<()>)->Result<Provisioned>{
    ensure!(consented,"Bootstrap helper installation was not confirmed");
    // Source is already authenticated and pinned. No mutable data or
    // caller-supplied absolute path is copied into the paired installation.
    let base_parent=base.parent().context("Missing Rebirth user data parent")?;
    let (_,mut dirs)=pin_absolute_tree(base_parent)?;
    let mut parent=base_parent.to_owned();
    // Only one known caller-derived base leaf and these fixed coordination
    // components may be created. No original core/config/saves/mods/cache.
    for path in [base.to_owned(),base.join("updates"),base.join("updates/bootstrap")] {
        let child=directory_at(&dirs[&parent],path.file_name().context("Missing bootstrap directory name")?,nt::OPEN_IF,false)?
            .context("Cannot create bootstrap helper directory")?;
        dirs.insert(path.clone(),child);
        parent=path;
    }
    let bootstrap=base.join("updates/bootstrap");
    let folder=base.join("updates/bootstrap/v1");
    let root=&dirs[&bootstrap];
    let _lock=lock(root,OsStr::new("provision.lock"))?;
    if let Some(existing)=directory_at(root,OsStr::new("v1"),nt::OPEN,false)? {
        drop(existing);
        // Existing valid, independently signed protocol helper may be reused
        // after caller consent. Never overwrite a valid or unknown bundle.
        let bundle=open_helper_bundle(&folder,key,true)?;
        return Ok(Provisioned{bundle,installed:false});
    }
    let mut nonce=[0u8;16];
    SystemRandom::new().fill(&mut nonce).map_err(|_|anyhow!("Cannot create bootstrap preparation identity"))?;
    ensure!(nonce!=[0;16],"Invalid bootstrap preparation identity");
    let leaf=format!("preparing-{}",nonce.iter().map(|b|format!("{b:02x}")).collect::<String>());
    let staging=directory_at(root,OsStr::new(&leaf),nt::CREATE,true)?.context("Cannot create bootstrap preparation")?;
    hook(ProvisionPoint::StageCreated)?;
    let mut files=Vec::with_capacity(3);
    for (name,bytes) in [(HELPER_NAME,source.exe.as_slice()),(HELPER_MANIFEST,source.raw.as_slice()),
        (HELPER_SIGNATURE,source.sig.as_slice())] {
        let mut file=nt::open(&staging,OsStr::new(name),(FILE_GENERIC_READ|FILE_GENERIC_WRITE|DELETE).0,
            FILE_SHARE_READ.0,nt::CREATE,false)??;
        let id=file_id(&file)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        file.seek(SeekFrom::Start(0))?;
        let mut check=[0u8;65536];
        for chunk in bytes.chunks(check.len()){
            file.read_exact(&mut check[..chunk.len()])?;
            ensure!(&check[..chunk.len()]==chunk,"Staged bootstrap bytes differ from authenticated source");
        }
        ensure!(file.metadata()?.len()==bytes.len() as u64 && file_id(&file)?==id,"Staged bootstrap identity changed");
        files.push(file);
        hook(ProvisionPoint::File(name))?;
    }
    ensure!(directory_names(&staging,3)?==helper_names(),"Unexpected bootstrap preparation member");
    hook(ProvisionPoint::BeforePublish)?;
    drop(files); // NTFS directory move requires descendant handles closed
    check_directory(&staging)?;check_directory(root)?;
    nt::rename(&staging,root,OsStr::new("v1"))?;
    drop(staging);
    hook(ProvisionPoint::AfterPublish)?;
    // Re-authenticate the exact now-published fixed trio, and retain its
    // execution pin from this point until the stable child is created.
    let bundle=open_helper_bundle(&folder,key,true)?;
    ensure!(bundle.digest==source.digest,"Published helper differs from verified source");
    Ok(Provisioned{bundle,installed:true})
}

pub(in crate::updater) struct HeldFile {
    file: File,
    path: PathBuf,
    pub(super) id: FileId,
}

impl HeldFile {
    pub(super) fn recheck(&self) -> Result<()> {
        // This exact open has denied WRITE and DELETE sharing throughout.
        // Do not reopen or use a pathname to verify the object's identity.
        ensure!(file_id(&self.file)? == self.id, "Paired-update file identity changed");
        Ok(())
    }

    pub(super) fn verify(&mut self, digest: &FileDigest) -> Result<()> {
        self.recheck()?;
        ensure!(self.file.metadata()?.len() == digest.size, "Paired-update member size mismatch: {}", digest.path);
        self.file.seek(SeekFrom::Start(0))?;
        let mut hash = Sha256::new();
        let count = std::io::copy(&mut (&mut self.file).take(digest.size + 1), &mut hash)?;
        ensure!(count == digest.size && format!("{:x}", hash.finalize()) == digest.sha256,
            "Paired-update member hash mismatch: {}", digest.path);
        Ok(())
    }

    pub(super) fn verified_bytes(&mut self, digest: &FileDigest) -> Result<Vec<u8>> {
        let bytes = self.read_bounded(digest.size)?;
        ensure!(bytes.len() as u64 == digest.size && format!("{:x}", Sha256::digest(&bytes)) == digest.sha256,
            "Paired-update member hash mismatch: {}", digest.path);
        Ok(bytes)
    }

    pub(in crate::updater) fn read_bounded(&mut self, limit: u64) -> Result<Vec<u8>> {
        self.recheck()?;
        let len = self.file.metadata()?.len();
        ensure!(len <= limit, "Paired-update evidence exceeds size limit");
        self.file.seek(SeekFrom::Start(0))?;
        let mut bytes = Vec::new();
        (&mut self.file).take(limit.checked_add(1).context("Paired-update limit overflow")?).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == len, "Paired-update evidence changed");
        self.recheck()?;
        Ok(bytes)
    }

    pub(super) fn movable(&self) -> Result<()> {
        self.recheck()?;
        ensure!(!self.file.metadata()?.permissions().readonly(), "Read-only paired-update file");
        Ok(())
    }

    pub(in crate::updater) fn move_to(&mut self, layout: &Layout, destination: &Path) -> Result<()> {
        self.move_to_with(layout, destination, || Ok(()))
    }

    fn move_to_with(&mut self, layout: &Layout, destination: &Path, before_rename: impl FnOnce() -> Result<()>) -> Result<()> {
        layout.recheck()?;
        layout.parent_pin(&self.path)?;
        let parent = layout.parent_pin(destination)?;
        let name = destination.file_name().context("Missing paired-update destination name")?;
        self.movable()?;
        before_rename()?;
        // The kernel resolves the leaf against this exact pinned directory,
        // even if a writer changed its reparse attributes after the check.
        nt::rename(&self.file, parent, name)?;
        self.path = destination.to_owned();
        Ok(())
    }
}

#[cfg(test)]
mod relative_tests {
    use super::*;
    use windows::Win32::System::{IO::DeviceIoControl, Ioctl::{FSCTL_SET_REPARSE_POINT, FSCTL_DELETE_REPARSE_POINT}};

    // A fixture-only in-place junction, not a rename/symlink substitution.
    // A correctly root-relative kernel operation must not traverse it.
    fn junction(file: &File, target: &Path, set: bool) -> Result<()> {
        let mut bytes = Vec::new();
        let tag = 0xa0000003u32; // IO_REPARSE_TAG_MOUNT_POINT
        bytes.extend(tag.to_le_bytes());
        if set {
            let substitute = format!(r"\??\{}", target.display());
            let sub: Vec<u8> = substitute.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let print: Vec<u8> = target.as_os_str().encode_wide().flat_map(u16::to_le_bytes).collect();
            bytes.extend(u16::try_from(sub.len() + print.len() + 12)?.to_le_bytes());
            bytes.extend(0u16.to_le_bytes());
            bytes.extend(0u16.to_le_bytes());
            bytes.extend(u16::try_from(sub.len())?.to_le_bytes());
            bytes.extend(u16::try_from(sub.len() + 2)?.to_le_bytes());
            bytes.extend(u16::try_from(print.len())?.to_le_bytes());
            bytes.extend(sub); bytes.extend([0,0]); bytes.extend(print); bytes.extend([0,0]);
        } else { bytes.extend([0u8;4]); }
        let mut returned = 0u32;
        // SAFETY: initialized bounded input and no output buffer; exact
        // synthetic junction handle, opened without following a reparse.
        unsafe { DeviceIoControl(HANDLE(file.as_raw_handle()),
            if set { FSCTL_SET_REPARSE_POINT } else { FSCTL_DELETE_REPARSE_POINT },
            Some(bytes.as_ptr().cast()), u32::try_from(bytes.len())?, None, 0, Some(&mut returned), None) }?;
        Ok(())
    }

    #[test]
    fn phase_c_relative_rename_refuses_in_place_junction_between_check_and_move() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("rebirth");
        fs::create_dir_all(base.join("install")).unwrap();
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        let mut layout = Layout::open(&base, true, false).unwrap();
        layout.begin_active().unwrap();
        let parent = layout.install.join("empty");
        assert!(layout.directory(&parent, true).unwrap());
        let writer = File::options().write(true)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(&parent).unwrap();
        let stage = layout.active.join("stage/fixture.bin");
        let mut file = layout.create_file(&stage, b"fixture signed bytes").unwrap();
        let destination = parent.join("candidate.bin");
        let result = file.move_to_with(&layout, &destination, || junction(&writer, &outside, true));
        // Always remove the synthetic junction before inspecting/closing.
        junction(&writer, &outside, false).unwrap();
        assert!(result.is_err(), "absolute rename followed a reparse after the check");
        assert!(!outside.join("candidate.bin").exists(), "candidate escaped pinned directory");
        assert!(stage.exists());
        assert!(!destination.exists());
    }
    #[test]
    fn phase_c_relative_creation_refuses_in_place_junction_and_ambiguous_leaf() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("rebirth");
        fs::create_dir_all(base.join("install")).unwrap();
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        let mut layout = Layout::open(&base, true, false).unwrap();
        let parent = layout.install.join("empty");
        assert!(layout.directory(&parent, true).unwrap());
        let exact = &layout.dirs[&parent];
        let writer = File::options().write(true)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(&parent).unwrap();
        junction(&writer, &outside, true).unwrap();
        let result = nt::open(exact, OsStr::new("candidate.bin"), (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
            FILE_SHARE_READ.0, nt::CREATE, false).unwrap();
        junction(&writer, &outside, false).unwrap();
        assert!(result.is_err(), "kernel relative creation traversed the junction");
        assert!(!outside.join("candidate.bin").exists());
        assert!(layout.entries(&parent, 2).unwrap().is_empty());
        for name in ["..", ".", "file:stream", "some/file", r"some\file", "NUL", "COM1.txt", "x."] {
            assert!(nt::leaf(OsStr::new(name)).is_err(), "{name}");
        }
        // This exact pinned parent allows a non-replace creation after the
        // synthetic junction is removed, proving we did not ban normal I/O.
        layout.create_file(&parent.join("candidate.bin"), b"fixture").unwrap();
        assert_eq!(layout.entries(&parent, 1).unwrap(), [OsString::from("candidate.bin")]);
        assert!(layout.create_file(&parent.join("candidate.bin"), b"unowned overwrite").is_err());
        assert_eq!(layout.read_blob(&parent.join("candidate.bin"), 64).unwrap(), b"fixture");
    }

}
