//! Only an explicit UI command or initial installer opt-in can create a desktop
//! shortcut. The shortcut targets this launcher; settings changes need no rewrite.
use std::{fs, path::{Path, PathBuf}};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use tauri::{AppHandle, Manager, async_runtime};

use crate::{Launcher, Reply, begin_operation, platform::shortcut as platform, reply};
pub(crate) use crate::platform::instance::launcher_path;

// A persistent shortcut must never target a checkout/debug executable or a
// launcher that is not paired with the Rebirth core in the stable install.
fn stable_target(base: &Path, current: &Path, build: &str) -> Result<PathBuf> {
    ensure!(cfg!(windows), "Rebirth desktop shortcuts are available on Windows only");
    ensure!(build != "dev", "Install a paired Rebirth release to create a desktop shortcut");
    let expected = base.join("install").join("vodka-rebirth-launcher.exe");
    crate::rebirth::check(&expected)?;
    crate::rebirth::check(current)?;
    ensure!(expected.is_file() && current.file_name().is_some_and(|name| name.eq_ignore_ascii_case("vodka-rebirth-launcher.exe"))
        && current.parent().is_some_and(|dir| same_file::is_same_file(dir, expected.parent().unwrap()).unwrap_or(false))
        && same_file::is_same_file(current, &expected).unwrap_or(false),
        "Only the stable Rebirth launcher can create a desktop shortcut");
    let core = crate::rebirth::runner(base)?.context("Install the Rebirth core first")?;
    ensure!(
        crate::updater::installed_build_id(&expected).as_deref() == Some(build)
            && crate::updater::installed_build_id(&core).as_deref() == Some(build),
        "Install a paired Rebirth release to create a desktop shortcut"
    );
    Ok(expected)
}

pub(crate) fn available(base: &Path) -> bool {
    std::env::current_exe().ok().is_some_and(|exe| stable_target(base, &exe, env!("VODKA_BUILD_ID")).is_ok())
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Created,
    Updated,
    Removed,
    Absent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Entry {
    // Only the Windows installer provides an existing launcher shortcut.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    Launcher,
    QuickPlay,
}

#[tauri::command]
pub async fn create_desktop_shortcut(app: AppHandle) -> Reply<Outcome> {
    change(app, false).await
}

#[tauri::command]
pub async fn remove_desktop_shortcut(app: AppHandle) -> Reply<Outcome> {
    change(app, true).await
}

async fn change(app: AppHandle, remove: bool) -> Reply<Outcome> {
    async_runtime::spawn_blocking(move || {
        let state = app.state::<Launcher>();
        let (_operation, settings) =
            begin_operation(&state, "Another launcher operation is in progress")?;
        drop(settings);
        let current = reply(launcher_path(&app).context("Could not locate the launcher"))?;
        let exe = reply(stable_target(&state.base, &current, env!("VODKA_BUILD_ID")))?;
        let desktop = reply(
            app.path()
                .desktop_dir()
                .context("Could not locate the desktop folder"),
        )?;
        reply(edit(&desktop, &exe, remove))
    })
    .await
    .map_err(|error| error.to_string())?
}

fn edit(desktop: &Path, exe: &Path, remove: bool) -> Result<Outcome> {
    ensure!(desktop.is_dir(), "The desktop folder does not exist.");
    ensure!(
        exe.is_absolute() && exe.is_file(),
        "Could not locate the launcher."
    );
    let primary = desktop.join(platform::NAME);
    // Never rebuild an existing launcher link. Even a stock looking .lnk can
    // contain user metadata that IShellLink cannot reproduce.
    let mut path = primary;
    let mut existing = inspect(&path, exe)?;
    if let Some(second) = platform::ALTERNATE
        && (matches!(existing, Some((Entry::Launcher, _)))
            || (existing.is_none() && fs::symlink_metadata(desktop.join(second)).is_ok()))
    {
        path = desktop.join(second);
        existing = inspect(&path, exe)?;
    }
    match existing {
        Some((Entry::Launcher, _)) => {
            anyhow::bail!("The desktop shortcut is customized. Rename it first.")
        }
        Some((Entry::QuickPlay, original)) if remove => remove_checked(&path, exe, original, || {}),
        // The target, arguments and properties already match. No replacement
        // is necessary and a concurrent desktop change cannot be overwritten.
        Some((Entry::QuickPlay, _)) => Ok(Outcome::Updated),
        None if remove => Ok(Outcome::Absent),
        None => {
            #[cfg(windows)]
            platform::create_new(&path, exe)?;
            #[cfg(not(windows))]
            {
                let temp = tempfile::Builder::new()
                    .suffix(platform::NAME)
                    .tempfile_in(desktop)
                    .context("Creating a temporary desktop shortcut")?
                    .into_temp_path();
                platform::write(&temp, exe, Entry::QuickPlay)
                    .context("Writing the desktop shortcut")?;
                temp.persist_noclobber(&path)
                    .context("Saving the desktop shortcut")?;
            }
            Ok(Outcome::Created)
        }
    }
}

/// Called by the signed bootstrap only while the committed pair and its receipt
/// are pinned. Unlike Quick Play, this link starts the ordinary launcher.
#[cfg(windows)]
pub(crate) fn create_installer_shortcut(base: &Path, exe: &Path) -> Result<()> {
    ensure!(base == crate::rebirth::root()? && base == crate::process::public_launch::actual_base()?,
        "The desktop shortcut requires the actual Windows user's Rebirth installation");
    installer_shortcut_at(&platform::desktop_directory()?, base, exe)
}

#[cfg(windows)]
fn installer_shortcut_at(desktop: &Path, base: &Path, exe: &Path) -> Result<()> {
    ensure!(desktop.is_absolute() && desktop.is_dir(), "The desktop folder does not exist.");
    let expected = base.join("install").join("vodka-rebirth-launcher.exe");
    ensure!(exe == expected && exe.is_absolute() && exe.is_file(),
        "Only the verified Rebirth launcher can create an installer desktop shortcut");
    crate::rebirth::check(exe)?;
    let path = desktop.join(platform::NAME);
    match fs::symlink_metadata(&path) {
        Ok(_) => anyhow::bail!("Another file or shortcut already exists at {}. The existing entry was kept.", path.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
        Err(error) => return Err(error).context("Checking the desktop shortcut"),
    }
    platform::create_new_launcher(&path, exe)
}

fn inspect(path: &Path, exe: &Path) -> Result<Option<(Entry, same_file::Handle)>> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).context("Checking the desktop shortcut"),
        Ok(meta) => {
            if meta.is_file() {
                let original = same_file::Handle::from_path(path)?;
                if let Some(entry) = platform::inspect(path, exe)? {
                    return Ok(Some((entry, original)));
                }
            }
            anyhow::bail!(
                "Another file or a customized shortcut already exists at {}. Rename it first.",
                path.display()
            )
        }
    }
}

