use std::{
    ffi::OsString,
    fs::File,
    io::{Read, Write},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};

use crate::{quick_play::ARG, shortcut::Entry};
#[cfg(test)]
use ::windows::Win32::System::Com::STGM_READ;
use ::windows::{
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
            FILE_SHARE_READ, FileDispositionInfo, SetFileInformationByHandle,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize, IPersistFile, IPersistStream, STREAM_SEEK_SET,
        },
        UI::{
            Shell::{
                FOLDERID_Desktop, IShellLinkDataList, IShellLinkW, KF_FLAG_DEFAULT,
                SHCreateMemStream, SHGetKnownFolderPath, SLDF_RUNAS_USER, ShellLink,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::{HSTRING, Interface, PWSTR},
};
use anyhow::{Context, Result, ensure};

pub(crate) const NAME: &str = "Vodka Rebirth.lnk";
pub(crate) const ALTERNATE: Option<&str> = Some("Vodka Rebirth (quick play).lnk");
const PLAY: &str = "Play Vodka Rebirth";

fn with_link<T>(action: impl FnOnce(&IShellLinkW, &IPersistFile) -> Result<T>) -> Result<T> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: every successful CoInitializeEx, including S_FALSE, needs a matching call.
            unsafe { CoUninitialize() }
        }
    }
    // SAFETY: all interfaces stay on this thread and drop before the apartment.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let _apartment = Apartment;
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)? };
    let file = link.cast()?;
    action(&link, &file)
}

fn string(buf: &[u16]) -> OsString {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..len])
}

pub(crate) fn inspect(path: &Path, exe: &Path) -> Result<Option<Entry>> {
    inspect_file(&File::open(path)?, exe)
}

fn inspect_file(file: &File, exe: &Path) -> Result<Option<Entry>> {
    // Parse the exact handle we will mark for deletion. Never reopen the
    // desktop name through COM, and bound reads of unrelated desktop files.
    const LIMIT: u64 = 1024 * 1024;
    let mut data = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut data)?;
    if data.is_empty() || data.len() as u64 > LIMIT {
        return Ok(None);
    }
    with_link(|link, _| {
        let mut target = [0; 32768];
        let mut args = [0; 256];
        let mut description = [0; 256];
        // SAFETY: the buffers live through each call. Do not resolve or execute the target.
        unsafe {
            let stream = SHCreateMemStream(Some(&data)).context("Reading the desktop shortcut")?;
            if link.cast::<IPersistStream>()?.Load(&stream).is_err() {
                return Ok(None);
            }
            link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
            link.GetArguments(&mut args)?;
            link.GetDescription(&mut description)?;
        }
        if Path::new(&string(&target)) != exe {
            return Ok(None);
        }
        let args = string(&args);
        let description = string(&description);
        if args.is_empty() {
            return Ok(Some(Entry::Launcher));
        }
        if args != ARG || description != PLAY {
            return Ok(None);
        }
        let mut folder = [0; 32768];
        let mut icon = [0; 32768];
        let mut index = -1;
        // SAFETY: read only the loaded link, with live output buffers.
        unsafe {
            link.GetWorkingDirectory(&mut folder)?;
            link.GetIconLocation(&mut icon, &mut index)?;
            let flags = link.cast::<IShellLinkDataList>()?.GetFlags()?;
            Ok((Path::new(&string(&icon)) == exe
                && index == 0
                && Some(Path::new(&string(&folder))) == exe.parent()
                && link.GetHotkey()? == 0
                && link.GetShowCmd()? == SW_SHOWNORMAL
                && flags & SLDF_RUNAS_USER.0 as u32 == 0)
                .then_some(Entry::QuickPlay))
        }
    })
}

