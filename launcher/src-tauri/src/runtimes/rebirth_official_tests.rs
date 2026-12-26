use super::*;
use std::{cell::Cell, io::Cursor};

const TEST_MEMBERS: &[DownloadSpec] = &[
    archived("fixture.dll", "bin/fixture.dll", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", 3),
    archived("LICENSE.txt", "LICENSE.txt", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", 3),
];

fn archive_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn held_bytes(dir: &Path, bytes: &[u8]) -> Result<HeldFile> {
    let mut held = new_stage(dir)?;
    held.file.write_all(bytes)?;
    held.file.sync_all()?;
    Ok(held)
}

fn pin(bytes: &[u8]) -> String { hash(bytes, MIB).unwrap() }

#[test]
fn rebirth_official_catalog_is_vendor_only_and_agrees_with_runtime_pins() {
    assert_eq!(OFFICIAL.iter().map(|spec| spec.id).collect::<Vec<_>>(),
        ["agility", "sdl", "dlss-rr", "fsr", "xess", "streamline"]);
    for id in ["", "all", "dlss", "SDL", "dlss-latewarp", "dlss-nr", "dlss-nr-compat", "dlss-int8", "mfg", "https://example.com/"] {
        assert!(!allowed_id(id), "{id}");
    }
    for spec in OFFICIAL {
        assert!(allowed_id(spec.id));
        let old = lookup(spec.id).unwrap();
        assert_eq!(old.folder, spec.folder);
        let mut names = std::collections::HashSet::new();
        for file in spec.files {
            assert!(names.insert(file.member.name.to_ascii_lowercase()));
            assert_eq!(Path::new(file.member.name).file_name().unwrap(), file.member.name);
            assert_eq!(file.member.sha256.len(), 64);
            assert!(file.member.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(file.max_bytes > 0 && file.max_bytes <= MAX_MEMBER);
            if spec.archive.is_none() { assert!(approved_initial(file.url).is_ok()); }
        }
        for member in old.members {
            let approved = spec.files.iter().find(|file| file.member.name == member.name).unwrap();
            assert!(approved.member.sha256.eq_ignore_ascii_case(member.sha256), "{}/{}", spec.id, member.name);
            assert_eq!(approved.member.in_archive, member.in_archive);
        }
        if let Some(archive) = spec.archive {
            assert_eq!(archive.sha256.len(), 64);
            assert!(approved_initial(archive.url).is_ok());
            match old.source {
                Source::Archive { url, pin } => {
                    assert_eq!(url, archive.url);
                    assert!(pin.is_none_or(|pin| pin.eq_ignore_ascii_case(archive.sha256)));
                }
                _ => panic!("Expected official archive {}", spec.id),
            }
        }
        assert!(spec.total_limit <= MAX_DOWNLOAD);
        let displayed = crate::runtimes::display_members(old);
        assert_eq!(displayed.len(), spec.files.len());
        for (status, installed) in displayed.iter().zip(spec.files) {
            assert_eq!(status.member.name, installed.member.name);
            assert_eq!(status.member.sha256, installed.member.sha256);
            assert_eq!(status.max_bytes, installed.max_bytes);
            assert_eq!(status.exact_bytes, installed.exact_bytes);
        }
    }
    // Mandatory archive/license pins omitted from the inherited catalog.
    assert!(runtime("agility").unwrap().files.iter().any(|file| file.member.name == "LICENSE-CODE.txt"));
    assert!(runtime("dlss-rr").unwrap().files.iter().any(|file| file.member.name == LICENSE.member.name));
    assert!(runtime("fsr").unwrap().files.iter().any(|file| file.member.name == "LICENSE.md"));
    assert_eq!(runtime("streamline").unwrap().files.len(), 10);
    let sr = crate::runtimes::display_members(lookup("dlss").unwrap());
    let rr = crate::runtimes::display_members(lookup("dlss-rr").unwrap());
    assert_eq!(sr[0].member.name, rr[0].member.name);
    assert_eq!(sr[0].member.sha256, rr[0].member.sha256);
    assert_eq!(sr[0].max_bytes, rr[0].max_bytes);
}

#[test]
fn rebirth_official_endpoints_and_redirects_are_exact() {
    let origin = approved_initial(runtime("sdl").unwrap().archive.unwrap().url).unwrap();
    let target = Url::parse("https://release-assets.githubusercontent.com/github-production-release-asset/123/abc-123?token=bounded").unwrap();
    assert!(approved_asset_redirect(&origin, &target));
    let rr = runtime("dlss-rr").unwrap();
    let raw = approved_initial(rr.files[1].url).unwrap();
    let nuget = approved_initial(runtime("agility").unwrap().archive.unwrap().url).unwrap();
    assert!(!approved_asset_redirect(&raw, &target));
    assert!(!approved_asset_redirect(&nuget, &target));
    assert!(!approved_asset_redirect(&target, &target));
    for rejected in [
        "http://github.com/libsdl-org/SDL/releases/download/release-3.4.20/SDL3-3.4.20-win32-x64.zip",
        "https://github.com/skuza-oss/vodka-runtimes/releases/download/latewarp-310.7/nvngx_latewarp.dll",
        "https://github.com/libsdl-org/SDL/releases/download/release-3.4.20/SDL3-3.4.20-win32-x86.zip",
        "https://raw.githubusercontent.com/NVIDIA/DLSS/main/LICENSE.txt",
        "https://github.com/libsdl-org/SDL/releases/download/release-3.4.20/SDL3-3.4.20-win32-x64.zip?extra=1",
    ] { assert!(approved_initial(rejected).is_err(), "{rejected}"); }
    for rejected in [
        "https://release-assets.githubusercontent.com.evil.net/github-production-release-asset/123/abc?x=1",
        "http://release-assets.githubusercontent.com/github-production-release-asset/123/abc?x=1",
        "https://user@release-assets.githubusercontent.com/github-production-release-asset/123/abc?x=1",
        "https://release-assets.githubusercontent.com:1234/github-production-release-asset/123/abc?x=1",
        "https://release-assets.githubusercontent.com/github-production-release-asset/123/abc",
        "https://release-assets.githubusercontent.com/github-production-release-asset/123/abc?x=1#part",
        "https://release-assets.githubusercontent.com/github-production-release-asset/not-id/abc?x=1",
        "https://release-assets.githubusercontent.com/not-an-asset/123/abc?x=1",
        "https://release-assets.githubusercontent.com/github-production-release-asset/123/abc/extra?x=1",
    ] { assert!(!approved_asset_redirect(&origin, &Url::parse(rejected).unwrap()), "{rejected}"); }
    assert!(!download_size(0, 3));
    assert!(download_size(3, 3));
    assert!(!download_size(4, 3));
}

#[test]
fn rebirth_official_archive_checks_pin_size_members_and_duplicate_entries() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let valid = archive_bytes(&[("bin/fixture.dll", b"abc"), ("LICENSE.txt", b"abc"), ("../untouched.dll", b"extra")]);
    let digest = pin(&valid);
    let mut archive = OpenedArchive::open(held_bytes(dir, &valid).unwrap(), dir, &digest, MIB, TEST_MEMBERS, 6).unwrap();
    let mut fixture = archive.stage(&TEST_MEMBERS[0], dir, &InstallBatch::new(false)).unwrap();
    fixture.file.seek(SeekFrom::Start(0)).unwrap();
    let mut bytes = Vec::new();
    fixture.file.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"abc");
    assert!(!dir.parent().unwrap().join("untouched.dll").exists());
    assert!(OpenedArchive::open(held_bytes(dir, &valid).unwrap(), dir, "bad pin", MIB, TEST_MEMBERS, 6).is_err());
    assert!(OpenedArchive::open(held_bytes(dir, &valid).unwrap(), dir, &digest, 1, TEST_MEMBERS, 6).is_err());
    assert!(OpenedArchive::open(held_bytes(dir, &valid).unwrap(), dir, &digest, MIB, TEST_MEMBERS, 5).is_err());
    for entries in [
        vec![("bin/fixture.dll", &b"abc"[..])], // missing license
        vec![("bin/fixture.dll", &b"abcd"[..]), ("LICENSE.txt", &b"abc"[..])], // oversize
        vec![("bin/fixture.dll", &b"abc"[..]), ("bin/FIXTURE.dll", &b"abc"[..]), ("LICENSE.txt", &b"abc"[..])], // ambiguous case
    ] {
        let invalid = archive_bytes(&entries);
        assert!(OpenedArchive::open(held_bytes(dir, &invalid).unwrap(), dir, &pin(&invalid), MIB, TEST_MEMBERS, 6).is_err());
    }
    // ZIP's name map collapses duplicate exact names. Patch the equal-length
    // case variant in the fixture's local and central headers, preserving the
    // raw EOCD count, then ensure our count check refuses it.
    let mut duplicate = archive_bytes(&[("bin/fixture.dll", b"abc"), ("bin/FIXTURE.dll", b"abc"), ("LICENSE.txt", b"abc")]);
    let old = b"bin/FIXTURE.dll";
    let next = b"bin/fixture.dll";
    let mut count = 0;
    for i in 0..=duplicate.len()-old.len() {
        if &duplicate[i..i+old.len()] == old {
            duplicate[i..i+old.len()].copy_from_slice(next);
            count += 1;
        }
    }
    assert_eq!(count, 2);
    assert!(OpenedArchive::open(held_bytes(dir, &duplicate).unwrap(), dir, &pin(&duplicate), MIB, TEST_MEMBERS, 6).is_err());
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.add_symlink("bin/fixture.dll", "../outside", zip::write::SimpleFileOptions::default()).unwrap();
    zip.start_file("LICENSE.txt", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(b"abc").unwrap();
    let symlink = zip.finish().unwrap().into_inner();
    assert!(OpenedArchive::open(held_bytes(dir, &symlink).unwrap(), dir, &pin(&symlink), MIB, TEST_MEMBERS, 6).is_err());
}

#[test]
fn rebirth_official_archive_install_fetches_once_and_not_when_verified() {
    crate::tests_contract::isolated_rebirth(|_, _| {}, |base| {
        let root = base.join("install");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("vodka.exe"), b"do not execute").unwrap();
        let pinned = PinnedInstall::pin(&root).unwrap();
        let good = archive_bytes(&[("bin/fixture.dll", b"abc"), ("LICENSE.txt", b"abc"), ("../ignore.dll", b"not extracted")]);
        let digest: &'static str = Box::leak(pin(&good).into_boxed_str());
        let spec = OfficialRuntime { id: "fixture", folder: "xess", archive: Some(ArchiveSpec { url: "fixture", sha256: digest, limit: MIB }), files: TEST_MEMBERS, total_limit: 6 };
        let calls = Cell::new(0);
        install_from(&pinned, &spec, &InstallBatch::new(false), |_, _, _, dir, _| {
            calls.set(calls.get() + 1); held_bytes(dir, &good)
        }, || Ok(())).unwrap();
        assert_eq!(calls.get(), 1);
        let dir = root.join("xess");
        assert_eq!(fs::read(dir.join("fixture.dll")).unwrap(), b"abc");
        assert_eq!(fs::read(dir.join("LICENSE.txt")).unwrap(), b"abc");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        assert!(!root.join("ignore.dll").exists());
        install_from(&pinned, &spec, &InstallBatch::new(false), |_, _, _, _, _| panic!("already verified"), || panic!("nothing to commit")).unwrap();
        assert_eq!(fs::read(root.join("vodka.exe")).unwrap(), b"do not execute");
    });
}

#[test]
fn rebirth_official_archive_rejects_bad_member_without_replacing_any_file() {
    crate::tests_contract::isolated_rebirth(|_, _| {}, |base| {
        let root = base.join("install");
        let dir = root.join("streamline");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("fixture.dll"), b"previous DLL").unwrap();
        fs::write(dir.join("LICENSE.txt"), b"previous license").unwrap();
        let pinned = PinnedInstall::pin(&root).unwrap();
        let bad = archive_bytes(&[("bin/fixture.dll", b"abc"), ("LICENSE.txt", b"def")]);
        let digest: &'static str = Box::leak(pin(&bad).into_boxed_str());
        let spec = OfficialRuntime { id: "fixture", folder: "streamline", archive: Some(ArchiveSpec { url: "fixture", sha256: digest, limit: MIB }), files: TEST_MEMBERS, total_limit: 6 };
        assert!(install_from(&pinned, &spec, &InstallBatch::new(false), |_, _, _, dir, _| held_bytes(dir, &bad), || panic!("bad member reached commit")).is_err());
        assert_eq!(fs::read(dir.join("fixture.dll")).unwrap(), b"previous DLL");
        assert_eq!(fs::read(dir.join("LICENSE.txt")).unwrap(), b"previous license");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    });
}

