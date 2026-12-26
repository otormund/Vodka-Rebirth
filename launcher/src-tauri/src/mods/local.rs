//! Rebirth local native and VISE file selection only; never execute
//! code, read repository links or browse external directories.
use super::*;

pub(super) fn dir(base: &Path) -> Result<PathBuf> {
    let exe = crate::rebirth::runner(base)?.context("Install the local Rebirth core first")?;
    let dir = exe.parent().context("Missing Rebirth install")?.join("mods");
    crate::rebirth::check(&dir)?;
    check_dir(&dir)?;
    Ok(dir)
}

pub(super) fn scan_local(dir: &Path) -> Result<Vec<ViseItem>> {
    let items = scan(dir, None)?;
    ensure!(items.iter().all(|item| !runtime_file(&item.name)),
        "Runtime or proxy files in the mods folder are not managed by Rebirth");
    Ok(items)
}

// The installation ancestors are pinned by the native command. Hold the
// existing mods child too, denying replacement by a directory junction while
// any move or profile rollback runs.
pub(super) fn pin_dir(base: &Path) -> Result<Option<fs::File>> {
    pin_existing_dir(&dir(base)?)
}

pub(super) fn pin_existing_dir(path: &Path) -> Result<Option<fs::File>> {
    if !check_dir(path)? { return Ok(None); }
    #[cfg(windows)]
    let handle = {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY,
            FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE};
        let handle = fs::File::options().read(true)
            .access_mode((FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY).0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(path)?;
        let meta = handle.metadata()?;
        ensure!(meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
            "Linked mods directories are not managed by Rebirth");
        handle
    };
    #[cfg(not(windows))]
    let handle = fs::File::open(path)?;
    crate::rebirth::check(path)?;
    ensure!(same_file::Handle::from_file(handle.try_clone()?)? == same_file::Handle::from_path(path)?,
        "The mods directory changed");
    Ok(Some(handle))
}

fn empty() -> ModList {
    ModList { folders: vec![], mods: vec![], vise: None, no_mods: true,
        warnings: vec![], updates: HashMap::new() }
}

pub(crate) fn unavailable(error: impl std::fmt::Display) -> ModList {
    let mut result = empty();
    result.warnings.push(error.to_string());
    result
}

pub(crate) fn list(base: &Path) -> ModList {
    let mut result = empty();
    let loaded = (|| -> Result<()> {
        let path = dir(base)?;
        let guard = pin_dir(base)?;
        let exists = guard.is_some();
        let items = if exists { scan_local(&path)? } else { Vec::new() };
        for item in items {
            result.mods.push(ModEntry { kind: native_kind(&item.name).unwrap().into(),
                name: item.name, path: item.path, folder: path.clone(), enabled: item.enabled,
                size: item.size, conflict: item.conflict, shadowed: false, via_vice_hook: false });
        }
        result.folders.push(ModFolder { path, exists, default: true, from_env: false });
        Ok(())
    })();
    if let Err(error) = loaded { result.warnings.push(format!("{error:#}")); }
    match list_vise(base, &mut result.warnings) {
        Ok(vise) => result.vise = vise,
        Err(error) => result.warnings.push(format!("VISE: {error:#}")),
    }
    result
}

pub(crate) fn open_target(base: &Path) -> Result<PathBuf> {
    let target = dir(base)?;
    if !check_dir(&target)? {
        // The install already exists; create only the fixed child.
        match fs::create_dir(&target) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error.into()),
        }
    }
    ensure!(check_dir(&target)?, "The mods folder disappeared");
    Ok(target)
}

pub(crate) fn set_enabled(base: &Path, path: &Path, enabled: bool) -> Result<PathBuf> {
    let dir = dir(base)?;
    let _guard = pin_dir(base)?.context("Install the local mods folder first")?;
    ensure!(path.parent() == Some(dir.as_path()), "Only the local Rebirth mods folder is allowed");
    let item = scan_local(&dir)?.into_iter().find(|item| item.path == path)
        .context("Mod no longer listed. Refresh and try again.")?;
    ensure!(!item.conflict, "Multiple copies of this mod exist in the same folder");
    ensure!(item.enabled != enabled, "Mod state changed. Refresh and try again.");
    let target = dir.join(if enabled { item.name } else { format!("{}.disabled", item.name) });
    move_file(&item.path, &target)?;
    Ok(target)
}

// Resolve only the per-user Rebirth runner. No frontend configuration or path
// can select another VISE installation, even if the original VODKA remains.
fn installed_vise(base: &Path) -> Result<Option<PathBuf>> {
    let exe = crate::rebirth::runner(base)?.context("Install the local Rebirth core first")?;
    let root = exe.parent().context("Missing Rebirth install")?;
    check_dir(root)?;
    let loader = root.join("vise_core.dll");
    let Some(meta) = metadata(&loader)? else { return Ok(None) };
    ensure!(meta.is_file(), "Invalid VISE loader");
    Ok(Some(root.to_owned()))
}

