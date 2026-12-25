use super::*;
use std::{
    ffi::OsStr,
    fs,
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::null_mut,
};
use windows_sys::Win32::{
    Security::*,
    Storage::FileSystem::*,
    System::{
        LibraryLoader::{
            LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
            SetDefaultDllDirectories,
        },
        SystemInformation::GetWindowsDirectoryW,
        Threading::*,
    },
    UI::Shell::GetUserProfileDirectoryW,
};
fn checked(b: i32) -> io::Result<()> {
    if b == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn local_base() -> io::Result<PathBuf> {
    // GetUserProfileDirectoryW resolves the profile of the real primary token, not the child's
    // redirected USERPROFILE or LOCALAPPDATA. This native baseline supports only the default
    // non-redirected local profile arrangement; a different install must fail the exact path check.
    let mut raw = null_mut();
    checked(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) })?;
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut path = [0u16; 32768];
    let mut n = path.len() as u32;
    checked(unsafe { GetUserProfileDirectoryW(token.as_raw_handle(), path.as_mut_ptr(), &mut n) })?;
    if n < 2 || n as usize > path.len() || path[n as usize - 1] != 0 {
        return Err(denied("Invalid Windows token profile directory"));
    }
    let profile = PathBuf::from(OsString::from_wide(&path[..n as usize - 1]));
    Ok(profile
        .join("AppData")
        .join("Local")
        .join(ID)
        .join("playtest"))
}
fn windows_dir() -> io::Result<PathBuf> {
    let mut s = [0u16; 32768];
    let n = unsafe { GetWindowsDirectoryW(s.as_mut_ptr(), s.len() as _) } as usize;
    if n == 0 || n >= s.len() {
        return Err(denied("Cannot resolve Windows directory"));
    }
    Ok(PathBuf::from(OsString::from_wide(&s[..n])))
}
pub(super) fn plain(path: &Path, directory: bool) -> io::Result<()> {
    for p in path.ancestors() {
        let m = fs::symlink_metadata(p)?;
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || if directory || p != path {
                !m.is_dir()
            } else {
                !m.is_file()
            }
        {
            return Err(denied("Linked/incorrect path component"));
        }
    }
    Ok(())
}
fn same(p: &Path, q: &Path) -> bool {
    p.as_os_str().eq_ignore_ascii_case(q.as_os_str())
}
fn within_or_equal(p: &Path, q: &Path) -> bool {
    let p = p.to_string_lossy().to_lowercase();
    let q = q.to_string_lossy().to_lowercase();
    Path::new(&p).starts_with(Path::new(&q))
}
/// Derive the drive variable from the Windows API's directory, never from
/// the incoming process environment. It is a DOS drive designator (e.g. C:),
/// not a rooted path, and an unknown or non-local prefix fails closed.
fn windows_drive(windows: &Path) -> io::Result<OsString> {
    use std::path::{Component, Prefix};
    let mut components = windows.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(denied("Windows directory has no local drive"));
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        return Err(denied("Windows directory has no local drive"));
    };
    if !matches!(components.next(), Some(Component::RootDir)) {
        return Err(denied("Windows directory is not absolute"));
    }
    Ok(OsString::from(format!("{}:", char::from(drive.to_ascii_uppercase()))))
}

