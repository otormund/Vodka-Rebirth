use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::{cell::Cell, collections::BTreeMap, os::windows::io::IntoRawHandle};

const TAG: &str = "v0.0.2";
const BUILD: &str = "abcdef123456-20261225000000";
const TXID: &str = "0123456789abcdef0123456789abcdef";
fn sha(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }

fn pe(launcher: bool) -> Vec<u8> {
    let mut bytes = vec![0u8; 0x80 + 24 + 0xf0];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
    bytes[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
    bytes[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
    bytes[0x94..0x96].copy_from_slice(&0xf0u16.to_le_bytes());
    bytes[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
    bytes.extend_from_slice(format!("VODKA-BUILD-ID:{BUILD};").as_bytes());
    bytes.extend_from_slice(PRODUCT.as_bytes());
    if launcher {
        for unit in "VS_VERSION_INFO\0\0".encode_utf16() { bytes.extend_from_slice(&unit.to_le_bytes()); }
        for word in [0xfeef04bdu32, 0x10000, 0, 2 << 16, 0, 2 << 16] { bytes.extend_from_slice(&word.to_le_bytes()); }
    }
    bytes
}

struct Fixture { _tmp: tempfile::TempDir, base: PathBuf, key: [u8; 32], binding: Binding }
impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("rebirth");
        let install = base.join("install");
        let active = base.join("updates/v1/active");
        fs::create_dir_all(&active).unwrap();
        let mut files = BTreeMap::from([("vodka.exe".to_owned(), pe(false)), (LAUNCHER_NAME.to_owned(), pe(true))]);
        for path in ["LICENSE","README.md","CHANGELOG.md","licenses/Archivo-OFL.txt","licenses/D3D12MA-LICENSE.txt","licenses/D3D12MA-NOTICES.txt","licenses/NIS-LICENSE.txt","licenses/VI-Ultrawide-CREDITS.txt"] {
            files.insert(path.to_owned(), b"synthetic legal notice".to_vec());
        }
        for shader in crate::pcsetup::RELEASE_SHADERS.iter().copied().chain([crate::pcsetup::SHADOW_OD]) {
            files.insert(format!("shader-replace/{shader}"), b"synthetic shader".to_vec());
        }
        for (path, bytes) in &files {
            let dest = install.join(path);
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            fs::write(dest, bytes).unwrap();
        }
        let manifest = Manifest {
            schema:1, product:PRODUCT.into(), repository:REPOSITORY.into(), target:TARGET.into(),
            tag:TAG.into(), build_id:BUILD.into(),
            archive: FileDigest { path:ZIP_NAME.into(),size:123,sha256:"f".repeat(64) },
            files:files.iter().map(|(path,bytes)| FileDigest { path:path.clone(),size:bytes.len() as u64,sha256:sha(bytes) }).collect(),
        };
        let raw = serde_json::to_vec(&manifest).unwrap();
        let signer = Ed25519KeyPair::from_seed_unchecked(&[7;32]).unwrap();
        let key = signer.public_key().as_ref().try_into().unwrap();
        fs::write(active.join("new.json"), &raw).unwrap();
        fs::write(active.join("new.sig"), signer.sign(&raw).as_ref()).unwrap();
        let digest = sha(&raw);
        let plan = serde_json::json!({"schema":1,"txid":TXID,"selection":{"previous":"EmptyPrevious","candidate":{"tag":TAG,"digest":digest,"zip_size":123}},"entries":[]});
        fs::write(active.join("plan.json"),serde_json::to_vec(&plan).unwrap()).unwrap();
        let binding = Binding::from_hex(TXID,&digest,[9;32],221,110).unwrap();
        Self { _tmp:tmp,base,key,binding }
    }
    fn own(&self) -> PathBuf { self.base.join("install").join(LAUNCHER_NAME) }
    fn active(&self) -> PathBuf { self.base.join("updates/v1/active") }
    fn verify(&self) -> Result<PendingPair> { verify_pending_at(&self.base,&self.own(),&self.key,TAG,BUILD,&self.binding) }
    fn assert_read_only(&self) {
        for relative in ["launcher-config.json","data","cache","logs","instance"] {
            assert!(!self.base.join(relative).exists(),"{relative}");
        }
        assert!(!webview_path(&self.base,&self.binding).exists());
    }
}

#[test]
fn debug_dev_and_empty_pin_never_admit_a_candidate() {
    for (debug, dev) in [(true,false),(false,true),(true,true)] {
        let reads=Cell::new(0);
        assert!(release_gate(debug,dev,||{reads.set(reads.get()+1);Ok([7;32])}).is_err());
        assert_eq!(reads.get(),0);
    }
    assert!(release_gate(false,false,||trust_key("")).is_err());
}
#[test]
fn pending_pair_authenticates_without_current_receipt_or_normal_state() {
    let f=Fixture::new();
    let pair=f.verify().unwrap();
    assert_eq!(&pair.digest,f.binding.manifest_digest());
    assert!(!f.base.join("updates").join("current").exists());
    f.assert_read_only();
    // A conflicting old receipt is irrelevant to this private probe.
    let current=f.base.join("updates").join("current");
    fs::create_dir(&current).unwrap();
    fs::write(current.join(MANIFEST_NAME),b"old invalid fixture").unwrap();
    assert!(f.verify().is_ok());
    f.assert_read_only();
    assert!(fs::rename(f.own(),f.base.join("substitute.exe")).is_err(),"candidate must remain pinned");
    drop(pair);
}
#[test]
fn mismatched_plan_digest_build_signature_or_candidate_path_refuse_health() {
    let f=Fixture::new();
    let other=Binding::from_hex(TXID,&"a".repeat(64),[9;32],221,110).unwrap();
    assert!(verify_pending_at(&f.base,&f.own(),&f.key,TAG,BUILD,&other).is_err());
    assert!(verify_pending_at(&f.base,&f.own(),&f.key,TAG,"abcdef123456-20261225000001",&f.binding).is_err());
    assert!(verify_pending_at(&f.base,&f.base.join("foreign.exe"),&f.key,TAG,BUILD,&f.binding).is_err());
    let path=f.active().join("plan.json");
    let old=fs::read(&path).unwrap();
    let mut plan:serde_json::Value=serde_json::from_slice(&old).unwrap();
    plan["txid"]=serde_json::json!("00000000000000000000000000000001");
    fs::write(&path,serde_json::to_vec(&plan).unwrap()).unwrap();
    assert!(f.verify().is_err());
    fs::write(&path,old).unwrap();
    fs::write(f.active().join("new.sig"),[0;64]).unwrap();
    assert!(f.verify().is_err());
    f.assert_read_only();
}
#[test]
fn bad_or_foreign_shader_member_prevents_health_without_overwriting_it() {
    let f=Fixture::new();
    let own=f.base.join("install/shader-replace").join(crate::pcsetup::RELEASE_SHADERS[0]);
    let old=fs::read(&own).unwrap();
    fs::write(&own,b"tampered").unwrap();
    assert!(f.verify().is_err());
    assert_eq!(fs::read(&own).unwrap(),b"tampered");
    fs::write(&own,old).unwrap();
    let foreign=f.base.join("install/shader-replace/foreign.txt");
    fs::write(&foreign,b"foreign").unwrap();
    assert!(f.verify().is_err());
    assert_eq!(fs::read(foreign).unwrap(),b"foreign");
    f.assert_read_only();
}
#[test]
fn exact_health_frontend_payload_and_startup_admission() {
    use serde_json::json;
    let proof="00112233445566778899aabbccddeeff";
    assert_eq!(frontend_message(&json!({"protocol":1,"proof":proof})).unwrap(),(1,proof));
    for value in [json!({}),json!({"proof":proof}),json!({"protocol":1,"proof":proof,"path":"C:/other"}),json!({"protocol":"1","proof":proof}),json!([])] {
        assert!(frontend_message(&value).is_err(),"{value}");
    }
    assert_eq!(admission([OsStr::new("--play")],None,None).unwrap(),None);
    assert!(admission([OsStr::new("--play")],Some(OsStr::new("12")),Some(OsStr::new("13"))).is_err());
    assert_eq!(admission([OsStr::new(health_wire::HEALTH_ARG)],Some(OsStr::new("12")),Some(OsStr::new("13"))).unwrap(),Some((12,13)));
}
#[test]
fn all_three_worker_leases_must_deny_other_open_before_probe() {
    let temp=tempfile::tempdir().unwrap();
    let mut locks=Vec::new();
    for relative in ["install/.vodka-install.lock","updates/v1/update.lock","instance/running.lock"] {
        let path=temp.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        locks.push(File::options().create_new(true).read(true).write(true).share_mode(0).open(path).unwrap());
    }
    assert!(check_worker_leases(temp.path()).is_ok());
    locks.pop();
    assert!(check_worker_leases(temp.path()).is_err());
}
#[test]
fn real_synthetic_pipe_endpoints_become_noninheritable_and_transfer_exact_frame() {
    let (read, mut request_writer)=std::io::pipe().unwrap();
    let (mut ack_reader,write)=std::io::pipe().unwrap();
    let read=read.into_raw_handle();
    let write=write.into_raw_handle();
    for raw in [read,write] {
        // SAFETY: synthetic owned pipe endpoints, deliberately mark for
        // inheritance so the actual native admission can validate and clear.
        unsafe { SetHandleInformation(HANDLE(raw), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT).unwrap(); }
    }
    let (request,mut ack)=take_pipes(read as usize,write as usize).unwrap();
    for raw in [request.as_raw_handle(),ack.as_raw_handle()] {
        let mut flags=0;
        unsafe { GetHandleInformation(HANDLE(raw),&mut flags).unwrap(); }
        assert_eq!(flags & HANDLE_FLAG_INHERIT.0,0);
    }
    let binding=Binding::from_hex(TXID,&"a".repeat(64),[9;32],221,110).unwrap();
    request_writer.write_all(&binding.request_frame()).unwrap();
    drop(request_writer);
    let got=Binding::read_request(request).unwrap();
    let mut session=HealthSession::new(got,221,110,binding.manifest_digest(),"00112233445566778899aabbccddeeff").unwrap();
    let frame=session.complete(health_wire::HEALTH_WINDOW,health_wire::EMBEDDED_ROOT,1,"00112233445566778899aabbccddeeff").unwrap();
    ack.write_all(&frame).unwrap();
    drop(ack);
    assert!(binding.accept_ack(&mut ack_reader,221,Some(0)).is_ok());
}

#[test]
fn malformed_native_invoke_consumes_ack_pipe_and_never_allows_retry() {
    use serde_json::json;
    use tauri::ipc::InvokeBody;
    let valid = InvokeBody::Json(json!({"protocol":1,"proof":"00112233445566778899aabbccddeeff"}));
    let url = || Ok(tauri::Url::parse(health_wire::EMBEDDED_INDEX).unwrap());
    for mode in 0..3 {
        let (mut reader, writer) = std::io::pipe().unwrap();
        // SAFETY: transfer ownership of this synthetic writer to File.
        let mut slot = Some(unsafe { File::from_raw_handle(writer.into_raw_handle()) });
        match mode {
            0 => assert!(claim_frontend(&mut slot, HEALTH_COMMAND, url(), &InvokeBody::Raw(vec![0])).is_err()),
            1 => assert!(claim_frontend(&mut slot, HEALTH_COMMAND, Err(anyhow!("URL unavailable")), &valid).is_err()),
            _ => assert!(claim_frontend(&mut slot, "bootstrap", url(), &valid).is_err()),
        }
        assert!(slot.is_none(), "failure must consume the sole ACK endpoint");
        assert!(claim_frontend(&mut slot, HEALTH_COMMAND, url(), &valid).is_err());
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        assert!(bytes.is_empty(), "worker sees EOF, no ACK");
    }
}
