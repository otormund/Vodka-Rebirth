use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap, io::Cursor};
use zip::{ZipWriter, write::SimpleFileOptions};

const BUILD: &str = "abcdef123456-20261225000000";
fn sha(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }

fn pe(launcher: bool, tag: &str) -> Vec<u8> {
    let mut bytes=vec![0u8;0x80+24+0xf0];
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
        let v=release_version(tag).unwrap();
        let ms=(v.major as u32)<<16 | v.minor as u32;
        let ls=(v.patch as u32)<<16;
        for unit in "VS_VERSION_INFO\0\0".encode_utf16(){bytes.extend_from_slice(&unit.to_le_bytes());}
        for word in [0xfeef04bdu32,0x10000,ms,ls,ms,ls]{bytes.extend_from_slice(&word.to_le_bytes());}
    }
    bytes
}
struct Package { tag:String, files:BTreeMap<String,Vec<u8>>, raw:Vec<u8>, sig:Vec<u8>, zip:Vec<u8>, key:[u8;32] }
impl Package {
    fn new(tag:&str, full_shader_pack:bool)->Self {
        let mut files=BTreeMap::from([("vodka.exe".into(),pe(false,tag)),(LAUNCHER_NAME.into(),pe(true,tag))]);
        for path in ["LICENSE","README.md","CHANGELOG.md","licenses/Archivo-OFL.txt","licenses/D3D12MA-LICENSE.txt",
            "licenses/D3D12MA-NOTICES.txt","licenses/NIS-LICENSE.txt","licenses/VI-Ultrawide-CREDITS.txt"] {
            files.insert(path.into(),format!("fixture/{tag}/{path}").into_bytes());
        }
        if full_shader_pack {
            for shader in crate::pcsetup::RELEASE_SHADERS.iter().copied().chain([crate::pcsetup::SHADOW_OD]){
                files.insert(format!("shader-replace/{shader}"),b"synthetic shader".to_vec());
            }
        } else {
            files.insert("shader-replace/0123456789abcdef.pixel.dxil".into(),b"synthetic shader".to_vec());
        }
        let mut writer=ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in &files{
            writer.start_file(name,SimpleFileOptions::default()).unwrap();
            writer.write_all(data).unwrap();
        }
        let zip=writer.finish().unwrap().into_inner();
        let entry=|path:&str,bytes:&[u8]|FileDigest{path:path.into(),size:bytes.len() as u64,sha256:sha(bytes)};
        let manifest=Manifest{schema:1,product:PRODUCT.into(),repository:REPOSITORY.into(),target:TARGET.into(),tag:tag.into(),
            build_id:BUILD.into(),archive:entry(ZIP_NAME,&zip),files:files.iter().map(|(p,b)|entry(p,b)).collect()};
        let raw=serde_json::to_vec(&manifest).unwrap();
        let pair=Ed25519KeyPair::from_seed_unchecked(&[7;32]).unwrap();
        let sig=pair.sign(&raw).as_ref().to_vec();
        Self{tag:tag.into(),files,raw,sig,zip,key:pair.public_key().as_ref().try_into().unwrap()}
    }
    fn receipt(&self)->ReceiptEvidence {
        ReceiptEvidence { tag:self.tag.clone(), digest:sha(&self.raw), zip_size:self.zip.len() as u64, raw:self.raw.clone(), sig:self.sig.clone() }
    }
    fn request(&self)->DownloadRequest {
        DownloadRequest::new(&self.tag,&sha(&self.raw)).unwrap()
    }
    fn metadata(&self)->Vec<u8> {
        let url=format!("https://github.com/{REPOSITORY}/releases");
        serde_json::to_vec(&json!({
            "tag_name":self.tag,"draft":false,"prerelease":false,"name":null,"body":null,"html_url":format!("{url}/tag/{}",self.tag),
            "assets":[
              {"name":ZIP_NAME,"size":self.zip.len(),"state":"uploaded","browser_download_url":asset_url(&self.tag,ZIP_NAME).unwrap().as_str()},
              {"name":MANIFEST_NAME,"size":self.raw.len(),"state":"uploaded","browser_download_url":asset_url(&self.tag,MANIFEST_NAME).unwrap().as_str()},
              {"name":SIGNATURE_NAME,"size":self.sig.len(),"state":"uploaded","browser_download_url":asset_url(&self.tag,SIGNATURE_NAME).unwrap().as_str()}
            ]
        })).unwrap()
    }
    fn get(&self,name:&str)->Vec<u8>{
        match name{MANIFEST_NAME=>self.raw.clone(),SIGNATURE_NAME=>self.sig.clone(),ZIP_NAME=>self.zip.clone(),_=>panic!("unapproved asset")}
    }
}

