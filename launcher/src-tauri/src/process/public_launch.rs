//! Read-only public startup verification and controlled child environment.
use super::*;
#[path = "../../../../crates/larp-game/src/title_identity.rs"]
#[allow(dead_code)]
mod title_identity;
#[path = "../../../../crates/larp-core/src/rebirth_community_policy.rs"]
pub(crate) mod community_policy;
#[cfg(windows)]
#[path = "../../../../crates/larp-core/src/rebirth_update_start_policy.rs"]
mod update_start_policy;

pub(crate) fn verify_readiness(core: &Path) -> Result<()> {
    pin_readiness(core).map(drop)
}

/// Verify the authenticated bundled pack and paired binaries without
/// requiring installed vendor runtimes. This is a read-only check, not
/// authorization to launch or to repair a signed release.
pub(crate) fn verify_pair_readiness(core: &Path) -> Result<()> {
    pin_pair_readiness(core).map(drop)
}

pub(super) fn pin_readiness(core: &Path) -> Result<Vec<File>> {
    let pins = pin_pair_readiness(core)?;
    #[cfg(not(windows))]
    { Ok(pins) }
    #[cfg(windows)]
    {
        let mut pins = pins;
        // The signed pair check above establishes the exact install path.
        pins.extend(check_runtimes(core.parent().context("Missing verified installation path")?)?);
        Ok(pins)
    }
}

pub(crate) fn pin_pair_readiness(core: &Path) -> Result<Vec<File>> {
    #[cfg(not(windows))]
    { let _ = core; anyhow::bail!("Public Play is available on Windows only") }
    #[cfg(windows)]
    {
        let base = crate::rebirth::root()?;
        ensure!(base==actual_base()?, "Public launch must use the current Windows user profile");
        // Normal readiness and the under-install-lease launch preflight
        // both refuse pending recovery. Private health uses a separate route.
        update_start_policy::refuse_active_update(&base)?;
        #[cfg(feature="rebirth-local-qa")]
        if crate::qa_pair::active() {
            return crate::qa_pair::pin_local_qa(&base,core,&std::env::current_exe()?);
        }
        crate::updater::verify_public_install(&base, core, &std::env::current_exe()?)
    }
}

#[cfg(windows)]
fn check_runtimes(root: &Path) -> Result<Vec<File>> {
    use crate::runtimes::{RuntimeIntegrity, runtime_integrity};
    let pins = check_dll_inventory(root)?;
    for id in ["agility", "sdl", "dlss", "dlss-rr", "fsr", "xess", "streamline"] {
        match runtime_integrity(root, id)? {
            RuntimeIntegrity::Verified => (),
            RuntimeIntegrity::Missing if id != "agility" => (),
            RuntimeIntegrity::Missing => anyhow::bail!("Install the official Direct3D 12 Agility runtime before Play or shader preparation"),
            RuntimeIntegrity::Unverified => anyhow::bail!("Runtime {id} differs from the official pinned files; repair it through System before launching"),
        }
    }
    Ok(pins)
}