#[test]
fn rebirth_official_status_refuses_redirects_hardlinks_and_distinguishes_partial_install() {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    crate::tests_contract::isolated_rebirth(|_, _| {}, |base| {
        let root = base.join("install");
        fs::create_dir_all(&root).unwrap();
        assert_eq!(runtime_integrity(&root, "agility").unwrap(), RuntimeIntegrity::Missing);
        assert!(runtime_integrity(&root, "mfg").is_err());
        let outside = base.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("D3D12Core.dll"), b"do not inspect").unwrap();
        let agility = root.join("D3D12");
        symlink_dir(&outside, &agility).unwrap();
        assert_eq!(runtime_integrity(&root, "agility").unwrap(), RuntimeIntegrity::Unverified);
        fs::remove_dir(&agility).unwrap();
        fs::create_dir(&agility).unwrap();
        let file = agility.join("D3D12Core.dll");
        symlink_file(outside.join("D3D12Core.dll"), &file).unwrap();
        assert_eq!(runtime_integrity(&root, "agility").unwrap(), RuntimeIntegrity::Unverified);
        fs::remove_file(&file).unwrap();
        fs::hard_link(outside.join("D3D12Core.dll"), &file).unwrap();
        assert_eq!(runtime_integrity(&root, "agility").unwrap(), RuntimeIntegrity::Unverified);
        let pinned = PinnedInstall::pin(&root).unwrap();
        let spec = runtime("agility").unwrap();
        assert!(install_from(&pinned, spec, &InstallBatch::new(false), |_, _, _, _, _| panic!("hardlink reached transfer"), || panic!("hardlink reached commit")).is_err());
        assert_eq!(fs::read(outside.join("D3D12Core.dll")).unwrap(), b"do not inspect");
    });
}