#[test]
fn only_exact_explicit_selected_tag_and_hash_are_accepted() {
    let p=Package::new("v0.0.2",false);
    let good=json!({"tag":p.tag,"manifestSha256":sha(&p.raw)});
    let selected:DownloadRequest=serde_json::from_value(good.clone()).unwrap();
    assert!(selected.validate().is_ok());
    for extra in ["url","path","automatic","action"] {
        let mut bad=good.clone();bad[extra]=json!("override");
        assert!(serde_json::from_value::<DownloadRequest>(bad).is_err(),"{extra}");
    }
    for tag in ["0.0.2","v0.0.02","v0.0.2/../v0.0.3","v0.0.2?override=1","v0.0.2-beta.1"] {
        assert!(DownloadRequest::new(tag,&"a".repeat(64)).is_err(),"{tag}");
    }
    for digest in ["A".repeat(64),"a".repeat(63),"0".repeat(64)] { assert!(DownloadRequest::new("v0.0.2",&digest).is_err());}
}

#[test]
fn forward_download_reconfirms_exact_signed_metadata_then_validates_archive() {
    let old=Package::new("v0.0.1",false);
    let target=Package::new("v0.0.2",false);
    let previous=CurrentReceipt(old.receipt());
    let calls=RefCell::new(Vec::new());
    let downloaded=download_from(&target.key,&previous,&target.request(),Direction::Update,
        |request|{match request{MetadataRequest::Tag(tag)=>assert_eq!(tag,target.tag),_=>panic!("must re-fetch exact tag")};calls.borrow_mut().push("metadata".into());Ok(target.metadata())},
        |asset,mode|{calls.borrow_mut().push(asset.name.clone());assert_eq!(mode,if asset.name==ZIP_NAME{AssetKind::Archive}else{AssetKind::Authentication});Ok(target.get(&asset.name))}
    ).unwrap();
    assert_eq!(calls.into_inner(),["metadata",MANIFEST_NAME,SIGNATURE_NAME,ZIP_NAME]);
    assert_eq!(downloaded.previous.raw,old.raw);
    assert_eq!(downloaded.previous.sig,old.sig);
    assert_eq!(downloaded.candidate.raw,target.raw);
    assert_eq!(downloaded.candidate.sig,target.sig);
    assert_eq!(downloaded.candidate.tag,target.tag);
    assert_eq!(downloaded.candidate.digest,sha(&target.raw));
    assert_eq!(downloaded.candidate.zip_size,target.zip.len() as u64);
    assert_eq!(downloaded.zip,target.zip);
}

#[test]
fn no_archive_before_confirmed_digest_signature_and_tag() {
    let old=Package::new("v0.0.1",false);
    let target=Package::new("v0.0.2",false);
    let previous=CurrentReceipt(old.receipt());
    for reason in ["digest","signature","tag","metadata-size"] {
        let request=if reason=="digest"{DownloadRequest::new(&target.tag,&"a".repeat(64)).unwrap()}else{target.request()};
        let calls=RefCell::new(0usize);
        let result=download_from(&target.key,&previous,&request,Direction::Update,
            |_|{*calls.borrow_mut()+=1;let mut metadata:Value=serde_json::from_slice(&target.metadata()).unwrap();
                if reason=="tag"{metadata["tag_name"]=json!("v0.0.3")}
                if reason=="metadata-size"{metadata["assets"][1]["size"]=json!(1)}
                Ok(serde_json::to_vec(&metadata).unwrap())},
            |asset,kind|{*calls.borrow_mut()+=1;assert_eq!(kind,AssetKind::Authentication,"{reason}");if reason=="signature"&&asset.name==SIGNATURE_NAME{Ok(vec![0;64])}else{Ok(target.get(&asset.name))}});
        assert!(result.is_err(),"{reason}");
        assert_eq!(calls.into_inner(),if reason=="tag"{1}else{3},"{reason} request count");
    }
}

