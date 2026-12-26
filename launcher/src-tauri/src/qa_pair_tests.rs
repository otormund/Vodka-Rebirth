use super::*;

#[test]
fn local_pair_markers_are_distinct_from_public_release_or_other_qa_build() {
    const ID: &str = "qa-123456789abc-20261225180000";
    let bytes = fixture_pe(ID);
    verify_qa_executable(&bytes,ID).unwrap();
    assert!(verify_qa_executable(&fixture_pe("qa-ffffffffffff-20261225180000"),ID).is_err());
    let mut wrong=bytes.clone(); wrong.extend_from_slice(b"VODKA-BUILD-ID:123456789abc-20261225180000;");
    assert!(verify_qa_executable(&wrong,ID).is_err());
    let mut wrong=bytes.clone(); wrong.extend_from_slice(b"VODKA-REBIRTH-LOCAL-QA:qa-ffffffffffff-20261225180000;");
    assert!(verify_qa_executable(&wrong,ID).is_err());
    let mut wrong=bytes.clone(); wrong[0x84..0x86].copy_from_slice(&0x14cu16.to_le_bytes());
    assert!(verify_qa_executable(&wrong,ID).is_err());
}

fn fixture_pe(id:&str)->Vec<u8>{
    let mut bytes=vec![0u8;0x80+24+0xf0];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
    bytes[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
    bytes[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
    bytes[0x94..0x96].copy_from_slice(&0xf0u16.to_le_bytes());
    bytes[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
    bytes.extend_from_slice(b"app.otormund.vodkarebirth");
    bytes.extend_from_slice(b"VODKA-BUILD-ID:dev;");
    bytes.extend_from_slice(format!("VODKA-REBIRTH-LOCAL-QA:{id};").as_bytes());
    bytes
}

#[test]
fn normal_build_has_no_qa_mode_or_activation_namespace() {
    #[cfg(not(feature="rebirth-local-qa"))] {
        assert!(!active());
        assert_eq!(activation_id(),env!("VODKA_BUILD_ID"));
    }
}