#[test]
fn rebirth_official_sdl_root_transaction_does_not_replace_unselected_files() {
    crate::tests_contract::isolated_rebirth(|_, _| {}, |base| {
        let root = base.join("install");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("vodka.exe"), b"unchanged").unwrap();
        fs::write(root.join("LICENSE.txt"), b"unrelated root license").unwrap();
        const FILES: &[DownloadSpec] = &[
            archived("SDL3.dll", "SDL3.dll", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", 3),
            archived("sdl3-license.txt", "LICENSE.txt", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", 3),
        ];
        let content = archive_bytes(&[("SDL3.dll", b"abc"), ("LICENSE.txt", b"abc"), ("vodka.exe", b"not approved")]);
        let digest: &'static str = Box::leak(pin(&content).into_boxed_str());
        let spec = OfficialRuntime { id: "fixture", folder: "", archive: Some(ArchiveSpec { url: "fixture", sha256: digest, limit: MIB }), files: FILES, total_limit: 6 };
        let pinned = PinnedInstall::pin(&root).unwrap();
        install_from(&pinned, &spec, &InstallBatch::new(false), |_, _, _, dir, _| held_bytes(dir, &content), || Ok(())).unwrap();
        assert_eq!(fs::read(root.join("SDL3.dll")).unwrap(), b"abc");
        assert_eq!(fs::read(root.join("sdl3-license.txt")).unwrap(), b"abc");
        assert_eq!(fs::read(root.join("vodka.exe")).unwrap(), b"unchanged");
        assert_eq!(fs::read(root.join("LICENSE.txt")).unwrap(), b"unrelated root license");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 4);
    });
}