#[test]
fn same_or_older_release_and_untrusted_current_are_refused_before_transport() {
    let current=Package::new("v0.0.2",false);
    let previous=CurrentReceipt(current.receipt());
    for tag in ["v0.0.1","v0.0.2"] {
        let selected=DownloadRequest::new(tag,&"b".repeat(64)).unwrap();
        assert!(download_from(&current.key,&previous,&selected,Direction::Update,
            |_|panic!("ineligible metadata"),|_,_|panic!("ineligible asset")).is_err());
    }
    let mut tampered=current.receipt();tampered.sig.fill(0);
    let selected=DownloadRequest::new("v0.0.3",&"b".repeat(64)).unwrap();
    assert!(download_from(&current.key,&CurrentReceipt(tampered),&selected,Direction::Update,
        |_|panic!("untrusted current metadata"),|_,_|panic!("untrusted current asset")).is_err());
}

#[test]
fn wrong_zip_size_or_hash_cannot_be_returned_as_verified_evidence() {
    let old=Package::new("v0.0.1",false);
    let target=Package::new("v0.0.2",false);
    for reason in ["truncated","extra","hash"] {
        let archives=RefCell::new(0usize);
        let result=download_from(&target.key,&CurrentReceipt(old.receipt()),&target.request(),Direction::Update,
            |_|Ok(target.metadata()),|asset,_|{
                let mut data=target.get(&asset.name);
                if asset.name==ZIP_NAME { *archives.borrow_mut()+=1; match reason{
                    "truncated"=>{data.pop();},"extra"=>data.push(0),_=>data[0]^=1,
                } }
                Ok(data)
            });
        assert!(result.is_err(),"{reason}");
        assert_eq!(archives.into_inner(),1,"{reason} archive requested");
    }
}

fn reply(url:Url,status:StatusCode,length:Option<u64>,location:Vec<String>,data:&[u8])->AssetReply{
    AssetReply{url,status,length,locations:location,body:Box::new(Cursor::new(data.to_vec()))}
}
const CDN:&str="https://release-assets.githubusercontent.com/github-production-release-asset/123/12345678-abcd-4321-abcd-123456789012?sig=fixture";
fn archive()->Asset {Asset{name:ZIP_NAME.into(),url:asset_url("v0.0.2",ZIP_NAME).unwrap(),size:4}}

#[test]
fn archive_transport_allows_only_one_exact_cdn_hop_and_exact_length() {
    let asset=archive();
    let mut calls=Vec::new();
    let result=fetch_asset_exact(&asset,AssetKind::Archive,|url|{
        calls.push(url.clone());
        if calls.len()==1 {Ok(reply(url.clone(),StatusCode::FOUND,None,vec![CDN.into()],b""))}
        else{Ok(reply(url.clone(),StatusCode::OK,Some(4),vec![],b"zip!"))}
    }).unwrap();
    assert_eq!(result,b"zip!");
    assert_eq!(calls,[asset.url.clone(),Url::parse(CDN).unwrap()]);
    assert!(fetch_asset_exact(&asset,AssetKind::Authentication,|_|panic!("archive was requested by metadata path")).is_err());
    let auth=Asset{name:MANIFEST_NAME.into(),url:asset_url("v0.0.2",MANIFEST_NAME).unwrap(),size:4};
    assert!(fetch_asset_exact(&auth,AssetKind::Archive,|_|panic!("manifest supplied to archive path")).is_err());
}

