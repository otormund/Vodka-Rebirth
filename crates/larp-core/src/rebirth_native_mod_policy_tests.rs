use super::*;

const BUILD: &str = "abcdef123456-20261225000000";

#[test]
fn approval_has_one_canonical_format_and_never_treats_old_flags_as_opt_in() {
    assert!(Approval::decode(b"off\n").unwrap().is_none());
    for data in [b"".as_slice(), b"false", b"true", b"{\"disableNativeMods\":false}", b"REBIRTH-NATIVE-MODS/1\n"] {
        assert!(Approval::decode(data).is_err());
    }
    let approval = Approval { build_id: BUILD.to_owned(), inventory_digest: "a".repeat(64) };
    assert_eq!(Approval::decode(approval.encode().as_bytes()).unwrap(), Some(approval.clone()));
    assert!(Approval::decode(format!("{}extra\n", approval.encode()).as_bytes()).is_err());
    assert!(Approval::decode(approval.encode().replace(BUILD, "dev").as_bytes()).is_err());
}

#[test]
fn unsafe_and_unreviewed_native_loader_names_are_refused() {
    for name in ["../evil.dll", "file.dll:stream", "CON.dll", "mod.dll ", "mod.dll.", "xinput1_4.dll",
        "vise_core.dll", "ViceHook.dll", "D3D12Core.dll", "nvngx_dlss.dll", "winmm.dll", "dxgi.dll", "sdl3.dll"] {
        assert!(!approved_name(name), "{name}");
    }
    assert!(approved_name("Trusted Mod.asi"));
    assert!(approved_name("helper-v2.dll"));
}

