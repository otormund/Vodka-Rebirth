use super::*;
use ring::signature::{Ed25519KeyPair,KeyPair};
use std::cell::Cell;
fn fixture_helper(folder:&Path,tag:&str,build:&str)->([u8;32],Vec<u8>,Vec<u8>,Vec<u8>){
    fs::create_dir_all(folder).unwrap();
    let mut exe=vec![0u8;0x80+24+0xf0];
    exe[..2].copy_from_slice(b"MZ");
    exe[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    exe[0x80..0x84].copy_from_slice(b"PE\0\0");
    exe[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
    exe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
    exe[0x94..0x96].copy_from_slice(&0xf0u16.to_le_bytes());
    exe[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
    exe.extend_from_slice(PRODUCT.as_bytes());
    exe.extend_from_slice(format!("VODKA-BUILD-ID:{build};").as_bytes());
    exe.extend_from_slice(HELPER_PROTOCOL_MARKER.as_bytes());
    exe.extend_from_slice(HELPER_ENTRY_MARKER.as_bytes());
    let raw=serde_json::to_vec(&serde_json::json!({
        "schema":1,"kind":"rebirth-bootstrap-helper","product":PRODUCT,"repository":REPOSITORY,
        "target":TARGET,"tag":tag,"build_id":build,"protocol":1,
        "helper":{"path":HELPER_NAME,"size":exe.len(),"sha256":format!("{:x}",Sha256::digest(&exe))}
    })).unwrap();
    let pair=Ed25519KeyPair::from_seed_unchecked(&[9u8;32]).unwrap();
    let key=pair.public_key().as_ref().try_into().unwrap();
    let sig=pair.sign(&raw).as_ref().to_vec();
    fs::write(folder.join(HELPER_NAME),&exe).unwrap();
    fs::write(folder.join(HELPER_MANIFEST),&raw).unwrap();
    fs::write(folder.join(HELPER_SIGNATURE),&sig).unwrap();
    (key,raw,sig,exe)
}

#[test]
fn phase_c_bootstrap_only_exact_private_admission_and_never_falls_into_normal_ui(){
    let normal=PathBuf::from(r"C:\fixture\vodka-rebirth-launcher.exe");
    let helper=PathBuf::from(r"C:\fixture\vodka-rebirth-bootstrap.exe");
    let arg=OsString::from(WORKER_ARG);
    assert_eq!(classify(&normal,&[],[false;6]).unwrap(),None);
    assert_eq!(classify(&helper,&[],[false;6]).unwrap(),Some(BootstrapMode::StableOrProvision));
    assert_eq!(classify(&helper,&[arg.clone()],[true;6]).unwrap(),Some(BootstrapMode::Worker));
    for (path,args,markers) in [
        (&normal,vec![arg.clone()],[true;6]),
        (&helper,vec![arg.clone()],[false;6]),
        (&helper,vec![arg.clone(),"extra".into()],[true;6]),
        (&helper,vec![],[true;6]),
        (&normal,vec![],[true,false,false,false,false,false]),
        (&helper,vec!["--rebirth-update-worker=bad".into()],[true;6]),
    ] { assert!(classify(path,&args,markers).is_err()); }
}

#[test]
fn phase_c_bootstrap_provision_exact_signed_trio_only_after_consent_no_overwrite(){
    let temp=tempfile::tempdir().unwrap();
    let download=temp.path().join("Downloads");
    let (key,raw,sig,exe)=fixture_helper(&download,"v0.0.1","abcdef123456-20261225000000");
    fs::write(download.join("private-unrelated.txt"),b"keep").unwrap();
    let base=temp.path().join("Rebirth");
    let source=open_bundle(&download,&key,false).unwrap();
    assert_eq!(source.tag,"v0.0.1");
    assert!(provision(&source,&base,&key,false,|_|Ok(())).is_err());
    assert!(!base.exists());
    let installed=provision(&source,&base,&key,true,|_|Ok(())).unwrap();
    assert!(installed.installed);
    let target=base.join("updates/bootstrap/v1");
    assert_eq!(installed.bundle.path,target.join(HELPER_NAME));
    assert_eq!(installed.bundle.raw,raw);
    assert_eq!(installed.bundle.sig,sig);
    assert_eq!(installed.bundle.exe,exe);
    assert_eq!(fs::read(download.join("private-unrelated.txt")).unwrap(),b"keep");
    assert!(!base.join("install").exists());
    drop(installed);
    let newer=temp.path().join("other-release");
    fixture_helper(&newer,"v0.0.2","abcdef123456-20261225000001");
    let newer=open_bundle(&newer,&key,false).unwrap();
    let existing=provision(&newer,&base,&key,true,|_|Ok(())).unwrap();
    assert!(!existing.installed);
    assert_eq!(existing.bundle.tag,"v0.0.1");
    assert_eq!(fs::read(target.join(HELPER_NAME)).unwrap(),exe);
}
#[test]
fn phase_c_bootstrap_conflicting_or_tampered_bundle_is_never_adopted(){
    let temp=tempfile::tempdir().unwrap();
    let download=temp.path().join("Downloads");
    let (key,_,_,exe)=fixture_helper(&download,"v0.0.1","abcdef123456-20261225000000");
    let source=open_bundle(&download,&key,false).unwrap();
    let base=temp.path().join("Rebirth");
    let target=base.join("updates/bootstrap/v1");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("unknown"),b"keep").unwrap();
    assert!(provision(&source,&base,&key,true,|_|Ok(())).is_err());
    assert_eq!(fs::read(target.join("unknown")).unwrap(),b"keep");
    assert!(!target.join(HELPER_NAME).exists());
    drop(source);
    let mut bad=exe;bad.push(0);
    fs::write(download.join(HELPER_NAME),bad).unwrap();
    assert!(open_bundle(&download,&key,false).is_err());
}
#[test]
fn phase_c_bootstrap_provision_interruption_retains_orphan_not_partial_fixed_bundle(){
    let temp=tempfile::tempdir().unwrap();
    let download=temp.path().join("Downloads");
    let (key,_,_,_)=fixture_helper(&download,"v0.0.1","abcdef123456-20261225000000");
    let source=open_bundle(&download,&key,false).unwrap();
    let mut points=Vec::new();
    let first=provision(&source,&temp.path().join("baseline"),&key,true,|point|{points.push(point);Ok(())}).unwrap();
    drop(first);
    assert_eq!(points.last(),Some(&ProvisionPoint::AfterPublish));
    for cut in 0..points.len(){
        let base=temp.path().join(format!("cut-{cut}"));
        let index=Cell::new(0);
        let result=provision(&source,&base,&key,true,|point|{
            let i=index.get();index.set(i+1);
            if i==cut{assert_eq!(point,points[cut]);bail!("fixture interrupted")};
            Ok(())
        });
        assert!(result.is_err());
        let target=base.join("updates/bootstrap/v1");
        if points[cut]==ProvisionPoint::AfterPublish{
            let valid=open_bundle(&target,&key,true).unwrap();
            assert_eq!(valid.digest,source.digest);
        }else{
            assert!(!target.exists(),"Partially provisioned helper became the fixed executable");
            let orphan=fs::read_dir(base.join("updates/bootstrap")).unwrap().flatten()
                .find(|entry|entry.file_name().to_string_lossy().starts_with("preparing-")).unwrap().path();
            assert!(orphan.is_dir());
            let retry=provision(&source,&base,&key,true,|_|Ok(())).unwrap();
            assert!(retry.installed);
            assert!(orphan.is_dir());
        }
    }
}

#[test]
fn phase_c_bootstrap_token_base_disagreement_is_refused_before_io(){
    let temp=tempfile::tempdir().unwrap();
    let actual=temp.path().join("token").join("Rebirth");
    let spoof=temp.path().join("environment").join("Rebirth");
    assert!(compare_token_base(actual.clone(),spoof.clone()).is_err());
    assert!(!actual.exists() && !spoof.exists());
    assert_eq!(compare_token_base(actual.clone(),actual.clone()).unwrap(),actual);
    let source=include_str!("paired_bootstrap.rs");
    assert!(source.contains("let base=actual_base()?;"));
    assert!(source.contains("base==actual_base()?"));
    assert!(source.contains("crate::process::public_launch::actual_base()?"));
}

#[test]
fn phase_c_public_update_capability_fails_closed_without_release_pin_or_writes(){
    let temp=tempfile::tempdir().unwrap();
    let base=temp.path().join("not-a-real-profile");
    let core=base.join("install/vodka.exe");
    // The ordinary debug/test launcher must not fetch metadata/assets,
    // provision a helper, or create any files merely because a caller
    // manufactures a syntactically well-formed update selection.
    assert!(!install_ready(&base,&core));
    assert!(begin_authenticated_forward(&base,&core,"v0.0.2",&"a".repeat(64)).is_err());
    assert!(!base.exists());
    let main=include_str!("../main.rs");
    let health=main.find("updater::run_health_requested").unwrap();
    let helper=main.find("updater::run_bootstrap_requested").unwrap();
    assert!(health<helper,"Helper must never intercept the ordinary candidate health lane");
}


#[test]
fn installer_shortcut_offer_requires_exact_committed_verified_pair_and_consent() {
    use crate::updater::paired_tx::tests::Fixture;
    let fixture=Fixture::new();
    let outcome=worker::WorkerOutcome{installed:Some(fixture.old.receipt.clone()),rolled_back:false};
    let ask_count=Cell::new(0);
    let create_count=Cell::new(0);
    offer_initial_shortcut(&fixture.base,&fixture.old.key,&outcome,
        ||{ask_count.set(ask_count.get()+1);true},
        |target|{
            create_count.set(create_count.get()+1);
            assert_eq!(target,fixture.root().join(LAUNCHER_NAME));
            assert!(File::options().write(true).open(target).is_err(),"Signed launcher must be pinned throughout creation");
            Ok(())
        },|error|panic!("unexpected failure: {error:#}"));
    assert_eq!((ask_count.get(),create_count.get()),(1,1));
    offer_initial_shortcut(&fixture.base,&fixture.old.key,&outcome,
        ||{ask_count.set(ask_count.get()+1);false},
        |_|panic!("declined installer option must not touch desktop"),
        |error|panic!("declined option unexpectedly errored: {error:#}"));
    assert_eq!((ask_count.get(),create_count.get()),(2,1));
    for outcome in [
        worker::WorkerOutcome{installed:Some(fixture.old.receipt.clone()),rolled_back:true},
        worker::WorkerOutcome{installed:None,rolled_back:false},
    ] {
        offer_initial_shortcut(&fixture.base,&fixture.old.key,&outcome,
            ||panic!("no offer without successful fresh commit"),
            |_|panic!("write on rollback"),|_|panic!("rollback should not need verification"));
    }
    fixture.assert_unrelated();
}

#[test]
fn installer_shortcut_offer_integrity_or_optional_write_failure_is_nonfatal() {
    use crate::updater::paired_tx::tests::Fixture;
    let fixture=Fixture::new();
    let installed=fixture.old.receipt.clone();
    let committed=worker::WorkerOutcome{installed:Some(installed.clone()),rolled_back:false};
    let failures=Cell::new(0);
    offer_initial_shortcut(&fixture.base,&fixture.old.key,&committed,
        ||true,|_|bail!("synthetic desktop collision"),
        |error|{assert!(error.to_string().contains("synthetic desktop collision"));failures.set(failures.get()+1);});
    assert_eq!(failures.get(),1);
    let mut wrong=installed;wrong.digest="f".repeat(64);
    let mismatch=worker::WorkerOutcome{installed:Some(wrong),rolled_back:false};
    offer_initial_shortcut(&fixture.base,&fixture.old.key,&mismatch,
        ||panic!("must not ask for a changed signed receipt"), |_|panic!("unverified target"),
        |_|failures.set(failures.get()+1));
    assert_eq!(failures.get(),2);
    let signature=fixture.base.join("updates/current").join(SIGNATURE_NAME);
    fs::remove_file(&signature).unwrap(); // Only synthetic, test-owned receipt.
    offer_initial_shortcut(&fixture.base,&fixture.old.key,&committed,
        ||panic!("must not ask without a current signature"), |_|panic!("unverified target"),
        |_|failures.set(failures.get()+1));
    assert_eq!(failures.get(),3);
    fs::write(&signature,&fixture.old.sig).unwrap();
    fs::write(fixture.root().join("vodka.exe"),b"tampered fixture").unwrap();
    offer_initial_shortcut(&fixture.base,&fixture.old.key,&committed,
        ||panic!("must not ask for a changed pair"), |_|panic!("unverified target"),
        |_|failures.set(failures.get()+1));
    assert_eq!(failures.get(),4);
    assert_eq!(fs::read(fixture.root().join("vodka.exe")).unwrap(),b"tampered fixture");
    fixture.assert_unrelated();
}