#[test]
fn archive_transport_refuses_wrong_endpoint_redirect_status_and_length() {
    let asset=archive();
    for reason in ["external","double","duplicate","wrong-url","status","short","long","length","missing"] {
        let mut calls=0;
        let result=fetch_asset_exact(&asset,AssetKind::Archive,|url|{
            calls+=1;
            if calls==1 {
                return Ok(match reason{
                    "external"=>reply(url.clone(),StatusCode::FOUND,None,vec!["https://other.example/zip".into()],b""),
                    "duplicate"=>reply(url.clone(),StatusCode::FOUND,None,vec![CDN.into(),CDN.into()],b""),
                    "missing"=>reply(url.clone(),StatusCode::FOUND,None,vec![],b""),
                    _=>reply(url.clone(),StatusCode::FOUND,None,vec![CDN.into()],b"")
                });
            }
            assert_eq!(calls,2,"unexpected third request: {reason}");
            Ok(match reason{
                "double"=>reply(url.clone(),StatusCode::FOUND,None,vec![CDN.into()],b""),
                "wrong-url"=>reply(Url::parse("https://other.example/zip").unwrap(),StatusCode::OK,Some(4),vec![],b"zip!"),
                "status"=>reply(url.clone(),StatusCode::PARTIAL_CONTENT,Some(4),vec![],b"zip!"),
                "short"=>reply(url.clone(),StatusCode::OK,None,vec![],b"zip"),
                "long"=>reply(url.clone(),StatusCode::OK,None,vec![],b"zip!!"),
                "length"=>reply(url.clone(),StatusCode::OK,Some(5),vec![],b"zip!"),
                _=>panic!("{reason} request after refused redirect"),
            })
        });
        assert!(result.is_err(),"{reason}");
        assert_eq!(calls,if matches!(reason,"external"|"duplicate"|"missing"){1}else{2},"{reason} request count");
    }
}

#[test]
fn current_receipt_and_pair_are_authenticated_read_only_before_downloading() {
    let p=Package::new("v0.0.1",true);
    let temp=tempfile::tempdir().unwrap();
    let base=temp.path().join("rebirth");
    let root=base.join("install");
    for (path,data) in &p.files{let file=root.join(path);fs::create_dir_all(file.parent().unwrap()).unwrap();fs::write(file,data).unwrap();}
    let current=base.join("updates/current");
    fs::create_dir_all(&current).unwrap();
    fs::write(current.join(MANIFEST_NAME),&p.raw).unwrap();
    fs::write(current.join(SIGNATURE_NAME),&p.sig).unwrap();
    let verify=||authenticate_current_at(&base,&root.join(LAUNCHER_NAME),&p.key,&p.tag,BUILD);
    let signed=verify().unwrap();
    assert_eq!(signed.0.raw,p.raw);
    assert_eq!(signed.0.digest,sha(&p.raw));
    assert!(!base.join("data").exists()&&!base.join("cache").exists()&&!base.join("updates/v1/active").exists());
    fs::write(root.join("README.md"),b"changed").unwrap();
    assert!(verify().is_err());
    fs::write(root.join("README.md"),&p.files["README.md"]).unwrap();
    fs::create_dir_all(base.join("updates/v1/active")).unwrap();
    assert!(verify().is_err(),"pending transaction must block acquisition");
}

#[test]
fn empty_production_pin_fails_without_transport_or_user_state_lookup() {
    if pinned_key().is_err() {
        let request=DownloadRequest::new("v0.0.2",&"a".repeat(64)).unwrap();
        let error=download_selected(&request,Direction::Update).err().unwrap();
        assert!(error.to_string().contains("signing key is configured"));
    }
}

