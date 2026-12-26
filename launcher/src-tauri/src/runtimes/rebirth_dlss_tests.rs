use super::*;
use std::{cell::Cell, os::windows::fs::{symlink_dir, symlink_file}};

const TEST_FILES: &[DownloadSpec] = &[
    DownloadSpec {
        member: Member::new(LICENSE.member.name, "", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
        url: LICENSE.url,
        max_bytes: 8,
        exact_bytes: None,
    },
    DownloadSpec {
        member: Member::new(DLL.member.name, "", "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"),
        url: DLL.url,
        max_bytes: 5,
        exact_bytes: Some(5),
    },
];

fn fixture<T>(check: impl FnOnce(&Path) -> T) -> T {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("install");
    fs::create_dir(&root).unwrap();
    check(&root)
}

fn stage_response(dir: &Path, bytes: &[u8]) -> Result<HeldFile> {
    let mut file = new_stage(dir)?;
    file.file.write_all(bytes)?;
    Ok(file)
}

fn response(spec: &DownloadSpec) -> &'static [u8] {
    if spec.member.name == DLL.member.name { b"hello" } else { b"abc" }
}

#[test]
fn official_dlss_pins_are_fixed_and_match_the_catalog() {
    let dlss = lookup("dlss").unwrap();
    assert_eq!(DLL.member.name, dlss.members[0].name);
    assert_eq!(DLL.member.sha256, dlss.members[0].sha256);
    assert_eq!(DLL.member.sha256, "d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e");
    assert_eq!(DLL.exact_bytes, Some(58_956_912));
    assert_eq!(LICENSE.member.sha256, "d4216e39ebef5f9b50a6712ebb37beeb5379862a67733a9999c651f21592aaf0");
    assert_eq!(LICENSE.member.name, "NVIDIA-DLSS-310.9.16-LICENSE.txt");
    assert_eq!(LICENSE.max_bytes, 64 * 1024);
    assert_eq!(DLL.url, "https://raw.githubusercontent.com/NVIDIA/DLSS/9981c6350dc58c0ce21f024fd65e31e851c31689/lib/Windows_x86_64/rel/nvngx_dlss.dll");
    assert_eq!(LICENSE.url, "https://raw.githubusercontent.com/NVIDIA/DLSS/9981c6350dc58c0ce21f024fd65e31e851c31689/LICENSE.txt");
    for file in [LICENSE, DLL] {
        assert_eq!(approved_url(file.url).unwrap().as_str(), file.url);
    }
    for url in [
        "http://raw.githubusercontent.com/NVIDIA/DLSS/9981c6350dc58c0ce21f024fd65e31e851c31689/LICENSE.txt",
        "https://raw.githubusercontent.com.evil.example/NVIDIA/DLSS/9981c6350dc58c0ce21f024fd65e31e851c31689/LICENSE.txt",
        "https://raw.githubusercontent.com/NVIDIA/DLSS/main/LICENSE.txt",
        "https://raw.githubusercontent.com/NVIDIA/DLSS/9981c6350dc58c0ce21f024fd65e31e851c31689/lib/Windows_x86_64/rel/nvngx_dlssd.dll",
        "https://raw.githubusercontent.com/NVIDIA/DLSS/9981c6350dc58c0ce21f024fd65e31e851c31689/LICENSE.txt?anything",
        "https://raw.githubusercontent.com:443/NVIDIA/DLSS/9981c6350dc58c0ce21f024fd65e31e851c31689/LICENSE.txt",
        "https://foo@raw.githubusercontent.com/NVIDIA/DLSS/9981c6350dc58c0ce21f024fd65e31e851c31689/LICENSE.txt",
        "https://example.com",
    ] {
        assert!(approved_url(url).is_err(), "{url}");
    }
}