pub(crate) fn remove(
    path: &Path,
    exe: &Path,
    original: &same_file::Handle,
    before_delete: impl FnOnce(),
) -> Result<()> {
    // Pin the actual entry against writes and renames. A replacement never
    // needs moving back, even when it has read-only attributes or hard links.
    let file = File::options()
        .access_mode((DELETE | FILE_GENERIC_READ).0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .context("Opening the desktop shortcut for removal")?;
    let pinned = same_file::Handle::from_file(file)?;
    ensure!(
        &pinned == original
            && pinned.as_file().metadata()?.is_file()
            && inspect_file(pinned.as_file(), exe)? == Some(Entry::QuickPlay),
        "The desktop shortcut changed. The file was kept."
    );
    before_delete();
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the handle and disposition remain valid through this call.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(pinned.as_file().as_raw_handle()),
            FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(),
            std::mem::size_of_val(&disposition) as u32,
        )
    }
    .context("Removing the desktop shortcut")
}

pub(crate) fn write(path: &Path, exe: &Path, entry: Entry) -> Result<()> {
    with_link(|link, file| {
        configure_link(link, exe, entry)?;
        // SAFETY: the path is an owned, NUL-terminated string.
        unsafe { file.Save(&HSTRING::from(path), true)?; }
        Ok(())
    })
}

fn configure_link(link: &IShellLinkW, exe: &Path, entry: Entry) -> Result<()> {
    let dir = HSTRING::from(exe.parent().context("Missing launcher directory")?);
    let target = HSTRING::from(exe);
    // SAFETY: all inputs are owned, NUL-terminated UTF-16 strings.
    unsafe {
        link.SetPath(&target)?;
        link.SetWorkingDirectory(&dir)?;
        link.SetIconLocation(&target, 0)?;
        if entry != Entry::Launcher {
            link.SetArguments(&HSTRING::from(ARG))?;
            link.SetDescription(&HSTRING::from(PLAY))?;
        }
    }
    Ok(())
}

pub(crate) fn create_new(path: &Path, exe: &Path) -> Result<()> {
    create_new_entry(path, exe, Entry::QuickPlay)
}

pub(crate) fn create_new_launcher(path: &Path, exe: &Path) -> Result<()> {
    create_new_entry(path, exe, Entry::Launcher)
}

fn create_new_entry(path: &Path, exe: &Path, entry: Entry) -> Result<()> {
    // Serialize before creating the desktop file. COM must never open a
    // writable pathname that a concurrent replacement could redirect.
    let bytes = with_link(|link, _| {
        configure_link(link, exe, entry)?;
        const LIMIT: usize = 1024 * 1024;
        let mut bytes = vec![0u8; LIMIT + 1];
        let mut count = 0u32;
        // SAFETY: the in-memory stream and output buffer remain valid.
        unsafe {
            let stream = SHCreateMemStream(None).context("Preparing the desktop shortcut")?;
            link.cast::<IPersistStream>()?.Save(&stream, true)?;
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            stream.Read(bytes.as_mut_ptr().cast(), bytes.len() as u32, Some(&mut count)).ok()?;
        }
        ensure!((1..=LIMIT).contains(&(count as usize)), "Unexpected desktop shortcut size");
        bytes.truncate(count as usize);
        Ok(bytes)
    })?;
    // CREATE_NEW never truncates a racing file or follows an existing link.
    // Keep the exact new file inaccessible until all bytes have been saved.
    let mut file = File::options().write(true).create_new(true)
        .access_mode((FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE).0)
        .share_mode(0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path).context("Saving the desktop shortcut")?;
    if let Err(error) = file.write_all(&bytes).and_then(|_| file.sync_all()) {
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: mark only our exact newly created handle, not its pathname.
        let cleanup = unsafe { SetFileInformationByHandle(HANDLE(file.as_raw_handle()), FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(), std::mem::size_of_val(&disposition) as u32) };
        if let Err(cleanup) = cleanup {
            return Err(anyhow::anyhow!("Could not save the desktop shortcut: {error}; partial file retained at {}: {cleanup}", path.display()));
        }
        return Err(error).context("Could not save the desktop shortcut");
    }
    Ok(())
}