#[test]
fn initial_fetch_is_separate_consent_and_exact_helper_tag_only() {
    let target=Package::new("v0.0.2",false);
    assert!(download_initial_from(&target.key,&target.tag,InitialConsent::Declined,
        |_|panic!("declined initial metadata"),|_,_|panic!("declined initial asset")).is_err());
    let calls=RefCell::new(Vec::new());
    let result=download_initial_from(&target.key,&target.tag,InitialConsent::Confirmed,
        |request|{match request{MetadataRequest::Tag(tag)=>assert_eq!(tag,target.tag),_=>panic!("initial exact helper tag required")};calls.borrow_mut().push("metadata".into());Ok(target.metadata())},
        |asset,mode|{calls.borrow_mut().push(asset.name.clone());assert_eq!(mode,if asset.name==ZIP_NAME{AssetKind::Archive}else{AssetKind::Authentication});Ok(target.get(&asset.name))}
    ).unwrap();
    assert_eq!(calls.into_inner(),["metadata",MANIFEST_NAME,SIGNATURE_NAME,ZIP_NAME]);
    assert_eq!(result.candidate.tag,target.tag);
    assert_eq!(result.candidate.raw,target.raw);
    assert_eq!(result.candidate.sig,target.sig);
    assert_eq!(result.zip,target.zip);
    assert!(download_initial_from(&target.key,"v0.0.3",InitialConsent::Confirmed,
        |_|Ok(target.metadata()),|_,_|panic!("wrong-tag initial asset")).is_err());
}

#[test]
fn strict_initial_destination_refuses_current_active_and_existing_install_members() {
    let temp=tempfile::tempdir().unwrap();
    let base=temp.path().join("rebirth");
    assert!(check_initial_destination(&base).is_ok());
    assert!(!base.exists(),"read-only initial preflight");
    let install=base.join("install");
    fs::create_dir_all(&install).unwrap();
    fs::write(install.join(".vodka-install.lock"),b"fixture lock").unwrap();
    assert!(check_initial_destination(&base).is_ok());
    let current=base.join("updates/current");
    fs::create_dir_all(&current).unwrap();
    assert!(check_initial_destination(&base).is_err());
    fs::remove_dir(current).unwrap();
    let active=base.join("updates/v1/active");
    fs::create_dir_all(&active).unwrap();
    assert!(check_initial_destination(&base).is_err());
    fs::remove_dir(active).unwrap();
    let owned=install.join("vodka.exe");
    fs::write(&owned,b"existing").unwrap();
    assert!(check_initial_destination(&base).is_err());
    assert_eq!(fs::read(owned).unwrap(),b"existing");
}

#[test]
fn initial_destination_allows_only_empty_known_retry_skeleton() {
    let temp=tempfile::tempdir().unwrap();
    let base=temp.path().join("rebirth");
    let install=base.join("install");
    let licenses=install.join("licenses");
    let shaders=install.join("shader-replace");
    let variant=shaders.join("nvidia-od");
    fs::create_dir_all(&licenses).unwrap();
    fs::create_dir_all(&variant).unwrap();
    fs::write(install.join(".vodka-install.lock"),b"lock").unwrap();
    assert!(check_initial_destination(&base).is_ok(),"empty released parent skeleton is a safe retry");
    for path in [install.join("foreign"),shaders.join("foreign"),licenses.join("nested"),variant.join("nested")] {
        fs::create_dir(&path).unwrap();
        assert!(check_initial_destination(&base).is_err(),"unknown directory is occupied: {}",path.display());
        fs::remove_dir(&path).unwrap();
    }
    for path in [install.join("unknown.bin"),licenses.join("keep.txt"),shaders.join("keep.dxil"),variant.join("keep.dxil")] {
        fs::write(&path,b"preserve").unwrap();
        assert!(check_initial_destination(&base).is_err(),"unknown file is occupied: {}",path.display());
        assert_eq!(fs::read(&path).unwrap(),b"preserve");
        fs::remove_file(&path).unwrap();
    }
    // The known leaf names may never authorize an ordinary file as a parent.
    fs::remove_dir(&variant).unwrap();
    fs::write(&variant,b"foreign").unwrap();
    assert!(check_initial_destination(&base).is_err());
    fs::remove_file(&variant).unwrap();
    fs::remove_dir(&licenses).unwrap();
    fs::write(&licenses,b"foreign").unwrap();
    assert!(check_initial_destination(&base).is_err());
    fs::remove_file(&licenses).unwrap();
    assert!(check_initial_destination(&base).is_ok());
    let lock=install.join(".vodka-install.lock");
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    assert!(check_initial_destination(&base).is_err());
}
