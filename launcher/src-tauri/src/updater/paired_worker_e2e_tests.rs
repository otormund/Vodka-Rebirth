use super::*;
use super::super::paired_tx::{Engine,Input,Selection,Previous,State,tests::{Fixture,package_with_launcher}};
use super::super::signed::{LAUNCHER_NAME,MANIFEST_NAME,SIGNATURE_NAME,PRODUCT};
use ring::signature::{Ed25519KeyPair,KeyPair};
use std::{os::windows::process::CommandExt,process::Command};

const BASE_ENV:&str="REBIRTH_WORKER_FIXTURE_BASE";
const ROLE_ENV:&str="REBIRTH_WORKER_FIXTURE_ROLE";
const MODE_ENV:&str="REBIRTH_WORKER_FIXTURE_MODE";
const WORKER_FILTER:&str="updater::paired_worker::e2e_tests::nested_worker_fixture";
const PARENT_FILTER:&str="updater::paired_worker::e2e_tests::nested_old_parent_fixture";
fn test_key()->[u8;32] { Ed25519KeyPair::from_seed_unchecked(&[7;32]).unwrap().public_key().as_ref().try_into().unwrap() }
fn base()->PathBuf {
    let path=PathBuf::from(std::env::var_os(BASE_ENV).unwrap());
    assert_eq!(path.file_name().unwrap(),"rebirth");
    assert_eq!(fs::read(path.join("fixture-input/fixture-only")).unwrap(), b"synthetic worker fixture");
    path
}
fn fixture_env(base:&Path,role:&str,mode:&str)->Vec<(OsString,OsString)> {
    vec![(BASE_ENV.into(),base.as_os_str().to_owned()),(ROLE_ENV.into(),role.into()),(MODE_ENV.into(),mode.into())]
}
fn fixture_args(filter:&str)->Vec<OsString> {
    vec!["--exact".into(),filter.into(),"--nocapture".into()]
}

#[test]
fn nested_old_parent_fixture() {
    if std::env::var_os(ROLE_ENV).as_deref()!=Some(OsStr::new("parent")) { return; }
    let base=base();
    let mode=std::env::var(MODE_ENV).unwrap();
    let input_dir=base.join("fixture-input");
    let selection:Selection=serde_json::from_slice(&fs::read(input_dir.join("selection.json")).unwrap()).unwrap();
    let old_raw=fs::read(base.join("updates/current").join(MANIFEST_NAME)).unwrap();
    let old_sig=fs::read(base.join("updates/current").join(SIGNATURE_NAME)).unwrap();
    let new_raw=fs::read(input_dir.join("new.json")).unwrap();
    let new_sig=fs::read(input_dir.join("new.sig")).unwrap();
    let zip=fs::read(input_dir.join("package.zip")).unwrap();
    let engine=Engine::prepare(&base,&test_key(),&selection,Input{previous:Some((&old_raw,&old_sig)),
        new_raw:&new_raw,new_sig:&new_sig,zip:&zip}).unwrap();
    let prepared=engine.into_handoff().unwrap();
    let mut child=spawn_handoff(&std::env::current_exe().unwrap(),&fixture_args(WORKER_FILTER),
        &fixture_env(&base,"helper",&mode),&prepared).unwrap();
    child.await_ready(Instant::now()+Duration::from_secs(10)).unwrap();
    // Signed originals/current receipt must still be untouched even after
    // the helper independently verified and sent its private READY.
    assert_eq!(fs::read(base.join("updates/current").join(MANIFEST_NAME)).unwrap(),old_raw);
    assert_eq!(fs::read(base.join("install/README.md")).unwrap(),b"v0.0.1/README.md");
    if mode!="nogo" { child.send_go().unwrap(); }
    drop(child);drop(prepared);
    // Return normally and let the *actual* parent process exit. The helper
    // retains the exact parent PROCESS handle and all three deny-share leases.
}