#[test]
fn rebirth_official_status_requires_the_shared_license_and_all_notice_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("dlss");
    fs::create_dir_all(&dir).unwrap();
    const FIXTURE_PIN: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let license = Member::new(LICENSE.member.name, "", FIXTURE_PIN);
    let specs = |name| [
        InspectionMember { member:license, max_bytes:3, exact_bytes:Some(3) },
        InspectionMember { member:Member::new(name,"",FIXTURE_PIN), max_bytes:3, exact_bytes:Some(3) },
    ];
    let sr = specs("nvngx_dlss.dll");
    let rr = specs("nvngx_dlssd.dll");
    fs::write(dir.join(sr[1].member.name), b"abc").unwrap();
    fs::write(dir.join(rr[1].member.name), b"abc").unwrap();
    for (id, members) in [("dlss", &sr[..]), ("dlss-rr", &rr[..])] {
        let missing = crate::runtimes::status_with_members(temp.path(), lookup(id).unwrap(), members);
        assert_eq!(serde_json::to_value(missing.status).unwrap(), "Missing");
        assert_eq!(missing.missing, [license.name]);
    }
    fs::write(dir.join(license.name), b"def").unwrap();
    for (id, members) in [("dlss", &sr[..]), ("dlss-rr", &rr[..])] {
        let wrong = crate::runtimes::status_with_members(temp.path(), lookup(id).unwrap(), members);
        assert_eq!(serde_json::to_value(wrong.status).unwrap(), "Installed");
        assert_eq!(wrong.mismatched, [license.name]);
    }
    fs::write(dir.join(license.name), b"abc").unwrap();
    for (id, members) in [("dlss", &sr[..]), ("dlss-rr", &rr[..])] {
        let complete = crate::runtimes::status_with_members(temp.path(), lookup(id).unwrap(), members);
        assert_eq!(serde_json::to_value(complete.status).unwrap(), "Verified");
    }
}