#[cfg(windows)]
fn check_dll_inventory(root: &Path) -> Result<Vec<File>> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle}};
    let mut pins = Vec::new();
    // Permit the original VISE root trio only after the shared verifier
    // proves its complete installed package (including disabled proxy state).
    // This scan never invokes a loader or grants native-mod consent.
    let vise_validated=crate::rebirth_native_mod_policy::validate_vise_install(root)?;
    let directories: &[(&str, &[&str])] = &[
        ("", &["SDL3.dll"]),
        ("D3D12", &["D3D12Core.dll"]),
        ("dlss", &["nvngx_dlss.dll", "nvngx_dlssd.dll", "nvngx_latewarp.dll", "nvngx_dlssnr.dll"]),
        ("fsr", &["amd_fidelityfx_loader_dx12.dll", "amd_fidelityfx_upscaler_dx12.dll", "amd_fidelityfx_framegeneration_dx12.dll"]),
        ("xess", &["libxess.dll", "libxess_fg.dll", "libxell.dll"]),
        ("streamline", &["sl.interposer.dll", "sl.common.dll", "sl.dlss_g.dll", "sl.reflex.dll", "sl.pcl.dll", "nvngx_dlssg.dll"]),
    ];
    for (directory, allowed) in directories {
        let dir = root.join(directory);
        crate::rebirth::check(&dir)?;
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.into()),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("dll")) {
                let vise_member=*directory=="" && vise_validated
                    && ["ViceHook.dll","vise_core.dll","xinput1_4.dll"].iter()
                        .any(|name| entry.file_name().eq_ignore_ascii_case(name));
                ensure!(allowed.iter().any(|name| entry.file_name().eq_ignore_ascii_case(name)) || vise_member,
                    "Unexpected native runtime library: {}", path.display());
                crate::rebirth::check(&path)?;
                let mut pin = OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(&path)?;
                let mut info = BY_HANDLE_FILE_INFORMATION::default();
                // SAFETY: live handle and fixed writable output.
                unsafe { GetFileInformationByHandle(HANDLE(pin.as_raw_handle()), &mut info)?; }
                ensure!(info.nNumberOfLinks == 1 && info.dwFileAttributes & 0x410 == 0, "Linked native DLL");
                if *directory=="dlss" && ["nvngx_latewarp.dll","nvngx_dlssnr.dll"].iter()
                    .any(|name|entry.file_name().eq_ignore_ascii_case(name)) {
                    crate::runtimes::rebirth_experimental::verify_shared_signed_member(&entry.file_name(),&mut pin)?;
                }
                pins.push(pin);
            }
        }
    }
    // Revalidate after obtaining the held DLL handles, so the checked root
    // package still matches the validated state. No VISE path is admitted in
    // another runtime directory or by a filename alone.
    if vise_validated {
        ensure!(crate::rebirth_native_mod_policy::validate_vise_install(root)?,
            "VISE package changed during runtime verification");
    }
    Ok(pins)
}

#[cfg(windows)]
pub(crate) fn actual_base() -> Result<PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::{FromRawHandle,OwnedHandle,AsRawHandle}};
    use windows::Win32::{
        Foundation::HANDLE, Security::TOKEN_QUERY,
        System::Threading::{GetCurrentProcess,OpenProcessToken},
        UI::Shell::GetUserProfileDirectoryW};
    let mut raw=HANDLE::default();
    // SAFETY: query current process into a valid handle slot; take ownership.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw)?; }
    let token=unsafe { OwnedHandle::from_raw_handle(raw.0) };
    let mut chars=[0u16;32768];
    let mut len=chars.len() as u32;
    // SAFETY: live token and writable string buffer.
    unsafe { GetUserProfileDirectoryW(HANDLE(token.as_raw_handle()),Some(windows::core::PWSTR(chars.as_mut_ptr())), &mut len)?; }
    ensure!(len>=2 && len as usize<=chars.len() && chars[len as usize-1]==0, "Invalid Windows profile");
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&chars[..len as usize-1])).join("AppData/Local").join(crate::rebirth::ID))
}

#[cfg(windows)]
fn local_path(path: &Path) -> Result<()> {
    use std::{os::windows::ffi::OsStrExt, path::{Component, Prefix}};
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    crate::rebirth::check(path)?;
    let mut parts = path.components();
    ensure!(matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
        && matches!(parts.next(), Some(Component::RootDir)), "Expected a local absolute title folder");
    ensure!(parts.all(|p| matches!(p,Component::Normal(n) if n.to_str().is_some_and(|s| !s.ends_with(['.',' ']) && !s.contains([':', '~']) && !s.chars().any(char::is_control)))), "Unsafe title path component");
    let root = path.ancestors().last().context("Missing drive root")?;
    let wide: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: nul-terminated drive root.
    ensure!(unsafe { GetDriveTypeW(windows::core::PCWSTR(wide.as_ptr())) } == 3, "Select a fixed local drive");
    Ok(())
}