// The command holds the install/ancestor lease. Pin every existing child
// directory, including nested relative INI folders and the parked subfolder.
// A missing folder is never created by a list operation.
fn pin_vise_folder(root: &Path, folder: &Path, create: bool) -> Result<Vec<fs::File>> {
    let relative = folder.strip_prefix(root).context("VISE folder is outside the local install")?;
    ensure!(!relative.as_os_str().is_empty(), "VISE needs a subfolder");
    let mut path = root.to_owned();
    let mut guards = Vec::new();
    for part in relative.components() {
        let Component::Normal(name) = part else { bail!("Unsafe VISE folder") };
        ensure!(name.to_str().is_some_and(safe_name), "Unsafe VISE folder");
        path.push(name);
        if create && !check_dir(&path)? {
            match fs::create_dir(&path) {
                Ok(()) => (),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error.into()),
            }
        }
        match pin_existing_dir(&path)? {
            Some(guard) => guards.push(guard),
            None if !create => break,
            None => bail!("VISE folder disappeared"),
        }
    }
    Ok(guards)
}

fn list_vise(base: &Path, warnings: &mut Vec<String>) -> Result<Option<Vise>> {
    let Some(root) = installed_vise(base)? else { return Ok(None) };
    let settings = vise_config(&root)?;
    let _plugins = pin_vise_folder(&root, &settings.plugins.join(".disabled"), false)?;
    let _scripts = pin_vise_folder(&root, &settings.scripts.join(".disabled"), false)?;
    vise_with_settings(&root, settings, warnings)
}

pub(crate) fn open_vise_target(base: &Path, kind: &str) -> Result<PathBuf> {
    ensure!(matches!(kind, "plugins" | "scripts"), "Unknown local VISE folder");
    let root = installed_vise(base)?.context("VISE is not installed")?;
    proxy(&root)?;
    let settings = vise_config(&root)?;
    let folder = if kind == "plugins" { settings.plugins } else { settings.scripts };
    let _guards = pin_vise_folder(&root, &folder, true)?;
    ensure!(check_dir(&folder)?, "VISE folder disappeared");
    Ok(folder)
}

pub(crate) fn set_vise_enabled(base: &Path, enabled: bool) -> Result<()> {
    let root = installed_vise(base)?.context("VISE is not installed")?;
    // Turning off a recognized proxy must remain possible even with a bad INI.
    if enabled { let _settings = vise_config(&root)?; }
    set_vise_enabled_in(&root, enabled)
}