#[test]
fn nested_worker_fixture() {
    if std::env::var_os(ROLE_ENV).as_deref()!=Some(OsStr::new("helper")) { return; }
    let base=base();
    let mode=std::env::var(MODE_ENV).unwrap();
    let IncomingHandoff{binding,mut gate,mut request,mut ready,leases}=receive_handoff(Instant::now()+Duration::from_secs(10)).unwrap();
    let txid=binding.txid().iter().map(|b|format!("{b:02x}")).collect::<String>();
    let digest=binding.manifest_digest().iter().map(|b|format!("{b:02x}")).collect::<String>();
    let mut engine=Engine::resume_adopted(&base,&test_key(),leases,&txid,&digest).unwrap();
    ready.write_all(&gate.ready().unwrap()).unwrap();drop(ready);
    let go=read_to_eof(&mut request,health_wire::FRAME_LEN,Instant::now()+Duration::from_secs(10)).unwrap();
    drop(request);
    if go.is_empty() {
        assert!(gate.parent.wait_exit(Duration::from_secs(10)).unwrap().is_some());
        assert_eq!(engine.state(),State::Prepared);
        drop(engine);
        fs::write(base.join("fixture-input/result"),b"no-go").unwrap();
        return;
    }
    gate.accept_go(&go).unwrap();
    let permit=gate.permit(Duration::from_secs(10)).unwrap();
    engine.apply_verified(permit).unwrap();
    let candidate=engine.candidate_executable().unwrap();
    assert_eq!(candidate.path(),base.join("install").join(LAUNCHER_NAME));
    let mut probe=spawn_probe(candidate.path(),&[health_wire::HEALTH_ARG.into()],&[(MODE_ENV.into(),mode.clone().into())]).unwrap();
    drop(candidate);
    let result=match probe.await_health(engine.txid(),engine.candidate_digest(),Duration::from_secs(10)) {
        Ok(health)=> { engine.commit_verified(health).unwrap(); b"committed".as_slice() },
        Err(error)=> {
            assert_eq!(mode,"wrong","{error:#}");
            assert!(probe.process.wait_exit(Duration::from_secs(10)).unwrap().is_some());
            assert_eq!(engine.recover(|_|Ok(())).unwrap(),State::RolledBack);
            b"rolledback".as_slice()
        }
    };
    drop(probe);
    let published=engine.with_terminal_receipt(crate::updater::receipt::publish).unwrap();
    engine.archive_after_receipt(published).unwrap();
    fs::write(base.join("fixture-input/result"),result).unwrap();
}