#[cfg(windows)]
fn fixture_pe(marker: u8) -> Vec<u8> {
    // Header-only fake PE. Never pass it to a real loader.
    let mut bytes = vec![0u8; 512];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[0x3c..0x40].copy_from_slice(&64u32.to_le_bytes());
    bytes[64..68].copy_from_slice(b"PE\0\0");
    bytes[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
    bytes[70..72].copy_from_slice(&1u16.to_le_bytes());
    bytes[84..86].copy_from_slice(&240u16.to_le_bytes());
    bytes[86..88].copy_from_slice(&0x2000u16.to_le_bytes());
    bytes[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
    bytes[511] = marker;
    bytes
}

#[cfg(windows)]
struct FixtureDir(PathBuf);

#[cfg(windows)]
impl FixtureDir {
    fn path(&self) -> &Path { &self.0 }
}

#[cfg(windows)]
impl Drop for FixtureDir {
    fn drop(&mut self) {
        // This name was exclusively created by this fixture. Test symlinks
        // are removed before normal completion.
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(windows)]
fn fixture() -> (FixtureDir, PathBuf) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // TEMP may use a short alias or a redirected sandbox; the test runner's
    // build directory is plain local storage, just as production requires.
    let exe = std::env::current_exe().unwrap();
    let base = exe.parent().unwrap();
    let temp = loop {
        let path = base.join(format!("rebirth-native-mod-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        match fs::create_dir(&path) {
            Ok(()) => break FixtureDir(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("{error}"),
        }
    };
    let mods = temp.path().join("install/mods");
    fs::create_dir_all(&mods).unwrap();
    (temp, mods)
}

#[cfg(windows)]
#[test]
fn consent_record_is_explicit_and_revocation_does_not_follow_links() {
    let (temp, mods) = fixture();
    let path = temp.path().join(CONSENT_FILE);
    write_approval(temp.path(), None).unwrap();
    assert!(!path.exists());
    fs::write(mods.join("test.asi"), fixture_pe(4)).unwrap();
    let selection = scan(temp.path()).unwrap();
    let approval = Approval::for_selection(BUILD, &selection).unwrap();
    write_approval(temp.path(), Some(&approval)).unwrap();
    assert_eq!(read_approval(temp.path()).unwrap(), Some(approval.clone()));
    write_approval(temp.path(), None).unwrap();
    assert!(read_approval(temp.path()).unwrap().is_none());
    fs::remove_file(&path).unwrap();
    let other = temp.path().join("unrelated");
    fs::write(&other, b"never change me").unwrap();
    fs::hard_link(&other, &path).unwrap();
    assert!(write_approval(temp.path(), None).is_err());
    assert!(write_approval(temp.path(), Some(&approval)).is_err());
    assert_eq!(fs::read(other).unwrap(), b"never change me");
}

#[cfg(windows)]
#[test]
fn exact_selected_files_are_pinned_and_changing_bytes_invalidates_approval() {
    let (temp, mods) = fixture();
    fs::write(mods.join("a.dll"), fixture_pe(1)).unwrap();
    fs::write(mods.join("b.asi"), fixture_pe(2)).unwrap();
    fs::write(mods.join("paused.asi.disabled"), b"not selected").unwrap();
    fs::write(temp.path().join("install/other.dll"), b"not a selected mod").unwrap();
    assert!(read_approval(temp.path()).unwrap().is_none());
    let selection = scan(temp.path()).unwrap();
    assert_eq!(selection.entries().iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["a.dll", "b.asi"]);
    assert_eq!(selection.paths().count(), 2);
    assert!(fs::rename(mods.join("a.dll"), mods.join("swapped.dll")).is_err());
    let approval = Approval::for_selection(BUILD, &selection).unwrap();
    assert!(approval.matches(BUILD, &selection));
    drop(selection);
    fs::write(mods.join("a.dll"), fixture_pe(3)).unwrap();
    let changed = scan(temp.path()).unwrap();
    assert!(!approval.matches(BUILD, &changed));
    drop(changed);
    fs::write(mods.join("a.dll"), fixture_pe(1)).unwrap();
    let original = scan(temp.path()).unwrap();
    assert!(!approval.matches("abcdef123456-20261225000001", &original));
}

#[cfg(windows)]
#[test]
fn linked_reserved_and_non_pe_files_never_appear_in_a_selection() {
    use std::os::windows::fs::{symlink_file, symlink_dir};
    let (temp, mods) = fixture();
    let outside = temp.path().join("outside.dll");
    fs::write(&outside, fixture_pe(4)).unwrap();
    let suspicious = mods.join("a.dll");
    symlink_file(&outside, &suspicious).unwrap();
    assert!(scan(temp.path()).is_err());
    fs::remove_file(&suspicious).unwrap();
    fs::hard_link(&outside, &suspicious).unwrap();
    assert!(scan(temp.path()).is_err());
    fs::remove_file(&suspicious).unwrap();
    fs::write(&suspicious, b"not a PE").unwrap();
    assert!(scan(temp.path()).is_err());
    fs::remove_file(&suspicious).unwrap();
    fs::write(mods.join("xinput1_4.dll"), fixture_pe(5)).unwrap();
    assert!(scan(temp.path()).is_err());
    fs::remove_file(mods.join("xinput1_4.dll")).unwrap();
    fs::remove_dir(&mods).unwrap();
    let external = temp.path().join("external");
    fs::create_dir(&external).unwrap();
    symlink_dir(&external, &mods).unwrap();
    assert!(scan(temp.path()).is_err());
    fs::remove_dir(mods).unwrap();
}


#[cfg(windows)]
fn vise_fixture(install: &Path, proxy_name: &str) {
    let mut proxy = fixture_pe(80);
    let marker = b"vise_core_bootstrap\0";
    proxy[320..320 + marker.len()].copy_from_slice(marker);
    let flag: Vec<u8> = "VISE_XINPUT_NO_BOOTSTRAP\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
    proxy[360..360 + flag.len()].copy_from_slice(&flag);
    let files = [("ViceHook.dll", fixture_pe(81)), ("vise_core.dll", fixture_pe(82)), ("xinput1_4.dll", proxy)];
    let mut hashes = serde_json::Map::new();
    for (name, bytes) in &files {
        let physical = if *name == "xinput1_4.dll" { proxy_name } else { name };
        fs::write(install.join(physical), bytes).unwrap();
        let sha = crate::rebirth_experimental_policy::windows_files::sha256(bytes.as_slice()).unwrap();
        hashes.insert(name.to_string(), serde_json::Value::String(sha));
    }
    fs::write(install.join(".vise-install-manifest.json"), serde_json::to_vec(&serde_json::json!({
        "schema":"vise.installer_manifest.v1", "bundle_name":"VISE-Runner-Bundle-0.9.8-windows-x64",
        "installed_files":["ViceHook.dll","vise_core.dll","xinput1_4.dll"], "file_hashes":hashes
    })).unwrap()).unwrap();
}

#[cfg(windows)]
#[test]
fn vise_bundle_and_enabled_plugins_are_in_digest_but_not_direct_mod_paths() {
    let (temp, mods) = fixture();
    let install = mods.parent().unwrap();
    vise_fixture(install, "xinput1_4.dll");
    fs::write(mods.join("ordinary.dll"), fixture_pe(7)).unwrap();
    let plugin_dir = install.join("user/addons");
    let scripts = install.join("user/code");
    fs::create_dir_all(&plugin_dir).unwrap();
    fs::create_dir_all(&scripts).unwrap();
    fs::write(install.join("vise.ini"), "\u{feff}[VISE]\r\nPLUGINS_DIR = user\\addons ; local\r\nscripts_dir=user/code # local\nenable_luau_watch=true\n").unwrap();
    fs::write(plugin_dir.join("vise-menu.asi"), fixture_pe(8)).unwrap();
    fs::write(plugin_dir.join("local.dll"), fixture_pe(9)).unwrap();
    fs::write(plugin_dir.join("disabled.asi.off"), b"disabled").unwrap();
    let script = scripts.join("session.luau");
    fs::write(&script, b"original script").unwrap();
    assert!(validate_vise_install(install).unwrap());
    let selected = scan(temp.path()).unwrap();
    assert_eq!(selected.vise_proxy(), Some(install.join("xinput1_4.dll").as_path()));
    assert_eq!(selected.paths().collect::<Vec<_>>(), [mods.join("ordinary.dll").as_path()]);
    assert_eq!(selected.entries().len(), 6);
    assert!(selected.entries().iter().any(|entry| entry.name.ends_with("/vise-menu.asi")));
    assert!(selected.entries().iter().any(|entry| entry.name.ends_with("/local.dll")));
    assert!(selected.entries().iter().all(|entry| !entry.name.contains("disabled") && !entry.name.ends_with(".luau")));
    assert!(fs::rename(plugin_dir.join("local.dll"), plugin_dir.join("changed.dll")).is_err());
    fs::write(&script, b"script edit must remain possible").unwrap();
    fs::write(install.join("vise.ini"), "plugins_dir=user/addons\nscripts_dir=user/code\nenable_luau_watch=false\n").unwrap();
    assert!(selected.recheck_vise_plugin_path().is_ok());
    let approval = Approval::for_selection(BUILD, &selected).unwrap();
    drop(selected);
    let scripts_changed = scan(temp.path()).unwrap();
    assert!(approval.matches(BUILD, &scripts_changed));
    drop(scripts_changed);
    fs::write(plugin_dir.join("local.dll"), fixture_pe(10)).unwrap();
    assert!(!approval.matches(BUILD, &scan(temp.path()).unwrap()));
}

#[cfg(windows)]
#[test]
fn vise_disabled_proxy_is_recognized_but_not_selected_and_duplicate_fails() {
    for disabled in ["xinput1_4.dll.off", "xinput1_4.dll.disabled"] {
        let (temp, mods) = fixture();
        let install = mods.parent().unwrap();
        vise_fixture(install, disabled);
        assert!(validate_vise_install(install).unwrap());
        let selection = scan(temp.path()).unwrap();
        assert!(selection.vise_proxy().is_none());
        assert!(selection.entries().is_empty());
        drop(selection);
        fs::copy(install.join(disabled), install.join("xinput1_4.dll")).unwrap();
        assert!(validate_vise_install(install).is_err());
        assert!(scan(temp.path()).is_err());
    }
}

#[cfg(windows)]
#[test]
fn vise_requires_exact_claimed_root_bundle_and_rejects_partial_or_linked_members() {
    let (temp, mods) = fixture();
    let install = mods.parent().unwrap();
    assert!(!validate_vise_install(install).unwrap());
    fs::write(install.join("xinput1_4.dll"), fixture_pe(11)).unwrap();
    assert!(validate_vise_install(install).is_err());
    fs::remove_file(install.join("xinput1_4.dll")).unwrap();
    vise_fixture(install, "xinput1_4.dll");
    assert!(validate_vise_install(install).unwrap());
    fs::write(install.join("vise_core.dll"), fixture_pe(12)).unwrap();
    assert!(validate_vise_install(install).is_err());
    vise_fixture(install, "xinput1_4.dll");
    fs::remove_file(install.join("xinput1_4.dll")).unwrap();
    let outside = install.join("unrelated.dll");
    fs::write(&outside, fixture_pe(13)).unwrap();
    fs::hard_link(&outside, install.join("xinput1_4.dll")).unwrap();
    assert!(validate_vise_install(install).is_err());
}

#[cfg(windows)]
#[test]
fn vise_plugin_dir_is_local_and_ordinary_vicehook_does_not_duplicate_root_host() {
    let (temp, mods) = fixture();
    let install = mods.parent().unwrap();
    fs::write(mods.join("ViceHook.dll"), fixture_pe(14)).unwrap();
    fs::write(mods.join("example.asi"), fixture_pe(15)).unwrap();
    let standalone = scan(temp.path()).unwrap();
    assert!(standalone.vise_proxy().is_none());
    assert_eq!(standalone.paths().count(), 2);
    drop(standalone);
    vise_fixture(install, "xinput1_4.dll");
    assert!(scan(temp.path()).is_err(), "two active ViceHook hosts");
    fs::remove_file(mods.join("ViceHook.dll")).unwrap();
    for value in ["../escape", "D:\\other", "D3D12", "dlss-nr-compat", "mods", ".disabled", "."] {
        fs::write(install.join("vise.ini"), format!("plugins_dir={value}\n")).unwrap();
        assert!(scan(temp.path()).is_err(), "{value}");
    }
}


#[cfg(windows)]
#[test]
fn vise_recognizes_other_declared_versions_and_empty_plugin_path_is_bound() {
    let (temp, mods) = fixture();
    let install = mods.parent().unwrap();
    vise_fixture(install, "xinput1_4.dll");
    let manifest = install.join(".vise-install-manifest.json");
    let mut parsed: serde_json::Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    parsed["bundle_name"] = serde_json::json!("VISE-Runner-Bundle-1.0.0-windows-x64");
    fs::write(&manifest, serde_json::to_vec(&parsed).unwrap()).unwrap();
    assert!(validate_vise_install(install).unwrap());
    let initial = scan(temp.path()).unwrap();
    let digest = initial.digest.clone();
    assert!(initial.recheck_vise_plugin_path().is_ok());
    // The INI is not held read-only for the entire game session.
    fs::write(install.join("vise.ini"), "plugins_dir=other-plugins\nenable_luau_watch=true\n").unwrap();
    assert!(initial.recheck_vise_plugin_path().is_err());
    drop(initial);
    let changed = scan(temp.path()).unwrap();
    assert_ne!(changed.digest, digest, "the selected plugin directory is bound even with no plugin files");
}
