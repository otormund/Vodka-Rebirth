use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
const TAG: &str = "v0.0.1";
const BUILD: &str = "123456789abc-20261225180000";

fn helper_pe() -> Vec<u8> {
    let mut data = vec![0u8; 0x80 + 24 + 0xf0];
    data[..2].copy_from_slice(b"MZ");
    data[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    data[0x80..0x84].copy_from_slice(b"PE\0\0");
    data[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
    data[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
    data[0x94..0x96].copy_from_slice(&0xf0u16.to_le_bytes());
    data[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
    data.extend_from_slice(format!("VODKA-BUILD-ID:{BUILD};").as_bytes());
    data.extend_from_slice(PRODUCT.as_bytes());
    data.extend_from_slice(HELPER_PROTOCOL_MARKER.as_bytes());
    data.extend_from_slice(HELPER_ENTRY_MARKER.as_bytes());
    data
}
fn sha(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }
fn descriptor(bytes: &[u8]) -> Descriptor {
    Descriptor { schema: 1, kind: KIND.into(), product: PRODUCT.into(),
        repository: REPOSITORY.into(), target: TARGET.into(), tag: TAG.into(),
        build_id: BUILD.into(), protocol: HELPER_PROTOCOL,
        helper: FileDigest { path: HELPER_NAME.into(), size: bytes.len() as u64, sha256: sha(bytes) }
    }
}
fn fixture_sign(raw: &[u8]) -> ([u8; 32], Vec<u8>) {
    // Deliberately public fixture seed, not connected to the production pin.
    let pair = Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap();
    (pair.public_key().as_ref().try_into().unwrap(), pair.sign(raw).as_ref().to_vec())
}
fn signed(value: &Descriptor) -> Result<VerifiedHelper> {
    let raw = serde_json::to_vec(value)?;
    let (key, sig) = fixture_sign(&raw);
    verify_descriptor(&raw, &sig, &key, Some(TAG), Some(value.helper.size))
}

#[test]
fn descriptor_authenticates_exact_helper_identity_and_literal_bytes() {
    let bytes = helper_pe();
    let d = descriptor(&bytes);
    let raw = serde_json::to_vec_pretty(&d).unwrap();
    let (key, sig) = fixture_sign(&raw);
    let verified = verify_descriptor(&raw, &sig, &key, Some(TAG), Some(bytes.len() as u64)).unwrap();
    assert_eq!(verified.digest(), sha(&raw));
    verified.verify_bytes(&bytes).unwrap();
    verify_descriptor(&raw, &sig, &key, None, None).unwrap().verify_bytes(&bytes).unwrap();
    assert!(verify_descriptor(&raw, &sig, &key, Some("v0.0.2"), None).is_err());
    assert!(verify_descriptor(&raw, &sig, &key, None, Some(bytes.len() as u64+1)).is_err());
    assert!(verify_descriptor(&raw, &sig, &[8;32], None, None).is_err());
    assert!(verify_descriptor(&raw, &sig[..63], &key, None, None).is_err());
    let mut tampered=raw; tampered.push(b' ');
    assert!(verify_descriptor(&tampered, &sig, &key, None, None).is_err());
    let mut tampered=bytes; tampered[30]^=1;
    assert!(verified.verify_bytes(&tampered).is_err());
}

#[test]
fn signed_but_wrong_context_never_authorizes_a_helper() {
    let good = descriptor(&helper_pe());
    for change in [
        ("schema",serde_json::json!(2)),
        ("kind",serde_json::json!("paired-release")),
        ("product",serde_json::json!("another")),
        ("repository",serde_json::json!("someone/other")),
        ("target",serde_json::json!("linux")),
        ("tag",serde_json::json!("v0.0.01")),
        ("build_id",serde_json::json!("dev")),
        ("protocol",serde_json::json!(2)),
        ("unknown",serde_json::json!(true)),
    ] {
        let mut value=serde_json::to_value(&good).unwrap();
        value[change.0]=change.1;
        let raw=serde_json::to_vec(&value).unwrap();
        let (key,sig)=fixture_sign(&raw);
        assert!(verify_descriptor(&raw,&sig,&key,None,None).is_err(),"{}", change.0);
    }
    for path in ["vodka.exe","../vodka-rebirth-bootstrap.exe","VODKA-REBIRTH-BOOTSTRAP.EXE","other.exe"] {
        let mut d=good.clone(); d.helper.path=path.into();
        assert!(signed(&d).is_err(),"{path}");
    }
    for size in [0, HELPER_LIMIT+1] {
        let mut d=good.clone(); d.helper.size=size;
        assert!(signed(&d).is_err());
    }
    let mut d=good.clone(); d.helper.sha256="1".repeat(63);
    assert!(signed(&d).is_err());
    let raw=vec![b' ';HELPER_MANIFEST_LIMIT as usize+1];
    let (key,sig)=fixture_sign(&raw);
    assert!(verify_descriptor(&raw,&sig,&key,None,None).is_err());
}

#[test]
fn even_signed_helper_bytes_require_x64_product_build_and_exact_protocol_marker() {
    let original=helper_pe();
    let mut cases=Vec::new();
    let mut wrong=original.clone(); wrong[0x84..0x86].copy_from_slice(&0x14cu16.to_le_bytes()); cases.push(wrong);
    let mut wrong=original.clone(); wrong[0x98..0x9a].copy_from_slice(&0x10bu16.to_le_bytes()); cases.push(wrong);
    let mut wrong=original.clone(); let at=wrong.windows(PRODUCT.len()).position(|s|s==PRODUCT.as_bytes()).unwrap(); wrong[at]^=1; cases.push(wrong);
    let mut wrong=original.clone(); let at=wrong.windows(BUILD.len()).position(|s|s==BUILD.as_bytes()).unwrap(); wrong[at]=b'f'; cases.push(wrong);
    let mut wrong=original.clone(); wrong.extend_from_slice(b"VODKA-BUILD-ID:ffffffffffaa-20261225180000;"); cases.push(wrong);
    let mut wrong=original.clone(); wrong.truncate(wrong.len()-b"VODKA-REBIRTH-BOOTSTRAP-ENTRY:1;".len()); cases.push(wrong);
    let mut wrong=original.clone(); let at=wrong.windows(HELPER_PROTOCOL_MARKER.len()).position(|s|s==HELPER_PROTOCOL_MARKER.as_bytes()).unwrap(); wrong.drain(at..at+HELPER_PROTOCOL_MARKER.len()); cases.push(wrong);
    let mut wrong=original.clone(); wrong.extend_from_slice(b"VODKA-REBIRTH-BOOTSTRAP-ENTRY:2;"); cases.push(wrong);
    let mut wrong=original.clone(); wrong.extend_from_slice(b"VODKA-REBIRTH-BOOTSTRAP-ENTRY:01;"); cases.push(wrong);
    let mut wrong=original.clone(); wrong.extend_from_slice(b"VODKA-REBIRTH-BOOTSTRAP-PROTOCOL:2;"); cases.push(wrong);
    for bytes in cases { assert!(signed(&descriptor(&bytes)).unwrap().verify_bytes(&bytes).is_err()); }
}

#[cfg(windows)]
#[test]
fn fixed_helper_bundle_holds_exact_plain_files_and_refuses_extras_or_links() {
    let dir=tempfile::tempdir().unwrap();
    let folder=dir.path().join("updates/bootstrap/v1");
    fs::create_dir_all(&folder).unwrap();
    let bytes=helper_pe();
    let raw=serde_json::to_vec(&descriptor(&bytes)).unwrap(); let (key,sig)=fixture_sign(&raw);
    fs::write(folder.join(HELPER_NAME),&bytes).unwrap();
    fs::write(folder.join(HELPER_MANIFEST),&raw).unwrap();
    fs::write(folder.join(HELPER_SIGNATURE),&sig).unwrap();
    let pinned=verify_helper_at(dir.path(),&key).unwrap();
    assert_eq!(pinned.path(),folder.join(HELPER_NAME));
    assert_eq!(pinned.descriptor().digest(),sha(&raw));
    // A verified executable handle prevents concurrent writers/deletion.
    assert!(fs::OpenOptions::new().write(true).open(folder.join(HELPER_NAME)).is_err());
    drop(pinned);
    fs::write(folder.join("unexpected.dll"),b"not inspected").unwrap();
    assert!(verify_helper_at(dir.path(),&key).is_err());
    fs::remove_file(folder.join("unexpected.dll")).unwrap();
    let other=dir.path().join("linked.exe");
    fs::hard_link(folder.join(HELPER_NAME),&other).unwrap();
    assert!(verify_helper_at(dir.path(),&key).is_err());
    fs::remove_file(other).unwrap();
    fs::remove_file(folder.join(HELPER_SIGNATURE)).unwrap();
    assert!(verify_helper_at(dir.path(),&key).is_err());
}

#[test]
fn node_helper_descriptor_round_trips_the_native_signed_verifier() {
    // Only literal hex of the synthetic PE+descriptor produced by the Node
    // writer; no installed binaries, private key or signature on disk.
    let mut lines=include_str!("../../../../tools/rebirth/release-helper.fixture.hex").lines();
    assert_eq!(lines.next(),Some("unsigned synthetic Node bootstrap helper v1"));
    let decode=|line: &str,prefix: &str|->Vec<u8>{
        let hex=line.strip_prefix(prefix).unwrap();
        assert!(!hex.is_empty() && hex.len()%2==0);
        hex.as_bytes().chunks_exact(2).map(|b|u8::from_str_radix(std::str::from_utf8(b).unwrap(),16).unwrap()).collect()
    };
    let raw=decode(lines.next().unwrap(),"manifest=");
    let bytes=decode(lines.next().unwrap(),"helper=");
    assert!(lines.next().is_none());
    assert_eq!(bytes,helper_pe());
    let (key,sig)=fixture_sign(&raw);
    let verified=verify_descriptor(&raw,&sig,&key,Some(TAG),Some(bytes.len() as u64)).unwrap();
    assert_eq!(verified.digest(),sha(&raw));
    verified.verify_bytes(&bytes).unwrap();
    let mut wrong=bytes; wrong[30]^=1;
    assert!(verified.verify_bytes(&wrong).is_err());
}
