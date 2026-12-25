use crate::config::{Config, Paths};
use std::{
    path::{Path, PathBuf},
};
/// Use the Windows display language, which may differ from the regional format.
pub fn system_language() -> Option<String> {
    #[cfg(windows)]
    {
        use windows::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
        let mut name = [0u16; 85];
        // SAFETY: the default sort ID is zero. The binding supplies the buffer length.
        let n =
            unsafe { LCIDToLocaleName(u32::from(GetUserDefaultUILanguage()), Some(&mut name), 0) };
        if n > 1 {
            return String::from_utf16(&name[..n as usize - 1]).ok();
        }
    }
    None
}

pub fn initial(base: &Path) -> Config {
    Config {
        paths: Paths {
            data_dir: base.join("data"), cache_dir: base.join("cache"),
            larp_exe: crate::rebirth::runner(base).ok().flatten().unwrap_or_default(),
            ..Paths::default()
        },
        ..Config::default()
    }
}
/// `<dir>/<name>` when `dir` is absolute and already holds that folder:
/// the `data` and `cache` folders of a packaged or portable install.
pub(crate) fn existing_subdir(dir: &Path, name: &str) -> Option<PathBuf> {
    let sub = dir.join(name);
    (sub.is_absolute() && sub.is_dir()).then_some(sub)
}

/// On a drive letter that is neither a network share nor a removable drive.
pub(crate) fn fixed_drive(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::HSTRING};
    const DRIVE_FIXED: u32 = 3;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    let root = HSTRING::from(format!("{}:\\", char::from(letter)));
    // SAFETY: a terminated root path.
    unsafe { GetDriveTypeW(&root) == DRIVE_FIXED }
}

pub(crate) fn save_candidates() -> Vec<(PathBuf, String)> { Vec::new() }

pub(crate) fn base_dir(_: &Path, _: impl FnOnce() -> anyhow::Result<PathBuf>) -> anyhow::Result<PathBuf> {
    Ok(crate::rebirth::root()?)
}

pub(crate) fn shader_dir(root: &Path) -> Option<PathBuf> {
    let pack = root.join("shader-replace");
    (crate::rebirth::check(&pack).is_ok() && pack.is_dir()).then_some(pack)
}

pub(crate) use crate::config::validate_path as check_path;

pub(crate) use crate::config::migrate_core_exe as migrate_core;
