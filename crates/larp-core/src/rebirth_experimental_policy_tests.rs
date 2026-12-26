use super::*;

const BUILD: &str = "abcdef123456-20261225000000";

#[test]
fn exact_experimental_lanes_and_explicit_build_permission() {
    for lane in [Lane::Latewarp, Lane::SignedNr,Lane::OpenNr] {
        assert_eq!(Lane::parse(lane.id()),Some(lane));
        let approval=Approval{lane,build_id:BUILD.to_owned(),sha256:lane.sha256().to_owned()};
        assert_eq!(Approval::decode(approval.encode().as_bytes()).unwrap(),Some(approval.clone()));
        for malformed in [
            approval.encode().trim_end().to_owned(),
            approval.encode().replace(BUILD,"dev"),
            approval.encode().replace(lane.sha256(),&"0".repeat(64)),
            format!("{}unexpected\n",approval.encode()),
        ] { assert!(Approval::decode(malformed.as_bytes()).is_err()); }
    }
    assert_eq!(Approval::decode(OFF.as_bytes()).unwrap(),None);
    for id in ["", "DLSS-NR", "DLSS-NR-COMPAT", "dlss-int8", "mfg", "../dlss-nr", "dlss-nr,dlss-latewarp"] {
        assert!(Lane::parse(id).is_none());
    }
}

#[test]
fn conservative_actual_gpu_and_driver_matrix() {
    for model in ["NVIDIA GeForce RTX 2060", "NVIDIA GeForce RTX 3090 Ti", "NVIDIA GeForce RTX 4050 Laptop GPU", "NVIDIA GeForce RTX 5090 D"] {
        assert!(eligible_lane(Lane::Latewarp,0x10de,model,Some(62147)), "{model}");
    }
    assert!(eligible_lane(Lane::SignedNr,0x10de,"NVIDIA GeForce RTX 5090",Some(61088)));
    for model in ["NVIDIA GeForce RTX 2060","NVIDIA GeForce RTX 3090 Ti","NVIDIA GeForce RTX 4050 Laptop GPU"] {
        assert!(eligible_lane(Lane::OpenNr,0x10de,model,Some(61088)));
        assert!(!eligible_lane(Lane::OpenNr,0x10de,model,Some(61087)));
        assert!(!eligible_lane(Lane::OpenNr,0x10de,model,None));
    }
    assert!(!eligible_lane(Lane::OpenNr,0x10de,"NVIDIA GeForce RTX 5090",Some(62147)));
    assert!(!eligible_lane(Lane::OpenNr,0x1002,"NVIDIA GeForce RTX 4050",Some(62147)));
    for (vendor,model,driver) in [
        (0x10de,"NVIDIA GeForce RTX 4050 Laptop GPU",Some(62147)),
        (0x10de,"NVIDIA GeForce RTX 5090",Some(61087)),
        (0x10de,"NVIDIA GeForce RTX 5090",None),
        (0x1002,"NVIDIA GeForce RTX 5090",Some(62147)),
        (0x10de,"GeForce GTX 5090",Some(62147)),
        (0x10de,"NVIDIA GeForce RTX 5090 unknown",Some(62147)),
    ] { assert!(!eligible_lane(Lane::SignedNr,vendor,model,driver),"{model}"); }
    assert!(!eligible_lane(Lane::Latewarp,0x10de,"GeForce RTX 4050",None));
    assert!(!eligible_lane(Lane::Latewarp,0x10de,"GeForce GTX 1080",Some(62147)));
}