fn synthetic_executable(patch:u32,build:&str) -> Vec<u8> {
    let temp=tempfile::tempdir().unwrap();
    let output=temp.path().join("fixture-health.exe");
    let source=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/updater/paired_worker_fixture_child.rs");
    let rustc=std::env::var_os("RUSTC").unwrap_or_else(||"rustc".into());
    let status=Command::new(rustc).args(["--edition=2024","-C","debuginfo=0","-Awarnings"])
        .arg(&source).arg("-o").arg(&output).env("RUSTUP_AUTO_INSTALL","0")
        .creation_flags(CREATE_NO_WINDOW.0).status().unwrap();
    assert!(status.success(),"Cannot compile standalone synthetic health fixture");
    let mut bytes=fs::read(output).unwrap();
    // Synthetic PE overlay carries exactly the same fixture product/build/
    // launcher version format as the signed manifest tests. Windows loads
    // the real program above, not a fabricated header or a game executable.
    bytes.extend_from_slice(format!("VODKA-BUILD-ID:{build};").as_bytes());
    bytes.extend_from_slice(PRODUCT.as_bytes());
    for unit in "VS_VERSION_INFO\0\0".encode_utf16() { bytes.extend_from_slice(&unit.to_le_bytes()); }
    for word in [0xfeef04bdu32,0x10000,0,patch<<16,0,patch<<16] { bytes.extend_from_slice(&word.to_le_bytes()); }
    bytes
}
#[test]
fn phase_c_worker_nested_signed_update_e2e() {
    let child=synthetic_executable(2,"abcdef123456-20261225000001");
    for mode in ["valid","wrong","nogo"] {
        let fixture=Fixture::new();
        let new=package_with_launcher("v0.0.2","abcdef123456-20261225000001",true,false,Some(child.clone()));
        let selection=Selection{previous:Previous::Installed(fixture.old.receipt.clone()),candidate:new.receipt.clone()};
        let input=fixture.base.join("fixture-input");
        fs::create_dir(&input).unwrap();
        fs::write(input.join("fixture-only"),b"synthetic worker fixture").unwrap();
        fs::write(input.join("selection.json"),serde_json::to_vec(&selection).unwrap()).unwrap();
        fs::write(input.join("new.json"),&new.raw).unwrap();
        fs::write(input.join("new.sig"),&new.sig).unwrap();
        fs::write(input.join("package.zip"),&new.zip).unwrap();
        // Synthetic previously approved native-code record. A real build
        // transition must revoke this even if the candidate rolls back;
        // no-GO preserves it because no build transition was authorized.
        let approval=crate::rebirth_native_mod_policy::Approval {
            build_id:"abcdef123456-20261225000000".into(),inventory_digest:"a".repeat(64),
        };
        crate::rebirth_native_mod_policy::write_approval(&fixture.base,Some(&approval)).unwrap();
        let lane=crate::rebirth_experimental_policy::Lane::Latewarp;
        let experimental=crate::rebirth_experimental_policy::Approval {
            lane,build_id:approval.build_id.clone(),sha256:lane.sha256().to_owned(),
        };
        crate::rebirth_experimental_policy::write_approval(&fixture.base,Some(&experimental)).unwrap();
        let mut parent=Command::new(std::env::current_exe().unwrap()).args(fixture_args(PARENT_FILTER))
            .envs(fixture_env(&fixture.base,"parent",mode)).creation_flags(CREATE_NO_WINDOW.0)
            .spawn().unwrap();
        let deadline=Instant::now()+Duration::from_secs(30);
        let parent_status=loop {
            if let Some(status)=parent.try_wait().unwrap(){break status;}
            assert!(Instant::now()<deadline,"fixture old parent did not exit");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(parent_status.success(),"fixture old parent failed ({mode})");
        let result=loop {
            match fs::read(input.join("result")) {
                Ok(value)=>break value,
                Err(error) if error.kind()==std::io::ErrorKind::NotFound=>(),
                Err(error)=>panic!("fixture result: {error}"),
            }
            assert!(Instant::now()<deadline,"nested worker did not finish ({mode})");
            std::thread::sleep(Duration::from_millis(20));
        };
        match mode {
            "valid"=>{
                assert_eq!(result,b"committed");
                for (name,bytes) in &new.files { assert_eq!(&fs::read(fixture.root().join(name)).unwrap(),bytes); }
                assert_eq!(fs::read(fixture.base.join("updates/current").join(MANIFEST_NAME)).unwrap(),new.raw);
                assert!(!fixture.active().exists());
            }
            "wrong"=>{
                assert_eq!(result,b"rolledback");fixture.assert_previous();
                assert_eq!(fs::read(fixture.base.join("updates/current").join(MANIFEST_NAME)).unwrap(),fixture.old.raw);
                assert!(!fixture.active().exists());
            }
            _=>{
                assert_eq!(result,b"no-go");fixture.assert_previous();assert!(fixture.active().is_dir());
                // Retry recovery of PREPARED without executing any payload.
                let mut recovered=Engine::resume(&fixture.base,&test_key(),&selection).unwrap();
                assert_eq!(recovered.recover(|_|Ok(())).unwrap(),State::RolledBack);
            }
        }
        assert_eq!(crate::rebirth_native_mod_policy::read_approval(&fixture.base).unwrap(),
            if mode=="nogo"{Some(approval)}else{None});
        assert_eq!(crate::rebirth_experimental_policy::read_approval(&fixture.base).unwrap(),
            if mode=="nogo"{Some(experimental)}else{None});
        fixture.assert_unrelated();
    }
}

#[test]
fn phase_c_prepare_ready_pin_real_signed_old_launcher_while_exact_image_runs(){
    let fixture=Fixture::new();
    let exe=synthetic_executable(1,"abcdef123456-20261225000000");
    let old=package_with_launcher("v0.0.1","abcdef123456-20261225000000",false,false,Some(exe));
    let current=fixture.base.join("updates/current");
    fs::write(current.join(MANIFEST_NAME),&old.raw).unwrap();
    fs::write(current.join(SIGNATURE_NAME),&old.sig).unwrap();
    let old_launcher=fixture.root().join(LAUNCHER_NAME);
    fs::write(&old_launcher,&old.files[LAUNCHER_NAME]).unwrap();
    let stop=fixture.base.join("synthetic-old-stop");
    let mut process=Command::new(&old_launcher).arg("--fixture-old-wait")
        .env("REBIRTH_WORKER_FIXTURE_STOP",&stop).creation_flags(CREATE_NO_WINDOW.0).spawn().unwrap();
    assert!(process.try_wait().unwrap().is_none());
    let selection=Selection{previous:Previous::Installed(old.receipt.clone()),candidate:fixture.new.receipt.clone()};
    let engine=Engine::prepare(&fixture.base,&test_key(),&selection,Input{
        previous:Some((&old.raw,&old.sig)),new_raw:&fixture.new.raw,new_sig:&fixture.new.sig,zip:&fixture.new.zip}).unwrap();
    let handoff=engine.into_handoff().unwrap(); // same read-only READY verification
    assert!(process.try_wait().unwrap().is_none(),"Old signed launcher exited before PREPARE/READY proof");
    assert_eq!(fs::read(&old_launcher).unwrap(),old.files[LAUNCHER_NAME]);
    fs::write(&stop,b"exit fixture").unwrap();
    assert!(process.wait().unwrap().success());
    drop(handoff);
    // Only after exact old image exit can the replacing transaction request
    // DELETE access and move the authenticated original to its backup.
    let mut engine=Engine::resume(&fixture.base,&test_key(),&selection).unwrap();
    engine.apply(|_|Ok(())).unwrap();
    assert_eq!(engine.recover(|_|Ok(())).unwrap(),State::RolledBack);
    assert_eq!(fs::read(&old_launcher).unwrap(),old.files[LAUNCHER_NAME]);
}