fn check_environment(
    install: &Path,
    session: &Path,
    windows: &Path,
    env: &[(OsString, OsString)],
) -> io::Result<()> {
    let lookup = |name: &str| -> Option<&OsStr> {
        let mut values = env
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_os_str());
        let value = values.next()?;
        if values.next().is_some() {
            None
        } else {
            Some(value)
        }
    };
    // Optional at launch only. The internal runner skips ultrawide patches, so
    // accept exactly the title's stock 16:9 outputs. Never copy arbitrary overrides.
    let resolution = lookup("LARP_RESOLUTION");
    if let Some(value) = resolution
        && !matches!(
            value.to_str(),
            Some("1280x720" | "1664x936" | "1920x1080" | "2560x1440" | "3840x2160")
        )
    {
        return Err(denied("Unsupported native playtest resolution"));
    }
    // The diagnostic opt-in is atomic: neither key may appear by itself,
    // with a different value, or more than once (lookup rejects duplicates).
    let diagnostics = FRAME_TIME_DIAGNOSTICS
        .iter()
        .any(|(name, _)| env.iter().any(|(key, _)| key.eq_ignore_ascii_case(*name)));
    if diagnostics
        && FRAME_TIME_DIAGNOSTICS
            .iter()
            .any(|(name, value)| lookup(name) != Some(OsStr::new(*value)))
    {
        return Err(denied("Invalid frametime diagnostics pair"));
    }
    // One fixed CPU scheduling experiment. Reject duplicates as well as
    // malformed values, and don't mix it with timing instrumentation.
    let thin_cap = env
        .iter()
        .any(|(key, _)| key.eq_ignore_ascii_case(THIN_CAP_16T.0));
    if thin_cap && lookup(THIN_CAP_16T.0) != Some(OsStr::new(THIN_CAP_16T.1)) {
        return Err(denied("Invalid 16T cap opt-in"));
    }
    if thin_cap && diagnostics {
        return Err(denied(
            "16T cap and frametime diagnostics cannot be combined",
        ));
    }
    let extra = if diagnostics {
        FRAME_TIME_DIAGNOSTICS.len()
    } else {
        0
    };
    if env.len() != KEYS.len() + usize::from(resolution.is_some()) + extra + usize::from(thin_cap)
        || env
            .iter()
            .any(|(key, _)| !key.to_str().is_some_and(known_key))
    {
        return Err(denied("Unlisted/missing inherited environment variable"));
    }
    // NGX and Streamline need the system-drive expansion for ProgramData.
    // Validate only the exact designator for the native Windows directory;
    // never allow arbitrary ProgramData/ALLUSERSPROFILE or inherited paths.
    let drive = windows_drive(windows)?;
    if !lookup("SYSTEMDRIVE").is_some_and(|value| value.eq_ignore_ascii_case(drive.as_os_str())) {
        return Err(denied("Invalid SYSTEMDRIVE"));
    }
    for (key, val) in [
        ("LOCALAPPDATA", session.join("Local")),
        ("APPDATA", session.join("Roaming")),
        ("TEMP", session.join("Temp")),
        ("TMP", session.join("Temp")),
        ("USERPROFILE", session.to_owned()),
        ("SYSTEMROOT", windows.to_owned()),
        ("WINDIR", windows.to_owned()),
        ("PATH", windows.join("System32")),
        ("LARP_DLSS_PATH", install.join("dlss")),
    ] {
        if !lookup(key).is_some_and(|p| same(Path::new(p), &val)) {
            return Err(denied(&format!("Invalid {key}")));
        }
        plain(&val, true)?;
    }
    if lookup("LARP_NO_MODS") != Some(OsStr::new("1"))
        || lookup("LARP_UPSCALER") != Some(OsStr::new("on"))
    {
        return Err(denied(
            "Internal playtest requires disabled mods and staged upscalers",
        ));
    }
    Ok(())
}
pub(super) fn one_regular_link(p: &Path) -> io::Result<()> {
    let handle = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(p)?;
    let mut inf: BY_HANDLE_FILE_INFORMATION = Default::default();
    checked(unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut inf) })?;
    if inf.nNumberOfLinks != 1
        || inf.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY) != 0
    {
        return Err(denied("External hardlink or redirected input refused"));
    }
    Ok(())
}
// Metadata and FILE_READ_ATTRIBUTES only. Bounded inventory; never follow a link,
// and do not treat metadata validation as an OS security boundary. A failed enumeration refuses.
fn audit_tree(root: &Path, mut visit: impl FnMut(&Path, bool) -> io::Result<()>) -> io::Result<()> {
    plain(root, true)?;
    let mut stack = vec![root.to_owned()];
    let mut count = 1usize;
    while let Some(dir) = stack.pop() {
        plain(&dir, true)?;
        visit(&dir, true)?;
        for item in fs::read_dir(dir)? {
            count += 1;
            if count > 1_000_000 {
                return Err(denied("Input inventory exceeds supported limit"));
            }
            let p = item?.path();
            let m = fs::symlink_metadata(&p)?;
            if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(denied("Redirected title entry"));
            }
            if m.is_dir() {
                stack.push(p)
            } else if m.is_file() {
                one_regular_link(&p)?;
                visit(&p, false)?
            } else {
                return Err(denied("Unsupported game input type"));
            }
        }
    }
    Ok(())
}
fn canonical_fixed_dir(p: &Path) -> io::Result<()> {
    plain(p, true)?;
    let absolute = fs::canonicalize(p)?;
    let canonical = absolute
        .to_str()
        .ok_or_else(|| denied("Invalid canonical path"))?;
    let canonical = canonical.strip_prefix(r"\\?\").unwrap_or(canonical);
    if !same(p, Path::new(canonical)) {
        return Err(denied("Aliases or noncanonical paths are not allowed"));
    }
    let root = p
        .ancestors()
        .last()
        .ok_or_else(|| denied("Missing volume root"))?;
    let wide: Vec<_> = std::os::windows::ffi::OsStrExt::encode_wide(root.as_os_str())
        .chain([0])
        .collect();
    if unsafe { GetDriveTypeW(wide.as_ptr()) } != 3
    /* DRIVE_FIXED */
    {
        return Err(denied("Playtest requires fixed local disks"));
    }
    Ok(())
}
fn validate_launch(
    args: &[OsString],
    base: &Path,
    exe: &Path,
    cwd: &Path,
    windows: &Path,
    env: &[(OsString, OsString)],
) -> io::Result<Verified> {
    let game = title_root(args)?;
    let install = base.join("install");
    let session = base.join("session");
    if within_or_equal(base, &game)
        || within_or_equal(
            &game,
            base.parent().ok_or_else(|| denied("No profile root"))?,
        )
    {
        return Err(denied("Game and profile must not overlap"));
    }
    if !same(exe, &install.join(RUNNER)) || !same(cwd, &install) {
        return Err(denied(
            "Runner path or current directory differs from staged install",
        ));
    }
    check_environment(&install, &session, windows, env)?;
    let local = session.join("Local").join(ID);
    let data = local.join("data");
    let cache = local.join("cache");
    let title = game.join(TITLE);
    for p in [base, &install, &game, &data, &cache] {
        canonical_fixed_dir(p)?;
    }
    for p in [&title, &install.join(RUNNER)] {
        plain(p, false)?;
        one_regular_link(p)?;
    }
    audit_tree(&game, |_, _| Ok(()))?;
    audit_tree(&session, |_, _| Ok(()))?;
    super::runtime_paths::frozen_install(&install)?;
    Ok(Verified {
        title,
        data,
        cache,
        _session_lock: None,
    })
}
// OS sharing lock on a single empty file. This prevents our own internal runner from
// opening the same session twice; it does not sandbox unrelated native processes.
fn lock_session(session: &Path) -> io::Result<fs::File> {
    plain(session, true)?;
    let path = session.join("playtest.lock");
    match fs::symlink_metadata(&path) {
        Ok(m)
            if !m.is_file()
                || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                || m.len() != 0 =>
        {
            return Err(denied("Unexpected playtest lock file"));
        }
        Ok(_) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)?;
    let mut info: BY_HANDLE_FILE_INFORMATION = Default::default();
    checked(unsafe { GetFileInformationByHandle(lock.as_raw_handle(), &mut info) })?;
    if info.nNumberOfLinks != 1
        || info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY) != 0
        || info.nFileSizeHigh != 0
        || info.nFileSizeLow != 0
    {
        return Err(denied("Linked or unexpected playtest lock refused"));
    }
    Ok(lock)
}
pub fn authorize(args: &[OsString]) -> io::Result<Verified> {
    // Reject malformed requests before touching any title path.
    title_root(args)?;
    let base = local_base()?;
    let mut verified = validate_launch(
        args,
        &base,
        &std::env::current_exe()?,
        &std::env::current_dir()?,
        &windows_dir()?,
        &std::env::vars_os().collect::<Vec<_>>(),
    )?;
    // Restricts implicit DLL searches only, not deliberate native loads or driver internals.
    checked(unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)
    })?;
    // Network policy belongs to the operator's per-executable firewall rule, checked by the wrapper.
    verified._session_lock = Some(lock_session(&base.join("session"))?);
    Ok(verified)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_anchor_survives_child_environment_redirection() {
        const EXPECT: &str = "REBIRTH_UNIT_EXPECTED_PROFILE_ANCHOR";
        if let Some(expected) = std::env::var_os(EXPECT) {
            assert_eq!(local_base().unwrap(), PathBuf::from(expected));
            return;
        }
        let actual = local_base().unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "win::tests::profile_anchor_survives_child_environment_redirection",
            ])
            .env(EXPECT, &actual)
            .env("USERPROFILE", r"X:\invented-session-profile")
            .env("LOCALAPPDATA", r"X:\invented-session-local")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "OS profile anchor changed in redirected child: {}",
            String::from_utf8_lossy(&result.stdout)
        );
    }
}