fn remove_checked(
    path: &Path,
    exe: &Path,
    original: same_file::Handle,
    before_verify: impl FnOnce(),
) -> Result<Outcome> {
    before_verify();
    platform::remove(path, exe, &original, || {})?;
    Ok(Outcome::Removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let desktop = tempfile::tempdir().unwrap();
        let exe = desktop
            .path()
            .join("Portable VODKA 日本語")
            .join("vodka-launcher.exe");
        fs::create_dir(exe.parent().unwrap()).unwrap();
        fs::write(&exe, b"fixture").unwrap();
        // ShellLink expands a DOS 8.3 TEMP alias in the target. Use the normal
        // absolute local path that a launcher obtains from current_exe.
        #[cfg(windows)]
        let exe = {
            let path = exe.canonicalize().unwrap();
            let mut parts = path.components();
            match parts.next() {
                Some(std::path::Component::Prefix(prefix)) => match prefix.kind() {
                    std::path::Prefix::VerbatimDisk(drive) => {
                        let mut absolute = PathBuf::from(format!("{}:", drive as char));
                        absolute.push(parts.as_path());
                        absolute
                    }
                    _ => exe,
                },
                _ => exe,
            }
        };
        (desktop, exe)
    }

    #[test]
    fn shortcut_round_trip_is_idempotent_and_scoped_to_this_installation() {
        let (desktop, exe) = fixture();
        let dir = desktop.path();
        let path = dir.join(platform::NAME);
        assert_eq!(edit(dir, &exe, false).unwrap(), Outcome::Created);
        assert!(platform::inspect(&path, &exe).unwrap() == Some(Entry::QuickPlay));
        assert_eq!(edit(dir, &exe, false).unwrap(), Outcome::Updated);
        let other = dir.join("other.exe");
        fs::write(&other, b"other").unwrap();
        assert!(edit(dir, &other, false).is_err());
        assert!(edit(dir, &other, true).is_err());
        assert_eq!(edit(dir, &exe, true).unwrap(), Outcome::Removed);
        assert!(!path.exists());
        assert_eq!(edit(dir, &exe, true).unwrap(), Outcome::Absent);
    }

    #[cfg(windows)]
    #[test]
    fn installer_shortcut_rejects_foreign_targets_and_preserves_every_existing_entry() {
        let temp=tempfile::tempdir().unwrap();
        let base=temp.path().join("Rebirth");
        let desktop=temp.path().join("Desktop-fixture");
        fs::create_dir_all(base.join("install")).unwrap();
        fs::create_dir(&desktop).unwrap();
        let target=base.join("install/vodka-rebirth-launcher.exe");
        let other=temp.path().join("vodka-rebirth-launcher.exe");
        fs::write(&target,b"synthetic launcher").unwrap();
        fs::write(&other,b"unrelated executable").unwrap();
        let path=desktop.join(platform::NAME);
        assert!(installer_shortcut_at(&desktop,&base,&other).is_err());
        assert!(!path.exists());
        let old=desktop.join("VODKA.lnk");
        fs::write(&old,b"original VODKA link").unwrap();
        fs::write(&path,b"unrelated existing entry").unwrap();
        assert!(installer_shortcut_at(&desktop,&base,&target).is_err());
        assert_eq!(fs::read(&path).unwrap(),b"unrelated existing entry");
        // Only the synthetic test-owned placeholder is removed.
        fs::remove_file(&path).unwrap();
        installer_shortcut_at(&desktop,&base,&target).unwrap();
        assert!(platform::inspect(&path,&target).unwrap()==Some(Entry::Launcher));
        let bytes=fs::read(&path).unwrap();
        assert!(installer_shortcut_at(&desktop,&base,&target).is_err());
        assert_eq!(fs::read(&path).unwrap(),bytes);
        assert_eq!(fs::read(old).unwrap(),b"original VODKA link");
        assert!(!desktop.join(platform::ALTERNATE.unwrap()).exists());
    }

    #[cfg(windows)]
    #[test]
    fn rebirth_shortcuts_never_touch_the_old_vodka_desktop_entries() {
        let (desktop, exe) = fixture();
        let dir = desktop.path();
        let old = dir.join("VODKA.lnk");
        let old_quick = dir.join("VODKA (quick play).lnk");
        fs::write(&old, b"original vodka launcher").unwrap();
        fs::write(&old_quick, b"original vodka quick play").unwrap();
        assert_eq!(edit(dir, &exe, false).unwrap(), Outcome::Created);
        assert!(dir.join("Vodka Rebirth.lnk").is_file());
        assert_eq!(edit(dir, &exe, true).unwrap(), Outcome::Removed);
        assert_eq!(fs::read(old).unwrap(), b"original vodka launcher");
        assert_eq!(fs::read(old_quick).unwrap(), b"original vodka quick play");
        assert!(!dir.join("Vodka Rebirth.lnk").exists());
    }

    #[cfg(windows)]
    #[test]
    fn shortcut_target_requires_a_stable_paired_rebirth_install() {
        const BUILD: &str = "abcdef123456-20261225000000";
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("install");
        fs::create_dir(&root).unwrap();
        let launcher = root.join("vodka-rebirth-launcher.exe");
        let core = root.join("vodka.exe");
        let stamp = format!("MZ...VODKA-BUILD-ID:{BUILD};");
        fs::write(&launcher, &stamp).unwrap();
        assert!(stable_target(temp.path(), &launcher, BUILD).is_err());
        fs::write(&core, &stamp).unwrap();
        assert_eq!(stable_target(temp.path(), &launcher, BUILD).unwrap(), launcher);
        assert!(stable_target(temp.path(), &launcher, "dev").is_err());
        let elsewhere = temp.path().join("vodka-rebirth-launcher.exe");
        fs::write(&elsewhere, &stamp).unwrap();
        assert!(stable_target(temp.path(), &elsewhere, BUILD).is_err());
        fs::write(&core, b"MZ...VODKA-BUILD-ID:abcdef123456-20261225000001;").unwrap();
        assert!(stable_target(temp.path(), &launcher, BUILD).is_err());
        assert!(!available(temp.path()));
    }

    #[cfg(windows)]
    #[test]
    fn existing_launcher_is_preserved_byte_for_byte() {
        let (desktop, exe) = fixture();
        let dir = desktop.path();
        let path = dir.join(platform::NAME);
        for custom in [false, true] {
            platform::write(&path, &exe, Entry::Launcher).unwrap();
            if custom {
                platform::customize(&path).unwrap();
            }
            let original = fs::read(&path).unwrap();
            assert_eq!(edit(dir, &exe, true).unwrap(), Outcome::Absent);
            assert_eq!(edit(dir, &exe, false).unwrap(), Outcome::Created);
            assert_eq!(edit(dir, &exe, false).unwrap(), Outcome::Updated);
            assert_eq!(fs::read(&path).unwrap(), original);
            assert!(dir.join(platform::ALTERNATE.unwrap()).is_file());
            assert_eq!(edit(dir, &exe, true).unwrap(), Outcome::Removed);
            assert_eq!(fs::read(&path).unwrap(), original);
        }
    }

    #[test]
    fn a_replacement_during_removal_survives_even_with_identical_contents() {
        let (desktop, exe) = fixture();
        let path = desktop.path().join(platform::NAME);
        for identical in [true, false] {
            platform::write(&path, &exe, Entry::QuickPlay).unwrap();
            let replacement = desktop.path().join("incoming");
            if identical {
                fs::copy(&path, &replacement).unwrap();
            } else {
                fs::write(&replacement, b"private file").unwrap();
            }
            let expected = same_file::Handle::from_path(&replacement).unwrap();
            let (_, original) = inspect(&path, &exe).unwrap().unwrap();
            let result = remove_checked(&path, &exe, original, || {
                fs::rename(&replacement, &path).unwrap()
            });
            assert!(result.is_err());
            assert_eq!(same_file::Handle::from_path(&path).unwrap(), expected);
        }
    }

    #[test]
    fn removal_preserves_attributes_of_a_read_only_replacement_and_its_hard_link() {
        let (desktop, exe) = fixture();
        let path = desktop.path().join(platform::NAME);
        let replacement = desktop.path().join("incoming");
        let alias = desktop.path().join("alias");
        platform::write(&path, &exe, Entry::QuickPlay).unwrap();
        let (_, original) = inspect(&path, &exe).unwrap().unwrap();
        fs::write(&replacement, b"keep").unwrap();
        fs::hard_link(&replacement, &alias).unwrap();
        let initial = fs::metadata(&alias).unwrap().permissions();
        let mut read_only = initial.clone();
        read_only.set_readonly(true);
        let result = remove_checked(&path, &exe, original, || {
            fs::rename(&replacement, &path).unwrap();
            fs::set_permissions(&path, read_only).unwrap();
        });
        assert!(result.is_err());
        assert!(same_file::is_same_file(&path, &alias).unwrap());
        for file in [&path, &alias] {
            assert_eq!(fs::read(file).unwrap(), b"keep");
            assert!(fs::metadata(file).unwrap().permissions().readonly());
        }
        fs::set_permissions(alias, initial).unwrap();
    }

    #[test]
    fn replacement_at_final_delete_cannot_be_deleted() {
        let (desktop, exe) = fixture();
        let path = desktop.path().join(platform::NAME);
        let replacement = desktop.path().join("incoming");
        fs::write(&replacement, b"keep").unwrap();
        platform::write(&path, &exe, Entry::QuickPlay).unwrap();
        let (_, original) = inspect(&path, &exe).unwrap().unwrap();
        platform::remove(&path, &exe, &original, || {
            let moved = fs::rename(&replacement, &path);
            #[cfg(windows)]
            assert!(moved.is_err());
            #[cfg(target_os = "linux")]
            moved.unwrap();
        })
        .unwrap();
        drop(original);
        #[cfg(windows)]
        assert_eq!(fs::read(replacement).unwrap(), b"keep");
        #[cfg(target_os = "linux")]
        assert_eq!(fs::read(path).unwrap(), b"keep");
    }

    #[test]
    fn refuses_unrelated_files_and_missing_desktops() {
        let (desktop, exe) = fixture();
        let dir = desktop.path();
        let path = dir.join(platform::NAME);
        fs::write(&path, b"personal").unwrap();
        for remove in [false, true] {
            assert!(edit(dir, &exe, remove).is_err());
            assert_eq!(fs::read(&path).unwrap(), b"personal");
        }
        let missing = dir.join("missing");
        assert!(edit(&missing, &exe, false).is_err());
        assert!(!missing.exists());
    }
}
