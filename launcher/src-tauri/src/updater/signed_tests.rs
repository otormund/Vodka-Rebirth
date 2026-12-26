use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::io::Cursor;
use zip::{ZipWriter, write::SimpleFileOptions};

const TAG: &str = "v0.0.2";
const BUILD: &str = "abcdef123456-20261225000000";

fn sha(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }

// A deliberately public deterministic fixture seed, used exclusively here.
// This is not a Rebirth signing identity and is never accepted by production.
pub(super) fn fixture_sign(raw: &[u8]) -> ([u8; 32], Vec<u8>) {
    let pair = Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap();
    (pair.public_key().as_ref().try_into().unwrap(), pair.sign(raw).as_ref().to_vec())
}

fn fixture_pe(launcher: bool, tag: &str, build: &str) -> Vec<u8> {
    let mut data = vec![0u8; 0x80 + 24 + 0xf0];
    data[..2].copy_from_slice(b"MZ");
    data[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    data[0x80..0x84].copy_from_slice(b"PE\0\0");
    data[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
    data[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
    data[0x94..0x96].copy_from_slice(&0xf0u16.to_le_bytes());
    data[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
    data.extend_from_slice(format!("VODKA-BUILD-ID:{build};").as_bytes());
    data.extend_from_slice(PRODUCT.as_bytes());
    if launcher {
        let v = history::stable(tag).unwrap();
        let ms = (v.major as u32) << 16 | v.minor as u32;
        let ls = (v.patch as u32) << 16;
        for unit in "VS_VERSION_INFO\0\0".encode_utf16() { data.extend_from_slice(&unit.to_le_bytes()); }
        for word in [0xfeef04bdu32, 0x10000, ms, ls, ms, ls] { data.extend_from_slice(&word.to_le_bytes()); }
    }
    data
}

fn fixture_files() -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::from([
        ("vodka.exe".to_owned(), fixture_pe(false, TAG, BUILD)),
        (LAUNCHER_NAME.to_owned(), fixture_pe(true, TAG, BUILD)),
    ]);
    for path in [
        "LICENSE", "README.md", "CHANGELOG.md", "licenses/Archivo-OFL.txt",
        "licenses/D3D12MA-LICENSE.txt", "licenses/D3D12MA-NOTICES.txt",
        "licenses/NIS-LICENSE.txt", "licenses/VI-Ultrawide-CREDITS.txt",
        "shader-replace/0123456789abcdef.pixel.dxil",
        "shader-replace/0123456789abcdef.pixel.views",
    ] { files.insert(path.to_owned(), format!("fixture/{path}").into_bytes()); }
    files
}

fn zip<'a>(entries: impl IntoIterator<Item = (&'a String, &'a Vec<u8>)>) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        writer.start_file(name, SimpleFileOptions::default()).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn manifest(files: &BTreeMap<String, Vec<u8>>, zip: &[u8]) -> Manifest {
    let entry = |path: &str, bytes: &[u8]| FileDigest {
        path: path.to_owned(), size: bytes.len() as u64, sha256: sha(bytes),
    };
    Manifest {
        schema: 1, product: PRODUCT.into(), repository: REPOSITORY.into(), target: TARGET.into(),
        tag: TAG.into(), build_id: BUILD.into(), archive: entry(ZIP_NAME, zip),
        files: files.iter().map(|(path, data)| entry(path, data)).collect(),
    }
}

fn valid(manifest: &Manifest) -> Result<VerifiedManifest> {
    let raw = serde_json::to_vec(manifest)?;
    let (key, sig) = fixture_sign(&raw);
    verify_manifest(&raw, &sig, &key, &manifest.tag, manifest.archive.size)
}

#[test]
fn only_canonical_stable_rebirth_versions_are_eligible() {
    for tag in ["v0.0.1", "v0.0.2", "v0.0.10", "v1.0.0"] { assert!(release_version(tag).is_ok(), "{tag}"); }
    for tag in ["v0.0.0", "v0.0.01", "0.0.1", "V0.0.1", "v0.0", "v0.0.1-beta.1", "v0.0.1+local", "v0.0.1/..", "v0.0.1 ", "v65536.0.0"] {
        assert!(release_version(tag).is_err(), "{tag}");
    }
}

#[test]
fn empty_or_malformed_trust_pin_is_not_a_key() {
    for pin in ["", "\n", "00", "zzzz", &"0".repeat(63), &"a".repeat(65), &"0".repeat(64)] {
        assert!(trust_key(pin).is_err(), "{pin:?}");
    }
    let (key, _) = fixture_sign(b"fixture");
    let text = key.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(trust_key(&format!("{text}\n")).unwrap(), key);
    if include_str!("update-public-key.hex").trim().is_empty() { assert!(pinned_key().is_err()); }
}

#[test]
fn only_exact_signed_manifest_bytes_and_context_are_accepted() {
    let files = fixture_files();
    let zip = zip(&files);
    let manifest = manifest(&files, &zip);
    let raw = serde_json::to_vec(&manifest).unwrap();
    let (key, sig) = fixture_sign(&raw);
    let accepted = verify_manifest(&raw, &sig, &key, TAG, zip.len() as u64).unwrap();
    assert_eq!(accepted.sha256, sha(&raw));
    assert_eq!(accepted.manifest.build_id, BUILD);
    let mut tampered = raw.clone(); tampered.push(b' ');
    assert!(verify_manifest(&tampered, &sig, &key, TAG, zip.len() as u64).is_err());
    assert!(verify_manifest(&raw, &sig[..63], &key, TAG, zip.len() as u64).is_err());
    assert!(verify_manifest(&raw, &sig, &[8; 32], TAG, zip.len() as u64).is_err());
    assert!(verify_manifest(&raw, &sig, &key, "v0.0.3", zip.len() as u64).is_err());
    assert!(verify_manifest(&raw, &sig, &key, TAG, zip.len() as u64 + 1).is_err());
    // Even a valid signature cannot change the channel's product/host contract.
    for field in ["product", "repository", "target", "build_id", "tag"] {
        let mut value = serde_json::to_value(&manifest).unwrap(); value[field] = serde_json::json!("other");
        let raw = serde_json::to_vec(&value).unwrap(); let (key, sig) = fixture_sign(&raw);
        assert!(verify_manifest(&raw, &sig, &key, TAG, zip.len() as u64).is_err(), "{field}");
    }
    let mut value = serde_json::to_value(&manifest).unwrap(); value["unknown"] = serde_json::json!(true);
    let raw = serde_json::to_vec(&value).unwrap(); let (key, sig) = fixture_sign(&raw);
    assert!(verify_manifest(&raw, &sig, &key, TAG, zip.len() as u64).is_err());
    let raw = serde_json::to_string(&manifest).unwrap().replacen("{", "{\"schema\":1,", 1).into_bytes();
    let (key, sig) = fixture_sign(&raw);
    assert!(verify_manifest(&raw, &sig, &key, TAG, zip.len() as u64).is_err(), "duplicate JSON field");
}

#[test]
fn signed_file_inventory_rejects_legacy_paths_duplicate_and_missing_members() {
    let files = fixture_files(); let zip = zip(&files); let original = manifest(&files, &zip);
    for path in ["larp.exe", "vodka-launcher.exe", "../vodka.exe", "data/saves.bin", "cache/thing", "mods/x.dll", "scripts/get-runtimes.ps1", "D3D12/D3D12Core.dll", "shader-replace/../x.dxil", "shader-replace/0123456789abcdef.pixel.dxil:stream", "VODKA.EXE"] {
        let mut bad = original.clone(); bad.files.push(FileDigest { path: path.into(), size: 1, sha256: sha(b"x") });
        assert!(valid(&bad).is_err(), "{path}");
    }
    let mut duplicate = original.clone(); duplicate.files.push(duplicate.files[0].clone());
    assert!(valid(&duplicate).is_err());
    let mut missing = original.clone(); missing.files.retain(|f| f.path != LAUNCHER_NAME);
    assert!(valid(&missing).is_err());
    let mut orphan = original.clone(); orphan.files.retain(|f| !f.path.ends_with(".dxil"));
    assert!(valid(&orphan).is_err());
    let mut wrong = original.clone(); wrong.files[0].sha256 = "G".repeat(64);
    assert!(valid(&wrong).is_err());
    let mut empty = original; empty.files[0].size = 0;
    assert!(valid(&empty).is_err());
}

#[test]
fn signed_archive_requires_exact_members_hashes_architecture_and_matching_build() {
    let files = fixture_files(); let bytes = zip(&files); let original = manifest(&files, &bytes);
    let verified = valid(&original).unwrap();
    assert_eq!(validate_archive(Cursor::new(bytes.clone()), &verified).unwrap().files, files);
    let mut wrong_hash = original.clone(); wrong_hash.files[0].sha256 = sha(b"wrong bytes");
    assert!(validate_archive(Cursor::new(bytes.clone()), &valid(&wrong_hash).unwrap()).is_err());
    let mut wrong_zip = bytes.clone(); wrong_zip.push(1);
    assert!(validate_archive(Cursor::new(wrong_zip), &verified).is_err());
    for (name, replacement) in [
        ("vodka.exe", fixture_pe(false, TAG, "abcdef123456-20261225000001")),
        (LAUNCHER_NAME, fixture_pe(true, "v0.0.3", BUILD)),
        ("vodka.exe", b"not a PE".to_vec()),
    ] {
        let mut bad = files.clone(); bad.insert(name.into(), replacement);
        let zip = zip(&bad);
        let manifest = valid(&manifest(&bad, &zip)).unwrap();
        assert!(validate_archive(Cursor::new(zip), &manifest).is_err(), "{name}");
    }
    let mut bad = files.clone(); bad.get_mut("vodka.exe").unwrap()[0x84..0x86].copy_from_slice(&0x14cu16.to_le_bytes());
    let bytes = zip(&bad); let verified = valid(&manifest(&bad, &bytes)).unwrap();
    assert!(validate_archive(Cursor::new(bytes), &verified).is_err(), "wrong PE architecture");
    let mut bad = files.clone();
    let core = bad.get_mut("vodka.exe").unwrap();
    let offset = core.windows(PRODUCT.len()).position(|s| s == PRODUCT.as_bytes()).unwrap();
    core[offset] = b'x';
    let bytes = zip(&bad); let verified = valid(&manifest(&bad, &bytes)).unwrap();
    assert!(validate_archive(Cursor::new(bytes), &verified).is_err(), "wrong binary product marker");
}

#[test]
fn signed_archive_rejects_a_local_qa_binary_even_with_a_valid_release_stamp() {
    for name in ["vodka.exe", LAUNCHER_NAME] {
        let mut files = fixture_files();
        files.get_mut(name).unwrap().extend_from_slice(b"VODKA-REBIRTH-LOCAL-QA:qa-123456789abc-20261225180000;");
        let bytes = zip(&files);
        let verified = valid(&manifest(&files, &bytes)).unwrap();
        let result = validate_archive(Cursor::new(bytes), &verified);
        assert!(result.is_err(), "QA binary was accepted: {name}");
    }
    let mut files = fixture_files();
    files.get_mut(LAUNCHER_NAME).unwrap().extend_from_slice(b"VODKA-REBIRTH-LOCAL-QA:");
    let bytes = zip(&files);
    let verified = valid(&manifest(&files, &bytes)).unwrap();
    assert!(validate_archive(Cursor::new(bytes), &verified).is_ok(), "bare checker prefix is not a QA build marker");
}
#[test]
fn archive_rejects_unlisted_or_missing_members_even_with_valid_archive_signature() {
    let files = fixture_files();
    let mut extra = files.clone(); extra.insert("data/secret.bin".into(), b"not permitted".to_vec());
    let bytes = zip(&extra); let signed = valid(&manifest(&files, &bytes)).unwrap();
    assert!(validate_archive(Cursor::new(bytes), &signed).is_err());
    let mut missing = files.clone(); missing.remove("README.md");
    let bytes = zip(&missing); let signed = valid(&manifest(&files, &bytes)).unwrap();
    assert!(validate_archive(Cursor::new(bytes), &signed).is_err());
    // zip 4 rejects duplicate names while writing but collapses identical
    // central-directory names while reading. Construct actual malformed
    // input by changing both headers' same-length name, not by mocking it.
    let mut entries = files.clone(); entries.insert("README.mx".into(), files["README.md"].clone());
    let mut bytes = zip(&entries);
    let indices: Vec<_> = bytes.windows(b"README.mx".len()).enumerate().filter_map(|(i, w)| (w == b"README.mx").then_some(i)).collect();
    assert_eq!(indices.len(), 2);
    for offset in indices { bytes[offset..offset + b"README.md".len()].copy_from_slice(b"README.md"); }
    let signed = valid(&manifest(&files, &bytes)).unwrap();
    assert!(validate_archive(Cursor::new(bytes), &signed).is_err());
}

#[test]
fn signed_archive_still_rejects_trailing_bytes_noncanonical_eocd_and_symlink() {
    let files = fixture_files();
    let mut bytes = zip(&files); bytes.push(0);
    let signed = valid(&manifest(&files, &bytes)).unwrap();
    assert!(validate_archive(Cursor::new(bytes), &signed).is_err(), "trailing bytes");
    let mut bytes = zip(&files); let end = bytes.len() - 22;
    assert_eq!(&bytes[end..end + 4], b"PK\x05\x06");
    bytes[end + 8..end + 12].copy_from_slice(&[0xff; 4]);
    let signed = valid(&manifest(&files, &bytes)).unwrap();
    assert!(validate_archive(Cursor::new(bytes), &signed).is_err(), "ZIP64 EOCD counts");

    let mut bytes = zip(&files); let end = bytes.len() - 22;
    let count = u16::from_le_bytes([bytes[end + 10], bytes[end + 11]]) - 1;
    bytes[end + 8..end + 10].copy_from_slice(&count.to_le_bytes());
    bytes[end + 10..end + 12].copy_from_slice(&count.to_le_bytes());
    let signed = valid(&manifest(&files, &bytes)).unwrap();
    assert!(validate_archive(Cursor::new(bytes), &signed).is_err(), "raw central bytes disagree with count");

    let mut bytes = zip(&files);
    let offsets: Vec<_> = bytes.windows(b"README.md".len()).enumerate().filter_map(|(i, w)| (w == b"README.md").then_some(i)).collect();
    // Locate the local header's filename, different from the central entry.
    let offset = offsets.into_iter().find(|&i| i >= 30 && &bytes[i - 30..i - 26] == b"PK\x03\x04").unwrap();
    bytes[offset..offset + b"README.md".len()].copy_from_slice(b"README.mx");
    let signed = valid(&manifest(&files, &bytes)).unwrap();
    assert!(validate_archive(Cursor::new(bytes), &signed).is_err(), "local vs central filename mismatch");

    let target = "outside.txt";
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in &files {
        if name == "README.md" { writer.add_symlink(name, target, SimpleFileOptions::default()).unwrap(); }
        else { writer.start_file(name, SimpleFileOptions::default()).unwrap(); writer.write_all(data).unwrap(); }
    }
    let bytes = writer.finish().unwrap().into_inner();
    let mut inventory = files.clone(); inventory.insert("README.md".into(), target.as_bytes().to_vec());
    let signed = valid(&manifest(&inventory, &bytes)).unwrap();
    assert!(validate_archive(Cursor::new(bytes), &signed).is_err(), "symlink with correct signed bytes");
}

#[test]
fn normally_streamed_zip_data_descriptors_are_supported_without_accepting_zip64() {
    let files = fixture_files();
    let mut writer = ZipWriter::new_stream(Vec::new());
    for (name, data) in &files { writer.start_file(name, SimpleFileOptions::default()).unwrap(); writer.write_all(data).unwrap(); }
    let bytes = writer.finish().unwrap().into_inner();
    // A stream writer uses normal data descriptors, not an alternate format.
    let signed = valid(&manifest(&files, &bytes)).unwrap();
    assert_eq!(validate_archive(Cursor::new(bytes), &signed).unwrap().files, files);
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in &files { writer.start_file(name, SimpleFileOptions::default().large_file(true)).unwrap(); writer.write_all(data).unwrap(); }
    let bytes = writer.finish().unwrap().into_inner();
    let signed = valid(&manifest(&files, &bytes)).unwrap();
    assert!(validate_archive(Cursor::new(bytes), &signed).is_err(), "per-file ZIP64 extra fields");
}

#[test]
fn installed_receipt_requires_exact_signed_members() {
    let files = fixture_files();
    let zip = zip(&files);
    let value = manifest(&files, &zip);
    let raw = serde_json::to_vec(&value).unwrap();
    let (key, sig) = fixture_sign(&raw);
    let verified = verify_installed_manifest(&raw, &sig, &key, TAG).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in &files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
    }
    verified.verify_installed_members(dir.path(), BUILD).unwrap();
    assert!(verified.verify_installed_members(dir.path(), "dev").is_err());
    fs::write(dir.path().join("shader-replace/ffffffffffffffff.pixel.dxil"), b"extra").unwrap();
    assert!(verified.verify_installed_members(dir.path(), BUILD).is_err());
    fs::remove_file(dir.path().join("shader-replace/ffffffffffffffff.pixel.dxil")).unwrap();
    fs::write(dir.path().join("vodka.exe"), b"changed").unwrap();
    assert!(verified.verify_installed_members(dir.path(), BUILD).is_err());
    assert!(verify_installed_manifest(&raw, &sig, &[8;32], TAG).is_err());
}
#[test]
fn unsigned_node_fixture_round_trips_the_real_signed_release_verifier() {
    // Exact bytes from tools/rebirth/release-package.test.mjs. Text hex keeps
    // raw JSON newlines independent of the working-tree line ending policy
    // and never checks in an actual ZIP, executable, or signature.
    let mut lines = include_str!("../../../../tools/rebirth/release-package.fixture.hex").lines();
    assert_eq!(lines.next(), Some("unsigned synthetic Node package fixture v1"));
    let decode = |line: &str, prefix: &str| -> Vec<u8> {
        let hex = line.strip_prefix(prefix).unwrap();
        assert!(!hex.is_empty() && hex.len() % 2 == 0);
        hex.as_bytes().chunks_exact(2)
            .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
            .collect()
    };
    let raw = decode(lines.next().unwrap(), "manifest=");
    let zip = decode(lines.next().unwrap(), "zip=");
    assert!(lines.next().is_none());
    let tag = "v0.0.1";
    let build = "123456789abc-20261225180000";
    // Sign in-memory using the existing deliberately public test-only seed.
    let (key, sig) = fixture_sign(&raw);
    let verified = verify_manifest(&raw, &sig, &key, tag, zip.len() as u64).unwrap();
    assert_eq!(verified.digest(), sha(&raw));
    assert_eq!(verified.manifest.build_id, build);
    let archive = validate_archive(Cursor::new(&zip), &verified).unwrap();
    assert_eq!(archive.files.len(), 14);
    assert_eq!(archive.files["vodka.exe"], fixture_pe(false, tag, build));
    assert_eq!(archive.files[LAUNCHER_NAME], fixture_pe(true, tag, build));
    for member in &verified.manifest.files {
        let bytes = &archive.files[&member.path];
        assert_eq!(member.size, bytes.len() as u64);
        assert_eq!(member.sha256, sha(bytes));
        if member.path != "vodka.exe" && member.path != LAUNCHER_NAME {
            assert_eq!(bytes, format!("synthetic fixture: {}\n", member.path).as_bytes());
        }
    }
    assert!(archive.files.contains_key("shader-replace/nvidia-od/191ecaed66eea3b1.compute.dxil"));
    let mut changed = raw.clone(); changed.push(b' ');
    assert!(verify_manifest(&changed, &sig, &key, tag, zip.len() as u64).is_err());
    let mut changed = zip; changed[30] ^= 1;
    assert!(validate_archive(Cursor::new(changed), &verified).is_err());
}

#[test]
fn stable_helper_current_receipt_authenticates_its_own_canonical_tag() {
    let files=fixture_files();let bytes=zip(&files);let original=manifest(&files,&bytes);
    let raw=serde_json::to_vec(&original).unwrap();let (key,sig)=fixture_sign(&raw);
    let verified=verify_current_receipt(&raw,&sig,&key).unwrap();
    assert_eq!(verified.tag(),TAG);
    assert_eq!(verified.build_id(),BUILD);
    assert_eq!(verified.archive_size(),bytes.len() as u64);
    assert_eq!(verified.digest(),sha(&raw));
    assert!(verify_installed_manifest(&raw,&sig,&key,"v0.0.1").is_err(),"exact-tag API still strict");
    assert!(verify_current_receipt(&raw,&[0;64],&key).is_err());
    for tag in ["0.0.2","v0.0.02","v0.0.2-beta.1","v0.0.2/../"] {
        let mut wrong=original.clone();wrong.tag=tag.into();
        let raw=serde_json::to_vec(&wrong).unwrap();let (key,sig)=fixture_sign(&raw);
        assert!(verify_current_receipt(&raw,&sig,&key).is_err(),"{tag}");
    }
}

#[test]
fn fresh_full_signed_shader_inventory_is_not_tied_to_historical_pack_bytes() {
    // Inert byte fixtures and the public test seed only. No shader execution.
    let mut files = fixture_files();
    files.retain(|name, _| !name.starts_with("shader-replace/"));
    for name in crate::pcsetup::RELEASE_SHADERS.iter().copied().chain([crate::pcsetup::SHADOW_OD]) {
        files.insert(format!("shader-replace/{name}"), format!("fresh fixture bytes: {name}").into_bytes());
    }
    let fixture = tempfile::tempdir().unwrap();
    let write_member = |name: &str, bytes: &[u8]| {
        let path = fixture.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    };
    for (name, bytes) in &files { write_member(name, bytes); }

    let verify = |files: &BTreeMap<String, Vec<u8>>| {
        let value = manifest(files, &zip(files));
        let raw = serde_json::to_vec(&value).unwrap();
        let (key, sig) = fixture_sign(&raw);
        verify_installed_manifest(&raw, &sig, &key, TAG).unwrap()
    };
    let old = verify(&files);
    assert!(old.matches_source_shader_inventory());
    drop(old.verify_installed_members(fixture.path(), BUILD).unwrap());

    // Even a same-size changed member fails under the previous receipt.
    let selected = format!("shader-replace/{}", crate::pcsetup::SHADOW_OD);
    let changed = files.get_mut(&selected).unwrap();
    changed[0] ^= 1;
    write_member(&selected, changed);
    assert!(old.verify_installed_members(fixture.path(), BUILD).is_err());
    // The newly signed exact pack, not the historical upstream hash, is
    // authenticated. It still cannot leave out a required member.
    let fresh = verify(&files);
    assert_ne!(fresh.digest(), old.digest());
    assert!(fresh.matches_source_shader_inventory());
    drop(fresh.verify_installed_members(fixture.path(), BUILD).unwrap());
    let mut incomplete = files.clone();
    incomplete.remove(&selected).unwrap();
    assert!(!verify(&incomplete).matches_source_shader_inventory());
    fs::remove_file(fixture.path().join(&selected)).unwrap();
    assert!(fresh.verify_installed_members(fixture.path(), BUILD).is_err());
    write_member(&selected, files.get(&selected).unwrap());

    // Any unlisted member, including the stale-pack marker, fails exact
    // physical inventory verification even when all signed bytes match.
    let extra = "shader-replace/.vodka-build";
    write_member(extra, b"not trusted");
    assert!(fresh.verify_installed_members(fixture.path(), BUILD).is_err());
    fs::remove_file(fixture.path().join(extra)).unwrap();
    assert!(fresh.verify_installed_members(fixture.path(), BUILD).is_ok());
}