#[cfg(windows)]
fn verify_title(path: &Path, expected: &str) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle}};
    local_path(path)?;
    let mut file = OpenOptions::new().read(true).share_mode(1).open(path)
        .context("Opening the selected title for read-only verification")?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: open file handle and writable output.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info)?; }
    ensure!(info.nNumberOfLinks == 1 && info.dwFileAttributes & 0x410 == 0, "Title executable must be a plain file");
    let size = file.metadata()?.len();
    ensure!((1..=title_identity::EXE_LIMIT).contains(&size), "Invalid title executable size");
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64*1024];
    let mut remaining = size;
    while remaining != 0 {
        let want = usize::try_from(remaining.min(buf.len() as u64))?;
        file.read_exact(&mut buf[..want])?;
        hasher.update(&buf[..want]);
        remaining -= want as u64;
    }
    ensure!(file.read(&mut buf[..1])? == 0 && hasher.finalize().to_hex().as_str() == expected,
        "Unsupported title build. Only the known local title executable can be launched.");
    Ok(())
}

pub(super) fn validate_launch(config: &Config, kind: Kind) -> Result<()> {
    ensure!(matches!(kind, Kind::Play | Kind::Shaders), "This operation is not enabled for public launch");
    #[cfg(not(windows))]
    { let _ = config; anyhow::bail!("Public Play is available on Windows only") }
    #[cfg(windows)]
    {
        let base = crate::rebirth::root()?;
        config.rebirth_layout(&base)?;
        let game = &config.paths.game_dir;
        local_path(game)?;
        ensure!(!crate::rebirth::state_paths_overlap(&base,game),"The title folder overlaps Rebirth state");
        crate::rebirth::validate_state_pair(&base,&config.paths.data_dir,&config.paths.cache_dir,Some(game))?;

        verify_title(&game.join(title_identity::EXE_NAME), title_identity::SUPPORTED_BLAKE3)
    }
}