#[test]
fn transfer_rejects_redirect_error_partial_and_wrong_length() {
    use reqwest::StatusCode;
    let url = approved_url(DLL.url).unwrap();
    for rejected in [StatusCode::MOVED_PERMANENTLY, StatusCode::TEMPORARY_REDIRECT,
        StatusCode::NOT_FOUND, StatusCode::PARTIAL_CONTENT, StatusCode::NO_CONTENT] {
        assert!(check_response(&DLL, rejected, &url, None).is_err());
    }
    assert!(check_response(&DLL, StatusCode::OK, &url, Some(58_956_912)).is_ok());
    assert!(check_response(&DLL, StatusCode::OK, &url, None).is_ok());
    for count in [0, 58_956_911, 58_956_913] {
        assert!(check_response(&DLL, StatusCode::OK, &url, Some(count)).is_err());
    }
    assert!(check_response(&DLL, StatusCode::OK, &approved_url(LICENSE.url).unwrap(), None).is_err());
    assert!(check_response(&LICENSE, StatusCode::OK, &approved_url(LICENSE.url).unwrap(), Some(65_537)).is_err());
}

#[test]
fn installs_only_verified_members_and_leaves_other_runtimes_intact() {
    crate::tests_contract::isolated_rebirth(|_, _| {}, |base| {
        let root = base.join("install");
        let dir = root.join("dlss");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("LICENSE.txt"), b"other license").unwrap();
        fs::write(dir.join("nvngx_dlssd.dll"), b"other runtime").unwrap();
        fs::write(dir.join(DLL.member.name), b"old DLL").unwrap();
        fs::write(dir.join(LICENSE.member.name), b"old license").unwrap();
        let calls = Cell::new(0);
        let batch = InstallBatch::new(false);
        install_with(&root, TEST_FILES, &batch, |spec, dir, _| {
            calls.set(calls.get() + 1);
            stage_response(dir, response(spec))
        }).unwrap();
        assert_eq!(calls.get(), 2);
        assert_eq!(fs::read(dir.join(DLL.member.name)).unwrap(), b"hello");
        assert_eq!(fs::read(dir.join(LICENSE.member.name)).unwrap(), b"abc");
        assert_eq!(fs::read(dir.join("LICENSE.txt")).unwrap(), b"other license");
        assert_eq!(fs::read(dir.join("nvngx_dlssd.dll")).unwrap(), b"other runtime");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 4);

        install_with(&root, TEST_FILES, &batch, |_, _, _| panic!("already verified")).unwrap();
        fs::remove_file(dir.join(LICENSE.member.name)).unwrap();
        install_with(&root, TEST_FILES, &batch, |spec, dir, _| {
            assert_eq!(spec.member.name, LICENSE.member.name);
            stage_response(dir, b"abc")
        }).unwrap();
        assert_eq!(fs::read(dir.join(DLL.member.name)).unwrap(), b"hello");
    });
}

#[test]
fn invalid_or_canceled_member_never_replaces_either_old_file() {
    fixture(|root| {
        let dir = root.join("dlss");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(DLL.member.name), b"old DLL").unwrap();
        fs::write(dir.join(LICENSE.member.name), b"old license").unwrap();
        for (bad_member, bytes) in [
            (LICENSE.member.name, &b""[..]),
            (LICENSE.member.name, &b"xyz"[..]),
            (LICENSE.member.name, &b"123456789"[..]),
            (DLL.member.name, &b"world"[..]),
            (DLL.member.name, &b"he"[..]),
            (DLL.member.name, &b"hello!"[..]),
        ] {
            let error = install_with(root, TEST_FILES, &InstallBatch::new(false), |spec, dir, _| {
                stage_response(dir, if spec.member.name == bad_member { bytes } else { response(spec) })
            }).unwrap_err();
            let error = format!("{error:#}");
            assert!(error.contains("SHA-256 mismatch") || error.contains("size"), "{error}");
            assert_eq!(fs::read(dir.join(DLL.member.name)).unwrap(), b"old DLL");
            assert_eq!(fs::read(dir.join(LICENSE.member.name)).unwrap(), b"old license");
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        }
        let batch = InstallBatch::new(false);
        assert!(install_with(root, TEST_FILES, &batch, |spec, dir, batch| {
            if spec.member.name == DLL.member.name { batch.cancel(); }
            stage_response(dir, response(spec))
        }).is_err());
        assert_eq!(fs::read(dir.join(DLL.member.name)).unwrap(), b"old DLL");
        assert_eq!(fs::read(dir.join(LICENSE.member.name)).unwrap(), b"old license");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    });
}