#[cfg(test)]
mod tree_tests {
    use super::*;
    #[test]
    fn all_nested_files_are_checked_and_hardlinks_refused() {
        let root = std::env::temp_dir().join(format!(
            "rebirth-tree-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let sub = root.join("inner");
        fs::create_dir(&sub).unwrap();
        let exe = root.join("game.exe");
        let other = sub.join("other.dll");
        fs::write(&exe, b"exe").unwrap();
        fs::write(&other, b"data").unwrap();
        let mut all = Vec::new();
        audit_tree(&root, |p, _| {
            all.push(p.to_path_buf());
            Ok(())
        })
        .unwrap();
        for p in [&root, &sub, &exe, &other] {
            assert!(all.contains(p));
        }
        assert!(
            audit_tree(&root, |p, _| if p == other {
                Err(denied("nested fixture rejected"))
            } else {
                Ok(())
            })
            .is_err()
        );
        let link = sub.join("alias.dll");
        fs::hard_link(&other, &link).unwrap();
        assert!(audit_tree(&root, |_, _| Ok(())).is_err());
        fs::remove_file(link).unwrap();
        fs::remove_file(other).unwrap();
        fs::remove_file(exe).unwrap();
        fs::remove_dir(sub).unwrap();
        fs::remove_dir(root).unwrap();
    }
}

#[cfg(test)]
mod simple_tests {
    use super::*;
    #[test]
    fn system_drive_is_derived_only_from_an_absolute_local_dos_path() {
        assert_eq!(windows_drive(Path::new(r"d:\Windows")).unwrap(), "D:");
        assert_eq!(windows_drive(Path::new(r"C:\Windows")).unwrap(), "C:");
        for invalid in [r"C:Windows", "C:", r"\Windows", r"\\server\share\Windows", r"\\?\C:\Windows", ""] {
            assert!(windows_drive(Path::new(invalid)).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn one_session_handle_is_exclusive_until_released() {
        let path = std::env::temp_dir().join(format!(
            "rebirth-run-lock-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        let first = lock_session(&path).unwrap();
        assert!(lock_session(&path).is_err());
        drop(first);
        drop(lock_session(&path).unwrap());
        fs::remove_file(path.join("playtest.lock")).unwrap();
        fs::remove_dir(path).unwrap();
    }
    #[test]
    fn ordinary_writable_fixture_accepts_only_the_exact_local_launch() {
        let temp_base = fs::canonicalize(std::env::temp_dir()).unwrap();
        let temp_base = Path::new(
            temp_base
                .to_str()
                .unwrap()
                .strip_prefix(r"\\?\")
                .unwrap_or(temp_base.to_str().unwrap()),
        );
        let temp = temp_base.join(format!(
            "rebirth-simple-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let base = temp.join(ID).join("playtest");
        let install = base.join("install");
        let session = base.join("session");
        let local = session.join("Local").join(ID);
        let game = temp.join("game");
        let windows = temp.join("Windows");
        // The canonical fixture is on a local drive. Derive the expected
        // prefix independently of the environment validator under test.
        let drive_value = windows.to_str().unwrap()[..2].to_owned();
        for p in [
            install.join("D3D12"),
            install.join("dlss"),
            install.join("xess"),
            install.join("streamline"),
            install.join("shader-replace").join("nvidia-od"),
            local.join("data"),
            local.join("cache"),
            session.join("Temp"),
            session.join("Roaming"),
            game.clone(),
            windows.join("System32"),
        ] {
            fs::create_dir_all(p).unwrap();
        }
        let exe = install.join(RUNNER);
        for p in [
            &exe,
            &game.join(TITLE),
            &install.join("D3D12").join("D3D12Core.dll"),
            &install.join("D3D12").join("LICENSE.txt"),
            &install.join("dlss").join("nvngx_dlss.dll"),
            &install.join("xess").join("libxess.dll"),
            &install.join("xess").join("libxess_fg.dll"),
            &install.join("xess").join("libxell.dll"),
            &install.join("streamline").join("nvngx_dlssg.dll"),
            &install.join("streamline").join("sl.common.dll"),
            &install.join("streamline").join("sl.dlss_g.dll"),
            &install.join("streamline").join("sl.interposer.dll"),
            &install.join("streamline").join("sl.pcl.dll"),
            &install.join("streamline").join("sl.reflex.dll"),
        ] {
            fs::write(p, b"fixture").unwrap();
        }
        for i in 0..198 {
            fs::write(
                install
                    .join("shader-replace")
                    .join(format!("{i:016x}.compute.dxil")),
                b"fixture",
            )
            .unwrap();
        }
        // This is deliberately an ordinary writable fixture: no restricted tokens or DACL changes.
        let env: Vec<(OsString, OsString)> = [
            ("LOCALAPPDATA", session.join("Local")),
            ("APPDATA", session.join("Roaming")),
            ("TEMP", session.join("Temp")),
            ("TMP", session.join("Temp")),
            ("USERPROFILE", session.clone()),
            ("SYSTEMROOT", windows.clone()),
            ("WINDIR", windows.clone()),
            ("SYSTEMDRIVE", PathBuf::from(drive_value.as_str())),
            ("PATH", windows.join("System32")),
            ("LARP_NO_MODS", PathBuf::from("1")),
            ("LARP_UPSCALER", PathBuf::from("on")),
            ("LARP_DLSS_PATH", install.join("dlss")),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into_os_string()))
        .collect();
        let args = vec![
            OsString::from("internal-playtest"),
            OsString::from("--game-dir"),
            game.clone().into_os_string(),
        ];
        let check = |args: &[OsString], exe: &Path, cwd: &Path, env: &[(OsString, OsString)]| {
            validate_launch(args, &base, exe, cwd, &windows, env)
        };
        let result = check(&args, &exe, &install, &env).unwrap();
        assert_eq!(result.data, local.join("data"));
        assert_eq!(result.cache, local.join("cache"));
        let drive_index = env.iter().position(|(key, _)| key == "SYSTEMDRIVE").unwrap();
        let mut lower = env.clone();
        lower[drive_index] = ("systemdrive".into(), drive_value.to_ascii_lowercase().into());
        assert!(check_environment(&install, &session, &windows, &lower).is_ok());

        let mut missing_drive = env.clone();
        missing_drive.remove(drive_index);
        assert!(check_environment(&install, &session, &windows, &missing_drive).is_err());
        let mut duplicate_drive = env.clone();
        // Retain the exact key count while duplicating a differently cased key.
        duplicate_drive[0] = ("systemdrive".into(), drive_value.clone().into());
        assert!(check_environment(&install, &session, &windows, &duplicate_drive).is_err());
        let wrong_drive = if drive_value.eq_ignore_ascii_case("Z:") { "Y:" } else { "Z:" };
        for malformed in [
            String::new(),
            wrong_drive.to_owned(),
            format!("{drive_value}\\"),
            format!("{drive_value}Windows"),
            format!("{drive_value} "),
            drive_value[..1].to_owned(),
            r"\\server\share".to_owned(),
        ] {
            let mut invalid = env.clone();
            invalid[drive_index].1 = malformed.clone().into();
            assert!(check_environment(&install, &session, &windows, &invalid).is_err(), "{malformed:?}");
        }
        for unrelated in ["ProgramData", "ALLUSERSPROFILE"] {
            let mut extra = env.clone();
            extra.push((unrelated.into(), temp.as_os_str().to_owned()));
            assert!(check_environment(&install, &session, &windows, &extra).is_err());
        }
        // Frametime instrumentation is an exact optional pair, with or without
        // the independent native resolution choice. No general logging knobs.
        let mut traced = env.clone();
        traced.extend([
            ("LARP_LOG_HITCH_DETAIL".into(), "1".into()),
            ("LARP_THIN_TRACE_MS".into(), "10".into()),
        ]);
        assert!(
            check(&args, &exe, &install, &traced).is_ok(),
            "exact frametime diagnostics pair rejected"
        );
        let hitch = traced.len() - 2;
        let thin = traced.len() - 1;
        let mut traced_sized = traced.clone();
        traced_sized.push(("LARP_RESOLUTION".into(), "1280x720".into()));
        assert!(check(&args, &exe, &install, &traced_sized).is_ok());

        for (index, value) in [
            (hitch, ""),
            (hitch, "0"),
            (hitch, "true"),
            (hitch, "1 "),
            (thin, ""),
            (thin, "0"),
            (thin, "1"),
            (thin, "100"),
            (thin, "010"),
            (thin, "10 "),
            (thin, "10.0"),
        ] {
            let mut invalid = traced.clone();
            invalid[index].1 = value.into();
            assert!(
                check_environment(&install, &session, &windows, &invalid).is_err(),
                "{index}: {value:?}"
            );
        }
        for index in [hitch, thin] {
            let mut partial = traced.clone();
            partial.remove(index);
            assert!(check_environment(&install, &session, &windows, &partial).is_err());
            partial.push(("LARP_RESOLUTION".into(), "1280x720".into()));
            assert!(check_environment(&install, &session, &windows, &partial).is_err());
        }
        for (index, key) in [
            (hitch, "larp_log_hitch_detail"),
            (thin, "larp_thin_trace_ms"),
        ] {
            let mut duplicate = traced.clone();
            duplicate[0] = (key.into(), traced[index].1.clone());
            assert!(check_environment(&install, &session, &windows, &duplicate).is_err());
            let mut lower = traced.clone();
            lower[index].0 = key.into();
            assert!(check_environment(&install, &session, &windows, &lower).is_ok());
        }
        for key in [
            "LARP_HITCH_MS",
            "LARP_LOG_FILE",
            "LARP_LOG",
            "LARP_CARD_TIMES",
        ] {
            let mut extra = traced_sized.clone();
            extra.push((key.into(), "1".into()));
            assert!(check_environment(&install, &session, &windows, &extra).is_err());
        }
        let mut missing = traced.clone();
        missing.remove(0);
        assert!(check_environment(&install, &session, &windows, &missing).is_err());

        // The CPU A/B uses only the existing exact opt-in, never an
        // arbitrary worker count or the frametime instrumentation.
        let mut capped = env.clone();
        capped.push(("LARP_THIN_CAP_16T".into(), "1".into()));
        assert!(
            check(&args, &exe, &install, &capped).is_ok(),
            "exact 16T cap rejected"
        );
        let cap = capped.len() - 1;
        let mut capped_sized = capped.clone();
        capped_sized.push(("LARP_RESOLUTION".into(), "1280x720".into()));
        assert!(check(&args, &exe, &install, &capped_sized).is_ok());

        for value in ["", "0", "true", "on", "01", "1 ", "2", "6", "8"] {
            let mut invalid = capped.clone();
            invalid[cap].1 = value.into();
            assert!(
                check_environment(&install, &session, &windows, &invalid).is_err(),
                "{value:?}"
            );
        }
        let mut lower = capped.clone();
        lower[cap].0 = "larp_thin_cap_16t".into();
        assert!(check_environment(&install, &session, &windows, &lower).is_ok());
        let mut duplicate = capped.clone();
        duplicate[0] = ("larp_thin_cap_16t".into(), "1".into());
        assert!(check_environment(&install, &session, &windows, &duplicate).is_err());
        let mut duplicate = capped.clone();
        duplicate.push(("larp_thin_cap_16t".into(), "1".into()));
        assert!(check_environment(&install, &session, &windows, &duplicate).is_err());
        for mut combined in [traced.clone(), traced_sized.clone()] {
            combined.push(("LARP_THIN_CAP_16T".into(), "1".into()));
            assert!(check_environment(&install, &session, &windows, &combined).is_err());
        }
        for key in [
            "LARP_THIN_THREADS",
            "LARP_THIN_CORES",
            "LARP_THIN_PRIORITY",
            "LARP_THIN_CAP_16T_EXTRA",
        ] {
            let mut extra = capped_sized.clone();
            extra.push((key.into(), "1".into()));
            assert!(check_environment(&install, &session, &windows, &extra).is_err());
        }
        let mut missing = capped.clone();
        missing.remove(0);
        assert!(check_environment(&install, &session, &windows, &missing).is_err());

        // The native output remains an independent optional key.
        let mut sized = env.clone();
        sized.push(("LARP_RESOLUTION".into(), "1280x720".into()));
        assert!(
            check(&args, &exe, &install, &sized).is_ok(),
            "720p launch rejected"
        );
        let requested = sized.len() - 1;
        for native in ["1664x936", "1920x1080", "2560x1440", "3840x2160"] {
            sized[requested].1 = native.into();
            assert!(
                check_environment(&install, &session, &windows, &sized).is_ok(),
                "{native}"
            );
        }
        for invalid in ["", "720p", "1280X720", "1280x720 ", "1600x900", "9999x9999"] {
            sized[requested].1 = invalid.into();
            assert!(
                check_environment(&install, &session, &windows, &sized).is_err(),
                "{invalid}"
            );
        }
        sized[requested].1 = "1280x720".into();
        let mut extra = sized.clone();
        extra.push(("LARP_DATA_DIR".into(), temp.as_os_str().to_owned()));
        assert!(check_environment(&install, &session, &windows, &extra).is_err());
        let mut duplicate = sized.clone();
        duplicate[0] = ("larp_resolution".into(), "1920x1080".into());
        assert!(check_environment(&install, &session, &windows, &duplicate).is_err());
        sized.remove(0);
        assert!(check_environment(&install, &session, &windows, &sized).is_err());
        // NVIDIA's driver creates these empty folders beside the executable.
        // File-bearing or redirected subtrees are not part of that exception.
        let driver = install.join("NVIDIA Corporation");
        let umdlogs = driver.join("umdlogs");
        fs::create_dir_all(&umdlogs).unwrap();
        assert!(check(&args, &exe, &install, &env).is_ok());
        fs::write(umdlogs.join("unexpected.dll"), b"fixture").unwrap();
        assert!(check(&args, &exe, &install, &env).is_err());
        fs::remove_file(umdlogs.join("unexpected.dll")).unwrap();
        fs::create_dir(driver.join("unexpected")).unwrap();
        assert!(check(&args, &exe, &install, &env).is_err());
        fs::remove_dir(driver.join("unexpected")).unwrap();
        fs::remove_dir(&umdlogs).unwrap();
        assert!(check(&args, &exe, &install, &env).is_err());
        fs::remove_dir(&driver).unwrap();

        for missing in [
            install.join("streamline").join("sl.interposer.dll"),
            install.join("xess").join("libxell.dll"),
            install.join("xess").join("libxess_fg.dll"),
        ] {
            fs::remove_file(&missing).unwrap();
            assert!(check(&args, &exe, &install, &env).is_err());
            fs::write(&missing, b"fixture").unwrap();
        }
        let extra_streamline = install.join("streamline").join("unlisted.dll");
        fs::write(&extra_streamline, b"fixture").unwrap();
        assert!(check(&args, &exe, &install, &env).is_err());
        fs::remove_file(extra_streamline).unwrap();

        for (key, value) in [
            ("LARP_DLSS_PATH", game.clone().into_os_string()),
            ("LARP_UPSCALER", "off".into()),
            ("LARP_NO_MODS", "0".into()),
        ] {
            let mut wrong = env.clone();
            wrong.iter_mut().find(|(k, _)| k == key).unwrap().1 = value;
            assert!(check(&args, &exe, &install, &wrong).is_err(), "{key}");
        }
        let sr = install.join("xess").join("libxess.dll");
        fs::remove_file(&sr).unwrap();
        assert!(check(&args, &exe, &install, &env).is_err());
        fs::write(&sr, b"fixture").unwrap();
        let extra = install.join("dlss").join("nvngx_dlssd.dll");
        fs::write(&extra, b"fixture").unwrap();
        assert!(check(&args, &exe, &install, &env).is_err());
        fs::remove_file(&extra).unwrap();
        assert!(check(&args, &exe, &game, &env).is_err());
        assert!(check(&args, &game.join(TITLE), &install, &env).is_err());
        let mut bad = env.clone();
        bad.push(("LARP_MFG_UNLOCKER".into(), "external.dll".into()));
        assert!(check(&args, &exe, &install, &bad).is_err());
        let mut bad = env.clone();
        bad[0].1 = game.clone().into_os_string();
        assert!(check(&args, &exe, &install, &bad).is_err());
        let mut overlap = args.clone();
        overlap[2] = session.clone().into_os_string();
        assert!(check(&overlap, &exe, &install, &env).is_err());
        let alias = local.join("cache").join("link.dat");
        fs::hard_link(game.join(TITLE), &alias).unwrap();
        assert!(check(&args, &exe, &install, &env).is_err());
        fs::remove_file(alias).unwrap();
        fs::write(install.join("SDL3.dll"), b"fixture").unwrap();
        assert!(check(&args, &exe, &install, &env).is_err());
        fs::remove_dir_all(&temp).unwrap();
    }
}