// Resolve the current user's real Windows Desktop only after the installer
// opt-in. The folder may have been legitimately redirected by Windows.
pub(crate) fn desktop_directory() -> Result<PathBuf> {
    struct Folder(PWSTR);
    impl Drop for Folder {
        fn drop(&mut self) {
            // SAFETY: SHGetKnownFolderPath returns a CoTaskMem-owned string.
            unsafe { CoTaskMemFree(Some(self.0.0.cast())) }
        }
    }
    // SAFETY: known folder GUID, no alternate token and no creation flag.
    let folder = Folder(unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None) }
        .context("Could not locate the desktop folder")?);
    ensure!(!folder.0.0.is_null(), "Could not locate the desktop folder");
    // SAFETY: the owned string is NUL-terminated and lives until the copy.
    let path = PathBuf::from(OsString::from_wide(unsafe { folder.0.as_wide() }));
    ensure!(path.is_absolute() && path.is_dir(), "The desktop folder does not exist.");
    Ok(path)
}

#[cfg(test)]
pub(crate) fn customize(path: &Path) -> Result<()> {
    with_link(|link, file| {
        // SAFETY: only the test fixture is loaded and saved.
        unsafe {
            file.Load(&HSTRING::from(path), STGM_READ)?;
            link.SetHotkey(0x0241)?;
            link.SetWorkingDirectory(&HSTRING::from(path.parent().unwrap()))?;
            link.SetIconLocation(&HSTRING::from(path), 2)?;
            let data = link.cast::<IShellLinkDataList>()?;
            data.SetFlags(data.GetFlags()? | SLDF_RUNAS_USER.0 as u32)?;
            file.Save(&HSTRING::from(path), true)?;
        }
        Ok(())
    })
}

#[test]
fn shell_link_has_the_launcher_icon_and_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("vodka-launcher.exe");
    std::fs::write(&exe, b"fixture").unwrap();
    let path = dir.path().join(NAME);
    write(&path, &exe, Entry::QuickPlay).unwrap();
    with_link(|link, file| {
        let mut folder = [0; 1024];
        let mut icon = [0; 1024];
        let mut index = -1;
        // SAFETY: the output buffers and index remain valid for each call.
        unsafe {
            file.Load(&HSTRING::from(path.as_path()), STGM_READ)?;
            link.GetWorkingDirectory(&mut folder)?;
            link.GetIconLocation(&mut icon, &mut index)?;
        }
        assert_eq!(Path::new(&string(&folder)), dir.path());
        assert_eq!(Path::new(&string(&icon)), exe);
        assert_eq!(index, 0);
        Ok(())
    })
    .unwrap();
}


#[test]
fn installer_shortcut_link_is_normal_launcher_with_icon_and_workdir() {
    let dir=tempfile::tempdir().unwrap();
    let exe=dir.path().join("vodka-rebirth-launcher.exe");
    std::fs::write(&exe,b"synthetic launcher, not executable").unwrap();
    let path=dir.path().join(NAME);
    create_new_launcher(&path,&exe).unwrap();
    with_link(|link,file| {
        let mut target=[0;32768];let mut args=[0;256];
        let mut folder=[0;32768];let mut icon=[0;32768];let mut index=-1;
        // Only the synthetic .lnk is loaded; never resolve/run its target.
        unsafe {
            file.Load(&HSTRING::from(path.as_path()),STGM_READ)?;
            link.GetPath(&mut target,std::ptr::null_mut(),0)?;
            link.GetArguments(&mut args)?;
            link.GetWorkingDirectory(&mut folder)?;
            link.GetIconLocation(&mut icon,&mut index)?;
            assert_eq!(link.GetShowCmd()?,SW_SHOWNORMAL);
            assert_eq!(link.cast::<IShellLinkDataList>()?.GetFlags()? & SLDF_RUNAS_USER.0 as u32,0);
        }
        assert!(string(&args).is_empty(),"Installer shortcut must open launcher, not Quick Play");
        assert!(same_file::is_same_file(Path::new(&string(&target)),&exe)?);
        assert!(same_file::is_same_file(Path::new(&string(&folder)),dir.path())?);
        assert!(same_file::is_same_file(Path::new(&string(&icon)),&exe)?);
        assert_eq!(index,0);
        Ok(())
    }).unwrap();
    let original=std::fs::read(&path).unwrap();
    assert!(create_new_launcher(&path,&exe).is_err());
    assert_eq!(std::fs::read(path).unwrap(),original);
}