#[test]
fn locked_dll_is_refused_before_any_transfer() {
    crate::tests_contract::isolated_rebirth(|_, _| {}, |base| {
        let root = base.join("install");
        let dir = root.join("dlss");
        fs::create_dir_all(&dir).unwrap();
        let dll = dir.join(DLL.member.name);
        let license = dir.join(LICENSE.member.name);
        fs::write(&dll, b"old DLL").unwrap();
        fs::write(&license, b"old license").unwrap();
        // Readers may inspect the existing DLL, but taking a repair handle fails:
        // no sharing for DELETE. No transfer or replacement may begin.
        let _loaded = File::options().read(true).share_mode(FILE_SHARE_READ.0).open(&dll).unwrap();
        let calls = Cell::new(0);
        let error = install_with(&root, TEST_FILES, &InstallBatch::new(false), |spec, dir, _| {
            calls.set(calls.get() + 1);
            stage_response(dir, response(spec))
        }).unwrap_err();
        assert_eq!(calls.get(), 0);
        assert!(format!("{error:#}").contains("Cannot lock the existing DLSS file"), "{error:#}");
        drop(error);
        assert_eq!(fs::read(&dll).unwrap(), b"old DLL");
        assert_eq!(fs::read(&license).unwrap(), b"old license");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    });
}

#[test]
fn racing_destination_rolls_back_license_without_clobbering_other_file() {
    crate::tests_contract::isolated_rebirth(|_, _| {}, |base| {
        let root = base.join("install");
        let dir = root.join("dlss");
        fs::create_dir_all(&dir).unwrap();
        let dll = dir.join(DLL.member.name);
        let license = dir.join(LICENSE.member.name);
        fs::write(&license, b"old license").unwrap();
        let calls = Cell::new(0);
        // The DLL is missing at planning time. Another writer creates the
        // destination during staging, before our no-replace commit.
        let error = install_with(&root, TEST_FILES, &InstallBatch::new(false), |spec, dir, _| {
            calls.set(calls.get() + 1);
            if spec.member.name == DLL.member.name {
                fs::write(&dll, b"unexpected file").unwrap();
            }
            stage_response(dir, response(spec))
        }).unwrap_err();
        assert_eq!(calls.get(), 2);
        let message = format!("{error:#}");
        assert!(message.contains("Installing nvngx_dlss.dll"), "{message}");
        assert!(!message.contains("Rollback failed"), "{message}");
        drop(error);
        assert_eq!(fs::read(&dll).unwrap(), b"unexpected file");
        assert_eq!(fs::read(&license).unwrap(), b"old license");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    });
}

#[test]
fn previous_file_handle_protects_recovery_and_conflict_never_overwrites() {
    fixture(|root| {
        let dir = root.join("dlss");
        fs::create_dir(&dir).unwrap();
        let destination = dir.join(DLL.member.name);
        fs::write(&destination, b"original data").unwrap();
        let mut previous = HeldFile::existing(&dir, DLL.member.name).unwrap().unwrap();
        assert!(fs::rename(&destination, dir.join("other")).is_err());
        let backup = transaction::unique_target(&dir, ".rebirth-dlss-recovery-fixture-").unwrap();
        previous.move_to(&dir, &backup).unwrap();
        assert!(fs::rename(&backup, dir.join("other")).is_err());
        assert!(File::options().write(true).open(&backup).is_err());
        fs::write(&destination, b"racing file").unwrap();
        assert!(previous.move_to(&dir, &destination).is_err());
        // Dropping a failed rollback's retained backup must not delete it.
        drop(previous);
        assert_eq!(fs::read(&backup).unwrap(), b"original data");
        assert_eq!(fs::read(&destination).unwrap(), b"racing file");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    });
}

#[test]
fn process_snapshot_distinguishes_selected_path_from_same_basename() {
    let current = std::env::current_exe().unwrap();
    let message = ensure_runner_stopped(&current).unwrap_err().to_string();
    assert!(message.contains("Close the selected Rebirth core"), "{message}");
    fixture(|root| {
        let same_name = root.join(current.file_name().unwrap());
        fs::write(&same_name, b"fixture, not running").unwrap();
        ensure_runner_stopped(&same_name).unwrap();
    });
}