pub(super) fn sanitize_command(command: &mut Command, base: &Path, kind: Kind, selection: Option<&crate::rebirth_native_mod_policy::Selection>,
    experimental_selection: Option<&crate::rebirth_experimental_policy::Selection>) -> Result<Vec<File>> {
    ensure!(kind == Kind::Play || selection.is_none(), "Native mods are allowed for Play only");

    ensure!(kind == Kind::Play || experimental_selection.is_none(), "Experimental runtime selection is allowed for Play only");
    #[cfg(not(windows))]
    { let _ = (command, base); anyhow::bail!("Public Play is available on Windows only") }
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
        use std::os::windows::ffi::OsStringExt;
        let mut buf = [0u16; 32768];
        // SAFETY: writable buffer.
        let len = unsafe { GetWindowsDirectoryW(Some(&mut buf)) } as usize;
        ensure!(len > 0 && len < buf.len(), "Cannot resolve Windows directory");
        let windows = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
        local_path(&windows)?;
        let drive = windows.ancestors().last().context("No Windows drive")?;
        let system_drive = drive.to_string_lossy().trim_end_matches(['\\','/']).to_owned();
        let profile = base.parent().and_then(Path::parent).and_then(Path::parent).context("Invalid Rebirth root")?;
        let local = base.parent().context("Invalid Rebirth root")?;
        let requested_cache=command.get_envs().find(|(k,_)|*k=="LARP_CACHE_DIR").and_then(|(_,v)|v).map(Path::new);
        let cache=crate::rebirth::state_path(base,"cache",requested_cache)?;
        let temp = cache.join("temp");
        crate::rebirth::check(&temp)?;
        let explicit: Vec<_> = command.get_envs().filter_map(|(key,val)| val.map(|v| (key.to_owned(),v.to_owned()))).collect();
        // Exact planner-only choices; no inherited/mixed-case selector can
        // add a path. Keep the actual verified package handles through child exit.
        let install=base.join("install");
        let community=community_policy::requested(&install,kind==Kind::Play,|name| {
            explicit.iter().find(|(key,_)| key.eq_ignore_ascii_case(name)).map(|(_,value)|value.clone())
        })?;
        let community_pins=if let Some(choice)=&community { community_policy::pin(&install,choice)? } else {Vec::new()};
        // The planner owns this fixed switch, not an inherited INI or path.
        // A selected output size is authoritative; preparation never enables UW.
        let explicit_resolution = explicit.iter().any(|(key,_)| key.eq_ignore_ascii_case("LARP_RESOLUTION"));
        let mut ultrawide = false;
        command.env_clear();
        for (key,value) in explicit {
            let name = key.to_str().context("Invalid public environment key")?;
            // Strip all inherited or preplanned native-mod selectors,
            // including differently cased keys on Windows.
            if matches!(name.to_ascii_uppercase().as_str(), "LARP_MODS_DIR" | "LARP_MODS_DIR_ONLY" | "LARP_NO_MODS" | "REBIRTH_MODS_INVENTORY" | "REBIRTH_EXPERIMENTAL_RUNTIME" | "REBIRTH_EXPERIMENTAL_PROOF_NONCE" | "REBIRTH_LOCAL_QA_RECEIPT_BLAKE3") { continue; }
            let upper=name.to_ascii_uppercase();
            if upper == "LARP_ULTRAWIDE" {
                ensure!(name == "LARP_ULTRAWIDE" && matches!(value.to_str(), Some("0"|"1")), "Invalid public Ultrawide selector");
                ultrawide = kind == Kind::Play && !explicit_resolution && value == "1";
                continue;
            }
            if community_policy::SELECTORS.contains(&upper.as_str()) {
                ensure!(name==upper,"Invalid community runtime selector casing");
                continue;
            }
            ensure!(name.starts_with("LARP_") || name == "NO_COLOR", "Unexpected public launch variable");
            if matches!(upper.as_str(), "LARP_LATEWARP_PATH" | "LARP_RR_PROBE_DIR" | "LARP_AFTERMATH_PATH" | "LARP_DXIL" |
                "LARP_NR_DIRECT_LEGACY" | "LARP_MFG_STREAMLINE_MOST" | "LARP_FRAME_WARP_WITH_FG") {
                anyhow::bail!("Unsupported public runtime override: {name}");
            }
            if name=="LARP_D3D12_DRED" {
                ensure!(matches!(value.to_str(),Some("1"|"hw")), "Invalid public diagnostic setting");
            }
            command.env(key,value);
        }
        fs::create_dir_all(&temp)?;
        command.env("SYSTEMROOT", &windows).env("WINDIR", &windows).env("SYSTEMDRIVE", system_drive)
            .env("PATH", windows.join("System32"))
            .env("LOCALAPPDATA", local).env("APPDATA", profile.join("AppData/Roaming")).env("USERPROFILE", profile)
            .env("TEMP", &temp).env("TMP", &temp).env("LARP_NO_MODS", "1").env("LARP_ULTRAWIDE", if ultrawide { "1" } else { "0" });
        if let Some(selection) = selection {
            ensure!(!selection.entries().is_empty() && crate::rebirth_native_mod_policy::lower_hex(&selection.digest, 64), "Invalid approved native mod inventory");
            command.env("LARP_NO_MODS", "0").env("REBIRTH_MODS_INVENTORY", &selection.digest);
        }
        if let Some(choice)=community {
            match choice {
                community_policy::Choice::Int8{mode,fg}=>{
                    command.env("LARP_DLSS_INT8",mode).env("LARP_DLSS_INT8_DIR",install.join("dlss-int8"));
                    if fg {command.env("LARP_DLSS_INT8_FG","1");}
                }
                community_policy::Choice::Mfg{multiplier}=>{
                    command.env("LARP_MFG_UNLOCKER",install.join("mfg/MFGUnlocker.dll"))
                        .env("REBIRTH_COMMUNITY_MFG_MULTIPLIER",multiplier.to_string());
                }
            }
        }
        // No path or legacy override: the core resolves this exact lane
        // against its independently verified local consent and held member.
        if let Some(selection) = experimental_selection {
            command.env("REBIRTH_EXPERIMENTAL_RUNTIME", selection.lane.id());
        }
        #[cfg(feature="rebirth-local-qa")]
        if crate::qa_pair::active() {
            command.env("REBIRTH_LOCAL_QA_RECEIPT_BLAKE3",crate::qa_pair::receipt_proof(base)?);
        }
        Ok(community_pins)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn title_hash_and_native_library_inventory_are_fail_closed() {
        // The system TEMP may be a redirected container sandbox. Test a plain
        // local fixture beside this test binary, not a policy exception.
        let exe = std::env::current_exe().unwrap();
        let dir = tempfile::tempdir_in(exe.parent().unwrap()).unwrap();
        let image = dir.path().join("fixture.bin");
        fs::write(&image,b"fixture").unwrap();
        let hash = blake3::hash(b"fixture").to_hex();
        assert!(verify_title(&image, hash.as_str()).is_ok());
        assert!(verify_title(&image,title_identity::SUPPORTED_BLAKE3).is_err());
        fs::write(dir.path().join("unexpected.dll"),b"not a DLL").unwrap();
        assert!(check_dll_inventory(dir.path()).is_err());
    }

    #[test]
    fn shared_installed_signed_runtime_names_require_exact_pinned_bytes() -> Result<()> {
        let exe=std::env::current_exe()?;
        let fixture=tempfile::tempdir_in(exe.parent().unwrap())?;
        let root=fixture.path();
        let dlss=root.join("dlss");
        fs::create_dir(&dlss)?;
        assert!(check_dll_inventory(root)?.is_empty());
        for name in ["nvngx_latewarp.dll","nvngx_dlssnr.dll"] {
            let path=dlss.join(name);
            fs::write(&path,b"synthetic wrong runtime")?;
            assert!(check_dll_inventory(root).is_err(),"{name} cannot pass by filename");
            fs::remove_file(path)?;
        }
        Ok(())
    }

    #[test]
    fn vise_root_member_names_do_not_grant_package_authority() -> Result<()> {
        let exe=std::env::current_exe()?;
        let fixture=tempfile::tempdir_in(exe.parent().unwrap())?;
        let root=fixture.path();
        assert!(check_dll_inventory(root)?.is_empty());
        for name in ["ViceHook.dll","vise_core.dll","xinput1_4.dll","xinput1_4.dll.off","xinput1_4.dll.disabled"] {
            let path=root.join(name);
            fs::write(&path,b"unverified synthetic package member")?;
            assert!(check_dll_inventory(root).is_err(),"{name} cannot pass without the complete validated VISE bundle");
            fs::remove_file(path)?;
        }
        fs::write(root.join("foreign.dll"),b"not a VISE member")?;
        assert!(check_dll_inventory(root).is_err());
        Ok(())
    }


    #[test]
    fn public_ultrawide_exact_selector_is_play_only_and_explicit_resolution_wins() -> Result<()> {
        let exe = std::env::current_exe()?;
        let dir = tempfile::tempdir_in(exe.parent().unwrap())?;
        let base = dir.path().join("user/AppData/Local/rebirth");
        for (kind, toggle, resolution, expected) in [
            (Kind::Play, None, None, "0"),
            (Kind::Play, Some("0"), None, "0"),
            (Kind::Play, Some("1"), None, "1"),
            (Kind::Play, Some("1"), Some("1280x720"), "0"),
            (Kind::Play, Some("1"), Some("3440x1440"), "0"),
            (Kind::Shaders, Some("1"), None, "0"),
            (Kind::Shaders, Some("1"), Some("3440x1440"), "0"),
            (Kind::Profile, Some("1"), None, "0"),
        ] {
            let mut command=Command::new("never-spawn-fixture.exe");
            if let Some(toggle)=toggle { command.env("LARP_ULTRAWIDE",toggle); }
            if let Some(resolution)=resolution { command.env("LARP_RESOLUTION",resolution); }
            sanitize_command(&mut command,&base,kind,None,None)?;
            let output=command.get_envs().find(|(name,_)| *name=="LARP_ULTRAWIDE").and_then(|(_,value)|value);
            assert_eq!(output,Some(std::ffi::OsStr::new(expected)), "{kind:?} {toggle:?} {resolution:?}");
            let size=command.get_envs().find(|(name,_)| *name=="LARP_RESOLUTION").and_then(|(_,value)|value);
            assert_eq!(size,resolution.map(std::ffi::OsStr::new));
        }
        for (key,value) in [("larp_ultrawide","1"),("LARP_ULTRAWIDE","yes"),("LARP_ULTRAWIDE","2"),("LARP_ULTRAWIDE","outside/uw-options.ini")] {
            let mut command=Command::new("never-spawn-fixture.exe");
            command.env(key,value);
            assert!(sanitize_command(&mut command,&base,Kind::Play,None,None).is_err());
        }
        assert!(!base.join("install/ultrawide").exists());
        Ok(())
    }

    #[test]
    fn public_child_always_strips_untrusted_mod_environment_and_preparation_stays_off() -> Result<()> {
        let exe = std::env::current_exe()?;
        let dir = tempfile::tempdir_in(exe.parent().unwrap())?;
        let base = dir.path().join("user/AppData/Local/rebirth");
        fs::create_dir_all(base.join("install/mods"))?;
        let mut pe = vec![0u8;512];
        pe[..2].copy_from_slice(b"MZ");
        pe[60..64].copy_from_slice(&64u32.to_le_bytes());
        pe[64..68].copy_from_slice(b"PE\0\0");
        pe[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        pe[70..72].copy_from_slice(&1u16.to_le_bytes());
        pe[84..86].copy_from_slice(&240u16.to_le_bytes());
        pe[86..88].copy_from_slice(&0x2000u16.to_le_bytes());
        pe[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        fs::write(base.join("install/mods/test.dll"), pe)?;
        let selection = crate::rebirth_native_mod_policy::scan(&base)?;
        let mut command = Command::new("never-spawn-fixture.exe");
        let poison = |command: &mut Command| {
            command.env("larp_mods_dir", "outside").env("LARP_MODS_DIR_ONLY", "1")
                .env("larp_no_mods", "0").env("REBIRTH_MODS_INVENTORY", "untrusted")
                .env("REBIRTH_EXPERIMENTAL_RUNTIME", "dlss-nr-compat")
                .env("rebirth_experimental_proof_nonce", "inherited-or-preplanned-poison");
        };
        for kind in [Kind::Play, Kind::Shaders, Kind::Profile] {
            poison(&mut command);
            sanitize_command(&mut command, &base, kind, None,None)?;
            assert_eq!(command.get_envs().find(|(name,_)|name.eq_ignore_ascii_case("LARP_NO_MODS")).and_then(|(_,v)|v), Some(std::ffi::OsStr::new("1")));
            assert!(!command.get_envs().any(|(name,value)| value.is_some() && ["LARP_MODS_DIR","LARP_MODS_DIR_ONLY","REBIRTH_MODS_INVENTORY","REBIRTH_EXPERIMENTAL_RUNTIME","REBIRTH_EXPERIMENTAL_PROOF_NONCE"].iter().any(|key| name.eq_ignore_ascii_case(key))));
            // A new planner supplies only LARP_* variables before sanitization.
            command = Command::new("never-spawn-fixture.exe");
        }
        assert!(sanitize_command(&mut command,&base,Kind::Shaders,Some(&selection),None).is_err());
        poison(&mut command);
        sanitize_command(&mut command,&base,Kind::Play,Some(&selection),None)?;
        assert_eq!(command.get_envs().find(|(name,_)| *name == "LARP_NO_MODS").and_then(|(_,v)|v),Some(std::ffi::OsStr::new("0")));
        assert_eq!(command.get_envs().find(|(name,_)| *name == "REBIRTH_MODS_INVENTORY").and_then(|(_,v)|v),Some(std::ffi::OsStr::new(&selection.digest)));
        assert!(!command.get_envs().any(|(name,value)| value.is_some() && name.eq_ignore_ascii_case("REBIRTH_EXPERIMENTAL_PROOF_NONCE")));
        Ok(())
    }
}