#[cfg(windows)]
#[test]
fn exact_synthetic_member_pins_and_consent_round_trip_without_loading() {
    use std::fs;
    // Use a unique plain fixture near the inert test binary (TEMP may be
    // redirected). No new dependency or real profile access.
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            for file in ["install/dlss/nvngx_latewarp.dll","install/dlss/nvngx_dlss.dll",
                "install/dlss/nvngx_dlssnr.dll","install/dlss/NVIDIA-DLSS-310.9.16-LICENSE.txt",
                "install/dlss/extra.dll","external-link.dll","install/dlss-nr-compat/nvngx_dlssnr.dll",
                "install/dlss-nr-compat/extra.dll",CONSENT_FILE] {
                let _=fs::remove_file(self.0.join(file));
            }
            for dir in ["install/dlss-nr-compat","install/dlss","install"] { let _=fs::remove_dir(self.0.join(dir)); }
            let _=fs::remove_dir(&self.0);
        }
    }
    let exe=std::env::current_exe().unwrap();
    let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let fixture=Fixture(exe.parent().unwrap().join(format!("rebirth-experimental-fixture-{}-{nonce}",std::process::id())));
    fs::create_dir(&fixture.0).unwrap();
    let base=fixture.0.as_path();
    let lane=Lane::Latewarp;
    let dir=base.join("install/dlss");
    fs::create_dir_all(&dir).unwrap();
    let path=dir.join(lane.member());
    let mut pe=vec![0u8;512];
    pe[..2].copy_from_slice(b"MZ");
    pe[60..64].copy_from_slice(&64u32.to_le_bytes());
    pe[64..68].copy_from_slice(b"PE\0\0");
    pe[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
    pe[70..72].copy_from_slice(&1u16.to_le_bytes());
    pe[84..86].copy_from_slice(&240u16.to_le_bytes());
    pe[86..88].copy_from_slice(&0x2000u16.to_le_bytes());
    pe[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
    let sha=windows_files::sha256(&pe[..]).unwrap();
    let staged=base.join("experimental-runtimes/dlss-latewarp");
    fs::create_dir_all(&staged).unwrap();
    fs::write(staged.join(lane.member()),&pe).unwrap();
    assert!(windows_files::scan_expected(base,lane,pe.len() as u64,&sha).is_err());
    fs::remove_file(staged.join(lane.member())).unwrap();
    fs::remove_dir(&staged).unwrap();
    fs::remove_dir(staged.parent().unwrap()).unwrap();
    fs::write(&path,&pe).unwrap();
    // Launcher independently verifies these named co-resident installed
    // files; the selected model still requires its exact held digest.
    fs::write(dir.join("nvngx_dlss.dll"),b"synthetic peer").unwrap();
    fs::write(dir.join("nvngx_dlssnr.dll"),b"synthetic peer").unwrap();
    fs::write(dir.join("NVIDIA-DLSS-310.9.16-LICENSE.txt"),b"fixture license").unwrap();
    assert_eq!(windows_files::sha256(&b"abc"[..]).unwrap(),"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    // Synthetic content can never pass the real package's exact pin.
    assert!(scan(base,lane).is_err());
    assert!(read_approval(base).unwrap().is_none());
    // A similarly named signed file in dlss is not the compatibility lane.
    let open_select=||windows_files::scan_expected(base,Lane::OpenNr,pe.len() as u64,&sha);
    assert!(open_select().is_err());
    let compat_dir=base.join("install/dlss-nr-compat");
    fs::create_dir(&compat_dir).unwrap();
    let compat_path=compat_dir.join("nvngx_dlssnr.dll");
    fs::write(&compat_path,&pe).unwrap();
    let compat=open_select().unwrap();
    assert_eq!(compat.path(),compat_path);
    assert!(scan(base,Lane::OpenNr).is_err());
    let compat_approval=Approval::for_selection(BUILD,&compat).unwrap();
    assert!(compat_approval.matches(BUILD,&compat));
    assert!(fs::write(&compat_path,b"tamper").is_err());
    drop(compat);
    fs::write(compat_dir.join("extra.dll"),b"foreign").unwrap();
    assert!(open_select().is_err());
    fs::remove_file(compat_dir.join("extra.dll")).unwrap();
    let select=|| windows_files::scan_expected(base,lane,pe.len() as u64,&sha);
    let held=select().unwrap();
    assert_eq!(held.path(),path);
    assert!(fs::write(&path,b"tamper").is_err());
    assert!(fs::write(dir.join("nvngx_dlss.dll"),b"tamper").is_err());
    let approval=Approval::for_selection(BUILD,&held).unwrap();
    assert!(approval.matches(BUILD,&held));
    assert!(!approval.matches("abcdef123457-20261225000000",&held));
    write_approval(base,Some(&approval)).unwrap();
    assert_eq!(read_approval(base).unwrap(),Some(approval.clone()));
    write_approval(base,None).unwrap();
    assert!(read_approval(base).unwrap().is_none());
    let record=base.join(CONSENT_FILE);
    fs::write(&record,b"torn").unwrap();
    assert!(read_approval(base).is_err());
    assert!(write_approval(base,Some(&approval)).is_err());
    assert_eq!(fs::read(&record).unwrap(),b"torn");
    // Explicit Disable/rollback may clear bounded torn consent, never enable
    // over it. Unexpected large files still remain untouched.
    write_approval(base,None).unwrap();
    assert!(read_approval(base).unwrap().is_none());
    let oversized=vec![b'x';MAX_APPROVAL as usize+1];
    fs::write(&record,&oversized).unwrap();
    assert!(write_approval(base,None).is_err());
    assert_eq!(fs::read(&record).unwrap(),oversized);
    fs::remove_file(&record).unwrap();
    drop(held);
    fs::write(dir.join("extra.dll"),b"foreign").unwrap();
    assert!(select().is_err());
    fs::remove_file(dir.join("extra.dll")).unwrap();
    let linked=base.join("external-link.dll");
    fs::hard_link(&path,&linked).unwrap();
    assert!(select().is_err());
    fs::remove_file(linked).unwrap();
    let mut changed=pe.clone();changed[511]^=1;
    fs::write(&path,changed).unwrap();
    assert!(select().is_err());
}