#[test]
fn install_path_is_exact_and_busy_installation_blocks_transfer() {
    crate::tests_contract::isolated_rebirth(|_, _| {}, |base| {
        let root = base.join("install");
        fs::create_dir(&root).unwrap();
        let exe = root.join("vodka.exe");
        fs::write(&exe, b"fixture").unwrap();
        let other = base.join("unrelated");
        fs::create_dir(&other).unwrap();
        assert!(PinnedInstall::open(&other).is_err());
        let pinned = PinnedInstall::open(&root).unwrap();
        assert_eq!(pinned.root(), root);
        let launcher = crate::Launcher::new(base.to_owned());
        let _active = crate::instance::lock_install(&root).unwrap();
        let error = crate::runtime_operation(&launcher, &exe, false, |_| panic!("busy installation transferred")).err().unwrap();
        assert!(error.is::<crate::instance::InstallBusy>(), "{error:#}");
        assert!(!root.join("dlss").exists());
        assert_eq!(fs::read_dir(other).unwrap().count(), 0);
    });
}

#[test]
fn linked_runtime_directory_and_member_are_refused_before_fetch() {
    fixture(|root| {
        let outside = root.parent().unwrap().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join(DLL.member.name), b"untouched").unwrap();

        let dir = root.join("dlss");
        symlink_dir(&outside, &dir).unwrap();
        let no_fetch = |_: &DownloadSpec, _: &Path, _: &InstallBatch| -> Result<HeldFile> { panic!("linked path fetched") };
        assert!(install_with(root, TEST_FILES, &InstallBatch::new(false), no_fetch).is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
        fs::remove_dir(&dir).unwrap();
        fs::create_dir(&dir).unwrap();
        symlink_file(outside.join(DLL.member.name), dir.join(DLL.member.name)).unwrap();
        assert!(install_with(root, TEST_FILES, &InstallBatch::new(false), no_fetch).is_err());
        assert_eq!(fs::read(outside.join(DLL.member.name)).unwrap(), b"untouched");
    });
}

#[test]
fn staged_verified_path_cannot_be_renamed_or_substituted() {
    fixture(|root| {
        let dir = root.join("dlss");
        fs::create_dir(&dir).unwrap();
        let mut stage = stage_response(&dir, b"abc").unwrap();
        verify_staged(&dir, &TEST_FILES[0], &mut stage).unwrap();
        let displaced = dir.join("displaced");
        assert!(fs::rename(stage.path(), &displaced).is_err(), "verified staging name could be substituted");
        assert!(!displaced.exists());
        verify_staged(&dir, &TEST_FILES[0], &mut stage).unwrap();
    });
}

#[test]
fn staged_bytes_are_protected_from_another_writer() {
    fixture(|root| {
        let dir = root.join("dlss");
        fs::create_dir(&dir).unwrap();
        let mut file = stage_response(&dir, b"abc").unwrap();
        assert!(File::options().write(true).open(file.path()).is_err());
        verify_staged(&dir, &TEST_FILES[0], &mut file).unwrap();
        let dest = dir.join(LICENSE.member.name);
        file.move_to(&dir, &dest).unwrap();
        file.keep();
        drop(file);
        assert_eq!(fs::read(dest).unwrap(), b"abc");
    });
}

#[test]
fn automatic_batches_cannot_stage_any_file() {
    fixture(|root| {
        assert!(install_with(root, TEST_FILES, &InstallBatch::new(true), |_, _, _| panic!("automatic fetch")).is_err());
        assert!(!root.join("dlss").exists());
    });
}

#[test]
fn checked_ancestors_cannot_be_renamed_during_staging() {
    fixture(|root| {
        let outside = root.parent().unwrap().join("renamed");
        let error = install_with(root, TEST_FILES, &InstallBatch::new(false), |_, dir, _| {
            assert!(fs::rename(dir, &outside).is_err());
            assert!(fs::rename(root, &outside).is_err());
            bail!("fixture stop before transfer")
        }).unwrap_err();
        assert!(error.to_string().contains("fixture stop"));
        assert!(!outside.exists());
        assert_eq!(fs::read_dir(root.join("dlss")).unwrap().count(), 0);
    });
}