pub(crate) fn set_vise_item_enabled(base: &Path, kind: &str, name: &str, enabled: bool) -> Result<()> {
    let root = installed_vise(base)?.context("VISE is not installed")?;
    proxy(&root)?; // do not manage files from an unrecognizable or replaced loader
    let settings = vise_config(&root)?;
    let (folder, ext) = vise_item_folder(&settings, kind, name)?;
    let _guards = pin_vise_folder(&root, &folder.join(".disabled"), false)?;
    ensure!(check_dir(folder)?, "VISE folder disappeared");
    set_vise_item_enabled_in(folder, ext, name, enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_mod_management_never_touches_external_or_vise_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path();
        let install = base.join("install");
        fs::create_dir_all(&install)?;
        fs::write(install.join("vodka.exe"), b"fixture")?;
        fs::write(install.join("xinput1_4.dll"), b"old proxy")?;
        fs::write(install.join("vise_core.dll"), b"old loader")?;
        let external = base.join("external");
        fs::create_dir(&external)?;
        let foreign = external.join("one.asi");
        fs::write(&foreign, b"foreign")?;
        let dir = open_target(base)?;
        let file = dir.join("one.asi");
        fs::write(&file, b"local")?;
        let result = list(base);
        assert!(result.no_mods && result.updates.is_empty());
        assert!(result.vise.as_ref().is_some_and(|vise| !vise.can_toggle));
        assert_eq!(result.mods.len(), 1);
        assert!(set_enabled(base, &foreign, false).is_err());
        let parked = set_enabled(base, &file, false)?;
        fs::write(&file, b"collision")?;
        assert!(set_enabled(base, &parked, true).is_err());
        assert_eq!(fs::read(&file)?, b"collision");
        assert_eq!(fs::read(&parked)?, b"local");
        assert_eq!(fs::read(foreign)?, b"foreign");
        assert_eq!(fs::read(install.join("xinput1_4.dll"))?, b"old proxy");
        assert_eq!(fs::read(install.join("vise_core.dll"))?, b"old loader");
        assert!(!base.join("mod-sources.json").exists());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn local_mod_directory_cannot_be_substituted_while_pinned() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let install = temp.path().join("install");
        fs::create_dir_all(install.join("mods"))?;
        fs::write(install.join("vodka.exe"), b"fixture")?;
        let mods = install.join("mods");
        let displaced = install.join("displaced");
        let guard = pin_dir(temp.path())?.unwrap();
        assert!(fs::rename(&mods, &displaced).is_err());
        assert!(mods.is_dir() && !displaced.exists());
        drop(guard);
        fs::rename(&mods, &displaced)?;
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn listing_refuses_a_redirected_mod_directory_without_exposing_its_files() -> Result<()> {
        use std::os::windows::fs::symlink_dir;
        let temp = tempfile::tempdir()?;
        let install = temp.path().join("install");
        let outside = temp.path().join("external");
        fs::create_dir_all(&install)?;
        fs::create_dir(&outside)?;
        fs::write(install.join("vodka.exe"), b"fixture")?;
        let private = outside.join("outside.asi");
        fs::write(&private, b"untouched")?;
        let mods = install.join("mods");
        symlink_dir(&outside, &mods)?;
        let result = list(temp.path());
        assert!(result.mods.is_empty() && result.folders.is_empty() && !result.warnings.is_empty());
        assert_eq!(fs::read(private)?, b"untouched");
        fs::remove_dir(mods)?;
        Ok(())
    }

    #[test]
    fn installed_vise_round_trip_preserves_local_config_and_other_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path();
        let install = base.join("install");
        fs::create_dir_all(install.join("user/addons"))?;
        fs::create_dir_all(install.join("user/code"))?;
        fs::write(install.join("vodka.exe"), b"fixture")?;
        fs::write(install.join("vise_core.dll"), b"loader fixture")?;
        let mut proxy_bytes = b"MZ...vise_core_bootstrap\0".to_vec();
        proxy_bytes.extend("VISE_XINPUT_NO_BOOTSTRAP\0".encode_utf16().flat_map(u16::to_le_bytes));
        fs::write(install.join(PROXY), &proxy_bytes)?;
        let ini = "plugins_dir=user/addons\nscripts_dir=user/code\nenable_luau_watch=false\n";
        fs::write(install.join("vise.ini"), ini)?;
        let plugin = install.join("user/addons/example.asi");
        let script = install.join("user/code/example.luau.off");
        fs::write(&plugin, b"plugin")?;
        fs::write(&script, b"script")?;
        let list = list(base);
        let vise = list.vise.context("local VISE must be listed")?;
        assert!(vise.enabled && vise.can_toggle && !vise.watch);
        assert!(vise.plugins[0].enabled && !vise.scripts[0].enabled);
        assert_eq!(vise.plugins_dir, open_vise_target(base, "plugins")?);
        assert_eq!(vise.scripts_dir, open_vise_target(base, "scripts")?);
        set_vise_enabled(base, false)?;
        assert_eq!(fs::read(install.join(PROXY_OFF))?, proxy_bytes);
        assert!(set_vise_enabled(base, false).is_err());
        set_vise_enabled(base, true)?;
        assert_eq!(fs::read(install.join(PROXY))?, proxy_bytes);
        set_vise_item_enabled(base, "plugin", "example.asi", false)?;
        assert_eq!(fs::read(install.join("user/addons/.disabled/example.asi"))?, b"plugin");
        set_vise_item_enabled(base, "plugin", "example.asi", true)?;
        set_vise_item_enabled(base, "script", "example.luau", true)?;
        assert_eq!(fs::read(&plugin)?, b"plugin");
        assert_eq!(fs::read(install.join("user/code/example.luau"))?, b"script");
        assert_eq!(fs::read_to_string(install.join("vise.ini"))?, ini);
        assert_eq!(fs::read(install.join("vise_core.dll"))?, b"loader fixture");
        assert!(set_vise_item_enabled(base, "plugin", "../example.asi", false).is_err());
        assert!(open_vise_target(base, "extra").is_err());
        fs::write(install.join("user/addons/example.asi.off"), b"collision")?;
        assert!(set_vise_item_enabled(base, "plugin", "example.asi", false).is_err());
        assert_eq!(fs::read(&plugin)?, b"plugin");
        fs::write(install.join(PROXY), b"not a VISE proxy")?;
        assert!(set_vise_enabled(base, false).is_err());
        assert!(set_vise_item_enabled(base, "script", "example.luau", false).is_err());
        assert_eq!(fs::read(install.join("user/code/example.luau"))?, b"script");
        fs::write(install.join(PROXY), proxy_bytes)?;
        fs::write(install.join("vise.ini"), "plugins_dir=../escape")?;
        assert!(list_vise(base, &mut Vec::new()).is_err());
        assert!(open_vise_target(base, "plugins").is_err());
        assert!(set_vise_item_enabled(base, "plugin", "example.asi", false).is_err());
        assert!(!base.join("escape").exists());
        Ok(())
    }
}
